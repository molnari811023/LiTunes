#![allow(dead_code)]

//! Small in-process log buffer + progress state for the TUI bottom bar.
//!
//! Background tasks call [`info`], [`warn`], [`error`] and [`progress`]; the
//! event loop drains the channel once per tick and renders the last few lines
//! in the bottom bar, or the whole buffer in the full-screen view (F12).
//!
//! There is intentionally no `tracing` dependency: a bounded ring buffer is
//! enough for the TUI and keeps the crate graph small.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::SystemTime;

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

/// Default ring-buffer capacity: enough history for a long backup, but small.
pub const DEFAULT_CAPACITY: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Debug, Level::Info, Level::Warn, Level::Error];

    pub fn short(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }

    pub fn color(self) -> Color {
        match self {
            Level::Debug => Color::DarkGray,
            Level::Info => Color::Gray,
            Level::Warn => Color::Yellow,
            Level::Error => Color::Red,
        }
    }

    /// `true` when a line of this level passes a `min` filter.
    pub fn allows(self, min: Level) -> bool {
        self >= min
    }

    pub fn badge(self) -> &'static str {
        match self {
            Level::Debug => "ALL",
            Level::Info => "INFO+",
            Level::Warn => "WARN+",
            Level::Error => "ERROR",
        }
    }
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub at: SystemTime,
    pub level: Level,
    pub source: String,
    pub text: String,
}

impl LogLine {
    pub fn new(level: Level, source: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            at: SystemTime::now(),
            level,
            source: source.into(),
            text: text.into(),
        }
    }

    pub fn stamp(&self) -> String {
        format_hms(self.at)
    }

    /// Pre-formatted, owned line for ratatui (single-line, for the compact bottom bar).
    pub fn render(&self) -> Line<'static> {
        let source: String = self.source.chars().take(8).collect();
        let flat: String = self.text.replace('\r', "").replace('\n', " · ");
        Line::from(vec![
            Span::styled(
                format!("{} ", self.stamp()),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(
                format!("{:<5} ", self.level.short()),
                Style::default().fg(self.level.color()),
            ),
            Span::styled(format!("{source:<8} "), Style::default().fg(Color::Cyan)),
            Span::raw(flat),
        ])
    }

    /// Pre-wrapped visual lines for the full-screen log viewer so scrolling by
    /// visual row always reaches the newest line at the bottom.
    pub fn render_wrapped(&self, max_width: usize) -> Vec<Line<'static>> {
        // Prefix is "HH:MM:SS LEVEL SOURCE   " = 9 + 6 + 9 = 24 cells.
        const PREFIX_W: usize = 24;
        let source: String = self.source.chars().take(8).collect();
        let content_w = max_width.saturating_sub(PREFIX_W).max(16);
        let mut out = Vec::new();
        let raw_lines: Vec<&str> = self
            .text
            .split('\n')
            .map(|s| s.trim_end_matches('\r'))
            .filter(|s| !s.is_empty())
            .collect();
        let raw_lines = if raw_lines.is_empty() { vec![""] } else { raw_lines };

        let mut first = true;
        for segment in raw_lines {
            let chars: Vec<char> = segment.chars().collect();
            let mut idx = 0usize;
            loop {
                let end = (idx + content_w).min(chars.len());
                let chunk: String = chars[idx..end].iter().collect();
                if first {
                    out.push(Line::from(vec![
                        Span::styled(
                            format!("{} ", self.stamp()),
                            Style::default().fg(Color::DarkGray),
                        ),
                        Span::styled(
                            format!("{:<5} ", self.level.short()),
                            Style::default().fg(self.level.color()),
                        ),
                        Span::styled(format!("{source:<8} "), Style::default().fg(Color::Cyan)),
                        Span::raw(chunk),
                    ]));
                    first = false;
                } else {
                    out.push(Line::from(vec![
                        Span::raw(" ".repeat(PREFIX_W)),
                        Span::raw(chunk),
                    ]));
                }
                idx = end;
                if idx >= chars.len() {
                    break;
                }
            }
        }
        out
    }
}

/// `HH:MM:SS` in local system timezone.
pub fn format_hms(at: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = at.into();
    dt.format("%H:%M:%S").to_string()
}

#[derive(Debug)]
pub struct LogBuffer {
    lines: VecDeque<LogLine>,
    cap: usize,
}

impl LogBuffer {
    pub fn new(cap: usize) -> Self {
        Self {
            lines: VecDeque::with_capacity(cap.min(256)),
            cap,
        }
    }

