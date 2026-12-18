//! How much of each agent's plan is used: the windows of its limits, how
//! full each is, and when it is empty again.
//!
//! Unasked, trex reads no agent's credentials and asks no server. Each
//! agent says what it knows on your machine:
//!
//! - Claude Code gives its limits to a status line command. `trex
//!   statusline` is that command: it keeps what it is given, and prints
//!   nothing.
//! - Codex writes its limits in the files of its sessions.
//!
//! So a number is as new as the agent's last answer from its server.
//!
//! Claude Code gives a status line the five hours and the week alone. With
//! `[usage] ask_claude = true`, trex asks Anthropic for the rest as Claude
//! Code's own `/usage` does, with Claude Code's sign-in: the limit of one
//! model, and the usage credits.

use std::io::{Read, Seek, SeekFrom, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// When the window is empty again, in seconds since 1970. 0: not known.
    pub resets_at: i64,
    /// What to say of it in place of that time: the money, for credits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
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
        self.detail.is_none() && self.resets_at <= now.timestamp()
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
    /// What else there is to say of the use, for an agent whose provider
    /// has no windows: the tokens of the last day and week.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub info: Vec<String>,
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
    Some(Window { label, minutes, used, resets_at, detail: None })
}

impl Kept {
    /// The windows: the two of every plan first, then the others by name.
    /// A window of every plan that Claude Code did not give is empty: it
    /// gives one only while it is open.
    fn usage(&self) -> Usage {
        let mut windows: Vec<Window> = CLAUDE_WINDOWS
            .iter()
            .map(|(key, minutes)| {
                let none = Window { label: None, minutes: *minutes, used: 0.0, resets_at: 0, detail: None };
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
        Usage { windows, as_of: self.as_of, notes: Vec::new(), info: Vec::new() }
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

/// How long an answer from a server is used before it is asked again.
const ASK_EVERY: i64 = 300;

/// Claude Code's sign-in token, from where Claude Code keeps it: the
/// macOS Keychain, or a file. None when there is none, or when it is too
/// old: Claude Code makes a new one when it is next used, and trex does
/// not.
fn claude_token(now: DateTime<Utc>) -> Option<String> {
    let keychain = Command::new("security")
        .args(["find-generic-password", "-s", "Claude Code-credentials", "-w"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    let text = keychain.or_else(|| std::fs::read_to_string(store::home().ok()?.join(".claude/.credentials.json")).ok())?;
    let sign_in: Value = serde_json::from_str(&text).ok()?;
    let sign_in = sign_in.get("claudeAiOauth")?;
    let good_until = sign_in.get("expiresAt").and_then(Value::as_i64).unwrap_or(0) / 1000;
    (good_until > now.timestamp() + 60).then(|| sign_in.get("accessToken")?.as_str().map(str::to_string)).flatten()
}

/// `7.65` from 765 with two decimal places.
fn money(minor: f64, places: u32) -> String {
    format!("{:.*}", places as usize, minor / 10f64.powi(places as i32))
}

/// The limits in Anthropic's answer: the windows of the plan, the limit of
/// one model, and the usage credits, which pay for work past the plan.
fn from_claude_answer(answer: &Value, now: DateTime<Utc>) -> Option<Usage> {
    let time = |v: &Value| v.as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map_or(0, |t| t.timestamp());
    let mut windows = Vec::new();
    let mut notes = Vec::new();
    for limit in answer.get("limits").and_then(Value::as_array).into_iter().flatten() {
        let kind = limit.get("kind").and_then(Value::as_str).unwrap_or("");
        let (label, minutes) = match kind {
            "session" => (None, 300),
            "weekly_all" => (None, 10080),
            _ => {
                let model = limit.pointer("/scope/model/display_name").and_then(Value::as_str);
                let name = model.or_else(|| limit.get("scope_key").and_then(Value::as_str)).unwrap_or(kind);
                (Some(name.to_lowercase().replace('_', " ")), if kind.starts_with("weekly") { 10080 } else { 0 })
            }
        };
        let used = limit.get("percent_precise").or_else(|| limit.get("percent")).and_then(Value::as_f64);
        let Some(used) = used else {
            continue;
        };
        windows.push(Window { label, minutes, used, resets_at: limit.get("resets_at").map_or(0, time), detail: None });
    }
    // An answer of before `limits`: the two windows by their own names.
    if windows.is_empty() {
        for (key, minutes) in CLAUDE_WINDOWS {
            if let Some(used) = answer.pointer(&format!("/{key}/utilization")).and_then(Value::as_f64) {
                let resets_at = answer.pointer(&format!("/{key}/resets_at")).map_or(0, time);
                windows.push(Window { label: None, minutes, used, resets_at, detail: None });
            }
        }
    }
    for key in ["five_hour", "seven_day"] {
        if let Some(reason) = answer.pointer(&format!("/{key}/locked_reason")).and_then(Value::as_str) {
            notes.push(format!("locked: {}", reason.replace('_', " ")));
        }
    }
    if let Some(extra) = answer.get("extra_usage").filter(|e| e.get("is_enabled").and_then(Value::as_bool) == Some(true)) {
        let places = extra.get("decimal_places").and_then(Value::as_u64).unwrap_or(2) as u32;
        let used = extra.get("used_credits").and_then(Value::as_f64).unwrap_or(0.0);
        let limit = extra.get("monthly_limit").and_then(Value::as_f64);
        let sign = if extra.get("currency").and_then(Value::as_str) == Some("USD") { "$" } else { "" };
        let detail = match limit {
            Some(limit) => format!("{sign}{} of {sign}{}", money(used, places), money(limit, places)),
            None => format!("{sign}{} used", money(used, places)),
        };
        let percent = extra.get("utilization").and_then(Value::as_f64).unwrap_or(0.0);
        windows.push(Window { label: Some("credits".to_string()), minutes: 0, used: percent, resets_at: 0, detail: Some(detail) });
        if extra.get("spend_limit_reached").and_then(Value::as_bool) == Some(true) {
            notes.push("credit limit reached".to_string());
        }
    }
    (!windows.is_empty()).then_some(Usage { windows, as_of: now, notes, info: Vec::new() })
}

/// Sends one request with curl and reads the JSON of the answer. curl
/// reads `config` from its standard input, so a token in it is in no
/// argument list.
fn fetch(config: &str) -> Result<Value> {
    let mut child = Command::new("curl")
        .args(["--silent", "--show-error", "--fail", "--max-time", "10", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot run curl")?;
    child.stdin.take().context("curl has no input")?.write_all(config.as_bytes())?;
    let out = child.wait_with_output()?;
    serde_json::from_slice(&out.stdout).context("the answer is not JSON")
}

/// Asks Anthropic for Claude's limits.
fn ask_claude() -> Result<Usage> {
    let now = Utc::now();
    let token = claude_token(now).context("no Claude Code sign-in that is still good")?;
    let config = format!(
        "url = \"{}\"\nheader = \"Authorization: Bearer {token}\"\nheader = \"anthropic-beta: oauth-2025-04-20\"\n",
        // TREX_CLAUDE_USAGE_URL: another server, for tests.
        std::env::var("TREX_CLAUDE_USAGE_URL").unwrap_or_else(|_| "https://api.anthropic.com/api/oauth/usage".to_string()),
    );
    from_claude_answer(&fetch(&config)?, now).context("Anthropic's answer has no limits")
}

/// The limits in OpenAI's answer: the windows of the plan, what stops the
/// work or costs more, and the limit resets that are there to use.
fn from_codex_answer(answer: &Value, now: DateTime<Utc>) -> Option<Usage> {
    let window = |limit: &Value, key: &str, label: Option<&str>| {
        let w = limit.get(key)?;
        Some(Window {
            label: label.map(str::to_string),
            minutes: w.get("limit_window_seconds")?.as_i64()? / 60,
            used: w.get("used_percent")?.as_f64()?,
            resets_at: w.get("reset_at")?.as_i64()?,
            detail: None,
        })
    };
    let mut windows = Vec::new();
    // The plan's own limit, and the one of code reviews when it has one.
    for (key, label) in [("rate_limit", None), ("code_review_rate_limit", Some("review"))] {
        let Some(limit) = answer.get(key) else {
            continue;
        };
        let mut both: Vec<Window> =
            ["primary_window", "secondary_window"].iter().filter_map(|w| window(limit, w, label)).collect();
        both.sort_by_key(|w| w.minutes);
        // Two windows of one label are told apart by their length.
        if both.len() > 1 {
            for w in &mut both {
                if let Some(label) = w.label.take() {
                    w.label = Some(format!("{label} {}", Window { label: None, ..w.clone() }.name()));
                }
            }
        }
        windows.extend(both);
    }
    let mut notes = Vec::new();
    let yes = |path: &str| answer.pointer(path).and_then(Value::as_bool) == Some(true);
    match answer.get("rate_limit_reached_type").and_then(Value::as_str) {
        Some(kind) => notes.push(format!("limit reached: {}", kind.replace('_', " "))),
        None if yes("/rate_limit/limit_reached") => notes.push("limit reached".to_string()),
        None => {}
    }
    if yes("/spend_control/reached") {
        notes.push("spend limit reached".to_string());
    }
    if yes("/credits/overage_limit_reached") {
        notes.push("credit limit reached".to_string());
    }
    let mut info = Vec::new();
    if yes("/credits/has_credits") {
        let balance = answer.pointer("/credits/balance").filter(|b| !b.is_null());
        let balance = balance.map(|b| b.as_str().map(str::to_string).unwrap_or_else(|| b.to_string()));
        info.push(match balance {
            Some(balance) => format!("credits {balance}"),
            None => "credits in use".to_string(),
        });
    }
    // A limit reset empties the windows when you use it.
    if let Some(resets) = answer.pointer("/rate_limit_reset_credits/available_count").and_then(Value::as_u64) {
        let usable = answer.pointer("/rate_limit_reset_credits/applicable_available_count").and_then(Value::as_u64);
        info.push(match usable {
            Some(usable) if usable != resets => format!("resets  {resets} to use, {usable} now"),
            _ => format!("resets  {resets} to use"),
        });
    }
    (!windows.is_empty() || !info.is_empty()).then_some(Usage { windows, as_of: now, notes, info })
}

/// Asks OpenAI for Codex's limits, with Codex's own sign-in, from the file
/// where Codex keeps it. trex does not renew the token; Codex does.
fn ask_codex() -> Result<Usage> {
    let text = std::fs::read_to_string(codex_home().context("no home folder")?.join("auth.json"))?;
    let sign_in: Value = serde_json::from_str(&text).context("cannot read Codex's sign-in")?;
    let token = sign_in.pointer("/tokens/access_token").and_then(Value::as_str).context("no Codex sign-in")?;
    let mut config = format!(
        "url = \"{}\"\nheader = \"Authorization: Bearer {token}\"\n",
        // TREX_CODEX_USAGE_URL: another server, for tests.
        std::env::var("TREX_CODEX_USAGE_URL").unwrap_or_else(|_| "https://chatgpt.com/backend-api/wham/usage".to_string()),
    );
    if let Some(account) = sign_in.pointer("/tokens/account_id").and_then(Value::as_str) {
        config.push_str(&format!("header = \"chatgpt-account-id: {account}\"\n"));
    }
    from_codex_answer(&fetch(&config)?, Utc::now()).context("OpenAI's answer has no limits")
}

static ASKING_CLAUDE: AtomicBool = AtomicBool::new(false);
static ASKING_CODEX: AtomicBool = AtomicBool::new(false);

/// The last answer that `ask` got, from the file `name` in the state
/// folder. When that is old, `ask` is called again, away from the screen.
/// The file's own time counts, so that a failure is not asked again at
/// once, and so that two panels do not both ask.
fn asked(name: &str, asking: &'static AtomicBool, ask: fn() -> Result<Usage>) -> Option<Usage> {
    let path = store::state_dir().ok()?.join("usage").join(name);
    let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if !age.is_some_and(|age| age.as_secs() < ASK_EVERY as u64) && !asking.swap(true, Ordering::SeqCst) {
        let path = path.clone();
        std::thread::spawn(move || {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            // After a failure: the old answer, or none, with a new time.
            let text = match ask().ok().and_then(|usage| serde_json::to_string(&usage).ok()) {
                Some(text) => text,
                None => std::fs::read_to_string(&path).unwrap_or_default(),
            };
            let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
            asking.store(false, Ordering::SeqCst);
        });
    }
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// What a server answered and what the agent said on this machine, as
/// one. The answer has more limits. The agent says its main windows
/// alone, but more often, so its newer numbers take the place of the
/// answer's.
fn merge(asked: Option<Usage>, given: Option<Usage>) -> Option<Usage> {
    let (mut asked, given) = match (asked, given) {
        (Some(asked), Some(given)) => (asked, given),
        (asked, given) => return asked.or(given),
    };
    if given.as_of > asked.as_of {
        for new in given.windows.into_iter().filter(|w| w.resets_at != 0) {
            match asked.windows.iter_mut().find(|w| w.label == new.label && w.minutes == new.minutes) {
                Some(old) => *old = new,
                None => asked.windows.push(new),
            }
        }
        asked.as_of = given.as_of;
    }
    Some(asked)
}

pub fn claude() -> Option<Usage> {
    let ask = crate::config::Config::load().is_ok_and(|config| config.usage.ask_claude);
    let answer = if ask { asked("claude-asked.json", &ASKING_CLAUDE, ask_claude) } else { None };
    merge(answer, kept().map(|kept| kept.usage()))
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
            detail: None,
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
    (!windows.is_empty()).then_some(Usage { windows, as_of, notes, info: Vec::new() })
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

fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(store::home().ok()?.join(".codex")),
    }
}

pub fn codex() -> Option<Usage> {
    let ask = crate::config::Config::load().is_ok_and(|config| config.usage.ask_codex);
    let answer = if ask { asked("codex-asked.json", &ASKING_CODEX, ask_codex) } else { None };
    merge(answer, codex_in(&codex_home()?.join("sessions")))
}

/// `950`, `24k`, `1.9M`: a count of tokens, short.
fn count(tokens: u64) -> String {
    match tokens {
        0..=999 => tokens.to_string(),
        1_000..=99_999 => format!("{:.1}k", tokens as f64 / 1e3).replace(".0k", "k"),
        100_000..=999_999 => format!("{}k", tokens / 1000),
        _ => format!("{:.1}M", tokens as f64 / 1e6),
    }
}

/// Every `.jsonl` file under `dir` that was written since `since`.
fn session_files(dir: &Path, since: std::time::SystemTime, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            session_files(&path, since, found);
        } else if path.extension().is_some_and(|e| e == "jsonl") && meta.modified().is_ok_and(|m| m >= since) {
            found.push(path);
        }
    }
}

/// The tokens that Pi's agents used in the last day and the last week, from
/// the files of Pi's sessions. Pi's providers give no windows of a plan,
/// so the tokens are what there is. An answer that a forked session copied
/// counts once.
fn pi_in(sessions: &Path, now: DateTime<Utc>) -> Option<Usage> {
    if !sessions.is_dir() {
        return None;
    }
    let week = now.timestamp_millis() - 7 * 86_400_000;
    let day = now.timestamp_millis() - 86_400_000;
    let mut files = Vec::new();
    session_files(sessions, std::time::UNIX_EPOCH + std::time::Duration::from_millis(week.max(0) as u64), &mut files);
    let mut seen = std::collections::HashSet::new();
    let (mut in_day, mut in_week, mut last) = (0u64, 0u64, 0i64);
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in text.lines().filter(|l| l.contains("\"usage\"")) {
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let message = &entry["message"];
            if entry["type"] != "message" || message["role"] != "assistant" {
                continue;
            }
            let at = message["timestamp"].as_i64().or_else(|| {
                DateTime::parse_from_rfc3339(entry["timestamp"].as_str()?).ok().map(|t| t.timestamp_millis())
            });
            let (Some(at), Some(tokens)) = (at, message.pointer("/usage/totalTokens").and_then(Value::as_u64)) else {
                continue;
            };
            if at < week || at > now.timestamp_millis() || !seen.insert((entry["id"].as_str().unwrap_or("").to_string(), at, tokens)) {
                continue;
            }
            in_week += tokens;
            if at >= day {
                in_day += tokens;
            }
            last = last.max(at);
        }
    }
    let as_of = DateTime::from_timestamp_millis(last).filter(|_| last > 0).unwrap_or(now);
    // Each starts as a window's line does, with what the time is.
    let info = vec![format!("24h     {} tokens", count(in_day)), format!("week    {} tokens", count(in_week))];
    Some(Usage { windows: Vec::new(), as_of, notes: Vec::new(), info })
}

pub fn pi() -> Option<Usage> {
    pi_in(&store::home().ok()?.join(".pi/agent/sessions"), Utc::now())
}

/// Each agent by its name, with what it last said of its limits.
pub fn all() -> Vec<(&'static str, Option<Usage>)> {
    vec![("claude", claude()), ("codex", codex()), ("pi", pi())]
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
        let window = |used: f64, left_minutes: i64| Window { label: None, detail: None, minutes: 300, used, resets_at: now.timestamp() + left_minutes * 60 };
        // Half used with four of five hours left: the rest lasts one hour.
        assert_eq!(window(50.0, 240).wall_in(now), Some(3600));
        // Half used with one hour left: there is room.
        assert_eq!(window(50.0, 60).wall_in(now), None);
        // Ten minutes in is too early to say.
        assert_eq!(window(20.0, 290).wall_in(now), None);
        assert_eq!(window(100.0, 60).wall_in(now), Some(0));
        assert!(window(90.0, -1).is_over(now));
        assert_eq!(window(90.0, -1).wall_in(now), None);
        assert_eq!(Window { label: None, detail: None, minutes: 4320, used: 0.0, resets_at: 0 }.name(), "3d");
    }

    #[test]
    fn reads_what_anthropic_answers() {
        let now = at("2026-12-18T12:00:00Z");
        let answer = json!({
            "five_hour": { "utilization": 7.0, "resets_at": "2026-12-19T01:40:00+00:00", "locked_reason": null },
            "seven_day": { "utilization": 38.0, "resets_at": "2026-12-24T02:00:00+00:00", "locked_reason": "weekly_limit" },
            "extra_usage": { "is_enabled": true, "monthly_limit": 2000, "used_credits": 765.0, "utilization": 38.25,
                "currency": "USD", "decimal_places": 2, "spend_limit_reached": true },
            "limits": [
                { "kind": "session", "percent": 7, "percent_precise": 6.5, "resets_at": "2026-12-19T01:40:00+00:00", "scope": null },
                { "kind": "weekly_all", "percent": 38, "resets_at": "2026-12-24T02:00:00+00:00", "scope": null },
                { "kind": "weekly_scoped", "percent": 75, "percent_precise": 74.3, "resets_at": "2026-12-24T02:00:00+00:00",
                  "scope": { "model": { "id": null, "display_name": "Fable" }, "surface": null }, "scope_key": "fable" }
            ]
        });
        let usage = from_claude_answer(&answer, now).unwrap();
        let shown: Vec<_> = usage.windows.iter().map(|w| (w.name(), w.used, w.minutes, w.detail.clone())).collect();
        assert_eq!(
            shown,
            [
                ("5h".into(), 6.5, 300, None),
                ("week".into(), 38.0, 10080, None),
                ("fable".into(), 74.3, 10080, None),
                ("credits".into(), 38.25, 0, Some("$7.65 of $20.00".into())),
            ]
        );
        assert_eq!(usage.windows[0].resets_at, at("2026-12-19T01:40:00Z").timestamp());
        assert_eq!(usage.notes, ["locked: weekly limit", "credit limit reached"]);
        // Credits have no time to be over at.
        assert!(!usage.windows[3].is_over(now));
        // An answer with no `limits`: the two windows by their names.
        let old = json!({ "five_hour": { "utilization": 7.0, "resets_at": "2026-12-19T01:40:00+00:00" } });
        assert_eq!(from_claude_answer(&old, now).unwrap().windows[0].name(), "5h");
        assert_eq!(from_claude_answer(&json!({}), now), None);
    }

    #[test]
    fn a_newer_status_line_takes_the_place_of_the_answers_windows() {
        let window = |label: Option<&str>, minutes, used| Window { label: label.map(str::to_string), minutes, used, resets_at: 9, detail: None };
        let asked = Usage {
            windows: vec![window(None, 300, 7.0), window(None, 10080, 38.0), window(Some("fable"), 10080, 75.0)],
            as_of: at("2026-12-18T12:00:00Z"),
            notes: vec![],
            info: vec![],
        };
        let given = |time: &str| Usage {
            // The five hours were not given: that window has no time.
            windows: vec![Window { resets_at: 0, ..window(None, 300, 0.0) }, window(None, 10080, 40.0)],
            as_of: at(time),
            notes: vec![],
            info: vec![],
        };
        let merged = merge(Some(asked.clone()), Some(given("2026-12-18T12:03:00Z"))).unwrap();
        assert_eq!(merged.windows.iter().map(|w| w.used).collect::<Vec<_>>(), [7.0, 40.0, 75.0]);
        assert_eq!(merged.as_of, at("2026-12-18T12:03:00Z"));
        // An older status line changes nothing.
        assert_eq!(merge(Some(asked.clone()), Some(given("2026-12-18T11:00:00Z"))), Some(asked.clone()));
        assert_eq!(merge(None, Some(given("2026-12-18T11:00:00Z"))).unwrap().windows.len(), 2);
        assert_eq!(merge(Some(asked.clone()), None), Some(asked));
    }

    #[test]
    fn counts_the_tokens_of_pi() {
        let now = at("2026-12-18T12:00:00Z");
        let dir = std::env::temp_dir().join(format!("trex-pi-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("project")).unwrap();
        let line = |id: &str, time: &str, tokens: u64| {
            let ms = at(time).timestamp_millis();
            format!(r#"{{"type":"message","id":"{id}","timestamp":"{time}","message":{{"role":"assistant","provider":"ctm-pi","usage":{{"totalTokens":{tokens}}},"timestamp":{ms}}}}}"#)
        };
        let lines = [
            line("a", "2026-12-18T11:00:00Z", 1500),
            line("b", "2026-12-15T11:00:00Z", 250_000),
            // More than a week old, and not counted.
            line("c", "2026-12-01T11:00:00Z", 9_000_000),
            r#"{"type":"message","id":"d","message":{"role":"user","usage":{"totalTokens":5}}}"#.to_string(),
        ];
        std::fs::write(dir.join("project/one.jsonl"), lines.join("\n")).unwrap();
        // A fork has the first answer again.
        std::fs::write(dir.join("project/fork.jsonl"), line("a", "2026-12-18T11:00:00Z", 1500)).unwrap();
        let usage = pi_in(&dir, now).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(usage.info, ["24h     1.5k tokens", "week    251k tokens"]);
        assert_eq!(usage.as_of, at("2026-12-18T11:00:00Z"));
        assert!(usage.windows.is_empty());
        assert_eq!(pi_in(Path::new("/nonexistent/pi"), now), None);
        assert_eq!([count(950), count(24_000), count(1_900_000)], ["950", "24k", "1.9M"]);
    }

    #[test]
    fn reads_what_openai_answers() {
        let now = at("2026-12-18T12:00:00Z");
        let answer = json!({
            "plan_type": "pro",
            "rate_limit": { "allowed": true, "limit_reached": false,
                "primary_window": { "used_percent": 16, "limit_window_seconds": 604800, "reset_at": 1797970099 },
                "secondary_window": { "used_percent": 3, "limit_window_seconds": 18000, "reset_at": 1797700000 } },
            "code_review_rate_limit": { "primary_window": { "used_percent": 5, "limit_window_seconds": 604800, "reset_at": 1797970099 }, "secondary_window": null },
            "credits": { "has_credits": true, "overage_limit_reached": true, "balance": "12.50" },
            "spend_control": { "reached": false },
            "rate_limit_reached_type": null,
            "rate_limit_reset_credits": { "available_count": 2, "applicable_available_count": 0 }
        });
        let usage = from_codex_answer(&answer, now).unwrap();
        let shown: Vec<_> = usage.windows.iter().map(|w| (w.name(), w.used)).collect();
        assert_eq!(shown, [("5h".into(), 3.0), ("week".into(), 16.0), ("review".into(), 5.0)]);
        assert_eq!(usage.notes, ["credit limit reached"]);
        assert_eq!(usage.info, ["credits 12.50", "resets  2 to use, 0 now"]);
        let plain = json!({ "rate_limit": { "limit_reached": true, "primary_window": null }, "rate_limit_reset_credits": { "available_count": 1, "applicable_available_count": 1 } });
        let usage = from_codex_answer(&plain, now).unwrap();
        assert_eq!((usage.notes, usage.info), (vec!["limit reached".to_string()], vec!["resets  1 to use".to_string()]));
        assert_eq!(from_codex_answer(&json!({}), now), None);
    }
}
