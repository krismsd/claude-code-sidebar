// "New project" (SPEC §3.11). Mirrors actions::check_project_name in src-tauri, which has the
// final say; this only gives feedback while typing.

/** Why a name can't be a new project's folder, or null if it can. */
export function projectNameError(name: string): string | null {
  if (name === "") return "Give the project a name";
  if (name.length > 100) return "That name is too long";
  if (name.startsWith(".") || name.startsWith("-")) return "A project name can't start with . or -";
  if (!/^[A-Za-z0-9._-]+$/.test(name))
    return "Use only letters, digits, . _ and - in a project name";
  return null;
}

/** Where the project will be made: the projects folder (as configured, `~` kept) plus the name. */
export function newProjectPath(dir: string, name: string): string {
  return `${dir.replace(/\/+$/, "") || "/"}${dir === "/" ? "" : "/"}${name}`;
}
