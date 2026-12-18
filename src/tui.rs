//! `trex list --watch`: the thread list, live, with keys. The threads that
//! need you are on top and open. The working and the settled ones are
//! below, each folded to one line until you open it.
//!
//! The list runs in a terminal on the threads' machine, and the app in
//! front of it can be on another one. So a jump to a session, and the
//! new-thread questions, go to the app that owns this terminal.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use anyhow::{bail, Context, Result};

use crate::rex;
use crate::routine;
use crate::store::{self, State, Thread};

const HINTS: &str = "j/k move  h/l fold  enter open  s settle/reopen  x delete  n new";

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// The terminal's columns and rows.
fn size() -> (usize, usize) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
    if ok && ws.ws_col > 0 && ws.ws_row > 0 {
        (ws.ws_col as usize, ws.ws_row as usize)
    } else {
        (80, 24)
    }
}

/// `text` in at most `width` characters; a cut text ends in an ellipsis.
fn fit(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// How long ago `then` was, such as `4m`. Empty when `then` is no time.
fn age(then: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(then) = chrono::DateTime::parse_from_rfc3339(then) else {
        return String::new();
    };
    let secs = (now - then.with_timezone(&chrono::Utc)).num_seconds().max(0);
    match secs {
        0..=59 => "now".to_string(),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

/// A line the cursor can be on.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    Section(State),
    /// A thread, by its ID.
    Thread(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Char(char),
}

/// The keys in what the terminal sent.
fn keys(bytes: &[u8]) -> Vec<Key> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let arrow = (bytes[i] == 0x1b && i + 2 < bytes.len() && matches!(bytes[i + 1], b'[' | b'O')).then(|| bytes[i + 2]);
        let key = match (bytes[i], arrow) {
            (_, Some(b'A')) => Some(Key::Up),
            (_, Some(b'B')) => Some(Key::Down),
            (_, Some(b'C')) => Some(Key::Right),
            (_, Some(b'D')) => Some(Key::Left),
            // ctrl+p and ctrl+n.
            (0x10, _) => Some(Key::Up),
            (0x0e, _) => Some(Key::Down),
            (b'\r' | b'\n', _) => Some(Key::Enter),
            (b' '..=b'~', _) => Some(Key::Char(bytes[i] as char)),
            _ => None,
        };
        found.extend(key);
        i += if arrow.is_some() { 3 } else { 1 };
    }
    found
}

/// What a key asked for, done away from the screen: each takes a while.
#[derive(Debug, Clone, PartialEq)]
enum Job {
    Open(String),
    /// Settle an open thread; reopen a settled one.
    Toggle(String),
    Delete { id: String, force: bool },
    New,
}

enum Outcome {
    Done(String),
    Failed(String),
    /// A delete that would lose work, and what it would lose.
    Risk { id: String, risk: String },
}

/// The list and where you are in it.
struct View {
    threads: Vec<Thread>,
    /// The sections, in order.
    states: Vec<State>,
    /// The sections that show their threads.
    unfolded: Vec<State>,
    cursor: Row,
    /// The first row on the screen.
    top: usize,
    message: String,
    /// A delete that waits for `y`.
    confirm: Option<Job>,
}

impl View {
    fn new(states: &[State]) -> View {
        let states = if states.is_empty() { vec![State::Attn, State::Working, State::Settled] } else { states.to_vec() };
        View {
            threads: Vec::new(),
            unfolded: vec![states[0]],
            cursor: Row::Section(states[0]),
            states,
            top: 0,
            message: String::new(),
            confirm: None,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for &state in &self.states {
            rows.push(Row::Section(state));
            if self.unfolded.contains(&state) {
                rows.extend(self.threads.iter().filter(|t| t.state == state).map(|t| Row::Thread(t.id())));
            }
        }
        rows
    }

    fn thread(&self, id: &str) -> Option<&Thread> {
        self.threads.iter().find(|t| t.id() == id)
    }

    /// Takes a new list. The cursor stays on its thread, wherever that
    /// went. A thread that changed state is followed into its section.
    fn set_threads(&mut self, mut threads: Vec<Thread>) {
        threads.retain(|t| self.states.contains(&t.state));
        let first = self.threads.is_empty();
        self.threads = threads;
        if let Row::Thread(id) = &self.cursor {
            match self.thread(id).map(|t| t.state) {
                Some(state) if !self.unfolded.contains(&state) => self.cursor = Row::Section(state),
                Some(_) => {}
                None => self.cursor = Row::Section(self.states[0]),
            }
        }
        // At the start, the cursor is on the first thread that needs you.
        if first {
            if let Some(Row::Thread(id)) = self.rows().get(1) {
                self.cursor = Row::Thread(id.clone());
            }
        }
    }

    fn at(&self) -> usize {
        self.rows().iter().position(|r| *r == self.cursor).unwrap_or(0)
    }

    fn step(&mut self, by: isize) {
        let rows = self.rows();
        let to = (self.at() as isize + by).clamp(0, rows.len() as isize - 1);
        self.cursor = rows[to as usize].clone();
    }

    /// The section the cursor is in.
    fn section(&self) -> State {
        match &self.cursor {
            Row::Section(state) => *state,
            Row::Thread(id) => self.thread(id).map(|t| t.state).unwrap_or(self.states[0]),
        }
    }

    fn fold(&mut self, state: State, folded: bool) {
        self.unfolded.retain(|s| *s != state);
        if folded {
            self.cursor = Row::Section(state);
        } else {
            self.unfolded.push(state);
        }
    }

    /// Takes a key. Returns what there is to do away from the screen.
    fn press(&mut self, key: Key) -> Option<Job> {
        self.message.clear();
        if let Some(job) = self.confirm.take() {
            return (key == Key::Char('y')).then_some(job);
        }
        let on = match &self.cursor {
            Row::Thread(id) => Some(id.clone()),
            Row::Section(_) => None,
        };
        match (key, on) {
            (Key::Down | Key::Char('j'), _) => self.step(1),
            (Key::Up | Key::Char('k'), _) => self.step(-1),
            (Key::Char('g'), _) => self.step(isize::MIN / 2),
            (Key::Char('G'), _) => self.step(isize::MAX / 2),
            (Key::Left | Key::Char('h'), _) => self.fold(self.section(), true),
            (Key::Right | Key::Char('l'), _) => self.fold(self.section(), false),
            (Key::Enter, None) => {
                let state = self.section();
                self.fold(state, self.unfolded.contains(&state));
            }
            (Key::Enter, Some(id)) => return Some(Job::Open(id)),
            (Key::Char('s'), Some(id)) => return Some(Job::Toggle(id)),
            (Key::Char('x'), Some(id)) => {
                self.message = format!("Delete {id}: its worktree, branch, and record? y deletes, any other key keeps it");
                self.confirm = Some(Job::Delete { id, force: false });
            }
            (Key::Char('n'), _) => return Some(Job::New),
            (Key::Char('s' | 'x'), None) => self.message = "Move to a thread first".to_string(),
            _ => {}
        }
        None
    }

    /// The screen: `height` lines or fewer, none wider than `width`.
    fn frame(&mut self, host: &str, width: usize, height: usize, now: chrono::DateTime<chrono::Utc>) -> Vec<String> {
        let count = |state: State| self.threads.iter().filter(|t| t.state == state).count();
        let rows = self.rows();
        let at = self.at();
        // The head and a gap above the rows; a gap and the foot below.
        let room = height.saturating_sub(4).max(1);
        if at < self.top {
            self.top = at;
        } else if at >= self.top + room {
            self.top = at + 1 - room;
        }
        self.top = self.top.min(rows.len().saturating_sub(room));
        let id_width = self.threads.iter().map(|t| t.id().chars().count()).max().unwrap_or(0).min(width / 2);
        let mut lines = vec![format!("\x1b[1m{}\x1b[0m", fit(host, width)), String::new()];
        for (i, row) in rows.iter().enumerate().skip(self.top).take(room) {
            let (style, text) = match row {
                Row::Section(state) => {
                    let mark = if self.unfolded.contains(state) { '▾' } else { '▸' };
                    ("\x1b[1m", format!("{mark} {} ({})", state.as_str(), count(*state)))
                }
                Row::Thread(id) => {
                    let Some(t) = self.thread(id) else { continue };
                    let style = match t.state {
                        State::Attn => "\x1b[33m",
                        State::Working => "\x1b[32m",
                        State::Settled => "\x1b[2m",
                    };
                    let mut text = format!("  {:<id_width$}  {:>3}  {}", fit(id, id_width), age(&t.updated_at, now), t.title);
                    if let Some(issue) = &t.issue {
                        text.push_str(&format!("  {}", issue.id));
                    }
                    if let Some(pr) = &t.pr {
                        text.push_str(&format!("  #{} {}", pr.number, pr.state.to_lowercase()));
                    }
                    // Why the thread needs you: a permission, done, an error.
                    if let Some(status) = t.agent_status.as_ref().filter(|_| t.state == State::Attn) {
                        text.push_str(&format!("  ({}", status.state));
                        if let Some(kind) = &status.kind {
                            text.push_str(&format!(": {kind}"));
                        }
                        text.push(')');
                    }
                    (style, text)
                }
            };
            let text = fit(&text, width);
            // The cursor's line is in reverse, across the whole width.
            lines.push(if i == at { format!("{style}\x1b[7m{text:<width$}\x1b[0m") } else { format!("{style}{text}\x1b[0m") });
        }
        if height >= 4 {
            lines.push(String::new());
            let foot = if self.message.is_empty() { format!("\x1b[2m{}\x1b[0m", fit(HINTS, width)) } else { fit(&self.message, width) };
            lines.push(foot);
        }
        lines.truncate(height);
        lines
    }
}

/// Runs trex itself with `args`, and returns what it printed. Its own
/// words for a failure are the error.
fn trex(args: &[&str]) -> Result<String> {
    let exe = std::env::current_exe().context("cannot find the trex program")?;
    let out = Command::new(exe).args(args).output().context("cannot run trex")?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        bail!("{}", said.trim().trim_start_matches("trex: "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// The app in front of this terminal.
fn app() -> Result<String> {
    let block = std::env::var("REX_BLOCK").context("this is not a Rex terminal")?;
    rex::block_owner(&block)?.context("no Rex app owns this terminal")
}

fn work(job: &Job) -> Result<String> {
    match job {
        Job::Open(id) => {
            let thread = store::find(Some(id))?;
            let live = thread.rex_session.clone().filter(|s| thread.state != State::Settled && rex::session_exists(s).unwrap_or(false));
            let session = match live {
                Some(session) => session,
                // The last line `reopen` prints: ID, workspace, session.
                None => trex(&["reopen", id])?
                    .lines()
                    .last()
                    .and_then(|line| line.split('\t').nth(2))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .with_context(|| format!("trex did not name the session of {id}"))?,
            };
            rex::client_do(&app()?, "session.select", &[format!("session_id={session}")])?;
            Ok(format!("opened {id}"))
        }
        Job::Toggle(id) => {
            if store::find(Some(id))?.state == State::Settled {
                trex(&["reopen", id])?;
                Ok(format!("reopened {id}"))
            } else {
                trex(&["settle", id])?;
                Ok(format!("settled {id}"))
            }
        }
        Job::Delete { id, force } => {
            let thread = store::find(Some(id))?;
            let force = force.then_some("--force");
            match thread.rex_session.as_deref().filter(|_| thread.state != State::Settled) {
                // Settles first. What would be lost is looked for before
                // that, so that a refusal leaves the thread open.
                Some(session) => {
                    let args = ["clean", "--session", session].into_iter().chain(force).collect::<Vec<_>>();
                    trex(&args)?;
                }
                None => {
                    if thread.state != State::Settled {
                        trex(&["settle", id])?;
                    }
                    let args = ["clean", id.as_str()].into_iter().chain(force).collect::<Vec<_>>();
                    trex(&args)?;
                }
            }
            Ok(format!("deleted {id}"))
        }
        // The questions go to the app, and so does the jump to the thread.
        Job::New => rex::client_do(&app()?, "trex_new", &[]).map(|_| String::new()),
    }
}

fn outcome(job: &Job) -> Outcome {
    match (work(job), job) {
        (Ok(said), _) => Outcome::Done(said),
        (Err(err), Job::Delete { id, force: false }) if err.to_string().contains("pass --force") => {
            let said = err.to_string();
            let risk = said.split("; pass --force").next().unwrap_or(&said).to_string();
            Outcome::Risk { id: id.clone(), risk }
        }
        (Err(err), _) => Outcome::Failed(format!("{err:#}")),
    }
}

/// The terminal as it was, put back when this is dropped.
struct Raw(Option<libc::termios>);

impl Raw {
    /// Keys come one at a time and are not shown. Ctrl-C still stops.
    fn on() -> Raw {
        let mut term: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut term) } != 0 {
            return Raw(None);
        }
        let was = term;
        term.c_lflag &= !(libc::ICANON | libc::ECHO);
        term.c_iflag &= !(libc::IXON | libc::ICRNL);
        term.c_cc[libc::VMIN] = 0;
        term.c_cc[libc::VTIME] = 0;
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &term) };
        Raw(Some(was))
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        if let Some(was) = &self.0 {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, was) };
        }
        // The cursor again, and the screen that was there.
        print!("\x1b[?25h\x1b[?1049l");
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
}

