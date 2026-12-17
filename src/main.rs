//! trex: threads on Rex. A thread is one task with its own worktree, one
//! agent conversation, and a state: attn, working, or settled.

mod agent;
mod config;
mod git;
mod install;
mod name;
mod rex;
mod store;
mod watch;

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};

use config::{Config, Settings, Workspace};
use store::{Origin, State, Thread};

#[derive(Parser)]
#[command(name = "trex", version, about = "Threads on Rex: one task, one worktree, one agent")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start a thread: a worktree, a Rex session, and an agent
    New {
        /// The agent's first message. With no --name, the thread is named from it
        prompt: Vec<String>,
        /// Name the thread yourself; it becomes the branch and folder name
        #[arg(short, long)]
        name: Option<String>,
        /// The project: a name looked up in project_dirs, or a path in its repo
        /// [default: the repo of the current directory]
        #[arg(short, long)]
        project: Option<String>,
        /// A thread with no project, in a folder of its own under scratch_dir
        #[arg(long, conflicts_with = "project")]
        no_project: bool,
        /// The agent and model, such as claude/claude-opus-5-5, or an agent alone: claude, codex, pi
        #[arg(short, long)]
        model: Option<String>,
        /// worktree: its own worktree and branch. checkout: the project's main checkout
        #[arg(short, long, value_enum)]
        workspace: Option<Workspace>,
        /// What a worktree's branch starts from
        #[arg(short, long)]
        base: Option<String>,
    },
    /// List threads: attn, then working, then settled
    List {
        #[arg(long)]
        json: bool,
        /// One thread a line for scripts: state, ID, agent, title, with tabs between
        #[arg(long, conflicts_with = "json")]
        porcelain: bool,
    },
    /// List the projects on this machine: name and path, with a tab between
    Projects,
    /// Print the settings a new thread in a project would get, and the model menu
    Options {
        /// The project's name [default: a thread with no project]
        #[arg(short, long)]
        project: Option<String>,
    },
    /// Close a thread's session and mark it settled; the worktree stays
    Settle {
        /// project/slug, or the slug [default: the thread of the current directory]
        thread: Option<String>,
        /// Settle the thread that owns this Rex session
        #[arg(long, conflicts_with = "thread")]
        session: Option<String>,
    },
    /// Open a settled thread's session again and resume its agent
    Reopen {
        /// project/slug, or the slug [default: the thread of the current directory]
        thread: Option<String>,
    },
    /// Set this machine up: keep the watcher running in the background
    Install,
    /// Stop the watcher and remove its background job; threads and config stay
    Uninstall,
    /// Show whether the watcher runs, and where trex keeps its files
    Status,
    /// Keep thread states in step with what the agents report; runs until stopped
    Watch,
    /// Run a thread's agent in this terminal, then leave a shell (trex starts this itself)
    #[command(hide = true)]
    Agent { thread: String },
}

fn main() {
    if let Err(err) = run(Cli::parse()) {
        eprintln!("trex: {err:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Cmd::New { prompt, name, project, no_project, model, workspace, base } => {
            let prompt = (!prompt.is_empty()).then(|| prompt.join(" "));
            let project = if no_project { Project::None } else { Project::Named(project) };
            new(prompt, name, project, Settings { workspace, base, model })
        }
        Cmd::List { json, porcelain } => list(json, porcelain),
        Cmd::Projects => projects(),
        Cmd::Options { project } => options(project),
        Cmd::Settle { thread, session } => match session {
            Some(session) => settle(store::find_by_session(&session)?),
            None => settle(store::find(thread.as_deref())?),
        },
        Cmd::Reopen { thread } => reopen(thread.as_deref()),
        Cmd::Install => install::install(),
        Cmd::Uninstall => install::uninstall(),
        Cmd::Status => status(),
        Cmd::Watch => watch::run(),
        Cmd::Agent { thread } => run_agent(&thread),
    }
}

/// What `trex new` was told about the project.
enum Project {
    /// No project: a scratch thread.
    None,
    /// A name or a path, or nothing, which means the current directory.
    Named(Option<String>),
}

