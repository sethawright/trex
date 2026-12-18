//! `trex install`: what a machine needs beyond the binary. That is launchd
//! jobs: one keeps `trex watch` running, and each routine has one that
//! runs it on its schedule.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use crate::routine::{self, Routine};
use crate::store;

const LABEL: &str = "dev.trex.watch";

pub fn log_path() -> Result<PathBuf> {
    Ok(store::state_dir()?.join("watch.log"))
}

/// `gui/<uid>`: the launchd domain of the user's login session.
fn domain() -> Result<String> {
    let out = Command::new("id").arg("-u").output().context("cannot run id")?;
    Ok(format!("gui/{}", String::from_utf8_lossy(&out.stdout).trim()))
}

fn launchctl(args: &[&str]) -> Result<std::process::Output> {
    Command::new("launchctl").args(args).output().context("cannot run launchctl")
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A job's definition. launchd starts programs with a short PATH that has
/// no rex in it, so the job gets the PATH of the shell that installs it.
/// `when` holds the keys that say when it runs.
fn plist(label: &str, trex: &Path, args: &[&str], when: &str, path_var: &str, log: &Path) -> String {
    let args: String = args.iter().map(|arg| format!("    <string>{}</string>\n", xml(arg))).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{trex}</string>
{args}  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path_var}</string>
  </dict>
{when}  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        label = xml(label),
        trex = xml(&trex.to_string_lossy()),
        path_var = xml(path_var),
        log = xml(&log.to_string_lossy()),
    )
}

/// The watcher starts at login and is started again when it stops.
const ALWAYS: &str = "  <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <true/>\n";

/// The start of a routine job's name. The routine's name follows.
const ROUTINE: &str = "dev.trex.routine.";

fn job_file(label: &str) -> Result<PathBuf> {
    Ok(store::home()?.join("Library/LaunchAgents").join(format!("{label}.plist")))
}

/// Writes a job's file and loads it, in place of the one loaded before.
fn load(label: &str, text: &str) -> Result<PathBuf> {
    let file = job_file(label)?;
    std::fs::create_dir_all(file.parent().expect("the job file has a folder"))?;
    std::fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))?;
    let domain = domain()?;
    // Unloading a job that is not loaded is an error to ignore.
    let _ = launchctl(&["bootout", &format!("{domain}/{label}")])?;
    let out = launchctl(&["bootstrap", &domain, &file.to_string_lossy()])?;
    if !out.status.success() {
        bail!("launchctl bootstrap {label}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(file)
}

/// Unloads a job and removes its file. False when it had none.
fn unload(label: &str) -> Result<bool> {
    let _ = launchctl(&["bootout", &format!("{}/{label}", domain()?)])?;
    let file = job_file(label)?;
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err).with_context(|| format!("cannot remove {}", file.display())),
    }
}

/// The routines that have a job on this machine, by name.
pub fn routine_jobs() -> Result<Vec<String>> {
    let dir = store::home()?.join("Library/LaunchAgents");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_prefix(ROUTINE)?.strip_suffix(".plist").map(str::to_string))
        .collect();
    names.sort();
    Ok(names)
}

pub fn routines_log() -> Result<PathBuf> {
    Ok(store::state_dir()?.join("routines.log"))
}

/// Gives one routine its job. The job gets the watcher's PATH when the
/// watcher is installed: this may run from Rex, whose PATH is shorter.
pub fn install_routine(name: &str, routine: &Routine) -> Result<()> {
    routine::check_name(name)?;
    let schedule = routine::parse_schedule(&routine.schedule).with_context(|| format!("routine {name}"))?;
    let trex = std::env::current_exe().context("cannot find the trex program")?;
    let watcher = std::fs::read_to_string(job_file(LABEL)?).unwrap_or_default();
    let path_var = watcher
        .split_once("<key>PATH</key>")
        .and_then(|(_, rest)| Some(rest.split_once("<string>")?.1.split_once("</string>")?.0))
        .map(|path| path.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
        .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
    let label = format!("{ROUTINE}{name}");
    let args = ["routine", "run", name, "--scheduled"];
    load(&label, &plist(&label, &trex, &args, &schedule.launchd(), &path_var, &routines_log()?))?;
    Ok(())
}

/// Removes one routine's job.
pub fn remove_routine(name: &str) -> Result<bool> {
    unload(&format!("{ROUTINE}{name}"))
}

/// Brings one routine's job in step with its file: a job when it runs
/// on this machine, and none when it does not. True when it has a job.
pub fn sync_routine(name: &str, routine: &Routine) -> Result<bool> {
    if routine.runs_here() {
        install_routine(name, routine)?;
        return Ok(true);
    }
    remove_routine(name)?;
    Ok(false)
}

/// Gives each routine that runs on this machine a job, and removes the
/// job of one whose file is gone.
fn install_routines() -> Result<()> {
    let mut wanted = Vec::new();
    for (name, routine) in routine::all()? {
        match routine.and_then(|routine| Ok((sync_routine(&name, &routine)?, routine))) {
            Ok((true, routine)) => {
                println!("routine installed: {name}, {}", routine.schedule);
                wanted.push(name);
            }
            Ok((false, _)) => {}
            Err(err) => {
                eprintln!("trex: routine {name}: {err:#}");
                // Its job stays as it was until the file is mended.
                wanted.push(name);
            }
        }
    }
    for name in routine_jobs()? {
        if !wanted.contains(&name) && remove_routine(&name)? {
            println!("routine removed: {name}");
        }
    }
    Ok(())
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Writes the watcher's launchd job and starts it. Safe to run again:
/// after a new build it restarts the watcher on the new binary.
pub fn install() -> Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("trex install knows only launchd, on macOS");
    }
    for program in ["rex", "git"] {
        if !on_path(program) {
            bail!("{program} is not on the PATH; the watcher would not find it either");
        }
    }
    // The path trex was run by, not what it links to, so that a rebuild in
    // place or a new link target is picked up by a restart.
    let trex = std::env::current_exe().context("cannot find the trex program")?;
    let log = log_path()?;
    std::fs::create_dir_all(log.parent().expect("the log has a folder"))?;
    let path_var = std::env::var("PATH").unwrap_or_default();
    let file = load(LABEL, &plist(LABEL, &trex, &["watch"], ALWAYS, &path_var, &log))?;
    if let Ok(off) = off_file() {
        let _ = std::fs::remove_file(off);
    }
    println!("watcher installed: {}", file.display());
    println!("log: {}", log.display());
    install_routines()
}

