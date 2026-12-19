//! `trex tui`: the live panels, with keys. The threads panel has the
//! threads that need you on top and open; the working and the settled ones
//! are below, each folded to one line until you open it. The routines
//! panel lists the routines of this machine. The usage panel shows how
//! full each agent's plan limits are.
//!
//! The panels run in a terminal on the threads' machine, and the app in
//! front of it can be on another one. So a jump to a session, and the
//! new-thread questions, go to the app that owns this terminal.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, HighlightSpacing, List, ListState, Padding, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::config::{Config, Panel};
use crate::rex;
use crate::routine;
use crate::store::{self, State, Thread};
use crate::usage::Usage;
use crate::RoutineRow;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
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

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

fn state_color(state: State) -> Color {
    match state {
        State::Attn => Color::Magenta,
        State::Working => Color::Blue,
        State::Settled => Color::DarkGray,
    }
}

/// `left` and `right` on one line of `width` columns, `right` at the
/// end. `left` is cut, with an ellipsis, when the two do not fit; `right`
/// is left out when it alone does not.
fn spread(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let right_width: usize = right.iter().map(Span::width).sum();
    let right = if right_width + 8 > width { Vec::new() } else { right };
    let right_width: usize = right.iter().map(Span::width).sum();
    let room = width.saturating_sub(right_width + if right.is_empty() { 0 } else { 2 });
    let mut spans = Vec::new();
    let mut used = 0;
    for span in left {
        let w = span.width();
        if used + w <= room {
            used += w;
            spans.push(span);
            continue;
        }
        // The part that fits, and an ellipsis in the last column.
        let mut text = String::new();
        for c in span.content.chars() {
            let cw = c.width().unwrap_or(0);
            if used + cw + 1 > room {
                break;
            }
            used += cw;
            text.push(c);
        }
        if used < room {
            text.push('…');
            used += 1;
        }
        spans.push(Span::styled(text, span.style));
        break;
    }
    if !right.is_empty() {
        spans.push(Span::raw(" ".repeat(width - right_width - used)));
        spans.extend(right);
    }
    Line::from(spans)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Key {
    Up,
    Down,
    Left,
    Right,
    Top,
    Bottom,
    Enter,
    /// To the next panel, or with true, the one before.
    Tab(bool),
    Char(char),
    Esc,
    Backspace,
    Quit,
}

/// The key of an event. With `typing`, each letter is itself: a name is
/// being typed.
fn key(event: &Event, typing: bool) -> Option<Key> {
    let Event::Key(k) = event else { return None };
    if k.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    Some(match k.code {
        KeyCode::Char('c') if ctrl => Key::Quit,
        KeyCode::Esc => Key::Esc,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Char(c) if typing && !ctrl => Key::Char(c),
        KeyCode::Char('n') if ctrl => Key::Down,
        KeyCode::Char('p') if ctrl => Key::Up,
        KeyCode::Char(_) if ctrl => return None,
        KeyCode::Down | KeyCode::Char('j') => Key::Down,
        KeyCode::Up | KeyCode::Char('k') => Key::Up,
        KeyCode::Left | KeyCode::Char('h') => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Char('g') | KeyCode::Home => Key::Top,
        KeyCode::Char('G') | KeyCode::End => Key::Bottom,
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab => Key::Tab(false),
        KeyCode::BackTab => Key::Tab(true),
        KeyCode::Char(c) => Key::Char(c),
        _ => return None,
    })
}

/// What a key asked for, done away from the screen: each takes a while.
#[derive(Debug, Clone, PartialEq)]
enum Job {
    Open(String),
    /// Settle an open thread; reopen a settled one.
    Toggle(String),
    Delete { id: String, force: bool },
    New,
    /// Start a run of a routine now, and go to its thread.
    Run(String),
    /// Enable a disabled routine; disable an enabled one.
    Pause(String),
    Edit(String),
    DeleteRoutine(String),
    /// Make a routine's file and open it in the editor.
    NewRoutine(String),
    /// Open a URL on the machine of the app.
    Browse(String),
}

/// What a panel made of a key.
#[derive(Debug, PartialEq)]
enum Step {
    Stay,
    /// The cursor was at the panel's end: the next panel takes it.
    Leave(bool),
    Do(Job),
    /// A job that waits for `y`, and the question.
    Ask(String, Job),
    Say(String),
    /// Put a text on the clipboard.
    Copy(String),
}

enum Outcome {
    Done(String),
    Failed(String),
    /// A delete that would lose work, and what it would lose.
    Risk { id: String, risk: String },
}

/// A line of the threads panel.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    Section(State),
    /// A thread, by its ID.
    Thread(String),
}

/// The threads panel: the list, and where you are in it.
struct Threads {
    threads: Vec<Thread>,
    /// The sections, in order.
    states: Vec<State>,
    /// The sections that show their threads.
    unfolded: Vec<State>,
    cursor: Row,
    list: ListState,
    loaded: bool,
}

