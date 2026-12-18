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
    /// What the limit is of, when that is more than a length of time: a
    /// model, for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// How long the window is, in minutes: 300 is five hours. 0: not known.
    pub minutes: i64,
    /// From 0 to 100.
    pub used: f64,
    /// When the window is empty again, in seconds since 1970.
    pub resets_at: i64,
}

impl Window {
    /// Its label, or `5h`, `week`, or the length in days, hours, or minutes.
    pub fn name(&self) -> String {
        if let Some(label) = &self.label {
            return label.clone();
        }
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
        if left <= 0 || length <= 0 || gone * 20 < length || self.used <= 0.0 {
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
    /// What stops the work or costs more, in the agent's own words: a
    /// limit that is reached, for one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

fn claude_file() -> Result<PathBuf> {
    Ok(store::state_dir()?.join("usage/claude.json"))
}

/// What `trex statusline` keeps: Claude Code's own `rate_limits`, as it
/// gave them, so that a limit this build does not know is not lost.
#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    as_of: DateTime<Utc>,
    rate_limits: serde_json::Map<String, Value>,
}

/// The windows that Claude Code always has for a plan, with their keys.
const CLAUDE_WINDOWS: [(&str, i64); 2] = [("five_hour", 300), ("seven_day", 10080)];

/// One of Claude Code's limits, by its key. `five_hour` and `seven_day`
/// are named by their length. `seven_day_fable` is a week's limit of one
/// model, and is named `fable`. Another key is its own name.
fn claude_window(key: &str, value: &Value) -> Option<Window> {
    let used = value.get("used_percentage")?.as_f64()?;
    let resets_at = value.get("resets_at").and_then(Value::as_i64).unwrap_or(0);
    let (label, minutes) = match key {
        "five_hour" => (None, 300),
        "seven_day" => (None, 10080),
        key => match key.strip_prefix("seven_day_") {
            Some(model) => (Some(model.replace('_', " ")), 10080),
            None => (Some(key.replace('_', " ")), 0),
        },
    };
    Some(Window { label, minutes, used, resets_at })
}

impl Kept {
    /// The windows: the two of every plan first, then the others by name.
    /// A window of every plan that Claude Code did not give is empty: it
    /// gives one only while it is open.
    fn usage(&self) -> Usage {
        let mut windows: Vec<Window> = CLAUDE_WINDOWS
            .iter()
            .map(|(key, minutes)| {
                let none = Window { label: None, minutes: *minutes, used: 0.0, resets_at: 0 };
                self.rate_limits.get(*key).and_then(|v| claude_window(key, v)).unwrap_or(none)
            })
            .collect();
        let mut others: Vec<Window> = self
            .rate_limits
            .iter()
            .filter(|(key, _)| !CLAUDE_WINDOWS.iter().any(|(known, _)| known == key))
            .filter_map(|(key, value)| claude_window(key, value))
            .collect();
        others.sort_by_key(|w| w.name());
        windows.extend(others);
        Usage { windows, as_of: self.as_of, notes: Vec::new() }
    }
}

/// What to keep of what Claude Code gives a status line command. None
/// when it gives no limits, as before the first answer of a session, or
/// with no plan. A window that it gave before and leaves out now is kept:
/// it leaves one out when the window is over, and the window's own time
/// says so.
fn from_statusline(input: &Value, before: Option<Kept>, now: DateTime<Utc>) -> Option<Kept> {
    let given = input.get("rate_limits")?.as_object()?;
    if !given.values().any(|v| v.get("used_percentage").is_some()) {
        return None;
    }
    let mut rate_limits = before.map(|kept| kept.rate_limits).unwrap_or_default();
    rate_limits.extend(given.clone());
    Some(Kept { as_of: now, rate_limits })
}

fn kept() -> Option<Kept> {
    serde_json::from_str(&std::fs::read_to_string(claude_file().ok()?).ok()?).ok()
}

/// `trex statusline`: keeps the limits that Claude Code gives on the
/// standard input. It prints nothing, so the status line stays empty.
pub fn statusline() -> Result<()> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let Some(keep) = serde_json::from_str::<Value>(&text).ok().and_then(|input| from_statusline(&input, kept(), Utc::now()))
    else {
        return Ok(());
    };
    let path = claude_file()?;
    let dir = path.parent().context("the usage file has no folder")?;
    std::fs::create_dir_all(dir)?;
    // Whole, through a temporary file: each Claude session writes here.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string(&keep)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn claude() -> Option<Usage> {
    kept().map(|kept| kept.usage())
}

/// The limits in one line of a Codex session's file, with the line's time.
fn from_codex_line(line: &str) -> Option<Usage> {
    let event: Value = serde_json::from_str(line).ok()?;
    let limits = event.pointer("/payload/rate_limits")?;
    let window = |key: &str| {
        let w = limits.get(key)?;
        Some(Window {
            label: None,
            minutes: w.get("window_minutes")?.as_i64()?,
            used: w.get("used_percent")?.as_f64()?,
            resets_at: w.get("resets_at")?.as_i64()?,
        })
    };
    let mut windows: Vec<Window> = [window("primary"), window("secondary")].into_iter().flatten().collect();
    windows.sort_by_key(|w| w.minutes);
    let as_of = DateTime::parse_from_rfc3339(event.get("timestamp")?.as_str()?).ok()?.with_timezone(&Utc);
    // What stops the work or costs more.
    let mut notes = Vec::new();
    if let Some(kind) = limits.get("rate_limit_reached_type").and_then(Value::as_str) {
        notes.push(format!("limit reached: {}", kind.replace('_', " ")));
    }
    if limits.get("spend_control_reached").and_then(Value::as_bool) == Some(true) {
        notes.push("spend limit reached".to_string());
    }
    if limits.pointer("/credits/has_credits").and_then(Value::as_bool) == Some(true) {
        let balance = limits.pointer("/credits/balance").map(|b| b.as_str().map(str::to_string).unwrap_or_else(|| b.to_string()));
        notes.push(match balance.filter(|b| b != "null") {
            Some(balance) => format!("credits: {balance}"),
            None => "credits in use".to_string(),
        });
    }
    (!windows.is_empty()).then_some(Usage { windows, as_of, notes })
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
            "seven_day_fable": { "used_percentage": 80, "resets_at": 1738857600 },
            "five_hour": { "used_percentage": 23.5, "resets_at": 1738425600 },
            "seven_day": { "used_percentage": 41.2, "resets_at": 1738857600 }
        }});
        let kept = from_statusline(&input, None, now).unwrap();
        let usage = kept.usage();
        assert_eq!(usage.as_of, now);
        let shown = |usage: &Usage| usage.windows.iter().map(|w| (w.name(), w.used)).collect::<Vec<_>>();
        assert_eq!(shown(&usage), [("5h".into(), 23.5), ("week".into(), 41.2), ("fable".into(), 80.0)]);
        // The five hours are over, and Claude Code leaves them out: the
        // week is new, and the rest is as it was.
        let later = at("2026-12-18T13:00:00Z");
        let one = json!({ "rate_limits": { "seven_day": { "used_percentage": 42, "resets_at": 1738857600 } } });
        let kept = from_statusline(&one, Some(kept), later).unwrap();
        assert_eq!(shown(&kept.usage()), [("5h".into(), 23.5), ("week".into(), 42.0), ("fable".into(), 80.0)]);
        assert_eq!(kept.usage().as_of, later);
        // A window of every plan that was never given is there, and empty.
        let fresh = from_statusline(&one, None, now).unwrap().usage();
        assert_eq!(shown(&fresh), [("5h".into(), 0.0), ("week".into(), 42.0)]);
        assert!(fresh.windows[0].is_over(now));
        // No limits: before the first answer of a session.
        assert!(from_statusline(&json!({ "model": {} }), None, now).is_none());
        assert!(from_statusline(&json!({ "rate_limits": {} }), None, now).is_none());
    }

    #[test]
    fn reads_a_line_of_a_codex_session() {
        let line = r#"{"timestamp":"2026-12-18T19:44:44.217Z","type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{"limit_id":"codex","primary":{"used_percent":16.0,"window_minutes":10080,"resets_at":1797970099},"secondary":{"used_percent":3.0,"window_minutes":300,"resets_at":1797700000},"credits":{"has_credits":true,"balance":"12.50"},"spend_control_reached":true,"rate_limit_reached_type":"workspace_member_usage_limit_reached","plan_type":"pro"}}}"#;
        let usage = from_codex_line(line).unwrap();
        assert_eq!(usage.as_of, at("2026-12-18T19:44:44.217Z"));
        assert_eq!(usage.windows.iter().map(|w| (w.name(), w.used)).collect::<Vec<_>>(), [("5h".into(), 3.0), ("week".into(), 16.0)]);
        assert_eq!(usage.notes, ["limit reached: workspace member usage limit reached", "spend limit reached", "credits: 12.50"]);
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
        let window = |used: f64, left_minutes: i64| Window { label: None, minutes: 300, used, resets_at: now.timestamp() + left_minutes * 60 };
        // Half used with four of five hours left: the rest lasts one hour.
        assert_eq!(window(50.0, 240).wall_in(now), Some(3600));
        // Half used with one hour left: there is room.
        assert_eq!(window(50.0, 60).wall_in(now), None);
        // Ten minutes in is too early to say.
        assert_eq!(window(20.0, 290).wall_in(now), None);
        assert_eq!(window(100.0, 60).wall_in(now), Some(0));
        assert!(window(90.0, -1).is_over(now));
        assert_eq!(window(90.0, -1).wall_in(now), None);
        assert_eq!(Window { label: None, minutes: 4320, used: 0.0, resets_at: 0 }.name(), "3d");
    }
}
