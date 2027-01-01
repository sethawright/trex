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

/// How often pull requests and issues are looked up.
const SYNC_EVERY: Duration = Duration::from_secs(180);

/// Runs until killed. When the event stream ends, as it does when the Rex
/// server restarts, it starts again.
pub fn run() -> Result<()> {
    crate::install::write_stamp();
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
    // Every session was closed while no watcher ran.
    if let Err(err) = crate::home::ensure_if_none() {
        eprintln!("trex watch: the home session was not made: {err:#}");
    }
    // A quick terminal that was first shown while no watcher ran.
    if let Ok(Some(session)) = crate::home::quick_session() {
        if let Err(err) = crate::home::open_quick(&session) {
            eprintln!("trex watch: the quick terminal: {err:#}");
        }
    }
    // A session that was renamed while no watcher ran.
    let labels = rex::session_labels().unwrap_or_default();
    for thread in store::all()? {
        if let Some(label) = thread.rex_session.as_ref().and_then(|session| labels.get(session)) {
            if let Err(err) = crate::follow_label(thread.clone(), label) {
                eprintln!("trex watch: {err:#}");
            }
        }
    }
    for thread in store::all()? {
        let Some(session) = thread.rex_session.clone() else {
            continue;
        };
        if thread.state == State::Settled {
            continue;
        }
        // The session was closed while no watcher ran. Only a list that
        // Rex gave and that lacks the session says so: when Rex does not
        // answer, the thread keeps its state.
        if matches!(rex::session_exists(&session), Ok(false)) {
            detach(thread)?;
            continue;
        }
        let Some(block) = thread.agent_block.as_deref() else { continue };
        let Ok(reply) = rex::program_status(&session, block) else {
            continue;
        };
        let Some(mut thread) = current_attachment(&thread)? else { continue };
        let root = reply
            .get("records")
            .and_then(Value::as_array)
            .and_then(|records| records.iter().find(|r| record_id(r).is_empty()));
        apply(&mut thread, root)?;
        // A thread that waited for you while no watcher ran, or since
        // before the config had a layout.
        if thread.state == State::Attn && crate::layout::open(&mut thread) {
            store::save(&mut thread)?;
        }
    }
    Ok(())
}

// Rex calls can take long enough for the user to reopen or settle the
// thread. Never apply an old session's result to a different attachment.
fn current_attachment(previous: &Thread) -> Result<Option<Thread>> {
    Ok(store::all()?.into_iter().find(|t| {
        t.project == previous.project && t.slug == previous.slug
            && t.state != State::Settled
            && t.rex_session == previous.rex_session
            && t.agent_block == previous.agent_block
    }))
}

fn detach(previous: Thread) -> Result<()> {
    let Some(mut thread) = current_attachment(&previous)? else { return Ok(()) };
    mark_detached(&mut thread);
    store::save(&mut thread)
}

fn mark_detached(thread: &mut Thread) {
    thread.state = State::Attn;
    thread.unattended = false;
    thread.rex_session = None;
    thread.agent_block = None;
    thread.agent_status = None;
    thread.opened_tabs.clear();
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
    // You renamed a session: its thread takes the name.
    if event["type"] == "session_event" && event["payload"]["event"]["type"] == "session_label_changed" {
        let session = event["payload"]["session_id"].as_str().unwrap_or("");
        let label = event["payload"]["event"]["payload"]["label"].as_str().unwrap_or("");
        let thread = store::all()?.into_iter().find(|t| t.rex_session.as_deref() == Some(session));
        return match thread {
            Some(thread) if !label.is_empty() => crate::follow_label(thread, label),
            _ => Ok(()),
        };
    }
    // Rex made the session of its quick terminal.
    if event["type"] == "session_created" && event["payload"]["session"]["label"] == crate::home::QUICK {
        let session = event["payload"]["session"]["session_id"].as_str().unwrap_or("");
        return crate::home::open_quick(session);
    }
    if event["type"] == "session_destroyed" {
        let session = event["payload"]["session_id"].as_str().unwrap_or("");
        let thread = store::all()?
            .into_iter()
            .find(|t| t.state != State::Settled && t.rex_session.as_deref() == Some(session));
        let detached = match thread {
            Some(thread) => detach(thread),
            None => Ok(()),
        };
        // The last session closed: Rex is never left with none.
        if let Err(err) = crate::home::ensure_if_none() {
            eprintln!("trex watch: the home session was not made: {err:#}");
        }
        return detached;
    }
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
        Some(mut thread) => apply(&mut thread, record),
        None => Ok(()),
    }
}

