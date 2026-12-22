import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { layout, parentLanes, type GraphCommit, type GraphRow } from "./graph.ts";
import { describe, type FileStatus } from "./status.ts";
import { parseDiff, sideBySide, wordDiff, type DiffLine, type Segment } from "./diff.ts";

type Commit = { sha: string; parents: string[]; author: string; time: number; subject: string; refs: string[] };
type Branch = {
  name: string;
  kind: "heads" | "remotes" | "tags";
  sha: string;
  current: boolean;
  upstream: string;
  ahead: number;
  behind: number;
};
/** A saved stash; `untracked` is the commit holding its untracked files. */
type Stash = { name: string; sha: string; untracked: string | null; message: string };

const LANE_W = 14;
const ROW_H = 24;
const COLORS = ["#4e8ef7", "#e5534b", "#3fb950", "#d29922", "#a371f7", "#db61a2", "#39c5cf"];

const $ = <T extends HTMLElement>(sel: string) => document.querySelector<T>(sel)!;
let repo = "";
let selected = "";
let files: FileStatus[] = [];
/** File selected in the Files pane, if any. */
let selectedFile: FileStatus | null = null;
/** Files in the Files pane, in row order, and the paths selected there. */
let listed: FileStatus[] = [];
let pickedPaths = new Set<string>();
/** Row a Shift+click range starts from. */
let anchor = -1;
/** `selected` value for the Working Tree row. */
const WORKTREE = "worktree";
let branchList: Branch[] = [];
/** True while a pull or push runs. */
let busy = false;
let stashList: Stash[] = [];
/** Repo whose pull or push is running and can be stopped, else empty. */
let stoppable = "";
/** "rebasing", "merging", "cherry-picking" or "reverting" while git waits for conflicts to be resolved, else empty. */
let opState = "";

function setStatus(text: string) {
  const status = $("#status");
  status.textContent = text;
  status.title = text;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** Draws one row of the commit graph as an SVG. */
function graphCell(c: GraphCommit, row: GraphRow, width: number): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("width", String(width));
  svg.setAttribute("height", String(ROW_H));
  const x = (lane: number) => lane * LANE_W + LANE_W / 2;
  const mid = ROW_H / 2;
  const line = (x1: number, y1: number, x2: number, y2: number, lane: number) => {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", `M${x1} ${y1} C${x1} ${(y1 + y2) / 2} ${x2} ${(y1 + y2) / 2} ${x2} ${y2}`);
    p.setAttribute("stroke", COLORS[lane % COLORS.length]);
    p.setAttribute("fill", "none");
    p.setAttribute("stroke-width", "2");
    svg.append(p);
  };

  row.before.forEach((s, i) => {
    if (s === c.sha) line(x(i), 0, x(row.lane), mid, i);
    else if (s !== null) line(x(i), 0, x(i), ROW_H, i);
  });
  parentLanes(c, row).forEach((j) => line(x(row.lane), mid, x(j), ROW_H, j));

  const dot = document.createElementNS(ns, "circle");
  dot.setAttribute("cx", String(x(row.lane)));
  dot.setAttribute("cy", String(mid));
  dot.setAttribute("r", "4");
  dot.setAttribute("fill", COLORS[row.lane % COLORS.length]);
  svg.append(dot);
  return svg;
}


function renderBranches(branches: Branch[], stashes: Stash[]) {
  const nav = $("#branches");
  const add = el("button", "ref", "New branch…");
  add.addEventListener("click", () => openBranchDialog("HEAD"));
  nav.replaceChildren(add);
  const groups: [Branch["kind"], string][] = [["heads", "Local branches"], ["remotes", "Remote branches"], ["tags", "Tags"]];
  for (const [kind, title] of groups) {
    const items = branches.filter((b) => b.kind === kind);
    if (!items.length) continue;
    nav.append(el("h2", undefined, title));
    const ul = el("ul");
    for (const b of items) {
      const counts = (b.ahead ? ` ↑${b.ahead}` : "") + (b.behind ? ` ↓${b.behind}` : "");
      const btn = el("button", b.current ? "ref current" : "ref", b.current ? `▶ ${b.name}${counts}` : b.name);
      if (b.current) btn.setAttribute("aria-current", "true");
      if (counts) btn.title = `${b.ahead} ahead, ${b.behind} behind ${b.upstream}`;
      btn.addEventListener("click", () => selectCommit(b.sha, true));
      if (kind !== "tags" && !b.current) btn.addEventListener("dblclick", () => switchBranch(b));
      const li = el("li");
      li.append(btn);
      ul.append(li);
    }
    nav.append(ul);
  }
  if (!stashes.length) return;
  nav.append(el("h2", undefined, "Stashes"));
  const ul = el("ul");
  for (const st of stashes) {
    const btn = el("button", "ref", st.message);
    btn.dataset.stash = st.sha;
    btn.title = `${st.name}: ${st.message}`;
    btn.addEventListener("click", () => selectCommit(st.sha));
    btn.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      selectCommit(st.sha);
      showMenu(e, btn, [["Apply Stash…", () => applyStash(st)], ["Drop Stash…", () => dropStash(st)]]);
    });
    const li = el("li");
    li.append(btn);
    ul.append(li);
  }
  nav.append(ul);
}

/** SmartGit's Apply Stash dialog: Apply, or Apply & Drop, optionally restoring the index. */
async function applyStash(st: Stash) {
  const dialog = $<HTMLDialogElement>("#stash-dialog");
  $("#stash-title").textContent = st.name === "stash@{0}" ? "Apply the latest saved stash" : "Apply a previously saved stash";
  $("#stash-message").textContent = st.message;
  $<HTMLInputElement>("#stash-index").checked = false;
  dialog.returnValue = "";
  dialog.showModal();
  await new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
  if (dialog.returnValue !== "apply" && dialog.returnValue !== "drop") return;
  const drop = dialog.returnValue === "drop";
  try {
    await invoke("apply_stash", { repo, name: st.name, sha: st.sha, index: $<HTMLInputElement>("#stash-index").checked, drop });
    await refresh();
    setStatus(drop ? "Applied and dropped stash" : "Applied stash");
  } catch (e) {
    await refresh();
    setStatus(String(e));
  }
}

