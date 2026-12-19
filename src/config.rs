//! Settings for new threads. Each one is looked up in this order, and the
//! first place that has it wins: the command line, the project's section of
//! the config file, the file's `[defaults]`, then what trex does unasked.
//!
//! ```toml
//! project_dirs = ["~/work", "~/code"]   # where `--project NAME` looks
//! scratch_dir = "~/scratch"              # where threads with no project work
//! default_host = "studio"                # new threads and home go there
//! models = ["claude/claude-opus-5-5", "codex"]   # the menu a picker offers
//! routine_dirs = ["~/work/team-tools/routines"]  # more folders of routines
//!
//! [defaults]
//! workspace = "worktree"            # or "checkout": the main checkout
//! base = "master"                   # what a worktree's branch starts from
//! model = "claude/claude-opus-5-5"  # agent/model, or an agent alone
//!
//! [[defaults.tabs]]                # more tabs in a thread's session
//! name = "diff"
//! command = ["lazygit"]             # unset: a shell
//! when = "changed"                  # only once the thread changed files
//! split = "right"                   # a pane beside the agent, not a tab
//! ratio = 40                        # the percent of the split it gets
//!
//! [projects.dotfiles]
//! workspace = "checkout"
//! tabs = []                         # a project's list replaces the default
//!
//! [agents.claude]                # also [agents.codex] and [agents.pi]
//! args = ["--permission-mode", "auto", "--chrome"]   # added to each start
//!
//! [routines.triage]             # your own values for one routine's keys
//! host = "studio"
//!
//! [home]                       # the session `trex home` makes
//! dir = "~/notes"              # where it starts [default: your home folder]
//! command = ["nvim", "index.md"]   # its left pane [default: a shell]
//! above = [["nvim", "todo.md"]]    # more panes above it, one for each command
//! below = [["htop"]]               # and below it
//! even = true                  # the left panes are equally high
//! chat = ["claude"]            # an agent to ask, under the threads
//! panels = ["threads", "routines", "usage"] # the live panels on the right
//! split = false                # true: a pane for each panel
//!
//! [quick_terminal]              # what Rex's quick terminal opens on
//! dir = "~/notes"
//! command = ["nvim", "todo.md"]
//!
//! [usage]
//! ask_claude = true            # ask Anthropic for Claude's limits, with its sign-in
//! ask_codex = true             # ask OpenAI for Codex's limits, with its sign-in
//!
//! [linear]
//! # A command that prints a Linear API key. The key is not kept here.
//! key_command = ["op", "read", "op://Private/Linear API key/credential"]
//! ```

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use serde::Deserialize;

use crate::agent::Agent;
use crate::store;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Workspace {
    /// Its own worktree and branch
    Worktree,
    /// The project's main checkout, on whatever branch it is on
    Checkout,
}

/// One place's settings. A setting left out is None, and the next place is
/// asked.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Workspace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What a thread's session has besides the agent's tab. A project's
    /// list replaces the default list whole.
    #[serde(default, skip_serializing)]
    pub tabs: Option<Vec<Tab>>,
}

/// One more tab in a thread's session, or one more pane in the agent's tab.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    /// The label of the tab or pane, which can hold what a command can.
    /// One name is opened once in a session.
    pub name: String,
    /// What it runs, in the thread's workspace. Empty: a shell. In an
    /// argument, `{base}` is the branch the thread started from, and
    /// `{merge_base}` is the commit where the thread left it. Of the
    /// thread's pull request: `{pr}` is the number, `{pr_repo}` is
    /// `owner/name`, and `{pr_url}` is the address.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub when: When,
    /// Set: a pane on that side of the agent, in the agent's tab.
    pub split: Option<Side>,
    /// The percent of the split that the pane gets. Unset: 50.
    ratio: Option<u8>,
}

impl Tab {
    /// Review and diff panes stay beside the agent even when no side is configured.
    pub fn side(&self) -> Option<Side> {
        self.split.or(match self.when {
            When::Always => None,
            When::Changed | When::Pr => Some(Side::Right),
        })
    }

