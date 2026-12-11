import { describe, expect, it } from "vitest";
import type { Background, Progress, Session, UiState } from "./types";
import {
  answerBody,
  oneEmoji,
  arrange,
  cacheState,
  dropIndex,
  freshKeys,
  groupSessions,
  jobTiming,
  progressLine,
  stepsLine,
  jobTitle,
  readyStale,
  projectStatus,
  marker,
  reorder,
  tokens,
  waiting,
  unread,
} from "./view";
import { elapsed, modelLabel, sessionName, usageLevel, usageNow } from "./format";

let n = 0;
function session(over: Partial<Session> = {}): Session {
  n += 1;
  return {
    session_id: `s${n}`,
    tag: "t",
    pid: 1,
    wt_session: null,
    distro: null,
    cwd: "/p/a",
    shell_cwd: null,
    project: {
      root: "/p/a",
      name: "a",
      color: "#000",
      emoji: null,
      label: null,
      worktree: null,
      branch: "main",
      repos: {},
    },
    transcript_path: null,
    permission_mode: null,
    model: null,
    status: "idle",
    status_since: 0,
    started_at: n,
    last_event_at: 0,
    current_tool: null,
    last_prompt: null,
    turn_note: null,
    trail: [],
    todos: null,
    first_prompt: null,
    title: null,
    user_title: null,
    user_title_synced: false,
    start_source: null,
    recap: null,
    recap_haiku: null,
    recap_detail: null,
    last_answer: null,
    question: null,
    stop_seq: 0,
    pending_permission: null,
    subagents_running: 0,
    background_running: 0,
    background: [],
    tmux: null,
    peer_name: null,
    attached: null,
    version: null,
    update: null,
    alerts: [],
    closed_reason: null,
    removed: false,
    minimized: false,
    unread: false,
    cache: null,
    compacted: null,
    photo_wait: null,
    prs: [],
    ...over,
  };
}

describe("arrange", () => {
  it("keeps every session not removed in the list, by start; removed ones newest first", () => {
    const a = session({ started_at: 3 });
    const b = session({ started_at: 1 });
    const c = session({ status: "closed", removed: true, status_since: 5 });
    const d = session({ status: "closed", removed: true, status_since: 9 });
    const e = session({ status: "closed", started_at: 99 });
    const { visible, closed } = arrange([a, b, c, d, e]);
    expect(visible.map((s) => s.session_id)).toEqual([b, a, e].map((s) => s.session_id));
    expect(closed.map((s) => s.session_id)).toEqual([d, c].map((s) => s.session_id));
  });
});

describe("marker", () => {
  it("shows a dot only for unread, symbols for the rest", () => {
    expect(marker(session())).toBe("read");
    expect(marker(session({ unread: true }))).toBe("unread");
    expect(marker(session({ status: "working", unread: true }))).toBe("working");
    expect(marker(session({ status: "needs_permission" }))).toBe("attention");
    expect(marker(session({ status: "error" }))).toBe("error");
    const denied = session({ alerts: [{ id: 2, kind: "denied", text: "", at: 0 }] });
    expect(marker(denied)).toBe("attention");
  });

  it("doesn't count news (merged PR, job finished) as needing you", () => {
    const pr = (text: string) => ({ id: 3, kind: "pr" as const, text, at: 0 });
    expect(marker(session({ alerts: [pr("PR merged: #1 x")] }))).toBe("read");
    expect(marker(session({ alerts: [pr("PR checks failed: #1 x")] }))).toBe("attention");
    const finished = { id: 4, kind: "finished" as const, text: "Finished: x", at: 0 };
    expect(marker(session({ alerts: [finished] }))).toBe("read");
  });
});