/** Deletes a stash after SmartGit's question. */
async function dropStash(st: Stash) {
  if (!(await askOp("Do you want to drop the selected stash?", "The stashed changes will be lost.", "Drop Stash"))) return;
  try {
    await invoke("drop_stash", { repo, name: st.name, sha: st.sha });
    await refresh();
    setStatus("Dropped stash");
  } catch (e) {
    setStatus(String(e));
  }
}

/** Opens the New branch dialog for a branch starting at `start` (HEAD or a commit id). */
function openBranchDialog(start: string) {
  const dialog = $<HTMLDialogElement>("#branch-dialog");
  dialog.dataset.start = start;
  $("#branch-start").textContent = start === "HEAD" ? "HEAD" : start.slice(0, 8);
  $<HTMLInputElement>("#branch-name").value = "";
  dialog.returnValue = "";
  dialog.showModal();
}

async function createBranch(name: string, start: string, checkout: boolean) {
  try {
    await invoke("create_branch", { repo, name, start, checkout });
    await refresh();
    setStatus(checkout ? `Switched to new branch ${name}` : `Created branch ${name}`);
  } catch (e) {
    setStatus(String(e));
  }
}

async function switchBranch(b: Branch) {
  if (b.kind === "remotes") return checkoutRemote(b);
  try {
    await invoke("switch_branch", { repo, name: b.name });
    await refresh();
    setStatus(`Switched to ${b.name}`);
  } catch (e) {
    setStatus(String(e));
  }
}

/** SmartGit's Check Out dialog for a remote branch: use the local branch of the same name
 * (optionally fast-forwarded), create a local branch, or check out the commit read-only. */
async function checkoutRemote(b: Branch) {
  let remotes: string[] = [];
  try {
    remotes = await invoke<string[]>("remotes", { repo });
  } catch {}
  const remote = remoteOf(b.name, remotes);
  const short = b.name.slice(remote.length + 1);
  const local = branchList.some((l) => l.kind === "heads" && l.name === short);
  let [ahead, behind] = [0, 0];
  if (local) {
    try {
      [ahead, behind] = await invoke<[number, number]>("ahead_behind", { repo, local: short, remote: b.name });
    } catch {}
  }
  const dialog = $<HTMLDialogElement>("#checkout-dialog");
  for (const s of dialog.querySelectorAll(".co-remote")) s.textContent = b.name;
  for (const s of dialog.querySelectorAll(".co-local")) s.textContent = short;
  $("#co-local-row").hidden = !local;
  $("#co-ff-row").hidden = !(local && behind > 0 && ahead === 0);
  $("#co-warning").textContent = !local || !behind ? ""
    : ahead ? `Local branch '${short}' is diverged from checkout target '${b.name}'.`
    : `Local branch '${short}' is behind checkout target '${b.name}'.`;
  const name = $<HTMLInputElement>("#co-name");
  const track = $<HTMLInputElement>("#co-track");
  name.value = short;
  track.checked = true;
  dialog.querySelector<HTMLInputElement>(`input[name=co][value=${local ? "local" : "create"}]`)!.checked = true;
  updateCheckoutDialog();
  let action: string;
  // An existing branch name is only replaced after SmartGit's question; Cancel reopens the dialog.
  for (;;) {
    dialog.returnValue = "";
    dialog.showModal();
    await new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
    if (dialog.returnValue !== "ok") return;
    action = dialog.querySelector<HTMLInputElement>("input[name=co]:checked")!.value;
    const taken = action === "create" && branchList.some((l) => l.kind === "heads" && l.name === name.value.trim());
    if (!taken) break;
    if (await askOp(`The branch '${name.value.trim()}' already exists. Do you want to overwrite it?`,
      "Click 'Cancel' to choose a different branch name.", "Overwrite")) {
      action = "overwrite";
      break;
    }
  }
  try {
    await invoke("checkout_remote", { repo, remote: b.name, action, name: name.value.trim(), track: track.checked });
    await refresh();
    setStatus(action === "detached" ? `Checked out ${b.name} (no branch)` : `Switched to ${action === "create" || action === "overwrite" ? name.value.trim() : short}`);
  } catch (e) {
    setStatus(String(e));
  }
}

/** Name and Track only apply to "Create local branch", which needs a name. */
function updateCheckoutDialog() {
  const create = $<HTMLInputElement>("input[name=co][value=create]").checked;
  $<HTMLInputElement>("#co-name").disabled = $<HTMLInputElement>("#co-track").disabled = !create;
  $<HTMLButtonElement>("#co-ok").disabled = create && !$<HTMLInputElement>("#co-name").value.trim();
}

function updateRemoteButtons() {
  $<HTMLButtonElement>("#pull").disabled = $<HTMLButtonElement>("#push").disabled = busy || !repo;
  $<HTMLButtonElement>("#op-continue").disabled = $<HTMLButtonElement>("#op-abort").disabled = busy;
  $("#stop").hidden = !stoppable || stoppable !== repo;
}

/** Runs a pull or push with Pull/Push disabled, then refreshes and shows the result or git's error.
 * With `canStop`, shows git's progress and a Stop button meanwhile. */
async function remoteOp(running: string, run: () => Promise<string>, canStop = false) {
  const target = repo;
  busy = true;
  if (canStop) stoppable = target;
  updateRemoteButtons();
  setStatus(running);
  let result: string;
  try {
    result = await run();
  } catch (e) {
    result = String(e);
  }
  dropPrompts();
  busy = false;
  stoppable = "";
  updateRemoteButtons();
  if (target !== repo) return;
  await refresh();
  setStatus(result);
}

