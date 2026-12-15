export type FileStatus = { path: string; old_path: string | null; index: string; worktree: string };

const NAMES: Record<string, string> = { M: "Modified", A: "Added", D: "Deleted", R: "Renamed", C: "Copied", T: "Type changed" };
const CONFLICTS = ["DD", "AU", "UD", "UA", "DU", "AA", "UU"];

/** State label for the Files pane and how much of the change is staged. */
export function describe(f: FileStatus): { state: string; staged: "Yes" | "No" | "Partly" } {
  const xy = f.index + f.worktree;
  if (xy === "??") return { state: "Untracked", staged: "No" };
  if (CONFLICTS.includes(xy)) return { state: "Conflict", staged: "No" };
  const state = "ARC".includes(f.index) ? NAMES[f.index] : NAMES[f.worktree] ?? NAMES[f.index] ?? xy;
  const staged = f.index === "." ? "No" : f.worktree === "." ? "Yes" : "Partly";
  return { state, staged };
}