impl Threads {
    fn new(states: &[State]) -> Threads {
        let states = if states.is_empty() { vec![State::Attn, State::Working, State::Settled] } else { states.to_vec() };
        Threads {
            threads: Vec::new(),
            // The settled ones are folded until you ask for them.
            unfolded: if states.len() == 1 { states.clone() } else { states.iter().copied().filter(|s| *s != State::Settled).collect() },
            cursor: Row::Section(states[0]),
            states,
            list: ListState::default(),
            loaded: false,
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

    fn count(&self, state: State) -> usize {
        self.threads.iter().filter(|t| t.state == state).count()
    }

    /// Takes a new list. The cursor stays on its thread, wherever that
    /// went. A thread that changed state is followed into its section.
    fn set(&mut self, mut threads: Vec<Thread>) {
        threads.retain(|t| self.states.contains(&t.state));
        self.threads = threads;
        if let Row::Thread(id) = &self.cursor {
            match self.thread(id).map(|t| t.state) {
                Some(state) if !self.unfolded.contains(&state) => self.cursor = Row::Section(state),
                Some(_) => {}
                None => self.cursor = Row::Section(self.states[0]),
            }
        }
        // At the start, the cursor is on the first thread that needs you.
        if !self.loaded {
            self.loaded = true;
            if let Some(Row::Thread(id)) = self.rows().get(1) {
                self.cursor = Row::Thread(id.clone());
            }
        }
    }

    fn at(&self) -> usize {
        self.rows().iter().position(|r| *r == self.cursor).unwrap_or(0)
    }

    /// Moves the cursor. False when it was at that end already.
    fn step(&mut self, by: isize) -> bool {
        let rows = self.rows();
        let at = self.at();
        let to = (at as isize).saturating_add(by).clamp(0, rows.len() as isize - 1) as usize;
        self.cursor = rows[to].clone();
        to != at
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

    fn press(&mut self, key: Key) -> Step {
        let on = match &self.cursor {
            Row::Thread(id) => Some(id.clone()),
            Row::Section(_) => None,
        };
        match (key, on) {
            (Key::Down, _) if !self.step(1) => return Step::Leave(false),
            (Key::Up, _) if !self.step(-1) => return Step::Leave(true),
            (Key::Top, _) => drop(self.step(isize::MIN)),
            (Key::Bottom, _) => drop(self.step(isize::MAX)),
            (Key::Left, _) => self.fold(self.section(), true),
            (Key::Right | Key::Char('l'), _) => self.fold(self.section(), false),
            (Key::Enter, None) => {
                let state = self.section();
                self.fold(state, self.unfolded.contains(&state));
            }
            (Key::Enter, Some(id)) => return Step::Do(Job::Open(id)),
            (Key::Char('s'), Some(id)) => return Step::Do(Job::Toggle(id)),
            (Key::Char('x'), Some(id)) => {
                let ask = format!("Delete {id}: its worktree, branch, and record?");
                return Step::Ask(ask, Job::Delete { id, force: false });
            }
            (Key::Char('s' | 'x'), None) => return Step::Say("Move to a thread first".to_string()),
            _ => {}
        }
        Step::Stay
    }

    /// The second key of `po`, `pc`, `lo`, `lc`: the pull request or the
    /// Linear issue of the cursor's thread, opened or copied.
    fn link(&self, which: char, key: Key) -> Option<Step> {
        let Row::Thread(id) = &self.cursor else { return None };
        let thread = self.thread(id)?;
        let url = match which {
            'p' => thread.pr.as_ref().map(|pr| pr.url.clone()).ok_or("pull request"),
            _ => thread.issue.as_ref().map(|issue| issue.url.clone()).ok_or("Linear issue"),
        };
        Some(match (key, url) {
            (Key::Char('o' | 'c'), Err(what)) => Step::Say(format!("{id} has no {what}")),
            (Key::Char('o'), Ok(url)) => Step::Do(Job::Browse(url)),
            (Key::Char('c'), Ok(url)) => Step::Copy(url),
            _ => return None,
        })
    }

    fn lines(&self, width: usize, now: chrono::DateTime<chrono::Utc>) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        for row in self.rows() {
            match row {
                Row::Section(state) => {
                    let mark = if self.unfolded.contains(&state) { "▾ " } else { "▸ " };
                    let style = bold().fg(state_color(state));
                    lines.push(Line::from(vec![
                        Span::styled(mark, style),
                        Span::styled(state.as_str(), style),
                        Span::styled(format!("  {}", self.count(state)), dim()),
                    ]));
                }
                Row::Thread(id) => {
                    let Some(t) = self.thread(&id) else { continue };
                    let title = if t.title.trim().is_empty() { t.slug.clone() } else { t.title.trim().to_string() };
                    let (mark, style) = match t.state {
                        State::Attn => ("● ", bold()),
                        State::Working => ("◐ ", Style::new()),
                        State::Settled => ("○ ", dim()),
                    };
                    let mut left = vec![
                        Span::raw("  "),
                        Span::styled(mark, Style::new().fg(state_color(t.state))),
                        Span::styled(title, style),
                    ];
                    if let Some(issue) = &t.issue {
                        left.push(Span::styled(format!("  {}", issue.id), Style::new().fg(Color::Blue)));
                    }
                    if let Some(pr) = &t.pr {
                        let text = format!("  #{} {}", pr.number, pr.state.to_lowercase());
                        left.push(Span::styled(text, dim()));
                    }
                    // Why the thread needs you: a permission, done, an error.
                    if let Some(status) = t.agent_status.as_ref().filter(|_| t.state == State::Attn) {
                        let why = match &status.kind {
                            Some(kind) => format!("  {}: {kind}", status.state),
                            None => format!("  {}", status.state),
                        };
                        let color = if status.state == "error" { Color::Red } else { Color::Magenta };
                        left.push(Span::styled(why, Style::new().fg(color).add_modifier(Modifier::ITALIC)));
                    }
                    let right = vec![Span::styled(format!("{id}  {:>3}", age(&t.updated_at, now)), dim())];
                    lines.push(spread(left, right, width));
                }
            }
        }
        lines
    }
}

/// The routines panel.
#[derive(Default)]
struct Routines {
    rows: Vec<RoutineRow>,
    cursor: usize,
    list: ListState,
}

impl Routines {
    fn set(&mut self, rows: Vec<RoutineRow>) {
        // The cursor stays on its routine.
        let on = self.rows.get(self.cursor).map(|r| r.name.clone());
        self.rows = rows;
        if let Some(at) = on.and_then(|name| self.rows.iter().position(|r| r.name == name)) {
            self.cursor = at;
        }
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
    }

    fn press(&mut self, key: Key) -> Step {
        let last = self.rows.len().saturating_sub(1);
        let on = self.rows.get(self.cursor).map(|r| r.name.clone());
        match (key, on) {
            (Key::Down, _) if self.cursor >= last => return Step::Leave(false),
            (Key::Up, _) if self.cursor == 0 => return Step::Leave(true),
            (Key::Down, _) => self.cursor += 1,
            (Key::Up, _) => self.cursor -= 1,
            (Key::Top, _) => self.cursor = 0,
            (Key::Bottom, _) => self.cursor = last,
            (Key::Enter, Some(name)) => return Step::Do(Job::Run(name)),
            (Key::Char('s'), Some(name)) => return Step::Do(Job::Pause(name)),
            (Key::Char('e'), Some(name)) => return Step::Do(Job::Edit(name)),
            (Key::Char('x'), Some(name)) => {
                let ask = format!("Delete the routine {name}: its file and its schedule?");
                return Step::Ask(ask, Job::DeleteRoutine(name));
            }
            _ => {}
        }
        Step::Stay
    }

    fn lines(&self, width: usize, now: chrono::DateTime<chrono::Utc>) -> Vec<Line<'static>> {
        let name_width = self.rows.iter().map(|r| r.name.width()).max().unwrap_or(0);
        let schedule_width = self.rows.iter().map(|r| r.schedule.width()).max().unwrap_or(0);
        self.rows
            .iter()
            .map(|r| {
                let (mark, color) = match r.status.as_str() {
                    "enabled" => ("● ", Color::Blue),
                    "disabled" => ("○ ", Color::DarkGray),
                    s if s.starts_with("on ") => ("◌ ", Color::DarkGray),
                    _ => ("✗ ", Color::Red),
                };
                let mut left = vec![
                    Span::styled(mark, Style::new().fg(color)),
                    Span::styled(format!("{:<name_width$}", r.name), if r.status == "enabled" { bold() } else { dim() }),
                    Span::raw(format!("  {:<schedule_width$}", r.schedule)),
                    Span::styled(format!("  {}", r.project), dim()),
                ];
                if r.status != "enabled" {
                    left.push(Span::styled(format!("  {}", r.status), Style::new().fg(color)));
                }
                let last = match &r.last {
                    Some(last) => format!("ran {}", age(last, now)),
                    None => "never ran".to_string(),
                };
                spread(left, vec![Span::styled(last, dim())], width)
            })
            .collect()
    }
}

/// `12m`, `2h 10m`, `3d 4h`: a time from now, in its two largest parts.
fn span(secs: i64) -> String {
    let minutes = secs.max(0) / 60;
    match minutes {
        0 => "<1m".to_string(),
        1..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes % 1440 / 60),
    }
}

/// How the usage panel is drawn in the room it has.
#[derive(Clone, Copy)]
struct UsageStyle {
    /// The width of a bar.
    cells: usize,
    /// `↻ 4h 52m` for `resets in 4h 52m`, and the like.
    short: bool,
    /// Each line starts with its agent's name: one box holds every agent.
    named: bool,
    /// In narrow boxes keep the reset by the bar and wrap the warning first.
    wrap_at: Option<usize>,
}

