//! Routines: threads that start themselves on a schedule.
//!
//! A routine is a file, `routines/NAME.toml` beside the config file:
//!
//! ```toml
//! schedule = "weekdays 09:00"
//! prompt = "Look over the open pull requests and say what needs me."
//! project = "api"                 # left out: a thread with no project
//! model = "claude/claude-opus-5-5"   # workspace, base, and model are as in
//!                                    # [defaults], which they override
//! host = "studio"                 # left out: every machine with this file
//! continue = true                 # left out: each run is a new thread
//! fresh = true                    # with continue: a new conversation each run
//! always_settle = true            # left out: a run that needs you stays open
//! ```
//!
//! `routine_dirs` in the config file names more folders of such files, such
//! as a checkout that a team shares. `[routines.NAME]` there gives your own
//! values for a routine's keys, so a shared file needs no `host` of yours.
//!
//! `trex routine new NAME` makes the file from a template and opens it
//! in your editor. Each routine that runs on the machine has a launchd
//! job, which runs `trex routine run NAME --scheduled` when it is due. A
//! run is a normal thread with an interactive agent. It settles itself when
//! the agent finishes with no question asked, or, with `always_settle`,
//! when the agent stops for any reason.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{bail, Context, Result};

use serde::{Deserialize, Serialize};

use crate::config::{self, Settings};
use crate::store;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Routine {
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
    /// With `continue`: each run starts a new conversation in that one
    /// thread, so the agent begins with the prompt alone.
    #[serde(default)]
    pub fresh: bool,
    /// Each run settles when its agent stops, for any reason: also when it
    /// asked for you, stopped in an error, or you wrote to it.
    #[serde(default)]
    pub always_settle: bool,
    #[serde(flatten)]
    pub settings: Settings,
}

/// When a routine is due, in the terms launchd has.
#[derive(Debug, PartialEq)]
pub enum Schedule {
    /// Every so many seconds.
    Every(u64),
    /// At each of these times. A part that is None matches any value.
    At(Vec<Time>),
}

