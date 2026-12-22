# TODO — basic SmartGit features

Goal: the daily loop from SmartGit's Log window. Open a repo from a list, see what changed, read the
diff, commit, create and switch branches, pull and push.

Already done: commit list with graph, branches/tags sidebar, full `git show` of the selected commit.

Effort is for one person who knows the codebase. Total: about **4 days**, plus about 1 day if
HTTPS password prompts must work (task 7.4).

## Decisions needed before coding

| # | Question | Affects |
|---|----------|---------|
| D1 | Repo list: add a repo by typing the path (works today), or with a folder picker? The picker needs `tauri-plugin-dialog`, a new dependency. | 2 |
| D2 | Commit: stage files first with Stage/Unstage (SmartGit style), or tick files in the list and commit only those? | 5 |
| D3 | Changes view: unified diff only, or also Side by Side? Side by Side is task 4.4 (+4 h). | 4 |
| D4 | Pull: merge, rebase, or fast-forward only? Fixed, or chosen each time like SmartGit? | 7 |
| D5 | Selecting a commit: keep the full `git show` text, or show its file list in the Files pane and the diff per file, like the working tree? | 3, 4 |

### Answers
D1. Folder picker.
D2. Stage/Unstage.
D3. I do not know what you mean by side by side. I don't know the difference. 
D4. I want the pull button here to do the same thing as the pull button does on Smartgit.
D5. File list in the Files pane and the diff per file, like the working tree.


## Tasks

### 1. Groundwork (~3 h)

- [x] **1.1** Make the Tauri commands `async` (or run git in `spawn_blocking`). Sync commands run on the main thread, so a slow `pull` would freeze the window. (30 min)
- [x] **1.2** `git()` helper: accept stdin (for the commit message) and set `GIT_TERMINAL_PROMPT=0` so git fails instead of hanging on a prompt. (30 min)
- [x] **1.3** One `refresh()` in the UI: reload branches, log and status after every write and when the window regains focus. (30 min)
- [x] **1.4** New layout: repos and branches on the left, graph in the middle, Files on the right, Changes at the bottom (as in the screenshot). (1.5 h)

### 2. Repo list (~2 h)

- [x] **2.1** Keep a list of repo paths in `localStorage` (today only `lastRepo` is saved). Add with the path box, remove from a context menu. (45 min)
- [x] **2.2** Show each repo's current branch next to its name: new command `head_branch(repo)` using `git branch --show-current`. (30 min)
- [x] **2.3** Click a repo to open it; highlight the open one. (15 min)
- [x] **2.4** Folder picker (only if D1 says so). (30 min)

### 3. Working tree status (~3 h)

- [x] **3.1** New command `status(repo)`: parse `git status --porcelain=v2 -z --untracked-files=all` into path, old path (renames), index state and worktree state. (1.5 h)
- [x] **3.2** Rust unit tests for the parser: modified, added, deleted, renamed, untracked, conflicted, path with spaces. (30 min)
- [x] **3.3** "Working Tree (N changed)" row at the top of the graph, above HEAD, hidden when clean. (30 min)
- [x] **3.4** Selecting that row fills the Files pane: name, state icon/label, staged or not. (30 min)

### 4. Changes view (~3 h, +4 h with Side by Side)

- [x] **4.1** New command `file_diff(repo, path, staged)`: `git diff -- <path>` (index vs working tree) or `git diff --cached -- <path>` (HEAD vs index). Path always after `--`. (45 min)
- [x] **4.2** Untracked files: `git diff --no-index /dev/null <path>` exits 1 when files differ, so `git()` must treat that as success here. (45 min)
- [x] **4.3** "Changes of `<file>` (`<state>`) — Index vs. Working Tree" header, reuse `renderDiff`, line numbers in a gutter. Binary files show a one-line note. (1.5 h)
- [x] **4.4** Side by Side view: a toggle above the diff, Side by Side by default and remembered; long lines scroll sideways. (4 h)

### 5. Commit (~3 h)

- [x] **5.1** Commands `stage(repo, paths)` → `git add -- <paths>` and `unstage(repo, paths)` → `git restore --staged -- <paths>`. Shape depends on D2. (45 min)
- [x] **5.2** Command `commit(repo, message)` → `git commit -F -`, message on stdin. Show hook output and errors in the status bar. (45 min)
- [x] **5.3** Commit box under the Files pane: message field, Commit button disabled when nothing is staged or the message is empty. (1 h)
- [x] **5.4** After commit: refresh, select the new commit. (30 min)

### 6. Branches (~3 h)