/// What identifies the trex program file: it changes when trex is built
/// again.
fn program_stamp() -> Option<String> {
    let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{}:{}", modified.as_nanos(), meta.len()))
}

fn stamp_file() -> Result<PathBuf> {
    Ok(store::state_dir()?.join("watch.stamp"))
}

/// The watcher says which build it is, when it starts.
pub fn write_stamp() {
    if let (Ok(file), Some(stamp)) = (stamp_file(), program_stamp()) {
        let _ = std::fs::write(file, stamp);
    }
}

/// `trex uninstall` leaves this file, so that the next command does not
/// install everything again.
fn off_file() -> Result<PathBuf> {
    Ok(store::state_dir()?.join("auto-install-off"))
}

/// True when a routine's file and its job are out of step: the file is
/// newer than the job, a routine of this machine has no job, or a job has
/// no file. A file that cannot be read is skipped: it is fixed by hand.
fn routines_changed() -> bool {
    let Ok(routines) = routine::all() else {
        return false;
    };
    let jobs = routine_jobs().unwrap_or_default();
    let changed = |file: &Path| std::fs::metadata(file).and_then(|m| m.modified()).ok();
    for (name, routine) in &routines {
        let Ok(routine) = routine else {
            continue;
        };
        if routine::parse_schedule(&routine.schedule).is_err() {
            continue;
        }
        let has_job = jobs.contains(name);
        if routine.runs_here() != has_job {
            return true;
        }
        let (Ok(file), Ok(job)) = (routine::file(name), job_file(&format!("{ROUTINE}{name}"))) else {
            continue;
        };
        // The config file can change a routine too: [routines.NAME].
        let config = crate::config::path().ok().and_then(|path| changed(&path));
        if has_job && changed(&file).max(config) > changed(&job) {
            return true;
        }
    }
    jobs.iter().any(|name| !routines.contains_key(name))
}

/// Keeps the machine set up with no `trex install`: run before each
/// command. It installs what is missing, restarts a watcher that runs an
/// older build, and gives a changed routine its schedule. It says nothing,
/// and a failure waits for a `trex install`, which says why.
pub fn ensure() {
    let default_setup = std::env::var_os("TREX_STATE_DIR").is_none() && std::env::var_os("TREX_CONFIG").is_none();
    if !cfg!(target_os = "macos") || !default_setup || off_file().is_ok_and(|file| file.exists()) {
        return;
    }
    let installed = job_file(LABEL).is_ok_and(|file| file.exists());
    if !installed || routines_changed() {
        if let Ok(trex) = std::env::current_exe() {
            let _ = Command::new(trex)
                .arg("install")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        return;
    }
    // A watcher from before the stamp wrote none: it is an older build too.
    let running = stamp_file().ok().and_then(|file| std::fs::read_to_string(file).ok());
    if running != program_stamp() {
        if let Ok(domain) = domain() {
            let _ = launchctl(&["kickstart", "-k", &format!("{domain}/{LABEL}")]);
        }
    }
}

/// Stops the watcher and removes every job. Threads and config stay.
pub fn uninstall() -> Result<()> {
    for name in routine_jobs()? {
        unload(&format!("{ROUTINE}{name}"))?;
        println!("routine removed: {name}");
    }
    if let Ok(off) = off_file() {
        let _ = std::fs::write(off, "");
    }
    if unload(LABEL)? {
        println!("watcher removed: {}", job_file(LABEL)?.display());
    } else {
        println!("the watcher was not installed");
    }
    Ok(())
}

/// One line on whether the watcher runs, for `trex status`.
pub fn status() -> Result<String> {
    if !job_file(LABEL)?.exists() {
        return Ok("watcher: not installed; run trex install".to_string());
    }
    let out = launchctl(&["print", &format!("{}/{LABEL}", domain()?)])?;
    let text = String::from_utf8_lossy(&out.stdout);
    let pid = text.lines().find_map(|l| l.trim().strip_prefix("pid = "));
    Ok(match pid {
        Some(pid) if out.status.success() => format!("watcher: running, pid {pid}"),
        _ => "watcher: installed but not running; see the log".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_job_runs_trex_watch_with_the_given_path() {
        let text = plist(LABEL, Path::new("/opt/a&b/trex"), &["watch"], ALWAYS, "/x/bin:/usr/bin", Path::new("/tmp/watch.log"));
        assert!(text.contains("<string>/opt/a&amp;b/trex</string>\n    <string>watch</string>"));
        assert!(text.contains("<string>/x/bin:/usr/bin</string>"));
        assert!(text.contains("<key>KeepAlive</key>\n  <true/>"));
    }
}
