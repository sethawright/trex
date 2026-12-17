//! `trex install`: what a machine needs beyond the binary. Today that is
//! one launchd job, which keeps `trex watch` running.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use crate::store;

const LABEL: &str = "dev.trex.watch";

fn plist_path() -> Result<PathBuf> {
    Ok(store::home()?.join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
}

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

/// The job's definition. launchd starts programs with a short PATH that
/// has no rex in it, so the job gets the PATH of the shell that installs
/// it.
fn plist(trex: &Path, path_var: &str, log: &Path) -> String {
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
    <string>watch</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path_var}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        label = LABEL,
        trex = xml(&trex.to_string_lossy()),
        path_var = xml(path_var),
        log = xml(&log.to_string_lossy()),
    )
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
    let plist_file = plist_path()?;
    std::fs::create_dir_all(plist_file.parent().expect("the job file has a folder"))?;
    let path_var = std::env::var("PATH").unwrap_or_default();
    std::fs::write(&plist_file, plist(&trex, &path_var, &log))
        .with_context(|| format!("cannot write {}", plist_file.display()))?;

    let domain = domain()?;
    // Unloading a job that is not loaded is an error to ignore.
    let _ = launchctl(&["bootout", &format!("{domain}/{LABEL}")])?;
    let out = launchctl(&["bootstrap", &domain, &plist_file.to_string_lossy()])?;
    if !out.status.success() {
        bail!("launchctl bootstrap: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    println!("watcher installed: {}", plist_file.display());
    println!("log: {}", log.display());
    Ok(())
}

/// Stops the watcher and removes its job. Threads and config stay.
pub fn uninstall() -> Result<()> {
    let _ = launchctl(&["bootout", &format!("{}/{LABEL}", domain()?)])?;
    let plist_file = plist_path()?;
    match std::fs::remove_file(&plist_file) {
        Ok(()) => println!("watcher removed: {}", plist_file.display()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => println!("the watcher was not installed"),
        Err(err) => return Err(err).with_context(|| format!("cannot remove {}", plist_file.display())),
    }
    Ok(())
}

/// One line on whether the watcher runs, for `trex status`.
pub fn status() -> Result<String> {
    if !plist_path()?.exists() {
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
        let text = plist(Path::new("/opt/a&b/trex"), "/x/bin:/usr/bin", Path::new("/tmp/watch.log"));
        assert!(text.contains("<string>/opt/a&amp;b/trex</string>\n    <string>watch</string>"));
        assert!(text.contains("<string>/x/bin:/usr/bin</string>"));
        assert!(text.contains("<key>KeepAlive</key>\n  <true/>"));
    }
}
