import { test } from "node:test";
import assert from "node:assert/strict";
import { layout, parentLanes } from "./graph.ts";

test("linear history stays in lane 0", () => {
  const commits = [
    { sha: "c", parents: ["b"] },
    { sha: "b", parents: ["a"] },
    { sha: "a", parents: [] },
  ];
  assert.deepEqual(layout(commits).map((r) => r.lane), [0, 0, 0]);
  assert.deepEqual(layout(commits)[2].after, []);
});

test("merge opens a second lane that closes at the fork point", () => {
  const commits = [
    { sha: "m", parents: ["a2", "b1"] },
    { sha: "b1", parents: ["a1"] },
    { sha: "a2", parents: ["a1"] },
    { sha: "a1", parents: [] },
  ];
  const rows = layout(commits);
  assert.deepEqual(rows.map((r) => r.lane), [0, 1, 0, 0]);
  assert.deepEqual(parentLanes(commits[0], rows[0]), [0, 1]);
  assert.deepEqual(rows[2].after, ["a1", "a1"]);
  assert.deepEqual(rows[3].after, []);
});

test("unrelated branch heads get their own lanes", () => {
  const commits = [
    { sha: "x", parents: ["a"] },
    { sha: "y", parents: ["a"] },
    { sha: "a", parents: [] },
  ];
  assert.deepEqual(layout(commits).map((r) => r.lane), [0, 1, 0]);
});