    pub fn ratio(&self) -> u8 {
        self.ratio.unwrap_or(50).clamp(10, 90)
    }
}

/// When a tab is opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    /// With the session.
    #[default]
    Always,
    /// Once the thread's files differ from its base, as a pull request
    /// would show, or files are changed and not committed. It is looked
    /// up when the session opens and each time the agent stops.
    Changed,
    /// Once the thread's branch has a pull request.
    Pr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Right,
    Left,
    Above,
    Below,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Right => "right",
            Side::Left => "left",
            Side::Above => "above",
            Side::Below => "below",
        }
    }
}

/// The name of the project that threads with no project are filed under.
pub const SCRATCH: &str = "scratch";

#[derive(Debug, Default, Deserialize)]
pub struct Config {
    #[serde(default)]
    project_dirs: Vec<String>,
    scratch_dir: Option<String>,
    /// The machine for new threads, routines, and the home session, from
    /// any machine: a name from `rex hosts`. Unset, or on that machine
    /// itself: the machine of the focused session.
    pub default_host: Option<String>,
    /// More folders that hold routine files, after `routines` beside this
    /// file: a checkout that a team shares, for one.
    #[serde(default)]
    routine_dirs: Vec<String>,
    /// Your own values for the keys of one routine, by its name. Each takes
    /// the place of the same key in the routine's file.
    #[serde(default)]
    routines: HashMap<String, toml::Table>,
    /// The models a picker offers. `--model` takes any model, listed or not.
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    defaults: Settings,
    #[serde(default)]
    projects: HashMap<String, Settings>,
    #[serde(default)]
    pub linear: Linear,
    #[serde(default)]
    pub home: Home,
    #[serde(default)]
    pub usage: UsageSettings,
    #[serde(default)]
    pub quick_terminal: QuickTerminal,
    /// Settings for each agent, by its name: claude, codex, pi.
    #[serde(default)]
    agents: HashMap<String, AgentSettings>,
}

#[derive(Debug, Default, Deserialize)]
pub struct AgentSettings {
    /// Arguments added each time trex starts the agent, before its own.
    #[serde(default)]
    pub args: Vec<String>,
}

/// What the usage panel may do to learn the limits.
#[derive(Debug, Default, Deserialize)]
pub struct UsageSettings {
    /// True: ask Anthropic for Claude's limits, with Claude Code's own
    /// sign-in, as its `/usage` does. That adds the limit of one model and
    /// the usage credits. False: only what Claude Code gives a status line.
    #[serde(default)]
    pub ask_claude: bool,
    /// True: ask OpenAI for Codex's limits, with Codex's own sign-in. That
    /// adds the limit resets that are there to use, and makes the numbers
    /// new when Codex was not used for a while. False: only what Codex
    /// writes in the files of its sessions.
    #[serde(default)]
    pub ask_codex: bool,
}

/// The home session: where you are when no thread has you.
#[derive(Debug, Default, Deserialize)]
pub struct Home {
    /// The folder its terminals start in. Unset: your home folder.
    dir: Option<String>,
    /// What its left pane runs, with a shell after it. Empty: a shell.
    #[serde(default)]
    pub command: Vec<String>,
    /// More commands, each in a pane of its own below the first, with a
    /// shell after it.
    #[serde(default)]
    pub below: Vec<Vec<String>>,
    /// As `below`, for panes above the first, the first listed on top.
    #[serde(default)]
    pub above: Vec<Vec<String>>,
    /// True: the left panes are equally high. False: the first is twice
    /// as high as each of the others.
    #[serde(default)]
    pub even: bool,
    /// A quick chat: an agent's command, such as `["claude"]`, in a pane
    /// on the right, under the threads, with a shell after it. Empty: none.
    #[serde(default)]
    pub chat: Vec<String>,
    /// The live panels on its right. Unset: the threads and the routines.
    panels: Option<Vec<Panel>>,
    /// True: each panel has a pane of its own, one below the other.
    /// False: one pane holds them all.
    #[serde(default)]
    pub split: bool,
}

