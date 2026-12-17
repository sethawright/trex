//! Automations: threads that start themselves on a schedule.
//!
//! ```toml
//! [automations.triage]
//! schedule = "weekdays 09:00"
//! prompt = "Look over the open pull requests and say what needs me."
//! project = "api"                 # left out: a thread with no project
//! model = "claude/claude-opus-5-5"   # workspace, base, and model are as in
//!                                    # [defaults], which they override
//! host = "studio"                 # left out: every machine with this config
//! continue = true                 # left out: each run is a new thread
//! ```
//!
//! An automation is also made with `trex automation new`, or from Rex. That
//! one belongs to its machine: it is a file of the same form in trex's
//! state folder, not a part of the config.
//!
//! `trex install` gives each automation a launchd job, which runs
//! `trex automation run NAME --scheduled` when it is due. A run is a normal
//! thread with an interactive agent. It settles itself when the agent
//! finishes with no question asked.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{Config, Settings};
use crate::store;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Automation {
    pub schedule: String,
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The machine that runs it, by the name `trex status` prints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// True: each run sends the prompt to one thread, which it makes the
    /// first time. False: each run is a new thread.
    #[serde(default, rename = "continue")]
    pub continues: bool,
    #[serde(flatten)]
    pub settings: Settings,
}

/// When an automation is due, in the terms launchd has.
#[derive(Debug, PartialEq)]
pub enum Schedule {
    /// Every so many seconds.
    Every(u64),
    /// At each of these times. A part that is None matches any value.
    At(Vec<Time>),
}

#[derive(Debug, PartialEq)]
pub struct Time {
    /// 1 is Monday, 7 is Sunday.
    pub weekday: Option<u32>,
    pub hour: Option<u32>,
    pub minute: u32,
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// Reads a schedule: `every 30m`, `every 2h`, `hourly`, `hourly :15`,
/// `daily 09:00`, `weekdays 09:00`, or days such as `mon,thu 14:30`.
pub fn parse_schedule(text: &str) -> Result<Schedule> {
    let lower = text.trim().to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let bad = || format!("{text:?} is not a schedule; examples: \"every 30m\", \"hourly\", \"daily 09:00\", \"weekdays 09:00\", \"mon,thu 14:30\"");
    let clock = |word: &str| -> Option<(u32, u32)> {
        let (hour, minute) = word.split_once(':')?;
        let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
        (hour < 24 && minute < 60).then_some((hour, minute))
    };
    match words.as_slice() {
        ["every", span] => {
            let (number, unit) = span.split_at(span.len().saturating_sub(1));
            let seconds = match (number.parse::<u64>(), unit) {
                (Ok(n), "m") if n > 0 => n * 60,
                (Ok(n), "h") if n > 0 => n * 3600,
                _ => bail!(bad()),
            };
            Ok(Schedule::Every(seconds))
        }
        ["hourly"] => Ok(Schedule::At(vec![Time { weekday: None, hour: None, minute: 0 }])),
        ["hourly", minute] => {
            let minute = minute.strip_prefix(':').and_then(|m| m.parse().ok()).filter(|m| *m < 60).with_context(bad)?;
            Ok(Schedule::At(vec![Time { weekday: None, hour: None, minute }]))
        }
        [days, time] => {
            let (hour, minute) = clock(time).with_context(bad)?;
            let weekdays: Vec<Option<u32>> = match *days {
                "daily" => vec![None],
                "weekdays" => (1..=5).map(Some).collect(),
                list => list
                    .split(',')
                    .map(|day| DAYS.iter().position(|d| *d == day).map(|i| Some(i as u32 + 1)))
                    .collect::<Option<_>>()
                    .with_context(bad)?,
            };
            Ok(Schedule::At(weekdays.into_iter().map(|weekday| Time { weekday, hour: Some(hour), minute }).collect()))
        }
        _ => bail!(bad()),
    }
}

impl Schedule {
    /// The keys of a launchd job that make it run on this schedule.
    pub fn launchd(&self) -> String {
        match self {
            Schedule::Every(seconds) => format!("  <key>StartInterval</key>\n  <integer>{seconds}</integer>\n"),
            Schedule::At(times) => {
                let mut xml = "  <key>StartCalendarInterval</key>\n  <array>\n".to_string();
                for time in times {
                    xml.push_str("    <dict>\n");
                    // launchd counts Sunday as 0.
                    for (key, value) in [("Weekday", time.weekday.map(|d| d % 7)), ("Hour", time.hour), ("Minute", Some(time.minute))] {
                        if let Some(value) = value {
                            xml.push_str(&format!("      <key>{key}</key>\n      <integer>{value}</integer>\n"));
                        }
                    }
                    xml.push_str("    </dict>\n");
                }
                xml + "  </array>\n"
            }
        }
    }
}

/// A name becomes part of a job's name and of each run's branch.
pub fn check_name(name: &str) -> Result<()> {
    let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok {
        bail!("the automation name {name:?} must be lowercase letters, digits, and dashes");
    }
    Ok(())
}

/// This machine's name, as macOS has it for the local network.
pub fn host_name() -> String {
    let name = Command::new("scutil").args(["--get", "LocalHostName"]).output().ok();
    let name = name.map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string()).unwrap_or_default();
    if !name.is_empty() {
        return name;
    }
    let out = Command::new("hostname").arg("-s").output().ok();
    out.map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string()).unwrap_or_default()
}

