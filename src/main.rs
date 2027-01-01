//! trex: threads on Rex. A thread is one task with its own worktree, one
//! agent conversation, and a state: attn, working, or settled.

mod agent;
mod routine;
mod config;
mod git;
mod home;
mod install;
mod layout;
mod linear;
mod name;
mod rex;
mod skill;
mod store;
mod tui;
mod usage;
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
    /// Register an existing linked worktree as a settled thread
    Adopt {
        /// Root of a worktree under ~/worktrees/PROJECT
        path: PathBuf,
        /// Override the thread name without renaming the branch or directory
        #[arg(short, long)]
        name: Option<String>,
    },
    /// Start a thread: a worktree, a Rex session, and an agent
    New {
        /// The agent's first message. With no --name, the thread is named from
        /// it. With neither, the thread is called untitled and the agent waits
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
        /// Start from a Linear issue, such as ENG-123: its branch name, and
        /// its title and description as the agent's first message
        #[arg(short, long)]
        issue: Option<String>,
    },
    /// List your open Linear issues: ID, state, title
    Issues {
        /// One issue a line for scripts: ID, state, title, branch, with tabs between
        #[arg(long)]
        porcelain: bool,
    },
    /// Look up each open thread's pull request and Linear issue, and settle
    /// a thread whose pull request was merged or closed, or whose issue is
    /// done
    Sync,
    /// Delete a settled thread: its worktree, its branch, and its record.
    /// Refuses when that would lose work
    #[command(visible_alias = "delete")]
    Clean {
        /// project/slug, or the slug [default: every settled thread whose
        /// pull request was merged or closed]
        thread: Option<String>,
        /// Remove it even when work would be lost: changed files, and
        /// commits that are on no remote
        #[arg(long)]
        force: bool,
        /// Settle and delete the thread that owns this Rex session. It is
        /// left open when work would be lost
        #[arg(long, conflicts_with_all = ["thread", "dry_run"])]
        session: Option<String>,
        /// Say what would be removed, and remove nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// List threads: attn, then working, then settled
    List {
        /// Only threads in these states [default: every state]
        #[arg(value_enum)]
        states: Vec<State>,
        #[arg(long)]
        json: bool,
        /// One thread a line for scripts: state, ID, agent, title, issue,
        /// pull request, the agent's last message, with tabs between
        #[arg(long, conflicts_with = "json")]
        porcelain: bool,
        /// Stay open and show the list as it changes, with keys to open,
        /// settle, and delete a thread, until Ctrl-C
        #[arg(short, long, conflicts_with_all = ["json", "porcelain"])]
        watch: bool,
    },
    /// The live panels, with keys: your threads and your routines. It
    /// runs until Ctrl-C
    Tui {
        /// Only these panels [default: the panels of the config's [home]]
        #[arg(value_enum)]
        panels: Vec<config::Panel>,
    },
    /// Make the home session if there is none, and print it: the session
    /// to be in when no thread has you, with the live panels beside
    /// the command of the config's [home]
    Home,
    /// For Claude Code's statusLine: keep the plan limits that it gives on
    /// the standard input, for the usage panel, and print nothing
    Statusline,
    /// List the projects on this machine: name and path, with a tab between
    Projects,
    /// Print the config's default_host, or nothing when there is none
    #[command(hide = true)]
    Host,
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
    /// Focus or restore the thread's configured PR review or diff
    Show {
        #[arg(value_enum)]
        view: layout::View,
        /// Rex session of the thread
        #[arg(long)]
        session: String,
    },
    /// Open a thread and resume its agent if needed
    Reopen {
        /// project/slug, or the slug [default: the thread of the current directory]
        thread: Option<String>,
    },
    /// Threads that start themselves on a schedule: one file each, in the
    /// routines folder beside the config file
    Routine {
        #[command(subcommand)]
        command: RoutineCmd,
    },
    /// Set this machine up: keep the watcher running in the background,
    /// give each routine its schedule, and give the agents the trex skill.
    /// Run it again after you change a routine
    Install,
    /// The guide that teaches a coding agent to use trex
    Skill {
        #[command(subcommand)]
        command: SkillCmd,
    },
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

#[derive(Subcommand)]
enum SkillCmd {
    /// Print the guide
    Show,
    /// Put the skill in the skills folders of Claude Code, Codex, and Pi.
    /// `trex install` does this too
    Setup,
    /// Remove the skill from those folders
    Remove,
    /// Say where the skill is installed
    Status,
}

#[derive(Subcommand)]
enum RoutineCmd {
    /// List the routines: name, schedule, project, whether it is on,
    /// last run, file, with tabs between
    List,
    /// Make a routine's file from a template and open it in your
    /// editor. It is scheduled when you save and quit
    New {
        /// Lowercase letters, digits, and dashes
        name: String,
        /// Open the editor in a Rex session of its own, and print the
        /// session: for a caller that has no terminal
        #[arg(long)]
        open: bool,
    },
    /// Open a routine's file in your editor, and schedule it again when
    /// you quit
    Edit {
        name: String,
        /// As for new
        #[arg(long)]
        open: bool,
    },
    /// Delete a routine's file and its schedule. Its threads stay
    Delete { name: String },
    /// Start a run now
    Run {
        name: String,
        /// As the schedule runs it: nothing happens while the routine is disabled
        #[arg(long, hide = true)]
        scheduled: bool,
    },
    /// Skip the scheduled runs on this machine until enabled
    #[command(visible_alias = "pause")]
    Disable { name: String },
    /// Run on schedule again
    #[command(visible_alias = "resume")]
    Enable { name: String },
}

fn main() {
    // A reader that stops early, such as `head`, ends trex quietly, as it
    // ends other commands. Rust would otherwise fail on the next print.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    if let Err(err) = run(Cli::parse()) {
        eprintln!("trex: {err:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    // Every command but these keeps the machine set up as it goes.
    let own_setup = matches!(cli.command, Cmd::Install | Cmd::Uninstall | Cmd::Watch | Cmd::Agent { .. } | Cmd::Skill { .. });
    if !own_setup {
        install::ensure();
    }
    match cli.command {
        Cmd::Adopt { path, name } => {
            let path = path.canonicalize().context("cannot resolve worktree")?;
            let name = name.or_else(|| path.file_name()?.to_str().map(String::from));
            let thread = create(None, name, Project::Existing(path), Settings::default(), None, None)?;
            println!("adopted {}", thread.id());
            Ok(())
        }
        Cmd::New { prompt, name, project, no_project, model, workspace, base, issue } => {
            let prompt = (!prompt.is_empty()).then(|| prompt.join(" "));
            let project = if no_project { Project::None } else { Project::Named(project) };
            new(prompt, name, project, Settings { workspace, base, model, tabs: None }, issue)
        }
        Cmd::Routine { command } => match command {
            RoutineCmd::List => routines(),
            RoutineCmd::Run { name, scheduled } => routine_run(&name, scheduled),
            RoutineCmd::Disable { name } => routine_pause(&name, true),
            RoutineCmd::Enable { name } => routine_pause(&name, false),
            RoutineCmd::Delete { name } => routine_delete(&name),
            RoutineCmd::New { name, open: true } => routine_open("new", &name),
            RoutineCmd::Edit { name, open: true } => routine_open("edit", &name),
            RoutineCmd::New { name, open: false } => routine_new(&name),
            RoutineCmd::Edit { name, open: false } => routine_edit(&name, None),
        },
        Cmd::Issues { porcelain } => issues(porcelain),
        Cmd::Sync => sync(),
        Cmd::Clean { session: Some(session), force, .. } => clean_session(&session, force),
        Cmd::Clean { thread: None, force: true, .. } => bail!("--force needs a thread or --session"),
        Cmd::Clean { thread, force, dry_run, .. } => clean(thread.as_deref(), force, dry_run),
        Cmd::List { states, watch: true, .. } => tui::run(&[config::Panel::Threads], &states),
        Cmd::Tui { panels } => tui::run(&panels, &[]),
        Cmd::List { states, json, porcelain, .. } => list(&states, json, porcelain),
        Cmd::Home => home::open(),
        Cmd::Statusline => usage::statusline(),
        Cmd::Projects => projects(),
        Cmd::Host => {
            println!("{}", Config::load()?.default_host.unwrap_or_default());
            Ok(())
        }
        Cmd::Options { project } => options(project),
        Cmd::Settle { thread, session } => match session {
            Some(session) => settle(store::find_by_session(&session)?),
            None => settle(store::find(thread.as_deref())?),
        },
        Cmd::Show { view, session } => layout::show(&session, view),
        Cmd::Reopen { thread } => reopen(thread.as_deref()),
        Cmd::Install => {
            install::install()?;
            skill::setup()
        }
        Cmd::Uninstall => {
            install::uninstall()?;
            skill::remove()
        }
        Cmd::Skill { command } => match command {
            SkillCmd::Show => skill::show(),
            SkillCmd::Setup => skill::setup(),
            SkillCmd::Remove => skill::remove(),
            SkillCmd::Status => skill::status(),
        },
        Cmd::Status => status(),
        Cmd::Watch => watch::run(),
        Cmd::Agent { thread } => run_agent(&thread),
    }
}

/// What `trex new` was told about the project.
enum Project {
    Existing(PathBuf),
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

fn new(
    prompt: Option<String>,
    name: Option<String>,
    project: Project,
    flags: Settings,
    issue: Option<String>,
) -> Result<()> {
    print_opened(&create(prompt, name, project, flags, issue, None)?);
    Ok(())
}

/// A routine as the lists show it.
pub struct RoutineRow {
    pub name: String,
    /// Empty for a file that cannot be read.
    pub schedule: String,
    pub project: String,
    /// enabled, disabled, `on HOST`, or what is wrong with it.
    pub status: String,
    /// When its last run started.
    pub last: Option<String>,
    pub file: PathBuf,
}

pub fn routine_rows() -> Result<Vec<RoutineRow>> {
    let jobs = install::routine_jobs()?;
    let threads = store::all()?;
    let mut rows = Vec::new();
    for (name, routine) in routine::all()? {
        let file = routine::file(&name)?;
        let last = threads.iter().filter(|t| t.routine.as_deref() == Some(name.as_str())).map(|t| t.created_at.clone()).max();
        let routine = match routine.and_then(|a| routine::parse_schedule(&a.schedule).map(|_| a)) {
            Ok(routine) => routine,
            Err(_) => {
                let status = "broken: edit it".to_string();
                rows.push(RoutineRow { name, schedule: String::new(), project: String::new(), status, last, file });
                continue;
            }
        };
        let status = if !routine.runs_here() {
            format!("on {}", routine.host.as_deref().unwrap_or_default())
        } else if !jobs.contains(&name) {
            "not scheduled: run trex install".to_string()
        } else if routine::is_paused(&name)? {
            "disabled".to_string()
        } else {
            "enabled".to_string()
        };
        let project = routine.project.as_deref().unwrap_or(config::SCRATCH).to_string();
        rows.push(RoutineRow { name, schedule: routine.schedule, project, status, last, file });
    }
    Ok(rows)
}

fn routines() -> Result<()> {
    for r in routine_rows()? {
        let last = r.last.as_deref().unwrap_or("never");
        println!("{}\t{}\t{}\t{}\t{last}\t{}", r.name, r.schedule, r.project, r.status, r.file.display());
    }
    Ok(())
}

/// Reads a routine's file and checks all that a run would need.
fn routine_check(name: &str) -> Result<routine::Routine> {
    let routine = routine::read(name)?;
    routine::parse_schedule(&routine.schedule)?;
    if routine.prompt.is_empty() {
        bail!("the prompt is empty");
    }
    let config = Config::load()?;
    let project = match &routine.project {
        Some(project) => {
            let repo = find_repo(&config, Some(project.clone()))?;
            repo.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string()
        }
        None => config::SCRATCH.to_string(),
    };
    config.resolve(&project, routine.settings.clone())?;
    Ok(routine)
}

/// Runs `trex routine new` or `edit` in a Rex session of its own on this
/// machine, where the editor has a terminal. Prints the session as `trex
/// new` prints a thread's. The session closes when the editor is quit.
fn routine_open(what: &str, name: &str) -> Result<()> {
    routine::check_name(name)?;
    // Said here: the session would close on these before they were read.
    match (what, routine::file(name)?.exists()) {
        ("new", true) => bail!("there is already a routine called {name:?}"),
        ("edit", false) => bail!("there is no routine called {name:?}"),
        _ => {}
    }
    let trex = std::env::current_exe().context("cannot find the trex program")?;
    let trex = trex.to_str().context("the trex path is not UTF-8")?.to_string();
    let dir = routine::dir()?;
    std::fs::create_dir_all(&dir)?;
    let label = format!("routine/{name}");
    // Rex keeps a session whose last terminal has ended, so the session is
    // closed here. After a failure it waits, so that the reason can be read.
    let script = r#""$0" routine "$1" "$2" || { printf 'Press Enter to close. '; read -r _; }; rex kill "$REX_BLOCK""#;
    let command = ["sh".to_string(), "-c".to_string(), script.to_string(), trex, what.to_string(), name.to_string()];
    let session = rex::new_session(&label, "routine", &dir, &command)?;
    println!("{label}\t{}\t{}", dir.display(), session.session_id);
    Ok(())
}

/// Makes a routine's file from the template, then opens it.
fn routine_new(name: &str) -> Result<()> {
    routine::check_name(name)?;
    let file = routine::file(name)?;
    if file.exists() {
        bail!("there is already a routine called {name:?}; to change it: trex routine edit {name}");
    }
    let template = routine::template(name);
    std::fs::create_dir_all(routine::dir()?)?;
    std::fs::write(&file, &template).with_context(|| format!("cannot write {}", file.display()))?;
    routine_edit(name, Some(&template))
}

/// Opens the routine's file in the editor until it is right, then
/// brings its schedule in step with it. `template` is what a new file
/// started as: left unchanged, the file is removed again.
fn routine_edit(name: &str, template: Option<&str>) -> Result<()> {
    use std::io::IsTerminal;
    routine::check_name(name)?;
    let file = routine::file(name)?;
    if !file.exists() {
        bail!("there is no routine called {name:?}; to make it: trex routine new {name}");
    }
    // With no terminal there is no editor: the file is yours to fill in.
    if !std::io::stdin().is_terminal() {
        println!("{}", file.display());
        return Ok(());
    }
    let editor = ["VISUAL", "EDITOR"].iter().find_map(|var| std::env::var(var).ok().filter(|e| !e.trim().is_empty()));
    let editor = editor.unwrap_or_else(|| "nvim".to_string());
    let mut words = editor.split_whitespace();
    let program = words.next().unwrap_or("nvim");
    let args: Vec<&str> = words.collect();
    loop {
        let status = Command::new(program).args(&args).arg(&file).status().with_context(|| format!("cannot run {program}"))?;
        if !status.success() {
            bail!("{program} did not end well; the file is as it left it: {}", file.display());
        }
        if template.is_some_and(|template| std::fs::read_to_string(&file).is_ok_and(|text| text == template)) {
            std::fs::remove_file(&file)?;
            println!("{name}: not changed, so nothing was made");
            return Ok(());
        }
        match routine_check(name) {
            Ok(routine) => {
                if install::sync_routine(name, &routine)? {
                    println!("{name}: scheduled, {}", routine.schedule);
                } else {
                    println!("{name}: saved; it runs on {}", routine.host.as_deref().unwrap_or_default());
                }
                return Ok(());
            }
            Err(err) => {
                eprintln!("trex: {name}: {err:#}");
                eprint!("Press Enter to edit it again, or ctrl+c to leave the file as it is. ");
                let mut line = String::new();
                if std::io::stdin().read_line(&mut line)? == 0 {
                    bail!("the routine is not scheduled until its file is right");
                }
            }
        }
    }
}

fn routine_delete(name: &str) -> Result<()> {
    routine::check_name(name)?;
    let file = routine::file(name)?;
    if !file.exists() {
        bail!("there is no routine called {name:?}");
    }
    if !routine::is_own(name)? {
        bail!("{} is in a folder of routine_dirs, which others may share; to stop it here: trex routine disable {name}", file.display());
    }
    install::remove_routine(name)?;
    std::fs::remove_file(&file).with_context(|| format!("cannot remove {}", file.display()))?;
    routine::set_paused(name, false)?;
    println!("{name}: deleted");
    Ok(())
}

/// Starts a run of the routine: a thread named after it and the day.
fn routine_run(name: &str, scheduled: bool) -> Result<()> {
    routine::check_name(name)?;
    let routine = routine::read(name)?;
    if scheduled && (routine::is_paused(name)? || !routine.runs_here()) {
        println!("{}\t{name}\tskipped", store::now());
        return Ok(());
    }
    let project = match routine.project {
        Some(project) => Project::Named(Some(project)),
        None => Project::None,
    };
    // One thread for every run: the newest thread of the routine, or a
    // new one named after it.
    let earlier = store::all()?.into_iter().filter(|t| t.routine.as_deref() == Some(name)).max_by(|a, b| a.created_at.cmp(&b.created_at));
    let thread = match (routine.continues, earlier) {
        (true, Some(thread)) => match continue_run(thread, &routine.prompt, routine.fresh, routine.always_settle)? {
            Some(thread) => thread,
            None => {
                println!("{}\t{name}\tskipped: the agent is busy or waits for you", store::now());
                return Ok(());
            }
        },
        (true, None) => create(Some(routine.prompt), Some(name.to_string()), project, routine.settings, None, Some((name, routine.always_settle)))?,
        (false, _) => {
            let slug = format!("{name}-{}", chrono::Local::now().format("%m%d"));
            create(Some(routine.prompt), Some(slug), project, routine.settings, None, Some((name, routine.always_settle)))?
        }
    };
    if scheduled {
        println!("{}\t{name}\t{}", store::now(), thread.id());
    } else {
        print_opened(&thread);
    }
    Ok(())
}

/// Sends the prompt to the thread's agent as a new unattended run. None
/// when the agent is at work or waits for an answer: the prompt would land
/// in the middle of that. `fresh` starts a new conversation for the run: the
/// thread stays, and the agent knows nothing of the runs before.
fn continue_run(mut thread: Thread, prompt: &str, fresh: bool, always_settle: bool) -> Result<Option<Thread>> {
    let live = match (live_session(&thread)?, &thread.agent_block) {
        (Some(session), Some(block)) => Some((session.to_string(), block.clone())),
        _ => None,
    };
    // The agent's own report, when it still runs in its terminal.
    let reported = live.as_ref().and_then(|(session, block)| {
        let reply = rex::program_status(session, block).ok()?;
        let records = reply.get("records")?.as_array()?.clone();
        let root = records.into_iter().find(|r| r.get("id").and_then(|id| id.as_str()).unwrap_or("").is_empty())?;
        root["state"].as_str().map(str::to_string)
    });
    if matches!(reported.as_deref(), Some("working") | Some("blocked")) {
        return Ok(None);
    }
    thread.unattended = true;
    thread.always_settle = always_settle;
    thread.state = State::Working;
    if fresh {
        if let Some((session, _)) = live {
            close_session(&mut thread, &session)?;
        }
        // A new ID is a new conversation for Claude and Pi. Codex finds
        // its conversation by when it began.
        thread.agent_session = uuid::Uuid::new_v4().to_string();
        thread.conversation_since = Some(store::now());
        thread.prompts_before = 0;
        thread.last_message = None;
        thread.next_prompt = Some(prompt.to_string());
        open_session(&mut thread)?;
        return Ok(Some(thread));
    }
    thread.prompts_before = agent::conversation(&thread).prompts;
    match (live, reported) {
        // The agent waits at its prompt: type the message there.
        (Some((session, block)), Some(_)) => {
            store::save(&mut thread)?;
            let line = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            rex::submit(&session, &block, &line)?;
        }
        // The agent is gone, or the thread is settled: start it again.
        (live, _) => {
            if let Some((session, _)) = live {
                close_session(&mut thread, &session)?;
            }
            thread.next_prompt = Some(prompt.to_string());
            open_session(&mut thread)?;
        }
    }
    Ok(Some(thread))
}

fn routine_pause(name: &str, paused: bool) -> Result<()> {
    routine::read(name)?;
    routine::set_paused(name, paused)?;
    println!("{name}: {}", if paused { "disabled" } else { "enabled" });
    Ok(())
}

/// Makes a thread and opens its session. `routine` names the
/// routine that a run belongs to, with its `always_settle`.
fn create(
    prompt: Option<String>,
    name: Option<String>,
    project: Project,
    flags: Settings,
    issue: Option<String>,
    routine: Option<(&str, bool)>,
) -> Result<Thread> {
    let config = Config::load()?;
    // Asked for by ID: the thread is named after the issue and starts on it.
    let issue = match issue {
        Some(id) => {
            let id = linear::find_id(&id).with_context(|| format!("{id:?} is not an issue ID such as ENG-123"))?;
            Some(linear::issue(&linear::key(&config.linear.key_command)?, &id)?)
        }
        None => None,
    };
    // An issue ID in the name or the prompt links the thread and changes
    // nothing else. A thread is still made when Linear cannot be asked.
    let mentioned = match &issue {
        Some(_) => None,
        None => [name.as_deref(), prompt.as_deref()]
            .into_iter()
            .flatten()
            .find_map(linear::find_id)
            .and_then(|id| linear::issue(&linear::key(&config.linear.key_command).ok()?, &id).ok()),
    };
    let prompt = match (&issue, prompt) {
        (Some(issue), Some(prompt)) => Some(format!("{prompt}\n\n{}", issue.brief())),
        (Some(issue), None) => Some(issue.brief()),
        (None, prompt) => prompt,
    };
    let existing = match &project {
        Project::Existing(path) => Some(path.clone()),
        _ => None,
    };
    let repo = match project {
        Project::Existing(path) => Some(git::main_checkout(&path)?),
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
    // A thread with no project has no repo, so no worktree and no branch.
    let worktree = repo.is_some() && settings.workspace == Workspace::Worktree;

    // Linear's branch name is used unchanged. The folder and the session
    // label are its part after the last slash.
    let linear_branch = match (&name, &issue) {
        (None, Some(issue)) => Some(issue.branch_name.clone()),
        _ => None,
    };
    let (slug, title) = match (&name, &issue, &prompt) {
        (Some(name), Some(issue), _) => (name::slugify(name), issue.title.clone()),
        (Some(name), None, _) => match routine {
            Some((routine, _)) => (name::slugify(name), format!("{routine}, {}", chrono::Local::now().format("%b %-d"))),
            None => (name::slugify(name), name.clone()),
        },
        (None, Some(issue), _) => {
            let last = issue.branch_name.rsplit('/').next().unwrap_or_default();
            (name::slugify(last), issue.title.clone())
        }
        (None, None, Some(prompt)) => name::from_prompt(prompt),
        // Nothing to name it from yet. The agent waits for you.
        (None, None, None) => ("untitled".to_string(), "Untitled".to_string()),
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
    let adopted = if let Some(path) = existing {
        if path.parent() != Some(parent.as_path()) || repo.as_ref() == Some(&path) {
            bail!("expected a linked worktree under {}", parent.display());
        }
        if store::exists(&project, &slug)? || store::all()?.iter().any(|t| t.workspace == path) {
            bail!("thread name or worktree already in use");
        }
        let branch = git::linked_branch(repo.as_ref().context("missing project")?, &path)?;
        Some((path, Some(branch)))
    } else {
        None
    };
    let taken = |slug: &str| -> Result<bool> {
        if store::exists(&project, slug)? {
            return Ok(true);
        }
        Ok(match &repo {
            Some(repo) => {
                worktree
                    && ((linear_branch.is_none() && git::branch_exists(repo, slug)) || parent.join(slug).exists())
            }
            None => parent.join(slug).exists(),
        })
    };
    let mut unique = slug.clone();
    let mut n = 2;
    while adopted.is_none() && taken(&unique)? {
        unique = format!("{slug}-{n}");
        n += 1;
    }
    let slug = unique;

    let adopting = adopted.is_some();
    let (workspace, branch) = match (&repo, adopted) {
        (_, Some(pair)) => pair,
        (Some(repo), None) if worktree => {
            let path = parent.join(&slug);
            let branch = linear_branch.clone().unwrap_or_else(|| slug.clone());
            if git::branch_exists(repo, &branch) {
                // Only an issue's branch can exist here: work on the issue
                // began before the thread did. The thread carries it on.
                if let Some(at) = git::worktree_of(repo, &branch) {
                    bail!("the branch {branch} is already checked out at {}", at.display());
                }
                git::add_worktree_on(repo, &path, &branch)?;
            } else {
                let base = settings.base.unwrap_or_else(|| git::default_base(repo));
                git::add_worktree(repo, &path, &branch, &base)?;
            }
            (path, Some(branch))
        }
        (Some(repo), None) => (repo.clone(), None),
        (None, None) => {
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
        conversation_since: None,
        // With a prompt the agent starts on it at once. Without one it
        // waits for you.
        state: if prompt.is_some() { State::Working } else { State::Attn },
        prompt,
        origin: if routine.is_some() { Origin::Routine } else { Origin::Manual },
        routine: routine.map(|(name, _)| name.to_string()),
        unattended: routine.is_some(),
        always_settle: routine.is_some_and(|(_, always)| always),
        prompts_before: 0,
        next_prompt: None,
        last_message: None,
        opened_tabs: Vec::new(),
        rex_session: None,
        agent_block: None,
        agent_status: None,
        issue: issue.as_ref().or(mentioned.as_ref()).map(linear::Issue::link),
        pr: None,
        extra: Default::default(),
        created_at: now.clone(),
        updated_at: now,
    };
    if adopting {
        thread.state = State::Settled;
        thread.pr = git::pull_request(thread.repo.as_ref().unwrap(), thread.branch.as_deref().unwrap());
        store::save(&mut thread)?;
        return Ok(thread);
    }
    store::save(&mut thread)?;
    open_session(&mut thread).with_context(|| {
        format!("the thread {} was made, but its session was not; try: trex reopen {}", thread.id(), thread.id())
    })?;
    Ok(thread)
}

/// Opens the thread's Rex session, with the agent in its first tab and the
/// tabs of its layout after it.
fn open_session(thread: &mut Thread) -> Result<()> {
    start_agent(thread, None)
}

fn start_agent(thread: &mut Thread, existing: Option<&str>) -> Result<()> {
    let trex = std::env::current_exe().context("cannot find the trex program")?;
    let trex = trex.to_str().context("the trex path is not UTF-8")?.to_string();
    let command = [trex, "agent".to_string(), thread.id()];
    // The agent's tab has the thread's title, as Rex's lists show the tab's
    // name: "agent" on each line there says nothing.
    // A thread of a Linear issue has the issue's ID first: "HAL-12: Title".
    let title: String = thread.title.trim().chars().take(60).collect();
    // A routine's own thread is not about one issue, whatever its prompt names.
    let tab = match thread.issue.as_ref().filter(|_| thread.routine.is_none()) {
        Some(issue) if !title.is_empty() => format!("{}: {title}", issue.id),
        Some(issue) => issue.id.clone(),
        None if title.is_empty() => "agent".to_string(),
        None => title,
    };
    let tab = tab.as_str();
    if let Some(session) = existing {
        // A restored session can contain other work. Leave its panes alone.
        let block = rex::new_window(session, tab, &thread.workspace, &command)?;
        thread.agent_block = Some(block);
    } else {
        let session = rex::new_session(&thread.id(), tab, &thread.workspace, &command)?;
        thread.rex_session = Some(session.session_id);
        thread.agent_block = Some(session.block_id);
        thread.opened_tabs.clear();
    }
    thread.agent_status = None;
    // Before the save: the watcher does not know the session until then,
    // so it does not open the same tabs.
    layout::open(thread);
    store::save(thread)?;
    if let (Some(session), Some(block)) = (existing, &thread.agent_block) {
        rex::focus_block(session, block)?;
    }
    Ok(())
}

/// Closes the thread's session, to start its agent again in a new one. The
/// thread lets go of it first so the watcher ignores the close event.
fn close_session(thread: &mut Thread, session: &str) -> Result<()> {
    thread.rex_session = None;
    thread.agent_block = None;
    store::save(thread)?;
    rex::kill_session(session)
}

fn live_session(thread: &Thread) -> Result<Option<&str>> {
    match thread.rex_session.as_deref() {
        Some(id) if rex::session_exists(id)? => Ok(Some(id)),
        _ => Ok(None),
    }
}

fn issues(porcelain: bool) -> Result<()> {
    let config = Config::load()?;
    let issues = linear::assigned(&linear::key(&config.linear.key_command)?)?;
    let width = issues.iter().map(|i| i.identifier.len()).max().unwrap_or(0);
    let state_width = issues.iter().map(|i| i.state().len()).max().unwrap_or(0);
    for i in &issues {
        if porcelain {
            println!("{}\t{}\t{}\t{}", i.identifier, i.state(), i.title, i.branch_name);
        } else {
            println!("{:<width$}  {:<state_width$}  {}", i.identifier, i.state(), i.title);
        }
    }
    Ok(())
}

/// Looks up the pull request of each open thread's branch, and the Linear
/// issue of each open thread that has one. A thread whose pull request is
/// found merged or closed, or whose issue is found done, is settled, once:
/// a thread that is reopened after that stays open. A settled thread's pull
/// request is looked up too, until it is merged or closed.
pub fn sync() -> Result<()> {
    // The Linear key, looked up at the first thread that has an issue.
    // None inside: there is no key, and that was said.
    let mut key: Option<Option<String>> = None;
    for listed in store::all()? {
        // A settled thread's pull request is still followed until it is
        // merged or closed: `trex clean` and the lists go by what it says.
        let settled = listed.state == State::Settled;
        if settled && listed.pr.as_ref().is_some_and(|pr| pr.is_done()) {
            continue;
        }
        let pr = match (&listed.repo, &listed.branch) {
            (Some(repo), Some(branch)) => git::pull_request(repo, branch),
            _ => None,
        };
        // A routine's own thread is not about one issue.
        let issue = listed.issue.as_ref().filter(|_| !settled && listed.routine.is_none()).and_then(|link| {
            let key = key.get_or_insert_with(linear_key).as_deref()?;
            match linear::issue(key, &link.id) {
                Ok(issue) => Some(issue),
                Err(err) => {
                    eprintln!("trex: {}: {err:#}", listed.id());
                    None
                }
            }
        });
        if pr.is_none() && issue.is_none() {
            continue;
        }
        // Read again: the lookups are slow, and the watcher may have saved
        // the thread since.
        let mut thread = store::find(Some(&listed.id()))?;
        let settled = thread.state == State::Settled;
        let (mut changed, mut finished) = (false, false);
        if let Some(pr) = pr.filter(|pr| thread.pr.as_ref() != Some(pr)) {
            let was_done = thread.pr.as_ref().is_some_and(|old| old.is_done());
            println!("{}\tpr\t#{} {}", thread.id(), pr.number, pr.state.to_lowercase());
            finished |= pr.is_done() && !was_done;
            thread.pr = Some(pr);
            changed = true;
        }
        let id = thread.id();
        if let (Some(issue), Some(link)) = (issue, thread.issue.as_mut()) {
            if link.done != issue.is_done() {
                println!("{id}\tissue\t{} {}", link.id, issue.state().to_lowercase());
                link.done = issue.is_done();
                finished |= link.done;
                changed = true;
            }
        }
        if finished && !settled {
            settle(thread)?;
        } else if changed {
            // A new pull request may be due a tab.
            if !settled {
                layout::open(&mut thread);
            }
            store::save(&mut thread)?;
        }
    }
    Ok(())
}

/// The Linear key for a sync, or None, with the reason said once.
fn linear_key() -> Option<String> {
    match Config::load().and_then(|config| linear::key(&config.linear.key_command)) {
        Ok(key) => Some(key),
        Err(err) => {
            eprintln!("trex: Linear issues were not looked up: {err:#}");
            None
        }
    }
}

fn projects() -> Result<()> {
    for (name, path) in Config::load()?.projects()? {
        println!("{name}\t{}", path.display());
    }
    Ok(())
}

/// For a picker: what a new thread would get with nothing picked, then one
/// `offer` line for each model on the menu, with a name for people when
/// there is one.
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
    // The config's menu first, in its order, then what the installed
    // agents list themselves.
    let mut offered: Vec<String> = Vec::new();
    for offer in &config.models {
        if !offered.contains(offer) {
            println!("offer\t{offer}\t");
            offered.push(offer.clone());
        }
    }
    for (offer, name) in agent::installed_models() {
        if !offered.contains(&offer) {
            println!("offer\t{offer}\t{name}");
            offered.push(offer);
        }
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

fn list(states: &[State], json: bool, porcelain: bool) -> Result<()> {
    let mut threads = store::all()?;
    if !states.is_empty() {
        threads.retain(|t| states.contains(&t.state));
    }
    if porcelain {
        for t in &threads {
            let issue = t.issue.as_ref().map(|i| i.id.as_str()).unwrap_or_default();
            let pr = t.pr.as_ref().map(|pr| format!("#{} {}", pr.number, pr.state.to_lowercase())).unwrap_or_default();
            // One line of it: a porcelain line holds no tab and no newline.
            let said = t.last_message.as_deref().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
            let said: String = said.chars().take(200).collect();
            println!("{}\t{}\t{}\t{}\t{issue}\t{pr}\t{said}", t.state.as_str(), t.id(), t.agent.as_str(), t.title);
        }
        return Ok(());
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&threads)?);
        return Ok(());
    }
    let width = threads.iter().map(|t| t.id().len()).max().unwrap_or(0);
    for t in &threads {
        let mut links = String::new();
        if let Some(issue) = &t.issue {
            links.push_str(&format!("  {}", issue.id));
        }
        if let Some(pr) = &t.pr {
            links.push_str(&format!("  #{} {}", pr.number, pr.state.to_lowercase()));
        }
        println!("{:<8} {:<width$}  {:<6}  {}{links}", t.state.as_str(), t.id(), t.agent.as_str(), t.title);
    }
    Ok(())
}

fn status() -> Result<()> {
    println!("{}", install::status()?);
    println!("watcher log: {}", install::log_path()?.display());
    println!("host: {}", routine::host_name());
    let default_host = match Config::load()?.default_host {
        None => "none: the machine of the focused session".to_string(),
        // The name is either another machine's in `rex hosts`, or it is
        // meant for this one. A wrong name looks like the second.
        Some(host) => match rex::hosts() {
            Ok(hosts) if hosts.contains(&host) => format!("{host}, another machine"),
            Ok(hosts) if hosts.is_empty() => format!("{host}: not in rex hosts, so this machine"),
            Ok(hosts) => format!("{host}: not in rex hosts ({}), so this machine", hosts.join(", ")),
            Err(_) => host,
        },
    };
    println!("default host: {default_host}");
    println!("routines log: {}", install::routines_log()?.display());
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

/// A thread and its session have one name. When you rename the session in
/// Rex, the thread takes the name: its title is what you typed, and its ID
/// is the dashed form of it, which the session's label is then set to. The
/// branch and the folder keep the names they were made with.
pub fn follow_label(mut thread: Thread, label: &str) -> Result<()> {
    if label == thread.id() {
        return Ok(());
    }
    let Some(session) = thread.rex_session.clone() else {
        return Ok(());
    };
    // The project part is not yours to change: `api/new name` and
    // `new name` say the same.
    let typed = label.strip_prefix(&format!("{}/", thread.project)).unwrap_or(label).trim();
    let slug = name::slugify(typed);
    if slug.is_empty() {
        // Nothing to name a thread with. The session gets its name back.
        return rex::rename_session(&session, &thread.id());
    }
    if slug != thread.slug {
        let mut unique = slug.clone();
        let mut n = 2;
        while store::exists(&thread.project, &unique)? {
            unique = format!("{slug}-{n}");
            n += 1;
        }
        let old = thread.clone();
        thread.slug = unique;
        thread.title = typed.to_string();
        store::save(&mut thread)?;
        store::delete(&old)?;
        println!("{}\trenamed\t{}", old.id(), thread.id());
    }
    if label != thread.id() {
        rex::rename_session(&session, &thread.id())?;
    }
    Ok(())
}

pub fn settle(mut thread: Thread) -> Result<()> {
    let session = live_session(&thread)?.map(str::to_string);
    // The final reply may have landed after the watcher saw the done event.
    if thread.agent_status.as_ref().is_some_and(|status| status.state == "done") {
        if let Some(message) = agent::conversation(&thread).last_message {
            thread.last_message = Some(message.chars().take(600).collect());
        }
    }
    thread.state = State::Settled;
    // Opened again, it is yours: it does not settle by itself a second time.
    thread.unattended = false;
    thread.rex_session = None;
    thread.agent_block = None;
    // Saved first: when this runs in the thread's own session, closing the
    // session ends this program.
    store::save(&mut thread)?;
    println!("settled {}", thread.id());
    if let Some(session) = session {
        end_session(&session)?;
    }
    Ok(())
}

fn end_session(session: &str) -> Result<()> {
    if let Err(err) = home::ensure_before_closing(session) {
        eprintln!("trex: the home session was not made: {err:#}");
    }
    rex::kill_session(session)
}

/// Settling clears the stored ID before Rex closes the session. A failed
/// close can thus leave only the exact project/slug label to find it by.
fn session_for_cleanup(thread: &Thread) -> Result<Option<String>> {
    let name = thread.id();
    let mut matches = rex::session_labels()?.into_iter()
        .filter(|(id, label)| Some(id) == thread.rex_session.as_ref() || label == &name);
    let Some((session, _)) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        bail!("{name}: multiple Rex sessions match; check rex ls before deleting");
    }
    for owner in store::all()? {
        if owner.rex_session.as_ref() == Some(&session) && (owner.id() != name || owner.state != State::Settled) {
            bail!("{name}: Rex session {session} belongs to an open or different thread ({})", owner.id());
        }
    }
    Ok(Some(session))
}

/// Why removing the thread would lose work, or None when it would not.
fn work_at_risk(thread: &Thread) -> Result<Option<String>> {
    let Some(repo) = &thread.repo else {
        // A thread with no project: its folder holds whatever the agent made.
        let empty = match std::fs::read_dir(&thread.workspace) {
            Ok(mut entries) => entries.next().is_none(),
            Err(_) => true,
        };
        return Ok((!empty).then(|| format!("{} is not empty", thread.workspace.display())));
    };
    let Some(branch) = &thread.branch else {
        // It shares the main checkout, which stays.
        return Ok(None);
    };
    if thread.workspace.is_dir() {
        let changes = git::changes(&thread.workspace)?;
        if !changes.is_empty() {
            return Ok(Some(format!("{} changed or new files in {}", changes.len(), thread.workspace.display())));
        }
    }
    if !git::branch_exists(repo, branch) {
        return Ok(None);
    }
    // A merged pull request has the work, even when its commits were
    // squashed and the remote branch is gone.
    if thread.pr.as_ref().is_some_and(|pr| pr.state == "MERGED") {
        return Ok(None);
    }
    let unpushed = git::unpushed(repo, branch)?;
    Ok((unpushed > 0).then(|| format!("{unpushed} commits on {branch} are on no remote and no other branch")))
}

/// Removes one settled thread: the worktree and branch trex made for it, or
/// its scratch folder, then its record. The agent's conversation stays.
fn clean_one(thread: &Thread, force: bool, dry_run: bool) -> Result<()> {
    if thread.state != State::Settled {
        bail!("{} is not settled; settle it first", thread.id());
    }
    if !force {
        if let Some(risk) = work_at_risk(thread)? {
            bail!("{}: {risk}; pass --force to remove it anyway", thread.id());
        }
    }
    let mut removed = Vec::new();
    if let Some(session) = session_for_cleanup(thread)? {
        if !dry_run {
            end_session(&session)?;
            if rex::session_exists(&session)? {
                bail!("{}: Rex session {session} is still open", thread.id());
            }
        }
        removed.push(format!("Rex session {session}"));
    }
    match (&thread.repo, &thread.branch) {
        (Some(repo), Some(branch)) => {
            if thread.workspace.is_dir() {
                if !dry_run {
                    git::remove_worktree(repo, &thread.workspace, force)?;
                }
                removed.push(format!("worktree {}", thread.workspace.display()));
            }
            if git::branch_exists(repo, branch) {
                if !dry_run {
                    git::delete_branch(repo, branch)?;
                }
                removed.push(format!("branch {branch}"));
            }
        }
        (Some(_), None) => {}
        (None, _) => {
            if thread.workspace.is_dir() {
                if !dry_run {
                    std::fs::remove_dir_all(&thread.workspace)
                        .with_context(|| format!("cannot remove {}", thread.workspace.display()))?;
                }
                removed.push(format!("folder {}", thread.workspace.display()));
            }
        }
    }
    if !dry_run {
        store::delete(thread)?;
    }
    removed.push("record".to_string());
    let verb = if dry_run { "would remove" } else { "removed" };
    println!("{verb} {}: {}", thread.id(), removed.join(", "));
    Ok(())
}

/// Settles and deletes the thread of a session. What would be lost is
/// looked for first, so that a refusal leaves the thread open.
fn clean_session(session: &str, force: bool) -> Result<()> {
    let mut thread = store::find_by_session(session)?;
    if !force {
        if let Some(risk) = work_at_risk(&thread)? {
            bail!("{}: {risk}; pass --force to remove it anyway", thread.id());
        }
    }
    settle(thread.clone())?;
    thread.state = State::Settled;
    clean_one(&thread, force, false)
}

fn clean(name: Option<&str>, force: bool, dry_run: bool) -> Result<()> {
    if let Some(name) = name {
        return clean_one(&store::find(Some(name))?, force, dry_run);
    }
    // With no thread named: only the ones whose work is over.
    let mut failed = 0;
    for thread in store::all()? {
        let finished = thread.pr.as_ref().is_some_and(|pr| pr.is_done());
        if thread.state != State::Settled || !finished {
            continue;
        }
        if let Err(err) = clean_one(&thread, false, dry_run) {
            eprintln!("trex: skipped {err:#}");
            failed += 1;
        }
    }
    if failed > 0 {
        bail!("{failed} threads were not removed");
    }
    Ok(())
}

fn reopen(name: Option<&str>) -> Result<()> {
    let mut thread = store::find(name)?;
    let existing = live_session(&thread)?.map(str::to_owned);
    if let (Some(session), Some(block)) = (&existing, &thread.agent_block) {
        if !rex::agent_missing(session, block)? {
            print_opened(&thread);
            return Ok(());
        }
    }
    if !thread.workspace.is_dir() {
        bail!("the workspace {} is gone", thread.workspace.display());
    }
    // A resumed agent waits for your next message.
    thread.state = State::Attn;
    thread.unattended = false;
    start_agent(&mut thread, existing.as_deref())?;
    print_opened(&thread);
    Ok(())
}

/// Runs the thread's agent in this terminal. When the agent exits, the
/// terminal becomes a shell in the workspace, so the tab stays.
fn run_agent(id: &str) -> Result<()> {
    let mut thread = store::find(Some(id))?;
    let argv = agent::command(&thread, Config::load()?.agent_args(thread.agent))?;
    // Sent once: the next time the agent is resumed, it only resumes.
    if thread.next_prompt.take().is_some() {
        store::save(&mut thread)?;
    }
    if let Err(err) = Command::new(&argv[0]).args(&argv[1..]).status() {
        eprintln!("trex: cannot run {}: {err}", argv[0]);
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    Err(Command::new(&shell).exec()).with_context(|| format!("cannot run {shell}"))
}
