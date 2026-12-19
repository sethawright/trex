//! The git calls a thread needs: find the project, make its worktree.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("cannot run git")?;
    if !out.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The main checkout of the repo that holds `dir`. From inside a worktree
/// this is still the original checkout, so a thread started there belongs
/// to the same project.
pub fn main_checkout(dir: &Path) -> Result<PathBuf> {
    let list = git(dir, &["worktree", "list", "--porcelain"])
        .with_context(|| format!("{} is not in a git repository", dir.display()))?;
    let first = list
        .lines()
        .find_map(|l| l.strip_prefix("worktree "))
        .context("git listed no worktree")?;
    Ok(PathBuf::from(first))
}

/// What a new thread's branch starts from: the remote's default branch when
/// there is one, otherwise the main checkout's current commit.
pub fn default_base(repo: &Path) -> String {
    git(repo, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .unwrap_or_else(|_| "HEAD".to_string())
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
}

/// The worktree that has `branch` checked out, when one does.
pub fn worktree_of(repo: &Path, branch: &str) -> Option<PathBuf> {
    let list = git(repo, &["worktree", "list", "--porcelain"]).ok()?;
    let wanted = format!("branch refs/heads/{branch}");
    let mut path = None;
    for line in list.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
        } else if line == wanted {
            return path;
        }
    }
    None
}

/// Accept only the registered root of a worktree with a local branch.
pub fn linked_branch(repo: &Path, path: &Path) -> Result<String> {
    let branch = git(path, &["branch", "--show-current"])?;
    if branch.is_empty() {
        bail!("detached HEAD: create a local branch before adoption");
    }
    if worktree_of(repo, &branch).and_then(|p| p.canonicalize().ok()).as_deref() != Some(path) {
        bail!("{} is not the worktree root for {branch}", path.display());
    }
    Ok(branch)
}

/// Makes a worktree at `path` on `branch`, which exists already.
pub fn add_worktree_on(repo: &Path, path: &Path, branch: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let path = path.to_str().context("the worktree path is not UTF-8")?;
    git(repo, &["worktree", "add", "--quiet", path, branch])?;
    Ok(())
}

/// The pull request of `branch`, from `gh`: the open one, or else the newest.
/// None when there is none, or when `gh` cannot say.
pub fn pull_request(repo: &Path, branch: &str) -> Option<crate::store::PullRequest> {
    let out = Command::new("gh")
        .args(["pr", "list", "--head", branch, "--state", "all", "--limit", "20"])
        .args(["--json", "number,url,state"])
        .current_dir(repo)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut found: Vec<crate::store::PullRequest> = serde_json::from_slice(&out.stdout).ok()?;
    found.sort_by_key(|pr| (pr.state != "OPEN", std::cmp::Reverse(pr.number)));
    found.into_iter().next()
}

/// The files in `worktree` that are changed or not tracked, as git lists them.
pub fn changes(worktree: &Path) -> Result<Vec<String>> {
    Ok(git(worktree, &["status", "--porcelain"])?.lines().map(str::to_string).collect())
}

/// The commit where the work in `worktree` left `base`.
pub fn merge_base(worktree: &Path, base: &str) -> Option<String> {
    git(worktree, &["merge-base", "HEAD", base]).ok().filter(|commit| !commit.is_empty())
}

/// True when the work in `worktree` differs from `base`: its commits
/// change files that the base does not have so, as a pull request would
/// show, or files are changed and not committed.
pub fn differs_from(worktree: &Path, base: &str) -> bool {
    if changes(worktree).is_ok_and(|changes| !changes.is_empty()) {
        return true;
    }
    let Some(fork) = merge_base(worktree, base) else {
        return false;
    };
    git(worktree, &["diff", "--name-only", &fork, "HEAD"]).is_ok_and(|files| !files.is_empty())
}

/// How many commits only `branch` has: no remote has them and no other
/// local branch does. Zero means that deleting the branch loses nothing: it
/// was pushed, merged, or never used.
pub fn unpushed(repo: &Path, branch: &str) -> Result<usize> {
    let others = format!("--exclude={branch}");
    // The full ref name and the closing "--": a branch can share its name
    // with a file or a folder.
    let full = format!("refs/heads/{branch}");
    let count = git(repo, &["rev-list", "--count", &full, "--not", "--remotes", &others, "--branches", "--"])?;
    count.parse().with_context(|| format!("git counted {count:?} commits"))
}

/// Removes the worktree at `path`. With `force`, its changes go with it.
pub fn remove_worktree(repo: &Path, path: &Path, force: bool) -> Result<()> {
    let path = path.to_str().context("the worktree path is not UTF-8")?;
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(path);
    git(repo, &args)?;
    Ok(())
}

pub fn delete_branch(repo: &Path, branch: &str) -> Result<()> {
    git(repo, &["branch", "--quiet", "-D", branch])?;
    Ok(())
}

/// Makes a worktree at `path` on a new branch that starts at `base`.
pub fn add_worktree(repo: &Path, path: &Path, branch: &str, base: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let path = path.to_str().context("the worktree path is not UTF-8")?;
    git(repo, &["worktree", "add", "--quiet", "-b", branch, path, base])?;
    Ok(())
}
