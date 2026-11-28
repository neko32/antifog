//! ratatui viewer: channel grid (the fog) on the left, Fog Report (the clarity) on the right.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use tokio::sync::mpsc;

use crate::core::domain::{ChannelName, ChatMessage};

const PER_CHANNEL: usize = 200;
const PALETTE: [Color; 8] = [
    Color::LightCyan,
    Color::LightMagenta,
    Color::LightYellow,
    Color::LightGreen,
    Color::LightBlue,
    Color::LightRed,
    Color::Cyan,
    Color::Magenta,
];

/// Viewer state, independent of the terminal.
#[derive(Debug)]
pub struct TuiState {
    summary_channel: ChannelName,
    channels: BTreeMap<ChannelName, VecDeque<ChatMessage>>,
    reports: Vec<ChatMessage>,
    /// `None` = follow the latest report.
    selected: Option<usize>,
    scroll: u16,
    total: usize,
}

/// Result of handling a key.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    Continue,
    Quit,
}

impl TuiState {
    #[must_use]
    pub fn new(summary_channel: ChannelName) -> Self {
        Self {
            summary_channel,
            channels: BTreeMap::new(),
            reports: Vec::new(),
            selected: None,
            scroll: 0,
            total: 0,
        }
    }

    pub fn apply(&mut self, m: ChatMessage) {
        if m.channel == self.summary_channel {
            self.reports.push(m);
            if self.selected.is_none() {
                self.scroll = 0;
            }
            return;
        }
        self.total += 1;
        let q = self.channels.entry(m.channel.clone()).or_default();
        q.push_back(m);
        while q.len() > PER_CHANNEL {
            q.pop_front();
        }
    }

    /// Index of the report currently displayed.
    #[must_use]
    pub fn current_report(&self) -> Option<usize> {
        if self.reports.is_empty() {
            None
        } else {
            Some(self.selected.unwrap_or(self.reports.len() - 1))
        }
    }

    pub fn handle_key(&mut self, key: KeyCode) -> KeyOutcome {
        match key {
            KeyCode::Char('q') | KeyCode::Esc => return KeyOutcome::Quit,
            KeyCode::Left => {
                if let Some(i) = self.current_report() {
                    self.selected = Some(i.saturating_sub(1));
                    self.scroll = 0;
                }
            }
            KeyCode::Right => {
                if let Some(i) = self.current_report() {
                    let n = i + 1;
                    self.selected = if n >= self.reports.len() - 1 {
                        None
                    } else {
                        Some(n)
                    };
                    self.scroll = 0;
                }
            }
            KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down => self.scroll = self.scroll.saturating_add(1),
            KeyCode::End | KeyCode::Char('f') => {
                self.selected = None;
                self.scroll = 0;
            }
            _ => {}
        }
        KeyOutcome::Continue
    }
}

fn channel_color(idx: usize) -> Color {
    PALETTE[idx % PALETTE.len()]
}

fn report_line_style(line: &str) -> Style {
    let s = Style::default();
    if line.starts_with("🐱") {
        s.fg(Color::Black).bg(Color::LightYellow).bold()
    } else if line.starts_with('▶') {
        s.fg(Color::White).bold()
    } else if line.starts_with('✅') {
        s.fg(Color::LightGreen).bold()
    } else if line.starts_with('❓') {
        s.fg(Color::Yellow).bold()
    } else if line.starts_with("🔧") {
        s.fg(Color::LightCyan).bold()
    } else if line.starts_with("⚠") {
        s.fg(Color::LightRed).bold()
    } else if line.starts_with("📌") {
        s.fg(Color::LightMagenta).bold()
    } else if line.starts_with("➡") {
        s.fg(Color::LightBlue).bold()
    } else if line.starts_with('ℹ') {
        s.fg(Color::DarkGray)
    } else {
        s.fg(Color::Gray)
    }
}

fn message_line(m: &ChatMessage, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            m.ts.strftime("%H:%M:%S ").to_string(),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(
            format!("{}: ", m.author),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::raw(m.text.as_str().replace('\n', " ")),
    ])
}

