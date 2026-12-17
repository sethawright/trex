//! The skill: what tells a coding agent how to use trex.
//!
//! The guide is part of the program, so it describes the commands of the
//! version that is installed. What goes into an agent's skills folder is a
//! short file that tells the agent to run `trex skill show`.

use std::path::PathBuf;

use anyhow::{bail, Context, Result};

use crate::store;

/// The guide that `trex skill show` prints.
pub const GUIDE: &str = include_str!("../skill/guide.md");

/// A line that only a file written by trex has. A `trex` skill without it
/// is someone's own, and is left alone.
const MARK: &str = "<!-- Installed by \"trex skill setup\". Remove it with \"trex skill remove\". -->";

fn stub() -> String {
    format!(
        "---\nname: trex\ndescription: Use the trex CLI to start, list, follow, settle, reopen, and delete threads (one task, one git worktree, one Rex session, one coding agent), and to manage routines, which start threads on a schedule. Use when the user asks for a thread, for work in its own worktree or in the background, or about routines.\n---\n{MARK}\n\nRun `trex skill show` and follow the guide it prints. The guide comes from\nthe installed trex, so it describes the commands of that version.\n\nIf the command fails, use `trex --help` and `trex COMMAND --help`.\n"
    )
}

/// The skills folders of the agents: Claude Code's own, and the one that
/// Codex, Pi, and others share.
fn folders() -> Result<Vec<PathBuf>> {
    let home = store::home()?;
    Ok(vec![home.join(".claude/skills/trex"), home.join(".agents/skills/trex")])
}

fn is_ours(file: &std::path::Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| text.contains(MARK))
}

/// Writes the skill into each agent's skills folder. Safe to run again.
pub fn setup() -> Result<()> {
    for folder in folders()? {
        let file = folder.join("SKILL.md");
        if file.exists() && !is_ours(&file) {
            println!("skill kept: {} is not from trex", file.display());
            continue;
        }
        std::fs::create_dir_all(&folder).with_context(|| format!("cannot create {}", folder.display()))?;
        std::fs::write(&file, stub()).with_context(|| format!("cannot write {}", file.display()))?;
        println!("skill installed: {}", file.display());
    }
    Ok(())
}

/// Removes the skill that `setup` wrote.
pub fn remove() -> Result<()> {
    for folder in folders()? {
        let file = folder.join("SKILL.md");
        if is_ours(&file) {
            std::fs::remove_file(&file).with_context(|| format!("cannot remove {}", file.display()))?;
            let _ = std::fs::remove_dir(&folder);
            println!("skill removed: {}", file.display());
        }
    }
    Ok(())
}

pub fn status() -> Result<()> {
    for folder in folders()? {
        let file = folder.join("SKILL.md");
        let state = match (file.exists(), is_ours(&file)) {
            (true, true) => "installed",
            (true, false) => "another skill named trex is there",
            (false, _) => "not installed",
        };
        println!("{}: {state}", file.display());
    }
    Ok(())
}

pub fn show() -> Result<()> {
    use std::io::Write;
    // A reader that stops early, such as `head`, is not an error.
    match std::io::stdout().write_all(GUIDE.as_bytes()) {
        Err(err) if err.kind() != std::io::ErrorKind::BrokenPipe => bail!(err),
        _ => Ok(()),
    }
}
