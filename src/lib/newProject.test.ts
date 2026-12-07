import { describe, expect, it } from "vitest";
import { newProjectPath, projectNameError } from "./newProject";

describe("new project names", () => {
  it("accepts plain folder names", () => {
    for (const ok of ["app", "my-app", "my_app.v2", "2026-scratch", "A"]) {
      expect(projectNameError(ok)).toBeNull();
    }
  });

  it("refuses names that aren't one safe folder", () => {
    for (const bad of ["", ".hidden", "-x", "a b", "a/b", "../x", "x;y", "café", "x".repeat(101)]) {
      expect(projectNameError(bad)).not.toBeNull();
    }
  });
});

describe("new project path", () => {
  it("joins the folder and name", () => {
    expect(newProjectPath("~/dev", "app")).toBe("~/dev/app");
    expect(newProjectPath("~/dev/", "app")).toBe("~/dev/app");
    expect(newProjectPath("/", "app")).toBe("/app");
  });
});
