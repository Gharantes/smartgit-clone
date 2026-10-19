export type GraphCommit = { sha: string; parents: string[] };

/** Lane state around one commit row: which sha each lane is waiting for, above and below the row. */
export type GraphRow = { lane: number; before: (string | null)[]; after: (string | null)[] };

/** Assigns each commit (newest first) to a lane for drawing the commit graph. */
export function layout(commits: GraphCommit[]): GraphRow[] {
  let lanes: (string | null)[] = [];
  return commits.map((c) => {
    const before = lanes;
    let lane = before.indexOf(c.sha);
    if (lane < 0) lane = before.indexOf(null) < 0 ? before.length : before.indexOf(null);

    const after = before.map((s) => (s === c.sha ? null : s));
    after[lane] = c.parents[0] ?? null;
    for (const p of c.parents.slice(1)) {
      if (after.includes(p)) continue;
      const free = after.indexOf(null);
      if (free < 0) after.push(p);
      else after[free] = p;
    }
    while (after.length && after[after.length - 1] === null) after.pop();

    lanes = after;
    return { lane, before, after };
  });
}

/** Lane index each parent edge goes to below the row. */
export function parentLanes(c: GraphCommit, row: GraphRow): number[] {
  return c.parents.map((p, i) => (i === 0 ? row.lane : row.after.indexOf(p)));
}
