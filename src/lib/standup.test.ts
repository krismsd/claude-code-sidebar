import { describe, expect, it } from "vitest";
import { codeSpans, isoDate, periods, standupText, workdaysBefore, type Standup } from "./standup";

describe("standup periods", () => {
  it("skips weekends", () => {
    const mon = new Date(2026, 11, 7, 9, 0); // Monday 7 Dec
    expect(isoDate(workdaysBefore(mon, 1))).toBe("2026-12-04"); // Friday
    expect(isoDate(workdaysBefore(mon, 2))).toBe("2026-12-03");
    const fri = new Date(2026, 11, 4, 9, 0);
    expect(isoDate(workdaysBefore(fri, 1))).toBe("2026-12-03");
    const sun = new Date(2026, 11, 6, 9, 0);
    expect(isoDate(workdaysBefore(sun, 1))).toBe("2026-12-04");
  });

  it("crosses month ends", () => {
    expect(isoDate(workdaysBefore(new Date(2026, 11, 1, 9), 1))).toBe("2026-11-30");
  });

  it("offers the last working day first", () => {
    const p = periods(new Date(2026, 11, 7, 9, 0));
    expect(p.map((x) => x.since)).toEqual(["2026-12-04", "2026-12-03", "2026-12-01", "2026-12-07"]);
    expect(p[3].label).toBe("Today");
  });
});

describe("standup text", () => {
  const s: Standup = {
    since: "2026-12-03",
    sessions: 1,
    commits: 2,
    done: ["Merged PR #12", "Fixed `Modal` focus"],
    next: [],
    blockers: [],
    loose_ends: ["Uncommitted on main: 1 changed file"],
    generated_at: 0,
  };

  it("leaves loose ends out and says there are no blockers", () => {
    expect(standupText(s, "Since Thu 3 Dec")).toBe(
      "Since Thu 3 Dec:\n• Merged PR #12\n• Fixed `Modal` focus\n\nBlockers: none",
    );
  });

  it("includes next and blockers when there are some", () => {
    const t = standupText({ ...s, next: ["Fix coverage"], blockers: ["Review from Sam"] }, "X");
    expect(t).toContain("Next:\n• Fix coverage");
    expect(t).toContain("Blockers:\n• Review from Sam");
  });

  it("splits code spans", () => {
    expect(codeSpans("Fixed `Modal` focus")).toEqual(["Fixed ", "Modal", " focus"]);
  });
});