- [x] **6.1** Mark the current branch in the sidebar: add `%(HEAD)` to the existing `for-each-ref` format. Also show `HEAD → branch` on the commit row. (30 min)
- [x] **6.2** Command `create_branch(repo, name, start, checkout)` → `git branch` or `git switch -c`. Check the name with `git check-ref-format --branch` first. (45 min)
- [x] **6.3** UI: "New branch" from the sidebar (start at HEAD) and from a commit's context menu (start at that commit). (45 min)
- [x] **6.4** Command `switch_branch(repo, name)` → `git switch <name>`; for a remote branch `git switch --track <remote>/<name>`. Double-click a branch to switch. (45 min)
- [x] **6.5** Local changes that block the switch: show git's message as is. No auto-stash. (15 min)

### 7. Pull and push (~4 h, +1 day for 7.4)

- [x] **7.1** Command `pull(repo)` → `git pull --all --autostash`: what SmartGit's Pull does (D4, see "Pull and push" in docs/smartgit-analysis.md). Merge or rebase comes from git config (`pull.rebase = true` here). Conflicts: report them and show the conflicted files in the working tree; resolving them is out of scope. (1 h)
- [x] **7.2** Command `push(repo, remote)` → `git push`; branch without upstream → `git push -u <remote> HEAD`, plus `remotes(repo)` and each branch's `upstream` so the UI can ask which remote when there are several. No force push. (1 h)
- [x] **7.3** Pull/Push toolbar buttons, busy state, git's output in the status bar, refresh at the end. Show ahead/behind counts on the current branch. (2 h)
- [x] **7.4** HTTPS password prompts in the UI: a `GIT_ASKPASS` helper that calls back into the app. Without it, SSH keys and already configured credential helpers work; plain passwords fail with a clear error. (1 day)

### 8. Using rea (~1 h, before tasks 5 to 7)

SmartGit's classes are obfuscated, so rea is for the string constants and the git commands it runs,
not for its logic.

- [x] **8.1** Search `/opt/smartgit/lib/smartgit.jar` strings for the git arguments SmartGit uses for commit, switch, pull and push, so our commands match its behavior. Not checked yet: which rea tool reads a JAR. (45 min)
- [x] **8.2** Read `askpass.sh` to see how SmartGit hands the password prompt back to its UI (input for 7.4). (15 min)

### 9. Follow-ups

Gaps noticed while doing the tasks above.

