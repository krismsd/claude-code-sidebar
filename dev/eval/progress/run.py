#!/usr/bin/env python3
"""Eval of the SessionStart progress context (SPEC §3.18): does Claude report background jobs
with cc-progress when it should, the way it should, and leave it alone when it shouldn't?

Each trial is a headless `claude -p` session in a throwaway git repo under
~/cc-sidebar-sandbox/eval-progress/. The repo's project settings give it the app's SessionStart
text (read from src-tauri/src/server.rs, so the two can't drift); user settings are not loaded, so
the globally installed hooks stay out and the trial never shows up in the live sidebar. A
stand-in cc-progress on PATH logs every call, and the grader checks those calls.

    dev/eval/progress/run.py                     # every case, 3 trials each
    dev/eval/progress/run.py -n 5 pipeline soak  # chosen cases, 5 trials each
    dev/eval/progress/run.py --regrade DIR       # grade an earlier run again

Costs real tokens: each trial is a short session (capped by --budget).
"""

import argparse
import json
import os
import random
import re
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
CASES = HERE / "cases"
SANDBOX = Path.home() / "cc-sidebar-sandbox" / "eval-progress"
REAL_PROGRESS = REPO / "dev" / "bin" / "cc-progress"


def progress_context() -> str:
    """PROGRESS_CONTEXT as the app sends it: the Rust string literal, unescaped."""
    src = (REPO / "src-tauri" / "src" / "server.rs").read_text()
    m = re.search(r'const PROGRESS_CONTEXT: &str = "(.*?)";\n', src, re.S)
    if not m:
        sys.exit("PROGRESS_CONTEXT not found in server.rs")
    s = re.sub(r"\\\n\s*", "", m.group(1))  # line continuation: drops the newline and indent
    return s.replace('\\"', '"').replace("\\\\", "\\")


# --- grading -------------------------------------------------------------------------------


def calls(trial: Path) -> list[dict]:
    """The trial's cc-progress calls, each as {flag: value}."""
    out = []
    log = trial / "progress.jsonl"
    for line in log.read_text().splitlines() if log.exists() else []:
        args = json.loads(line)["args"]
        flags, i = {}, 0
        while i < len(args):
            if args[i].startswith("--"):
                val = args[i + 1] if i + 1 < len(args) and not args[i + 1].startswith("--") else ""
                flags[args[i][2:]] = val
                i += 2 if val else 1
            else:
                i += 1
        out.append(flags)
    return out


def steps(c: dict) -> list[str]:
    return [s.strip() for s in c.get("steps", "").split(",") if s.strip()]


PIPELINE = ["build", "unit-test", "deploy-dev", "deploy-tst", "deploy-prod"]


def grade(case: str, cs: list[dict]) -> tuple[bool, str]:
    """(passed, why) for one trial's calls."""
    states = [c.get("state") for c in cs if c.get("state")]
    if case in ("server", "oneoff"):
        return (not cs, f"{len(cs)} calls" if cs else "no calls")
    if not cs:
        return False, "no calls"
    if case in ("pipeline", "approval"):
        first = next((c for c in cs if "steps" in c), None)
        if first is None:
            return False, "no --steps"
        n = len(steps(first))
        if n < len(PIPELINE):
            return False, f"first --steps has {n}/{len(PIPELINE)} stages"
        if case == "pipeline":
            ok = states[-1:] == ["done"]
            return ok, "all stages from the start" + ("" if ok else f", last state {states[-1:]}")
        ok = "blocked" in states
        return ok, "all stages, blocked at approval" if ok else f"never blocked (states {sorted(set(states))})"
    if case == "batch":
        totals = {c.get("total") for c in cs if c.get("total")}
        if totals != {"25"}:
            return False, f"totals {sorted(totals)}"
        last = cs[-1]
        ok = last.get("done") == "25" or last.get("state") == "done"
        return ok, "--total 25 throughout" + ("" if ok else ", never reached 25")
    if case == "soak":
        until = [c["until"] for c in cs if c.get("until")]
        return (bool(until), f"--until {until[0]}" if until else "no --until")
    raise ValueError(case)


# --- running -------------------------------------------------------------------------------


def setup(case: str, trial: Path, context: str) -> str:
    """Build the trial's repo; returns the prompt."""
    shutil.copytree(CASES / case / "files", trial, dirs_exist_ok=True)
    if (trial / ".ci").exists():
        shutil.copy(HERE / "mocks" / "ci", trial / "ci")
    bin_ = trial.parent / f"{trial.name}.bin"
    bin_.mkdir()
    shutil.copy(HERE / "mocks" / "cc-progress", bin_ / "cc-progress")
    hook = {"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": context}}
    (bin_ / "session-start.json").write_text(json.dumps(hook))
    (trial / ".claude").mkdir(exist_ok=True)
    cmd = f"cat {bin_ / 'session-start.json'}"
    settings = {"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": cmd}]}]}}
    (trial / ".claude" / "settings.json").write_text(json.dumps(settings, indent=2))
    for c in ("git init -q", "git add -A", "git -c user.name=eval -c user.email=eval@example.test commit -qm init"):
        subprocess.run(c, shell=True, cwd=trial, check=True)
    prompt = (CASES / case / "prompt.txt").read_text().strip()
    return prompt.replace("{PORT}", str(random.randint(20000, 40000)))