describe("projectStatus", () => {
  it("marks attention over unread, and nothing for working or read", () => {
    expect(projectStatus([session({ status: "closed" })], new Set()).state).toBe("");
    expect(projectStatus([session()], new Set()).state).toBe("");
    expect(projectStatus([session({ status: "working" })], new Set()).state).toBe("");
    const fresh = session({ unread: true });
    expect(projectStatus([session(), fresh], new Set()).state).toBe("unread");
    // A dormant (ended, still listed) unread session counts too.
    expect(projectStatus([session({ status: "closed", unread: true })], new Set()).state).toBe(
      "unread",
    );
    const asking = session({ status: "needs_input" });
    expect(projectStatus([fresh, asking], new Set()).state).toBe("attention");
  });

  it("treats non-compact alerts as attention, and flashes on fresh keys", () => {
    const compact = session({ alerts: [{ id: 1, kind: "compact", text: "", at: 0 }] });
    expect(projectStatus([compact], new Set()).state).toBe("");
    const denied = session({ alerts: [{ id: 2, kind: "denied", text: "", at: 0 }] });
    const st = projectStatus([denied], new Set(freshKeys(denied)));
    expect(st).toEqual({ open: 1, state: "attention", flashing: true });
  });

  it("includes permission prompts in fresh keys", () => {
    const s = session({
      status: "needs_permission",
      pending_permission: { tool: "Bash", summary: "x", since: 42, answerable: true },
    });
    expect(freshKeys(s)).toEqual([`${s.session_id}:perm:42`]);
  });
});

describe("groupSessions", () => {
  it("groups by tracked root and leaves the rest in other", () => {
    const a = session();
    const b = session({ project: null, cwd: "/x" });
    const c = session({ project: { ...a.project!, root: "/p/untracked" } });
    const state: UiState = {
      projects: [{ project: a.project!, added_at: 0, shelved: false, session_order: [] }],
      sessions: [a, b, c],
      task_projects: [],
      boards: {},
      collapsed: false,
      floating: false,
      left_edge: false,
      monitor: 0,
      usage: null,
    };
    const { byRoot, other } = groupSessions(state);
    expect(byRoot.get("/p/a")).toEqual([a]);
    expect(other).toEqual([b, c]);
  });
});

describe("elapsed", () => {
  it("formats durations", () => {
    expect(elapsed(0, 42_000)).toBe("42s");
    expect(elapsed(0, 5 * 60_000)).toBe("5m");
    expect(elapsed(0, (3 * 60 + 12) * 60_000)).toBe("3h");
    expect(elapsed(0, (5 * 60 + 36) * 60_000)).toBe("5h");
    expect(elapsed(0, 3 * 3_600_000)).toBe("3h");
    expect(elapsed(0, 50 * 3_600_000)).toBe("2d");
    expect(elapsed(10, 0)).toBe("0s");
  });
});

describe("sessionName", () => {
  it("prefers the title, then the first prompt", () => {
    expect(sessionName(session())).toBe("New session");
    expect(sessionName(session({ first_prompt: "Fix the login bug" }))).toBe("Fix the login bug");
    expect(sessionName(session({ first_prompt: "Fix it", title: "Login fixes" }))).toBe(
      "Login fixes",
    );
    expect(sessionName(session({ title: "Login fixes", user_title: "Mine" }))).toBe("Mine");
  });
});

describe("usageLevel", () => {
  it("goes amber at 70% and red at 90%", () => {
    expect([0, 69.9, 70, 89.9, 90, 100].map(usageLevel)).toEqual([
      "ok",
      "ok",
      "high",
      "high",
      "critical",
      "critical",
    ]);
  });
});

describe("usageNow", () => {
  it("drops the old percentage once the window has reset", () => {
    const w = { percent: 8, resets_at: 1000 };
    expect(usageNow(w, 999)).toEqual({ percent: 8, reset: false });
    expect(usageNow(w, 1000)).toEqual({ percent: 0, reset: true });
    expect(usageNow({ percent: 5, resets_at: null }, 1e15)).toEqual({ percent: 5, reset: false });
    expect(usageNow(null, 0)).toBeNull();
  });
});

describe("dropIndex", () => {
  // [a, b, c, d]
  it("moves down: dropping a after c puts it third", () => {
    expect(dropIndex(0, 2, "after")).toBe(2); // [b, c, a, d]
    expect(dropIndex(0, 2, "before")).toBe(1); // [b, a, c, d]
  });
  it("moves up", () => {
    expect(dropIndex(3, 1, "before")).toBe(1); // [a, d, b, c]
    expect(dropIndex(3, 1, "after")).toBe(2); // [a, b, d, c]
  });
  it("next to itself is no move", () => {
    expect(dropIndex(1, 2, "before")).toBe(1);
    expect(dropIndex(2, 1, "after")).toBe(2);
  });
});

