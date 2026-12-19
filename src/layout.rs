//! A thread's layout: the tabs and panes its session has besides the
//! agent's, from `tabs` in the config.
//!
//! Automatic layout opens each entry once per session. An explicit
//! request can bring it back after it was closed.

use anyhow::{Context, Result};

use crate::config::{Config, Tab, When};
use crate::store::{self, Thread};
use crate::{git, rex};

/// Opens each tab of the thread's layout that is due and was not opened in
/// this session. True when one was: the thread then needs a save. The
/// focus stays where it is. A tab that cannot be opened is said, and is
/// tried again the next time.
pub fn open(thread: &mut Thread) -> bool {
    let Some(session) = thread.rex_session.clone() else {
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
    let layout = config.tabs(&thread.project);
    let tabs: Vec<&Tab> = layout.iter().filter(|t| !thread.opened_tabs.contains(&t.name)).collect();
    if tabs.is_empty() {
        return false;
    }
    let base = thread.repo.as_ref().map(|repo| config.base(&thread.project).unwrap_or_else(|| git::default_base(repo)));
    // Looked up at the first tab that asks.
    let mut changed: Option<bool> = None;
    let mut opened = false;
    for tab in tabs {
        let due = match tab.when {
            When::Always => true,
            When::Changed => *changed
                .get_or_insert_with(|| base.as_deref().is_some_and(|base| git::differs_from(&thread.workspace, base))),
            When::Pr => thread.pr.is_some(),
        };
        if !due {
            continue;
        }
        let base = base.as_deref().unwrap_or("HEAD");
        let made = place(thread, tab, base, &session, false);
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

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum View {
    PrReview,
    Diff,
}

/// Show the layout entry even if its automatic trigger has already fired.
pub fn show(session: &str, view: View) -> Result<()> {
    let mut thread = store::find_by_session(session)?;
    let config = Config::load()?;
    let (when, trigger) = match view {
        View::PrReview => (When::Pr, "pr"),
        View::Diff => (When::Changed, "changed"),
    };
    let tab = config.tabs(&thread.project).iter().find(|tab| tab.when == when)
        .with_context(|| format!("{} has no tab configured with when = {trigger:?}", thread.project))?;
    // A PR may have been opened since the last sync. Look up only this
    // branch without syncing or settling other threads.
    if when == When::Pr && thread.pr.is_none() {
        if let (Some(repo), Some(branch)) = (&thread.repo, &thread.branch) {
            thread.pr = git::pull_request(repo, branch);
        }
        if thread.pr.is_none() {
            anyhow::bail!("could not find a pull request for {}", thread.id());
        }
    }
    let base = thread.repo.as_ref().map(|repo| config.base(&thread.project).unwrap_or_else(|| git::default_base(repo)));
    place(&thread, tab, base.as_deref().unwrap_or("HEAD"), session, true)?;
    if !thread.opened_tabs.contains(&tab.name) {
        // Re-read after the GitHub and Rex calls to preserve watcher updates.
        let mut current = store::find_by_session(session)?;
        if !current.opened_tabs.contains(&tab.name) {
            current.opened_tabs.push(tab.name.clone());
            store::save(&mut current)?;
        }
    }
    Ok(())
}

/// Automatic opens and palette actions use the same placement. Only the
/// palette looks for an existing view and moves focus to it.
fn place(thread: &Thread, tab: &Tab, base: &str, session: &str, focus: bool) -> Result<()> {
    // A diff from here to the files is what a pull request would show,
    // with what is not committed yet.
    let fork = git::merge_base(&thread.workspace, base).unwrap_or_else(|| base.to_string());
    let (number, url, repo) = match &thread.pr {
        Some(pr) => (pr.number.to_string(), pr.url.clone(), pr.repo().unwrap_or_default().to_string()),
        None => Default::default(),
    };
    let fill = |text: &String| {
        text.replace("{merge_base}", &fork)
            .replace("{base}", base)
            .replace("{pr_repo}", &repo)
            .replace("{pr_url}", &url)
            .replace("{pr}", &number)
    };
    let label = fill(&tab.name);
    let command: Vec<_> = tab.command.iter().map(fill).collect();
    let block = match tab.split {
        Some(side) => {
            if focus {
                if let Some((id, _)) = rex::blocks(session)?.into_iter().find(|(_, name)| name == &label) {
                    return rex::focus_block(session, &id);
                }
            }
            let agent = thread.agent_block.as_deref().context("this thread has no agent pane")?;
            rex::split(session, agent, side.as_str(), &thread.workspace, &label, tab.ratio(), &command)?
        }
        None => {
            if focus {
                if let Some(id) = rex::window(session, &label)? {
                    return rex::focus_window(session, &id);
                }
            }
            rex::new_window(session, &label, &thread.workspace, &command)?
        }
    };
    if focus {
        rex::focus_block(session, &block)?;
    }
    Ok(())
}
