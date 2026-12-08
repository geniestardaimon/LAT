use std::fmt::Display;
use std::str::FromStr;

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::form::{FormData, RunMode};

pub const START_FIELD: usize = 13;
const PAGE0: std::ops::RangeInclusive<usize> = 0..=13;
const PAGE1: std::ops::RangeInclusive<usize> = 14..=26;
const LABEL_WIDTH: usize = 20;

#[derive(Debug, Clone)]
pub struct FormState {
    pub target: String,
    pub mode: RunMode,
    pub concurrency: String,
    pub rate: String,
    pub workers: String,
    pub duration_s: String,
    pub method: String,
    pub headers: String,
    pub body: String,
    pub timeout_s: String,
    pub json_path: String,
    pub csv_path: String,
    pub unlimited: bool,
    pub scenario: String,
    pub http2: bool,
    pub insecure: bool,
    pub proxy: String,
    pub ca_cert: String,
    pub client_cert: String,
    pub client_key: String,
    pub bearer: String,
    pub basic: String,
    pub cookie_jar: bool,
    pub html_path: String,
    pub baseline: String,
    pub fail_on: String,
    pub active: usize,
    pub cursor: usize,
    pub page: usize,
    pub message: Option<String>,
}

impl From<&FormData> for FormState {
    fn from(data: &FormData) -> Self {
        Self {
            target: data.target.clone(),
            mode: data.mode,
            concurrency: data.concurrency.to_string(),
            rate: data.rate.to_string(),
            workers: data.workers.to_string(),
            duration_s: data.duration_s.to_string(),
            method: data.method.clone(),
            headers: data.headers.clone(),
            body: data.body.clone(),
            timeout_s: data.timeout_s.to_string(),
            json_path: data.json_path.clone(),
            csv_path: data.csv_path.clone(),
            unlimited: data.unlimited,
            scenario: data.scenario.clone(),
            http2: data.http2,
            insecure: data.insecure,
            proxy: data.proxy.clone(),
            ca_cert: data.ca_cert.clone(),
            client_cert: data.client_cert.clone(),
            client_key: data.client_key.clone(),
            bearer: data.bearer.clone(),
            basic: data.basic.clone(),
            cookie_jar: data.cookie_jar,
            html_path: data.html_path.clone(),
            baseline: data.baseline.clone(),
            fail_on: data.fail_on.clone(),
            active: 0,
            cursor: 0,
            page: 0,
            message: None,
        }
    }
}

impl FormState {
    pub fn new(data: &FormData) -> Self {
        let mut state = Self::from(data);
        state.select(0);
        state
    }

