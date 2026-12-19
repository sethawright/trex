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
fn claude_file(thread: &Thread) -> Result<Option<PathBuf>> {
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => crate::store::home()?.join(".claude"),
    };
    let file = format!("{}.jsonl", thread.agent_session);
    let Ok(projects) = std::fs::read_dir(config.join("projects")) else {
        return Ok(None);
    };
    Ok(projects.flatten().map(|dir| dir.path().join(&file)).find(|path| path.is_file()))
}

/// Pi keeps each conversation as
/// `<agent dir>/sessions/<a name made from the directory>/<time>_<ID>.jsonl`.
fn pi_file(thread: &Thread) -> Result<Option<PathBuf>> {
    let sessions = match (std::env::var_os("PI_CODING_AGENT_SESSION_DIR"), std::env::var_os("PI_CODING_AGENT_DIR")) {
        (Some(dir), _) => PathBuf::from(dir),
        (None, Some(dir)) => PathBuf::from(dir).join("sessions"),
        (None, None) => crate::store::home()?.join(".pi/agent/sessions"),
    };
    let end = format!("_{}.jsonl", thread.agent_session);
    let find = |dir: &Path| -> Option<PathBuf> {
        std::fs::read_dir(dir).ok()?.flatten().map(|f| f.path()).find(|f| f.to_string_lossy().ends_with(&end))
    };
    let Ok(dirs) = std::fs::read_dir(&sessions) else {
        return Ok(None);
    };
    Ok(find(&sessions).or_else(|| dirs.flatten().find_map(|dir| find(&dir.path()))))
}

/// The ID and the file of the thread's Codex conversation. Codex chooses the ID itself
/// and keeps each conversation as
/// `<codex home>/sessions/<year>/<month>/<day>/rollout-<time>-<ID>.jsonl`,
/// whose first line holds the ID, the directory, and the start time. The
/// thread's conversation is the newest one that started in its workspace
/// after the thread was made, or after its last fresh start. Threads that share a main checkout cannot be
/// told apart this way: the newest one there wins.
fn codex_conversation(thread: &Thread) -> Result<Option<(String, PathBuf)>> {
    let home = match std::env::var_os("CODEX_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => crate::store::home()?.join(".codex"),
    };
    let since = thread.conversation_since.as_ref().unwrap_or(&thread.created_at);
    let since = DateTime::parse_from_rfc3339(since).ok();
    let workspace = thread.workspace.canonicalize().unwrap_or_else(|_| thread.workspace.clone());
    let mut newest: Option<(DateTime<chrono::FixedOffset>, String, PathBuf)> = None;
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
            if newest.as_ref().is_none_or(|(at, _, _)| started > *at) {
                newest = Some((started, id.to_string(), path.clone()));
            }
        }
    }
    Ok(newest.map(|(_, id, path)| (id, path)))
}

fn first_line(path: &Path) -> Option<serde_json::Value> {
    let mut line = String::new();
    BufReader::new(std::fs::File::open(path).ok()?).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// What a thread's saved conversation says about it.
#[derive(Debug, Default, PartialEq)]
pub struct Conversation {
    /// How many messages a person, or trex for one, sent the agent.
    pub prompts: u64,
    /// The agent's last message.
    pub last_message: Option<String>,
    /// True when the agent said something after the last prompt.
    pub answered: bool,
}

/// Reads the thread's saved conversation. A thread with none has no
/// prompts and no message.
pub fn conversation(thread: &Thread) -> Conversation {
    let file = match thread.agent {
        Agent::Claude => claude_file(thread).ok().flatten(),
        Agent::Codex => codex_conversation(thread).ok().flatten().map(|(_, path)| path),
        Agent::Pi => pi_file(thread).ok().flatten(),
    };
    let Some(Ok(file)) = file.map(std::fs::File::open) else {
        return Conversation::default();
    };
    let lines = BufReader::new(file).lines().map_while(|line| line.ok());
    read_conversation(thread.agent, lines.filter_map(|line| serde_json::from_str(&line).ok()))
}

/// The text of a message's content: a string, or a list of parts of which
/// the text ones count. None when it has a part that is a tool's result.
fn text_of(content: &serde_json::Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return Some(text.to_string());
    }
    let parts = content.as_array()?;
    if parts.iter().any(|part| part["type"] == "tool_result") {
        return None;
    }
    let text: Vec<&str> = parts.iter().filter_map(|part| part["text"].as_str()).collect();
    Some(text.join("\n"))
}

