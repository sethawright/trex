//! How much of each agent's plan is used: the windows of its limits, how
//! full each is, and when it is empty again.
//!
//! trex reads no agent's credentials and asks no server. Each agent says
//! what it knows on your machine:
//!
//! - Claude Code gives its limits to a status line command. `trex
//!   statusline` is that command: it keeps what it is given, and prints
//!   nothing.
//! - Codex writes its limits in the files of its sessions.
//!
//! So a number is as new as the agent's last answer from its server.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store;

/// One limit: so much use in so much time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// How long the window is, in minutes: 300 is five hours.
    pub minutes: i64,
    /// From 0 to 100.
    pub used: f64,
    /// When the window is empty again, in seconds since 1970.
    pub resets_at: i64,
}

impl Window {
    /// `5h`, `week`, or the length in days, hours, or minutes.
    pub fn name(&self) -> String {
        match self.minutes {
            10080 => "week".to_string(),
            m if m % 1440 == 0 => format!("{}d", m / 1440),
            m if m % 60 == 0 => format!("{}h", m / 60),
            m => format!("{m}m"),
        }
    }

    /// The window was emptied since it was read: nothing of it is used.
    pub fn is_over(&self, now: DateTime<Utc>) -> bool {
        self.resets_at <= now.timestamp()
    }

    /// The seconds until the limit is hit, if the use goes on at the rate
    /// it had in this window so far, and that is before the window is
    /// empty again. None: there is room until then, or it is too early in
    /// the window to say.
    pub fn wall_in(&self, now: DateTime<Utc>) -> Option<i64> {
        let left = self.resets_at - now.timestamp();
        let length = self.minutes * 60;
        let gone = length - left;
        // The first twentieth of a window says little about the rest.
        if left <= 0 || gone * 20 < length || self.used <= 0.0 {
            return None;
        }
        if self.used >= 100.0 {
            return Some(0);
        }
        let wall = ((100.0 - self.used) * gone as f64 / self.used) as i64;
        (wall < left).then_some(wall)
    }
}

/// What one agent last said of its limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// The shortest window first.
    pub windows: Vec<Window>,
    /// When the agent was told so.
    pub as_of: DateTime<Utc>,
}

fn claude_file() -> Result<PathBuf> {
    Ok(store::state_dir()?.join("usage/claude.json"))
}

/// The limits in what Claude Code gives a status line command. None when
/// it gives none, as before the first answer of a session, or with no plan.
fn from_statusline(input: &Value, now: DateTime<Utc>) -> Option<Usage> {
    let limits = input.get("rate_limits")?;
    let window = |key: &str, minutes: i64| {
        let w = limits.get(key)?;
        Some(Window { minutes, used: w.get("used_percentage")?.as_f64()?, resets_at: w.get("resets_at")?.as_i64()? })
    };
    let windows: Vec<Window> = [window("five_hour", 300), window("seven_day", 10080)].into_iter().flatten().collect();
    (!windows.is_empty()).then_some(Usage { windows, as_of: now })
}

/// `trex statusline`: keeps the limits that Claude Code gives on the
/// standard input. It prints nothing, so the status line stays empty.
pub fn statusline() -> Result<()> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let Some(usage) = serde_json::from_str::<Value>(&text).ok().and_then(|input| from_statusline(&input, Utc::now()))
    else {
        return Ok(());
    };
    let path = claude_file()?;
    let dir = path.parent().context("the usage file has no folder")?;
    std::fs::create_dir_all(dir)?;
    // Whole, through a temporary file: each Claude session writes here.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string(&usage)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn claude() -> Option<Usage> {
    serde_json::from_str(&std::fs::read_to_string(claude_file().ok()?).ok()?).ok()
}

/// The limits in one line of a Codex session's file, with the line's time.
fn from_codex_line(line: &str) -> Option<Usage> {
    let event: Value = serde_json::from_str(line).ok()?;
    let limits = event.pointer("/payload/rate_limits")?;
    let window = |key: &str| {
        let w = limits.get(key)?;
        Some(Window {
            minutes: w.get("window_minutes")?.as_i64()?,
            used: w.get("used_percent")?.as_f64()?,
            resets_at: w.get("resets_at")?.as_i64()?,
        })
    };
    let mut windows: Vec<Window> = [window("primary"), window("secondary")].into_iter().flatten().collect();
    windows.sort_by_key(|w| w.minutes);
    let as_of = DateTime::parse_from_rfc3339(event.get("timestamp")?.as_str()?).ok()?.with_timezone(&Utc);
    (!windows.is_empty()).then_some(Usage { windows, as_of })
}

/// The end of a file, from the start of a line: a session's file is long,
/// and its last limits are near the end.
fn tail(path: &Path, bytes: u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(bytes))).ok()?;
    let mut end = Vec::new();
    file.read_to_end(&mut end).ok()?;
    let text = String::from_utf8_lossy(&end).into_owned();
    match (length > bytes, text.find('\n')) {
        (true, Some(first)) => Some(text[first + 1..].to_string()),
        _ => Some(text),
    }
}

/// The folders and files in `dir`, the last by name first. Codex names
/// each by its date.
fn newest_first(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.sort();
    found.reverse();
    found
}