/// One agent's rows: for each window of its limits, the bar on the left
/// and the times on the right.
fn usage_rows(agent: &str, usage: Option<&Usage>, style: UsageStyle, now: chrono::DateTime<chrono::Utc>) -> Vec<(Vec<Span<'static>>, Vec<Span<'static>>)> {
    let name = |first: bool| style.named.then(|| Span::styled(format!("{:<7}", if first { agent } else { "" }), bold()));
    let Some(usage) = usage else {
        let none = if style.short { "nothing read" } else { "no limits read yet" };
        return vec![(name(true).into_iter().chain([Span::styled(none, dim())]).collect(), Vec::new())];
    };
    // Give spare label columns to the smallest bars, keeping percentages aligned.
    let label = if style.cells == 4 && !style.named {
        usage.windows.iter().map(|w| w.name().width() + 1).max().unwrap_or(8).min(8)
    } else {
        8
    };
    let cells = style.cells + (8 - label);
    // An agent that was not used for a while has old numbers.
    let read = (now - usage.as_of).num_seconds();
    let mut rows = Vec::new();
    for (i, window) in usage.windows.iter().enumerate() {
        let over = window.is_over(now);
        let used = if over { 0.0 } else { window.used.clamp(0.0, 100.0) };
        let wall = window.wall_in(now);
        // Red is for a window that is nearly full. A limit that is ahead
        // at the rate so far is a warning, however little is used.
        let color = match used {
            u if u >= 85.0 => Color::Red,
            u if u >= 60.0 => Color::Yellow,
            _ if wall.is_some() => Color::Yellow,
            _ => Color::Green,
        };
        let full = (used / 100.0 * cells as f64).round() as usize;
        let mut left: Vec<Span> = name(i == 0).into_iter().collect();
        left.extend([
            Span::raw(format!("{:<label$}", window.name())),
            Span::styled("█".repeat(full), Style::new().fg(color)),
            Span::styled("░".repeat(cells - full), dim()),
            Span::styled(format!(" {used:>3.0}%"), bold().fg(color)),
        ]);
        let red = bold().fg(color);
        let left_secs = window.resets_at - now.timestamp();
        let resets = match (over, style.short) {
            // The money, for credits.
            _ if window.detail.is_some() => window.detail.clone().unwrap_or_default(),
            // The agent gave no such window: none is open.
            (true, false) if window.resets_at == 0 => "not open".to_string(),
            (true, true) if window.resets_at == 0 => "–".to_string(),
            (true, false) => "was reset".to_string(),
            (true, true) => "↻ done".to_string(),
            (false, false) => format!("resets in {}", span(left_secs)),
            (false, true) => format!("↻ {}", span(left_secs)),
        };
        let reset = Span::styled(resets, dim());
        let mut right = Vec::new();
        if let Some(secs) = wall {
            let warning = |short| match (secs, short) {
                (0, false) => "at the limit".to_string(),
                (0, true) => "! now".to_string(),
                (_, false) => format!("limit in {}", span(secs)),
                (_, true) => format!("! {}", span(secs)),
            };
            let inline = Span::styled(format!("{}  ", warning(style.short)), red);
            if let Some(width) = style.wrap_at {
                let needed = left.iter().map(Span::width).sum::<usize>() + 2 + reset.width();
                if needed <= width && needed + inline.width() > width {
                    rows.push((left, vec![reset]));
                    rows.push((Vec::new(), vec![Span::styled(warning(false), red)]));
                    continue;
                }
            }
            right.push(inline);
        }
        right.push(reset);
        if i == 0 && read >= 900 && !style.short {
            right.push(Span::styled(format!("  read {} ago", span(read)), dim()));
        }
        rows.push((left, right));
    }
    // An agent with no windows: what it used.
    for info in &usage.info {
        let mut left: Vec<Span> = name(rows.is_empty()).into_iter().collect();
        left.push(Span::raw(info.clone()));
        // Only that: the agent's provider has no windows.
        let none = if style.short || !usage.windows.is_empty() { "" } else { "no plan limit" };
        rows.push((left, vec![Span::styled(none, dim())]));
    }
    // What stops the work or costs more.
    for note in &usage.notes {
        let mut left: Vec<Span> = name(rows.is_empty()).into_iter().collect();
        left.push(Span::styled(note.clone(), bold().fg(Color::Red)));
        rows.push((left, Vec::new()));
    }
    rows
}

/// The boxes of the usage panel in `width` columns, each with its title
/// and its lines. Each agent has a box, side by side. With less room the
/// bars are shorter, then the words are, and then warnings and reset times wrap
/// only where needed. When a box cannot hold a bar, one box holds every
/// agent, each line with its agent's name.
fn usage_boxes(agents: &[(&'static str, Option<Usage>)], width: usize, now: chrono::DateTime<chrono::Utc>) -> Vec<(String, Vec<Line<'static>>)> {
    // A box has a border and a column of padding on each side.
    let inner = |boxes: usize| (width / boxes.max(1)).saturating_sub(4);
    let fits = |rows: &[(Vec<Span>, Vec<Span>)], width: usize| {
        rows.iter().all(|(left, right)| left.iter().chain(right).map(Span::width).sum::<usize>() + 2 <= width)
    };
    let lines = |rows: Vec<(Vec<Span<'static>>, Vec<Span<'static>>)>, width: usize| -> Vec<Line<'static>> {
        rows.into_iter().map(|(left, right)| spread(left, right, width)).collect()
    };
    let styles = [(16, false), (8, false), (8, true), (4, true)];
    let all = |style: UsageStyle| -> Vec<_> {
        agents.iter().flat_map(|(agent, usage)| usage_rows(agent, usage.as_ref(), style, now)).collect()
    };
    if agents.len() > 1 {
        let width = inner(agents.len());
        let each = |style: UsageStyle| -> Vec<_> {
            agents.iter().map(|(agent, usage)| usage_rows(agent, usage.as_ref(), style, now)).collect()
        };
        let titled = |each: Vec<Vec<Line<'static>>>| -> Vec<(String, Vec<Line<'static>>)> {
            agents.iter().zip(each).map(|((agent, _), lines)| (agent.to_string(), lines)).collect()
        };
        for (cells, short) in styles {
            let each = each(UsageStyle { cells, short, named: false, wrap_at: None });
            if each.iter().all(|rows| fits(rows, width)) {
                return titled(each.into_iter().map(|rows| lines(rows, width)).collect());
            }
        }
        // The boxes stay while a bar with its number fits in one.
        let small = each(UsageStyle { cells: 4, short: true, named: false, wrap_at: Some(width) });
        // A line of words alone is cut where the box ends.
        let wide = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
        let bars = |rows: &[(Vec<Span>, Vec<Span>)]| rows.iter().all(|(left, right)| wide(right) == 0 || wide(left) <= width);
        if small.iter().all(|rows| bars(rows)) {
            let under = |rows: Vec<(Vec<Span<'static>>, Vec<Span<'static>>)>| -> Vec<Line<'static>> {
                rows.into_iter()
                    .flat_map(|(left, right)| {
                        let pair = if wide(&right) == 0 {
                            [Some(spread(left, Vec::new(), width)), None]
                        } else if wide(&left) + 2 + wide(&right) <= width {
                            [Some(spread(left, right, width)), None]
                        } else {
                            [Some(Line::from(left)), Some(Line::from(right).right_aligned())]
                        };
                        pair.into_iter().flatten()
                    })
                    .collect()
            };
            return titled(small.into_iter().map(under).collect());
        }
    }
    for (cells, short) in styles {
        let rows = all(UsageStyle { cells, short, named: true, wrap_at: None });
        if fits(&rows, inner(1)) {
            return vec![(String::new(), lines(rows, inner(1)))];
        }
    }
    let under = all(UsageStyle { cells: 4, short: true, named: true, wrap_at: None })
        .into_iter()
        .flat_map(|(left, right)| [Line::from(left), Line::from(right).right_aligned()])
        .collect();
    vec![(String::new(), under)]
}

