#![forbid(unsafe_code)]

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub mod agent;
pub mod capture;
pub mod check;
pub mod cli;
pub mod engine;
pub mod form;
pub mod guard;
pub mod import;
pub mod limits;
pub mod metrics;
pub mod paths;
pub mod prometheus;
pub mod rawio;
pub mod report;
pub mod scenario;
pub mod shard;
pub mod slo;
pub mod sse;
pub mod threshold;
pub mod timefmt;
pub mod tui;
pub mod wsio;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const LONG_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("LAT_COMMIT"), ")");
