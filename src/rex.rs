//! The Rex calls a thread needs: open its session, close it, see if it is
//! still there.

use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde_json::Value;

fn rex(args: &[&str]) -> Result<String> {
    let out = Command::new("rex").args(args).output().context("cannot run rex")?;
    if !out.status.success() {
        bail!("rex {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// A new session and the one terminal it starts with.
pub struct Session {
    pub session_id: String,
    pub block_id: String,
}

/// Creates a session labeled `label` whose first tab, `window`, runs
/// `command` in `cwd`.
pub fn new_session(label: &str, window: &str, cwd: &Path, command: &[String]) -> Result<Session> {
    let cwd = cwd.to_str().context("the workspace path is not UTF-8")?;
    let mut args = vec!["new", label, "--cwd", cwd, "--window", window, "--json", "--"];
    args.extend(command.iter().map(String::as_str));
    let out = rex(&args)?;
    let reply: Value = serde_json::from_str(&out).context("rex new did not print JSON")?;
    let session_id = reply
        .get("session_id")
        .or_else(|| reply.get("session").and_then(|s| s.get("session_id")))
        .and_then(Value::as_str)
        .map(str::to_string)
        .with_context(|| format!("rex new printed no session_id: {}", out.trim()))?;
    let inspect = rex(&["session", "inspect", &session_id, "--json"])?;
    let inspect: Value = serde_json::from_str(&inspect).context("rex session inspect did not print JSON")?;
    let block_id = inspect["windows"][0]["focused_block_id"]
        .as_str()
        .map(str::to_string)
        .context("the new session has no terminal")?;
    Ok(Session { session_id, block_id })
}

/// The status records of one terminal, as its `program_status` method
/// gives them.
pub fn program_status(session_id: &str, block_id: &str) -> Result<Value> {
    let out = rex(&["block", "call", "-s", session_id, "-b", block_id, "program_status"])?;
    serde_json::from_str(&out).context("program_status did not print JSON")
}

pub fn session_exists(session_id: &str) -> Result<bool> {
    let reply: Value = serde_json::from_str(&rex(&["ls", "--json"])?).context("rex ls did not print JSON")?;
    let sessions = reply.get("sessions").and_then(Value::as_array);
    Ok(sessions.is_some_and(|list| {
        list.iter().any(|s| s.get("session_id").and_then(Value::as_str) == Some(session_id))
    }))
}

/// Shows a notification in the Rex apps connected to this server. A
/// terminal asks for it, the way any program in a terminal can, so Rex's
/// own notification settings decide how it appears. Rex shows one only from
/// a terminal that is in a window, so the terminal gets a tab of its own,
/// which is not focused and closes after a moment. `session` is where
/// that tab opens: the thread's, or any other.
pub fn notify(session: Option<&str>, title: &str, body: &str) -> Result<()> {
    let session = match session {
        Some(id) => id.to_string(),
        None => {
            let reply: Value = serde_json::from_str(&rex(&["ls", "--json"])?).context("rex ls did not print JSON")?;
            reply["sessions"][0]["session_id"].as_str().context("there is no Rex session to notify from")?.to_string()
        }
    };
    // The title ends at the first semicolon, and a control character would
    // end the whole request.
    let clean = |text: &str, no_semicolon: bool| -> String {
        text.chars()
            .map(|c| if c.is_control() || (no_semicolon && c == ';') { ' ' } else { c })
            .take(200)
            .collect()
    };
    let (title, body) = (clean(title, true), clean(body, false));
    let args = serde_json::json!({
        "session_id": session,
        "focus": false,
        "window_label": "trex",
        "layout": { "block": {
            "flavor": "com.superlogical.terminal.shell",
            "options": {
                "shell": "none",
                "command": ["sh", "-c", "printf '\\033]777;notify;%s;%s\\007' \"$1\" \"$2\"; sleep 1", "sh", title, body],
            },
        } },
    });
    rex(&["api", "call", "session.new_window", &args.to_string()]).map(|_| ())
}

pub fn kill_session(session_id: &str) -> Result<()> {
    rex(&["kill", session_id]).map(|_| ())
}
