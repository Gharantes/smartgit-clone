mod askpass;

use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use tauri::Emitter;

// shortcut: log is capped at this many commits, add paging when big repos feel incomplete.
const LOG_LIMIT: &str = "5000";

#[derive(Serialize)]
struct Commit {
    sha: String,
    parents: Vec<String>,
    author: String,
    time: i64,
    subject: String,
    refs: Vec<String>,
}

#[derive(Serialize)]
struct Branch {
    name: String,
    kind: String,
    sha: String,
    /// The branch HEAD points to.
    current: bool,
    /// Tracked remote branch (`origin/dev`), empty if none.
    upstream: String,
    /// Commits the current branch has that its upstream lacks, and the reverse; 0 for other branches.
    ahead: u32,
    behind: u32,
}

#[derive(Serialize, Debug, PartialEq)]
struct FileStatus {
    path: String,
    /// Path before a rename or copy.
    old_path: Option<String>,
    /// Porcelain status letters: `index` is HEAD vs index, `worktree` is index vs working tree.
    index: char,
    worktree: char,
}

/// Runs `git -C <repo> <args>` with `input` on stdin; returns stdout, or stderr (stdout if empty) as the error.
fn git(repo: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    git_exit_ok(repo, args, input, &[0])
}

/// Like `git`, but any exit code in `ok` counts as success.
fn git_exit_ok(repo: &str, args: &[&str], input: Option<&str>, ok: &[i32]) -> Result<String, String> {
    git_both(repo, args, input, ok).map(|(stdout, _)| stdout)
}

/// `git -C <repo> <args>` with the environment every git run gets.
fn git_command(repo: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["-C", repo, "-c", "core.quotepath=off", "--no-pager"])
        .args(args)
        // Fail instead of waiting for a username/password nobody can type.
        .env("GIT_TERMINAL_PROMPT", "0")
        // Keep the default message instead of opening an editor nobody can see.
        .env("GIT_EDITOR", "true")
        .envs(askpass::env().iter().map(|(k, v)| (k, v)));
    cmd
}

/// Like `git_exit_ok`, but success returns stderr too (hook output, warnings).
fn git_both(repo: &str, args: &[&str], input: Option<&str>, ok: &[i32]) -> Result<(String, String), String> {
    let mut child = git_command(repo, args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run git: {e}"))?;
    let out = std::thread::scope(|s| {
        // The pipe moves into the thread, so it closes (EOF for git) once written.
        if let (Some(mut pipe), Some(text)) = (child.stdin.take(), input) {
            s.spawn(move || pipe.write_all(text.as_bytes()));
        }
        child.wait_with_output()
    })
    .map_err(|e| format!("could not run git: {e}"))?;
    if out.status.code().is_some_and(|c| ok.contains(&c)) {
        Ok((String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).trim().to_owned()))
    } else {
        // Some failures, like `commit` with nothing staged, explain themselves on stdout.
        let err = if out.stderr.is_empty() { &out.stdout } else { &out.stderr };
        Err(String::from_utf8_lossy(err).trim().to_owned())
    }
}

/// Running pull/push per repo: process id, and whether Stop was pressed.
static RUNNING: Mutex<Option<HashMap<String, (u32, bool)>>> = Mutex::new(None);

/// Like `git`, but passes each line git writes to stderr (progress included) to `progress`,
/// and can be stopped with `stop_remote`.
fn git_progress(repo: &str, args: &[&str], progress: &dyn Fn(&str)) -> Result<String, String> {
    let mut cmd = git_command(repo, args);
    // Own process group, so Stop also ends the fetch, ssh and askpass processes git starts.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run git: {e}"))?;
    RUNNING.lock().unwrap().get_or_insert_default().insert(repo.to_owned(), (child.id(), false));
    let (mut stdout, mut stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (out, segments) = std::thread::scope(|s| {
        let out = s.spawn(move || {
            let mut b = Vec::new();
            stdout.read_to_end(&mut b).map(|_| b)
        });
        let mut segments = Vec::new();
        let mut line = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = stderr.read(&mut buf) {
            for &b in &buf[..n] {
                if b != b'\r' && b != b'\n' {
                    line.push(b);
                    continue;
                }
                let text = String::from_utf8_lossy(&line).trim().to_owned();
                line.clear();
                if !text.is_empty() {
                    progress(&text);
                    segments.push((text, b == b'\r'));
                }
            }
        }
        let text = String::from_utf8_lossy(&line).trim().to_owned();
        if !text.is_empty() {
            segments.push((text, false));
        }
        (out.join().unwrap(), segments)
    });
    let status = child.wait().map_err(|e| format!("could not run git: {e}"));
    let stopped = RUNNING.lock().unwrap().get_or_insert_default().remove(repo).is_some_and(|(_, s)| s);
    let out = String::from_utf8_lossy(&out.map_err(|e| format!("could not run git: {e}"))?).into_owned();
    if status?.success() {
        Ok(out)
    } else if stopped {
        Err("Stopped".into())
    } else {
        let err = error_text(&segments);
        Err(if err.is_empty() { out.trim().to_owned() } else { err })
    }
}

/// The stderr lines that explain a failure: those after git's last progress line
/// (one it overwrote with `\r`, or a percentage like "100% (3/3), done.").
fn error_text(segments: &[(String, bool)]) -> String {
    let last = segments.iter().rposition(|(text, overwritten)| *overwritten || text.contains("% ("));
    let rest = &segments[last.map_or(0, |i| i + 1)..];
    rest.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>().join("\n")
}

/// Stops the pull or push running in `repo`.
#[tauri::command]
fn stop_remote(repo: String) -> Result<(), String> {
    let pid = match RUNNING.lock().unwrap().get_or_insert_default().get_mut(&repo) {
        Some(entry) => {
            entry.1 = true;
            entry.0
        }
        None => return Ok(()),
    };
    #[cfg(unix)]
    let mut kill = Command::new("kill");
    #[cfg(unix)]
    kill.args(["-TERM", "--", &format!("-{pid}")]);
    #[cfg(windows)]
    let mut kill = Command::new("taskkill");
    #[cfg(windows)]
    kill.args(["/T", "/F", "/PID", &pid.to_string()]);
    kill.stdout(Stdio::null()).stderr(Stdio::null()).status().map(drop).map_err(|e| format!("could not stop git: {e}"))
}

/// Returns the repository's top-level directory.
#[tauri::command(async)]
fn open_repo(path: String) -> Result<String, String> {
    Ok(git(&path, &["rev-parse", "--show-toplevel"], None)?.trim().to_owned())
}

#[tauri::command(async)]
fn branches(repo: String) -> Result<Vec<Branch>, String> {
    let fmt = "--format=%(refname)%00%(refname:short)%00%(if)%(*objectname)%(then)%(*objectname)%(else)%(objectname)%(end)%00%(HEAD)%00%(upstream:short)";
    let out = git(&repo, &["for-each-ref", fmt, "refs/heads", "refs/remotes", "refs/tags"], None)?;
    let mut list: Vec<Branch> = out
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\0');
            let full = f.next()?;
            let name = f.next()?.to_owned();
            let sha = f.next()?.to_owned();
            let current = f.next()? == "*";
            let upstream = f.next()?.to_owned();
            let kind = full.split('/').nth(1)?.to_owned();
            (!full.ends_with("/HEAD")).then_some(Branch { name, kind, sha, current, upstream, ahead: 0, behind: 0 })
        })
        .collect();
    if let Some(b) = list.iter_mut().find(|b| b.current && !b.upstream.is_empty()) {
        // Prints "<ahead>\t<behind>"; fails if the upstream branch is gone, leaving 0 and 0.
        if let Ok(out) = git(&repo, &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"], None) {
            let mut n = out.split_whitespace().map(|n| n.parse().unwrap_or(0));
            (b.ahead, b.behind) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
        }
    }
    Ok(list)
}