/// The main checkout of the project `given` names. A name with no slash is
/// looked up in project_dirs; anything else is a path in the repo.
fn find_repo(config: &Config, given: Option<String>) -> Result<PathBuf> {
    let dir = match given {
        None => std::env::current_dir()?,
        Some(name) if !name.contains('/') && name != "." && name != ".." => config.project_dir(&name)?,
        Some(path) => PathBuf::from(path),
    };
    git::main_checkout(&dir)
        .with_context(|| "for a thread with no project, pass --no-project".to_string())
}

fn new(prompt: Option<String>, name: Option<String>, project: Project, flags: Settings) -> Result<()> {
    let config = Config::load()?;
    let repo = match project {
        Project::None => None,
        Project::Named(given) => Some(find_repo(&config, given)?),
    };
    let project = match &repo {
        None => config::SCRATCH.to_string(),
        Some(repo) => {
            let name = repo.file_name().and_then(|n| n.to_str()).context("the repo's folder name is not UTF-8")?;
            if name == config::SCRATCH {
                bail!("a project cannot be called {name:?}: threads with no project use that name");
            }
            name.to_string()
        }
    };
    let settings = config.resolve(&project, flags)?;
    settings.agent.check_supported()?;
    // A thread with no project has no repo, so no worktree and no branch.
    let worktree = repo.is_some() && settings.workspace == Workspace::Worktree;

    let (slug, title) = match (&name, &prompt) {
        (Some(name), _) => (name::slugify(name), name.clone()),
        (None, Some(prompt)) => name::from_prompt(prompt),
        (None, None) => bail!("give a prompt or --name"),
    };
    if slug.is_empty() {
        bail!("cannot make a name from that; pass --name with letters or digits");
    }

    // The folder a new thread's own directory goes in: its worktree, or
    // its scratch folder.
    let parent = match &repo {
        Some(_) => store::home()?.join("worktrees").join(&project),
        None => config.scratch_dir()?,
    };
    let taken = |slug: &str| -> Result<bool> {
        if store::exists(&project, slug)? {
            return Ok(true);
        }
        Ok(match &repo {
            Some(repo) => worktree && (git::branch_exists(repo, slug) || parent.join(slug).exists()),
            None => parent.join(slug).exists(),
        })
    };
    let mut unique = slug.clone();
    let mut n = 2;
    while taken(&unique)? {
        unique = format!("{slug}-{n}");
        n += 1;
    }
    let slug = unique;

    let (workspace, branch) = match &repo {
        Some(repo) if worktree => {
            let path = parent.join(&slug);
            let base = settings.base.unwrap_or_else(|| git::default_base(repo));
            git::add_worktree(repo, &path, &slug, &base)?;
            (path, Some(slug.clone()))
        }
        Some(repo) => (repo.clone(), None),
        None => {
            let path = parent.join(&slug);
            std::fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;
            (path, None)
        }
    };
    let workspace = workspace.canonicalize().unwrap_or(workspace);

    let now = store::now();
    let mut thread = Thread {
        project,
        slug,
        title,
        repo,
        workspace,
        branch,
        agent: settings.agent,
        model: settings.model,
        agent_session: uuid::Uuid::new_v4().to_string(),
        // With a prompt the agent starts on it at once. Without one it
        // waits for you.
        state: if prompt.is_some() { State::Working } else { State::Attn },
        prompt,
        origin: Origin::Manual,
        rex_session: None,
        agent_block: None,
        agent_status: None,
        created_at: now.clone(),
        updated_at: now,
    };
    store::save(&mut thread)?;
    open_session(&mut thread).with_context(|| {
        format!("the thread {} was made, but its session was not; try: trex reopen {}", thread.id(), thread.id())
    })?;
    print_opened(&thread);
    Ok(())
}

/// Opens the thread's Rex session, with the agent in its first tab.
fn open_session(thread: &mut Thread) -> Result<()> {
    let trex = std::env::current_exe().context("cannot find the trex program")?;
    let trex = trex.to_str().context("the trex path is not UTF-8")?.to_string();
    let command = [trex, "agent".to_string(), thread.id()];
    let session = rex::new_session(&thread.id(), "agent", &thread.workspace, &command)?;
    thread.rex_session = Some(session.session_id);
    thread.agent_block = Some(session.block_id);
    thread.agent_status = None;
    store::save(thread)
}