/** Pulls; if git config says rebase and a local merge commit would be rebased, asks first, like SmartGit. */
async function pullCurrent() {
  let merge = false;
  try {
    const sha = await invoke<string | null>("pull_merge_commit", { repo });
    if (sha) {
      const dialog = $<HTMLDialogElement>("#pull-dialog");
      $("#pull-merge-sha").textContent = sha;
      dialog.returnValue = "";
      dialog.showModal();
      await new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
      if (dialog.returnValue !== "merge" && dialog.returnValue !== "rebase") return;
      merge = dialog.returnValue === "merge";
    }
  } catch (e) {
    return setStatus(String(e));
  }
  const pull = async () => (await invoke<string>("pull", { repo, merge })).trim() || "Pulled";
  remoteOp("Pulling…", async () => {
    try {
      return await pull();
    } catch (e) {
      if (e === "Stopped") throw e;
      // Untracked files the upstream branch also has block the pull; offer to stash them and retry.
      const blocking = await invoke<string[]>("blocking_untracked", { repo }).catch(() => []);
      if (!blocking.length || !(await askStashUntracked(blocking))) throw e;
      await invoke("stash_untracked", { repo, paths: blocking });
      return `${await pull()} (untracked files saved to a stash)`;
    }
  }, true);
}

/** SmartGit's "save untracked files to a stash and retry Pull?" question; true for Save Stash. */
async function askStashUntracked(paths: string[]): Promise<boolean> {
  const dialog = $<HTMLDialogElement>("#untracked-dialog");
  $("#untracked-list").replaceChildren(...paths.map((p) => el("li", undefined, p)));
  dialog.returnValue = "";
  dialog.showModal();
  await new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
  return dialog.returnValue === "stash";
}

/** Pushes the current branch; one without upstream goes to the only remote, or the one picked in a dialog. */
async function pushCurrent() {
  const cur = branchList.find((b) => b.current);
  let remote: string | undefined;
  if (cur) {
    let list: string[];
    try {
      list = await invoke<string[]>("remotes", { repo });
    } catch (e) {
      return setStatus(String(e));
    }
    // Choosing among several remotes already asks; every other push is confirmed like SmartGit.
    const picked = !cur.upstream && list.length > 1;
    if (!cur.upstream) {
      if (!list.length) return setStatus("No remote to push to");
      remote = picked ? await askRemote(cur.name, list) : list[0];
      if (!remote) return;
    }
    if (!picked && !(await confirmPush(cur.name, remote ?? remoteOf(cur.upstream, list)))) return;
  }
  remoteOp("Pushing…", async () => {
    await invoke("push", { repo, remote: remote ?? null });
    return remote ? `Pushed ${cur!.name} to ${remote}` : "Pushed";
  }, true);
}

/** SmartGit's "Do you want to push branch 'X'?"; true for Push. "Don't show again" is remembered. */
async function confirmPush(branch: string, remote: string): Promise<boolean> {
  try {
    if (localStorage.getItem("confirmPush") === "no") return true;
  } catch {}
  const dialog = $<HTMLDialogElement>("#push-dialog");
  $("#push-branch").textContent = branch;
  $("#push-remote").textContent = remote;
  $<HTMLInputElement>("#push-dont-ask").checked = false;
  dialog.returnValue = "";
  dialog.showModal();
  await new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
  const ok = dialog.returnValue === "push";
  if (ok && $<HTMLInputElement>("#push-dont-ask").checked) {
    try { localStorage.setItem("confirmPush", "no"); } catch {}
  }
  return ok;
}

/** Saved "Don't show again" answers; Preferences can bring the questions back. */
const CONFIRM_KEYS = ["confirmPush", "confirmContinueRebase", "confirmContinueMerge", "confirmContinueCherry-Pick", "confirmContinueRevert"];

async function openPreferences() {
  const dialog = $<HTMLDialogElement>("#prefs-dialog");
  $<HTMLInputElement>("#prefs-restore").checked = false;
  dialog.returnValue = "";
  dialog.showModal();
  await new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
  if (dialog.returnValue !== "ok" || !$<HTMLInputElement>("#prefs-restore").checked) return;
  try {
    for (const key of CONFIRM_KEYS) localStorage.removeItem(key);
  } catch {}
  setStatus("Confirmation dialogs restored");
}

/** Shows the rebase or merge bar above the log while one waits for conflicts to be resolved. */
function renderOpBar(state: string) {
  opState = state;
  $("#op-bar").hidden = !state;
  $("#op-text").textContent = `Your working tree is in '${state}' state.`;
}

/** Asks with the shared question dialog; true for the OK button. With `dontAsk`, offers "Don't show again"
 * and remembers it under that key. Without `ok`, only shows the message. */
async function askOp(title: string, message: string, ok: string | null, dontAsk?: string): Promise<boolean> {
  try {
    if (dontAsk && localStorage.getItem(dontAsk) === "no") return true;
  } catch {}
  const dialog = $<HTMLDialogElement>("#op-dialog");
  $("#op-title").textContent = title;
  $("#op-message").textContent = message;
  $("#op-dont-ask-label").hidden = !dontAsk;
  $<HTMLInputElement>("#op-dont-ask").checked = false;
  $("#op-ok").textContent = ok ?? "OK";
  $("#op-cancel").hidden = !ok;
  dialog.returnValue = "";
  dialog.showModal();
  await new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
  const yes = dialog.returnValue === "ok";
  if (yes && dontAsk && $<HTMLInputElement>("#op-dont-ask").checked) {
    try { localStorage.setItem(dontAsk, "no"); } catch {}
  }
  return yes && !!ok;
}

/** Names and SmartGit's Abort question for each state the bar shows. */
const OPS: Record<string, { op: string; Op: string; abortTitle: string; abortText: string }> = {
  rebasing: {
    op: "rebase", Op: "Rebase", abortTitle: "Do you want to abort the rebasing?",
    abortText: "Your working tree is in 'rebasing' state. You may abort rebasing.\n\nAborting will clean any local modification (by invoking 'git rebase --abort')!",
  },
  merging: {
    op: "merge", Op: "Merge", abortTitle: "Do you want to abort the current merge?",
    abortText: "Your working tree is in 'merging' state. You may abort it to get out of this state and freshly start over with the merge afterwards.\n\nAborting will try to reconstruct the pre-merge state (by invoking 'git merge --abort')!",
  },
  "cherry-picking": {
    op: "cherry-pick", Op: "Cherry-Pick", abortTitle: "Do you want to abort the current cherry-pick?",
    abortText: "Your working tree is in 'cherry-picking' state. You may abort it to get out of this state and freshly start over with the cherry-picking afterwards.\n\nAborting will clean any local modification (by invoking 'git cherry-pick --abort')!",
  },
  reverting: {
    op: "revert", Op: "Revert", abortTitle: "Do you want to abort the current revert?",
    abortText: "Your working tree is in 'reverting' state. You may abort it to get out of this state and freshly start over with the revert afterwards.\n\nAborting will clean any local modification (by invoking 'git revert --abort')!",
  },
};

