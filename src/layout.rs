//! A thread's layout: the tabs and panes its session has besides the
//! agent's, from `tabs` in the config.
//!
//! Each is opened once in the life of a session. One that you close stays
//! closed until the thread is reopened.

use crate::config::{Config, Tab, When};
use crate::store::Thread;
use crate::{git, rex};

/// Opens each tab of the thread's layout that is due and was not opened in
/// this session. True when one was: the thread then needs a save. The
/// focus stays where it is. A tab that cannot be opened is said, and is
/// tried again the next time.
pub fn open(thread: &mut Thread) -> bool {
    let (Some(session), Some(agent)) = (thread.rex_session.clone(), thread.agent_block.clone()) else {
        return false;
    };
    // A routine's run that nobody has looked at yet has only its agent.
    if thread.unattended {
        return false;
    }
    let config = match Config::load() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("trex: {}: the layout was not read: {err:#}", thread.id());
            return false;
        }
    };
    let tabs: Vec<&Tab> = config.tabs(&thread.project).iter().filter(|t| !thread.opened_tabs.contains(&t.name)).collect();
    if tabs.is_empty() {
        return false;
    }
    let base = thread.repo.as_ref().map(|repo| config.base(&thread.project).unwrap_or_else(|| git::default_base(repo)));
    // Looked up at the first tab that asks.
    let mut changed: Option<bool> = None;
    let mut opened = false;
    for tab in tabs {
        if tab.when == When::Changed
            && !*changed.get_or_insert_with(|| base.as_deref().is_some_and(|base| git::differs_from(&thread.workspace, base)))
        {
            continue;
        }
        let base = base.as_deref().unwrap_or("HEAD");
        // A diff from here to the files is what a pull request would show,
        // with what is not committed yet.
        let fork = git::merge_base(&thread.workspace, base).unwrap_or_else(|| base.to_string());
        let command: Vec<String> =
            tab.command.iter().map(|arg| arg.replace("{merge_base}", &fork).replace("{base}", base)).collect();
        let made = match tab.split {
            Some(side) => rex::split(&session, &agent, side.as_str(), &thread.workspace, &tab.name, tab.ratio(), &command),
            None => rex::new_window(&session, &tab.name, &thread.workspace, &command),
        };
        match made {
            Ok(_) => {
                thread.opened_tabs.push(tab.name.clone());
                opened = true;
            }
            Err(err) => eprintln!("trex: {}: the tab {:?} was not opened: {err:#}", thread.id(), tab.name),
        }
    }
    opened
}