/// Picks the tail of messages that fits in `area`, returning lines and the scroll offset
/// needed to bottom-align wrapped text.
fn tail_lines(msgs: &VecDeque<ChatMessage>, color: Color, area: Rect) -> (Vec<Line<'static>>, u16) {
    let width = usize::from(area.width.max(1));
    let height = usize::from(area.height);
    let mut used = 0usize;
    let mut lines = Vec::new();
    for m in msgs.iter().rev() {
        if used >= height {
            break;
        }
        let l = message_line(m, color);
        used += l.width().div_ceil(width).max(1);
        lines.push(l);
    }
    lines.reverse();
    let overflow = u16::try_from(used.saturating_sub(height)).unwrap_or(u16::MAX);
    (lines, overflow)
}

/// Draws the whole UI.
pub fn render(f: &mut Frame, st: &TuiState) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .areas(f.area());

    let title = Line::from(vec![
        Span::styled(
            " 🐱 CATEYE ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightYellow)
                .bold(),
        ),
        Span::styled(
            format!(
                "  fog-of-war monitor │ {} msgs │ {} channels │ {} reports",
                st.total,
                st.channels.len(),
                st.reports.len()
            ),
            Style::default().fg(Color::Gray),
        ),
    ]);
    f.render_widget(Paragraph::new(title), header);

    let [left, right] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(body);
    render_channels(f, st, left);
    render_report(f, st, right);

    f.render_widget(
        Paragraph::new(" q quit · ←/→ prev/next report · ↑/↓ scroll · f follow latest")
            .style(Style::default().fg(Color::DarkGray)),
        footer,
    );
}

fn render_channels(f: &mut Frame, st: &TuiState, area: Rect) {
    let outer = Block::default()
        .title(" 🌫  THE FOG — live channels ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if st.channels.is_empty() {
        f.render_widget(
            Paragraph::new("waiting for messages…").style(Style::default().fg(Color::DarkGray)),
            inner,
        );
        return;
    }
    let n = st.channels.len();
    let cols = if n <= 2 { 1 } else { 2 };
    let rows = n.div_ceil(cols);
    let row_areas = Layout::vertical(vec![Constraint::Fill(1); rows]).split(inner);
    for (i, (name, msgs)) in st.channels.iter().enumerate() {
        let col_areas =
            Layout::horizontal(vec![Constraint::Fill(1); cols]).split(row_areas[i / cols]);
        let cell = col_areas[i % cols];
        let color = channel_color(i);
        let block = Block::default()
            .title(Span::styled(
                format!(" {name} ({}) ", msgs.len()),
                Style::default().fg(color).bold(),
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(color));
        let content = block.inner(cell);
        let (lines, scroll) = tail_lines(msgs, color, content);
        f.render_widget(
            Paragraph::new(lines)
                .block(block)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0)),
            cell,
        );
    }
}

fn render_report(f: &mut Frame, st: &TuiState, area: Rect) {
    let (title, text) = match st.current_report() {
        Some(i) => (
            format!(
                " ☀  #{} — report {}/{}{} ",
                st.summary_channel.as_str(),
                i + 1,
                st.reports.len(),
                if st.selected.is_none() { " (live)" } else { "" }
            ),
            st.reports[i].text.as_str().to_owned(),
        ),
        None => (
            format!(" ☀  #{} ", st.summary_channel.as_str()),
            "Cateye is watching… the first Fog Report will appear here.".to_owned(),
        ),
    };
    let lines: Vec<Line> = text
        .lines()
        .map(|l| Line::styled(l.to_owned(), report_line_style(l)))
        .collect();
    f.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .title(Span::styled(
                        title,
                        Style::default().fg(Color::LightYellow).bold(),
                    ))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Double)
                    .border_style(Style::default().fg(Color::LightYellow)),
            )
            .wrap(Wrap { trim: false })
            .scroll((st.scroll, 0)),
        area,
    );
}

