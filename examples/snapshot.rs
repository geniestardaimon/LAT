use std::fmt::Write as _;
use std::time::{Duration, Instant};

use clap::Parser;
use laost::cli::Cli;
use laost::engine::Config;
use laost::guard;
use laost::metrics::{summarize, WorkerStats};
use laost::tui::dashboard;
use ratatui::backend::TestBackend;
use ratatui::Terminal;

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse_from([
        "laost",
        "http://127.0.0.1:8099/",
        "--rate",
        "500",
        "-d",
        "30s",
    ]);
    let target = guard::validate(cli.target.as_deref().unwrap_or_default())?;
    let cfg = Config::from_cli(&cli, &target)?;

    let mut stats = WorkerStats::new();
    for index in 0..5_000u64 {
        let latency = Duration::from_micros(420 + (index * 37) % 900);
        let queue = Duration::from_millis(8);
        stats.record_success(200, latency, latency / 2, 512, latency + queue, queue);
    }
    let summary = summarize(stats, Duration::from_secs(10), 0);
    let trend: Vec<f64> = (0..80)
        .map(|index| 470.0 + ((index as f64) / 4.0).sin() * 35.0)
        .collect();

    let mut terminal = Terminal::new(TestBackend::new(100, 30))?;
    terminal.draw(|frame| {
        dashboard::draw(
            frame,
            &target,
            &cfg,
            Instant::now() + Duration::from_secs(20),
            &summary,
            &trend,
        )
    })?;

    let buffer = terminal.backend().buffer();
    let mut lines = Vec::new();
    for y in 0..buffer.area.height {
        let mut line = String::new();
        for x in 0..buffer.area.width {
            line.push_str(buffer.cell((x, y)).map(|cell| cell.symbol()).unwrap_or(" "));
        }
        lines.push(line.trim_end().to_owned());
    }

    std::fs::create_dir_all("docs/assets")?;
    std::fs::write("docs/assets/dashboard.txt", lines.join("\n"))?;

    let mut svg = String::new();
    writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"920\" height=\"510\" viewBox=\"0 0 920 510\">"
    )?;
    writeln!(svg, "<rect width=\"920\" height=\"510\" fill=\"#101418\"/>")?;
    writeln!(
        svg,
        "<g font-family=\"Consolas, Menlo, monospace\" font-size=\"15\" fill=\"#d7dde3\">"
    )?;
    for (index, line) in lines.iter().enumerate() {
        let escaped = line
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        writeln!(
            svg,
            "<text x=\"12\" y=\"{}\" xml:space=\"preserve\">{}</text>",
            24 + index * 16,
            escaped
        )?;
    }
    writeln!(svg, "</g>")?;
    writeln!(svg, "</svg>")?;
    std::fs::write("docs/assets/dashboard.svg", svg)?;
    println!("wrote docs/assets/dashboard.svg");
    Ok(())
}
