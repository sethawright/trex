//! The watcher: reads Rex's event stream and keeps each thread's state in
//! step with what its agent reports.
//!
//! An agent reports its status with the Program Status Protocol. Rex sends
//! each report as a `program_status_changed` event of the terminal it came
//! from. Only the thread's agent terminal counts, and only its root
//! record: a record with an ID belongs to a subagent or a background task.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::rex;
use crate::store::{self, AgentStatus, State, Thread};

/// How often pull requests are looked up.
const SYNC_EVERY: Duration = Duration::from_secs(600);

/// Runs until killed. When the event stream ends, as it does when the Rex
/// server restarts, it starts again.
pub fn run() -> Result<()> {
    std::thread::spawn(|| loop {
        if let Err(err) = crate::sync() {
            eprintln!("trex watch: sync: {err:#}");
        }
        std::thread::sleep(SYNC_EVERY);
    });
    loop {
        if let Err(err) = catch_up() {
            eprintln!("trex watch: {err:#}");
        }
        if let Err(err) = follow() {
            eprintln!("trex watch: {err:#}");
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Reads the current status of every open thread, for what was reported
/// while no watcher ran.
fn catch_up() -> Result<()> {
    for mut thread in store::all()? {
        let (Some(session), Some(block)) = (thread.rex_session.clone(), thread.agent_block.clone()) else {
            continue;
        };
        if thread.state == State::Settled {
            continue;
        }
        // A session that is gone has nothing to report. The thread keeps
        // its state.
        let Ok(reply) = rex::program_status(&session, &block) else {
            continue;
        };
        let root = reply
            .get("records")
            .and_then(Value::as_array)
            .and_then(|records| records.iter().find(|r| record_id(r).is_empty()));
        apply(&mut thread, root, false)?;
    }
    Ok(())
}

fn record_id(record: &Value) -> &str {
    record.get("id").and_then(Value::as_str).unwrap_or("")
}

fn follow() -> Result<()> {
    let mut child = Command::new("rex")
        .args(["events", "--all", "--json"])
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot run rex events")?;
    let stdout = child.stdout.take().context("rex events has no output")?;
    for line in BufReader::new(stdout).lines() {
        let line = line?;
        // Rex adds events and fields over time. A line that is not what
        // this expects is skipped.
        if let Ok(event) = serde_json::from_str::<Value>(&line) {
            if let Err(err) = handle(&event) {
                eprintln!("trex watch: {err:#}");
            }
        }
    }
    let _ = child.wait();
    Ok(())
}

fn handle(event: &Value) -> Result<()> {
    if event["type"] != "session_event" || event["payload"]["event"]["type"] != "block_event" {
        return Ok(());
    }
    let session = event["payload"]["session_id"].as_str().unwrap_or("");
    let block_event = &event["payload"]["event"]["payload"];
    let block = block_event["block_id"].as_str().unwrap_or("");
    let payload = &block_event["payload"];
    let record = match block_event["name"].as_str() {
        Some("program_status_changed") if payload["id"].as_str().unwrap_or("").is_empty() => {
            Some(&payload["record"])
        }
        // The root record is removed when the agent exits or clears it.
        Some("program_status_removed")
            if payload["ids"].as_array().is_some_and(|ids| ids.iter().any(|id| id == "")) =>
        {
            None
        }
        _ => return Ok(()),
    };
    let thread = store::all()?.into_iter().find(|t| {
        t.rex_session.as_deref() == Some(session) && t.agent_block.as_deref() == Some(block)
    });
    match thread {
        Some(mut thread) => apply(&mut thread, record, true),
        None => Ok(()),
    }
}

/// Sets the thread's state from its agent's root status record. None
/// means the agent reports nothing, as when it has exited: your move.
fn apply(thread: &mut Thread, record: Option<&Value>, announce: bool) -> Result<()> {
    // Settled is the user's word. A late report does not undo it.
    if thread.state == State::Settled {
        return Ok(());
    }
    let status = record.map(|r| AgentStatus {
        state: r["state"].as_str().unwrap_or("").to_string(),
        kind: r["kind"].as_str().map(str::to_string),
        msg: r["msg"].as_str().map(str::to_string),
    });
    let state = state_for(status.as_ref().map(|s| s.state.as_str()));
    // An agent at work reports a new message for each step. Only a change
    // of state, or of what it is blocked on, is worth a write.
    let same = thread.state == state
        && thread.agent_status.as_ref().map(|s| (&s.state, &s.kind)) == status.as_ref().map(|s| (&s.state, &s.kind));
    if same {
        return Ok(());
    }
    let stopped = thread.state == State::Working && state == State::Attn;
    thread.state = state;
    thread.agent_status = status;
    store::save(thread)?;
    // Only a working agent that stops is news. What it was blocked on
    // changing, or an idle agent exiting, is not.
    if announce && stopped {
        crate::notify::thread(thread, |n| n.attn, &stopped_because(thread.agent_status.as_ref()));
    }
    let detail = thread.agent_status.as_ref().map(|s| s.state.as_str()).unwrap_or("no status");
    println!("{}\t{}\t{}", thread.id(), thread.state.as_str(), detail);
    Ok(())
}

/// Why a working agent stopped, for a notification.
fn stopped_because(status: Option<&AgentStatus>) -> String {
    let Some(status) = status else {
        return "The agent exited".to_string();
    };
    let msg = status.msg.as_deref().map(str::trim).filter(|m| !m.is_empty());
    match (status.state.as_str(), msg) {
        ("blocked", Some(msg)) => format!("Needs you: {msg}"),
        ("blocked", None) => "Needs you".to_string(),
        ("error", Some(msg)) => format!("Stopped with an error: {msg}"),
        ("error", None) => "Stopped with an error".to_string(),
        (_, Some(msg)) => format!("Finished: {msg}"),
        (_, None) => "Finished".to_string(),
    }
}

/// Working while the agent works. Anything else is the user's move.
fn state_for(reported: Option<&str>) -> State {
    match reported {
        Some("working") => State::Working,
        _ => State::Attn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_working_is_working() {
        assert_eq!(state_for(Some("working")), State::Working);
        for reported in ["blocked", "done", "idle", "error", "something-new"] {
            assert_eq!(state_for(Some(reported)), State::Attn);
        }
        assert_eq!(state_for(None), State::Attn);
    }
}