/// Blocking terminal loop. Runs until the user quits or the message source closes.
///
/// # Errors
/// Terminal I/O errors.
pub fn run_loop(mut st: TuiState, mut rx: mpsc::Receiver<ChatMessage>) -> std::io::Result<()> {
    let mut terminal = ratatui::init();
    let result = (|| -> std::io::Result<()> {
        loop {
            while let Ok(m) = rx.try_recv() {
                st.apply(m);
            }
            terminal.draw(|f| render(f, &st))?;
            if event::poll(Duration::from_millis(150))?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
                && st.handle_key(k.code) == KeyOutcome::Quit
            {
                return Ok(());
            }
        }
    })();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::domain::{Author, MessageId, MessageText};
    use jiff::Timestamp;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn msg(id: u64, ch: &str, text: &str) -> ChatMessage {
        ChatMessage {
            id: MessageId(id),
            channel: ChannelName::parse(ch).unwrap(),
            author: Author::parse("bob").unwrap(),
            text: MessageText::parse(text).unwrap(),
            ts: "2026-11-29T14:00:00Z".parse::<Timestamp>().unwrap(),
        }
    }

    fn state() -> TuiState {
        TuiState::new(ChannelName::parse("cateye-summary").unwrap())
    }

    fn screen(st: &TuiState, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| render(f, st)).unwrap();
        let buf = t.backend().buffer().clone();
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                s.push_str(buf[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn empty_state_renders_placeholders() {
        let s = screen(&state(), 100, 20);
        assert!(s.contains("CATEYE"));
        assert!(s.contains("waiting for messages"));
        assert!(s.contains("first Fog Report"));
    }

    #[test]
    fn renders_channels_and_report() {
        let mut st = state();
        for (i, ch) in ["sre", "db-team", "mgmt", "support", "payments"]
            .iter()
            .enumerate()
        {
            st.apply(msg(i as u64 + 1, ch, &format!("hello from {ch}")));
        }
        st.apply(msg(
            10,
            "cateye-summary",
            "🐱 Cateye Fog Report #1 | SEV1\n▶ head\n✅ CONFIRMED FACTS\n  • f\n❓ UNVERIFIED\n🔧 ACTIONS\n⚠️ CONFLICTS\n📌 OPEN\n➡️ NEXT\nℹ️ note",
        ));
        let s = screen(&st, 140, 40);
        assert!(s.contains("#sre"));
        assert!(s.contains("#payments"));
        assert!(s.contains("hello from mgmt"));
        assert!(s.contains("report 1/1 (live)"));
        assert!(s.contains("CONFIRMED FACTS"));
        assert!(s.contains("5 msgs"));
    }

    #[test]
    fn long_channels_are_bottom_aligned() {
        let mut st = state();
        for i in 0..250 {
            st.apply(msg(
                i,
                "sre",
                &format!("message number {i} {}", "x".repeat(i as usize % 40)),
            ));
        }
        assert_eq!(st.channels.values().next().unwrap().len(), PER_CHANNEL);
        let s = screen(&st, 200, 15);
        assert!(s.contains("message number 249"));
        assert!(!s.contains("message number 50 "));
    }

    #[test]
    fn key_navigation() {
        let mut st = state();
        assert_eq!(st.handle_key(KeyCode::Left), KeyOutcome::Continue);
        assert_eq!(st.current_report(), None);
        for i in 0..3 {
            st.apply(msg(i, "cateye-summary", &format!("report {i}")));
        }
        assert_eq!(st.current_report(), Some(2));
        st.handle_key(KeyCode::Left);
        st.handle_key(KeyCode::Left);
        assert_eq!(st.current_report(), Some(0));
        st.handle_key(KeyCode::Left);
        assert_eq!(st.current_report(), Some(0));
        // new report arrives while browsing history: stay on selection
        st.apply(msg(9, "cateye-summary", "report 3"));
        assert_eq!(st.current_report(), Some(0));
        assert!(screen(&st, 100, 20).contains("report 1/4 "));
        st.handle_key(KeyCode::Right);
        assert_eq!(st.current_report(), Some(1));
        st.handle_key(KeyCode::Right);
        st.handle_key(KeyCode::Right);
        assert_eq!(st.current_report(), Some(3));
        st.handle_key(KeyCode::Down);
        st.handle_key(KeyCode::Down);
        st.handle_key(KeyCode::Up);
        assert_eq!(st.scroll, 1);
        st.handle_key(KeyCode::Left);
        st.handle_key(KeyCode::Char('f'));
        assert_eq!(st.current_report(), Some(3));
        st.handle_key(KeyCode::Tab);
        assert_eq!(st.handle_key(KeyCode::Char('q')), KeyOutcome::Quit);
        assert_eq!(st.handle_key(KeyCode::Esc), KeyOutcome::Quit);
    }
}
