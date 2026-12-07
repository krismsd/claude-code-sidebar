import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Recent } from "../lib/types";
import { newProjectPath, projectNameError } from "../lib/newProject";

interface Props {
  /** Roots already in the sidebar: left out of the recents. */
  tracked: Set<string>;
  onClose: () => void;
  onMessage: (msg: string) => void;
}

/** "+" panel: make a new project, or add one from recent ones or any WSL folder (SPEC §3.11). */
export function AddProject({ tracked, onClose, onMessage }: Props) {
  const [recents, setRecents] = useState<Recent[] | null>(null);
  const [path, setPath] = useState("");
  const [dir, setDir] = useState("~/dev");
  const [name, setName] = useState("");
  const [git, setGit] = useState(true);
  const [start, setStart] = useState(true);
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    invoke<Recent[]>("recent_projects")
      .then(setRecents)
      .catch((e) => {
        setRecents([]);
        onMessage(String(e));
      });
    invoke<string>("projects_dir")
      .then(setDir)
      .catch(() => {});
  }, [onMessage]);

  const add = async (p: string) => {
    try {
      const name = await invoke<string>("track_project", { path: p });
      onMessage(`Added ${name}. Use its + to start a session.`);
      onClose();
    } catch (e) {
      onMessage(String(e));
    }
  };
  const fresh = recents?.filter((r) => !tracked.has(r.path)) ?? null;

  const browse = async () => {
    const picked = await invoke<string | null>("pick_folder");
    if (picked) setPath(picked);
  };

  const trimmed = name.trim();
  const nameError = trimmed ? projectNameError(trimmed) : null;
  const create = async () => {
    if (busy || !trimmed || nameError) return;
    setBusy(true);
    try {
      const made = await invoke<string>("create_project", {
        name: trimmed,
        git,
        start,
        prompt: start ? prompt : "",
      });
      onMessage(start ? `Created ${made} and started a session.` : `Created ${made}.`);
      onClose();
    } catch (e) {
      onMessage(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="new-session">
      <div className="new-session-head">
        <span>New project</span>
        <button className="x" onClick={onClose} title="Close">
          ✕
        </button>
      </div>
      <form
        className="new-project"
        onSubmit={(e) => {
          e.preventDefault();
          create();
        }}
      >
        <div className="other">
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Name"
            spellCheck={false}
            autoFocus
          />
          <button type="submit" disabled={busy || !trimmed || nameError !== null}>
            {busy ? "Creating…" : "Create"}
          </button>
        </div>
        <p className={`small new-project-path ${nameError ? "error" : "muted"}`}>
          {nameError ?? newProjectPath(dir, trimmed || "…")}
        </p>
        <label className="small">
          <input type="checkbox" checked={git} onChange={(e) => setGit(e.target.checked)} /> git
          init
        </label>
        <label className="small">
          <input type="checkbox" checked={start} onChange={(e) => setStart(e.target.checked)} />{" "}
          Start a session
        </label>
        {start && (
          <textarea
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                create();
              }
            }}
            placeholder="What's it for? (optional first prompt)"
            rows={3}
          />
        )}
      </form>

      <div className="new-session-head add-existing">
        <span>Add an existing project</span>
      </div>
      {fresh === null && <p className="muted small">Loading recent projects…</p>}
      {fresh?.length === 0 && (
        <p className="muted small">No other recent projects. Pick a folder below.</p>
      )}
      <ul className="recents">
        {fresh?.map((r) => (
          <li key={r.path}>
            <button onClick={() => add(r.path)} title={r.path}>
              <span className="dot" style={{ background: r.color }} />
              <span className="recent-name">{r.name}</span>
              <span className="muted small recent-path">{r.path}</span>
            </button>
          </li>
        ))}
      </ul>
      <form
        className="other"
        onSubmit={(e) => {
          e.preventDefault();
          if (path.trim()) add(path.trim());
        }}
      >
        <input
          value={path}
          onChange={(e) => setPath(e.target.value)}
          placeholder="Folder: /home/you/dev/project"
          spellCheck={false}
        />
        <button type="button" onClick={browse} title="Browse…">
          …
        </button>
        <button type="submit" disabled={!path.trim()}>
          Add
        </button>
      </form>
    </div>
  );
}