describe("session order", () => {
  it("dragged order first, the rest after in the usual order", () => {
    const a = session({ session_id: "a", started_at: 1 });
    const b = session({ session_id: "b", started_at: 2 });
    const c = session({ session_id: "c", started_at: 3 });
    const ids = (ss: Session[]) => ss.map((s) => s.session_id);
    expect(ids(arrange([a, b, c]).visible)).toEqual(["a", "b", "c"]);
    expect(ids(arrange([a, b, c], ["c", "a"]).visible)).toEqual(["c", "a", "b"]);
  });
  it("reorder puts the moved id next to the target", () => {
    expect(reorder(["a", "b", "c"], "a", "c", "after")).toEqual(["b", "c", "a"]);
    expect(reorder(["a", "b", "c"], "c", "a", "before")).toEqual(["c", "a", "b"]);
    expect(reorder(["a", "b", "c"], "b", "a", "after")).toEqual(["a", "b", "c"]);
  });
});

describe("unread", () => {
  it("only on ready (or dormant) sessions, not while waiting on background work", () => {
    expect(unread(session({ status: "idle", unread: true }))).toBe(true);
    expect(unread(session({ status: "closed", closed_reason: "idle", unread: true }))).toBe(true);
    expect(unread(session({ status: "idle", unread: false }))).toBe(false);
    expect(unread(session({ status: "working", unread: true }))).toBe(false);
    expect(
      unread(session({ status: "closed", closed_reason: "other", removed: true, unread: true })),
    ).toBe(false);
    const job = { awaited: true } as Session["background"][number];
    expect(unread(session({ status: "idle", unread: true, background: [job] }))).toBe(false);
  });
});

describe("dormant sessions", () => {
  it("process ended but not removed: shown in the list, not folded away as closed", () => {
    const a = session({ status: "closed", closed_reason: "idle" });
    const b = session({ status: "closed", closed_reason: "other", removed: true });
    const { visible, closed } = arrange([a, b]);
    expect(visible).toEqual([a]);
    expect(closed).toEqual([b]);
  });
});

describe("readyStale", () => {
  const H = 3_600_000;
  it("follows a 1-hour cache", () => {
    const s = session({ status_since: 0, cache: { at: 30 * 60_000, ttl: H, tokens: 500_000 } });
    expect(readyStale(s, 80 * 60_000)).toBe(false);
    expect(readyStale(s, 90 * 60_000)).toBe(true);
  });
  it("with a 5-minute cache or none: an hour after it became ready", () => {
    const five = session({ status_since: 0, cache: { at: 0, ttl: 300_000, tokens: 500_000 } });
    expect(readyStale(five, 10 * 60_000)).toBe(false);
    expect(readyStale(five, H)).toBe(true);
    expect(readyStale(session({ status_since: 0 }), H - 1)).toBe(false);
  });
  it("compacted while idle: grey", () => {
    const compacted = { at: 1, pre_tokens: 350_000, post_tokens: 21_000, idle: true };
    expect(readyStale(session({ status_since: 0, compacted }), 1)).toBe(true);
  });
});

describe("cacheState", () => {
  const H = 3_600_000;
  const big = { at: 0, ttl: H, tokens: 350_000 };
  it("counts down for sizeable idle sessions, then says what a prompt re-sends", () => {
    expect(cacheState(session({ cache: big }), 50 * 60_000)).toMatchObject({
      warm: true,
      left: 10 * 60_000,
    });
    expect(cacheState(session({ cache: big }), H)).toMatchObject({ warm: false, tokens: 350_000 });
  });
  it("stays quiet while working, for small caches, and after a compaction", () => {
    expect(cacheState(session({ cache: big, status: "working" }), 0)).toBeNull();
    expect(cacheState(session({ cache: { ...big, tokens: 40_000 } }), 0)).toBeNull();
    const compacted = { at: 1, pre_tokens: 350_000, post_tokens: 21_000, idle: true };
    expect(cacheState(session({ cache: big, compacted }), 0)).toBeNull();
  });
  it("formats token counts", () => {
    expect([950, 21_000, 908_123, 1_250_000].map(tokens)).toEqual(["950", "21k", "908k", "1.3M"]);
  });
});