#[tauri::command(async)]
fn log(repo: String) -> Result<Vec<Commit>, String> {
    let fmt = "--format=%H%x00%P%x00%an%x00%at%x00%D%x00%s";
    let out = git(&repo, &["log", "--exclude=refs/stash", "--all", "--date-order", "-n", LOG_LIMIT, fmt], None)?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let mut f = line.splitn(6, '\0');
            Some(Commit {
                sha: f.next()?.to_owned(),
                parents: f.next()?.split_whitespace().map(str::to_owned).collect(),
                author: f.next()?.to_owned(),
                time: f.next()?.parse().unwrap_or(0),
                refs: f.next()?.split(", ").filter(|r| !r.is_empty()).map(str::to_owned).collect(),
                subject: f.next()?.to_owned(),
            })
        })
        .collect())
}

/// Returns the commit header, stat and patch as plain text.
#[tauri::command(async)]
fn show(repo: String, sha: String) -> Result<String, String> {
    check_sha(&sha)?;
    git(&repo, &["show", "--no-color", "--format=fuller", "--stat", "--diff-merges=first-parent", &sha], None)
}

/// Only accepts an object id, so the value can never be read as a git option.
fn check_sha(sha: &str) -> Result<(), String> {
    if sha.is_empty() || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("invalid commit id: {sha}"));
    }
    Ok(())
}

/// Files a commit changed (a merge: vs. its first parent), with the change letter in `index`.
#[tauri::command(async)]
fn commit_files(repo: String, sha: String) -> Result<Vec<FileStatus>, String> {
    check_sha(&sha)?;
    let args = ["diff-tree", "-r", "-z", "-M", "--root", "--no-commit-id", "--name-status", "--diff-merges=first-parent", &sha];
    Ok(parse_name_status(&git(&repo, &args, None)?))
}

/// Parses `--name-status -z` output: a status, then one path, or old and new path for R and C.
fn parse_name_status(out: &str) -> Vec<FileStatus> {
    let mut tokens = out.split('\0');
    let mut files = Vec::new();
    while let Some(status) = tokens.next() {
        let Some(letter) = status.chars().next() else { continue };
        let Some(first) = tokens.next() else { break };
        let (old_path, path) = match letter {
            'R' | 'C' => (Some(first.to_owned()), tokens.next().unwrap_or_default().to_owned()),
            _ => (None, first.to_owned()),
        };
        files.push(FileStatus { path, old_path, index: letter, worktree: '.' });
    }
    files
}

/// Diff of one file in a commit (a merge: vs. its first parent); `old_path` keeps a rename whole.
#[tauri::command(async)]
fn commit_diff(repo: String, sha: String, path: String, old_path: Option<String>) -> Result<String, String> {
    check_sha(&sha)?;
    let mut args = vec!["--literal-pathspecs", "show", "--format=", "--no-color", "--no-ext-diff", "-M", "--diff-merges=first-parent", &sha, "--", &path];
    args.extend(old_path.as_deref());
    git(&repo, &args, None)
}

/// Parses `git status --porcelain=v2 -z` output.
fn parse_status(out: &str) -> Vec<FileStatus> {
    let mut records = out.split('\0');
    let mut files = Vec::new();
    while let Some(rec) = records.next() {
        // Fields before the path: ordinary 8, rename/copy 9, unmerged 10.
        let before_path = match rec.as_bytes().first() {
            Some(b'1') => 8,
            Some(b'2') => 9,
            Some(b'u') => 10,
            Some(b'?') => 1,
            _ => continue,
        };
        let fields: Vec<&str> = rec.splitn(before_path + 1, ' ').collect();
        let Some(path) = fields.get(before_path) else { continue };
        let mut xy = if before_path == 1 { "??" } else { fields[1] }.chars();
        files.push(FileStatus {
            path: (*path).to_owned(),
            old_path: (before_path == 9).then(|| records.next().unwrap_or_default().to_owned()),
            index: xy.next().unwrap_or('.'),
            worktree: xy.next().unwrap_or('.'),
        });
    }
    files
}

/// Lists changed, staged, untracked and conflicted files.
#[tauri::command(async)]
fn status(repo: String) -> Result<Vec<FileStatus>, String> {
    Ok(parse_status(&git(&repo, &["status", "--porcelain=v2", "-z", "--untracked-files=all"], None)?))
}

/// Diff of one file: HEAD vs index when `staged`, else index vs working tree.
/// `old_path` lets a staged rename show as a rename; an untracked file shows as all added.
#[tauri::command(async)]
fn file_diff(repo: String, path: String, old_path: Option<String>, staged: bool, untracked: bool) -> Result<String, String> {
    if untracked {
        // --no-index exits 1 when the files differ.
        return git_exit_ok(&repo, &["diff", "--no-color", "--no-ext-diff", "--no-index", "--", "/dev/null", &path], None, &[0, 1]);
    }
    // Literal pathspecs: names like `*.txt` or `:x` mean that exact file.
    let mut args = vec!["--literal-pathspecs", "diff", "--no-color", "--no-ext-diff"];
    if staged {
        args.extend(["--cached", "-M"]);
    }
    args.extend(["--", &path]);
    args.extend(old_path.as_deref());
    git(&repo, &args, None)
}

/// Stages files: changes, new files and deletions.
#[tauri::command(async)]
fn stage(repo: String, paths: Vec<String>) -> Result<(), String> {
    let mut args = vec!["--literal-pathspecs", "add", "--"];
    args.extend(paths.iter().map(String::as_str));
    git(&repo, &args, None).map(drop)
}

/// Unstages files, keeping their working tree changes.
#[tauri::command(async)]
fn unstage(repo: String, paths: Vec<String>) -> Result<(), String> {
    // Before the first commit there is no HEAD to restore from, so drop the files from the index.
    let unborn = git(&repo, &["rev-parse", "--verify", "-q", "HEAD"], None).is_err();
    let mut args = if unborn {
        vec!["--literal-pathspecs", "rm", "--cached", "-q", "--"]
    } else {
        vec!["--literal-pathspecs", "restore", "--staged", "--"]
    };
    args.extend(paths.iter().map(String::as_str));
    git(&repo, &args, None).map(drop)
}

/// Commits the staged changes with `message`; returns git's summary and what hooks or git
/// printed on stderr.
#[tauri::command(async)]
fn commit(repo: String, message: String) -> Result<(String, String), String> {
    git_both(&repo, &["commit", "-F", "-"], Some(&message), &[0])
}

/// Creates branch `name` at `start` (a commit or ref); with `checkout`, also switches to it.
/// Git itself rejects invalid names, with its own message.
#[tauri::command(async)]
fn create_branch(repo: String, name: String, start: String, checkout: bool) -> Result<(), String> {
    // --end-of-options: a name like `-d` is never read as an option.
    let args: &[&str] = if checkout {
        &["switch", "-c", &name, "--end-of-options", &start]
    } else {
        &["branch", "--end-of-options", &name, &start]
    };
    git(&repo, args, None).map(drop)
}