/// Every panel, and which one has the keys.
struct App {
    host: String,
    panels: Vec<Panel>,
    focus: usize,
    show_hints: bool,
    threads: Threads,
    routines: Routines,
    usage: Vec<(&'static str, Option<Usage>)>,
    /// When the usage was read. It is read less often than the rest: it
    /// changes slowly, and Codex's is in many files.
    usage_read: Option<std::time::Instant>,
    message: String,
    /// The message is of a failure.
    failed: bool,
    /// A job that waits for `y`.
    confirm: Option<Job>,
    /// The first key of `po`, `pc`, `lo`, `lc`, when it was just pressed.
    prefix: Option<char>,
    /// The name of a new routine, while it is typed.
    typing: Option<String>,
    /// A text for the clipboard, until the screen's loop sends it.
    clipboard: Option<String>,
}

impl App {
    fn new(host: &str, panels: &[Panel], states: &[State]) -> App {
        App {
            host: host.to_string(),
            panels: panels.to_vec(),
            focus: 0,
            show_hints: false,
            threads: Threads::new(states),
            routines: Routines::default(),
            usage: Vec::new(),
            usage_read: None,
            message: String::new(),
            failed: false,
            confirm: None,
            prefix: None,
            typing: None,
            clipboard: None,
        }
    }

    fn has(&self, panel: Panel) -> bool {
        self.panels.contains(&panel)
    }

    /// Reads what the panels show. What cannot be read now keeps the last
    /// of it on the screen.
    fn load(&mut self) {
        if self.has(Panel::Threads) {
            if let Ok(threads) = store::all() {
                self.threads.set(threads);
            }
        }
        if self.has(Panel::Routines) {
            if let Ok(rows) = crate::routine_rows() {
                self.routines.set(rows);
            }
        }
        if self.has(Panel::Usage) && self.usage_read.is_none_or(|then| then.elapsed() >= Duration::from_secs(20)) {
            self.usage = crate::usage::all();
            self.usage_read = Some(std::time::Instant::now());
        }
    }

    fn say(&mut self, text: String, failed: bool) {
        self.message = text;
        self.failed = failed;
    }

    /// Takes a key. Returns what there is to do away from the screen.
    fn press(&mut self, key: Key) -> Option<Job> {
        self.say(String::new(), false);
        if let Some(job) = self.confirm.take() {
            return (key == Key::Char('y')).then_some(job);
        }
        if let Some(mut name) = self.typing.take() {
            match key {
                Key::Enter if name.is_empty() => {}
                Key::Enter => return Some(Job::NewRoutine(name)),
                Key::Esc => {}
                Key::Backspace => {
                    name.pop();
                    self.typing = Some(name);
                }
                // A routine's name: lowercase letters, digits, and dashes.
                Key::Char(c) if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' => {
                    name.push(c);
                    self.typing = Some(name);
                }
                _ => self.typing = Some(name),
            }
            return None;
        }
        let count = self.panels.len();
        let threads = self.panels[self.focus] == Panel::Threads;
        let on_thread = threads && matches!(self.threads.cursor, Row::Thread(_));
        let linked = self.prefix.take().and_then(|which| self.threads.link(which, key));
        let step = match key {
            _ if linked.is_some() => linked.unwrap_or(Step::Stay),
            Key::Tab(back) => Step::Leave(back),
            Key::Char('?') => {
                self.show_hints = !self.show_hints;
                Step::Stay
            }
            Key::Char('n') => Step::Do(Job::New),
            Key::Char('r') => {
                self.typing = Some(String::new());
                Step::Stay
            }
            // On a thread, l has nothing to unfold.
            Key::Char(which @ ('p' | 'l')) if on_thread => {
                self.prefix = Some(which);
                let what = if which == 'p' { "pull request" } else { "Linear issue" };
                Step::Say(format!("{what}: o opens it, c copies its link"))
            }
            _ if threads => self.threads.press(key),
            _ if self.panels[self.focus] == Panel::Routines => self.routines.press(key),
            // The usage has nothing to move on.
            Key::Up => Step::Leave(true),
            Key::Down => Step::Leave(false),
            _ => Step::Stay,
        };
        match step {
            Step::Stay => {}
            // Tab goes round; j and k stop at the first and the last panel.
            Step::Leave(back) if matches!(key, Key::Tab(_)) => {
                self.focus = (self.focus + if back { count - 1 } else { 1 }) % count;
            }
            Step::Leave(true) => self.focus = self.focus.saturating_sub(1),
            Step::Leave(false) => self.focus = (self.focus + 1).min(count - 1),
            Step::Do(job) => return Some(job),
            Step::Ask(ask, job) => {
                self.say(format!("{ask} y deletes, any other key keeps it"), false);
                self.confirm = Some(job);
            }
            Step::Say(text) => self.say(text, false),
            Step::Copy(text) => {
                self.say(format!("copied {text}"), false);
                self.clipboard = Some(text);
            }
        }
        None
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if !self.show_hints {
            return Vec::new();
        }
        let mut hints = match self.panels[self.focus] {
            Panel::Threads => vec![("j/k", "move"), ("h/l", "fold"), ("enter", "open"), ("s", "settle/reopen"), ("x", "delete"), ("po/pc", "pr"), ("lo/lc", "linear")],
            Panel::Routines => vec![("j/k", "move"), ("enter", "run now"), ("s", "enable/disable"), ("e", "edit"), ("x", "delete")],
            Panel::Usage => Vec::new(),
        };
        // The usage alone has no keys but q.
        if self.panels.iter().all(|p| *p == Panel::Usage) {
            return hints;
        }
        hints.push(("n", "new thread"));
        hints.push(("r", "new routine"));
        if self.panels.len() > 1 {
            hints.push(("tab", "panel"));
        }
        hints
    }

