import { test } from "node:test";
import assert from "node:assert/strict";
import { parseDiff } from "./diff.ts";

test("numbers hunk lines on both sides and keeps headers unnumbered", () => {
  const patch = [
    "diff --git a/f b/f",
    "--- a/f",
    "+++ b/f",
    "@@ -10,3 +10,3 @@ fn",
    " same",
    "-old",
    "--- was a line starting with --",
    "+new",
    "\\ No newline at end of file",
    "diff --git a/g b/g",
    "",
  ].join("\n");
  assert.deepEqual(parseDiff(patch), [
    { text: "diff --git a/f b/f", cls: "file" },
    { text: "--- a/f", cls: "file" },
    { text: "+++ b/f", cls: "file" },
    { text: "@@ -10,3 +10,3 @@ fn", cls: "hunk" },
    { text: " same", cls: "", old: 10, new: 10 },
    { text: "-old", cls: "del", old: 11 },
    { text: "--- was a line starting with --", cls: "del", old: 12 },
    { text: "+new", cls: "add", new: 11 },
    { text: "\\ No newline at end of file", cls: "" },
    { text: "diff --git a/g b/g", cls: "file" },
  ]);
});

test("untracked file hunk starts at line 1 of the new side", () => {
  const lines = parseDiff("@@ -0,0 +1,2 @@\n+a\n+b\n");
  assert.deepEqual(lines.map((l) => l.new), [undefined, 1, 2]);
});
