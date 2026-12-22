# SmartGit analysis

Notes from a static look at SmartGit 26.1.057 (Linux package, `/opt/smartgit`), used to scope this
clone. Nothing here is SmartGit code or assets; it is a description of observed architecture and
features, written in our own words.

Evidence comes from the shipped files only (jar inventory, string constants, helper scripts, the
UI translation template). The app was not run, and obfuscated classes were not decompiled.

## Architecture

| Area | Observed | Confidence |
|------|----------|------------|
| Runtime | Java app with a bundled JRE, UI built on SWT (native widgets, no web view) | Observed |
| Code | `lib/smartgit.jar`, 9,068 classes; 8,940 have obfuscated names | Observed |
| Git writes | Bundled Git in `/opt/smartgit/git/`, invoked as a CLI (`write-tree`, `commit-tree`, `update-index`, `status --porcelain`, `worktree`, `subtree`, `bisect`) | Observed |
| Git reads | Strings for the index format (`DIRC`), `commit-graph` and `packed-refs`; no JGit present. Likely reads repository state directly in Java | Inferred |
| Credentials | `askpass.sh` starts a small Java helper that prompts for passwords | Observed |
| SSH | `smartssh.sh` starts its own SSH client built on `sshj` | Observed |
| Interactive rebase | `irebase.sh` is set as the rebase sequence editor | Observed |
| Hosting | GitHub (REST + GraphQL), GitLab, Bitbucket, Azure DevOps, with OAuth via a local callback page | Observed |
| AI | Anthropic, OpenAI, Mistral and Ollama endpoints; used for commit messages and commit annotations | Observed |
| Libraries | bouncycastle, sshj, flexmark (Markdown), pebble (templates), antlr, JNA, snakeyaml | Observed |

The pattern worth copying: **read fast in-process, write through the real `git` binary**, and
plug custom helpers into Git's `GIT_ASKPASS` / `GIT_SSH` / `GIT_SEQUENCE_EDITOR` hooks so the UI
stays in control of prompts and rebase todo lists.

## Feature inventory

Derived from the UI translation template (about 4,600 strings, 313 menu actions), grouped by area
and ranked by how much UI each area has.

1. **Log window** — commit graph with coloring modes, branches panel with sorting/sectioning,
   files and changes panels, journal (unpushed commits), line history, review comments.
2. **Preferences and repository settings** — the largest dialogs; ref grouping, tools, hosting
   accounts, AI setup, spell check, proxy, keyboard shortcuts, toolbar customization.
3. **Blame and history explorer** (DeepGit) — blame perspectives, line origins, follow renames,
   ignore whitespace-only changes.
4. **Core operations** — clone, fetch, pull (merge or rebase), push / push to / force push,
   commit (amend, select message from log), stage/unstage, discard, clean, ignore, stash
   (save, apply, rename, drop, stash selection).
5. **Branching** — checkout, add/rename/delete branch, tracking setup, tags, merge with options,
   cherry-pick, revert, reset (simple and advanced).
6. **History editing** — interactive rebase, squash, split commit, fixup, edit message or
   author, undo last commit, rollback to commit.
7. **Conflicts and diffs** — three-way conflict solver, index editor, file compare, external
   diff/merge tool configuration.
8. **Workflows** — Git-Flow (feature, release, hotfix, support), submodules, subtrees,
   worktrees, LFS (track, lock, prune), bisect, notes.
9. **Hosting integration** — create/merge/close pull requests, review comments, open in browser,
   CI status.
10. **AI** — generate and reword commit messages, annotate commits.

## Suggested milestones

Each milestone ends with something usable on a real repository.

1. **Read-only viewer** — open a repo, show branches and a commit graph, show a commit's diff.
2. **Daily loop** — working tree status, stage/unstage, commit, discard, fetch/pull/push.
3. **Branching** — checkout, branch/tag management, merge, cherry-pick, revert, reset, stash.
4. **Conflicts** — three-way conflict solver and file compare.
5. **History editing** — interactive rebase driven by our own sequence editor hook.
6. **Credentials and SSH** — askpass/SSH helper so prompts appear in the UI.
7. **Workflows** — submodules, worktrees, LFS, Git-Flow, bisect.
8. **Hosting and AI** — pull requests for GitHub/GitLab, then AI commit messages.

## Pull and push

From the string constants and UI text in `smartgit.jar` (26.1.057), extracted with rea. Class
bodies were not decompiled, so the order of steps is inferred from messages, not read from code.

**Pull** is a fetch followed by a merge or a rebase onto the tracked branch.

- Merge or rebase is chosen per repository in a "Configure Pull" dialog (Rebase is the recommended
  option). The class that reads this uses Git's own settings: `pull.rebase` (`true`, `false`,
  `merges`, `preserve`), `branch.<name>.rebase` and `branch.autosetuprebase`. So it follows the
  same rules as `git pull`.