    fn draw(&mut self, frame: &mut Frame, now: chrono::DateTime<chrono::Utc>) {
        let area = frame.area();
        // The hints take the lines they need; a message or a question
        // takes their place.
        let mut hints: Vec<Line> = vec![Line::from(" ")];
        if self.typing.is_none() && self.message.is_empty() {
            for (keys, what) in self.hints() {
                let last = hints.last_mut().unwrap();
                let width = keys.width() + what.width() + 4;
                if last.width() + width > area.width as usize && last.width() > 1 {
                    hints.push(Line::from(" "));
                }
                let last = hints.last_mut().unwrap();
                last.push_span(Span::styled(keys, bold().fg(Color::Blue)));
                last.push_span(Span::styled(format!(" {what}   "), dim()));
            }
        }
        // Nothing to say, as for the usage alone: the panels have the line.
        let quiet = self.typing.is_none() && self.message.is_empty() && self.hints().is_empty();
        let foot_height = if quiet { 0 } else { (hints.len() as u16).min(area.height / 3).max(1) };
        let [body, foot] = Layout::vertical([Constraint::Fill(1), Constraint::Length(foot_height)]).areas(area);
        // The routines take the lines they need, up to a third; the
        // threads take the rest.
        let need = self.routines.rows.len().max(1) as u16 + 2;
        // The usage takes the lines of the agent with the most windows.
        let windows: usize =
            usage_boxes(&self.usage, body.width as usize, now).iter().map(|(_, lines)| lines.len()).max().unwrap_or(1);
        let constraints: Vec<Constraint> = self
            .panels
            .iter()
            .map(|panel| match panel {
                Panel::Routines if self.panels.len() > 1 => Constraint::Length(need.min((body.height / 3).max(3))),
                Panel::Usage if self.panels.len() > 1 => Constraint::Length((windows.max(1) as u16 + 2).min((body.height / 3).max(3))),
                _ => Constraint::Fill(1),
            })
            .collect();
        let areas = Layout::vertical(constraints).split(body);
        for (i, panel) in self.panels.clone().into_iter().enumerate() {
            self.draw_panel(frame, areas[i], panel, i == self.focus, i == 0, now);
        }

        let line = if let Some(name) = &self.typing {
            Line::from(vec![
                Span::styled(" New routine, its name: ", Style::new().fg(Color::Magenta)),
                Span::styled(format!("{name}▏"), bold()),
                Span::styled("   enter makes it, esc drops it", dim()),
            ])
        } else if !self.message.is_empty() {
            let color = if self.failed { Color::Red } else { Color::Magenta };
            Line::from(Span::styled(format!(" {}", self.message), Style::new().fg(color)))
        } else {
            frame.render_widget(Paragraph::new(hints), foot);
            return;
        };
        frame.render_widget(Paragraph::new(line), foot);
    }

