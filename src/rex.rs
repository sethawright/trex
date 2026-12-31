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

/// Absence of program status alone is not evidence of an exited agent.
/// Rex can restore a terminal as a login shell with the same block ID.
pub fn agent_missing(session: &str, block: &str) -> Result<bool> {
    if !blocks(session)?.iter().any(|(id, _)| id == block) {
        return Ok(true);
    }
    let status = program_status(session, block)?;
    if status["records"].as_array().is_some_and(|records| !records.is_empty()) {
        return Ok(false);
    }
    let out = rex(&["block", "call", "-s", session, "-b", block, "process"])?;
    let process: Value = serde_json::from_str(&out).context("process did not print JSON")?;
    Ok(bare_shell(&process))
}

fn bare_shell(process: &Value) -> bool {
    let shell = |name: &str| matches!(name.trim_start_matches('-'), "sh" | "zsh" | "bash" | "fish" | "nu" | "tcsh" | "ksh");
    process["foreground"]["name"].as_str().is_some_and(shell)
        && process["ancestors"].as_array().is_some_and(|parents| {
            parents.iter().all(|p| p["name"] == "login")
        })
}

pub fn session_exists(session_id: &str) -> Result<bool> {
    Ok(session_labels()?.contains_key(session_id))
}

/// Types `text` into a terminal and presses Enter.
pub fn submit(session_id: &str, block_id: &str, text: &str) -> Result<()> {
    rex(&["send", "-s", session_id, "-b", block_id, text])?;
    rex(&["send-key", "-s", session_id, "-b", block_id, "enter"]).map(|_| ())
}

/// The label of each session, by session ID.
pub fn session_labels() -> Result<std::collections::HashMap<String, String>> {
    // A missing or malformed list must not authorize deleting a workspace.
    #[derive(serde::Deserialize)]
    struct Listing {
        sessions: Vec<Entry>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        session_id: String,
        #[serde(default)]
        label: String,
    }
    let reply: Listing = serde_json::from_str(&rex(&["ls", "--json"])?).context("invalid rex ls response")?;
    Ok(reply.sessions.into_iter().map(|s| (s.session_id, s.label)).collect())
}

/// The ID of the session labeled `label`, if there is one.
pub fn session_by_label(label: &str) -> Result<Option<String>> {
    Ok(session_labels()?.into_iter().find(|(_, l)| l == label).map(|(id, _)| id))
}

/// Puts a terminal that runs `command` in `cwd` beside `block`, on its
/// `side`: right, left, above, or below. It gets `ratio` percent of the
/// split. The focus stays where it is. Returns the new terminal.
pub fn split(session_id: &str, block: &str, side: &str, cwd: &Path, label: &str, ratio: u8, command: &[String]) -> Result<String> {
    let cwd = cwd.to_str().context("the path is not UTF-8")?;
    let ratio = ratio.to_string();
    let mut args = vec![
        "split", "-s", session_id, "-b", block, "--split", side, "--ratio", &ratio, "--focus=false", "--label", label,
        "--cwd", cwd, "--json", "--",
    ];
    args.extend(command.iter().map(String::as_str));
    let out = rex(&args)?;
    let reply: Value = serde_json::from_str(&out).context("rex split did not print JSON")?;
    reply["block_ids"][0].as_str().map(str::to_string).with_context(|| format!("rex split named no terminal: {}", out.trim()))
}

fn windows(session_id: &str) -> Result<Vec<Value>> {
    let out = rex(&["session", "inspect", session_id, "--json"])?;
    let reply: Value = serde_json::from_str(&out).context("rex session inspect did not print JSON")?;
    Ok(reply.get("windows").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// The window of a session that is labeled `label`, if it has one.
pub fn window(session_id: &str, label: &str) -> Result<Option<String>> {
    let windows = windows(session_id)?;
    let named = windows.iter().find(|w| w.get("label").and_then(Value::as_str) == Some(label));
    Ok(named.and_then(|w| w.get("window_id").and_then(Value::as_str).map(str::to_string)))
}

/// Adds a window labeled `label` to a session, whose one terminal runs
/// `command` in `cwd`. The active window stays as it is. Returns the
/// terminal.
pub fn new_window(session_id: &str, label: &str, cwd: &Path, command: &[String]) -> Result<String> {
    let cwd = cwd.to_str().context("the path is not UTF-8")?;
    let mut args = vec!["window", "new", "-s", session_id, label, "--cwd", cwd, "--focus=false", "--json", "--"];
    args.extend(command.iter().map(String::as_str));
    rex(&args)?;
    let windows = windows(session_id)?;
    let made = windows.iter().rev().find(|w| w.get("label").and_then(Value::as_str) == Some(label));
    made.and_then(|w| w.get("focused_block_id").and_then(Value::as_str).map(str::to_string))
        .context("the new window has no terminal")
}

/// The terminals of a session: the ID and the label of each.
pub fn blocks(session_id: &str) -> Result<Vec<(String, String)>> {
    let out = rex(&["block", "ls", "-s", session_id, "--json"])?;
    let reply: Value = serde_json::from_str(&out).context("rex block ls did not print JSON")?;
    let blocks = reply.get("blocks").and_then(Value::as_array).context("rex block ls printed no blocks array")?;
    blocks.iter().map(|b| {
        let id = b["block_id"].as_str().context("rex block ls omitted a block ID")?;
        Ok((id.to_string(), b["label"].as_str().unwrap_or("").to_string()))
    }).collect()
}

/// The labels of the other machines this one knows, as `rex hosts` has them.
pub fn hosts() -> Result<Vec<String>> {
    let reply: Value = serde_json::from_str(&rex(&["hosts", "--json"])?).context("rex hosts did not print JSON")?;
    let hosts = reply.get("hosts").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(hosts.iter().filter_map(|h| h.get("label").and_then(Value::as_str).map(str::to_string)).collect())
}

/// Opens a URL on the machine of the app in front of this terminal.
pub fn open(url: &str) -> Result<()> {
    rex(&["open", url]).map(|_| ())
}

pub fn focus_window(session: &str, window: &str) -> Result<()> {
    rex(&["window", "focus", "-s", session, window]).map(|_| ())
}

pub fn focus_block(session: &str, block: &str) -> Result<()> {
    rex(&["block", "focus", "-s", session, block]).map(|_| ())
}

pub fn close_block(session_id: &str, block: &str) -> Result<()> {
    rex(&["block", "close", "-s", session_id, block]).map(|_| ())
}

/// The client that owns a terminal: the app in front of it, as far as Rex
/// knows. None when no client does.
pub fn block_owner(block: &str) -> Result<Option<String>> {
    let out = rex(&["block", "call", "-b", block, "size"])?;
    let reply: Value = serde_json::from_str(&out).context("size did not print JSON")?;
    Ok(reply.get("owner").and_then(Value::as_str).filter(|o| !o.is_empty()).map(str::to_string))
}

/// Has the app `client` perform `action`: one of its own, or one of
/// init.lua, whose questions and jumps then go to that app.
pub fn client_do(client: &str, action: &str, args: &[String]) -> Result<()> {
    let mut argv = vec!["-C", client, "--timeout", "10m", "do", action];
    argv.extend(args.iter().map(String::as_str));
    rex(&argv).map(|_| ())
}

pub fn rename_session(session_id: &str, label: &str) -> Result<()> {
    rex(&["session", "rename", session_id, label]).map(|_| ())
}

pub fn kill_session(session_id: &str) -> Result<()> {
    rex(&["kill", session_id]).map(|_| ())
}
