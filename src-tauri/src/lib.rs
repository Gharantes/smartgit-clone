use serde::Serialize;
use std::process::Command;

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
}

/// Runs `git -C <repo> <args>` and returns stdout, or stderr as the error.
fn git(repo: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(["-C", repo, "-c", "core.quotepath=off", "--no-pager"])
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Returns the repository's top-level directory.
#[tauri::command(async)]
fn open_repo(path: String) -> Result<String, String> {
    Ok(git(&path, &["rev-parse", "--show-toplevel"])?.trim().to_owned())
}

#[tauri::command(async)]
fn branches(repo: String) -> Result<Vec<Branch>, String> {
    let fmt = "--format=%(refname)%00%(refname:short)%00%(if)%(*objectname)%(then)%(*objectname)%(else)%(objectname)%(end)";
    let out = git(&repo, &["for-each-ref", fmt, "refs/heads", "refs/remotes", "refs/tags"])?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\0');
            let full = f.next()?;
            let name = f.next()?.to_owned();
            let sha = f.next()?.to_owned();
            let kind = full.split('/').nth(1)?.to_owned();
            (!full.ends_with("/HEAD")).then_some(Branch { name, kind, sha })
        })
        .collect())
}

#[tauri::command(async)]
fn log(repo: String) -> Result<Vec<Commit>, String> {
    let fmt = "--format=%H%x00%P%x00%an%x00%at%x00%D%x00%s";
    let out = git(&repo, &["log", "--exclude=refs/stash", "--all", "--date-order", "-n", LOG_LIMIT, fmt])?;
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
    // Only accept an object id, so the value can never be read as a git option.
    if sha.is_empty() || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("invalid commit id: {sha}"));
    }
    git(&repo, &["show", "--no-color", "--no-ext-diff", "--format=fuller", "--stat", "--patch", &sha])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![open_repo, branches, log, show])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