/** Continues or aborts the rebase, merge, cherry-pick or revert, after SmartGit's confirmation. */
async function finishOp(abort: boolean) {
  const { op, Op, abortTitle, abortText } = OPS[opState] ?? OPS.merging;
  if (abort) {
    if (!(await askOp(abortTitle, abortText, `Abort ${Op}`))) return;
  } else {
    if (files.some((f) => describe(f).state === "Conflict")) {
      await askOp(`Can't continue ${op} with conflicts.`, `Please resolve all conflicts before continuing the ${op}.`, null);
      return;
    }
    const ok = await askOp(`Do you want to continue the ${op}?`,
      `Continue the ${op} operation after having resolved all conflicts.`, `Continue ${Op}`, `confirmContinue${Op}`);
    if (!ok) return;
  }
  remoteOp(abort ? `Aborting ${op}…` : `Continuing ${op}…`, async () => {
    await invoke("finish_operation", { repo, abort });
    return abort ? `${Op} aborted` : `${Op} continued`;
  });
}

/** Remote part of a remote branch name like `origin/dev`, using the longest matching remote. */
function remoteOf(branch: string, remotes: string[]): string {
  return remotes.filter((r) => branch.startsWith(`${r}/`)).sort((x, y) => y.length - x.length)[0] ?? branch.split("/")[0];
}

/** Asks which remote to push `branch` to; undefined on Cancel or Escape. */
function askRemote(branch: string, list: string[]): Promise<string | undefined> {
  const dialog = $<HTMLDialogElement>("#remote-dialog");
  const select = $<HTMLSelectElement>("#remote-select");
  $("#remote-branch").textContent = branch;
  select.replaceChildren(...list.map((r) => el("option", undefined, r)));
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise((resolve) =>
    dialog.addEventListener("close", () => resolve(dialog.returnValue === "push" ? select.value : undefined), { once: true }),
  );
}

/** Password and other prompts from git or ssh, oldest first; the first one is on screen. */
const prompts: { id: number; prompt: string }[] = [];

/** Shows the next prompt unless one is already open; passwords and passphrases are masked. */
function nextPrompt() {
  const dialog = $<HTMLDialogElement>("#askpass-dialog");
  if (dialog.open || !prompts.length) return;
  const input = $<HTMLInputElement>("#askpass-input");
  $("#askpass-prompt").textContent = prompts[0].prompt;
  input.type = /password|passphrase/i.test(prompts[0].prompt) ? "password" : "text";
  input.value = "";
  dialog.returnValue = "";
  dialog.showModal();
}

/** Closes the password dialog and answers queued prompts as cancelled: the git that asked has ended. */
function dropPrompts() {
  const dialog = $<HTMLDialogElement>("#askpass-dialog");
  for (const { id } of prompts.splice(dialog.open ? 1 : 0)) invoke("askpass_answer", { id, answer: null });
  if (dialog.open) dialog.close("cancel");
}

/** Element the open menu belongs to; Escape puts focus back on it. */
let menuOpener: HTMLElement | null = null;

/** Shows a right-click menu for `anchor`: at the mouse, or below `anchor` when opened from the
 * keyboard (Menu key, Shift+F10). Arrow keys move in it; a click elsewhere, Escape or Tab close it. */
function showMenu(e: MouseEvent, anchor: HTMLElement, items: [string, () => void][]) {
  const menu = $("#menu");
  menu.replaceChildren(
    ...items.map(([label, run]) => {
      const b = el("button", undefined, label);
      b.setAttribute("role", "menuitem");
      b.addEventListener("click", () => {
        menu.hidden = true;
        run();
      });
      return b;
    }),
  );
  const r = anchor.getBoundingClientRect();
  const atMouse = e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom;
  menu.style.left = `${atMouse ? e.clientX : r.left + 16}px`;
  menu.style.top = `${atMouse ? e.clientY : r.bottom}px`;
  menuOpener = anchor;
  menu.hidden = false;
  menu.querySelector("button")?.focus();
}

/** Log on screen and its graph layout (row 0 is the Working Tree when shown), so an unchanged log is not redrawn. */
let drawn: { commits: Commit[]; worktree: GraphCommit | null; rows: GraphRow[]; width: number } | null = null;

const sameLog = (a: Commit[], b: Commit[]) =>
  a.length === b.length && a.every((c, i) => c.sha === b[i].sha && c.refs.join() === b[i].refs.join());

/** Draws the log; if it is unchanged since the last draw, only the Working Tree row is redrawn. */
function renderCommits(commits: Commit[], files: FileStatus[]) {
  const tbody = $("#commits tbody");
  // The Working Tree is drawn as a commit whose parent is HEAD, so its line runs down to HEAD.
  const head = commits.find(isHead);
  const worktree = files.length ? { sha: WORKTREE, parents: head ? [head.sha] : [] } : null;
  if (drawn && !drawn.worktree === !worktree && sameLog(drawn.commits, commits)) {
    if (worktree) tbody.querySelector("tr.worktree")!.replaceWith(worktreeRow(worktree, drawn.rows[0], files, drawn.width));
    return;
  }
  const all = worktree ? [worktree, ...commits] : commits;
  const rows = layout(all);
  const lanes = Math.max(1, ...rows.map((r) => Math.max(r.before.length, r.after.length, r.lane + 1)));
  const width = Math.min(lanes, 20) * LANE_W;
  drawn = { commits, worktree, rows, width };
  const commitRows = worktree ? rows.slice(1) : rows;
  tbody.replaceChildren(
    ...(worktree ? [worktreeRow(worktree, rows[0], files, width)] : []),
    ...commits.map((c, i) => {
      const tr = el("tr");
      tr.dataset.sha = c.sha;
      tr.tabIndex = 0;
      const graph = el("td", "graph");
      graph.append(graphCell(c, commitRows[i], width));
      const msg = el("td", "subject");
      for (const r of c.refs) msg.append(el("span", r.startsWith("tag: ") ? "badge tag" : "badge", r));
      msg.append(c.subject);
      tr.append(graph, msg, el("td", "author", c.author), el("td", "date", new Date(c.time * 1000).toLocaleString()));
      return tr;
    }),
  );
}

