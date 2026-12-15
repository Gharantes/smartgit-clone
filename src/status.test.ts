import { test } from "node:test";
import assert from "node:assert/strict";
import { describe } from "./status.ts";

const f = (index: string, worktree: string) => ({ path: "a", old_path: null, index, worktree });

test("labels and staged state", () => {
  assert.deepEqual(describe(f("?", "?")), { state: "Untracked", staged: "No" });
  assert.deepEqual(describe(f("U", "U")), { state: "Conflict", staged: "No" });
  assert.deepEqual(describe(f("A", "A")), { state: "Conflict", staged: "No" });
  assert.deepEqual(describe(f(".", "M")), { state: "Modified", staged: "No" });
  assert.deepEqual(describe(f("M", ".")), { state: "Modified", staged: "Yes" });
  assert.deepEqual(describe(f("M", "M")), { state: "Modified", staged: "Partly" });
  assert.deepEqual(describe(f("A", "M")), { state: "Added", staged: "Partly" });
  assert.deepEqual(describe(f("R", ".")), { state: "Renamed", staged: "Yes" });
  assert.deepEqual(describe(f(".", "D")), { state: "Deleted", staged: "No" });
});
