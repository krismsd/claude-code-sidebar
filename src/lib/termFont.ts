/** Terminal window font size: Ctrl+wheel, Ctrl+-/+ and Ctrl+0, as in Windows Terminal (SPEC §3.14). */

export const DEFAULT_FONT_SIZE = 14;
export const MIN_FONT_SIZE = 8;
export const MAX_FONT_SIZE = 36;

export type Zoom = 1 | -1 | "reset";

/** The input that changed the size, for the usage log. */
export type ZoomVia = "key" | "wheel";

export function applyZoom(size: number, zoom: Zoom): number {
  if (zoom === "reset") return DEFAULT_FONT_SIZE;
  return Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, size + zoom));
}

/** The zoom a key press asks for, if any. By character, so it follows the keyboard layout.
 * Ctrl+Shift+- types "_" and so stays Claude Code's undo (^_), as it does in Windows Terminal. */
export function keyZoom(e: {
  key: string;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
}): Zoom | null {
  if (!e.ctrlKey || e.altKey || e.metaKey) return null;
  switch (e.key) {
    case "=":
    case "+":
      return 1;
    case "-":
      return -1;
    case "0":
      return "reset";
    default:
      return null;
  }
}

/** One wheel notch in pixels (Chromium on Windows). */
const NOTCH = 100;

/** Turns Ctrl+wheel deltas into steps: one per notch, however finely a touchpad splits them. */
export function wheelStepper() {
  let acc = 0;
  return (e: { deltaY: number; deltaMode: number }): Zoom | null => {
    // deltaMode 1 is lines (about 40 px each), 2 pages; 0 pixels.
    const dy = e.deltaMode === 1 ? e.deltaY * 40 : e.deltaMode === 2 ? e.deltaY * NOTCH : e.deltaY;
    if (dy === 0) return null;
    if (Math.sign(dy) !== Math.sign(acc)) acc = 0;
    acc += dy;
    if (Math.abs(acc) < NOTCH) return null;
    acc = 0;
    // Wheel up (negative) makes the text bigger.
    return dy < 0 ? 1 : -1;
  };
}