fn live_session(thread: &Thread) -> Result<Option<&str>> {
    match thread.rex_session.as_deref() {
        Some(id) if rex::session_exists(id)? => Ok(Some(id)),
        _ => Ok(None),
    }
}

fn projects() -> Result<()> {
    for (name, path) in Config::load()?.projects()? {
        println!("{name}\t{}", path.display());
    }
    Ok(())
}

/// For a picker: what a new thread would get with nothing picked, then one
/// `offer` line for each model on the menu.
fn options(project: Option<String>) -> Result<()> {
    let config = Config::load()?;
    let project = project.unwrap_or_else(|| config::SCRATCH.to_string());
    let settings = config.resolve(&project, Settings::default())?;
    let workspace = match settings.workspace {
        Workspace::Worktree => "worktree",
        Workspace::Checkout => "checkout",
    };
    let model = match &settings.model {
        Some(model) => format!("{}/{model}", settings.agent.as_str()),
        None => settings.agent.as_str().to_string(),
    };
    println!("workspace\t{workspace}");
    println!("base\t{}", settings.base.unwrap_or_default());
    println!("model\t{model}");
    for offer in &config.models {
        println!("offer\t{offer}");
    }
    Ok(())
}

/// The line `new` and `reopen` print, for a script to find the session.
fn print_opened(thread: &Thread) {
    println!(
        "{}\t{}\t{}",
        thread.id(),
        thread.workspace.display(),
        thread.rex_session.as_deref().unwrap_or("")
    );
}

fn list(json: bool, porcelain: bool) -> Result<()> {
    let threads = store::all()?;
    if porcelain {
        for t in &threads {
            println!("{}\t{}\t{}\t{}", t.state.as_str(), t.id(), t.agent.as_str(), t.title);
        }
        return Ok(());
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&threads)?);
        return Ok(());
    }
    let width = threads.iter().map(|t| t.id().len()).max().unwrap_or(0);
    for t in &threads {
        println!("{:<8} {:<width$}  {:<6}  {}", t.state.as_str(), t.id(), t.agent.as_str(), t.title);
    }
    Ok(())
}

fn status() -> Result<()> {
    println!("{}", install::status()?);
    println!("watcher log: {}", install::log_path()?.display());
    println!("config: {}", config::path()?.display());
    println!("threads: {}", store::state_dir()?.join("threads").display());
    let threads = store::all()?;
    let count = |state: State| threads.iter().filter(|t| t.state == state).count();
    println!(
        "{} attn, {} working, {} settled",
        count(State::Attn),
        count(State::Working),
        count(State::Settled)
    );
    Ok(())
}

fn settle(mut thread: Thread) -> Result<()> {
    let session = live_session(&thread)?.map(str::to_string);
    thread.state = State::Settled;
    thread.rex_session = None;
    thread.agent_block = None;
    // Saved first: when this runs in the thread's own session, closing the
    // session ends this program.
    store::save(&mut thread)?;
    println!("settled {}", thread.id());
    if let Some(session) = session {
        rex::kill_session(&session)?;
    }
    Ok(())
}

fn reopen(name: Option<&str>) -> Result<()> {
    let mut thread = store::find(name)?;
    if live_session(&thread)?.is_some() {
        print_opened(&thread);
        return Ok(());
    }
    if !thread.workspace.is_dir() {
        bail!("the workspace {} is gone", thread.workspace.display());
    }
    // A resumed agent waits for your next message.
    thread.state = State::Attn;
    open_session(&mut thread)?;
    print_opened(&thread);
    Ok(())
}

/// Runs the thread's agent in this terminal. When the agent exits, the
/// terminal becomes a shell in the workspace, so the tab stays.
fn run_agent(id: &str) -> Result<()> {
    let thread = store::find(Some(id))?;
    let argv = agent::command(&thread)?;
    if let Err(err) = Command::new(&argv[0]).args(&argv[1..]).status() {
        eprintln!("trex: cannot run {}: {err}", argv[0]);
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    Err(Command::new(&shell).exec()).with_context(|| format!("cannot run {shell}"))
}
