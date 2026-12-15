import { test } from "node:test";
import assert from "node:assert/strict";
import { parseDiff, sideBySide, wordDiff } from "./diff.ts";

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

test("side by side pairs removed with added lines and leaves gaps for the rest", () => {
  const rows = sideBySide(parseDiff("@@ -1,5 +1,4 @@\n ctx\n-a\n-b\n-c\n+A\n ctx2\n+new\n"));
  const show = (l?: { text: string }) => l?.text ?? null;
  assert.deepEqual(
    rows.map((r) => [show(r.left), show(r.right)]),
    [
      ["@@ -1,5 +1,4 @@", "@@ -1,5 +1,4 @@"],
      [" ctx", " ctx"],
      ["-a", "+A"],
      ["-b", null],
      ["-c", null],
      [" ctx2", " ctx2"],
      [null, "+new"],
    ],
  );
});

test("combined conflict diff gets colors, first-parent and result line numbers", () => {
  const lines = parseDiff(
    ["diff --cc a.txt", "@@@ -1,3 -1,3 +1,7 @@@", "  1", "++<<<<<<< HEAD", " +M", "++=======", "+ O", "++>>>>>>> o", "- x", "  3", ""].join("\n"),
  );
  assert.deepEqual(
    lines.slice(2).map((l) => [l.cls, l.old ?? null, l.new ?? null]),
    [
      ["", 1, 1],
      ["add", null, 2],
      ["add", 2, 3],
      ["add", null, 4],
      ["add", null, 5],
      ["add", null, 6],
      ["del", 3, null],
      ["", 4, 7],
    ],
  );
});

test("wordDiff marks the words each line lacks", () => {
  assert.deepEqual(wordDiff("const timeout = 30;", "const delay = 45;"), [
    [
      { text: "const ", changed: false },
      { text: "timeout", changed: true },
      { text: " = ", changed: false },
      { text: "30", changed: true },
      { text: ";", changed: false },
    ],
    [
      { text: "const ", changed: false },
      { text: "delay", changed: true },
      { text: " = ", changed: false },
      { text: "45", changed: true },
      { text: ";", changed: false },
    ],
  ]);
  assert.deepEqual(wordDiff("a b", "a b c"), [[{ text: "a b", changed: false }], [{ text: "a b", changed: false }, { text: " c", changed: true }]]);
  assert.deepEqual(wordDiff("", "não"), [[], [{ text: "não", changed: true }]]);
  assert.equal(wordDiff("w ".repeat(400), "w ".repeat(400)), null);
});