/// Switches to local branch `name`.
#[tauri::command(async)]
fn switch_branch(repo: String, name: String) -> Result<(), String> {
    git(&repo, &["switch", "--end-of-options", &name], None).map(drop)
}

/// Checks out remote branch `remote` (`origin/dev`) as the Check Out dialog chose:
/// `local` switches to local branch `name`, `fastForward` also fast-forwards it to `remote`,
/// `create` makes local branch `name` there (tracking `remote` if `track`), `overwrite` does the
/// same over an existing branch `name`, `detached` checks out the commit without a branch.
#[tauri::command(async)]
fn checkout_remote(repo: String, remote: String, action: String, name: String, track: bool) -> Result<(), String> {
    let target = format!("refs/remotes/{remote}");
    match action.as_str() {
        "local" => switch_branch(repo, name),
        "fastForward" => {
            switch_branch(repo.clone(), name)?;
            git(&repo, &["merge", "--ff-only", "--end-of-options", &target], None).map(drop)
        }
        "create" | "overwrite" => {
            let track = if track { "--track" } else { "--no-track" };
            let create = if action == "create" { "-c" } else { "-C" };
            git(&repo, &["switch", track, create, &name, "--end-of-options", &target], None).map(drop)
        }
        "detached" => git(&repo, &["switch", "--detach", "--end-of-options", &target], None).map(drop),
        _ => Err(format!("unknown checkout action: {action}")),
    }
}

/// Commits local branch `local` has that remote branch `remote` lacks, and the reverse.
#[tauri::command(async)]
fn ahead_behind(repo: String, local: String, remote: String) -> Result<(u32, u32), String> {
    let range = format!("refs/heads/{local}...refs/remotes/{remote}");
    let out = git(&repo, &["rev-list", "--left-right", "--count", &range], None)?;
    let mut n = out.split_whitespace().map(|n| n.parse().unwrap_or(0));
    Ok((n.next().unwrap_or(0), n.next().unwrap_or(0)))
}

/// Current branch name, or empty when HEAD is detached.
#[tauri::command(async)]
fn head_branch(repo: String) -> Result<String, String> {
    Ok(git(&repo, &["branch", "--show-current"], None)?.trim().to_owned())
}

/// Pulls like SmartGit: fetch all remotes, then merge or rebase as git config says
/// (`pull.rebase`), stashing local changes around it; `merge` merges even if config says rebase.
/// Returns git's output; `progress` gets each line git reports meanwhile.
fn pull(repo: String, merge: bool, progress: &dyn Fn(&str)) -> Result<String, String> {
    let mut args = vec!["pull", "--progress", "--all", "--autostash"];
    if merge {
        args.push("--no-rebase");
    }
    git_progress(&repo, &args, progress)
}

/// Untracked files that the upstream branch has too, so they block a pull (checked after it fetched).
#[tauri::command(async)]
fn blocking_untracked(repo: String) -> Result<Vec<String>, String> {
    let untracked = git(&repo, &["ls-files", "-z", "--others", "--exclude-standard"], None)?;
    // Exit 128: no upstream, so nothing can block.
    let upstream = git_exit_ok(&repo, &["ls-tree", "-r", "-z", "--name-only", "@{upstream}"], None, &[0, 128])?;
    let incoming: std::collections::HashSet<&str> = upstream.split('\0').collect();
    Ok(untracked.split('\0').filter(|p| !p.is_empty() && incoming.contains(p)).map(str::to_owned).collect())
}

/// Saves untracked `paths` to a stash and removes them from the working tree.
#[tauri::command(async)]
fn stash_untracked(repo: String, paths: Vec<String>) -> Result<(), String> {
    let mut args = vec!["--literal-pathspecs", "stash", "push", "--include-untracked", "-m", "Untracked files before Pull", "--"];
    args.extend(paths.iter().map(String::as_str));
    git(&repo, &args, None).map(drop)
}

/// When a pull would rebase (per git config) and the local commits to rebase include a merge
/// commit, returns its short id; SmartGit then asks whether to merge instead.
#[tauri::command(async)]
fn pull_merge_commit(repo: String) -> Result<Option<String>, String> {
    let branch = head_branch(repo.clone())?;
    let setting = |key: &str| {
        git_exit_ok(&repo, &["config", "--type=bool-or-str", "--get", key], None, &[0, 1]).map(|v| v.trim().to_owned())
    };
    let mut rebase = setting(&format!("branch.{branch}.rebase"))?;
    if rebase.is_empty() {
        rebase = setting("pull.rebase")?;
    }
    // `merges` keeps merge commits when rebasing; plain and interactive rebases flatten them.
    if branch.is_empty() || !matches!(rebase.as_str(), "true" | "interactive" | "i") {
        return Ok(None);
    }
    // Exit 128: no upstream, so nothing to rebase onto.
    let out = git_exit_ok(&repo, &["rev-list", "--merges", "--max-count=1", "--abbrev-commit", "@{upstream}..HEAD"], None, &[0, 128])?;
    Ok(Some(out.trim().to_owned()).filter(|s| !s.is_empty()))
}

/// "rebasing", "merging", "cherry-picking" or "reverting" while one waits for conflicts to be resolved, else empty.
#[tauri::command(async)]
fn repo_state(repo: String) -> Result<String, String> {
    let dir = std::path::PathBuf::from(git(&repo, &["rev-parse", "--absolute-git-dir"], None)?.trim());
    // `git am` also uses rebase-apply, marked by an `applying` file.
    let am = dir.join("rebase-apply/applying").exists();
    let state = if dir.join("rebase-merge").exists() || (dir.join("rebase-apply").exists() && !am) {
        "rebasing"
    } else if dir.join("MERGE_HEAD").exists() {
        "merging"
    } else if dir.join("CHERRY_PICK_HEAD").exists() {
        "cherry-picking"
    } else if dir.join("REVERT_HEAD").exists() {
        "reverting"
    } else {
        ""
    };
    Ok(state.into())
}

/// Continues the rebase, merge, cherry-pick or revert in progress, or aborts it when `abort`.
#[tauri::command(async)]
fn finish_operation(repo: String, abort: bool) -> Result<(), String> {
    let op = match repo_state(repo.clone())?.as_str() {
        "rebasing" => "rebase",
        "merging" => "merge",
        "cherry-picking" => "cherry-pick",
        "reverting" => "revert",
        _ => return Err("No rebase, merge, cherry-pick or revert in progress".into()),
    };
    git(&repo, &[op, if abort { "--abort" } else { "--continue" }], None).map(drop)
}

#[derive(Serialize)]
struct Stash {
    /// `stash@{0}` is the latest.
    name: String,
    sha: String,
    /// Commit holding the stashed untracked files, if any.
    untracked: Option<String>,
    message: String,
}

/// Saved stashes, latest first.
#[tauri::command(async)]
fn stashes(repo: String) -> Result<Vec<Stash>, String> {
    let out = git(&repo, &["stash", "list", "--format=%gd%x1f%H%x1f%P%x1f%gs"], None)?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let mut f = line.splitn(4, '\x1f');
            Some(Stash {
                name: f.next()?.to_owned(),
                sha: f.next()?.to_owned(),
                untracked: f.next()?.split_whitespace().nth(2).map(str::to_owned),
                message: f.next()?.to_owned(),
            })
        })
        .collect())
}

