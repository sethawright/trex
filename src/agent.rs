//! The agent table: what differs between coding agents.

use anyhow::{bail, Result};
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

    /// Fails for an agent that trex cannot start yet.
    pub fn check_supported(self) -> Result<()> {
        match self {
            Agent::Claude => Ok(()),
            other => bail!("trex cannot start {} yet; only claude is supported", other.as_str()),
        }
    }
}

/// True when the agent has a saved conversation for the thread. An agent
/// saves nothing until it has a message, so a thread that never got one
/// has no conversation to resume.
pub fn has_conversation(thread: &Thread) -> Result<bool> {
    thread.agent.check_supported()?;
    // Claude Code keeps each conversation as
    // <config dir>/projects/<a name made from the directory>/<ID>.jsonl.
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => std::path::PathBuf::from(dir),
        None => crate::store::home()?.join(".claude"),
    };
    let file = format!("{}.jsonl", thread.agent_session);
    let Ok(projects) = std::fs::read_dir(config.join("projects")) else {
        return Ok(false);
    };
    Ok(projects.flatten().any(|dir| dir.path().join(&file).is_file()))
}

/// The command that runs the thread's agent: it resumes the thread's
/// conversation when there is one. Otherwise it starts that conversation,
/// with the thread's prompt as the first message.
pub fn command(thread: &Thread) -> Result<Vec<String>> {
    let resume = has_conversation(thread)?;
    let mut argv = vec!["claude".to_string()];
    if let Some(model) = &thread.model {
        argv.extend(["--model".into(), model.clone()]);
    }
    if resume {
        argv.extend(["--resume".into(), thread.agent_session.clone()]);
    } else {
        argv.extend(["--session-id".into(), thread.agent_session.clone()]);
        argv.extend(["--name".into(), thread.title.clone()]);
        if let Some(prompt) = &thread.prompt {
            argv.push(prompt.clone());
        }
    }
    Ok(argv)
}
