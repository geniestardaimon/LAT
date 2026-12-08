use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::engine::Config;
use crate::guard::Target;
use crate::metrics::Summary;

use super::dashboard::{latency_table, throughput_label};

pub fn draw(
    frame: &mut Frame,
    target: &Target,
    cfg: &Config,
    summary: &Summary,
    breaches: &[String],
    message: Option<&str>,
) {
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(10),
        Constraint::Length(3),
        Constraint::Min(4),
        Constraint::Length(2),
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
            Span::raw(format!("{}  run complete", crate::VERSION)),
        ]),
        Line::from(Span::raw(format!(
            "{}   |   {}",
            crate::report::redact_url(target.url.as_str()),
            cfg.mode_label()
        ))),
    ])
    .block(Block::default().borders(Borders::ALL).title(" results "));
    frame.render_widget(header, chunks[0]);

    let counters = Paragraph::new(Line::from(vec![
        Span::styled(
            format!("{:>9.1}", summary.rps),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" req/s   "),
        Span::raw(format!(
            "{} attempted / {} completed / {} ok   ",
            summary.attempted, summary.completed, summary.ok
        )),
        Span::styled(
            format!("{} errors", summary.transport_errors),
            Style::default().fg(if summary.transport_errors == 0 {
                Color::Green
            } else {
                Color::Red
            }),
        ),
        Span::raw(format!(
            "   {:.2}s   {}",
            summary.elapsed_s,
            throughput_label(summary.throughput_mib_s)
        )),
    ]))
    .block(Block::default().borders(Borders::ALL).title(" summary "));
    frame.render_widget(counters, chunks[1]);

    frame.render_widget(latency_table(summary), chunks[2]);

    let status = if summary.status_codes.is_empty() {
        "no responses recorded".to_owned()
    } else {
        summary
            .status_codes
            .iter()
            .map(|(code, count)| format!("{code} = {count}"))
            .collect::<Vec<_>>()
            .join("    ")
    };
    frame.render_widget(
        Paragraph::new(status).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" status codes "),
        ),
        chunks[3],
    );

    let mut threshold_lines = Vec::new();
    if breaches.is_empty() {
        threshold_lines.push(Line::from(Span::styled(
            "all configured thresholds passed",
            Style::default().fg(Color::Green),
        )));
    } else {
        for breach in breaches {
            threshold_lines.push(Line::from(Span::styled(
                format!("breach: {breach}"),
                Style::default().fg(Color::Red),
            )));
        }
    }
    if let Some(message) = message {
        threshold_lines.push(Line::from(Span::styled(
            message.to_owned(),
            Style::default().fg(Color::Yellow),
        )));
    }
    frame.render_widget(
        Paragraph::new(threshold_lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" thresholds & exports "),
        ),
        chunks[4],
    );

    let hints = Paragraph::new(vec![
        Line::from(Span::styled(
            "j save json   c save csv   r run again   n new setup   h history   q quit",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "output paths come from the setup screen; empty paths use lat-report.*",
            Style::default().fg(Color::DarkGray),
        )),
    ]);
    frame.render_widget(hints, chunks[5]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Mode;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::time::Duration;

    #[test]
    fn renders_threshold_breaches() {
        let target = Target {
            url: "http://127.0.0.1:1/".parse().unwrap(),
            host: "127.0.0.1".to_owned(),
            is_local: true,
            is_loopback: true,
            addrs: Vec::new(),
        };
        let cfg = Config {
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
        };
        let backend = TestBackend::new(110, 34);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    &target,
                    &cfg,
                    &Summary::empty(),
                    &["p99 900.00 ms exceeds the 500.00 ms limit".to_owned()],
                    Some("wrote lat-report.json"),
                )
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("run complete"));
        assert!(text.contains("breach"));
        assert!(text.contains("wrote"));
    }
}
