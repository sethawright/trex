//! The home session: the one to be in when no thread has you. It is not a
//! thread. Its left pane runs the config's `[home] command`, and its right
//! side has the live panels of `trex tui`, with the config's `[home] chat`
//! among them.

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
    // The first on the right, the rest below it, each with its share.
    let column = right_column(&config.home.panels(), config.home.split, &config.home.chat, &trex);
    if let Some(first) = column.first() {
        let top = rex::split(&session.session_id, &session.block_id, "right", &dir, &first.label, 50, &first.command)?;
        split_column(&column, &top, &mut |block, pane, ratio| {
            rex::split(&session.session_id, block, "below", &dir, &pane.label, ratio, &pane.command)
        })?;
    }
    // The panes of `above` and `below`, over and under the first one. The
    // panels were put on the right before this, so that they have the
    // whole height. The first pane keeps two parts of the height for each
    // one of another's, or one with `even`.
    let first_parts = if config.home.even { 1 } else { 2 };
    let mut parts = first_parts + (config.home.above.len() + config.home.below.len()) as u32;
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

/// A pane of the home session's right side.
struct Pane {
    label: String,
    command: Vec<String>,
    /// Its share of the height, against the others'.
    parts: u32,
}

/// Split the column into two groups, then divide each group in turn.
/// Chaining 60%, 33%, 50% splits makes Rex see a tiny overlap between
/// chat and routines, so directional focus skips the adjacent pane.
/// With weights 4:4:1:1 the two pairs instead split at 20%, then 50% each.
fn split_column(
    panes: &[Pane],
    top: &str,
    split: &mut impl FnMut(&str, &Pane, u8) -> Result<String>,
) -> Result<()> {
    if panes.len() < 2 {
        return Ok(());
    }
    let (upper, lower) = panes.split_at(panes.len() / 2);
    let parts = |group: &[Pane]| group.iter().map(|p| p.parts).sum::<u32>();
    let ratio = 100 * parts(lower) / parts(panes);
    let bottom = split(top, &lower[0], ratio as u8)?;
    split_column(upper, top, split)?;
    split_column(lower, &bottom, split)
}

/// The panes on the right, from the top. With `split`, each panel has a
/// pane: the threads get four parts of the height for each one of another
/// panel's. Without it, one pane holds every panel. The chat is as high
/// as the threads, right under them, or under the first pane when the
/// threads are not shown.
fn right_column(panels: &[Panel], split: bool, chat: &[String], trex: &str) -> Vec<Pane> {
    let tui = |panels: &[Panel]| {
        let mut command = vec![trex.to_string(), "tui".to_string()];
        command.extend(panels.iter().map(|p| p.as_str().to_string()));
        command
    };
    let mut column: Vec<Pane> = if split {
        let parts = |p: &Panel| if *p == Panel::Threads { 4 } else { 1 };
        panels.iter().map(|p| Pane { label: p.as_str().to_string(), command: tui(&[*p]), parts: parts(p) }).collect()
    } else {
        vec![Pane { label: "trex".to_string(), command: tui(panels), parts: 4 }]
    };
    if !chat.is_empty() {
        let under = column.iter().position(|p| p.label == Panel::Threads.as_str()).unwrap_or(0);
        let pane = Pane { label: "chat".to_string(), command: with_shell(chat), parts: 4 };
        column.insert((under + 1).min(column.len()), pane);
    }
    column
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
    // Rex identifies the foreground process group leader for key routing.
    // Interactive job control gives the command its own group, so Rex sees
    // Neovim instead of the waiting shell. Skip the wrapper's startup files.
    let script = r#"set +o history; "$@"; exec "${SHELL:-/bin/sh}""#;
    ["/bin/bash", "--noprofile", "--norc", "-imc", script, "trex-home"]
        .map(String::from)
        .into_iter()
        .chain(command.iter().cloned())
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(column: &[Pane]) -> Vec<(&str, u32)> {
        column.iter().map(|p| (p.label.as_str(), p.parts)).collect()
    }

    #[test]
    fn home_commands_use_job_control_and_keep_arguments_literal() {
        assert!(with_shell(&[]).is_empty());
        let editor = ["nvim", "-c", "edit a file", "$HOME"].map(String::from);
        let wrapped = with_shell(&editor);
        assert_eq!(&wrapped[..4], ["/bin/bash", "--noprofile", "--norc", "-imc"]);
        assert_eq!(&wrapped[6..], &editor);
    }

    #[test]
    fn chat_and_routines_meet_at_the_boundary_between_pairs() {
        let panels = [Panel::Threads, Panel::Routines, Panel::Usage];
        let column = right_column(&panels, true, &["codex".into()], "trex");
        let mut splits = Vec::new();
        split_column(&column, &column[0].label, &mut |above, pane, ratio| {
            splits.push((above.to_string(), pane.label.clone(), ratio));
            Ok(pane.label.clone())
        }).unwrap();
        assert_eq!(splits, [
            ("threads".into(), "routines".into(), 20),
            ("threads".into(), "chat".into(), 50),
            ("routines".into(), "usage".into(), 50),
        ]);
    }

    #[test]
    fn the_chat_is_under_the_threads() {
        let chat = ["claude".to_string()];
        let both = [Panel::Threads, Panel::Routines];
        let column = right_column(&both, true, &chat, "trex");
        assert_eq!(labels(&column), [("threads", 4), ("chat", 4), ("routines", 1)]);
        assert_eq!(column[0].command, ["trex", "tui", "threads"]);
        // A shell follows the agent, so that the pane stays.
        assert_eq!(column[1].command.last().map(String::as_str), Some("claude"));
        assert_eq!(column[1].command[0], "/bin/bash");
        // One pane for the panels: the chat is under it.
        let column = right_column(&both, false, &chat, "trex");
        assert_eq!(labels(&column), [("trex", 4), ("chat", 4)]);
        assert_eq!(column[0].command, ["trex", "tui", "threads", "routines"]);
        // No threads: under the first pane.
        assert_eq!(labels(&right_column(&[Panel::Routines], true, &chat, "trex")), [("routines", 1), ("chat", 4)]);
        // No chat: as before.
        assert_eq!(labels(&right_column(&both, true, &[], "trex")), [("threads", 4), ("routines", 1)]);
    }
}
