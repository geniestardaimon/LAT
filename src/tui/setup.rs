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
const FIELD_COUNT: usize = 14;
const LABEL_WIDTH: usize = 16;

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
    pub active: usize,
    pub cursor: usize,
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
            active: 0,
            cursor: 0,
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
            _ => "",
        }
    }

    fn is_text(&self, index: usize) -> bool {
        !matches!(index, 1 | 12 | START_FIELD)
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
            _ => None,
        }
    }

    pub fn select(&mut self, index: usize) {
        self.active = index.min(START_FIELD);
        self.cursor = if self.is_text(self.active) {
            self.text(self.active).len()
        } else {
            0
        };
    }

    pub fn next(&mut self) {
        let next = (self.active + 1) % FIELD_COUNT;
        self.select(next);
    }

    pub fn previous(&mut self) {
        let previous = (self.active + FIELD_COUNT - 1) % FIELD_COUNT;
        self.select(previous);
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
                if matches!(self.active, 1 | 12) {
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
    } else if index == START_FIELD {
        "[ start the run ]".to_owned()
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

fn truncate(raw: &str, width: usize) -> String {
    let mut chars: Vec<char> = raw.chars().take(width).collect();
    if raw.chars().count() > width && !chars.is_empty() {
        let last = chars.len() - 1;
        chars[last] = '…';
    }
    chars.into_iter().collect()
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
                "LAoST ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!("{}  interactive setup", crate::VERSION)),
        ]),
        Line::from(Span::styled(
            "step 1/3 - describe the run; the authorization check comes next",
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .block(Block::default().borders(Borders::ALL).title(" run setup "));
    frame.render_widget(header, chunks[0]);

    let value_width = (area.width as usize).saturating_sub(LABEL_WIDTH + 6);
    let mut lines = Vec::with_capacity(FIELD_COUNT);
    for index in 0..FIELD_COUNT {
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
                Span::styled(format!(" {value}"), value_style),
            ])
        };
        lines.push(line);
    }

    let form_block =
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" parameters "));
    frame.render_widget(form_block, chunks[1]);

    let hints = Paragraph::new(vec![
        Line::from(Span::styled(
            "tab/up/down move   space toggle   enter next   ctrl+s start",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "ctrl+o save profile   ctrl+p profiles   ctrl+h history   esc quit",
            Style::default().fg(Color::DarkGray),
        )),
    ]);
    frame.render_widget(hints, chunks[2]);

    if let Some(message) = &form.message {
        let text = Paragraph::new(message.as_str()).style(Style::default().fg(Color::Red));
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