const isHead = (c: Commit) => c.refs.some((r) => r === "HEAD" || r.startsWith("HEAD -> "));

/** "Working Tree (N changed)" row above the commits, with a yellow dot. */
function worktreeRow(worktree: GraphCommit, row: GraphRow, files: FileStatus[], width: number): HTMLElement {
  const tr = el("tr", "worktree");
  tr.dataset.sha = WORKTREE;
  tr.tabIndex = 0;
  const graph = el("td", "graph");
  const svg = graphCell(worktree, row, width);
  svg.querySelector("circle")!.setAttribute("fill", "#d29922");
  graph.append(svg);
  tr.append(graph, el("td", "subject", `Working Tree (${files.length} changed)`), el("td"), el("td"));
  return tr;
}

function markSelected(sha: string, scroll = false) {
  for (const tr of document.querySelectorAll("#commits tr.selected")) tr.classList.remove("selected");
  const tr = document.querySelector<HTMLElement>(`#commits tr[data-sha="${sha}"]`);
  tr?.classList.add("selected");
  if (scroll) tr?.scrollIntoView({ block: "center" });
  for (const b of document.querySelectorAll<HTMLElement>("#branches [data-stash]")) b.classList.toggle("selected", b.dataset.stash === sha);
}

/** Fills the Files pane; selected files stay selected if they are still in `list`. */
function renderFiles(list: FileStatus[]) {
  listed = list;
  const keep = new Set(list.filter((f) => pickedPaths.has(f.path)).map((f) => f.path));
  $("#files tbody").replaceChildren(
    ...list.map((f, i) => {
      const { state, staged } = describe(f);
      const tr = el("tr");
      tr.tabIndex = 0;
      tr.addEventListener("click", (e) => clickFile(i, e));
      const name = el("td", "name", f.path);
      name.title = f.old_path ? `${f.old_path} → ${f.path}` : f.path;
      tr.append(name, el("td", "state", state), el("td", "staged", selected === WORKTREE ? staged : ""));
      return tr;
    }),
  );
  if (keep.size) return pickFiles(keep);
  pickedPaths = new Set();
  selectedFile = null;
  anchor = -1;
  updateStageButtons([]);
}

/** Click selects one file, Ctrl+click adds or removes one, Shift+click (or Shift+Arrow) selects a range. */
function clickFile(i: number, e: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }) {
  const path = listed[i].path;
  if (e.shiftKey && anchor >= 0) {
    const [from, to] = [Math.min(anchor, i), Math.max(anchor, i)];
    return pickFiles(new Set(listed.slice(from, to + 1).map((f) => f.path)));
  }
  anchor = i;
  if (!(e.ctrlKey || e.metaKey)) return pickFiles(new Set([path]));
  const next = new Set(pickedPaths);
  if (!next.delete(path)) next.add(path);
  pickFiles(next);
}

/** Marks the selected files; one shows its diff, several show none. */
function pickFiles(paths: Set<string>) {
  pickedPaths = paths;
  const rows = [...document.querySelectorAll<HTMLElement>("#files tbody tr")];
  rows.forEach((tr, i) => tr.classList.toggle("selected", paths.has(listed[i].path)));
  const picked = listed.filter((f) => paths.has(f.path));
  if (picked.length === 1) return void selectFile(rows[listed.indexOf(picked[0])], picked[0]);
  selectedFile = null;
  updateStageButtons(picked);
  renderDiff("");
}

/** Commit is enabled when something is staged and there is a message. */
function updateCommitButton() {
  const staged = files.some((f) => describe(f).staged !== "No");
  $<HTMLButtonElement>("#commit").disabled = !staged || !$<HTMLTextAreaElement>("#commit-message").value.trim();
}

/** Unfinished commit messages by repo path, kept between launches. */
function loadDraft(path: string): string {
  try {
    return JSON.parse(localStorage.getItem("drafts") ?? "{}")[path] ?? "";
  } catch {
    return "";
  }
}

function saveDraft(path: string, text: string) {
  try {
    const all = JSON.parse(localStorage.getItem("drafts") ?? "{}");
    if (text) all[path] = text;
    else delete all[path];
    localStorage.setItem("drafts", JSON.stringify(all));
  } catch {}
}

async function commitStaged() {
  const box = $<HTMLTextAreaElement>("#commit-message");
  const at = repo;
  $<HTMLButtonElement>("#commit").disabled = true;
  try {
    const [summary, output] = await invoke<[string, string]>("commit", { repo: at, message: box.value });
    saveDraft(at, "");
    if (repo !== at) return;
    box.value = "";
    const head = (await refresh())?.find(isHead);
    if (head) selectCommit(head.sha, true);
    // Hook output and git warnings follow the summary; the status bar shows all of it on hover.
    setStatus(summary.split("\n")[0] + (output ? ` — ${output}` : ""));
  } catch (e) {
    setStatus(String(e));
  }
  updateCommitButton();
}

const canStage = (f: FileStatus) => f.worktree !== ".";
const canUnstage = (f: FileStatus) => f.index !== "." && f.index !== "?";

/** Stage/Unstage are on when a selected working tree file has something to stage or unstage. */
function updateStageButtons(picked: FileStatus[]) {
  const worktree = selected === WORKTREE;
  $<HTMLButtonElement>("#stage").disabled = !worktree || !picked.some(canStage);
  $<HTMLButtonElement>("#unstage").disabled = !worktree || !picked.some(canUnstage);
}