/// What Rex's quick terminal opens on. Rex makes its session, labelled
/// `quick-terminal`, and the watcher starts the command in it.
#[derive(Debug, Default, Deserialize)]
pub struct QuickTerminal {
    /// The folder the command starts in. Unset: your home folder.
    dir: Option<String>,
    /// What it runs, with a shell after it. Empty: Rex's own shell stays.
    #[serde(default)]
    pub command: Vec<String>,
}

/// A part of `trex tui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
    /// Your threads, by state
    Threads,
    /// Your routines
    Routines,
    /// How much of each agent's plan is used
    Usage,
}

impl Panel {
    pub const ALL: [Panel; 2] = [Panel::Threads, Panel::Routines];

    pub fn as_str(self) -> &'static str {
        match self {
            Panel::Threads => "threads",
            Panel::Routines => "routines",
            Panel::Usage => "usage",
        }
    }
}

impl Home {
    /// The panels, each once. None listed is every panel.
    pub fn panels(&self) -> Vec<Panel> {
        let mut panels: Vec<Panel> = Vec::new();
        for panel in self.panels.as_deref().unwrap_or(&Panel::ALL) {
            if !panels.contains(panel) {
                panels.push(*panel);
            }
        }
        if panels.is_empty() { Panel::ALL.to_vec() } else { panels }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct Linear {
    /// A command that prints a Linear API key. `LINEAR_API_KEY` wins over it.
    #[serde(default)]
    pub key_command: Vec<String>,
}

/// The settings a new thread is made with.
#[derive(Debug, PartialEq)]
pub struct Resolved {
    pub workspace: Workspace,
    /// None: the remote's default branch.
    pub base: Option<String>,
    pub agent: Agent,
    /// None: the agent's own default model.
    pub model: Option<String>,
}

/// `TREX_CONFIG`, or `$XDG_CONFIG_HOME/trex/config.toml`, or
/// `~/.config/trex/config.toml`.
pub fn path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("TREX_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(dir).join("trex/config.toml"));
    }
    Ok(store::home()?.join(".config/trex/config.toml"))
}

/// `~/x` is `x` in the home directory.
fn expand(path: &str) -> Result<PathBuf> {
    match path.strip_prefix("~/") {
        Some(rest) => Ok(store::home()?.join(rest)),
        None if path == "~" => store::home(),
        None => Ok(PathBuf::from(path)),
    }
}

impl Config {
    /// Reads the config file. A missing file is an empty one.
    pub fn load() -> Result<Config> {
        let path = path()?;
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err).with_context(|| format!("cannot read {}", path.display())),
        };
        toml::from_str(&text).with_context(|| format!("in {}", path.display()))
    }

    /// Settles every setting for a new thread in `project`. `flags` holds
    /// what the command line gave.
    /// The arguments that the config adds to an agent's command.
    pub fn agent_args(&self, agent: Agent) -> &[String] {
        self.agents.get(agent.as_str()).map(|a| a.args.as_slice()).unwrap_or_default()
    }

    /// The layout of a thread in `project`: the project's own, or else the
    /// default.
    pub fn tabs(&self, project: &str) -> &[Tab] {
        let own = self.projects.get(project).and_then(|p| p.tabs.as_deref());
        own.or(self.defaults.tabs.as_deref()).unwrap_or_default()
    }

    /// The base that the config names for `project`, if it names one.
    pub fn base(&self, project: &str) -> Option<String> {
        let own = self.projects.get(project).and_then(|p| p.base.clone());
        own.or_else(|| self.defaults.base.clone())
    }

    pub fn resolve(&self, project: &str, flags: Settings) -> Result<Resolved> {
        let project = self.projects.get(project).cloned().unwrap_or_default();
        let layers = [flags, project, self.defaults.clone()];
        let model = layers.iter().find_map(|l| l.model.clone());
        let (agent, model) = match model {
            Some(model) => parse_model(&model)?,
            None => (Agent::Claude, None),
        };
        Ok(Resolved {
            workspace: layers.iter().find_map(|l| l.workspace).unwrap_or(Workspace::Worktree),
            base: layers.iter().find_map(|l| l.base.clone()),
            agent,
            model,
        })
    }

    /// The folder of the project called `name`: the first of `project_dirs`
    /// that holds a folder of that name. A project that is not on this
    /// machine is an error; trex does not clone.
    pub fn project_dir(&self, name: &str) -> Result<PathBuf> {
        if self.project_dirs.is_empty() {
            bail!("cannot look up the project {name:?}: set project_dirs in {}", path()?.display());
        }
        for dir in &self.project_dirs {
            let candidate = expand(dir)?.join(name);
            if candidate.is_dir() {
                return Ok(candidate);
            }
        }
        bail!("no project named {name:?} on this machine, in {}", self.project_dirs.join(", "))
    }

    /// Every project on this machine: each folder in `project_dirs` that is
    /// a git checkout, as its name and path. When two have one name, the
    /// first is listed, as it is the one `project_dir` finds.
    pub fn projects(&self) -> Result<Vec<(String, PathBuf)>> {
        let mut found: Vec<(String, PathBuf)> = Vec::new();
        for dir in &self.project_dirs {
            let Ok(entries) = std::fs::read_dir(expand(dir)?) else {
                continue;
            };
            let mut here: Vec<(String, PathBuf)> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join(".git").exists())
                .filter_map(|p| Some((p.file_name()?.to_str()?.to_string(), p)))
                .filter(|(name, _)| !name.starts_with('.'))
                .collect();
            here.sort();
            for project in here {
                if !found.iter().any(|(name, _)| *name == project.0) {
                    found.push(project);
                }
            }
        }
        Ok(found)
    }

    /// Where threads with no project work, each in its own folder.
    /// The folders of `routine_dirs`, in their order.
    pub fn routine_dirs(&self) -> Result<Vec<PathBuf>> {
        self.routine_dirs.iter().map(|dir| expand(dir)).collect()
    }

    /// What `[routines.NAME]` sets for the routine called `name`.
    pub fn routine_keys(&self, name: &str) -> Option<&toml::Table> {
        self.routines.get(name)
    }

    pub fn home_dir(&self) -> Result<PathBuf> {
        match &self.home.dir {
            Some(dir) => expand(dir),
            None => store::home(),
        }
    }

    pub fn quick_terminal_dir(&self) -> Result<PathBuf> {
        match &self.quick_terminal.dir {
            Some(dir) => expand(dir),
            None => store::home(),
        }
    }

    pub fn scratch_dir(&self) -> Result<PathBuf> {
        match &self.scratch_dir {
            Some(dir) => expand(dir),
            None => Ok(store::home()?.join("scratch")),
        }
    }
}

