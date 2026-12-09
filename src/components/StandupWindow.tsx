import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { track } from "../lib/track";
import { codeSpans, periods, standupText, type Standup } from "../lib/standup";

const params = new URLSearchParams(window.location.search);

interface Slot {
  result?: Standup | null;
  busy?: boolean;
  error?: string | null;
}

function Line({ text }: { text: string }) {
  return <li>{codeSpans(text).map((part, i) => (i % 2 ? <code key={i}>{part}</code> : part))}</li>;
}

function Section({ title, items }: { title: string; items: string[] }) {
  if (!items.length) return null;
  return (
    <>
      <h2>{title}</h2>
      <ul>
        {items.map((x, i) => (
          <Line key={i} text={x} />
        ))}
      </ul>
    </>
  );
}

/** A project's standup update (SPEC §3.20): `index.html?view=standup&root=…&name=…`. */
export function StandupWindow() {
  const [project, setProject] = useState({
    root: params.get("root") ?? "",
    name: params.get("name") ?? "",
  });
  const choices = useMemo(() => periods(new Date()), []);
  const [since, setSince] = useState(choices[0].since);
  /** Per project and period, so a reply that lands after switching goes to its own slot. */
  const [slots, setSlots] = useState<Record<string, Slot>>({});
  const [copied, setCopied] = useState(false);
  const key = `${project.root}|${since}`;
  const { result = null, busy = false, error = null } = slots[key] ?? {};
  const put = (k: string, slot: Slot) => setSlots((all) => ({ ...all, [k]: slot }));

  useEffect(() => {
    const off = listen<[string, string]>("standup-project", (e) => {
      setProject({ root: e.payload[0], name: e.payload[1] });
    });
    return () => {
      off.then((f) => f());
    };
  }, []);

  const make = useCallback((root: string, since: string) => {
    const k = `${root}|${since}`;
    setSlots((all) => ({ ...all, [k]: { ...all[k], busy: true, error: null } }));
    invoke<Standup>("make_standup", { root, since })
      .then((s) => put(k, { result: s }))
      .catch((e) => put(k, { error: String(e) }));
  }, []);

  // Opening the window (or another project or period) shows the last update for it, or asks
  // for one: opening it is the request.
  useEffect(() => {
    if (slots[key]) return;
    let live = true;
    invoke<Standup | null>("cached_standup", { root: project.root, since }).then((s) => {
      if (!live) return;
      if (s) put(key, { result: s });
      else make(project.root, since);
    });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  const label = choices.find((c) => c.since === since)?.label ?? `Since ${since}`;
  const copy = () => {
    if (!result) return;
    track("copy_standup");
    navigator.clipboard.writeText(standupText(result, label)).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };
  const made = result?.generated_at
    ? new Date(result.generated_at * 1000).toLocaleTimeString(undefined, {
        weekday: "short",
        hour: "numeric",
        minute: "2-digit",
      })
    : null;
  const empty = result && !result.sessions && !result.commits;

  return (
    <div className="standup">
      <div className="standup-head">
        <strong>{project.name}</strong>
        <select value={since} onChange={(e) => setSince(e.target.value)} disabled={busy}>
          {choices.map((c) => (
            <option key={c.since + c.label} value={c.since}>
              {c.label}
            </option>
          ))}
        </select>
        <span className="standup-actions">
          <button onClick={copy} disabled={!result || busy || !!empty} title="Copy as text">
            {copied ? "Copied" : "Copy"}
          </button>
          <button
            onClick={() => make(project.root, since)}
            disabled={busy}
            title="Ask Claude again (one Sonnet call)"
          >
            ↻
          </button>
        </span>
      </div>
      <div className="standup-body">
        {busy && <p className="muted">Reading your sessions and asking Claude… (about 10 s)</p>}
        {error && <p className="task-error">{error}</p>}
        {result && !busy && (
          <>
            {empty ? (
              <p className="muted">No sessions or commits in this project for this period.</p>
            ) : (
              <>
                <Section title="Done" items={result.done} />
                <Section title="Next" items={result.next} />
                <Section title="Blockers" items={result.blockers} />
              </>
            )}
            {result.loose_ends.length > 0 && (
              <div className="standup-loose">
                <h2>Loose ends</h2>
                <p className="muted small">From git now. Not copied.</p>
                <ul>
                  {result.loose_ends.map((x, i) => (
                    <Line key={i} text={x} />
                  ))}
                </ul>
              </div>
            )}
            <p className="muted small standup-meta">
              {result.sessions} session{result.sessions === 1 ? "" : "s"}, {result.commits} commit
              {result.commits === 1 ? "" : "s"}
              {made && ` · made ${made}`}
            </p>
          </>
        )}
      </div>
    </div>
  );
}