fn read_conversation(agent: Agent, entries: impl Iterator<Item = serde_json::Value>) -> Conversation {
    let mut found = Conversation::default();
    // The number of prompts when the agent last said something.
    let mut answered_at = None;
    let mut prompts = 0;
    let mut said = |text: Option<String>, prompts: u64| {
        if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
            found.last_message = Some(text.trim().to_string());
            answered_at = Some(prompts);
        }
    };
    for entry in entries {
        match agent {
            // A subagent's messages are on a side chain.
            Agent::Claude if entry["isSidechain"] == true => {}
            Agent::Claude => match entry["type"].as_str() {
                // A tool's result is also filed as a user message.
                Some("user") if entry["isMeta"] != true && text_of(&entry["message"]["content"]).is_some() => prompts += 1,
                // A progress update before a tool call is not the final reply.
                Some("assistant") if entry["message"]["stop_reason"] != "tool_use" => {
                    said(text_of(&entry["message"]["content"]), prompts)
                }
                _ => {}
            },
            Agent::Codex => match (entry["type"].as_str(), entry["payload"]["type"].as_str()) {
                (Some("event_msg"), Some("task_started")) if entry["payload"]["turn_attribution"]["turn_trigger"] == "user" => prompts += 1,
                (Some("event_msg"), Some("task_complete")) => said(entry["payload"]["last_agent_message"].as_str().map(str::to_string), prompts),
                (Some("response_item"), Some("message")) if entry["payload"]["role"] == "assistant" => said(text_of(&entry["payload"]["content"]), prompts),
                _ => {}
            },
            Agent::Pi => match (entry["type"].as_str(), entry["message"]["role"].as_str()) {
                (Some("message"), Some("user")) => prompts += 1,
                (Some("message"), Some("assistant")) => said(text_of(&entry["message"]["content"]), prompts),
                _ => {}
            },
        }
    }
    found.prompts = prompts;
    found.answered = answered_at == Some(prompts);
    found
}

/// The command that runs the thread's agent: it resumes the thread's
/// conversation when there is one. Otherwise it starts that conversation,
/// with the thread's prompt as the first message. `next_prompt` is a
/// message to send a resumed conversation. `extra` is what the config adds
/// for the agent: it goes first, where each agent takes its general flags.
pub fn command(thread: &Thread, extra: &[String]) -> Result<Vec<String>> {
    let mut argv = vec![thread.agent.as_str().to_string()];
    argv.extend(extra.iter().cloned());
    let prompt = thread.prompt.clone();
    let next = thread.next_prompt.clone();
    // "--": a prompt may begin with a dash.
    let dashed = |prompt: Option<String>| prompt.into_iter().flat_map(|p| ["--".to_string(), p]);
    if let Some(model) = &thread.model {
        argv.extend(["--model".into(), model.clone()]);
    }
    match thread.agent {
        Agent::Claude => {
            if claude_file(thread)?.is_some() {
                argv.extend(["--resume".into(), thread.agent_session.clone()]);
                argv.extend(next);
            } else {
                argv.extend(["--session-id".into(), thread.agent_session.clone()]);
                argv.extend(["--name".into(), thread.title.clone()]);
                argv.extend(next.or(prompt));
            }
        }
        Agent::Codex => match codex_conversation(thread)? {
            Some((id, _)) => {
                argv.extend(["resume".into(), id]);
                argv.extend(dashed(next));
            }
            None => argv.extend(dashed(next.or(prompt))),
        },
        Agent::Pi => {
            // One flag both starts the conversation and opens it again.
            argv.extend(["--session-id".into(), thread.agent_session.clone()]);
            if pi_file(thread)?.is_some() {
                argv.extend(dashed(next));
            } else {
                argv.extend(["--name".into(), thread.title.clone()]);
                argv.extend(dashed(next.or(prompt)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_progress_does_not_end_the_wait_for_a_reply() {
        let entries = [
            json!({"type": "user", "message": {"content": "audit"}}),
            json!({"type": "assistant", "message": {"stop_reason": "tool_use", "content": [{"type": "text", "text": "checking"}]}}),
        ];
        assert!(!read_conversation(Agent::Claude, entries.into_iter()).answered);
    }

    #[test]
    fn a_claude_conversation_counts_typed_prompts_and_keeps_the_last_reply() {
        let entries = vec![
            json!({"type": "user", "message": {"content": "do it"}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "working"}, {"type": "tool_use"}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "ok"}]}}),
            json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "side"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": " done \n"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use"}]}}),
        ];
        let found = read_conversation(Agent::Claude, entries.into_iter());
        assert_eq!(found, Conversation { prompts: 1, last_message: Some("done".into()), answered: true });
    }

    #[test]
    fn codex_and_pi_conversations_are_read() {
        let codex = vec![
            json!({"type": "event_msg", "payload": {"type": "task_started", "turn_attribution": {"turn_trigger": "user"}}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}}),
            json!({"type": "event_msg", "payload": {"type": "task_complete", "last_agent_message": "hello"}}),
        ];
        assert_eq!(read_conversation(Agent::Codex, codex.into_iter()), Conversation { prompts: 1, last_message: Some("hello".into()), answered: true });
        let pi = vec![
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "hi"}]}}),
            json!({"type": "message", "message": {"role": "assistant", "content": [{"type": "text", "text": "hello"}]}}),
            json!({"type": "message", "message": {"role": "user", "content": [{"type": "text", "text": "more"}]}}),
        ];
        assert_eq!(read_conversation(Agent::Pi, pi.into_iter()), Conversation { prompts: 2, last_message: Some("hello".into()), answered: false });
    }
}
