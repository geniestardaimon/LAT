mod app;
pub mod dashboard;
mod results;
mod setup;

use std::time::Instant;

use ratatui::Frame;

use crate::engine::Config;
use crate::guard::Target;
use crate::metrics::Summary;

pub use app::{run, Outcome};

pub fn draw_dashboard(
    frame: &mut Frame,
    target: &Target,
    cfg: &Config,
    deadline: Instant,
    summary: &Summary,
    trend: &[f64],
) {
    dashboard::draw(frame, target, cfg, deadline, summary, trend);
}