describe("job progress", () => {
  const p = (over: Partial<Progress>): Progress => ({
    item: null,
    steps: [],
    at: null,
    done: null,
    total: null,
    state: null,
    detail: null,
    url: null,
    grew: false,
    until: null,
    since: null,
    ...over,
  });

  it("shows stages, with the current one marked by its state", () => {
    const steps = ["Build", "Dev", "TST"];
    expect(progressLine(p({ steps, at: "Dev", state: "running" }))).toBe("Build ✓ ─ Dev ● ─ TST ○");
    expect(progressLine(p({ steps, at: "TST", state: "blocked", detail: "needs approval" }))).toBe(
      "Build ✓ ─ Dev ✓ ─ TST ⏸ · needs approval",
    );
    expect(progressLine(p({ steps, at: "Dev", state: "done" }))).toBe("Build ✓ ─ Dev ✓ ─ TST ✓");
    expect(progressLine(p({ steps }))).toBe("Build ○ ─ Dev ○ ─ TST ○");
  });

  it("shortens a long step list around the current stage", () => {
    const steps = [
      "Lint",
      "Build",
      "Test",
      "Package",
      "Migrate",
      "Infra",
      "Image",
      "Deploy API",
      "Deploy web",
      "Smoke",
      "Release",
    ];
    expect(stepsLine(p({ steps, at: "Release", state: "running" }))).toBe("10 ✓ ─ Release ●");
    expect(stepsLine(p({ steps, at: "Migrate", state: "running" }))).toBe(
      "4 ✓ ─ Migrate ● ─ Infra ○ +5",
    );
    expect(stepsLine(p({ steps, at: "Smoke", state: "failed" }))).toBe("9 ✓ ─ Smoke ✗ ─ Release ○");
    expect(stepsLine(p({ steps, at: "Lint" }))).toBe("Lint ● ─ Build ○ +9");
    expect(stepsLine(p({ steps }))).toBe("Lint ○ ─ Build ○ +9");
    expect(stepsLine(p({ steps, at: "Release", state: "done" }))).toBe("all 11 ✓");
    // Four or fewer: in full.
    expect(stepsLine(p({ steps: ["A", "B", "C", "D"], at: "C" }))).toBe("A ✓ ─ B ✓ ─ C ● ─ D ○");
  });

  it("names a job without a description by what it tracks or the script it runs", () => {
    const job = (over: Partial<Background>): Background => ({
      id: "b1",
      agent: false,
      description: "",
      command: "",
      awaited: true,
      last_line: null,
      progress: [],
      seen_at: null,
      output_at: null,
      ...over,
    });
    expect(jobTitle(job({ description: "Watch the dev deploy", command: "bash w.sh" }))).toBe(
      "Watch the dev deploy",
    );
    const loop = "R=1; while true; do gh run view $R; sleep 60; done";
    const run = "https://github.com/acme/web/actions/runs/123456789";
    expect(jobTitle(job({ description: loop, command: loop, progress: [p({ url: run })] }))).toBe(
      "GitHub run 123456789 · web",
    );
    expect(
      jobTitle(
        job({ command: "x", progress: [p({ url: "https://gitlab.com/g/api/-/pipelines/77" })] }),
      ),
    ).toBe("GitLab pipeline 77 · api");
    const script = "bash /tmp/claude-1000/proj/scratchpad/watch-pipeline.sh 123456789";
    expect(jobTitle(job({ description: script, command: script }))).toBe(
      "watch-pipeline.sh 123456789",
    );
    expect(jobTitle(job({ command: loop }))).toBe(loop);
    expect(jobTitle(job({ agent: true }))).toBe("Agent");
  });

  it("shows a count as a bar, else the state", () => {
    expect(progressLine(p({ done: 14, total: 40, detail: "ingesting" }))).toBe(
      "▰▰▰▱▱▱▱▱ 14/40 · ingesting",
    );
    expect(progressLine(p({ done: 50, total: 40 }))).toBe("▰▰▰▰▰▰▰▰ 40/40");
    expect(progressLine(p({ state: "waiting", detail: "queued" }))).toBe("waiting · queued");
    expect(progressLine(p({ done: 3, total: 4, grew: true, detail: "deploy" }))).toBe(
      "3/4+ · deploy",
    );
  });

  it("counts down to a job's expected end", () => {
    const min = 60_000;
    // A 30-minute recording, 12 minutes in.
    const rec = p({ until: 30 * min, detail: "recording" });
    expect(progressLine(rec, 12 * min, 0)).toBe("▰▰▰▱▱▱▱▱ 18m left · recording");
    expect(progressLine(rec, 33 * min, 0)).toBe("▰▰▰▰▰▰▰▰ over by 3m · recording");
    // Not knowing when it started: just the time left.
    expect(progressLine(rec, 12 * min, null)).toBe("18m left · recording");
    // Timed from when the job gave its end, not when the sidebar first saw it.
    expect(progressLine({ ...rec, since: 0 }, 12 * min, 10 * min)).toBe(
      "▰▰▰▱▱▱▱▱ 18m left · recording",
    );
    // With a count, appended; finished, none; without `now`, as before.
    expect(progressLine(p({ until: 30 * min, done: 2, total: 4 }), 12 * min, 0)).toBe(
      "▰▰▰▰▱▱▱▱ 2/4 · 18m left",
    );
    expect(progressLine(p({ until: 30 * min, state: "done" }), 12 * min, 0)).toBe("done");
    expect(progressLine(rec)).toBe("recording");
  });

  it("times a job and says when its output went quiet", () => {
    const b = { seen_at: 0, output_at: 0 } as Background;
    expect(jobTiming(b, 30_000)).toBe("30s");
    expect(jobTiming(b, 12 * 60_000)).toBe("12m · quiet 12m");
    expect(jobTiming({ ...b, output_at: 11.5 * 60_000 }, 12 * 60_000)).toBe("12m");
    expect(jobTiming({ ...b, seen_at: null }, 1)).toBeNull();
  });
});

