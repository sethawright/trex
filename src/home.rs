//! The home session: the one to be in when no thread has you. It is not a
//! thread. Its left pane runs the config's `[home] command`, and its right
//! side has the live panels of `trex tui`.

use anyhow::{Context, Result};

use crate::config::{Config, Panel};
use crate::rex;

/// The session's label. The session is found by it.
pub const LABEL: &str = "home";

/// The home session's ID. The session is made when there is none, and
/// its home window when that is gone.
pub fn ensure() -> Result<String> {
    let found = rex::session_by_label(LABEL)?;
    if let Some(id) = &found {
        if rex::window(id, LABEL)?.is_some() {
            return Ok(id.clone());
        }
    }
    let config = Config::load()?;
    let dir = config.home_dir()?;
    // A shell follows the command, so that the pane outlives the editor.
    let first = with_shell(&config.home.command);
    let session = match found {
        // The session is there with other windows of yours, and its home
        // window was closed: the window is made again beside them.
        Some(session_id) => {
            let block_id = rex::new_window(&session_id, LABEL, &dir, &first)?;
            rex::Session { session_id, block_id }
        }
        None => rex::new_session(LABEL, LABEL, &dir, &first)?,
    };
    let trex = std::env::current_exe().context("cannot find the trex program")?;
    let trex = trex.to_str().context("the trex path is not UTF-8")?.to_string();
    let panels = config.home.panels();
    if config.home.split {
        // A pane for each panel: the first on the right, the rest below
        // it. The threads get four parts of the height for each one of
        // another panel's.
        let part = |p: &Panel| if *p == Panel::Threads { 4 } else { 1 };
        let mut beside = session.block_id.clone();
        for (i, panel) in panels.iter().enumerate() {
            let command = [trex.clone(), "tui".to_string(), panel.as_str().to_string()];
            // A pane below takes the share of the panels from it on down.
            let below: u32 = panels[i..].iter().map(part).sum();
            let above = part(&panels[i.saturating_sub(1)]);
            let (side, ratio) = if i == 0 { ("right", 50) } else { ("below", (100 * below / (below + above)) as u8) };
            beside = rex::split(&session.session_id, &beside, side, &dir, panel.as_str(), ratio, &command)?;
        }
    } else {
        let mut command = vec![trex, "tui".to_string()];
        command.extend(panels.iter().map(|p| p.as_str().to_string()));
        rex::split(&session.session_id, &session.block_id, "right", &dir, "trex", 50, &command)?;
    }
    // The panes of `above` and `below`, over and under the first one. The
    // panels were put on the right before this, so that they have the
    // whole height. The first pane keeps two parts of the height for each
    // one of another's.
    let mut parts = 2 + (config.home.above.len() + config.home.below.len()) as u32;
    // Each goes right above the first pane, so the first listed ends on top.
    for command in &config.home.above {
        let ratio = (100 / parts) as u8;
        rex::split(&session.session_id, &session.block_id, "above", &dir, &pane_label(command), ratio, &with_shell(command))?;
        parts -= 1;
    }
    let mut over = session.block_id.clone();
    for (i, command) in config.home.below.iter().enumerate() {
        let rest = (config.home.below.len() - i) as u32;
        let ratio = if i == 0 { 100 * rest / parts } else { 100 * rest / (rest + 1) };
        over = rex::split(&session.session_id, &over, "below", &dir, &pane_label(command), ratio as u8, &with_shell(command))?;
    }
    Ok(session.session_id)
}

/// `trex home`: the line a script finds the session by, as `new` prints
/// it, and then the session's home window. You can be in the session
/// already, in another of its windows.
pub fn open() -> Result<()> {
    let session = ensure()?;
    let window = rex::window(&session, LABEL)?.unwrap_or_default();
    println!("{LABEL}\t{}\t{session}\t{window}", Config::load()?.home_dir()?.display());
    Ok(())
}

/// The label Rex gives the session of its quick terminal.
pub const QUICK: &str = "quick-terminal";

/// A command that leaves a shell when it ends, so that its pane stays.
fn with_shell(command: &[String]) -> Vec<String> {
    if command.is_empty() {
        return Vec::new();
    }
    let script = r#""$@"; exec "${SHELL:-/bin/sh}""#;
    ["sh", "-c", script, "sh"].map(String::from).into_iter().chain(command.iter().cloned()).collect()
}

/// A pane's name: the file or the program that its command shows.
fn pane_label(command: &[String]) -> String {
    let last = command.last().map(String::as_str).unwrap_or("shell");
    last.rsplit('/').next().unwrap_or(last).trim_start_matches('_').trim_end_matches(".md").to_string()
}

/// Starts the `[quick_terminal]` command in the quick terminal's session,
/// in place of the one shell Rex made it with. A session that has more
/// than that shell is in use, and is left as it is.
pub fn open_quick(session_id: &str) -> Result<()> {
    let config = Config::load()?;
    let command = &config.quick_terminal.command;
    if command.is_empty() {
        return Ok(());
    }
    // A new session has its terminal a moment after it is announced.
    let mut blocks = Vec::new();
    for _ in 0..20 {
        blocks = rex::blocks(session_id)?;
        if !blocks.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let label = pane_label(command);
    let [(shell, was)] = blocks.as_slice() else {
        return Ok(());
    };
    if *was == label {
        return Ok(());
    }
    let dir = config.quick_terminal_dir()?;
    rex::split(session_id, shell, "right", &dir, &label, 50, &with_shell(command))?;
    rex::close_block(session_id, shell)
}

/// The quick terminal's session, when there is one.
pub fn quick_session() -> Result<Option<String>> {
    rex::session_by_label(QUICK)
}

/// True when the config's `default_host` names another machine: the home
/// session is there, and this machine makes none unasked.
fn home_is_elsewhere() -> bool {
    let Ok(Some(host)) = Config::load().map(|c| c.default_host) else {
        return false;
    };
    rex::hosts().is_ok_and(|hosts| hosts.contains(&host))
}

/// Makes the home session when closing `closing` would leave no session.
/// The quick terminal is not a session to be in.
pub fn ensure_before_closing(closing: &str) -> Result<()> {
    if home_is_elsewhere() {
        return Ok(());
    }
    if rex::session_labels()?.iter().all(|(id, label)| id == closing || label == QUICK) {
        ensure()?;
    }
    Ok(())
}

/// Makes the home session when Rex has no session but the quick
/// terminal's. A list that Rex did not give is an error, and makes nothing.
pub fn ensure_if_none() -> Result<()> {
    if home_is_elsewhere() {
        return Ok(());
    }
    if rex::session_labels()?.values().all(|label| label == QUICK) {
        ensure()?;
    }
    Ok(())
}