/** Stages or unstages the selected files that have something to stage or unstage. */
async function stageSelected(command: "stage" | "unstage") {
  const picked = listed.filter((f) => pickedPaths.has(f.path));
  const paths =
    command === "stage"
      ? picked.filter(canStage).map((f) => f.path)
      : picked.filter(canUnstage).flatMap((f) => (f.old_path ? [f.path, f.old_path] : [f.path]));
  if (!paths.length) return;
  try {
    await invoke(command, { repo, paths });
    await refresh();
  } catch (e) {
    setStatus(String(e));
  }
}

/** Shows one file's diff. Working tree: staged changes if all are staged, else unstaged ones.
 * Commit: the file's change in that commit; Stage/Unstage stay off. */
async function selectFile(tr: HTMLElement, f: FileStatus) {
  for (const row of document.querySelectorAll("#files tr.selected")) row.classList.remove("selected");
  tr.classList.add("selected");
  const sha = selected;
  const { state, staged } = describe(f);
  let title = `Changes of ${f.path} (${state})`;
  let request: Promise<string>;
  selectedFile = f;
  updateStageButtons([f]);
  if (sha === WORKTREE) {
    // Automatic: staged changes if all are staged, else unstaged ones.
    const compare = $<HTMLSelectElement>("#compare").value;
    const cached = compare === "auto" ? staged === "Yes" : compare === "head-index";
    title += ` — ${cached ? "HEAD vs. Index" : "Index vs. Working Tree"}`;
    request = invoke<string>("file_diff", { repo, path: f.path, oldPath: f.old_path, staged: cached, untracked: f.index === "?" });
  } else {
    // A stash's untracked files are in a commit of their own.
    const from = f.index === "?" ? stashList.find((st) => st.sha === sha)?.untracked ?? sha : sha;
    request = invoke<string>("commit_diff", { repo, sha: from, path: f.path, oldPath: f.old_path });
  }
  let text: string;
  try {
    text = await request;
  } catch (e) {
    text = String(e);
  }
  if (selected === sha && selectedFile === f) renderDiff(text, title, sha === WORKTREE);
}

/** Selects a commit row: its files go to the Files pane and its details to Changes until a file is picked. */
async function selectCommit(sha: string, scroll = false) {
  if (sha !== selected) {
    selectedFile = null;
    pickedPaths = new Set();
  }
  selected = sha;
  markSelected(sha, scroll);
  renderDiff("");
  if (sha === WORKTREE) {
    renderFiles(files);
    return;
  }
  renderFiles([]);
  const untracked = stashList.find((st) => st.sha === sha)?.untracked;
  try {
    const [list, extra, details] = await Promise.all([
      invoke<FileStatus[]>("commit_files", { repo, sha }),
      untracked ? invoke<FileStatus[]>("commit_files", { repo, sha: untracked }) : [],
      invoke<string>("show", { repo, sha }),
    ]);
    if (selected !== sha) return;
    renderFiles([...list, ...extra.map((f) => ({ ...f, index: "?", worktree: "?" }))]);
    renderDiff(details);
  } catch (e) {
    if (selected === sha) renderDiff(String(e));
  }
}

/** Patch and title on screen, kept to redraw when the view mode changes. */
let shownDiff: { text: string; title: string; compare: boolean; mode: boolean | null } = { text: "", title: "", compare: false, mode: null };

/** Side by Side unless the user switched to the one-column view. */
function splitView(): boolean {
  try { return localStorage.getItem("diffMode") !== "unified"; } catch { return true; }
}

/** Shows a patch in the Changes pane with line numbers, under `title`: Side by Side or one column.
 * `compare` shows the HEAD/Index/Working Tree choice, for working tree files. */
function renderDiff(text: string, title = "", compare = false) {
  const old = shownDiff;
  const mode = splitView();
  // A refresh that finds the same diff leaves the pane (and its scroll position) as it is.
  if (text === old.text && title === old.title && compare === old.compare && mode === old.mode) return;
  shownDiff = { text, title, compare, mode };
  $("#changes-title").textContent = title;
  $("#compare").hidden = !compare;
  $("#diff-mode").setAttribute("aria-pressed", String(mode));
  const lines = parseDiff(text);
  // Text without hunks, like commit details, and combined (conflict) diffs have no two sides.
  const split = splitView() && lines.some((l) => l.cls === "hunk") && !lines.some((l) => l.text.startsWith("@@@"));
  const pre = $("#diff");
  pre.classList.toggle("split", split);
  if (split) {
    const rows = sideBySide(lines);
    // A removed line next to an added one: the words that differ, without the "-"/"+" prefix.
    const words = rows.map((r) => (r.left?.cls === "del" && r.right?.cls === "add" ? wordDiff(r.left.text.slice(1), r.right.text.slice(1)) : null));
    const column = (side: "left" | "right") => {
      const col = el("div", "col");
      col.append(...rows.map((r, i) => sideLine(r[side], side === "left" ? r[side]?.old : r[side]?.new, words[i]?.[side === "left" ? 0 : 1])));
      return col;
    };
    const [left, right] = [column("left"), column("right")];
    pre.style.removeProperty("--row-width");
    pre.replaceChildren(left, right);
    // Same content width on both sides, so they scroll sideways together to the same end.
    pre.style.setProperty("--row-width", `${Math.max(left.scrollWidth, right.scrollWidth)}px`);
    const follow = (from: HTMLElement, to: HTMLElement) =>
      from.addEventListener("scroll", () => {
        if (to.scrollLeft !== from.scrollLeft) to.scrollLeft = from.scrollLeft;
      });
    follow(left, right);
    follow(right, left);
  } else {
    pre.replaceChildren(
      ...lines.map((l) => {
        const line = el("span", l.cls);
        line.append(el("span", "ln", l.old?.toString() ?? ""), el("span", "ln", l.new?.toString() ?? ""), l.text + "\n");
        return line;
      }),
    );
  }
  // The same file with a changed diff keeps its scroll position; anything else starts at the top.
  if (!title || title !== old.title) $("#changes").scrollTop = 0;
}

/** One line of a Side by Side column, or a shaded gap where the other side has a line.
 * With `segments`, the changed words are highlighted. */