    fn label(index: usize) -> &'static str {
        match index {
            0 => "target URL",
            1 => "mode",
            2 => "concurrency",
            3 => "rate (rps)",
            4 => "workers",
            5 => "duration (s)",
            6 => "method",
            7 => "headers",
            8 => "body",
            9 => "timeout (s)",
            10 => "json report",
            11 => "csv timeline",
            12 => "unlimited",
            14 => "scenario file",
            15 => "http2",
            16 => "insecure TLS",
            17 => "proxy URL",
            18 => "CA certificate",
            19 => "client certificate",
            20 => "client key",
            21 => "bearer token",
            22 => "basic user:pass",
            23 => "cookie jar",
            24 => "html report",
            25 => "baseline json",
            26 => "fail-on limits",
            _ => "",
        }
    }

    fn bounds(&self) -> std::ops::RangeInclusive<usize> {
        if self.page == 0 {
            PAGE0
        } else {
            PAGE1
        }
    }

    fn is_text(&self, index: usize) -> bool {
        !matches!(index, 1 | 12 | 15 | 16 | 23 | START_FIELD)
    }

    fn text(&self, index: usize) -> &str {
        match index {
            0 => &self.target,
            2 => &self.concurrency,
            3 => &self.rate,
            4 => &self.workers,
            5 => &self.duration_s,
            6 => &self.method,
            7 => &self.headers,
            8 => &self.body,
            9 => &self.timeout_s,
            10 => &self.json_path,
            11 => &self.csv_path,
            14 => &self.scenario,
            17 => &self.proxy,
            18 => &self.ca_cert,
            19 => &self.client_cert,
            20 => &self.client_key,
            21 => &self.bearer,
            22 => &self.basic,
            24 => &self.html_path,
            25 => &self.baseline,
            26 => &self.fail_on,
            _ => "",
        }
    }

    fn text_mut(&mut self, index: usize) -> Option<&mut String> {
        match index {
            0 => Some(&mut self.target),
            2 => Some(&mut self.concurrency),
            3 => Some(&mut self.rate),
            4 => Some(&mut self.workers),
            5 => Some(&mut self.duration_s),
            6 => Some(&mut self.method),
            7 => Some(&mut self.headers),
            8 => Some(&mut self.body),
            9 => Some(&mut self.timeout_s),
            10 => Some(&mut self.json_path),
            11 => Some(&mut self.csv_path),
            14 => Some(&mut self.scenario),
            17 => Some(&mut self.proxy),
            18 => Some(&mut self.ca_cert),
            19 => Some(&mut self.client_cert),
            20 => Some(&mut self.client_key),
            21 => Some(&mut self.bearer),
            22 => Some(&mut self.basic),
            24 => Some(&mut self.html_path),
            25 => Some(&mut self.baseline),
            26 => Some(&mut self.fail_on),
            _ => None,
        }
    }

    pub fn select(&mut self, index: usize) {
        let bounds = self.bounds();
        let (start, end) = (*bounds.start(), *bounds.end());
        self.active = index.clamp(start, end);
        self.cursor = if self.is_text(self.active) {
            self.text(self.active).len()
        } else {
            0
        };
    }

    pub fn next(&mut self) {
        let bounds = self.bounds();
        let (start, end) = (*bounds.start(), *bounds.end());
        let next = if self.active >= end {
            start
        } else {
            self.active + 1
        };
        self.select(next);
    }

    pub fn previous(&mut self) {
        let bounds = self.bounds();
        let (start, end) = (*bounds.start(), *bounds.end());
        let previous = if self.active <= start {
            end
        } else {
            self.active - 1
        };
        self.select(previous);
    }

    pub fn switch_page(&mut self, page: usize) {
        self.page = page.min(1);
        let bounds = self.bounds();
        let start = *bounds.start();
        self.select(start);
    }

    fn insert_char(&mut self, ch: char) {
        let cursor = self.cursor.min(self.text(self.active).len());
        if let Some(text) = self.text_mut(self.active) {
            text.insert(cursor, ch);
        }
        self.cursor = cursor + ch.len_utf8();
    }

    fn backspace(&mut self) {
        let cursor = self.cursor.min(self.text(self.active).len());
        let removed = self.text(self.active)[..cursor]
            .char_indices()
            .last()
            .map(|(start, ch)| (start, ch.len_utf8()));
        if let Some((start, len)) = removed {
            if let Some(text) = self.text_mut(self.active) {
                text.replace_range(start..start + len, "");
            }
            self.cursor = start;
        }
    }

    fn delete(&mut self) {
        let cursor = self.cursor.min(self.text(self.active).len());
        let len = self.text(self.active)[cursor..]
            .chars()
            .next()
            .map(char::len_utf8);
        if let Some(len) = len {
            if let Some(text) = self.text_mut(self.active) {
                text.replace_range(cursor..cursor + len, "");
            }
        }
    }

    fn move_left(&mut self) {
        let cursor = self.cursor.min(self.text(self.active).len());
        self.cursor = self.text(self.active)[..cursor]
            .char_indices()
            .last()
            .map(|(start, _)| start)
            .unwrap_or(cursor);
    }

    fn move_right(&mut self) {
        let cursor = self.cursor.min(self.text(self.active).len());
        if let Some(ch) = self.text(self.active)[cursor..].chars().next() {
            self.cursor = cursor + ch.len_utf8();
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return;
        }
        match key.code {
            KeyCode::Char(ch) => {
                if matches!(self.active, 1 | 12 | 15 | 16 | 23) {
                    if ch == ' ' {
                        self.toggle_active();
                    }
                } else if self.is_text(self.active) {
                    self.insert_char(ch);
                }
            }
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => self.move_left(),
            KeyCode::Right => self.move_right(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End if self.is_text(self.active) => {
                self.cursor = self.text(self.active).len();
            }
            _ => {}
        }
    }

    pub fn toggle_active(&mut self) {
        match self.active {
            1 => {
                self.mode = match self.mode {
                    RunMode::Closed => RunMode::Open,
                    RunMode::Open => RunMode::Closed,
                }
            }
            12 => self.unlimited = !self.unlimited,
            15 => self.http2 = !self.http2,
            16 => self.insecure = !self.insecure,
            23 => self.cookie_jar = !self.cookie_jar,
            _ => {}
        }
    }

    pub fn to_data(&self) -> Result<FormData> {
        Ok(FormData {
            target: self.target.trim().to_owned(),
            mode: self.mode,
            concurrency: parse_number(&self.concurrency, "concurrency")?,
            rate: parse_number(&self.rate, "rate")?,
            workers: parse_number(&self.workers, "workers")?,
            duration_s: parse_number(&self.duration_s, "duration")?,
            method: self.method.trim().to_owned(),
            headers: self.headers.trim().to_owned(),
            body: self.body.clone(),
            timeout_s: parse_number(&self.timeout_s, "timeout")?,
            json_path: self.json_path.trim().to_owned(),
            csv_path: self.csv_path.trim().to_owned(),
            unlimited: self.unlimited,
            scenario: self.scenario.trim().to_owned(),
            http2: self.http2,
            insecure: self.insecure,
            proxy: self.proxy.trim().to_owned(),
            ca_cert: self.ca_cert.trim().to_owned(),
            client_cert: self.client_cert.trim().to_owned(),
            client_key: self.client_key.trim().to_owned(),
            bearer: self.bearer.trim().to_owned(),
            basic: self.basic.trim().to_owned(),
            cookie_jar: self.cookie_jar,
            html_path: self.html_path.trim().to_owned(),
            baseline: self.baseline.trim().to_owned(),
            fail_on: self.fail_on.trim().to_owned(),
        })
    }
}

