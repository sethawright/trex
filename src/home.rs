//! The home session: the one to be in when no thread has you. It is not a
//! thread. Its left pane runs the config's `[home] command`, and its right
//! pane is the thread list of `trex list --watch`.

use anyhow::{Context, Result};

use crate::config::Config;
use crate::rex;

/// The session's label. The session is found by it.
pub const LABEL: &str = "home";

/// The home session's ID. The session is made when there is none.
pub fn ensure() -> Result<String> {
    if let Some(id) = rex::session_by_label(LABEL)? {
        return Ok(id);
    }
    let config = Config::load()?;
    let dir = config.home_dir()?;
    // A shell follows the command, so that the pane outlives the editor.
    let mut command: Vec<String> = Vec::new();
    if !config.home.command.is_empty() {
        let script = r#""$@"; exec "${SHELL:-/bin/sh}""#;
        command.extend(["sh", "-c", script, "sh"].map(String::from));
        command.extend(config.home.command.iter().cloned());
    }
    let session = rex::new_session(LABEL, LABEL, &dir, &command)?;
    let trex = std::env::current_exe().context("cannot find the trex program")?;
    let trex = trex.to_str().context("the trex path is not UTF-8")?.to_string();
    let list = [trex, "list".to_string(), "--watch".to_string()];
    rex::split(&session.session_id, &session.block_id, &dir, "threads", 35, &list)?;
    Ok(session.session_id)
}

/// `trex home`: the line a script finds the session by, as `new` prints it.
pub fn open() -> Result<()> {
    let session = ensure()?;
    println!("{LABEL}\t{}\t{session}", Config::load()?.home_dir()?.display());
    Ok(())
}

/// Makes the home session when closing `closing` would leave no session.
pub fn ensure_before_closing(closing: &str) -> Result<()> {
    if rex::session_labels()?.keys().all(|id| id == closing) {
        ensure()?;
    }
    Ok(())
}

/// Makes the home session when Rex has no session at all. A list that Rex
/// did not give is an error, and makes nothing.
pub fn ensure_if_none() -> Result<()> {
    if rex::session_labels()?.is_empty() {
        ensure()?;
    }
    Ok(())
}