#[derive(Debug, PartialEq)]
pub struct Time {
    /// Day of the month, 1 through 31. Missing dates are skipped.
    pub day: Option<u32>,
    /// 1 is Monday, 7 is Sunday.
    pub weekday: Option<u32>,
    pub hour: Option<u32>,
    pub minute: u32,
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// Reads a schedule: `every 30m`, `every 2h`, `hourly`, `hourly :15`,
/// `daily 09:00`, `weekdays 09:00`, `monthly 09:00`, `monthly 19 09:00`,
/// or days such as `mon,thu 14:30`.
pub fn parse_schedule(text: &str) -> Result<Schedule> {
    let lower = text.trim().to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let bad = || format!("{text:?} is not a schedule; examples: \"every 30m\", \"hourly\", \"daily 09:00\", \"weekdays 09:00\", \"mon,thu 14:30\", \"monthly 09:00\", \"monthly 19 09:00\"");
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
        ["hourly"] => Ok(Schedule::At(vec![Time { day: None, weekday: None, hour: None, minute: 0 }])),
        ["hourly", minute] => {
            let minute = minute.strip_prefix(':').and_then(|m| m.parse().ok()).filter(|m| *m < 60).with_context(bad)?;
            Ok(Schedule::At(vec![Time { day: None, weekday: None, hour: None, minute }]))
        }
        ["monthly", time] | ["monthly", _, time] => {
            let day = if words.len() == 3 {
                words[1].parse::<u32>().ok().filter(|d| (1..=31).contains(d)).with_context(bad)?
            } else {
                1
            };
            let (hour, minute) = clock(time).with_context(bad)?;
            Ok(Schedule::At(vec![Time { day: Some(day), weekday: None, hour: Some(hour), minute }]))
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
            Ok(Schedule::At(weekdays.into_iter().map(|weekday| Time { day: None, weekday, hour: Some(hour), minute }).collect()))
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
                    for (key, value) in [("Day", time.day), ("Weekday", time.weekday.map(|d| d % 7)), ("Hour", time.hour), ("Minute", Some(time.minute))] {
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
        bail!("the routine name {name:?} must be lowercase letters, digits, and dashes");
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

impl Routine {
    /// False when the routine names another machine.
    pub fn runs_here(&self) -> bool {
        self.host.as_ref().is_none_or(|host| host.eq_ignore_ascii_case(&host_name()))
    }
}

/// The folder of the routine files: `routines`, beside the config file.
pub fn dir() -> Result<PathBuf> {
    let config = config::path()?;
    Ok(config.parent().context("the config file has no folder")?.join("routines"))
}

/// Every folder that holds routine files: your own first, then those of
/// `routine_dirs`. A name that is in two of them is the first one's.
pub fn dirs() -> Result<Vec<PathBuf>> {
    let mut dirs = vec![dir()?];
    dirs.extend(config::Config::load()?.routine_dirs()?);
    Ok(dirs)
}

/// The routine's file: the first one of that name in `dirs`. A routine
/// that is not there yet has its file in your own folder.
pub fn file(name: &str) -> Result<PathBuf> {
    let file = format!("{name}.toml");
    let found = dirs()?.into_iter().map(|dir| dir.join(&file)).find(|path| path.is_file());
    Ok(found.unwrap_or(dir()?.join(file)))
}

/// True when the routine's file is in your own folder, not in one of
/// `routine_dirs`.
pub fn is_own(name: &str) -> Result<bool> {
    Ok(file(name)?.parent() == Some(dir()?.as_path()))
}

/// Reads one routine's file.
pub fn read(name: &str) -> Result<Routine> {
    let path = file(name)?;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => bail!("there is no routine called {name:?}"),
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", path.display())),
    };
    let mut keys: toml::Table = toml::from_str(&text).with_context(|| format!("in {}", path.display()))?;
    // Your own values from the config file go over the file's.
    let config = config::Config::load()?;
    let own = config.routine_keys(name);
    keys.extend(own.cloned().unwrap_or_default());
    let mut routine: Routine = toml::Value::Table(keys).try_into().with_context(|| match own {
        Some(_) => format!("in {}, with [routines.{name}] of the config file", path.display()),
        None => format!("in {}", path.display()),
    })?;
    routine.prompt = routine.prompt.trim().to_string();
    Ok(routine)
}

/// Every routine file by name, each read or the reason it cannot be.
pub fn all() -> Result<BTreeMap<String, Result<Routine>>> {
    let mut found = BTreeMap::new();
    for dir in dirs()? {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if let (Some(name), Some("toml")) = (path.file_stem().and_then(|n| n.to_str()), path.extension().and_then(|e| e.to_str())) {
                if check_name(name).is_ok() && !found.contains_key(name) {
                    found.insert(name.to_string(), read(name));
                }
            }
        }
    }
    Ok(found)
}

/// What a new routine's file starts as.
pub fn template(name: &str) -> String {
    format!(
        r#"# trex routine: {name}
# Save and quit to schedule it. Quit with no change to make nothing.

# When it runs. Only these forms work:
#
#   "every 30m"        every 30 minutes, counted from when you save this
#   "every 2h"         every 2 hours, counted the same way
#   "hourly"           at the start of each hour
#   "hourly :15"       at 15 minutes past each hour
#   "daily 09:00"      each day at 09:00
#   "weekdays 09:00"   Monday to Friday at 09:00
#   "mon,thu 14:30"    on those days at 14:30
#   "monthly 09:00"    on the first of each month at 09:00
#   "monthly 19 09:00" on day 19 of each month at 09:00
#
# Monthly days are 1 through 31. Months without that day are skipped.
#
# Days are mon tue wed thu fri sat sun, with commas and no spaces.
# Times are on the 24-hour clock, in this machine's time: 17:30, not 5:30pm.
# One time for each routine. Not accepted: cron lines, "mon-fri", "9am",
# two times such as "09:00,17:00", plain words.
# A run that was due while the machine slept starts when it wakes.
schedule = "weekdays 09:00"

# What the agent is told at each run.
prompt = """

"""

# The project: a name from project_dirs, or a path in its repo.
# Left out: no project, and each run works in a scratch folder.
# project = "api"

# true: every run goes to one thread. Left out: a new thread each run.
# continue = true

# With continue: each run starts a new conversation in that one thread, so
# the agent remembers nothing of the runs before. Left out: one conversation.
# fresh = true

# true: a run settles when its agent stops, also with a question or an error.
# Left out: such a run stays open for you.
# always_settle = true

# Left out: your defaults.
# model = "claude/claude-opus-5-5"
# workspace = "worktree"
# base = "main"

# The machine that runs it. With no host, every machine that has this file
# runs it.
host = "{host}"
"#,
        host = host_name()
    )
}

fn pause_file(name: &str) -> Result<PathBuf> {
    Ok(store::state_dir()?.join("routines").join(format!("{name}.paused")))
}

pub fn is_paused(name: &str) -> Result<bool> {
    Ok(pause_file(name)?.exists())
}

/// A paused routine keeps its job, and each scheduled run does nothing.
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
        assert_eq!(parse_schedule("hourly :15").unwrap(), Schedule::At(vec![Time { day: None, weekday: None, hour: None, minute: 15 }]));
        assert_eq!(parse_schedule("daily 09:05").unwrap(), Schedule::At(vec![Time { day: None, weekday: None, hour: Some(9), minute: 5 }]));
        let Schedule::At(times) = parse_schedule("weekdays 9:00").unwrap() else { panic!() };
        assert_eq!(times.len(), 5);
        let Schedule::At(times) = parse_schedule("mon,sun 14:30").unwrap() else { panic!() };
        assert_eq!(times.iter().map(|t| t.weekday).collect::<Vec<_>>(), [Some(1), Some(7)]);
        for bad in ["", "every 0m", "every 5", "daily", "daily 25:00", "someday 09:00", "hourly 15"] {
            assert!(parse_schedule(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn monthly_schedules() {
        for (input, day, hour, minute) in [
            ("monthly 09:00", 1, 9, 0),
            (" Monthly 19 14:30 ", 19, 14, 30),
            ("monthly 31 23:59", 31, 23, 59),
        ] {
            let schedule = parse_schedule(input).unwrap();
            assert_eq!(schedule, Schedule::At(vec![Time { day: Some(day), weekday: None, hour: Some(hour), minute }]));
            let xml = schedule.launchd();
            assert!(xml.contains(&format!("<key>Day</key>\n      <integer>{day}</integer>")));
            assert!(!xml.contains("<key>Weekday</key>"));
            assert!(!xml.contains("<key>Month</key>"));
        }
        for bad in ["monthly", "monthly 0 09:00", "monthly 32 09:00", "monthly -1 09:00", "monthly first 09:00", "monthly 1 24:00", "monthly 09:60", "monthly 1 09:00 extra"] {
            assert!(parse_schedule(bad).is_err(), "{bad}");
        }
        for input in ["hourly", "daily 09:00", "weekdays 09:00", "sun 08:00"] {
            assert!(!parse_schedule(input).unwrap().launchd().contains("<key>Day</key>"));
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