    pub fn push(&mut self, line: LogLine) {
        if self.cap == 0 {
            return;
        }
        while self.lines.len() >= self.cap {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = &LogLine> {
        self.lines.iter()
    }

    /// Last `n` lines that pass `min`, oldest first.
    pub fn tail_filtered(&self, min: Level, n: usize) -> Vec<&LogLine> {
        if n == 0 {
            return Vec::new();
        }
        let mut out: Vec<&LogLine> = self
            .lines
            .iter()
            .rev()
            .filter(|line| line.level.allows(min))
            .take(n)
            .collect();
        out.reverse();
        out
    }

    /// A window of `visible` lines, scrolled `scroll` lines up from the end
    /// (0 = newest page). Returns fewer lines when the buffer is short.
    pub fn window_filtered(&self, min: Level, visible: usize, scroll: usize) -> Vec<&LogLine> {
        if visible == 0 {
            return Vec::new();
        }
        let filtered: Vec<&LogLine> = self
            .lines
            .iter()
            .filter(|line| line.level.allows(min))
            .collect();
        let len = filtered.len();
        let max_scroll = len.saturating_sub(visible);
        let scroll = scroll.min(max_scroll);
        let end = len - scroll;
        let start = end.saturating_sub(visible);
        filtered[start..end].to_vec()
    }

    pub fn max_scroll(&self, min: Level, visible: usize) -> usize {
        let len = self.iter().filter(|line| line.level.allows(min)).count();
        len.saturating_sub(visible)
    }

    /// Format all lines passing `min` as plain text (for clipboard copy / bug reports).
    pub fn format_plain(&self, min: Level) -> (usize, String) {
        let mut count = 0usize;
        let mut out = String::new();
        for line in self.iter().filter(|l| l.level.allows(min)) {
            let source: String = line.source.chars().take(8).collect();
            out.push_str(&format!(
                "{} {:<5} {:<8} {}\n",
                line.stamp(),
                line.level.short(),
                source,
                line.text
            ));
            count += 1;
        }
        (count, out)
    }
}

#[derive(Clone, Debug)]
pub struct ProgressUpdate {
    pub task: String,
    pub phase: String,
    pub done: u64,
    pub total: Option<u64>,
    /// Monotonic start, used to animate the spinner.
    pub started_at: std::time::Instant,
}

impl ProgressUpdate {
    pub fn new(task: impl Into<String>, phase: impl Into<String>, done: u64, total: Option<u64>) -> Self {
        Self {
            task: task.into(),
            phase: phase.into(),
            done,
            total,
            started_at: std::time::Instant::now(),
        }
    }

    pub fn indeterminate(task: impl Into<String>, phase: impl Into<String>) -> Self {
        Self::new(task, phase, 0, None)
    }

    pub fn percent(&self) -> Option<u16> {
        let total = self.total?;
        if total == 0 {
            return None;
        }
        Some(((self.done.min(total) * 100) / total) as u16)
    }

    pub fn ratio(&self) -> Option<f64> {
        let total = self.total?;
        if total == 0 {
            return None;
        }
        Some((self.done.min(total) as f64) / (total as f64))
    }

    pub fn summary(&self) -> String {
        match self.percent() {
            Some(pct) => format!("{} {pct}% — {}", self.task, self.phase),
            None => format!("{} — {}", self.task, self.phase),
        }
    }
}

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner_frame(progress: &ProgressUpdate) -> &'static str {
    let ticks = progress.started_at.elapsed().as_millis() / 120;
    SPINNER[(ticks as usize) % SPINNER.len()]
}

/// Try to pull `done/total` or `N%` out of a status line.
pub fn parse_progress(task: &str, line: &str) -> Option<ProgressUpdate> {
    let mut percent = None;
    for token in line.split_whitespace() {
        if let Some(value) = token.strip_suffix('%')
            && let Ok(value) = value.parse::<u16>()
        {
            percent = Some(value.min(100));
        }
    }

    let mut fraction = None;
    for token in line.split(|c: char| c.is_whitespace() || "(),[]".contains(c)) {
        if let Some((done, total)) = token.split_once('/')
            && let (Ok(done), Ok(total)) = (done.parse::<u64>(), total.parse::<u64>())
            && total > 0
        {
            fraction = Some((done.min(total), total));
        }
    }

    if let Some((done, total)) = fraction {
        return Some(ProgressUpdate::new(task, line.trim().to_string(), done, Some(total)));
    }
    percent.map(|pct| {
        ProgressUpdate::new(
            task,
            line.trim().to_string(),
            u64::from(pct),
            Some(100),
        )
    })
}

#[derive(Clone, Debug)]
pub enum LogEvent {
    Line(LogLine),
    Progress(Option<ProgressUpdate>),
}

static SINK: OnceLock<UnboundedSender<LogEvent>> = OnceLock::new();
static LOG_FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();

/// Create the receiver the UI drains. Calling this twice keeps the first sink.
/// Also opens a private (`0600`) rotated session log file in `~/.local/share/litunes/logs/`.
pub fn init() -> UnboundedReceiver<LogEvent> {
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = SINK.set(tx);
    let _ = LOG_FILE.get_or_init(|| litunes_core::report::create_session_log_file("tui").ok());
    rx
}

fn write(level: Level, source: &str, text: impl Into<String>) {
    let Some(tx) = SINK.get() else { return };
    let full = text.into();
    let persist_path = LOG_FILE.get().and_then(|o| o.as_deref());
    let mut emitted = false;
    for part in full.split('\n') {
        let line = part.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let log_line = LogLine::new(level, source, line);
        if let Some(path) = persist_path {
            let formatted = format!(
                "{} {:<5} {:<8} {}",
                log_line.stamp(),
                log_line.level.short(),
                source,
                line
            );
            litunes_core::report::append_log_line(path, &formatted);
        }
        let _ = tx.send(LogEvent::Line(log_line));
        emitted = true;
    }
    if !emitted {
        let log_line = LogLine::new(level, source, full);
        let _ = tx.send(LogEvent::Line(log_line));
    }
}

pub fn debug(source: &str, text: impl Into<String>) {
    write(Level::Debug, source, text);
}

pub fn info(source: &str, text: impl Into<String>) {
    write(Level::Info, source, text);
}

pub fn warn(source: &str, text: impl Into<String>) {
    write(Level::Warn, source, text);
}

pub fn error(source: &str, text: impl Into<String>) {
    write(Level::Error, source, text);
}

pub fn progress(update: ProgressUpdate) {
    let Some(tx) = SINK.get() else { return };
    let _ = tx.send(LogEvent::Progress(Some(update)));
}

pub fn progress_clear() {
    let Some(tx) = SINK.get() else { return };
    let _ = tx.send(LogEvent::Progress(None));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: usize) -> LogLine {
        LogLine::new(Level::Info, "test", format!("line {n}"))
    }