function sideLine(l: DiffLine | undefined, n: number | undefined, segments?: Segment[]) {
  if (!l) return el("span", "row gap");
  const row = el("span", `row ${l.cls}`);
  row.append(el("span", "ln", n?.toString() ?? ""));
  if (segments) row.append(l.text[0], ...segments.map((s) => (s.changed ? el("span", "word", s.text) : s.text)));
  else row.append(l.text);
  return row;
}

/** Reloads branches, log and working tree status of the open repo, keeping the selected commit if it still exists.
 * Returns the commits, or nothing if the reload failed or another repo was opened. */
async function refresh(): Promise<Commit[] | undefined> {
  if (!repo) return;
  const current = repo;
  try {
    const [branches, commits, status, state, stashes] = await Promise.all([
      invoke<Branch[]>("branches", { repo: current }),
      invoke<Commit[]>("log", { repo: current }),
      invoke<FileStatus[]>("status", { repo: current }),
      invoke<string>("repo_state", { repo: current }),
      invoke<Stash[]>("stashes", { repo: current }),
    ]);
    if (current !== repo) return; // another repo was opened meanwhile
    files = status;
    branchList = branches;
    renderOpBar(state);
    updateCommitButton();
    stashList = stashes;
    renderBranches(branches, stashes);
    renderRepos();
    renderCommits(commits, files);
    setStatus(`${commits.length} commits`);
    if (selected === WORKTREE && files.length) {
      markSelected(selected);
      renderFiles(files);
    } else if (commits.some((c) => c.sha === selected) || stashes.some((st) => st.sha === selected)) markSelected(selected);
    else if (commits.length) selectCommit(commits[0].sha);
    else renderDiff("");
    return commits;
  } catch (e) {
    setStatus(String(e));
  }
}

/** Repository paths saved in the Repositories pane. */
function loadRepos(): string[] {
  try {
    const list = JSON.parse(localStorage.getItem("repos") ?? "[]");
    return Array.isArray(list) ? list : [];
  } catch {
    return [];
  }
}

function saveRepos(list: string[]) {
  try { localStorage.setItem("repos", JSON.stringify(list)); } catch {}
  renderRepos();
}

const repoName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

/** Lists saved repos by folder name and current branch; right-click removes one from the list (not from disk). */
function renderRepos() {
  const ul = el("ul");
  for (const path of loadRepos().sort((a, b) => repoName(a).localeCompare(repoName(b)))) {
    const btn = el("button", path === repo ? "ref current" : "ref", repoName(path));
    btn.title = path;
    if (path === repo) btn.setAttribute("aria-current", "true");
    btn.addEventListener("click", () => path !== repo && openRepo(path));
    invoke<string>("head_branch", { repo: path }).then(
      (branch) => branch && btn.append(el("span", "branch", ` (${branch})`)),
      () => {}, // a moved or deleted repo just shows no branch
    );
    btn.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      showMenu(e, btn, [["Remove from list", () => saveRepos(loadRepos().filter((p) => p !== path))]]);
    });
    const li = el("li");
    li.append(btn);
    ul.append(li);
  }
  $("#repos").replaceChildren(el("h2", undefined, "Repositories"), ul);
}

async function openRepo(path: string) {
  setStatus("Loading…");
  try {
    repo = await invoke<string>("open_repo", { path });
  } catch (e) {
    setStatus(String(e));
    return;
  }
  selected = "";
  renderDiff("");
  $<HTMLTextAreaElement>("#commit-message").value = loadDraft(repo);
  $<HTMLInputElement>("#repo-path").value = repo;
  updateRemoteButtons();
  try { localStorage.setItem("lastRepo", repo); } catch {}
  if (!loadRepos().includes(repo)) saveRepos([...loadRepos(), repo]);
  else renderRepos();
  await refresh();
}

type PaneSize = "left" | "right" | "top";

/** Sets a pane size in px, kept between the other panes' needs; `save` remembers it. */
function setPaneSize(key: PaneSize, px: number, save = false) {
  const layout = $(".layout");
  const max =
    key === "top" ? layout.clientHeight - 80
    : layout.clientWidth - (key === "left" ? $("#files").offsetWidth : $("#repos").offsetWidth) - 200;
  const size = Math.round(Math.max(80, Math.min(px, max)));
  showPaneSize(key, size);
  if (!save) return;
  try {
    localStorage.setItem("paneSizes", JSON.stringify({ ...savedPaneSizes(), [key]: size }));
  } catch {}
}

function showPaneSize(key: PaneSize, size: number) {
  $(".layout").style.setProperty(`--${key}`, `${size}px`);
  for (const s of document.querySelectorAll(`.splitter[data-size="${key}"]`)) s.setAttribute("aria-valuenow", String(size));
}

function savedPaneSizes(): Partial<Record<PaneSize, number>> {
  try {
    return JSON.parse(localStorage.getItem("paneSizes") ?? "{}");
  } catch {
    return {};
  }
}

/** Shows the saved pane sizes, shrunk to fit the window (at least 200px for the log, 80px for the diff)
 * without changing what is saved. */
function fitPanes() {
  const layout = $(".layout");
  const want = { left: 220, right: 280, ...savedPaneSizes() };
  const scale = Math.min(1, (layout.clientWidth - 10 - 200) / (want.left + want.right));
  showPaneSize("left", Math.max(80, Math.round(want.left * scale)));
  showPaneSize("right", Math.max(80, Math.round(want.right * scale)));
  if (want.top) showPaneSize("top", Math.max(80, Math.min(want.top, layout.clientHeight - 5 - 80)));
}

