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
