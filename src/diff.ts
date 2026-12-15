export type DiffLine = { text: string; cls: "" | "add" | "del" | "hunk" | "file"; old?: number; new?: number };

/** Classifies patch lines and numbers the ones inside hunks, on the old and the new side.
 * Combined diffs (conflicts, `@@@`) have one prefix column per parent; old is the first parent. */
export function parseDiff(text: string): DiffLine[] {
  let oldN = 0;
  let newN = 0;
  let parents = 1;
  let inHunk = false;
  return text.replace(/\n$/, "").split("\n").map((l): DiffLine => {
    const hunk = /^(@{2,}) -(\d+)(?:,\d+)?(?: -\d+(?:,\d+)?)* \+(\d+)/.exec(l);
    if (hunk) {
      parents = hunk[1].length - 1;
      oldN = Number(hunk[2]);
      newN = Number(hunk[3]);
      inHunk = true;
      return { text: l, cls: "hunk" };
    }
    if (inHunk && l[0] === "\\") return { text: l, cls: "" };
    const prefix = l.slice(0, parents);
    if (inHunk && prefix.length === parents && /^[ +-]+$/.test(prefix)) {
      // A "-" in any column: the line is gone from the result. Otherwise "+" marks parents it is new to.
      const inNew = !prefix.includes("-");
      const inOld = inNew ? prefix[0] !== "+" : prefix[0] === "-";
      const cls = !inNew ? "del" : prefix.includes("+") ? "add" : "";
      return { text: l, cls, ...(inOld && { old: oldN++ }), ...(inNew && { new: newN++ }) };
    }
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

/** A run of text in a changed line; `changed` when the paired line does not have it. */
export type Segment = { text: string; changed: boolean };

const WORD = /[\p{L}\p{N}_]+|\s+|[^\p{L}\p{N}_\s]/gu;

/** Splits a removed line `a` and its added line `b` into words, spaces and punctuation, and marks
 * the ones the other line lacks (longest common subsequence). Null when the lines are too long. */
export function wordDiff(a: string, b: string): [Segment[], Segment[]] | null {
  const x = a.match(WORD) ?? [];
  const y = b.match(WORD) ?? [];
  // shortcut: very long lines get no word highlight, raise the cap if real diffs miss it.
  if (x.length * y.length > 250_000) return null;
  const common = Array.from({ length: x.length + 1 }, () => new Uint32Array(y.length + 1));
  for (let i = x.length - 1; i >= 0; i--)
    for (let j = y.length - 1; j >= 0; j--)
      common[i][j] = x[i] === y[j] ? common[i + 1][j + 1] + 1 : Math.max(common[i + 1][j], common[i][j + 1]);
  const left: Segment[] = [];
  const right: Segment[] = [];
  const add = (to: Segment[], text: string, changed: boolean) => {
    const last = to[to.length - 1];
    if (last?.changed === changed) last.text += text;
    else to.push({ text, changed });
  };
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) {
      add(left, x[i++], false);
      add(right, y[j++], false);
    } else if (j === y.length || (i < x.length && common[i + 1][j] >= common[i][j + 1])) add(left, x[i++], true);
    else add(right, y[j++], true);
  }
  return [left, right];
}
