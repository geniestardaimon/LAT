use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::cli::Cli;
use crate::engine::{self, Config};
use crate::form::{self, FormData, Profiles, RunRecord};
use crate::guard::{self, Target};
use crate::metrics::Summary;
use crate::report;
use crate::threshold::{self, Check};

use super::dashboard;
use super::results;
use super::setup::{self, FormState, START_FIELD};

const MIN_WIDTH: u16 = 60;
const MIN_HEIGHT: u16 = 22;
const MIN_RUN_HEIGHT: u16 = 26;

pub struct Outcome {
    pub target: Target,
    pub cfg: Arc<Config>,
    pub summary: Summary,
    pub form: FormData,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Setup,
    Profiles,
    History,
    Confirm,
    SaveProfile,
    Running,
    Results,
}

struct PendingRun {
    target: Target,
    cfg: Arc<Config>,
    form: FormData,
}

struct Run {
    target: Target,
    cfg: Arc<Config>,
    form: FormData,
    deadline: Instant,
    progress: watch::Receiver<Summary>,
    handle: JoinHandle<Result<Summary>>,
    live: Summary,
    trend: Vec<f64>,
    started_unix: u64,
}

struct App {
    screen: Screen,
    form: FormState,
    profiles: Profiles,
    runs: Vec<RunRecord>,
    list_index: usize,
    confirm_input: String,
    save_name: String,
    pending: Option<PendingRun>,
    run: Option<Run>,
    outcome: Option<Outcome>,
    checks: Vec<Check>,
    message: Option<String>,
    delete_arm: Option<String>,
    quit: bool,
}

pub async fn run(cli: Cli, checks: Vec<Check>) -> Result<Option<Outcome>> {
    let app = App::new(cli, checks);
    let mut terminal = ratatui::init();
    let result = app.event_loop(&mut terminal).await;
    ratatui::restore();
    result
}

impl App {
    fn new(cli: Cli, checks: Vec<Check>) -> Self {
        Self {
            screen: Screen::Setup,
            form: FormState::new(&FormData::from_cli(&cli)),
            profiles: form::load_profiles(),
            runs: Vec::new(),
            list_index: 0,
            confirm_input: String::new(),
            save_name: String::new(),
            pending: None,
            run: None,
            outcome: None,
            checks,
            message: None,
            delete_arm: None,
            quit: false,
        }
    }

    async fn event_loop(
        mut self,
        terminal: &mut ratatui::DefaultTerminal,
    ) -> Result<Option<Outcome>> {
        loop {
            self.poll_run().await;
            if self.screen == Screen::Setup {
                // The setup form owns the status line; keep it in sync with
                // actions taken on other screens (profile load, save errors).
                self.form.message = self.message.clone();
            }
            while event::poll(Duration::ZERO)? {
                if let Event::Key(key) = event::read()? {
                    if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                        self.handle_key(key);
                    }
                }
            }
            terminal.draw(|frame| self.draw(frame))?;
            if self.quit {
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        Ok(self.outcome.take())
    }

    fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match self.screen {
            Screen::Setup => self.setup_key(key, ctrl),
            Screen::Profiles => self.list_key(key, ctrl, true),
            Screen::History => self.list_key(key, ctrl, false),
            Screen::Confirm => self.confirm_key(key, ctrl),
            Screen::SaveProfile => self.save_key(key, ctrl),
            Screen::Running => self.running_key(key),
            Screen::Results => self.results_key(key),
        }
    }