/// Checks that stash `name` is still commit `sha`, so a changed stash list never hits the wrong one.
fn check_stash(repo: &str, name: &str, sha: &str) -> Result<(), String> {
    let current = git_exit_ok(repo, &["rev-parse", "--verify", "--quiet", "--end-of-options", name], None, &[0, 1])?;
    if !name.starts_with("stash@{") || current.trim() != sha {
        return Err("The stash list has changed; look at it again and retry".into());
    }
    Ok(())
}

/// Applies stash `name` (commit `sha`) to the working tree; `index` restores staged changes too,
/// `drop` removes the stash once it applied cleanly.
#[tauri::command(async)]
fn apply_stash(repo: String, name: String, sha: String, index: bool, drop: bool) -> Result<(), String> {
    check_stash(&repo, &name, &sha)?;
    let mut args = vec!["stash", if drop { "pop" } else { "apply" }];
    if index {
        args.push("--index");
    }
    args.push(&name);
    git(&repo, &args, None).map(|_| ())
}

/// Deletes stash `name` (commit `sha`).
#[tauri::command(async)]
fn drop_stash(repo: String, name: String, sha: String) -> Result<(), String> {
    check_stash(&repo, &name, &sha)?;
    git(&repo, &["stash", "drop", &name], None).map(|_| ())
}

/// Names of the configured remotes.
#[tauri::command(async)]
fn remotes(repo: String) -> Result<Vec<String>, String> {
    Ok(git(&repo, &["remote"], None)?.lines().map(str::to_owned).collect())
}

