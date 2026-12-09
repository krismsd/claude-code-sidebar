import { invoke } from "@tauri-apps/api/core";

/** Log a frontend-only action in the usage event log (SPEC §3.22). Never throws. */
export function track(action: string, ids: { sessionId?: string; root?: string } = {}) {
  invoke("track", { action, sessionId: ids.sessionId ?? null, root: ids.root ?? null }).catch(
    () => {},
  );
}