    fn setup_key(&mut self, key: KeyEvent, ctrl: bool) {
        if ctrl {
            match key.code {
                KeyCode::Char('s') => {
                    self.start();
                    return;
                }
                KeyCode::Char('o') => {
                    self.save_name.clear();
                    self.screen = Screen::SaveProfile;
                    return;
                }
                KeyCode::Char('p') => {
                    self.reload_profiles();
                    self.list_index = 0;
                    self.screen = Screen::Profiles;
                    return;
                }
                KeyCode::Char('h') => {
                    self.reload_runs();
                    self.list_index = 0;
                    self.screen = Screen::History;
                    return;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Esc => self.quit = true,
            KeyCode::Tab | KeyCode::Down => self.form.next(),
            KeyCode::BackTab | KeyCode::Up => self.form.previous(),
            KeyCode::Enter => {
                if self.form.active == START_FIELD {
                    self.start();
                } else {
                    self.form.next();
                }
            }
            KeyCode::PageDown => self.form.switch_page(1),
            KeyCode::PageUp => self.form.switch_page(0),
            KeyCode::Char(' ') if matches!(self.form.active, 1 | 12 | 15 | 16 | 23) => {
                self.form.toggle_active()
            }
            _ => self.form.handle_key(key),
        }
    }

    fn list_key(&mut self, key: KeyEvent, ctrl: bool, profiles: bool) {
        let len = if profiles {
            self.profiles.profiles.len()
        } else {
            self.runs.len()
        };

        match key.code {
            KeyCode::Esc => self.screen = Screen::Setup,
            KeyCode::Up | KeyCode::Char('k') if !ctrl => {
                self.list_index = self.list_index.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') if !ctrl => {
                if len > 0 {
                    self.list_index = (self.list_index + 1).min(len - 1);
                }
            }
            KeyCode::Enter => self.load_selected(profiles, false),
            KeyCode::Char('r') if !profiles && !ctrl => self.load_selected(false, true),
            KeyCode::Char('d') if profiles && !ctrl => {
                let Some(name) = self.profiles.profiles.keys().nth(self.list_index).cloned() else {
                    self.message = Some("no saved profiles yet".to_owned());
                    return;
                };
                if self.delete_arm.as_deref() == Some(name.as_str()) {
                    self.profiles.profiles.remove(&name);
                    self.delete_arm = None;
                    match form::save_profiles(&self.profiles) {
                        Ok(()) => {
                            self.message = Some(format!("deleted profile '{name}'"));
                            self.reload_profiles();
                        }
                        Err(err) => self.message = Some(format!("delete failed: {err:#}")),
                    }
                } else {
                    self.delete_arm = Some(name.clone());
                    self.message = Some(format!("press d again to delete '{name}'"));
                }
            }
            _ => {
                self.delete_arm = None;
            }
        }
    }

    fn load_selected(&mut self, profiles: bool, start: bool) {
        if profiles {
            let name = self.profiles.profiles.keys().nth(self.list_index).cloned();
            let Some(name) = name else {
                self.message = Some("no saved profiles yet".to_owned());
                return;
            };
            if let Some(data) = self.profiles.profiles.get(&name) {
                self.form = FormState::new(data);
                self.screen = Screen::Setup;
                self.message = Some(format!("loaded profile '{name}'"));
            }
        } else {
            let Some(record) = self.runs.get(self.list_index).cloned() else {
                self.message = Some("no archived runs yet".to_owned());
                return;
            };
            self.form = FormState::new(&record.config);
            self.screen = Screen::Setup;
            self.message = Some(format!(
                "loaded run from {} ({:.0} req/s, p99 {:.1} ms)",
                record.target, record.rps, record.p99_ms
            ));
            if start {
                self.start();
            }
        }
    }

    fn confirm_key(&mut self, key: KeyEvent, ctrl: bool) {
        if ctrl && key.code == KeyCode::Char('c') {
            self.pending = None;
            self.confirm_input.clear();
            self.screen = Screen::Setup;
            self.message = Some("authorization cancelled".to_owned());
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.pending = None;
                self.confirm_input.clear();
                self.screen = Screen::Setup;
                self.message = Some("authorization cancelled".to_owned());
            }
            KeyCode::Enter => {
                let Some(pending) = self.pending.take() else {
                    self.screen = Screen::Setup;
                    return;
                };
                if self.confirm_input.trim() == pending.target.host {
                    self.confirm_input.clear();
                    self.launch(pending.target, pending.cfg, pending.form);
                } else {
                    self.message = Some(format!(
                        "authorization not confirmed: type '{}' exactly",
                        pending.target.host
                    ));
                    self.confirm_input.clear();
                    self.pending = Some(pending);
                }
            }
            KeyCode::Backspace => {
                self.confirm_input.pop();
            }
            KeyCode::Char(ch) if !ctrl => self.confirm_input.push(ch),
            _ => {}
        }
    }

    fn save_key(&mut self, key: KeyEvent, ctrl: bool) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::Setup,
            KeyCode::Enter => {
                let name = self.save_name.trim().to_owned();
                if name.is_empty() {
                    self.message = Some("profile name cannot be empty".to_owned());
                    return;
                }
                let data = match self.form.to_data() {
                    Ok(data) => data,
                    Err(err) => {
                        self.message = Some(format!("{err:#}"));
                        return;
                    }
                };
                if self.profiles.profiles.contains_key(&name) {
                    self.message = Some(format!(
                        "profile '{name}' already exists; choose another name"
                    ));
                    return;
                }
                let (data, removed) = data.storage_safe();
                self.profiles.profiles.insert(name.clone(), data);
                match form::save_profiles(&self.profiles) {
                    Ok(()) => {
                        self.message = Some(if removed {
                            format!("saved '{name}' without credentials or secret headers")
                        } else {
                            format!("saved profile '{name}'")
                        });
                        self.screen = Screen::Setup;
                    }
                    Err(err) => self.message = Some(format!("save failed: {err:#}")),
                }
            }
            KeyCode::Backspace => {
                self.save_name.pop();
            }
            KeyCode::Char(ch) if !ctrl => self.save_name.push(ch),
            _ => {}
        }
    }

    fn running_key(&mut self, key: KeyEvent) {
        let stop = matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
            || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL));
        if !stop {
            return;
        }
        if let Some(run) = self.run.as_mut() {
            if run.cfg.interruptible() {
                if let Some(flag) = run.cfg.interrupt.as_ref() {
                    flag.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                self.message =
                    Some("stopping; the partial measurement will be reported".to_owned());
                return;
            }
            run.handle.abort();
        }
        self.screen = Screen::Setup;
        self.message = Some("run stopped before the timer ended".to_owned());
    }

    fn results_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('j') => self.export(true),
            KeyCode::Char('c') => self.export(false),
            KeyCode::Char('r') => self.rerun(),
            KeyCode::Char('n') => {
                self.outcome = None;
                self.form.select(0);
                self.screen = Screen::Setup;
            }
            KeyCode::Char('h') => {
                self.reload_runs();
                self.list_index = 0;
                self.screen = Screen::History;
            }
            _ => {}
        }
    }

    fn start(&mut self) {
        self.message = None;
        match self.prepare() {
            Ok((target, cfg, data)) => {
                let checks = match threshold::parse_all(&form::split_headers(&data.fail_on)) {
                    Ok(checks) => checks,
                    Err(err) => {
                        self.message = Some(format!("{err:#}"));
                        return;
                    }
                };
                self.checks = checks;
                if target.is_local {
                    self.launch(target, cfg, data);
                } else {
                    self.pending = Some(PendingRun {
                        target,
                        cfg,
                        form: data,
                    });
                    self.confirm_input.clear();
                    self.screen = Screen::Confirm;
                }
            }
            Err(err) => self.message = Some(format!("{err:#}")),
        }
    }

    fn prepare(&self) -> Result<(Target, Arc<Config>, FormData)> {
        let data = self.form.to_data()?;
        if data.target.is_empty() {
            bail!("target URL is required");
        }
        let cli = data.to_cli()?;
        let target = guard::validate(&data.target)?;
        guard::enforce_caps(&cli)?;
        let mut cfg = Config::from_cli(&cli, &target)?;
        if cfg.interruptible() {
            cfg.interrupt = Some(Arc::new(std::sync::atomic::AtomicBool::new(false)));
        }
        Ok((target, Arc::new(cfg), data))
    }

    fn launch(&mut self, target: Target, cfg: Arc<Config>, data: FormData) {
        let (tx, rx) = watch::channel(Summary::empty());
        let warmup = cfg
            .plan
            .as_ref()
            .map(|plan| plan.warmup)
            .unwrap_or_default();
        let Some(total) = cfg.duration.checked_add(warmup) else {
            self.message = Some("duration is too large".to_owned());
            self.screen = Screen::Setup;
            return;
        };
        let Some(deadline) = Instant::now().checked_add(total) else {
            self.message = Some("duration is too large".to_owned());
            self.screen = Screen::Setup;
            return;
        };
        let engine_cfg = cfg.clone();
        let handle = tokio::spawn(async move { engine::run(engine_cfg, deadline, Some(tx)).await });
        let _ = report::log_run_start(&target, &cfg);
        self.outcome = None;
        self.run = Some(Run {
            target,
            cfg,
            form: data,
            deadline,
            progress: rx,
            handle,
            live: Summary::empty(),
            trend: Vec::new(),
            started_unix: form::now_unix(),
        });
        self.screen = Screen::Running;
        self.message = None;
    }

    async fn poll_run(&mut self) {
        {
            let Some(run) = self.run.as_mut() else {
                return;
            };
            if run.progress.has_changed().unwrap_or(false) {
                run.live = run.progress.borrow_and_update().clone();
                run.trend.push(run.live.rps);
                if run.trend.len() > 120 {
                    run.trend.remove(0);
                }
            }
            if !run.handle.is_finished() {
                return;
            }
        }

        let run = self.run.take().expect("finished run present");
        let Run {
            target,
            cfg,
            form: data,
            deadline: _,
            progress: _,
            handle,
            live: _,
            trend: _,
            started_unix,
        } = run;

        match handle.await {
            Ok(Ok(summary)) => {
                let notes = {
                    let target = target.clone();
                    let cfg = cfg.clone();
                    let summary = summary.clone();
                    let data = data.clone();
                    tokio::task::spawn_blocking(move || {
                        let mut notes = Vec::new();
                        let _ = report::log_run_end(&target, &summary);
                        let mode = cfg.mode_label();
                        let (archived, _) = data.storage_safe();
                        match form::archive_run(target.url.as_str(), &mode, &archived, &summary) {
                            Ok(path) => notes.push(format!(
                                "archived {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            )),
                            Err(err) => notes.push(format!("archive failed: {err:#}")),
                        }
                        if let Some(path) = path_option(&data.json_path) {
                            if path == "-" {
                                notes.push("json '-' is skipped inside the panel".to_owned());
                            } else {
                                match report::write_json(&path, &target, &cfg, &summary) {
                                    Ok(()) => notes.push(format!("json -> {path}")),
                                    Err(err) => notes.push(format!("json failed: {err:#}")),
                                }
                            }
                        }
                        if let Some(path) = path_option(&data.csv_path) {
                            match report::write_csv(&path, &summary) {
                                Ok(()) => notes.push(format!("csv -> {path}")),
                                Err(err) => notes.push(format!("csv failed: {err:#}")),
                            }
                        }
                        if let Some(path) = path_option(&data.html_path) {
                            if path == "-" {
                                notes.push("html '-' is skipped inside the panel".to_owned());
                            } else {
                                match report::write_html(&path, &target, &cfg, &summary) {
                                    Ok(()) => notes.push(format!("html -> {path}")),
                                    Err(err) => notes.push(format!("html failed: {err:#}")),
                                }
                            }
                        }
                        if let Some(path) = path_option(&data.baseline) {
                            match report::compare_baseline(&path, &summary) {
                                Ok(lines) => notes.extend(lines),
                                Err(err) => notes.push(format!("baseline failed: {err:#}")),
                            }
                        }
                        if summary.dropped > 0 {
                            notes.push(format!("{} scheduled requests dropped", summary.dropped));
                        }
                        notes
                    })
                    .await
                    .unwrap_or_else(|err| vec![format!("finalize failed: {err}")])
                };
                let _ = started_unix;

                self.outcome = Some(Outcome {
                    target,
                    cfg,
                    summary,
                    form: data,
                    checks: self.checks.clone(),
                });
                self.message = Some(notes.join("   "));
                self.screen = Screen::Results;
            }
            Ok(Err(err)) => {
                self.message = Some(format!("run failed: {err:#}"));
                self.screen = Screen::Setup;
            }
            Err(err) => {
                self.message = Some(format!("run task failed: {err}"));
                self.screen = Screen::Setup;
            }
        }
    }

    fn export(&mut self, json: bool) {
        let result = {
            let Some(outcome) = self.outcome.as_ref() else {
                return;
            };
            let configured = if json {
                &outcome.form.json_path
            } else {
                &outcome.form.csv_path
            };
            let path = match path_option(configured) {
                Some(path) => path,
                None => {
                    let stamp = form::now_unix();
                    if json {
                        format!("lat-{stamp}-report.json")
                    } else {
                        format!("lat-{stamp}-timeline.csv")
                    }
                }
            };
            if path == "-" {
                self.message = Some("stdout export is not available inside the panel".to_owned());
                return;
            }
            let written = if json {
                report::write_json(&path, &outcome.target, &outcome.cfg, &outcome.summary)
            } else {
                report::write_csv(&path, &outcome.summary)
            };
            (path, written)
        };
        let (path, written) = result;
        self.message = Some(match written {
            Ok(()) => format!("wrote {path}"),
            Err(err) => format!("export failed: {err:#}"),
        });
    }

    fn rerun(&mut self) {
        let Some(outcome) = self.outcome.take() else {
            return;
        };
        self.launch(outcome.target, outcome.cfg, outcome.form);
    }

    fn reload_profiles(&mut self) {
        self.profiles = form::load_profiles();
        self.list_index = self
            .list_index
            .min(self.profiles.profiles.len().saturating_sub(1));
    }

    fn reload_runs(&mut self) {
        self.runs = form::load_runs();
        self.list_index = self.list_index.min(self.runs.len().saturating_sub(1));
    }

    fn breaches(&self) -> Vec<String> {
        match &self.outcome {
            Some(outcome) => threshold::evaluate(&self.checks, &outcome.summary),
            None => Vec::new(),
        }
    }

    fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
            draw_too_small(frame, area);
            return;
        }

        match self.screen {
            Screen::Setup => setup::draw(frame, &self.form),
            Screen::Profiles => {
                setup::draw(frame, &self.form);
                self.draw_profiles(frame);
            }
            Screen::History => {
                setup::draw(frame, &self.form);
                self.draw_history(frame);
            }
            Screen::Confirm => {
                setup::draw(frame, &self.form);
                self.draw_confirm(frame);
            }
            Screen::SaveProfile => {
                setup::draw(frame, &self.form);
                self.draw_save(frame);
            }
            Screen::Running => {
                if area.height < MIN_RUN_HEIGHT {
                    draw_too_small_height(frame, area, MIN_RUN_HEIGHT);
                } else if let Some(run) = &self.run {
                    dashboard::draw(
                        frame,
                        &run.target,
                        &run.cfg,
                        run.deadline,
                        &run.live,
                        &run.trend,
                    );
                }
            }
            Screen::Results => {
                if area.height < MIN_RUN_HEIGHT {
                    draw_too_small_height(frame, area, MIN_RUN_HEIGHT);
                } else if let Some(outcome) = &self.outcome {
                    results::draw(
                        frame,
                        &outcome.target,
                        &outcome.cfg,
                        &outcome.summary,
                        &self.breaches(),
                        self.message.as_deref(),
                    );
                }
            }
        }
    }

    fn draw_profiles(&self, frame: &mut Frame) {
        let mut items: Vec<String> = self
            .profiles
            .profiles
            .iter()
            .map(|(name, data)| {
                format!(
                    "{name}  -  {}  ({} rps, {} conn)",
                    data.target, data.rate, data.concurrency
                )
            })
            .collect();
        if items.is_empty() {
            items.push("no saved profiles".to_owned());
        }
        draw_list(
            frame,
            " profiles ",
            &items,
            self.list_index,
            "enter load   esc back",
        );
    }

    fn draw_history(&self, frame: &mut Frame) {
        let items: Vec<String> = self
            .runs
            .iter()
            .map(|run| {
                format!(
                    "{}  {:.0} req/s  p99 {:.1} ms  errors {}  -  {}",
                    run.target, run.rps, run.p99_ms, run.errors, run.mode
                )
            })
            .collect();
        let items = if items.is_empty() {
            vec!["no archived runs".to_owned()]
        } else {
            items
        };
        draw_list(
            frame,
            " history ",
            &items,
            self.list_index,
            "enter load   r load and run   esc back",
        );
    }

    fn draw_confirm(&self, frame: &mut Frame) {
        let Some(pending) = &self.pending else {
            return;
        };
        let area = frame.area();
        let rect = centered(area, 84.min(area.width), 10);
        frame.render_widget(Clear, rect);
        let host = &pending.target.host;
        let lines = vec![
            Line::from(Span::styled(
                format!("target host '{host}' is not a local address."),
                Style::default().fg(Color::Yellow),
            )),
            Line::from("Only continue if you own this system or hold written authorization."),
            Line::from("Unauthorized load is a denial-of-service attack."),
            Line::from(""),
            Line::from(vec![
                Span::raw("type the host to confirm: "),
                Span::styled(self.confirm_input.clone(), Style::default().fg(Color::Cyan)),
                Span::styled("▏", Style::default().fg(Color::Cyan)),
            ]),
        ];
        let block = Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" authorization required ")
                .title_bottom(" enter confirm   esc cancel "),
        );
        frame.render_widget(block, rect);
    }

    fn draw_save(&self, frame: &mut Frame) {
        let area = frame.area();
        let rect = centered(area, 70.min(area.width), 6);
        frame.render_widget(Clear, rect);
        let lines = vec![Line::from(vec![
            Span::raw("profile name: "),
            Span::styled(self.save_name.clone(), Style::default().fg(Color::Cyan)),
            Span::styled("▏", Style::default().fg(Color::Cyan)),
        ])];
        let block = Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" save profile ")
                .title_bottom(" enter save   esc cancel "),
        );
        frame.render_widget(block, rect);
    }
}