/// Pushes the current branch to its upstream; with `remote`, pushes it there under the same
/// name and makes that its upstream. `progress` gets each line git reports meanwhile.
fn push(repo: String, remote: Option<String>, progress: &dyn Fn(&str)) -> Result<(), String> {
    match remote {
        Some(remote) => git_progress(&repo, &["push", "--progress", "-u", "--end-of-options", &remote, "HEAD"], progress),
        None => git_progress(&repo, &["push", "--progress"], progress),
    }
    .map(drop)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Runs `f` on the blocking thread pool, so a git command waiting on the network or a
/// password prompt does not hold one of the async worker threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command(rename = "pull")]
async fn pull_command(app: tauri::AppHandle, repo: String, merge: bool) -> Result<String, String> {
    blocking(move || pull(repo, merge, &|line| drop(app.emit("git-progress", line)))).await
}

#[tauri::command(rename = "push")]
async fn push_command(app: tauri::AppHandle, repo: String, remote: Option<String>) -> Result<(), String> {
    blocking(move || push(repo, remote, &|line| drop(app.emit("git-progress", line)))).await
}

/// Answer to a password prompt shown by the `askpass` event; None if cancelled.
#[tauri::command]
fn askpass_answer(id: u64, answer: Option<String>) {
    askpass::answer(id, answer);
}

pub fn run() {
    // Started by git or ssh as the askpass helper: relay the prompt and exit.
    if let (Ok(value), Some(prompt)) = (std::env::var(askpass::VAR), std::env::args().nth(1)) {
        std::process::exit(match askpass::relay(&value, &prompt) {
            Ok(answer) => {
                println!("{answer}");
                0
            }
            Err(()) => 1,
        });
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();
            askpass::listen(move |id, prompt| {
                let _ = handle.emit("askpass", serde_json::json!({ "id": id, "prompt": prompt }));
            })?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![open_repo, branches, log, show, status, file_diff, stage, unstage, commit, create_branch, switch_branch, checkout_remote, ahead_behind, head_branch, pull_merge_commit, blocking_untracked, stash_untracked, commit_files, commit_diff, pull_command, push_command, stop_remote, stashes, apply_stash, drop_stash, remotes, repo_state, finish_operation, askpass_answer])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::{ahead_behind, apply_stash, drop_stash, stashes, blocking_untracked, error_text, git_progress, stop_remote, finish_operation, repo_state, head_branch, stash_untracked, branches, checkout_remote, commit, commit_diff, commit_files, create_branch, file_diff, pull, pull_merge_commit, push, remotes, switch_branch, git, parse_status, stage, status, unstage, FileStatus};
    use std::path::PathBuf;

    /// Empty repo in a temp dir named after the test; returns its dir and path string.
    fn temp_repo(tag: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("smartgit-clone-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = dir.to_str().unwrap().to_owned();
        git(&repo, &["init", "-q"], None).unwrap();
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
            git(&repo, &["config", k, v], None).unwrap();
        }
        (dir, repo)
    }

    /// Index and worktree letters per path, as `"XY path"`.
    fn states(repo: &str) -> Vec<String> {
        status(repo.into()).unwrap().iter().map(|f| format!("{}{} {}", f.index, f.worktree, f.path)).collect()
    }

    #[test]
    fn git_reads_stdin() {
        let sha = git(".", &["hash-object", "--stdin"], Some("hello\n")).unwrap();
        assert_eq!(sha.trim(), "ce013625030ba8dba906f756967f9e9ca394464a");
    }

    fn file(path: &str, old_path: Option<&str>, index: char, worktree: char) -> FileStatus {
        FileStatus { path: path.into(), old_path: old_path.map(Into::into), index, worktree }
    }

    #[test]
    fn parse_status_reads_every_kind_of_entry() {
        let h = "0000000000000000000000000000000000000000";
        let out = [
            format!("1 A. N... 000000 100644 100644 {h} {h} added.txt"),
            format!("1 .D N... 100644 100644 000000 {h} {h} del.txt"),
            format!("1 MM N... 100644 100644 100644 {h} {h} dir/mod file.txt"),
            format!("2 R. N... 100644 100644 100644 {h} {h} R100 new name.txt"),
            "old name.txt".into(),
            format!("u UU N... 100644 100644 100644 100644 {h} {h} {h} conf.txt"),
            "? untracked file.txt".into(),
            String::new(),
        ]
        .join("\0");
        assert_eq!(
            parse_status(&out),
            [
                file("added.txt", None, 'A', '.'),
                file("del.txt", None, '.', 'D'),
                file("dir/mod file.txt", None, 'M', 'M'),
                file("new name.txt", Some("old name.txt"), 'R', '.'),
                file("conf.txt", None, 'U', 'U'),
                file("untracked file.txt", None, '?', '?'),
            ]
        );
    }

    #[test]
    fn file_diff_of_untracked_file_is_all_added() {
        let (dir, repo) = temp_repo("untracked-diff");
        std::fs::write(dir.join("new file.txt"), "one\ntwo\n").unwrap();
        let diff = file_diff(repo, "new file.txt".into(), None, false, true);
        std::fs::remove_dir_all(&dir).unwrap();
        let diff = diff.unwrap();
        assert!(diff.contains("new file mode"), "{diff}");
        assert!(diff.contains("+one\n+two\n"), "{diff}");
    }

    #[test]
    fn stage_and_unstage_before_and_after_first_commit() {
        let (dir, repo) = temp_repo("stage");
        let p = |s: &str| vec![s.to_owned()];
        std::fs::write(dir.join("a*.txt"), "one\n").unwrap();
        std::fs::write(dir.join("ab.txt"), "other\n").unwrap();

        // No HEAD yet; the `*` must not match ab.txt.
        stage(repo.clone(), p("a*.txt")).unwrap();
        assert_eq!(states(&repo), ["A. a*.txt", "?? ab.txt"]);
        unstage(repo.clone(), p("a*.txt")).unwrap();
        assert_eq!(states(&repo), ["?? a*.txt", "?? ab.txt"]);

        stage(repo.clone(), p("a*.txt")).unwrap();
        git(&repo, &["commit", "-qm", "base"], None).unwrap();
        std::fs::write(dir.join("a*.txt"), "two\n").unwrap();
        stage(repo.clone(), p("a*.txt")).unwrap();
        assert_eq!(states(&repo), ["M. a*.txt", "?? ab.txt"]);
        unstage(repo.clone(), p("a*.txt")).unwrap();
        assert_eq!(states(&repo), [".M a*.txt", "?? ab.txt"]);

        // A staged rename is undone by unstaging both paths.
        git(&repo, &["checkout", "-q", "--", "."], None).unwrap();
        git(&repo, &["--literal-pathspecs", "mv", "a*.txt", "c.txt"], None).unwrap();
        assert_eq!(states(&repo), ["R. c.txt", "?? ab.txt"]);
        unstage(repo.clone(), vec!["c.txt".into(), "a*.txt".into()]).unwrap();
        let after = states(&repo);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(after, [".D a*.txt", "?? ab.txt", "?? c.txt"]);
    }

    #[test]
    fn commit_uses_message_as_given_and_fails_with_nothing_staged() {
        let (dir, repo) = temp_repo("commit");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let nothing = commit(repo.clone(), "x".into());
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        let message = "Subject with \"quotes\" and $HOME\n\nBody line";
        let hook = dir.join(".git/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\necho hook says hi >&2\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let done = commit(repo.clone(), message.into());
        let logged = git(&repo, &["log", "-1", "--format=%B"], None);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!nothing.unwrap_err().is_empty(), "error must explain itself");
        let (summary, output) = done.unwrap();
        assert!(summary.contains("Subject with"));
        #[cfg(unix)]
        assert_eq!(output, "hook says hi");
        assert_eq!(logged.unwrap().trim_end(), message);
    }

    #[test]
    fn branches_marks_only_the_current_one() {
        let (dir, repo) = temp_repo("branches");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        commit(repo.clone(), "base".into()).unwrap();
        git(&repo, &["switch", "-qc", "feature"], None).unwrap();
        git(&repo, &["tag", "v1"], None).unwrap();
        let list = branches(repo.clone());
        std::fs::remove_dir_all(&dir).unwrap();
        let current: Vec<_> = list.unwrap().into_iter().filter(|b| b.current).map(|b| (b.kind, b.name)).collect();
        assert_eq!(current, [("heads".to_owned(), "feature".to_owned())]);
    }

    #[test]
    fn create_branch_with_and_without_checkout() {
        let (dir, repo) = temp_repo("create-branch");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        commit(repo.clone(), "base".into()).unwrap();
        let first = git(&repo, &["rev-parse", "HEAD"], None).unwrap().trim().to_owned();
        let start = git(&repo, &["branch", "--show-current"], None).unwrap().trim().to_owned();

        create_branch(repo.clone(), "feat".into(), "HEAD".into(), false).unwrap();
        create_branch(repo.clone(), "feat2".into(), first, true).unwrap();
        let bad_name = create_branch(repo.clone(), "bad name".into(), "HEAD".into(), false);
        // Without --end-of-options this would run `git branch -d feat` and delete feat.
        let option_like = create_branch(repo.clone(), "-d".into(), "feat".into(), false);

        let list = branches(repo.clone()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let mut names: Vec<_> = list.iter().map(|b| (b.name.as_str(), b.current)).collect();
        names.sort();
        let mut want = vec![("feat", false), ("feat2", true), (start.as_str(), false)];
        want.sort();
        assert_eq!(names, want);
        assert!(!bad_name.unwrap_err().is_empty());
        assert!(option_like.is_err());
    }

    #[test]
    fn switch_to_local_and_remote_branches() {
        let (dir, repo) = temp_repo("switch");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        commit(repo.clone(), "base".into()).unwrap();
        create_branch(repo.clone(), "feat".into(), "HEAD".into(), false).unwrap();
        git(&repo, &["remote", "add", "origin", "/nonexistent"], None).unwrap();
        git(&repo, &["update-ref", "refs/remotes/origin/team/rb", "HEAD"], None).unwrap();

        switch_branch(repo.clone(), "feat".into()).unwrap();
        let on_feat = git(&repo, &["branch", "--show-current"], None).unwrap();
        let missing = switch_branch(repo.clone(), "nope".into());
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(on_feat.trim(), "feat");
        assert!(!missing.unwrap_err().is_empty());
    }

    #[test]
    fn checkout_remote_local_fast_forward_create_overwrite_and_detached() {
        let (dir, repo) = temp_repo("checkout-remote");
        let commit_file = |text: &str| {
            std::fs::write(dir.join("a.txt"), text).unwrap();
            stage(repo.clone(), vec!["a.txt".into()]).unwrap();
            commit(repo.clone(), text.into()).unwrap();
        };
        commit_file("one\n");
        let main = git(&repo, &["branch", "--show-current"], None).unwrap().trim().to_owned();
        create_branch(repo.clone(), "dev".into(), "HEAD".into(), false).unwrap();
        commit_file("two\n");
        git(&repo, &["remote", "add", "origin", "/nonexistent"], None).unwrap();
        git(&repo, &["update-ref", "refs/remotes/origin/dev", "HEAD"], None).unwrap();
        let head = || git(&repo, &["rev-parse", "HEAD"], None).unwrap();
        let current = || git(&repo, &["branch", "--show-current"], None).unwrap().trim().to_owned();
        let remote_sha = head();

        let behind = ahead_behind(repo.clone(), "dev".into(), "origin/dev".into());
        checkout_remote(repo.clone(), "origin/dev".into(), "local".into(), "dev".into(), false).unwrap();
        let local = (current(), head() == remote_sha);
        switch_branch(repo.clone(), main.clone()).unwrap();
        checkout_remote(repo.clone(), "origin/dev".into(), "fastForward".into(), "dev".into(), false).unwrap();
        let fast_forwarded = (current(), head() == remote_sha);
        checkout_remote(repo.clone(), "origin/dev".into(), "create".into(), "dev2".into(), true).unwrap();
        let tracked = git(&repo, &["rev-parse", "--abbrev-ref", "dev2@{upstream}"], None);
        checkout_remote(repo.clone(), "origin/dev".into(), "create".into(), "dev3".into(), false).unwrap();
        let untracked = git(&repo, &["rev-parse", "--abbrev-ref", "dev3@{upstream}"], None);
        let exists = checkout_remote(repo.clone(), "origin/dev".into(), "create".into(), "dev3".into(), false);
        create_branch(repo.clone(), "stale".into(), "HEAD~1".into(), false).unwrap();
        checkout_remote(repo.clone(), "origin/dev".into(), "overwrite".into(), "stale".into(), true).unwrap();
        let overwritten = (current(), head() == remote_sha);
        let overwritten_upstream = git(&repo, &["rev-parse", "--abbrev-ref", "stale@{upstream}"], None);
        checkout_remote(repo.clone(), "origin/dev".into(), "detached".into(), "".into(), false).unwrap();
        let detached = (current(), head() == remote_sha);
        commit_file("three\n");
        create_branch(repo.clone(), "ahead".into(), "HEAD".into(), false).unwrap();
        let ahead = ahead_behind(repo.clone(), "ahead".into(), "origin/dev".into());
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(behind.unwrap(), (0, 1));
        assert_eq!(local, ("dev".into(), false));
        assert_eq!(fast_forwarded, ("dev".into(), true));
        assert_eq!(tracked.unwrap().trim(), "origin/dev");
        assert!(untracked.is_err());
        assert!(exists.is_err());
        assert_eq!(overwritten, ("stale".into(), true));
        assert_eq!(overwritten_upstream.unwrap().trim(), "origin/dev");
        assert_eq!(detached, ("".into(), true));
        assert_eq!(ahead.unwrap(), (1, 0));
    }

    #[test]
    fn switch_blocked_by_local_changes_keeps_branch_and_changes() {
        let (dir, repo) = temp_repo("switch-blocked");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        commit(repo.clone(), "base".into()).unwrap();
        let start = git(&repo, &["branch", "--show-current"], None).unwrap();
        create_branch(repo.clone(), "other".into(), "HEAD".into(), true).unwrap();
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        commit(repo.clone(), "other".into()).unwrap();
        std::fs::write(dir.join("a.txt"), "local edit\n").unwrap();

        let blocked = switch_branch(repo.clone(), start.trim().into());
        let still_on = git(&repo, &["branch", "--show-current"], None).unwrap();
        let content = std::fs::read_to_string(dir.join("a.txt")).unwrap();
        let stashes = git(&repo, &["stash", "list"], None).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(!blocked.unwrap_err().is_empty());
        assert_eq!(still_on.trim(), "other");
        assert_eq!(content, "local edit\n");
        assert_eq!(stashes, "");
    }

    /// Upstream repo with one commit, and a clone of it set to rebase on pull.
    fn upstream_and_clone(tag: &str) -> (PathBuf, String, PathBuf, String) {
        let (up_dir, up) = temp_repo(&format!("{tag}-up"));
        std::fs::write(up_dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(up_dir.join("b.txt"), "b\n").unwrap();
        stage(up.clone(), vec!["a.txt".into(), "b.txt".into()]).unwrap();
        commit(up.clone(), "base".into()).unwrap();
        let (down_dir, down) = temp_repo(&format!("{tag}-down"));
        std::fs::remove_dir_all(&down_dir).unwrap();
        git(&up, &["clone", "-q", &up, &down], None).unwrap();
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false"), ("pull.rebase", "true")] {
            git(&down, &["config", k, v], None).unwrap();
        }
        (up_dir, up, down_dir, down)
    }

    #[test]
    fn pull_rebases_and_keeps_local_changes() {
        let (up_dir, up, down_dir, down) = upstream_and_clone("pull");
        std::fs::write(up_dir.join("a.txt"), "one\ntwo\n").unwrap();
        stage(up.clone(), vec!["a.txt".into()]).unwrap();
        commit(up.clone(), "upstream".into()).unwrap();
        std::fs::write(down_dir.join("b.txt"), "b2\n").unwrap();
        stage(down.clone(), vec!["b.txt".into()]).unwrap();
        commit(down.clone(), "local".into()).unwrap();
        std::fs::write(down_dir.join("b.txt"), "b3 uncommitted\n").unwrap();
        git(&down, &["fetch", "-q"], None).unwrap();
        let ahead_behind = |repo: &str| branches(repo.into()).unwrap().into_iter().find(|b| b.current).map(|b| (b.ahead, b.behind));
        let before = ahead_behind(&down);

        let result = pull(down.clone(), false, &|_| ());
        let after = ahead_behind(&down);
        let subjects = git(&down, &["log", "--format=%s"], None).unwrap();
        let b = std::fs::read_to_string(down_dir.join("b.txt")).unwrap();
        let st = states(&down);
        std::fs::remove_dir_all(&up_dir).unwrap();
        std::fs::remove_dir_all(&down_dir).unwrap();

        result.unwrap();
        assert_eq!(before, Some((1, 1)));
        assert_eq!(after, Some((1, 0)));
        assert_eq!(subjects, "local\nupstream\nbase\n");
        assert_eq!(b, "b3 uncommitted\n");
        assert_eq!(st, [".M b.txt"]);
    }

    #[test]
    fn pull_merge_commit_found_only_when_rebasing_over_a_local_merge() {
        let (up_dir, up, down_dir, down) = upstream_and_clone("pull-merge-commit");
        std::fs::write(up_dir.join("a.txt"), "one\nupstream\n").unwrap();
        stage(up.clone(), vec!["a.txt".into()]).unwrap();
        commit(up.clone(), "upstream".into()).unwrap();
        let main = head_branch(down.clone()).unwrap();
        let clean = pull_merge_commit(down.clone());
        create_branch(down.clone(), "side".into(), "HEAD".into(), true).unwrap();
        std::fs::write(down_dir.join("b.txt"), "side\n").unwrap();
        stage(down.clone(), vec!["b.txt".into()]).unwrap();
        commit(down.clone(), "side".into()).unwrap();
        switch_branch(down.clone(), main.clone()).unwrap();
        git(&down, &["merge", "-q", "--no-ff", "--no-edit", "side"], None).unwrap();
        let merge_sha = git(&down, &["rev-parse", "--short", "HEAD"], None).unwrap().trim().to_owned();

        let found = pull_merge_commit(down.clone());
        git(&down, &["config", "pull.rebase", "merges"], None).unwrap();
        let keeps_merges = pull_merge_commit(down.clone());
        git(&down, &["config", &format!("branch.{main}.rebase"), "false"], None).unwrap();
        let branch_says_merge = pull_merge_commit(down.clone());
        let merged = pull(down.clone(), true, &|_| ());
        let parents = git(&down, &["log", "-1", "--format=%P"], None).unwrap();
        std::fs::remove_dir_all(&up_dir).unwrap();
        std::fs::remove_dir_all(&down_dir).unwrap();

        assert_eq!(clean.unwrap(), None);
        assert_eq!(found.unwrap(), Some(merge_sha));
        assert_eq!(keeps_merges.unwrap(), None);
        assert_eq!(branch_says_merge.unwrap(), None);
        merged.unwrap();
        assert_eq!(parents.split_whitespace().count(), 2, "pull with merge creates a merge commit");
    }

    #[test]
    fn pull_blocked_by_untracked_file_works_after_stashing_it() {
        let (up_dir, up, down_dir, down) = upstream_and_clone("pull-untracked");
        std::fs::write(up_dir.join("new.txt"), "from upstream\n").unwrap();
        stage(up.clone(), vec!["new.txt".into()]).unwrap();
        commit(up.clone(), "add new".into()).unwrap();
        std::fs::write(down_dir.join("new.txt"), "mine\n").unwrap();
        std::fs::write(down_dir.join("other.txt"), "keep\n").unwrap();

        let blocked = pull(down.clone(), false, &|_| ());
        let blocking = blocking_untracked(down.clone()).unwrap();
        stash_untracked(down.clone(), blocking.clone()).unwrap();
        let retried = pull(down.clone(), false, &|_| ());
        let new = std::fs::read_to_string(down_dir.join("new.txt")).unwrap();
        let st = states(&down);
        let stash = git(&down, &["stash", "list"], None).unwrap();
        let stashed = git(&down, &["show", "stash@{0}^3:new.txt"], None).unwrap();
        std::fs::remove_dir_all(&up_dir).unwrap();
        std::fs::remove_dir_all(&down_dir).unwrap();

        assert!(blocked.is_err());
        assert_eq!(blocking, ["new.txt"]);
        retried.unwrap();
        assert_eq!(new, "from upstream\n");
        assert_eq!(st, ["?? other.txt"]);
        assert_eq!(stash.lines().count(), 1);
        assert_eq!(stashed, "mine\n");
    }

    #[test]
    fn pull_conflict_is_reported_and_shows_in_status() {
        let (up_dir, up, down_dir, down) = upstream_and_clone("pull-conflict");
        std::fs::write(up_dir.join("a.txt"), "upstream\n").unwrap();
        stage(up.clone(), vec!["a.txt".into()]).unwrap();
        commit(up.clone(), "upstream".into()).unwrap();
        std::fs::write(down_dir.join("a.txt"), "local\n").unwrap();
        stage(down.clone(), vec!["a.txt".into()]).unwrap();
        commit(down.clone(), "local".into()).unwrap();

        let lines = std::cell::RefCell::new(Vec::new());
        let result = pull(down.clone(), false, &|l| lines.borrow_mut().push(l.to_owned()));
        let st = states(&down);
        std::fs::remove_dir_all(&up_dir).unwrap();
        std::fs::remove_dir_all(&down_dir).unwrap();

        let err = result.unwrap_err();
        assert!(!err.is_empty());
        assert!(!err.contains("% ("), "progress left in the error: {err}");
        assert!(lines.borrow().iter().any(|l| l.contains("% (")), "no progress reported");
        assert_eq!(st, ["UU a.txt"]);
    }

    #[test]
    fn cherry_pick_and_revert_states_continue_and_abort_but_am_is_not_rebasing() {
        let (dir, repo) = temp_repo("pick-revert");
        let commit_file = |text: &str| {
            std::fs::write(dir.join("a.txt"), text).unwrap();
            stage(repo.clone(), vec!["a.txt".into()]).unwrap();
            commit(repo.clone(), text.trim().into()).unwrap();
        };
        commit_file("base\n");
        git(&repo, &["switch", "-q", "-c", "other"], None).unwrap();
        commit_file("other\n");
        git(&repo, &["switch", "-q", "-"], None).unwrap();
        commit_file("main\n");

        let patch = git(&repo, &["format-patch", "-1", "--stdout", "other"], None).unwrap();
        git(&repo, &["am", "-q"], Some(&patch)).unwrap_err();
        let applying = repo_state(repo.clone()).unwrap();
        git(&repo, &["am", "--abort"], None).unwrap();
        git(&repo, &["cherry-pick", "other"], None).unwrap_err();
        let picking = repo_state(repo.clone()).unwrap();
        std::fs::write(dir.join("a.txt"), "both\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        finish_operation(repo.clone(), false).unwrap();
        let picked = (repo_state(repo.clone()).unwrap(), git(&repo, &["log", "-1", "--format=%s"], None).unwrap());
        git(&repo, &["revert", "--no-edit", "HEAD~1"], None).unwrap_err();
        let reverting = repo_state(repo.clone()).unwrap();
        finish_operation(repo.clone(), true).unwrap();
        let reverted = (repo_state(repo.clone()).unwrap(), std::fs::read_to_string(dir.join("a.txt")).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(applying, "");
        assert_eq!(picking, "cherry-picking");
        assert_eq!(picked, ("".into(), "other\n".into()));
        assert_eq!(reverting, "reverting");
        assert_eq!(reverted, ("".into(), "both\n".into()));
    }

    #[test]
    fn conflicted_rebase_continues_and_conflicted_merge_aborts() {
        let (up_dir, up, down_dir, down) = upstream_and_clone("finish-op");
        std::fs::write(up_dir.join("a.txt"), "upstream\n").unwrap();
        stage(up.clone(), vec!["a.txt".into()]).unwrap();
        commit(up.clone(), "upstream".into()).unwrap();
        std::fs::write(down_dir.join("a.txt"), "local\n").unwrap();
        stage(down.clone(), vec!["a.txt".into()]).unwrap();
        commit(down.clone(), "local".into()).unwrap();
        let before = git(&down, &["rev-parse", "HEAD"], None).unwrap();

        let idle = repo_state(down.clone()).unwrap();
        pull(down.clone(), false, &|_| ()).unwrap_err();
        let rebasing = repo_state(down.clone()).unwrap();
        let unresolved = finish_operation(down.clone(), false);
        std::fs::write(down_dir.join("a.txt"), "both\n").unwrap();
        stage(down.clone(), vec!["a.txt".into()]).unwrap();
        let continued = finish_operation(down.clone(), false);
        let after_rebase = repo_state(down.clone()).unwrap();
        let subjects = git(&down, &["log", "--format=%s"], None).unwrap();

        git(&down, &["reset", "-q", "--hard", before.trim()], None).unwrap();
        pull(down.clone(), true, &|_| ()).unwrap_err();
        let merging = repo_state(down.clone()).unwrap();
        let aborted = finish_operation(down.clone(), true);
        let after_merge = repo_state(down.clone()).unwrap();
        let a = std::fs::read_to_string(down_dir.join("a.txt")).unwrap();
        let nothing = finish_operation(down.clone(), true);
        std::fs::remove_dir_all(&up_dir).unwrap();
        std::fs::remove_dir_all(&down_dir).unwrap();

        assert_eq!(idle, "");
        assert_eq!(rebasing, "rebasing");
        assert!(unresolved.is_err());
        continued.unwrap();
        assert_eq!(after_rebase, "");
        assert_eq!(subjects, "local\nupstream\nbase\n");
        assert_eq!(merging, "merging");
        aborted.unwrap();
        assert_eq!(after_merge, "");
        assert_eq!(a, "local\n");
        assert!(nothing.is_err());
    }

    #[test]
    fn error_text_keeps_what_follows_the_last_progress_line() {
        let seg = |t: &str, r: bool| (t.to_owned(), r);
        let segments = [
            seg("remote: Counting objects: 50% (1/2)", true),
            seg("remote: Total 2 (delta 0)", false),
            seg("Unpacking objects: 100% (2/2), done.", false),
            seg("error: could not apply 1a2b3c", false),
            seg("hint: Resolve all conflicts", false),
        ];
        assert_eq!(error_text(&segments), "error: could not apply 1a2b3c\nhint: Resolve all conflicts");
        assert_eq!(error_text(&segments[3..]), "error: could not apply 1a2b3c\nhint: Resolve all conflicts");
        assert_eq!(error_text(&segments[..3]), "");
    }

    #[test]
    fn stop_remote_ends_git_and_the_processes_it_started() {
        let (dir, repo) = temp_repo("stop");
        let start = std::time::Instant::now();
        let r = repo.clone();
        let run = std::thread::spawn(move || git_progress(&r, &["-c", "alias.wait=!sleep 30", "wait"], &|_| ()));
        while !super::RUNNING.lock().unwrap().as_ref().is_some_and(|m| m.contains_key(&repo)) {
            assert!(start.elapsed().as_secs() < 5, "git never started");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        stop_remote(repo.clone()).unwrap();
        let result = run.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(result.unwrap_err(), "Stopped");
        assert!(start.elapsed().as_secs() < 10, "sleep kept running");
        stop_remote(repo).unwrap();
    }

    #[test]
    fn stashes_list_show_apply_and_drop() {
        let (dir, repo) = temp_repo("stashes");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        commit(repo.clone(), "base".into()).unwrap();
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into()]).unwrap();
        git(&repo, &["stash", "push", "-q", "-m", "first"], None).unwrap();
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        git(&repo, &["stash", "push", "-q", "--include-untracked", "-m", "second"], None).unwrap();

        let list = stashes(repo.clone()).unwrap();
        let tracked = commit_files(repo.clone(), list[0].sha.clone()).unwrap();
        let untracked_sha = list[0].untracked.clone().unwrap();
        let untracked = commit_files(repo.clone(), untracked_sha.clone()).unwrap();
        let untracked_diff = commit_diff(repo.clone(), untracked_sha, "new.txt".into(), None).unwrap();
        let wrong = drop_stash(repo.clone(), "stash@{0}".into(), list[1].sha.clone());
        apply_stash(repo.clone(), list[0].name.clone(), list[0].sha.clone(), false, true).unwrap();
        let after_pop = (std::fs::read_to_string(dir.join("a.txt")).unwrap(), std::fs::read_to_string(dir.join("new.txt")).unwrap());
        let left = stashes(repo.clone()).unwrap();
        git(&repo, &["stash", "push", "-q", "--include-untracked"], None).unwrap();
        let again = stashes(repo.clone()).unwrap();
        let first = again.iter().find(|s| s.message.ends_with("first")).unwrap();
        apply_stash(repo.clone(), first.name.clone(), first.sha.clone(), true, false).unwrap();
        let restored = states(&repo);
        drop_stash(repo.clone(), first.name.clone(), first.sha.clone()).unwrap();
        let end = stashes(repo.clone()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "stash@{0}");
        assert!(list[0].message.ends_with(": second"), "{}", list[0].message);
        assert_eq!(list[1].untracked, None);
        assert_eq!(tracked.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        assert_eq!(untracked.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["new.txt"]);
        assert!(untracked_diff.contains("+new"), "{untracked_diff}");
        assert!(wrong.is_err());
        assert_eq!(after_pop, ("two\n".into(), "new\n".into()));
        assert_eq!(left.len(), 1);
        assert_eq!(restored, ["M. a.txt"]);
        assert_eq!(end.len(), 1);
    }

    #[test]
    fn push_to_upstream_new_branch_and_rejected() {
        let (up_dir, up) = temp_repo("push-up");
        std::fs::write(up_dir.join("a.txt"), "one\n").unwrap();
        stage(up.clone(), vec!["a.txt".into()]).unwrap();
        commit(up.clone(), "base".into()).unwrap();
        let bare = format!("{up}-bare");
        let (me_dir, me) = temp_repo("push-me");
        let (other_dir, other) = temp_repo("push-other");
        let _ = std::fs::remove_dir_all(&bare);
        git(&up, &["clone", "-q", "--bare", &up, &bare], None).unwrap();
        for (dir, repo) in [(&me_dir, &me), (&other_dir, &other)] {
            std::fs::remove_dir_all(dir).unwrap();
            git(&up, &["clone", "-q", &bare, repo], None).unwrap();
            for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false")] {
                git(repo, &["config", k, v], None).unwrap();
            }
        }
        let edit = |dir: &PathBuf, repo: &str, text: &str| {
            std::fs::write(dir.join("a.txt"), text).unwrap();
            stage(repo.into(), vec!["a.txt".into()]).unwrap();
            commit(repo.into(), text.into()).unwrap();
        };

        edit(&me_dir, &me, "mine\n");
        let to_upstream = push(me.clone(), None, &|_| ());
        create_branch(me.clone(), "feat".into(), "HEAD".into(), true).unwrap();
        edit(&me_dir, &me, "feat\n");
        let no_upstream = push(me.clone(), None, &|_| ());
        let new_branch = push(me.clone(), Some("origin".into()), &|_| ());
        let feat_upstream = branches(me.clone()).unwrap().into_iter().find(|b| b.name == "feat").unwrap().upstream;
        pull(other.clone(), false, &|_| ()).unwrap();
        edit(&other_dir, &other, "theirs\n");
        let theirs = push(other.clone(), None, &|_| ());
        switch_branch(me.clone(), "main".into()).or_else(|_| switch_branch(me.clone(), "master".into())).unwrap();
        edit(&me_dir, &me, "mine again\n");
        let rejected = push(me.clone(), None, &|_| ());
        let remote_list = remotes(me.clone());
        let bare_heads = git(&bare, &["for-each-ref", "--format=%(refname:short) %(subject)", "refs/heads"], None);
        for dir in [&up_dir, &me_dir, &other_dir] {
            std::fs::remove_dir_all(dir).unwrap();
        }
        std::fs::remove_dir_all(&bare).unwrap();

        to_upstream.unwrap();
        assert!(!no_upstream.unwrap_err().is_empty());
        new_branch.unwrap();
        assert_eq!(feat_upstream, "origin/feat");
        theirs.unwrap();
        assert!(!rejected.unwrap_err().is_empty());
        assert_eq!(remote_list.unwrap(), ["origin"]);
        assert!(bare_heads.unwrap().contains("feat feat"));
    }

    #[test]
    fn commit_files_and_diffs_cover_rename_root_and_merge() {
        let (dir, repo) = temp_repo("commit-files");
        std::fs::write(dir.join("a.txt"), "a\nb\nc\nd\n").unwrap();
        std::fs::write(dir.join("del.txt"), "x\n").unwrap();
        stage(repo.clone(), vec!["a.txt".into(), "del.txt".into()]).unwrap();
        commit(repo.clone(), "root".into()).unwrap();
        let root = git(&repo, &["rev-parse", "HEAD"], None).unwrap().trim().to_owned();
        create_branch(repo.clone(), "side".into(), "HEAD".into(), true).unwrap();
        std::fs::write(dir.join("side.txt"), "s\n").unwrap();
        stage(repo.clone(), vec!["side.txt".into()]).unwrap();
        commit(repo.clone(), "side".into()).unwrap();
        git(&repo, &["switch", "-q", "-"], None).unwrap();
        git(&repo, &["mv", "a.txt", "b.txt"], None).unwrap();
        std::fs::write(dir.join("b.txt"), "a\nb\nc\nd\ny\n").unwrap();
        std::fs::write(dir.join("new.txt"), "n\n").unwrap();
        std::fs::remove_file(dir.join("del.txt")).unwrap();
        stage(repo.clone(), vec!["b.txt".into(), "new.txt".into(), "del.txt".into()]).unwrap();
        commit(repo.clone(), "change".into()).unwrap();
        let change = git(&repo, &["rev-parse", "HEAD"], None).unwrap().trim().to_owned();
        git(&repo, &["merge", "-q", "--no-edit", "side"], None).unwrap();
        let merge = git(&repo, &["rev-parse", "HEAD"], None).unwrap().trim().to_owned();

        let letters = |sha: &str| -> Vec<String> {
            commit_files(repo.clone(), sha.into()).unwrap().iter().map(|f| format!("{} {:?} {}", f.index, f.old_path, f.path)).collect()
        };
        let (root_files, change_files, merge_files) = (letters(&root), letters(&change), letters(&merge));
        let rename = commit_diff(repo.clone(), change.clone(), "b.txt".into(), Some("a.txt".into()));
        let merged = commit_diff(repo.clone(), merge.clone(), "side.txt".into(), None);
        let bad = commit_files(repo.clone(), "--all".into());
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(root_files, ["A None a.txt", "A None del.txt"]);
        assert_eq!(change_files, ["R Some(\"a.txt\") b.txt", "D None del.txt", "A None new.txt"]);
        assert_eq!(merge_files, ["A None side.txt"]);
        let rename = rename.unwrap();
        assert!(rename.contains("rename from a.txt") && rename.contains("+y"));
        assert!(merged.unwrap().contains("+s"));
        assert!(bad.is_err());
    }

    #[test]
    fn parse_status_of_clean_tree_is_empty() {
        assert_eq!(parse_status(""), []);
    }
}