/// Sets the thread's state from its agent's root status record. None
/// means the agent reports nothing, as when it has exited: your move.
fn apply(thread: &mut Thread, record: Option<&Value>) -> Result<()> {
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
    // A routine's run: is it still nobody's business but the agent's?
    let reported = status.as_ref().map(|s| s.state.clone());
    let had_reported = thread.agent_status.is_some();
    thread.state = state;
    // A finished agent's last report stays on the thread after it exits.
    if status.is_some() || !thread.unattended {
        thread.agent_status = status;
    }
    // What the agent said last, for a list to show.
    if state == State::Attn && reported.is_some() {
        // The agent may report that it finished a moment before it saves
        // the turn. A finished turn ends in something the agent said.
        let mut said = crate::agent::conversation(thread);
        for _ in 0..6 {
            if reported.as_deref() != Some("done") || said.answered {
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
            said = crate::agent::conversation(thread);
        }
        if let Some(message) = said.last_message {
            thread.last_message = Some(message.chars().take(600).collect());
        }
        // You wrote to the agent during the run, so the thread is yours.
        if said.prompts > thread.prompts_before + 1 && !thread.always_settle {
            thread.unattended = false;
        }
    }
    if thread.unattended {
        match run_end(reported.as_deref(), had_reported, thread.always_settle) {
            RunEnd::Settle => {
                store::save(thread)?;
                return crate::settle(thread.clone());
            }
            RunEnd::Yours => thread.unattended = false,
            RunEnd::NotYet => {}
        }
    }
    // The agent stopped: what it changed may be due a tab.
    if state == State::Attn {
        crate::layout::open(thread);
    }
    store::save(thread)?;
    let detail = thread.agent_status.as_ref().map(|s| s.state.as_str()).unwrap_or("no status");
    println!("{}\t{}\t{}", thread.id(), thread.state.as_str(), detail);
    Ok(())
}

/// What an agent's report means for an unattended run.
#[derive(Debug, PartialEq)]
enum RunEnd {
    /// The run is over.
    Settle,
    /// It needs you, so the thread is yours now, and stays open.
    Yours,
    /// The agent is at work, or has not started.
    NotYet,
}

/// `had_reported` tells an agent that exited from one that has not started.
fn run_end(reported: Option<&str>, had_reported: bool, always_settle: bool) -> RunEnd {
    match reported {
        // It finished and asked nothing.
        Some("done") => RunEnd::Settle,
        Some("blocked") | Some("error") if always_settle => RunEnd::Settle,
        Some("blocked") | Some("error") => RunEnd::Yours,
        None if had_reported && always_settle => RunEnd::Settle,
        None if had_reported => RunEnd::Yours,
        _ => RunEnd::NotYet,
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
    fn losing_a_session_keeps_the_conversation_at_attn() {
        for state in ["attn", "working"] {
            let mut thread: Thread = serde_json::from_value(serde_json::json!({
                "project":"scratch", "slug":"task", "title":"Task", "workspace":"/task",
                "agent":"claude", "agent_session":"conversation", "state":state,
                "origin":"manual", "created_at":"", "updated_at":"", "unattended":true,
                "rex_session":"session:old", "agent_block":"block:old", "opened_tabs":["diff"],
                "agent_status":{"state":"working"}, "last_message":"progress"
            })).unwrap();
            mark_detached(&mut thread);
            assert_eq!(thread.state, State::Attn);
            assert_eq!(thread.agent_session, "conversation");
            assert_eq!(thread.last_message.as_deref(), Some("progress"));
            assert!(thread.rex_session.is_none() && thread.agent_block.is_none());
            assert!(thread.agent_status.is_none() && thread.opened_tabs.is_empty());
            assert!(!thread.unattended);
        }
    }

    #[test]
    fn a_run_that_needs_you_stays_open_unless_it_always_settles() {
        for always in [false, true] {
            let stopped = if always { RunEnd::Settle } else { RunEnd::Yours };
            assert_eq!(run_end(Some("done"), true, always), RunEnd::Settle);
            assert_eq!(run_end(Some("blocked"), true, always), stopped);
            assert_eq!(run_end(Some("error"), true, always), stopped);
            assert_eq!(run_end(None, true, always), stopped);
            // Not started yet, or at work: never the end of the run.
            assert_eq!(run_end(None, false, always), RunEnd::NotYet);
            assert_eq!(run_end(Some("idle"), true, always), RunEnd::NotYet);
            assert_eq!(run_end(Some("working"), true, always), RunEnd::NotYet);
        }
    }

    #[test]
    fn only_working_is_working() {
        assert_eq!(state_for(Some("working")), State::Working);
        for reported in ["blocked", "done", "idle", "error", "something-new"] {
            assert_eq!(state_for(Some(reported)), State::Attn);
        }
        assert_eq!(state_for(None), State::Attn);
    }
}
