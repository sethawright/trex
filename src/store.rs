//! The thread store: one JSON file per thread, under the state directory.
//! A thread outlives its Rex session, so everything that must survive a
//! settle is here.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::linear::IssueLink;

use crate::agent::Agent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum State {
    // The order is the order `trex list` prints them in.
    Attn,
    Working,
    Settled,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Attn => "attn",
            State::Working => "working",
            State::Settled => "settled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Manual,
    /// Records from before the rename say `automation`.
    #[serde(alias = "automation")]
    Routine,
}

/// What the agent last reported about itself, as Rex recorded it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentStatus {
    /// idle, working, blocked, done, or error.
    pub state: String,
    /// What a blocked agent waits for, such as `permission`.
    pub kind: Option<String>,
    pub msg: Option<String>,
}

/// A pull request, as `gh` reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    /// `OPEN`, `MERGED`, or `CLOSED`.
    pub state: String,
}

impl PullRequest {
    /// Merged or closed: the work on the branch is over.
    pub fn is_done(&self) -> bool {
        self.state == "MERGED" || self.state == "CLOSED"
    }

    /// The repository, as `owner/name`, from the URL.
    pub fn repo(&self) -> Option<&str> {
        let path = self.url.split_once("://")?.1.split_once('/')?.1;
        let end = path.match_indices('/').nth(1)?.0;
        Some(&path[..end])
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thread {
    /// The repo's folder name, such as `api`, or `scratch` for a thread
    /// with no project.
    pub project: String,
    /// The dashed name, unique in its project. It names the worktree folder.
    pub slug: String,
    pub title: String,
    /// The project's main checkout. None for a thread with no project.
    pub repo: Option<PathBuf>,
    /// The directory the agent works in: a worktree, the main checkout, or
    /// a scratch folder.
    pub workspace: PathBuf,
    /// The branch trex made for the thread. None when it shares the checkout.
    pub branch: Option<String>,
    pub agent: Agent,
    /// The agent's model. None is the agent's own default.
    #[serde(default)]
    pub model: Option<String>,
    /// The agent's own conversation ID, chosen up front so it can be resumed.
    pub agent_session: String,
    /// The first message for the agent. It is sent when the conversation
    /// starts.
    pub prompt: Option<String>,
    pub state: State,
    pub origin: Origin,
    /// The live Rex session. None when detached or settled.
    pub rex_session: Option<String>,
    /// The terminal in that session that runs the agent. Only its status
    /// drives the thread's state.
    #[serde(default)]
    pub agent_block: Option<String>,
    #[serde(default)]
    pub agent_status: Option<AgentStatus>,
    /// The Linear issue the thread is for.
    #[serde(default)]
    pub issue: Option<IssueLink>,
    /// The pull request of the thread's branch, as last looked up.
    #[serde(default)]
    pub pr: Option<PullRequest>,
    /// The routine that started the thread.
    #[serde(default, alias = "automation", skip_serializing_if = "Option::is_none")]
    pub routine: Option<String>,
    /// True for a routine's run until its agent asks for you or stops
    /// in an error. While true, the run settles when the agent finishes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
    /// From the routine's `always_settle`: nothing but opening the thread
    /// again ends `unattended`, so the run settles however it stops.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_settle: bool,
    /// How many prompts the conversation had before this run's own. More
    /// than one above it means that you wrote to the agent.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub prompts_before: u64,
    /// A message for the agent the next time its conversation is resumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_prompt: Option<String>,
    /// When the thread's conversation began, if that was after the thread
    /// did: a routine with `fresh` starts a new one at each run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_since: Option<String>,
    /// The tabs of the layout that were opened in the live session, by
    /// name. One that you closed is not opened again in that session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened_tabs: Vec<String>,
    /// The agent's last message, as of the last time it stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Fields this build does not know. A newer trex wrote them, and an
    /// older one that saves the thread must not drop them.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Thread {
    /// `project/slug`: the thread's ID and its Rex session label.
    pub fn id(&self) -> String {
        format!("{}/{}", self.project, self.slug)
    }
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn home() -> Result<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).context("HOME is not set")
}

/// `TREX_STATE_DIR`, or `$XDG_STATE_HOME/trex`, or `~/.local/state/trex`.
pub fn state_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("TREX_STATE_DIR") {
        return Ok(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME") {
        return Ok(PathBuf::from(dir).join("trex"));
    }
    Ok(home()?.join(".local/state/trex"))
}

fn threads_dir() -> Result<PathBuf> {
    Ok(state_dir()?.join("threads"))
}

fn path_of(project: &str, slug: &str) -> Result<PathBuf> {
    Ok(threads_dir()?.join(project).join(format!("{slug}.json")))
}

pub fn exists(project: &str, slug: &str) -> Result<bool> {
    Ok(path_of(project, slug)?.exists())
}

/// Writes the thread's file whole, through a temporary file, so a reader
/// never sees half of one.
pub fn save(thread: &mut Thread) -> Result<()> {
    thread.updated_at = now();
    let path = path_of(&thread.project, &thread.slug)?;
    let dir = path.parent().expect("a thread file has a folder");
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_string_pretty(thread)? + "\n")
        .with_context(|| format!("cannot write {}", tmp.display()))?;
    fs::rename(&tmp, &path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

/// Removes the thread's record. Its folder goes too when it was the last.
pub fn delete(thread: &Thread) -> Result<()> {
    let path = path_of(&thread.project, &thread.slug)?;
    fs::remove_file(&path).with_context(|| format!("cannot remove {}", path.display()))?;
    if let Some(dir) = path.parent() {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

fn load(path: &Path) -> Result<Thread> {
    let text = fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is not a thread record", path.display()))
}

/// Every thread, attn first, then working, then settled; the most recently
/// changed first within each.
pub fn all() -> Result<Vec<Thread>> {
    let mut threads = Vec::new();
    let root = threads_dir()?;
    if !root.exists() {
        return Ok(threads);
    }
    for project in fs::read_dir(&root)? {
        let project = project?.path();
        if !project.is_dir() {
            continue;
        }
        for file in fs::read_dir(&project)? {
            let file = file?.path();
            if file.extension().is_some_and(|e| e == "json") {
                threads.push(load(&file)?);
            }
        }
    }
    threads.sort_by(|a, b| a.state.cmp(&b.state).then(b.updated_at.cmp(&a.updated_at)));
    Ok(threads)
}

/// Finds one thread. `name` is `project/slug`, or a slug alone when only
/// one project has it. With no name, it is the thread whose workspace holds
/// the current directory.
pub fn find(name: Option<&str>) -> Result<Thread> {
    let threads = all()?;
    let Some(name) = name else {
        let cwd = std::env::current_dir()?;
        let cwd = cwd.canonicalize().unwrap_or(cwd);
        // The longest workspace wins: a worktree thread over one that
        // shares a checkout above it.
        return threads
            .into_iter()
            .filter(|t| cwd.starts_with(&t.workspace))
            .max_by_key(|t| t.workspace.as_os_str().len())
            .context("this directory is not in a thread's workspace; name the thread");
    };
    let mut found: Vec<Thread> = threads
        .into_iter()
        .filter(|t| t.id() == name || t.slug == name)
        .collect();
    match found.len() {
        0 => bail!("no thread named {name}"),
        1 => Ok(found.remove(0)),
        _ => {
            let ids: Vec<String> = found.iter().map(Thread::id).collect();
            bail!("{name} names more than one thread: {}", ids.join(", "))
        }
    }
}

/// The thread whose live Rex session is `session`.
pub fn find_by_session(session: &str) -> Result<Thread> {
    all()?
        .into_iter()
        .find(|t| t.rex_session.as_deref() == Some(session))
        .context("this Rex session is not a thread")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_request_names_its_repository() {
        let pr = |url: &str| PullRequest { number: 7, url: url.to_string(), state: "OPEN".to_string() };
        assert_eq!(pr("https://github.com/acme/api/pull/7").repo(), Some("acme/api"));
        assert_eq!(pr("https://github.example.com/acme/api/pull/7").repo(), Some("acme/api"));
        assert_eq!(pr("not a url").repo(), None);
    }
}