/// What was typed in the next `ms` milliseconds, or sooner. Nothing when
/// nothing was, and when there is no keyboard.
fn read_keys(keyboard: bool, ms: i32) -> Vec<Key> {
    if !keyboard {
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
        return Vec::new();
    }
    let mut fd = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
    if unsafe { libc::poll(&mut fd, 1, ms) } <= 0 {
        return Vec::new();
    }
    let mut buf = [0u8; 64];
    let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
    if n <= 0 {
        return Vec::new();
    }
    keys(&buf[..n as usize])
}

/// Runs until the terminal closes or Ctrl-C.
pub fn run(states: &[State]) -> Result<()> {
    use std::io::Write;
    unsafe {
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, stop as *const () as libc::sighandler_t);
    }
    let host = routine::host_name();
    let mut out = std::io::stdout();
    let raw = Raw::on();
    let keyboard = raw.0.is_some();
    // The other screen, with no cursor.
    write!(out, "\x1b[?1049h\x1b[?25l")?;
    let mut view = View::new(states);
    let (done, results) = mpsc::channel::<Outcome>();
    let mut busy = 0;
    let mut last = String::new();
    let mut tick = 0;
    while !STOP.load(Ordering::SeqCst) {
        let mut reload = tick % 5 == 0;
        tick += 1;
        for result in results.try_iter() {
            busy -= 1;
            reload = true;
            match result {
                Outcome::Done(said) | Outcome::Failed(said) => view.message = said,
                Outcome::Risk { id, risk } => {
                    view.message = format!("{risk}. Delete anyway? y deletes, any other key keeps it");
                    view.confirm = Some(Job::Delete { id, force: true });
                }
            }
        }
        // A list that cannot be read now keeps the last one on the screen.
        if reload {
            if let Ok(threads) = store::all() {
                view.set_threads(threads);
            }
        }
        let (width, height) = size();
        let drawn = view.frame(&host, width, height, chrono::Utc::now()).join("\x1b[K\r\n");
        if drawn != last {
            write!(out, "\x1b[H{drawn}\x1b[K\x1b[J")?;
            out.flush()?;
            last = drawn;
        }
        for key in read_keys(keyboard, 200) {
            let Some(job) = view.press(key) else { continue };
            view.message = match &job {
                Job::Open(id) => format!("opening {id}…"),
                Job::Toggle(id) => format!("{id}…"),
                Job::Delete { id, .. } => format!("deleting {id}…"),
                Job::New => String::new(),
            };
            busy += 1;
            let done = done.clone();
            std::thread::spawn(move || {
                let _ = done.send(outcome(&job));
            });
        }
        // What a job changed shows as soon as it is done.
        if busy > 0 {
            tick = 0;
        }
    }
    drop(raw);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(state: State, slug: &str, updated_at: &str) -> Thread {
        serde_json::from_value(serde_json::json!({
            "project": "api", "slug": slug, "title": "Add a health check", "repo": null,
            "workspace": "/tmp/x", "branch": null, "agent": "claude", "agent_session": "s",
            "prompt": null, "state": state, "origin": "manual", "rex_session": null,
            "created_at": updated_at, "updated_at": updated_at,
        }))
        .unwrap()
    }

    fn at(text: &str) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&chrono::Utc)
    }

    fn view() -> View {
        let mut view = View::new(&[]);
        view.set_threads(vec![
            thread(State::Attn, "health", "2026-12-18T11:56:00Z"),
            thread(State::Attn, "login", "2026-12-18T11:50:00Z"),
            thread(State::Working, "busy", "2026-12-18T11:59:50Z"),
            thread(State::Settled, "old", "2026-12-15T12:00:00Z"),
        ]);
        view
    }

    /// The lines with no colour codes.
    fn plain(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                let mut text = String::new();
                let mut code = false;
                for c in line.chars() {
                    match (code, c) {
                        (false, '\x1b') => code = true,
                        (false, c) => text.push(c),
                        (true, 'm') => code = false,
                        (true, _) => {}
                    }
                }
                text.trim_end().to_string()
            })
            .collect()
    }

    #[test]
    fn age_is_short() {
        let now = at("2026-12-18T12:00:00Z");
        assert_eq!(age("2026-12-18T11:59:30Z", now), "now");
        assert_eq!(age("2026-12-18T11:56:00Z", now), "4m");
        assert_eq!(age("2026-12-18T09:00:00Z", now), "3h");
        assert_eq!(age("2026-12-15T12:00:00Z", now), "3d");
        assert_eq!(age("yesterday", now), "");
    }

    #[test]
    fn keys_are_read() {
        assert_eq!(keys(b"jk"), [Key::Char('j'), Key::Char('k')]);
        assert_eq!(keys(b"\x0e\x10\r"), [Key::Down, Key::Up, Key::Enter]);
        assert_eq!(keys(b"\x1b[A\x1b[Bx\x1bOC"), [Key::Up, Key::Down, Key::Char('x'), Key::Right]);
    }

    #[test]
    fn attn_is_open_and_the_rest_is_folded() {
        let mut view = view();
        let mut attn = view.threads[0].clone();
        attn.agent_status = Some(store::AgentStatus { state: "blocked".into(), kind: Some("permission".into()), msg: None });
        view.threads[0] = attn;
        let lines = plain(&view.frame("mini", 100, 24, at("2026-12-18T12:00:00Z")));
        assert_eq!(
            lines,
            [
                "mini",
                "",
                "▾ attn (2)",
                "  api/health   4m  Add a health check  (blocked: permission)",
                "  api/login   10m  Add a health check",
                "▸ working (1)",
                "▸ settled (1)",
                "",
                HINTS,
            ]
        );
        // The cursor starts on the first thread that needs you.
        assert_eq!(view.cursor, Row::Thread("api/health".into()));
    }

    #[test]
    fn the_cursor_moves_and_folds() {
        let mut view = view();
        view.press(Key::Char('j'));
        assert_eq!(view.cursor, Row::Thread("api/login".into()));
        view.press(Key::Down);
        assert_eq!(view.cursor, Row::Section(State::Working));
        // l opens the section, and j goes into it.
        view.press(Key::Char('l'));
        view.press(Key::Char('j'));
        assert_eq!(view.cursor, Row::Thread("api/busy".into()));
        // h folds it, with the cursor on its line.
        view.press(Key::Char('h'));
        assert_eq!(view.cursor, Row::Section(State::Working));
        assert_eq!(view.rows().len(), 5);
        // Enter on a section opens it too.
        view.press(Key::Char('j'));
        assert_eq!(view.press(Key::Enter), None);
        assert!(view.unfolded.contains(&State::Settled));
        view.press(Key::Char('G'));
        assert_eq!(view.cursor, Row::Thread("api/old".into()));
        view.press(Key::Char('g'));
        view.press(Key::Up);
        assert_eq!(view.cursor, Row::Section(State::Attn));
    }

    #[test]
    fn keys_on_a_thread_ask_for_work() {
        let mut view = view();
        assert_eq!(view.press(Key::Enter), Some(Job::Open("api/health".into())));
        assert_eq!(view.press(Key::Char('s')), Some(Job::Toggle("api/health".into())));
        assert_eq!(view.press(Key::Char('n')), Some(Job::New));
        // A delete waits for y, and any other key drops it.
        assert_eq!(view.press(Key::Char('x')), None);
        assert!(view.message.starts_with("Delete api/health"));
        assert_eq!(view.press(Key::Char('j')), None);
        assert_eq!(view.cursor, Row::Thread("api/health".into()));
        view.press(Key::Char('x'));
        assert_eq!(view.press(Key::Char('y')), Some(Job::Delete { id: "api/health".into(), force: false }));
        // On a section there is no thread to act on.
        view.press(Key::Char('k'));
        assert_eq!(view.press(Key::Char('s')), None);
    }

    #[test]
    fn the_cursor_follows_its_thread() {
        let mut view = view();
        // The thread settles: its section is folded, so the cursor is on it.
        let mut threads = view.threads.clone();
        threads[0].state = State::Settled;
        view.set_threads(threads.clone());
        assert_eq!(view.cursor, Row::Section(State::Settled));
        // The thread is deleted while the cursor is on it.
        view.press(Key::Char('l'));
        view.press(Key::Char('j'));
        let on = match &view.cursor {
            Row::Thread(id) => id.clone(),
            other => panic!("{other:?}"),
        };
        threads.retain(|t| t.id() != on);
        view.set_threads(threads);
        assert_eq!(view.cursor, Row::Section(State::Attn));
    }

    #[test]
    fn a_long_list_scrolls_and_fits() {
        let mut view = View::new(&[]);
        view.set_threads((0..30).map(|i| thread(State::Attn, &format!("t{i:02}"), "2026-12-18T11:56:00Z")).collect());
        view.press(Key::Char('G'));
        // Folded sections below, so the cursor is on the last of them.
        let lines = plain(&view.frame("mini", 20, 10, at("2026-12-18T12:00:00Z")));
        assert_eq!(lines.len(), 10);
        assert_eq!(lines[7], "▸ settled (0)");
        assert!(lines[2].starts_with("  api/t2"), "{}", lines[2]);
        assert!(lines.iter().all(|l| l.chars().count() <= 20));
        assert!(lines[2].ends_with('…'));
    }
}