fn parse_number<T>(raw: &str, label: &str) -> Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    raw.trim()
        .parse::<T>()
        .map_err(|err| anyhow::anyhow!("{label} must be a whole number, got '{raw}' ({err})"))
}

fn visible_value(form: &FormState, index: usize, width: usize) -> String {
    let raw = if index == 1 {
        match form.mode {
            RunMode::Closed => "closed-loop (fixed connections)".to_owned(),
            RunMode::Open => "open-loop (fixed request rate)".to_owned(),
        }
    } else if index == 12 {
        if form.unlimited {
            "on - ceilings lifted".to_owned()
        } else {
            "off - safety ceilings apply".to_owned()
        }
    } else if index == 15 {
        toggle_label(form.http2, "http/2 forced", "auto (ALPN-aware)")
    } else if index == 16 {
        toggle_label(
            form.insecure,
            "on - verification disabled",
            "off - verify certificates",
        )
    } else if index == 23 {
        toggle_label(form.cookie_jar, "on", "off")
    } else if index == START_FIELD {
        "[ start the run ]".to_owned()
    } else if matches!(index, 17 | 21 | 22) && form.active != index && !form.text(index).is_empty()
    {
        "******** (set)".to_owned()
    } else {
        form.text(index).to_owned()
    };

    if form.active != index || !form.is_text(index) {
        return truncate(&raw, width);
    }

    let cursor = form.cursor.min(raw.len());
    let before = raw[..cursor].chars().count();
    let start = before.saturating_sub(width.saturating_sub(2));
    let mut chars: Vec<char> = raw.chars().skip(start).take(width).collect();
    let caret = before.saturating_sub(start).min(chars.len());
    chars.insert(caret, '▏');
    chars.into_iter().collect()
}

fn toggle_label(on: bool, yes: &str, no: &str) -> String {
    if on {
        format!("on - {yes}")
    } else {
        format!("off - {no}")
    }
}