    fn draw_panel(&mut self, frame: &mut Frame, area: Rect, panel: Panel, focused: bool, first: bool, now: chrono::DateTime<chrono::Utc>) {
        let accent = if focused { Style::new().fg(Color::Blue) } else { Style::new().fg(Color::DarkGray) };
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(accent)
            .padding(Padding::horizontal(1))
            .title(Line::from(Span::styled(format!(" {} ", panel.as_str()), if focused { bold() } else { dim() })));
        if first {
            block = block.title(Line::from(Span::styled(format!(" {} ", self.host), dim())).right_aligned());
        }
        let summary = match panel {
            Panel::Threads => {
                let mut spans = vec![Span::raw(" ")];
                for &state in &self.threads.states {
                    spans.push(Span::styled(format!("{} {}", self.threads.count(state), state.as_str()), Style::new().fg(state_color(state))));
                    spans.push(Span::raw(" "));
                }
                Line::from(spans)
            }
            Panel::Routines => Line::from(Span::styled(format!(" {} ", self.routines.rows.len()), dim())),
            Panel::Usage => Line::default(),
        };
        block = block.title_bottom(summary.right_aligned());
        if panel == Panel::Usage {
            // The boxes that fit the width: see `usage_boxes`.
            let boxes = usage_boxes(&self.usage, area.width as usize, now);
            let count = boxes.len();
            let areas = Layout::horizontal(vec![Constraint::Fill(1); count]).split(area);
            for (i, (agent, lines)) in boxes.into_iter().enumerate() {
                let title = match agent.as_str() {
                    "" => vec![Span::styled(" usage ", if focused { bold() } else { dim() })],
                    agent => vec![Span::styled(format!(" {agent} "), if focused { bold() } else { dim() }), Span::styled("usage ", dim())],
                };
                let mut block = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(accent)
                    .padding(Padding::horizontal(1))
                    .title(Line::from(title));
                if first && i + 1 == count {
                    block = block.title(Line::from(Span::styled(format!(" {} ", self.host), dim())).right_aligned());
                }
                frame.render_widget(Paragraph::new(lines).block(block), areas[i]);
            }
            return;
        }

        // The cursor's mark takes two columns of each line.
        let width = block.inner(area).width.saturating_sub(2) as usize;
        let (lines, at) = match panel {
            Panel::Threads => (self.threads.lines(width, now), self.threads.at()),
            Panel::Routines => (self.routines.lines(width, now), self.routines.cursor),
            Panel::Usage => unreachable!("the usage panel is drawn above"),
        };
        if panel == Panel::Routines && self.routines.rows.is_empty() {
            let none = Span::styled("No routines. Make one with: trex routine new NAME", dim());
            frame.render_widget(Paragraph::new(Line::from(none)).block(block), area);
            return;
        }
        let list = List::new(lines)
            .block(block)
            .highlight_symbol(if focused { "▌ " } else { "  " })
            .highlight_style(if focused { bold().fg(Color::Magenta) } else { Style::new() })
            .highlight_spacing(HighlightSpacing::Always);
        let state = match panel {
            Panel::Threads => &mut self.threads.list,
            Panel::Routines => &mut self.routines.list,
            Panel::Usage => unreachable!("the usage panel is drawn above"),
        };
        state.select(Some(at));
        frame.render_stateful_widget(list, area, state);
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            let shown = i <= chunk.len();
            out.push(if shown { TABLE[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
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

/// Shows the session that the last line of `printed` names: an ID, a
/// workspace, and a session, as `trex new` prints them.
fn show(printed: &str, what: &str) -> Result<()> {
    let session = printed
        .lines()
        .last()
        .and_then(|line| line.split('\t').nth(2))
        .filter(|s| !s.is_empty())
        .with_context(|| format!("trex did not name the session of {what}"))?;
    select(session)
}

fn select(session: &str) -> Result<()> {
    rex::client_do(&app()?, "session.select", &[format!("session_id={session}")])
}

fn work(job: &Job) -> Result<String> {
    match job {
        Job::Open(id) => {
            let thread = store::find(Some(id))?;
            let live = thread.rex_session.clone().filter(|s| thread.state != State::Settled && rex::session_exists(s).unwrap_or(false));
            match live {
                Some(session) => select(&session)?,
                None => show(&trex(&["reopen", id])?, id)?,
            }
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
        Job::Run(name) => {
            let printed = trex(&["routine", "run", name])?;
            // A run that was skipped names no session.
            match show(&printed, name) {
                Ok(()) => Ok(format!("started {name}")),
                Err(_) if printed.contains("skipped") => Ok(format!("{name} was skipped: its agent is busy or waits for you")),
                Err(err) => Err(err),
            }
        }
        Job::Pause(name) => {
            if routine::is_paused(name)? {
                trex(&["routine", "enable", name])?;
                Ok(format!("enabled {name}"))
            } else {
                trex(&["routine", "disable", name])?;
                Ok(format!("disabled {name}"))
            }
        }
        Job::Edit(name) => {
            show(&trex(&["routine", "edit", name, "--open"])?, name)?;
            Ok(String::new())
        }
        Job::DeleteRoutine(name) => {
            trex(&["routine", "delete", name])?;
            Ok(format!("deleted the routine {name}"))
        }
        Job::NewRoutine(name) => {
            show(&trex(&["routine", "new", name, "--open"])?, name)?;
            Ok(String::new())
        }
        Job::Browse(url) => {
            rex::open(url)?;
            Ok(format!("opened {url}"))
        }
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

/// Runs until the terminal closes or Ctrl-C. `panels` empty is the panels
/// of the config's `[home]`. `states` are the sections of the threads
/// panel; empty is every state.
pub fn run(panels: &[Panel], states: &[State]) -> Result<()> {
    let panels = if panels.is_empty() { Config::load()?.home.panels() } else { panels.to_vec() };
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, stop as *const () as libc::sighandler_t);
    }
    let mut app = App::new(&routine::host_name(), &panels, states);
    let mut terminal = ratatui::try_init().context("this needs a terminal")?;
    let result = (|| -> Result<()> {
        let (done, results) = mpsc::channel::<Outcome>();
        let mut busy = 0;
        let mut tick = 0;
        while !STOP.load(Ordering::SeqCst) {
            let mut reload = tick % 5 == 0;
            tick += 1;
            for result in results.try_iter() {
                busy -= 1;
                reload = true;
                match result {
                    Outcome::Done(said) => app.say(said, false),
                    Outcome::Failed(said) => app.say(said, true),
                    Outcome::Risk { id, risk } => {
                        app.say(format!("{risk}. Delete anyway? y deletes, any other key keeps it"), false);
                        app.confirm = Some(Job::Delete { id, force: true });
                    }
                }
            }
            if reload {
                app.load();
            }
            terminal.draw(|frame| app.draw(frame, chrono::Utc::now()))?;
            if !event::poll(Duration::from_millis(200))? {
                continue;
            }
            // Every key that is there, so that a held key does not lag.
            loop {
                match key(&event::read()?, app.typing.is_some()) {
                    Some(Key::Quit) => return Ok(()),
                    Some(key) => {
                        if let Some(job) = app.press(key) {
                            app.say(
                                match &job {
                                    Job::Open(id) => format!("opening {id}…"),
                                    Job::Toggle(id) | Job::Run(id) | Job::Pause(id) => format!("{id}…"),
                                    Job::Delete { id, .. } | Job::DeleteRoutine(id) => format!("deleting {id}…"),
                                    Job::New | Job::Edit(_) | Job::NewRoutine(_) | Job::Browse(_) => String::new(),
                                },
                                false,
                            );
                            busy += 1;
                            let done = done.clone();
                            std::thread::spawn(move || {
                                let _ = done.send(outcome(&job));
                            });
                        }
                    }
                    None => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
            // OSC 52: the terminal puts the text on the clipboard of the
            // app in front of it.
            if let Some(text) = app.clipboard.take() {
                use std::io::Write;
                let out = terminal.backend_mut();
                write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
                out.flush()?;
            }
            // What a job changed shows as soon as it is done.
            if busy > 0 {
                tick = 0;
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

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

    fn routine(name: &str, status: &str) -> RoutineRow {
        RoutineRow {
            name: name.into(),
            schedule: "hourly :15".into(),
            project: "scratch".into(),
            status: status.into(),
            last: Some("2026-12-18T10:00:00Z".into()),
            file: "/tmp/r.toml".into(),
        }
    }

    fn app(panels: &[Panel]) -> App {
        let mut app = App::new("mini", panels, &[]);
        app.threads.set(vec![
            thread(State::Attn, "health", "2026-12-18T11:56:00Z"),
            thread(State::Attn, "login", "2026-12-18T11:50:00Z"),
            thread(State::Working, "busy", "2026-12-18T11:59:50Z"),
            thread(State::Settled, "old", "2026-12-15T12:00:00Z"),
        ]);
        app.routines.set(vec![routine("triage", "enabled"), routine("weekly", "disabled")]);
        app
    }

    /// The screen as text, each line with no spaces at its end.
    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame, at("2026-12-18T12:00:00Z"))).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>().trim_end().to_string())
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
    fn spread_cuts_the_left_and_keeps_the_right() {
        let line = |left: &str, right: &str, width| spread(vec![Span::raw(left.to_string())], vec![Span::raw(right.to_string())], width).to_string();
        assert_eq!(line("abc", "xy", 12), "abc       xy");
        assert_eq!(line("abcdefghijkl", "xy", 12), "abcdefg…  xy");
        // No room for the right: the left has the line.
        assert_eq!(line("abcdefghijkl", "xy", 8), "abcdefg…");
    }

    #[test]
    fn question_mark_toggles_hints_without_moving_the_cursor() {
        let mut app = app(&[Panel::Threads]);
        app.press(Key::Down);
        let hidden = screen(&mut app, 72, 14);
        assert!(!hidden.join(" ").contains("j/k move"));
        let toggle = Event::Key(event::KeyEvent::from(KeyCode::Char('?')));
        app.press(key(&toggle, false).unwrap());
        assert!(screen(&mut app, 72, 14).join(" ").contains("j/k move"));
        app.press(key(&toggle, false).unwrap());
        assert_eq!(screen(&mut app, 72, 14), hidden);
    }

    #[test]
    fn both_panels_are_drawn() {
        let mut app = app(&Panel::ALL);
        app.threads.threads[0].agent_status = Some(store::AgentStatus { state: "blocked".into(), kind: Some("permission".into()), msg: None });
        app.press(Key::Char('?'));
        let lines = screen(&mut app, 72, 14);
        assert_eq!(
            lines,
            [
                "╭ threads ─────────────────────────────────────────────────────── mini ╮",
                "│   ▾ attn  2                                                          │",
                "│ ▌   ● Add a health check  blocked: permission        api/health   4m │",
                "│     ● Add a health check                              api/login  10m │",
                "│   ▾ working  1                                                       │",
                "│     ◐ Add a health check                               api/busy  now │",
                "│   ▸ settled  1                                                       │",
                "╰────────────────────────────────────────── 2 attn 1 working 1 settled ╯",
                "╭ routines ────────────────────────────────────────────────────────────╮",
                "│   ● triage  hourly :15  scratch                               ran 2h │",
                "│   ○ weekly  hourly :15  scratch  disabled                     ran 2h │",
                "╰─────────────────────────────────────────────────────────────────── 2 ╯",
                " j/k move   h/l fold   enter open   s settle/reopen   x delete",
                " po/pc pr   lo/lc linear   n new thread   r new routine   tab panel",
            ]
            .map(|l: &str| l.to_string())
        );
    }

    #[test]
    fn one_panel_alone_is_drawn() {
        let mut app = app(&[Panel::Routines]);
        let lines = screen(&mut app, 60, 8);
        assert!(lines[0].starts_with("╭ routines ─"), "{}", lines[0]);
        assert!(lines[1].contains("▌ ● triage"), "{}", lines[1]);
        assert!(lines[7].starts_with("╰"));
        app.press(Key::Char('?'));
        let foot = screen(&mut app, 60, 8).join("\n");
        assert!(foot.contains("enter run now"), "{foot}");
        assert!(!foot.contains("tab"), "{foot}");
    }

    #[test]
    fn the_cursor_moves_and_folds() {
        let mut app = app(&[Panel::Threads]);
        assert_eq!(app.threads.cursor, Row::Thread("api/health".into()));
        app.press(Key::Down);
        assert_eq!(app.threads.cursor, Row::Thread("api/login".into()));
        app.press(Key::Down);
        assert_eq!(app.threads.cursor, Row::Section(State::Working));
        // l opens the section, and j goes into it.
        app.press(Key::Right);
        app.press(Key::Down);
        assert_eq!(app.threads.cursor, Row::Thread("api/busy".into()));
        // h folds it, with the cursor on its line.
        app.press(Key::Left);
        assert_eq!(app.threads.cursor, Row::Section(State::Working));
        assert_eq!(app.threads.rows().len(), 5);
        // Enter on a section opens it too.
        app.press(Key::Down);
        assert_eq!(app.press(Key::Enter), None);
        assert!(app.threads.unfolded.contains(&State::Settled));
        app.press(Key::Bottom);
        assert_eq!(app.threads.cursor, Row::Thread("api/old".into()));
        app.press(Key::Top);
        assert_eq!(app.threads.cursor, Row::Section(State::Attn));
    }

    #[test]
    fn keys_on_a_thread_ask_for_work() {
        let mut app = app(&[Panel::Threads]);
        assert_eq!(app.press(Key::Enter), Some(Job::Open("api/health".into())));
        assert_eq!(app.press(Key::Char('s')), Some(Job::Toggle("api/health".into())));
        assert_eq!(app.press(Key::Char('n')), Some(Job::New));
        // A delete waits for y, and any other key drops it.
        assert_eq!(app.press(Key::Char('x')), None);
        assert!(app.message.starts_with("Delete api/health"));
        assert_eq!(app.press(Key::Down), None);
        assert_eq!(app.threads.cursor, Row::Thread("api/health".into()));
        app.press(Key::Char('x'));
        assert_eq!(app.press(Key::Char('y')), Some(Job::Delete { id: "api/health".into(), force: false }));
        // On a section there is no thread to act on.
        app.press(Key::Up);
        assert_eq!(app.press(Key::Char('s')), None);
        assert_eq!(app.message, "Move to a thread first");
    }

    #[test]
    fn the_keys_go_from_panel_to_panel() {
        let mut app = app(&Panel::ALL);
        // Down past the last line of the threads is the routines.
        app.press(Key::Bottom);
        app.press(Key::Down);
        assert_eq!(app.focus, 1);
        assert_eq!(app.press(Key::Enter), Some(Job::Run("triage".into())));
        app.press(Key::Down);
        assert_eq!(app.press(Key::Char('s')), Some(Job::Pause("weekly".into())));
        assert_eq!(app.press(Key::Char('e')), Some(Job::Edit("weekly".into())));
        app.press(Key::Char('x'));
        assert_eq!(app.press(Key::Char('y')), Some(Job::DeleteRoutine("weekly".into())));
        // Down at the last panel's end stays; up from its top goes back.
        app.press(Key::Down);
        assert_eq!((app.focus, app.routines.cursor), (1, 1));
        app.press(Key::Up);
        app.press(Key::Up);
        assert_eq!(app.focus, 0);
        // Tab goes round.
        app.press(Key::Tab(false));
        app.press(Key::Tab(false));
        assert_eq!(app.focus, 0);
        app.press(Key::Tab(true));
        assert_eq!(app.focus, 1);
    }

    #[test]
    fn two_keys_open_and_copy_the_links() {
        let mut app = app(&[Panel::Threads]);
        app.threads.threads[0].pr = Some(store::PullRequest { number: 4, url: "https://gh/pr/4".into(), state: "OPEN".into() });
        assert_eq!(app.press(Key::Char('p')), None);
        assert_eq!(app.press(Key::Char('o')), Some(Job::Browse("https://gh/pr/4".into())));
        app.press(Key::Char('p'));
        assert_eq!(app.press(Key::Char('c')), None);
        assert_eq!(app.clipboard.as_deref(), Some("https://gh/pr/4"));
        // No issue on the thread.
        app.press(Key::Char('l'));
        assert_eq!(app.press(Key::Char('o')), None);
        assert_eq!(app.message, "api/health has no Linear issue");
        // Another key after the first is that key, as ever.
        app.press(Key::Char('p'));
        app.press(Key::Down);
        assert_eq!(app.threads.cursor, Row::Thread("api/login".into()));
        assert_eq!(app.press(Key::Char('o')), None);
        // On a section, l unfolds.
        app.press(Key::Down);
        app.press(Key::Char('l'));
        assert!(app.threads.unfolded.contains(&State::Working));
    }

    #[test]
    fn r_asks_for_a_name_and_makes_a_routine() {
        let mut app = app(&[Panel::Threads]);
        app.press(Key::Char('r'));
        for c in "jx-1".chars() {
            assert_eq!(app.press(Key::Char(c)), None);
        }
        app.press(Key::Char('X'));
        app.press(Key::Backspace);
        assert_eq!(app.typing.as_deref(), Some("jx-"));
        assert_eq!(app.press(Key::Enter), Some(Job::NewRoutine("jx-".into())));
        app.press(Key::Char('r'));
        app.press(Key::Char('a'));
        app.press(Key::Esc);
        assert_eq!(app.typing, None);
        assert_eq!(app.threads.cursor, Row::Thread("api/health".into()));
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(base64(b"https://x.y/1"), "aHR0cHM6Ly94LnkvMQ==");
    }

    #[test]
    fn the_cursor_follows_its_thread() {
        let mut app = app(&[Panel::Threads]);
        // The thread settles: its section is folded, so the cursor is on it.
        let mut threads = app.threads.threads.clone();
        threads[0].state = State::Settled;
        app.threads.set(threads.clone());
        assert_eq!(app.threads.cursor, Row::Section(State::Settled));
        // The thread is deleted while the cursor is on it.
        app.press(Key::Right);
        app.press(Key::Down);
        let on = match &app.threads.cursor {
            Row::Thread(id) => id.clone(),
            other => panic!("{other:?}"),
        };
        threads.retain(|t| t.id() != on);
        app.threads.set(threads);
        assert_eq!(app.threads.cursor, Row::Section(State::Attn));
    }

    #[test]
    fn a_long_list_scrolls_to_the_cursor() {
        let mut app = App::new("mini", &[Panel::Threads], &[]);
        app.threads.set((0..30).map(|i| thread(State::Attn, &format!("t{i:02}"), "2026-12-18T11:56:00Z")).collect());
        app.press(Key::Bottom);
        let lines = screen(&mut app, 40, 12).join("\n");
        assert!(lines.contains("▌ ▸ settled"), "{lines}");
        assert!(lines.contains("api/t29"), "{lines}");
        assert!(!lines.contains("api/t00"), "{lines}");
    }

    #[test]
    fn the_usage_panel_shows_each_window() {
        use crate::usage::Window;
        let now = at("2026-12-18T12:00:00Z");
        let window = |minutes, used, left: i64| Window { label: None, detail: None, minutes, used, resets_at: now.timestamp() + left * 60 };
        let mut app = App::new("mini", &[Panel::Usage], &[]);
        app.usage_read = Some(std::time::Instant::now());
        app.usage = vec![
            // Half of five hours in one hour: the limit is an hour away.
            (
                "claude",
                Some(Usage {
                    windows: vec![
                        window(300, 50.0, 240),
                        window(10080, 41.0, 4000),
                        Window { label: Some("fable".into()), ..window(10080, 88.0, 4000) },
                        Window { label: Some("credits".into()), detail: Some("$7.65 of $20.00".into()), ..window(0, 38.0, 0) },
                    ],
                    as_of: now,
                    notes: Vec::new(),
                    info: Vec::new(),
                }),
            ),
            ("codex", Some(Usage { windows: vec![window(10080, 16.0, -5)], as_of: at("2026-12-18T09:00:00Z"), notes: vec!["spend limit reached".into()], info: vec!["resets  1 to use".into()] })),
            ("pi", Some(Usage { windows: Vec::new(), as_of: now, notes: Vec::new(), info: vec!["24h     3.6k tokens".into(), "week    47.7M tokens".into()] })),
        ];
        // A box for each agent, side by side.
        assert_eq!(
            screen(&mut app, 240, 6),
            [
                "╭ claude usage ────────────────────────────────────────────────────────────────╮╭ codex usage ─────────────────────────────────────────────────────────────────╮╭ pi usage ────────────────────────────────────────────────────────────── mini ╮",
                "│ 5h      ████████░░░░░░░░  50%                limit in 1h 0m  resets in 4h 0m ││ week    ░░░░░░░░░░░░░░░░   0%                      was reset  read 3h 0m ago ││ 24h     3.6k tokens                                            no plan limit │",
                "│ week    ███████░░░░░░░░░  41%                               resets in 2d 18h ││ resets  1 to use                                                             ││ week    47.7M tokens                                           no plan limit │",
                "│ fable   ██████████████░░  88%             limit in 13h 49m  resets in 2d 18h ││ spend limit reached                                                          ││                                                                              │",
                "│ credits ██████░░░░░░░░░░  38%                                $7.65 of $20.00 ││                                                                              ││                                                                              │",
                "╰──────────────────────────────────────────────────────────────────────────────╯╰──────────────────────────────────────────────────────────────────────────────╯╰──────────────────────────────────────────────────────────────────────────────╯",
            ]
            .map(|l: &str| l.to_string())
        );
        // Less room: shorter bars and words.
        assert_eq!(
            screen(&mut app, 150, 6),
            [
                "╭ claude usage ──────────────────────────────────╮╭ codex usage ───────────────────────────────────╮╭ pi usage ──────────────────────────────── mini ╮",
                "│ 5h      ████░░░░  50%         ! 1h 0m  ↻ 4h 0m ││ week    ░░░░░░░░   0%                   ↻ done ││ 24h     3.6k tokens                            │",
                "│ week    ███░░░░░  41%                 ↻ 2d 18h ││ resets  1 to use                               ││ week    47.7M tokens                           │",
                "│ fable   ███████░  88%      ! 13h 49m  ↻ 2d 18h ││ spend limit reached                            ││                                                │",
                "│ credits ███░░░░░  38%          $7.65 of $20.00 ││                                                ││                                                │",
                "╰────────────────────────────────────────────────╯╰────────────────────────────────────────────────╯╰────────────────────────────────────────────────╯",
            ]
            .map(|l: &str| l.to_string())
        );
        // Keep resets inline and wrap only warnings and details that need the space.
        assert_eq!(
            screen(&mut app, 100, 10),
            [
                "╭ claude usage ─────────────────╮╭ codex usage ───────────────────╮╭ pi usage ─────────────── mini ╮",
                "│ 5h      ██░░  50%     ↻ 4h 0m ││ week ░░░░░░░   0%      ↻ done  ││ 24h     3.6k tokens           │",
                "│                limit in 1h 0m ││ resets  1 to use               ││ week    47.7M tokens          │",
                "│ week    ██░░  41%    ↻ 2d 18h ││ spend limit reached            ││                               │",
                "│ fable   ████  88%    ↻ 2d 18h ││                                ││                               │",
                "│              limit in 13h 49m ││                                ││                               │",
                "│ credits ██░░  38%             ││                                ││                               │",
                "│               $7.65 of $20.00 ││                                ││                               │",
                "│                               ││                                ││                               │",
                "╰───────────────────────────────╯╰────────────────────────────────╯╰───────────────────────────────╯",
            ]
            .map(|l: &str| l.to_string())
        );
        // With even less room the times go under each bar.
        assert_eq!(
            screen(&mut app, 80, 10),
            [
                "╭ claude usage ───────────╮╭ codex usage ───────────╮╭ pi usage ───────── mini ╮",
                "│ 5h      ██░░  50%       ││ week ░░░░░░░   0%      ││ 24h     3.6k tokens     │",
                "│        ! 1h 0m  ↻ 4h 0m ││                 ↻ done ││ week    47.7M tokens    │",
                "│ week    ██░░  41%       ││ resets  1 to use       ││                         │",
                "│                ↻ 2d 18h ││ spend limit reached    ││                         │",
                "│ fable   ████  88%       ││                        ││                         │",
                "│     ! 13h 49m  ↻ 2d 18h ││                        ││                         │",
                "│ credits ██░░  38%       ││                        ││                         │",
                "│         $7.65 of $20.00 ││                        ││                         │",
                "╰─────────────────────────╯╰────────────────────────╯╰─────────────────────────╯",
            ]
            .map(|l: &str| l.to_string())
        );
        // When a box cannot hold a bar: one box, each line with its agent's name.
        assert_eq!(
            screen(&mut app, 50, 12),
            [
                "╭ usage ─────────────────────────────────── mini ╮",
                "│ claude 5h      ██░░  50%      ! 1h 0m  ↻ 4h 0m │",
                "│        week    ██░░  41%              ↻ 2d 18h │",
                "│        fable   ████  88%   ! 13h 49m  ↻ 2d 18h │",
                "│        credits ██░░  38%       $7.65 of $20.00 │",
                "│ codex  week    ░░░░   0%                ↻ done │",
                "│        resets  1 to use                        │",
                "│        spend limit reached                     │",
                "│ pi     24h     3.6k tokens                     │",
                "│        week    47.7M tokens                    │",
                "│                                                │",
                "╰────────────────────────────────────────────────╯",
            ]
            .map(|l: &str| l.to_string())
        );
        // Two short labels leave room for a longer bar and both reset times.
        let mut compact = app.usage.clone();
        compact[0].1.as_mut().unwrap().windows = vec![window(300, 58.0, 120), window(10080, 53.0, 106 * 60)];
        let boxes = usage_boxes(&compact, 100, now);
        assert_eq!(
            boxes[0].1.iter().map(Line::to_string).collect::<Vec<_>>(),
            ["5h   ████░░░  58%     ↻ 2h 0m", "week ████░░░  53%    ↻ 4d 10h", "               limit in 2d 6h"]
        );
        app.usage.push(("new", None));
        let four = screen(&mut app, 320, 9).join("\n");
        assert!(four.contains("╭ new usage ─") && four.contains("│ no limits read yet"), "{four}");
        // j and k leave it for the panel beside it.
        let mut app = App::new("mini", &[Panel::Routines, Panel::Usage], &[]);
        app.usage_read = Some(std::time::Instant::now());
        app.press(Key::Tab(false));
        assert_eq!(app.focus, 1);
        assert_eq!(app.press(Key::Enter), None);
        app.press(Key::Up);
        assert_eq!(app.focus, 0);
    }
}