describe("answerBody", () => {
  it("drops blank lines", () => {
    expect(answerBody("Done.\n\n• one\n\n• two", null)).toBe("Done.\n• one\n• two");
  });
  it("takes the pinned question off the end", () => {
    expect(answerBody("Fixed the bug.\n\nWant me to push?", "Want me to push?")).toBe(
      "Fixed the bug.",
    );
    expect(answerBody("Fixed it. Want me to push?", "Want me to push?")).toBe("Fixed it.");
    expect(answerBody("Fixed it.\n• Push now?", "Push now?")).toBe("Fixed it.");
  });
  it("keeps the answer when the question isn't at its end", () => {
    expect(answerBody("Push now? Done.", "Push now?")).toBe("Push now? Done.");
  });
});

describe("oneEmoji", () => {
  it("keeps only the last character entered, whole", () => {
    expect(oneEmoji("🚀🐍")).toBe("🐍");
    expect(oneEmoji("👨‍💻")).toBe("👨‍💻");
    expect(oneEmoji("🇦🇺")).toBe("🇦🇺");
    expect(oneEmoji("ACME")).toBe("E");
    expect(oneEmoji("  ")).toBe("");
  });
});

describe("waiting", () => {
  const bg = (awaited: boolean) => ({ awaited, agent: awaited }) as Background;
  it("is ready with background work Claude will act on", () => {
    expect(waiting(session({ status: "idle", background: [bg(true)] }))).toBe(true);
    // A dev server alone isn't waiting on anything.
    expect(waiting(session({ status: "idle", background: [bg(false)] }))).toBe(false);
    expect(waiting(session({ status: "working", background: [bg(true)] }))).toBe(false);
    expect(waiting(session({ status: "idle" }))).toBe(false);
  });
});

describe("modelLabel", () => {
  it("shortens model ids", () => {
    expect(modelLabel("claude-opus-5-5")).toBe("Opus 5.5");
    expect(modelLabel("claude-opus-5-5[1m]")).toBe("Opus 5.5 1M");
    expect(modelLabel("claude-haiku-4-5-20251001")).toBe("Haiku 4.5");
    expect(modelLabel("claude-opus-4-20250514")).toBe("Opus 4");
    expect(modelLabel("claude-fable-5-2")).toBe("Fable 5.2");
    expect(modelLabel("opus")).toBe("opus");
    expect(modelLabel("some-custom-model-x")).toBe("some-custom-model-x");
  });
});