fn truncate(raw: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in raw.chars() {
        let cell = ch.width().unwrap_or(0);
        if used + cell > width {
            out.push('…');
            break;
        }
        out.push(ch);
        used += cell;
    }
    out
}

pub fn draw(frame: &mut Frame, form: &FormState) {
    let area = frame.area();
    if area.width < 60 || area.height < 22 {
        let text = Paragraph::new("terminal too small - resize to at least 60x22")
            .style(Style::default().fg(Color::Red));
        frame.render_widget(text, area);
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(16),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(area);

    let header = Paragraph::new(vec![
        Line::from(vec![
            Span::styled(
                "LAT ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!("{}  interactive setup", crate::VERSION)),
        ]),
        Line::from(Span::styled(
            format!(
                "step 1/3 - describe the run; page {}/2 (pgup/pgdn)",
                form.page + 1
            ),
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .block(Block::default().borders(Borders::ALL).title(" run setup "));
    frame.render_widget(header, chunks[0]);

    let value_width = (area.width as usize).saturating_sub(LABEL_WIDTH + 6);
    let mut lines = Vec::with_capacity(PAGE1.end() - PAGE0.start() + 1);
    for index in form.bounds() {
        let label = format!("{:<LABEL_WIDTH$}", FormState::label(index));
        let value = visible_value(form, index, value_width);
        let selected = form.active == index;

        let line = if index == START_FIELD {
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Green)
            };
            Line::from(vec![
                Span::raw(if selected { "> " } else { "  " }),
                Span::styled(format!("{value}   (enter)"), style),
            ])
        } else {
            let label_style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            let value_style = if selected {
                Style::default().fg(Color::White).bg(Color::DarkGray)
            } else {
                Style::default().fg(Color::White)
            };
            Line::from(vec![
                Span::styled(if selected { "> " } else { "  " }, label_style),
                Span::styled(label, label_style),
                Span::styled(format!(" {}", crate::report::sanitize(&value)), value_style),
            ])
        };
        lines.push(line);
    }

    let form_block =
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" parameters "));
    frame.render_widget(form_block, chunks[1]);

    let hints = Paragraph::new(vec![
        Line::from(Span::styled(
            "tab/up/down move   pgup/pgdn page   space toggle   enter next   ctrl+s start",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "ctrl+o save profile   ctrl+p profiles   ctrl+h history   esc quit",
            Style::default().fg(Color::DarkGray),
        )),
    ]);
    frame.render_widget(hints, chunks[2]);

    if let Some(message) = &form.message {
        let text =
            Paragraph::new(crate::report::sanitize(message)).style(Style::default().fg(Color::Red));
        frame.render_widget(text, chunks[3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn form() -> FormState {
        FormState::new(&FormData {
            target: "http://127.0.0.1:8080/".to_owned(),
            ..FormData::default()
        })
    }

    #[test]
    fn truncate_counts_display_cells() {
        assert_eq!(truncate("漢字", 3), "漢…");
        assert_eq!(truncate("abc", 3), "abc");
    }

    fn render(form: &FormState) -> String {
        let backend = TestBackend::new(90, 28);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, form)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn renders_all_fields() {
        let text = render(&form());
        assert!(text.contains("interactive setup"));
        assert!(text.contains("target URL"));
        assert!(text.contains("start the run"));
    }

    #[test]
    fn edits_the_active_field() {
        let mut form = form();
        form.select(0);
        form.cursor = form.target.len();
        form.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(form.target.ends_with('x'));
        form.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert!(!form.target.ends_with('x'));
    }

    #[test]
    fn toggles_mode_and_parses_numbers() {
        let mut form = form();
        form.select(1);
        form.toggle_active();
        assert_eq!(form.mode, RunMode::Open);
        let data = form.to_data().unwrap();
        assert_eq!(data.mode, RunMode::Open);
        assert_eq!(data.duration_s, 10);
    }

    #[test]
    fn rejects_bad_numbers() {
        let mut form = form();
        form.duration_s = "soon".to_owned();
        assert!(form.to_data().is_err());
    }
}
