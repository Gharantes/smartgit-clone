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

/** One row of the Side by Side view: old side left, new side right; a missing side is a gap. */
export type SideRow = { left?: DiffLine; right?: DiffLine };

/** Pairs each run of removed lines with the added lines after it; every other line goes on both sides. */
export function sideBySide(lines: DiffLine[]): SideRow[] {
  const rows: SideRow[] = [];
  let dels: DiffLine[] = [];
  let adds: DiffLine[] = [];
  const flush = () => {
    for (let i = 0; i < Math.max(dels.length, adds.length); i++) rows.push({ left: dels[i], right: adds[i] });
    dels = [];
    adds = [];
  };
  for (const l of lines) {
    if (l.cls === "del") {
      if (adds.length) flush();
      dels.push(l);
    } else if (l.cls === "add") adds.push(l);
    else {
      flush();
      rows.push({ left: l, right: l });
    }
  }
  flush();
  return rows;
}