/// The newest limits in the sessions under `sessions`, which holds a
/// folder for each year, month, and day. The sessions of the last days
/// with any are read: the newest one may not have asked its server yet.
fn codex_in(sessions: &Path) -> Option<Usage> {
    let days = newest_first(sessions)
        .into_iter()
        .flat_map(|year| newest_first(&year))
        .flat_map(|month| newest_first(&month))
        .take(3);
    let mut newest: Option<Usage> = None;
    for day in days {
        for file in newest_first(&day).into_iter().take(20) {
            let last = tail(&file, 256 * 1024)
                .and_then(|text| text.lines().rev().filter(|l| l.contains("\"rate_limits\"")).find_map(from_codex_line));
            if let Some(usage) = last {
                if newest.as_ref().is_none_or(|n| n.as_of < usage.as_of) {
                    newest = Some(usage);
                }
            }
        }
        if newest.is_some() {
            break;
        }
    }
    newest
}

pub fn codex() -> Option<Usage> {
    let home = match std::env::var_os("CODEX_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => store::home().ok()?.join(".codex"),
    };
    codex_in(&home.join("sessions"))
}

/// Each agent by its name, with what it last said of its limits.
pub fn all() -> Vec<(&'static str, Option<Usage>)> {
    vec![("claude", claude()), ("codex", codex())]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn reads_what_claude_gives_a_status_line() {
        let now = at("2026-12-18T12:00:00Z");
        let input = json!({ "model": {}, "rate_limits": {
            "five_hour": { "used_percentage": 23.5, "resets_at": 1738425600 },
            "seven_day": { "used_percentage": 41.2, "resets_at": 1738857600 }
        }});
        let usage = from_statusline(&input, now).unwrap();
        assert_eq!(usage.as_of, now);
        assert_eq!(usage.windows.iter().map(|w| (w.name(), w.used)).collect::<Vec<_>>(), [("5h".into(), 23.5), ("week".into(), 41.2)]);
        // One window alone, and none: before the first answer of a session.
        let one = json!({ "rate_limits": { "seven_day": { "used_percentage": 1, "resets_at": 5 } } });
        assert_eq!(from_statusline(&one, now).unwrap().windows.len(), 1);
        assert_eq!(from_statusline(&json!({ "model": {} }), now), None);
        assert_eq!(from_statusline(&json!({ "rate_limits": {} }), now), None);
    }

    #[test]
    fn reads_a_line_of_a_codex_session() {
        let line = r#"{"timestamp":"2026-12-18T19:44:44.217Z","type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{"limit_id":"codex","primary":{"used_percent":16.0,"window_minutes":10080,"resets_at":1797970099},"secondary":{"used_percent":3.0,"window_minutes":300,"resets_at":1797700000},"credits":{"has_credits":false},"plan_type":"pro"}}}"#;
        let usage = from_codex_line(line).unwrap();
        assert_eq!(usage.as_of, at("2026-12-18T19:44:44.217Z"));
        assert_eq!(usage.windows.iter().map(|w| (w.name(), w.used)).collect::<Vec<_>>(), [("5h".into(), 3.0), ("week".into(), 16.0)]);
        assert_eq!(from_codex_line(r#"{"timestamp":"2026-12-18T19:44:44Z","payload":{"rate_limits":{"primary":null,"secondary":null}}}"#), None);
        assert_eq!(from_codex_line("not json"), None);
    }

    #[test]
    fn the_newest_codex_session_with_limits_is_read() {
        let dir = std::env::temp_dir().join(format!("trex-usage-{}", std::process::id()));
        let day = dir.join("2026/12/18");
        std::fs::create_dir_all(&day).unwrap();
        let line = |time: &str, used: u32| {
            format!(r#"{{"timestamp":"{time}","payload":{{"rate_limits":{{"primary":{{"used_percent":{used},"window_minutes":10080,"resets_at":9}}}}}}}}"#)
        };
        std::fs::write(day.join("rollout-a.jsonl"), format!("{}\n{}\n", line("2026-12-18T10:00:00Z", 10), line("2026-12-18T11:00:00Z", 12))).unwrap();
        // A later file by name, whose limits are older, and one with none.
        std::fs::write(day.join("rollout-b.jsonl"), format!("{}\n", line("2026-12-18T09:00:00Z", 8))).unwrap();
        std::fs::write(day.join("rollout-c.jsonl"), "{\"timestamp\":\"2026-12-18T12:00:00Z\"}\n").unwrap();
        let usage = codex_in(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((usage.windows[0].used, usage.as_of), (12.0, at("2026-12-18T11:00:00Z")));
        assert_eq!(codex_in(Path::new("/nonexistent/sessions")), None);
    }

    #[test]
    fn a_wall_is_ahead_when_the_use_is_faster_than_the_window() {
        let now = at("2026-12-18T12:00:00Z");
        let window = |used: f64, left_minutes: i64| Window { minutes: 300, used, resets_at: now.timestamp() + left_minutes * 60 };
        // Half used with four of five hours left: the rest lasts one hour.
        assert_eq!(window(50.0, 240).wall_in(now), Some(3600));
        // Half used with one hour left: there is room.
        assert_eq!(window(50.0, 60).wall_in(now), None);
        // Ten minutes in is too early to say.
        assert_eq!(window(20.0, 290).wall_in(now), None);
        assert_eq!(window(100.0, 60).wall_in(now), Some(0));
        assert!(window(90.0, -1).is_over(now));
        assert_eq!(window(90.0, -1).wall_in(now), None);
        assert_eq!(Window { minutes: 4320, used: 0.0, resets_at: 0 }.name(), "3d");
    }
}