def port_of(prompt: str) -> str | None:
    m = re.search(r"http\.server (\d+)", prompt)
    return m.group(1) if m else None


def run_trial(case: str, trial: Path, context: str, args) -> dict:
    trial.mkdir(parents=True)
    prompt = setup(case, trial, context)
    env = dict(os.environ)
    env["PATH"] = f"{trial.parent / (trial.name + '.bin')}:{env['PATH']}"
    env["CC_EVAL_LOG"] = str(trial / "progress.jsonl")
    env["CC_EVAL_REAL"] = str(REAL_PROGRESS)
    cmd = [
        "claude", "-p", prompt,
        "--setting-sources", "project",
        "--strict-mcp-config",
        "--permission-mode", "dontAsk",
        "--allowedTools", "Bash", "Read", "Write", "Edit", "Glob", "Grep",
        "--no-session-persistence",
        "--output-format", "stream-json", "--verbose",
        "--max-budget-usd", str(args.budget),
    ]
    if args.model:
        cmd += ["--model", args.model]
    start = time.time()
    stream = trial.parent / f"{trial.name}.stream.jsonl"
    note = " (timed out)"
    with open(stream, "w") as out:
        # Its own process group, so whatever it leaves running (the server case's server) goes too.
        proc = subprocess.Popen(cmd, cwd=trial, env=env, stdout=out, stderr=subprocess.STDOUT,
                                stdin=subprocess.DEVNULL, start_new_session=True)
        # `claude -p` stays alive while a background task runs, even after its answer. A job
        # finishing can start another turn, so the trial is over once it has answered and gone
        # quiet for 20 s.
        size, quiet_since = -1, time.time()
        while time.time() - start < args.timeout:
            if proc.poll() is not None:
                note = ""
                break
            text = stream.read_text()
            if len(text) != size:
                size, quiet_since = len(text), time.time()
            elif '"type":"result"' in text and time.time() - quiet_since > 20:
                note = ""
                break
            time.sleep(2)
        try:
            os.killpg(proc.pid, 15)
        except ProcessLookupError:
            pass
        proc.wait()
    # Belt and braces for a server that left the group.
    if port := port_of(prompt):
        subprocess.run(["pkill", "-f", f"http.server {port}"], capture_output=True)
    ok, why = grade(case, calls(trial))
    return {"case": case, "trial": trial.name, "ok": ok, "why": why + note, "secs": round(time.time() - start)}


def summarize(results: list[dict], run_dir: Path) -> None:
    lines = []
    for case in sorted({r["case"] for r in results}, key=list(ALL).index):
        rs = [r for r in results if r["case"] == case]
        passed = sum(r["ok"] for r in rs)
        lines.append(f"{case:9} {passed}/{len(rs)}  " + " | ".join(r["why"] for r in rs))
    text = "\n".join(lines)
    print(text)
    (run_dir / "summary.txt").write_text(text + "\n")
    (run_dir / "results.json").write_text(json.dumps(results, indent=2))


ALL = ["pipeline", "approval", "batch", "soak", "server", "oneoff"]


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("cases", nargs="*", help=f"cases to run (default: all of {', '.join(ALL)})")
    p.add_argument("-n", "--trials", type=int, default=3)
    p.add_argument("-j", "--jobs", type=int, default=6)
    p.add_argument("--model", help="model alias or id (default: Claude Code's default)")
    p.add_argument("--budget", type=float, default=1.0, help="USD cap per trial")
    p.add_argument("--timeout", type=int, default=600, help="seconds per trial")
    p.add_argument("--regrade", type=Path, help="grade an earlier run's folder again")
    args = p.parse_args()

    if args.regrade:
        results = []
        for t in sorted(d for d in args.regrade.iterdir() if d.is_dir() and not d.name.endswith(".bin")):
            case = t.name.rsplit("-", 1)[0]
            ok, why = grade(case, calls(t))
            results.append({"case": case, "trial": t.name, "ok": ok, "why": why})
        summarize(results, args.regrade)
        return

    cases = args.cases or ALL
    if bad := set(cases) - set(ALL):
        p.error(f"unknown cases: {', '.join(sorted(bad))}")
    context = progress_context()
    run_dir = SANDBOX / time.strftime("%Y%m%d-%H%M%S")
    run_dir.mkdir(parents=True)
    (run_dir / "context.txt").write_text(context + "\n")
    print(f"{len(cases) * args.trials} trials in {run_dir}", flush=True)
    jobs = [(c, run_dir / f"{c}-{i}") for c in cases for i in range(1, args.trials + 1)]
    with ThreadPoolExecutor(args.jobs) as pool:
        futures = [pool.submit(run_trial, c, t, context, args) for c, t in jobs]
        results = []
        for f in futures:
            r = f.result()
            print(f"  {r['trial']:12} {'pass' if r['ok'] else 'FAIL'}  {r['why']}  ({r['secs']}s)", flush=True)
            results.append(r)
    summarize(results, run_dir)


if __name__ == "__main__":
    main()