impl Automation {
    /// False when the automation names another machine.
    pub fn runs_here(&self) -> bool {
        self.host.as_ref().is_none_or(|host| host.eq_ignore_ascii_case(&host_name()))
    }
}

/// Where the automations made on this machine are kept, one file each.
fn local_dir() -> Result<PathBuf> {
    Ok(store::state_dir()?.join("automations"))
}

fn local_file(name: &str) -> Result<PathBuf> {
    Ok(local_dir()?.join(format!("{name}.toml")))
}

/// An automation and where it is from.
pub struct Known {
    pub automation: Automation,
    /// True when it was made on this machine. False: the config has it.
    pub local: bool,
}

/// Every automation: the config's, then this machine's own.
pub fn all(config: &Config) -> Result<BTreeMap<String, Known>> {
    let mut found: BTreeMap<String, Known> = config
        .automations()
        .iter()
        .map(|(name, automation)| (name.clone(), Known { automation: automation.clone(), local: false }))
        .collect();
    let Ok(entries) = std::fs::read_dir(local_dir()?) else {
        return Ok(found);
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let (Some(name), Some("toml")) = (path.file_stem().and_then(|n| n.to_str()), path.extension().and_then(|e| e.to_str())) else {
            continue;
        };
        let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let automation = toml::from_str(&text).with_context(|| format!("in {}", path.display()))?;
        found.entry(name.to_string()).or_insert(Known { automation, local: true });
    }
    Ok(found)
}

pub fn find(config: &Config, name: &str) -> Result<Known> {
    all(config)?.remove(name).with_context(|| format!("there is no automation called {name:?}"))
}

/// Saves an automation of this machine.
pub fn save_local(name: &str, automation: &Automation) -> Result<()> {
    let file = local_file(name)?;
    std::fs::create_dir_all(local_dir()?)?;
    std::fs::write(&file, toml::to_string(automation)?).with_context(|| format!("cannot write {}", file.display()))
}

pub fn delete_local(name: &str) -> Result<()> {
    let file = local_file(name)?;
    std::fs::remove_file(&file).with_context(|| format!("cannot remove {}", file.display()))?;
    set_paused(name, false)
}

fn pause_file(name: &str) -> Result<PathBuf> {
    Ok(store::state_dir()?.join("automations").join(format!("{name}.paused")))
}

pub fn is_paused(name: &str) -> Result<bool> {
    Ok(pause_file(name)?.exists())
}

/// A paused automation keeps its job, and each scheduled run does nothing.
pub fn set_paused(name: &str, paused: bool) -> Result<()> {
    let file = pause_file(name)?;
    if paused {
        std::fs::create_dir_all(file.parent().expect("the file has a folder"))?;
        std::fs::write(&file, "").with_context(|| format!("cannot write {}", file.display()))?;
    } else if file.exists() {
        std::fs::remove_file(&file).with_context(|| format!("cannot remove {}", file.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_are_read() {
        assert_eq!(parse_schedule("every 30m").unwrap(), Schedule::Every(1800));
        assert_eq!(parse_schedule("Every 2h").unwrap(), Schedule::Every(7200));
        assert_eq!(parse_schedule("hourly :15").unwrap(), Schedule::At(vec![Time { weekday: None, hour: None, minute: 15 }]));
        assert_eq!(parse_schedule("daily 09:05").unwrap(), Schedule::At(vec![Time { weekday: None, hour: Some(9), minute: 5 }]));
        let Schedule::At(times) = parse_schedule("weekdays 9:00").unwrap() else { panic!() };
        assert_eq!(times.len(), 5);
        let Schedule::At(times) = parse_schedule("mon,sun 14:30").unwrap() else { panic!() };
        assert_eq!(times.iter().map(|t| t.weekday).collect::<Vec<_>>(), [Some(1), Some(7)]);
        for bad in ["", "every 0m", "every 5", "daily", "daily 25:00", "someday 09:00", "hourly 15"] {
            assert!(parse_schedule(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn launchd_counts_sunday_as_zero() {
        let xml = parse_schedule("sun 08:00").unwrap().launchd();
        assert!(xml.contains("<key>Weekday</key>\n      <integer>0</integer>"));
        assert!(xml.contains("<key>Hour</key>\n      <integer>8</integer>"));
        assert!(parse_schedule("every 5m").unwrap().launchd().contains("<integer>300</integer>"));
    }
}