- The Pull dialog can fetch from all remotes and update tags. The local preferences here have
  "fetch from all remotes" on and "fetch only" off; `~/.gitconfig` has `pull.rebase = true`.
- Local changes are stashed before the pull and restored after it. On conflict the stash is
  kept ("local changes prior to the Pull will be preserved in the stash").
- `pull.ff = only` is respected: if a fast-forward is not possible, the pull stops with a message.
- Rebase uses `--fork-point` (setting `pull.rebase.detectForkPoint`, on by default).
- If rebase is chosen and the unpushed commits contain a merge commit, it asks whether to merge
  instead (setting `pull.rebase.mergeCommit.mergeOrRebase`, default "ask").
- Untracked files that block the pull: it offers to stash them too and retry.

The closest single Git command is `git pull --all --autostash`, which reads the same settings.

**Push** runs `git push --porcelain --progress`, with `--recurse-submodules=check`,
`--force-with-lease`, `--tags`, `--no-verify` and `--prune` as options. Before pushing it asks
"Do you want to push branch 'X'?" (with "Don't show again"). If the push is not a fast-forward it
asks to force-push, and force-pushes with `--force-with-lease`. A branch without upstream gets one
with `--set-upstream`.

## Password prompts

From `lib/askpass.sh`, `lib/ssh.sh`, `lib/smartssh.sh` and the classes in
`com.syntevo.smartgit.transport.askpass` (string constants and method calls only).

- **How git gets there.** When SmartGit runs git it sets `GIT_ASKPASS` to `askpass.sh`, plus its
  own environment variables: `smartgit_intern_port` (a TCP port), `smartgit_intern_httpId` /
  `smartgit_intern_remoteId` (which operation is asking) and `smartgit_intern_logDir`.
- **The helper.** `askpass.sh` only starts a small Java program (`SgAskPasswordMain`) with git's
  prompt as its argument. That program reads the variables above, connects to `127.0.0.1:<port>`,
  sends a `get-http-credentials` request with the operation id and the prompt, closes its side, and
  reads the reply: a line count, then lines. The first line must be `ok`; it prints the answer on
  stdout for git and exits. Anything else makes the prompt fail.
- **The app side.** SmartGit listens on that loopback port, shows its own login dialog and replies.
  The id is how it knows which remote and which operation the prompt belongs to.
- **Saved passwords.** A second helper, `SgCredentialsHelperMain`, is a git `credential.helper`
  (`--credential=<id>`), so SmartGit can also hand git saved passwords without asking.
- **SSH.** Two modes. `ssh.sh` runs the system ssh with `-o BatchMode=yes`, so ssh fails instead
  of asking on a terminal. `smartssh.sh` runs SmartGit's own SSH client (`SgSshMain`, built on
  sshj), which asks for passphrases in the UI.
- Not seen: any secret that proves a connection comes from SmartGit's own helper, beyond the ids.

What this means for 7.4: the same shape works here. The Tauri app listens on a loopback port, sets
`GIT_ASKPASS` (and `SSH_ASKPASS` with `SSH_ASKPASS_REQUIRE=force` for 9.20) to a helper, and the
helper relays the prompt to the app and prints the answer. The helper can be the app binary itself,
started in a "relay only" mode by an environment variable, so nothing extra has to ship.

## Partly staged files

From the UI strings: the Changes preview has a compare menu with **Automatic**, **HEAD vs. Index**
and **Index vs. Working Tree**, so a file with staged and unstaged changes shows one half at a
time. A separate "Show Changes" dialog asks which states to compare, and the Index Editor window
shows HEAD, Index and Working Tree together. Which half Automatic picks was not checked.

## Checking out a remote branch

From the UI strings (`dlgSgCheckoutTarget`): checking out a remote branch opens a "Check out remote
branch" dialog with these choices: check out the local branch of the same name, check it out and
fast-forward it, create a local branch with a chosen name (optionally tracking the remote branch),
or don't create a local branch ("just work read-only"). It warns when the local branch is behind
or has diverged, and asks before overwriting an existing branch with the chosen name. Which choice
is preselected was not checked.

## Finishing a merge or rebase

From the UI strings: aborting asks first (`dlgSgAbortMergingConfirm`, `dlgSgAbortRebasingConfirm`),
and continuing a rebase asks "Do you want to continue the rebase?" with a "Don't show again" box
(`dlgSgRebaseContinueConfirm`). There is no matching question for a merge: in 'merging' state the
merge is finished with Commit, whose dialog offers "Merge commit (multiple parents)" or "Simple
commit (one parent, "squash")" (`dlgSgCommit`). This app instead keeps a Continue button for
merges too, which runs `git merge --continue` with git's default merge message.

## Open questions

- Confirm whether SmartGit reads objects and packfiles in Java or only the index and refs.
  This decides how much of a fast reader we need before milestone 1 feels responsive.
- Pick our stack (e.g. Tauri, Qt, or JVM + SWT/JavaFX); the analysis does not constrain it.