/** Splitters resize the panes by dragging or with arrow keys; sizes are restored at start. */
function initSplitters() {
  const layout = $(".layout");
  fitPanes();
  window.addEventListener("resize", fitPanes);
  for (const s of document.querySelectorAll<HTMLElement>(".splitter")) {
    const key = s.dataset.size as PaneSize;
    const current = () => (key === "left" ? $("#repos").offsetWidth : key === "right" ? $("#files").offsetWidth : $("#repos").offsetHeight);
    s.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      s.setPointerCapture(e.pointerId);
      const box = layout.getBoundingClientRect();
      const at = (ev: PointerEvent) =>
        key === "left" ? ev.clientX - box.left : key === "right" ? box.right - ev.clientX : ev.clientY - box.top;
      const move = (ev: PointerEvent) => setPaneSize(key, at(ev));
      s.addEventListener("pointermove", move);
      s.addEventListener("lostpointercapture", () => {
        s.removeEventListener("pointermove", move);
        setPaneSize(key, current(), true);
      }, { once: true });
    });
    s.addEventListener("keydown", (e) => {
      const step = { ArrowLeft: -10, ArrowRight: 10, ArrowUp: -10, ArrowDown: 10 }[e.key];
      if (!step) return;
      e.preventDefault();
      setPaneSize(key, current() + (key === "right" ? -step : step), true);
    });
  }
}

window.addEventListener("DOMContentLoaded", () => {
  initSplitters();
  const rows = $("#commits tbody");
  rows.addEventListener("click", (e) => {
    const tr = (e.target as Element).closest<HTMLElement>("tr[data-sha]");
    if (tr) selectCommit(tr.dataset.sha!);
  });
  rows.addEventListener("contextmenu", (e) => {
    const tr = (e.target as Element).closest<HTMLElement>("tr[data-sha]");
    const sha = tr?.dataset.sha;
    if (!tr || !sha || sha === WORKTREE) return;
    e.preventDefault();
    selectCommit(sha);
    showMenu(e, tr, [["New branch…", () => openBranchDialog(sha)]]);
  });
  const menu = $("#menu");
  document.addEventListener("pointerdown", (e) => {
    if (!menu.contains(e.target as Node)) menu.hidden = true;
  });
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || menu.hidden) return;
    menu.hidden = true;
    menuOpener?.focus();
  });
  menu.addEventListener("keydown", (e) => {
    if (e.key === "Tab") menu.hidden = true;
    const items = [...menu.querySelectorAll<HTMLElement>("button")];
    const i = items.indexOf(document.activeElement as HTMLElement);
    const next = ({ ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: items.length - 1 } as Record<string, number>)[e.key];
    if (next === undefined) return;
    e.preventDefault();
    items[(next + items.length) % items.length].focus();
  });

  const dialog = $<HTMLDialogElement>("#branch-dialog");
  $("#branch-cancel").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    const name = $<HTMLInputElement>("#branch-name").value.trim();
    if (dialog.returnValue === "create" || dialog.returnValue === "switch") {
      createBranch(name, dialog.dataset.start!, dialog.returnValue === "switch");
    }
  });
  rows.addEventListener("keydown", (e) => {
    const tr = (e.target as Element).closest("tr");
    const next = e.key === "ArrowDown" ? tr?.nextElementSibling : e.key === "ArrowUp" ? tr?.previousElementSibling : null;
    if (next instanceof HTMLElement && next.dataset.sha) {
      e.preventDefault();
      next.focus();
      selectCommit(next.dataset.sha);
    }
  });
  $("#files tbody").addEventListener("keydown", (e) => {
    if (e.key === "a" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      return pickFiles(new Set(listed.map((f) => f.path)));
    }
    const tr = (e.target as Element).closest("tr");
    const next = e.key === "ArrowDown" ? tr?.nextElementSibling : e.key === "ArrowUp" ? tr?.previousElementSibling : null;
    if (next instanceof HTMLElement) {
      e.preventDefault();
      next.focus();
      clickFile([...next.parentElement!.children].indexOf(next), { shiftKey: e.shiftKey, ctrlKey: false, metaKey: false });
    }
  });
  $("#commit-message").addEventListener("input", (e) => {
    if (repo) saveDraft(repo, (e.target as HTMLTextAreaElement).value);
    updateCommitButton();
  });
  $("#commit-form").addEventListener("submit", (e) => {
    e.preventDefault();
    commitStaged();
  });
  $("#browse").addEventListener("click", async () => {
    const path = await open({ directory: true, title: "Open repository" });
    if (path) openRepo(path);
  });
  const askpass = $<HTMLDialogElement>("#askpass-dialog");
  askpass.addEventListener("close", () => {
    const { id } = prompts.shift()!;
    const answer = askpass.returnValue === "ok" ? $<HTMLInputElement>("#askpass-input").value : null;
    invoke("askpass_answer", { id, answer });
    nextPrompt();
  });
  listen<string>("git-progress", (e) => {
    if (stoppable && stoppable === repo) setStatus(e.payload);
  });
  $("#stop").addEventListener("click", () => {
    if (stoppable) invoke("stop_remote", { repo: stoppable }).catch((e) => setStatus(String(e)));
  });
  listen<{ id: number; prompt: string }>("askpass", (e) => {
    prompts.push(e.payload);
    nextPrompt();
  });
  $("#diff-mode").addEventListener("click", () => {
    try { localStorage.setItem("diffMode", splitView() ? "unified" : "split"); } catch {}
    renderDiff(shownDiff.text, shownDiff.title, shownDiff.compare);
  });
  $("#compare").addEventListener("change", () => {
    const tr = document.querySelector<HTMLElement>("#files tr.selected");
    if (tr && selectedFile) selectFile(tr, selectedFile);
  });
  $("#checkout-dialog").addEventListener("input", updateCheckoutDialog);
  $("#pull").addEventListener("click", pullCurrent);
  $("#push").addEventListener("click", pushCurrent);
  $("#prefs").addEventListener("click", openPreferences);
  $("#op-continue").addEventListener("click", () => finishOp(false));
  $("#op-abort").addEventListener("click", () => finishOp(true));
  $("#stage").addEventListener("click", () => stageSelected("stage"));
  $("#unstage").addEventListener("click", () => stageSelected("unstage"));
  $("#open-form").addEventListener("submit", (e) => {
    e.preventDefault();
    openRepo($<HTMLInputElement>("#repo-path").value.trim());
  });
  renderRepos();
  let last: string | null = null;
  try { last = localStorage.getItem("lastRepo"); } catch {}
  if (last) openRepo(last);
});

window.addEventListener("focus", refresh);
