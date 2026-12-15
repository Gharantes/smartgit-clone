export type DiffLine = { text: string; cls: "" | "add" | "del" | "hunk" | "file"; old?: number; new?: number };

/** Classifies patch lines and numbers the ones inside hunks, on the old and the new side. */
export function parseDiff(text: string): DiffLine[] {
  let oldN = 0;
  let newN = 0;
  let inHunk = false;
  return text.replace(/\n$/, "").split("\n").map((l): DiffLine => {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(l);
    if (hunk) {
      oldN = Number(hunk[1]);
      newN = Number(hunk[2]);
      inHunk = true;
      return { text: l, cls: "hunk" };
    }
    if (inHunk && l[0] === "+") return { text: l, cls: "add", new: newN++ };
    if (inHunk && l[0] === "-") return { text: l, cls: "del", old: oldN++ };
    if (inHunk && l[0] === " ") return { text: l, cls: "", old: oldN++, new: newN++ };
    if (inHunk && l[0] === "\\") return { text: l, cls: "" };
    inHunk = false;
    const file = l.startsWith("diff ") || l.startsWith("--- ") || l.startsWith("+++ ");
    return { text: l, cls: file ? "file" : "" };
  });
}
