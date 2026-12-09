import { useState } from "react";
import { track } from "../lib/track";
import { Menu } from "./Menu";
import type { Session } from "../lib/types";
import { sessionName } from "../lib/format";

interface Props {
  session: Session;
  x: number;
  y: number;
  onClose: () => void;
  onRename: (s: Session, name: string) => void;
  /** Minimise the card to its title bar, or expand it. */
  onMinimize: (s: Session, minimized: boolean) => void;
  /** Move it to the closed section, ending it (and what it runs) if it's running. */
  onRemove: (s: Session) => void;
  /** Kill a stuck session and everything it started; it stays in the list. */
  onForceEnd: (s: Session) => void;
  /** Delete a removed session's card for good. */
  onDelete: (s: Session) => void;
  /** Hide it (detach every terminal) or open it in a Windows Terminal tab (tmux sessions). */
  onAction: (s: Session, action: "hide" | "terminal") => void;
  onMessage: (msg: string) => void;
}

/** Right-click menu for a session: rename, copy its message name or ID, show or hide it, remove it (asking
 * first if that ends work in progress), force-end a stuck one, delete a removed one. */
export function SessionMenu({
  session: s,
  x,
  y,
  onClose,
  onRename,
  onMinimize,
  onRemove,
  onForceEnd,
  onDelete,
  onAction,
  onMessage,
}: Props) {
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(s.user_title ?? sessionName(s));
  const [confirm, setConfirm] = useState<"remove" | "force" | null>(null);
  const closed = s.status === "closed";
  const running = !closed;
  const removed = s.removed === true;
  // Only a running process has one: a resumed session gets a fresh name.
  const peer = running ? s.peer_name : null;
  const copy = (text: string) => {
    navigator.clipboard
      .writeText(text)
      .then(() => onMessage(`Copied ${text}`))
      .catch((e) => onMessage(String(e)));
    onClose();
  };
  // Removing a running session ends it: say what that stops, and ask first.
  const tasks = s.background.length;
  const busy = !running
    ? ""
    : tasks > 0
      ? `Ends it and ${tasks === 1 ? "its background task" : `its ${tasks} background tasks`}`
      : s.status === "working"
        ? "It's still working"
        : s.status === "needs_permission" || s.status === "needs_input"
          ? "It's waiting for you"
          : "";

  return (
    <Menu anchor={{ x, y }} className="session-menu" onClose={onClose}>
      {renaming ? (
        <form
          className="rename"
          onSubmit={(e) => {
            e.preventDefault();
            onRename(s, name);
            onClose();
          }}
        >
          <input
            autoFocus
            value={name}
            onChange={(e) => setName(e.target.value)}
            onFocus={(e) => e.target.select()}
            spellCheck={false}
          />
          <div className="muted small">
            {closed
              ? "Also shown in Claude Code's /resume list."
              : "Written to Claude Code when the session closes."}{" "}
            Empty clears it.
          </div>
        </form>
      ) : (
        <>
          <button onClick={() => setRenaming(true)}>Rename…</button>
          <button
            onClick={() => {
              onMinimize(s, !s.minimized);
              onClose();
            }}
          >
            {s.minimized ? "Expand" : "Minimise"}
          </button>
          {!closed && s.tmux && s.attached && (
            <button
              title="Close its terminal; Claude keeps running in the background"
              onClick={() => {
                onAction(s, "hide");
                onClose();
              }}
            >
              Hide (keep running)
            </button>
          )}
          {!closed && s.tmux && (
            <button
              onClick={() => {
                onAction(s, "terminal");
                onClose();
              }}
            >
              Open in Windows Terminal
            </button>
          )}
          {peer && (
            <button
              title="The name other Claude Code sessions use to send it a message"
              onClick={() => {
                track("copy_peer_name", { sessionId: s.session_id });
                copy(peer);
              }}
            >
              Copy message name
            </button>
          )}
          <button
            title="For claude --resume, or to find its transcript"
            onClick={() => {
              track("copy_session_id", { sessionId: s.session_id });
              copy(s.session_id);
            }}
          >
            Copy session ID
          </button>
          {running && (
            <button
              className={confirm === "force" ? "danger" : ""}
              disabled={s.pid === null}
              title={
                s.pid === null
                  ? "Started with plain claude: its process isn't known"
                  : "For a stuck session: kill it and everything it started now. It stays in the list."
              }
              onClick={() => {
                if (confirm !== "force") return setConfirm("force");
                onForceEnd(s);
                onClose();
              }}
            >
              {confirm === "force" ? "Kill it now?" : "Force end"}
            </button>
          )}
          {!removed && (
            <button
              className={confirm === "remove" ? "danger" : ""}
              title="Move it to the closed section, ending it if it's still running"
              onClick={() => {
                if (busy && confirm !== "remove") return setConfirm("remove");
                onRemove(s);
                onClose();
              }}
            >
              {confirm === "remove" ? `Remove? ${busy}` : "Remove"}
            </button>
          )}
          {removed && closed && (
            <button
              onClick={() => {
                onDelete(s);
                onClose();
              }}
            >
              Delete
            </button>
          )}
        </>
      )}
    </Menu>
  );
}
