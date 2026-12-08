use std::time::Instant;

use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, Paragraph, Row, Table};
use ratatui::Frame;

use crate::engine::Config;
use crate::guard::Target;
use crate::metrics::{Percentiles, Summary};

pub fn draw(
    frame: &mut Frame,
    target: &Target,
    cfg: &Config,
    deadline: Instant,
    summary: &Summary,
    trend: &[f64],
) {
    let chunks = Layout::vertical([
        Constraint::Length(4),
        Constraint::Length(3),
        Constraint::Length(10),
        Constraint::Length(5),
        Constraint::Length(3),
        Constraint::Min(2),
    ])
    .split(frame.area());

    let header = Paragraph::new(vec![
        Line::from(vec![
            Span::styled(
                "LAT ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!("{}  authorized load analysis", crate::VERSION)),
        ]),
        Line::from(vec![
            Span::raw(format!(
                "target {}   |   {}   |   {}",
                crate::report::redact_url(target.url.as_str()),
                cfg.mode_label(),
                cfg.protocol_label()
            )),
            Span::styled(
                if cfg.tls.insecure {
                    "   |   TLS: INSECURE"
                } else {
                    ""
                },
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            "q or ctrl-c stops the run  |  the report opens when the timer ends",
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .block(Block::default().borders(Borders::ALL).title(" session "));
    frame.render_widget(header, chunks[0]);

    let counters = Paragraph::new(Line::from(vec![
        Span::styled(
            format!("{:>9.1}", summary.rps),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" req/s     "),
        Span::styled(
            format!("{:>9}", summary.completed),
            Style::default().fg(Color::LightGreen),
        ),
        Span::raw(" completed     "),
        Span::styled(
            format!("{:>5}", summary.transport_errors),
            Style::default().fg(if summary.transport_errors == 0 {
                Color::Green
            } else {
                Color::Red
            }),
        ),
        Span::raw(" errors     "),
        Span::raw(format!(
            "{:>10}",
            throughput_label(summary.throughput_mib_s)
        )),
    ]))
    .block(Block::default().borders(Borders::ALL).title(" live "));
    frame.render_widget(counters, chunks[1]);

    frame.render_widget(latency_table(summary), chunks[2]);

    let status = if summary.status_codes.is_empty() {
        "no responses recorded yet".to_owned()
    } else {
        summary
            .status_codes
            .iter()
            .map(|(code, count)| format!("{code} = {count}"))
            .collect::<Vec<_>>()
            .join("    ")
    };
    let status = Paragraph::new(status).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" status codes "),
    );
    frame.render_widget(status, chunks[3]);

    let total = cfg.duration.as_secs_f64().max(1e-9);
    let elapsed = summary.elapsed_s;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(" progress "))
        .gauge_style(Style::default().fg(Color::Cyan))
        .ratio((elapsed / total).clamp(0.0, 1.0))
        .label(format!(
            "{elapsed:.1}s / {total:.1}s   remaining {:.1}s",
            remaining.as_secs_f64()
        ));
    frame.render_widget(gauge, chunks[4]);

    let hints = ratatui::widgets::Sparkline::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" trend (req/s) "),
        )
        .data(trend.iter().map(|value| *value as u64))
        .style(Style::default().fg(Color::Green));
    frame.render_widget(hints, chunks[5]);
}

pub(crate) fn latency_table(summary: &Summary) -> Table<'static> {
    let header = Row::new(vec![
        "metric", "p50", "p90", "p99", "p99.9", "min", "mean", "stdev", "max",
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));

    let rows = vec![
        row("total", &summary.latency_ms),
        row("ttfb", &summary.ttfb_ms),
        row("corrected", &summary.corrected_ms),
    ];

    Table::new(rows, [Constraint::Length(11); 9])
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" latency (ms) "),
        )
}

fn row(label: &'static str, p: &Percentiles) -> Row<'static> {
    let cell = |value: f64| format!("{value:.2}");
    Row::new(vec![
        label.to_owned(),
        cell(p.p50),
        cell(p.p90),
        cell(p.p99),
        cell(p.p999),
        cell(p.min),
        cell(p.mean),
        cell(p.stdev),
        cell(p.max),
    ])
}

pub(crate) fn throughput_label(mib_per_second: f64) -> String {
    if mib_per_second >= 1.0 {
        format!("{mib_per_second:.2} MiB/s")
    } else if mib_per_second * 1024.0 >= 1.0 {
        format!("{:.1} KiB/s", mib_per_second * 1024.0)
    } else {
        format!("{:.0} B/s", mib_per_second * 1_048_576.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Mode;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::time::Duration;

    fn target() -> Target {
        Target {
            url: "http://127.0.0.1:1/".parse().unwrap(),
            host: "127.0.0.1".to_owned(),
            is_local: true,
            is_loopback: true,
            addrs: Vec::new(),
        }
    }

    fn cfg() -> Config {
        Config {
            uri: "http://127.0.0.1:1/".parse().unwrap(),
            method: hyper::Method::GET,
            headers: Vec::new(),
            base_headers: hyper::HeaderMap::new(),
            auth_value: None,
            body: bytes::Bytes::new(),
            timeout: Duration::from_secs(1),
            duration: Duration::from_secs(5),
            started_unix: 0,
            mode: Mode::Closed { concurrency: 1 },
            plan: None,
            http2_only: false,
            tls: crate::engine::TlsSettings::default(),
            proxy: None,
            auth: None,
            cookies: None,
            pinned: Vec::new(),
            ndjson: None,
            prometheus: None,
            prometheus_token: None,
            transport: crate::cli::Transport::Hyper,
            interrupt: None,
            poisson: false,
            slo: None,
            ws: false,
            ws_message: "ping".to_owned(),
            sse: false,
            agents: Vec::new(),
            agent_tokens: Vec::new(),
            agent_fingerprints: Vec::new(),
        }
    }

    fn render(summary: &Summary) -> String {
        let trend = vec![10.0, 20.0, 15.0, 25.0];
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        terminal
            .draw(|frame| draw(frame, &target(), &cfg(), deadline, summary, &trend))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn renders_the_initial_state() {
        let text = render(&Summary::empty());
        assert!(text.contains("LAT"), "panel header missing");
        assert!(text.contains("req/s"), "rate field missing");
        assert!(text.contains("latency (ms)"), "latency block missing");
        assert!(text.contains("progress"), "progress block missing");
    }

    #[test]
    fn renders_a_finished_summary() {
        let mut summary = Summary::empty();
        summary.completed = 12;
        summary.status_codes.insert("200".to_owned(), 12);
        let text = render(&summary);
        assert!(text.contains("status codes"), "status block missing");
        assert!(text.contains("corrected"), "corrected latency row missing");
    }
}
