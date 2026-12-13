import { describe, expect, it } from "vitest";
import {
  applyZoom,
  DEFAULT_FONT_SIZE,
  keyZoom,
  MAX_FONT_SIZE,
  MIN_FONT_SIZE,
  wheelStepper,
} from "./termFont";

const key = (
  k: string,
  mods: Partial<{ ctrlKey: boolean; altKey: boolean; metaKey: boolean }> = {},
) => keyZoom({ key: k, ctrlKey: true, altKey: false, metaKey: false, ...mods });

describe("applyZoom", () => {
  it("steps by one point within the range", () => {
    expect(applyZoom(14, 1)).toBe(15);
    expect(applyZoom(14, -1)).toBe(13);
    expect(applyZoom(MAX_FONT_SIZE, 1)).toBe(MAX_FONT_SIZE);
    expect(applyZoom(MIN_FONT_SIZE, -1)).toBe(MIN_FONT_SIZE);
  });
  it("resets to the default", () => {
    expect(applyZoom(30, "reset")).toBe(DEFAULT_FONT_SIZE);
  });
});

describe("keyZoom", () => {
  it("maps Ctrl+=, Ctrl++, Ctrl+- and Ctrl+0", () => {
    expect(key("=")).toBe(1);
    expect(key("+")).toBe(1);
    expect(key("-")).toBe(-1);
    expect(key("0")).toBe("reset");
  });
  it("leaves other keys and modifiers alone", () => {
    expect(key("_")).toBeNull(); // Ctrl+Shift+-: Claude Code's undo
    expect(key("c")).toBeNull();
    expect(key("-", { ctrlKey: false })).toBeNull();
    expect(key("-", { altKey: true })).toBeNull();
    expect(key("0", { metaKey: true })).toBeNull();
  });
});

describe("wheelStepper", () => {
  it("steps once per mouse notch, up for bigger", () => {
    const step = wheelStepper();
    expect(step({ deltaY: -100, deltaMode: 0 })).toBe(1);
    expect(step({ deltaY: 100, deltaMode: 0 })).toBe(-1);
  });
  it("adds up small touchpad deltas", () => {
    const step = wheelStepper();
    expect(step({ deltaY: -30, deltaMode: 0 })).toBeNull();
    expect(step({ deltaY: -30, deltaMode: 0 })).toBeNull();
    expect(step({ deltaY: -30, deltaMode: 0 })).toBeNull();
    expect(step({ deltaY: -30, deltaMode: 0 })).toBe(1);
    expect(step({ deltaY: -30, deltaMode: 0 })).toBeNull();
  });
  it("starts over when the direction changes", () => {
    const step = wheelStepper();
    expect(step({ deltaY: -90, deltaMode: 0 })).toBeNull();
    expect(step({ deltaY: 90, deltaMode: 0 })).toBeNull();
    expect(step({ deltaY: 10, deltaMode: 0 })).toBe(-1);
  });
  it("handles line deltas", () => {
    const step = wheelStepper();
    expect(step({ deltaY: -3, deltaMode: 1 })).toBe(1);
  });
});
