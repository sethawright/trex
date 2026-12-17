//! The agent table: what differs between coding agents. Each one is started
//! with its own flags, and saves and finds its conversations its own way.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::DateTime;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::store::Thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Codex,
    Pi,
}

impl Agent {
    pub fn as_str(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Pi => "pi",
        }
    }
}

/// Claude Code keeps each conversation as
/// `<config dir>/projects/<a name made from the directory>/<ID>.jsonl`. It
/// saves nothing until it has a message, so a thread that never got one has
/// no conversation to resume.
fn claude_has_conversation(thread: &Thread) -> Result<bool> {
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => crate::store::home()?.join(".claude"),
    };
    let file = format!("{}.jsonl", thread.agent_session);
    let Ok(projects) = std::fs::read_dir(config.join("projects")) else {
        return Ok(false);
    };
    Ok(projects.flatten().any(|dir| dir.path().join(&file).is_file()))
}

/// Pi keeps each conversation as
/// `<agent dir>/sessions/<a name made from the directory>/<time>_<ID>.jsonl`.
fn pi_has_conversation(thread: &Thread) -> Result<bool> {
    let sessions = match (std::env::var_os("PI_CODING_AGENT_SESSION_DIR"), std::env::var_os("PI_CODING_AGENT_DIR")) {
        (Some(dir), _) => PathBuf::from(dir),
        (None, Some(dir)) => PathBuf::from(dir).join("sessions"),
        (None, None) => crate::store::home()?.join(".pi/agent/sessions"),
    };
    let end = format!("_{}.jsonl", thread.agent_session);
    let has = |dir: &Path| {
        std::fs::read_dir(dir)
            .map(|files| files.flatten().any(|f| f.file_name().to_string_lossy().ends_with(&end)))
            .unwrap_or(false)
    };
    let Ok(dirs) = std::fs::read_dir(&sessions) else {
        return Ok(false);
    };
    Ok(has(&sessions) || dirs.flatten().any(|dir| has(&dir.path())))
}

/// The ID of the thread's Codex conversation. Codex chooses the ID itself
/// and keeps each conversation as
/// `<codex home>/sessions/<year>/<month>/<day>/rollout-<time>-<ID>.jsonl`,
/// whose first line holds the ID, the directory, and the start time. The
/// thread's conversation is the newest one that started in its workspace
/// after the thread was made. Threads that share a main checkout cannot be
/// told apart this way: the newest one there wins.
fn codex_conversation(thread: &Thread) -> Result<Option<String>> {
    let home = match std::env::var_os("CODEX_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => crate::store::home()?.join(".codex"),
    };
    let since = DateTime::parse_from_rfc3339(&thread.created_at).ok();
    let workspace = thread.workspace.canonicalize().unwrap_or_else(|_| thread.workspace.clone());
    let mut newest: Option<(DateTime<chrono::FixedOffset>, String)> = None;
    let mut dirs = vec![home.join("sessions")];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(meta) = first_line(&path) else {
                continue;
            };
            let meta = &meta["payload"];
            let (Some(id), Some(cwd), Some(started)) = (meta["id"].as_str(), meta["cwd"].as_str(), meta["timestamp"].as_str()) else {
                continue;
            };
            let Ok(started) = DateTime::parse_from_rfc3339(started) else {
                continue;
            };
            let cwd = Path::new(cwd).canonicalize().unwrap_or_else(|_| PathBuf::from(cwd));
            if cwd != workspace || since.is_some_and(|since| started < since) {
                continue;
            }
            if newest.as_ref().is_none_or(|(at, _)| started > *at) {
                newest = Some((started, id.to_string()));
            }
        }
    }
    Ok(newest.map(|(_, id)| id))
}

fn first_line(path: &Path) -> Option<serde_json::Value> {
    let mut line = String::new();
    BufReader::new(std::fs::File::open(path).ok()?).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// The command that runs the thread's agent: it resumes the thread's
/// conversation when there is one. Otherwise it starts that conversation,
/// with the thread's prompt as the first message.
pub fn command(thread: &Thread) -> Result<Vec<String>> {
    let mut argv = vec![thread.agent.as_str().to_string()];
    let prompt = thread.prompt.clone();
    match thread.agent {
        Agent::Claude => {
            if let Some(model) = &thread.model {
                argv.extend(["--model".into(), model.clone()]);
            }
            if claude_has_conversation(thread)? {
                argv.extend(["--resume".into(), thread.agent_session.clone()]);
            } else {
                argv.extend(["--session-id".into(), thread.agent_session.clone()]);
                argv.extend(["--name".into(), thread.title.clone()]);
                argv.extend(prompt);
            }
        }
        Agent::Codex => {
            if let Some(model) = &thread.model {
                argv.extend(["--model".into(), model.clone()]);
            }
            match codex_conversation(thread)? {
                Some(id) => argv.extend(["resume".into(), id]),
                // "--": a prompt may begin with a dash.
                None => argv.extend(prompt.into_iter().flat_map(|p| ["--".to_string(), p])),
            }
        }
        Agent::Pi => {
            if let Some(model) = &thread.model {
                argv.extend(["--model".into(), model.clone()]);
            }
            // One flag both starts the conversation and opens it again.
            argv.extend(["--session-id".into(), thread.agent_session.clone()]);
            if !pi_has_conversation(thread)? {
                argv.extend(["--name".into(), thread.title.clone()]);
                argv.extend(prompt.into_iter().flat_map(|p| ["--".to_string(), p]));
            }
        }
    }
    Ok(argv)
}

/// The models that the installed agents say they have, each as the
/// `agent/model` to ask for and a name for people. Codex and Pi can list
/// theirs. Claude Code cannot, so its models come from the config. An agent
/// that is not installed, or does not answer, adds nothing.
pub fn installed_models() -> Vec<(String, String)> {
    let run = |program: &str, args: &[&str]| -> Option<String> {
        let out = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
    };
    let mut models = Vec::new();
    if let Some(catalog) = run("codex", &["debug", "models"]) {
        let catalog: serde_json::Value = serde_json::from_str(&catalog).unwrap_or_default();
        for model in catalog["models"].as_array().into_iter().flatten() {
            // Codex hides the models that its own picker does not offer.
            if let (Some(slug), Some("list")) = (model["slug"].as_str(), model["visibility"].as_str()) {
                let name = model["display_name"].as_str().unwrap_or(slug);
                models.push((format!("codex/{slug}"), format!("Codex: {name}")));
            }
        }
    }
    // A table: a heading line, then provider and model in the first columns.
    if let Some(table) = run("pi", &["--list-models"]) {
        for line in table.lines().skip(1) {
            let mut columns = line.split_whitespace();
            if let (Some(provider), Some(model)) = (columns.next(), columns.next()) {
                models.push((format!("pi/{provider}/{model}"), format!("Pi: {model} from {provider}")));
            }
        }
    }
    models
}