- [x] **9.1** Panes have fixed sizes: add draggable splitters between them, like SmartGit. (1 h)
- [x] **9.2** Every refresh reloads and redraws up to 5,000 commits: check the speed on a large repo, and skip the redraw when the log did not change if it is slow. (30 min)
- [x] **9.3** A long git command (pull, push) holds one Tauri background thread until it ends: move it to `spawn_blocking` if several at once become a problem. (30 min)
- [x] **9.4** The README only lists `pnpm test`: add `cargo test` (run in `src-tauri/`) for the Rust tests. (5 min)
- [x] **9.5** The Working Tree row has only a dot: draw the line from it down to the HEAD commit, like SmartGit. (1 h)
- [x] **9.6** D5 has no task yet: selecting a commit should list its files in the Files pane (`git diff-tree --name-status`), with the diff per file. Today the Files pane is empty for commits and Changes shows the full `git show`. (1.5 h)
- [x] **9.7** A partly staged file shows only its unstaged diff (Index vs. Working Tree); its staged part is not visible. Decide how SmartGit shows it (rea, task 8) and match. (30 min)
- [x] **9.8** Files pane: arrow keys do not move between files yet, like they do in the commit list. (15 min)
- [x] **9.9** A conflicted file's diff is git's combined format (`@@@`, two-column `++`/`--` prefixes): it shows without colors or line numbers. (30 min)
- [x] **9.10** Stage/Unstage work on one file at a time: allow selecting several files (Shift/Ctrl+click), or the whole Working Tree. (1 h)
- [x] **9.11** Every refresh (also on window focus) reloads the selected file's diff and scrolls Changes back to the top. (20 min)
- [x] **9.12** Hook output (e.g. `pre-commit`) is shown only when the commit fails; on success git's stderr is dropped. (20 min)
- [x] **9.13** The commit right-click menu needs a mouse: open it with the Menu key / Shift+F10 too, and move in it with the arrow keys. (30 min)
- [x] **9.14** Double-clicking `origin/dev` when a local `dev` already exists fails with git's "already exists" error. Check what SmartGit does (rea, task 8) and match, e.g. offer to switch to the local `dev`. (30 min)
- [x] **9.15** A commit message typed in one repo stays in the box after opening another repo, so it could be committed there by mistake. Decide: keep one draft per repo, or clear it on switch. (20 min)
- [x] **9.16** Pull with rebase when unpushed commits include a merge commit: SmartGit asks whether to merge instead. (30 min)
- [x] **9.17** Pull blocked by untracked files: SmartGit offers to stash them too and retry. (30 min)
- [x] **9.18** Push like SmartGit: ask "Do you want to push branch 'X'?" first, with "Don't show again". Decided: no force-push offer when the push is not a fast-forward. (1 h)
- [x] **9.19** After a pull that stops on conflicts the repo is mid-rebase (or mid-merge), and the app does not say so: show that state, with Abort and Continue. (1.5 h)
- [x] **9.20** An SSH key with a passphrase and no agent: when the app is started from a terminal, ssh asks for the passphrase on that terminal and the pull waits. Same fix as 7.4. (with 7.4)
- [x] **9.21** A long pull or push only shows "Pulling…" / "Pushing…" until it ends: no progress, and no way to cancel it. (2 h)
- [x] **9.22** Remember passwords: SmartGit has its own git `credential.helper`; here passwords are only kept if git already has a credential helper configured. Decided: left to git's credential helper and ssh-agent, noted in the README. (decided)
- [x] **9.23** Side by Side: the left and right halves scroll sideways separately; scrolling one does not move the other. (30 min)
- [x] **9.24** Side by Side: a changed line is colored as a whole; the changed words inside it are not highlighted. (2 h)
- [x] **9.25** Pane sizes are kept between launches but not refitted when the window gets smaller: a pane can end up cut off until a splitter is dragged. (30 min)
- [x] **9.26** Files pane: Shift+Arrow does not extend the selection; only Shift+click and Ctrl+A select several files from the keyboard side. (15 min)
- [x] **9.27** Check Out dialog: "Create local branch" with a name that already exists shows git's error; SmartGit asks "The branch 'x' already exists. Do you want to overwrite it?". (30 min)
- [x] **9.28** Stashes are not shown in the app: the untracked files saved by 9.17, or local changes kept in the stash after a pull conflict, can only be seen and re-applied with `git stash` on the command line. (2 h)
- [x] **9.29** "Don't show again" on the push question cannot be undone in the app (no Preferences yet); only clearing the app's saved settings brings the question back. (30 min)
- [x] **9.30** "Don't show again" on the Continue Rebase/Merge question cannot be undone in the app either (same as 9.29). (with 9.29)
- [x] **9.31** Continue and Abort wording for a merge is adapted from SmartGit's rebase texts; SmartGit itself finishes a merge with Commit, not checked how it words that. Checked: Abort Merge is SmartGit's own text; SmartGit has no Continue for merges (Commit offers merge commit or squash). Decided: keep Continue, noted in docs/smartgit-analysis.md. (decided)
- [x] **9.32** Only rebase and merge are shown; a stopped cherry-pick, revert or `git am` is not (an `am` shows as "rebasing"). (1 h)
- [x] **9.33** The Rebase bar was checked in headless Chromium with mocked git only, not in the real app window. (15 min)
- [ ] **9.34** Stop while a password prompt is open: git and the prompt helper end, but the app's password dialog stays open until answered or cancelled (not checked). (20 min)
- [ ] **9.35** Stop on Windows uses `taskkill /T /F`; not run on Windows. (30 min)
- [ ] **9.36** A failed pull or push shows only what git printed after its last progress line; a warning printed before the transfer is not shown. (30 min)
- [ ] **9.37** Pull/push progress and Stop were checked in headless Chromium with mocked git only, not in the real app window. (15 min)
- [ ] **9.38** Side by Side scrolling together was checked in headless Chromium only (scroll events fired by hand), not in the real app window. (10 min)
- [ ] **9.39** Changed-word highlight is skipped for very long line pairs (over 250,000 word pairs to compare), and `color-mix` for its background was not checked in the real app's WebKitGTK. (20 min)
- [ ] **9.40** Pane refit was checked by loading at two window sizes in headless Chromium; resizing a running window (the `resize` event) was not tried. (10 min)
- [ ] **9.41** Overwriting the branch you are on from the Check Out dialog resets it to the remote branch (`git switch -C`) without a further warning; not checked what SmartGit does in that case. (20 min)
- [ ] **9.42** Stashes: no Save Stash and no Rename Stash in the app (SmartGit has both; this version lists, applies and drops). (1.5 h)
- [ ] **9.43** Apply Stash: "Restore Index" starts unchecked (git's default); SmartGit's default was not checked, nor its "Try Without Restoring Index" retry when restoring the index fails. (30 min)
- [ ] **9.44** Stashes list, Apply and Drop were checked in headless Chromium with mocked git only, not in the real app window. (15 min)
- [ ] **9.45** A stopped `git am` or bisect shows no bar (SmartGit has an Abort question for bisecting, none for `am`). (45 min)
- [ ] **9.46** Real app window: only seen (screenshot), not clicked; Continue and Abort were clicked only in headless Chromium with mocked git. No tool here sends clicks to the real window without a desktop permission prompt. (15 min, by hand)

## Suggested order

1 → 3 → 4 → 5 → 6 → 2 → 8 → 7. Each step ends with something usable: after 5 you can commit from
the app; after 7 the daily loop is complete.

## Out of scope

Amend, discard, saving a stash, merge, rebase, conflict solver, tags, fetch on its own, delete/rename branch.
They are in [docs/smartgit-analysis.md](docs/smartgit-analysis.md) for later.