/// Splits `claude/opus` into the agent and its model. `claude` alone is
/// the agent with its own default model.
fn parse_model(text: &str) -> Result<(Agent, Option<String>)> {
    let (agent, model) = match text.split_once('/') {
        Some((agent, model)) => (agent, Some(model)),
        None => (text, None),
    };
    let Ok(agent) = Agent::from_str(agent, true) else {
        bail!("the model {text:?} must start with claude, codex, or pi");
    };
    if model == Some("") {
        bail!("the model {text:?} names no model after the slash");
    }
    Ok((agent, model.map(str::to_string)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
        [defaults]
        base = "master"
        model = "claude/opus"

        [projects.dotfiles]
        workspace = "checkout"
        model = "pi/some-provider/big-model"
    "#;

    fn resolve_from(text: &str, project: &str, flags: Settings) -> Result<Resolved> {
        toml::from_str::<Config>(text)?.resolve(project, flags)
    }

    #[test]
    fn projects_are_found_in_project_dirs() {
        let dir = std::env::temp_dir().join(format!("trex-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("b/app")).unwrap();
        std::fs::create_dir_all(dir.join("a")).unwrap();
        let text = format!("project_dirs = [{:?}, {:?}]", dir.join("a"), dir.join("b"));
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.project_dir("app").unwrap(), dir.join("b/app"));
        assert!(config.project_dir("missing").is_err());
        // Only a git checkout is a project.
        assert!(config.projects().unwrap().is_empty());
        std::fs::create_dir_all(dir.join("b/app/.git")).unwrap();
        assert_eq!(config.projects().unwrap(), vec![("app".to_string(), dir.join("b/app"))]);
        assert!(toml::from_str::<Config>("").unwrap().project_dir("app").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn with_no_file_trex_picks() {
        let r = resolve_from("", "api", Settings::default()).unwrap();
        assert_eq!(
            r,
            Resolved { workspace: Workspace::Worktree, base: None, agent: Agent::Claude, model: None }
        );
    }

    #[test]
    fn defaults_apply_to_every_project() {
        let r = resolve_from(FILE, "api", Settings::default()).unwrap();
        assert_eq!(r.workspace, Workspace::Worktree);
        assert_eq!(r.base.as_deref(), Some("master"));
        assert_eq!((r.agent, r.model.as_deref()), (Agent::Claude, Some("opus")));
    }

    #[test]
    fn a_project_overrides_defaults() {
        let r = resolve_from(FILE, "dotfiles", Settings::default()).unwrap();
        assert_eq!(r.workspace, Workspace::Checkout);
        assert_eq!(r.base.as_deref(), Some("master"));
        // Only the first slash splits: a model name may hold more.
        assert_eq!((r.agent, r.model.as_deref()), (Agent::Pi, Some("some-provider/big-model")));
    }

    #[test]
    fn flags_override_everything() {
        let flags = Settings {
            workspace: Some(Workspace::Worktree),
            base: Some("develop".into()),
            model: Some("codex".into()),
            tabs: None,
        };
        let r = resolve_from(FILE, "dotfiles", flags).unwrap();
        assert_eq!(r.workspace, Workspace::Worktree);
        assert_eq!(r.base.as_deref(), Some("develop"));
        assert_eq!((r.agent, r.model), (Agent::Codex, None));
    }

    #[test]
    fn a_bad_model_is_an_error() {
        assert!(resolve_from("", "api", Settings { model: Some("gpt/5".into()), ..Default::default() }).is_err());
        assert!(resolve_from("", "api", Settings { model: Some("claude/".into()), ..Default::default() }).is_err());
    }

    #[test]
    fn a_projects_tabs_replace_the_default_ones() {
        let config: Config = toml::from_str(
            r#"
            [[defaults.tabs]]
            name = "diff"
            command = ["lazygit"]
            when = "changed"
            split = "right"
            ratio = 40

            [[defaults.tabs]]
            name = "shell"

            [projects.dotfiles]
            tabs = []

            [[projects.api.tabs]]
            name = "server"
            "#,
        )
        .unwrap();
        let tabs = config.tabs("other");
        assert_eq!(tabs.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["diff", "shell"]);
        assert_eq!((tabs[0].when, tabs[0].split, tabs[0].ratio()), (When::Changed, Some(Side::Right), 40));
        assert_eq!((tabs[1].when, tabs[1].split, tabs[1].ratio()), (When::Always, None, 50));
        assert!(tabs[1].command.is_empty());
        assert!(config.tabs("dotfiles").is_empty());
        assert_eq!(config.tabs("api")[0].name, "server");
        // A key that is not one of a tab's is a mistake, and is said.
        assert!(toml::from_str::<Config>("[[defaults.tabs]]\nname = \"x\"\nwhen = \"changes\"").is_err());
        assert!(toml::from_str::<Config>("[[defaults.tabs]]\nname = \"x\"\nsplt = \"right\"").is_err());
    }
}