fn draw_list(frame: &mut Frame, title: &str, items: &[String], selected: usize, footer: &str) {
    let area = frame.area();
    let visible = items.len().min(10);
    let height = (visible as u16 + 2).clamp(5, 16);
    let rect = centered(area, 96.min(area.width), height);
    frame.render_widget(Clear, rect);

    let start = if selected >= visible {
        selected + 1 - visible
    } else {
        0
    };
    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(index, item)| {
            let style = if index == selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            Line::from(vec![
                Span::styled(if index == selected { "> " } else { "  " }, style),
                Span::styled(item.clone(), style),
            ])
        })
        .collect();

    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .title_bottom(footer);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn draw_too_small(frame: &mut Frame, area: Rect) {
    let text = Paragraph::new("terminal too small - resize to at least 60x22")
        .style(Style::default().fg(Color::Red));
    frame.render_widget(text, area);
}

fn draw_too_small_height(frame: &mut Frame, area: Rect, height: u16) {
    let text = Paragraph::new(format!(
        "this screen needs at least {} rows - resize the terminal",
        height
    ))
    .style(Style::default().fg(Color::Red));
    frame.render_widget(text, area);
}

fn path_option(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli_for(data: &FormData) -> Cli {
        data.to_cli().unwrap()
    }

    #[test]
    fn missing_target_is_rejected() {
        let seed = FormData {
            target: "http://127.0.0.1:1/".to_owned(),
            ..FormData::default()
        };
        let mut app = App::new(cli_for(&seed), Vec::new());
        app.form = FormState::new(&FormData::default());
        app.start();
        assert_eq!(app.screen, Screen::Setup);
        assert!(app
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("target URL is required"));
    }

    #[test]
    fn public_target_requires_typing_the_host() {
        let data = FormData {
            target: "http://8.8.8.8/".to_owned(),
            duration_s: 1,
            ..FormData::default()
        };
        let mut app = App::new(cli_for(&data), Vec::new());
        app.form = FormState::new(&data);
        app.start();
        assert_eq!(app.screen, Screen::Confirm);

        app.confirm_input = "wrong.example".to_owned();
        app.confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), false);
        assert_eq!(app.screen, Screen::Confirm);
        assert!(app.pending.is_some());
    }

    #[tokio::test]
    async fn local_target_starts_the_run() {
        let data = FormData {
            target: "http://127.0.0.1:1/".to_owned(),
            duration_s: 1,
            ..FormData::default()
        };
        let mut app = App::new(cli_for(&data), Vec::new());
        app.form = FormState::new(&data);
        app.start();
        assert_eq!(app.screen, Screen::Running);
        if let Some(run) = app.run.take() {
            run.handle.abort();
        }
    }
}