    #[test]
    fn ring_buffer_keeps_capacity_and_order() {
        let mut buf = LogBuffer::new(3);
        for i in 0..5 {
            buf.push(line(i));
        }
        assert_eq!(buf.len(), 3);
        let texts: Vec<_> = buf.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["line 2", "line 3", "line 4"]);
    }

    #[test]
    fn filter_hides_lower_levels() {
        let mut buf = LogBuffer::new(10);
        buf.push(LogLine::new(Level::Debug, "t", "dbg"));
        buf.push(LogLine::new(Level::Info, "t", "inf"));
        buf.push(LogLine::new(Level::Warn, "t", "wrn"));
        buf.push(LogLine::new(Level::Error, "t", "err"));

        let warn_plus: Vec<_> = buf
            .tail_filtered(Level::Warn, 10)
            .into_iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(warn_plus, ["wrn", "err"]);

        let all: Vec<_> = buf
            .tail_filtered(Level::Debug, 10)
            .into_iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(all, ["dbg", "inf", "wrn", "err"]);
    }

    #[test]
    fn tail_returns_newest_in_chronological_order() {
        let mut buf = LogBuffer::new(10);
        for i in 0..6 {
            buf.push(line(i));
        }
        let tail: Vec<_> = buf
            .tail_filtered(Level::Debug, 2)
            .into_iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(tail, ["line 4", "line 5"]);
    }

    #[test]
    fn window_scrolls_from_the_end() {
        let mut buf = LogBuffer::new(10);
        for i in 0..6 {
            buf.push(line(i));
        }
        let last: Vec<_> = buf
            .window_filtered(Level::Debug, 2, 0)
            .into_iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(last, ["line 4", "line 5"]);

        let older: Vec<_> = buf
            .window_filtered(Level::Debug, 2, 2)
            .into_iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(older, ["line 2", "line 3"]);

        // Scrolling past the top clamps instead of panicking.
        let top: Vec<_> = buf
            .window_filtered(Level::Debug, 2, 999)
            .into_iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(top, ["line 0", "line 1"]);
        assert_eq!(buf.max_scroll(Level::Debug, 2), 4);
    }

    #[test]
    fn progress_percent_and_indeterminate() {
        let p = ProgressUpdate::new("Backup", "Copying", 50, Some(100));
        assert_eq!(p.percent(), Some(50));
        assert_eq!(p.ratio(), Some(0.5));
        assert_eq!(p.summary(), "Backup 50% — Copying");

        let p = ProgressUpdate::new("Backup", "Connecting", 0, None);
        assert_eq!(p.percent(), None);
        assert_eq!(p.ratio(), None);
        assert_eq!(p.summary(), "Backup — Connecting");
    }

    #[test]
    fn parse_progress_understands_fractions_and_percent() {
        let p = parse_progress("Backup", "Copying 812/1934 files").unwrap();
        assert_eq!(p.done, 812);
        assert_eq!(p.total, Some(1934));

        let p = parse_progress("Install", "Uploading… 42%").unwrap();
        assert_eq!(p.percent(), Some(42));
        assert_eq!(p.total, Some(100));

        assert!(parse_progress("Backup", "Connecting to device").is_none());
    }

    #[test]
    fn timestamps_are_formatted() {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(3661);
        let expected = chrono::DateTime::<chrono::Local>::from(at)
            .format("%H:%M:%S")
            .to_string();
        assert_eq!(format_hms(at), expected);
    }
}
