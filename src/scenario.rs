use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use hyper::Method;
use serde::Deserialize;
use url::Url;

use crate::cli::Cli;
use crate::guard::{Target, MAX_CONCURRENCY, MAX_DURATION, MAX_RATE};

use crate::limits::MAX_FEED_BYTES;
use crate::limits::MAX_FEED_ROWS;

#[derive(Debug, Clone)]
pub struct Stage {
    pub duration: Duration,
    pub target: u64,
}

/// Maximum number of ramp stages a scenario may declare.
use crate::limits::MAX_RAMP_STAGES;

#[derive(Debug, Clone)]
pub struct Ramp {
    pub stages: Vec<Stage>,
    /// Cumulative end instant of every stage, used for the O(log n) lookup.
    boundaries: Vec<Duration>,
}

impl Ramp {
    pub fn new(stages: Vec<Stage>) -> Self {
        let mut boundaries = Vec::with_capacity(stages.len());
        let mut total = Duration::ZERO;
        for stage in &stages {
            total += stage.duration;
            boundaries.push(total);
        }
        Self { stages, boundaries }
    }

    pub fn total(&self) -> Duration {
        self.boundaries.last().copied().unwrap_or_default()
    }

    pub fn target_at(&self, elapsed: Duration) -> u64 {
        let index = self.boundaries.partition_point(|end| *end <= elapsed);
        match self.stages.get(index) {
            Some(stage) => stage.target,
            None => self.stages.last().map(|stage| stage.target).unwrap_or(1),
        }
    }

    pub fn max_target(&self) -> u64 {
        self.stages
            .iter()
            .map(|stage| stage.target)
            .max()
            .unwrap_or(1)
    }
}

#[derive(Debug, Clone)]
pub struct RequestTemplate {
    pub name: String,
    pub method: Method,
    pub uri: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub weight: u32,
    /// Compiled response expectations (None means "accept anything").
    pub expect: Option<crate::check::Compiler>,
    /// Raw threshold expressions evaluated against this step after the run.
    pub thresholds: Vec<String>,
    /// Response values extracted into `${name}` variables for later steps.
    pub captures: Vec<crate::capture::Capture>,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub name: String,
    pub steps: Vec<RequestTemplate>,
    pub think: Duration,
    pub data: Vec<BTreeMap<String, String>>,
    pub ramp: Option<Ramp>,
    pub warmup: Duration,
    /// Parsed once at load time so the hot path never re-parses the target.
    pub base: url::Url,
    /// Running sum of the step weights, so picking a step is a binary search.
    cumulative: Vec<u64>,
}

impl Plan {
    pub fn load(path: &Path, target: &Target, cli: &Cli) -> Result<Self> {
        let metadata = std::fs::metadata(path)
            .with_context(|| format!("could not read scenario {}", path.display()))?;
        if metadata.len() > crate::limits::MAX_SCENARIO_BYTES {
            bail!("scenario {} is larger than 16 MiB", path.display());
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("could not read scenario {}", path.display()))?;
        let base_dir = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let file: ScenarioFile = serde_json::from_str(&raw)
            .with_context(|| format!("invalid scenario JSON in {}", path.display()))?;
        Self::build(file, &base_dir, target, cli)
    }

    fn build(file: ScenarioFile, base_dir: &Path, target: &Target, cli: &Cli) -> Result<Self> {
        if file.steps.is_empty() {
            bail!("scenario needs at least one step");
        }
        if file.steps.len() > crate::limits::MAX_STEPS {
            bail!("scenario has too many steps (limit 1000)");
        }
        let mut base = target.url.clone();
        base.set_query(None);
        base.set_fragment(None);
        if !base.path().ends_with('/') {
            let directory = format!("{}/", base.path());
            base.set_path(&directory);
        }

        let mut steps = Vec::with_capacity(file.steps.len());
        for (index, step) in file.steps.into_iter().enumerate() {
            let weight = step.weight.unwrap_or(1);
            if weight == 0 {
                bail!("step {} has weight 0", index + 1);
            }
            let method = Method::from_bytes(step.method.as_bytes())
                .with_context(|| format!("step {} has an invalid method", index + 1))?;
            let uri = resolve_uri(&base, &step.path)
                .with_context(|| format!("step {} has an invalid path", index + 1))?;
            let name = crate::report::sanitize(
                &step
                    .name
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| format!("step-{}", index + 1)),
            );
            let expect = match step.expect {
                Some(expect) if !expect.is_empty() => Some(
                    expect
                        .compile()
                        .with_context(|| format!("step {name} has an invalid expect block"))?,
                ),
                _ => None,
            };
            for rule in &step.thresholds {
                crate::threshold::parse(rule)
                    .with_context(|| format!("step {name} has an invalid threshold {rule:?}"))?;
            }
            let mut captures = Vec::with_capacity(step.capture.len());
            for (key, spec) in &step.capture {
                captures.push(
                    crate::capture::Capture::compile(key, spec)
                        .with_context(|| format!("step {name} has an invalid capture {key:?}"))?,
                );
            }
            steps.push(RequestTemplate {
                name,
                method,
                uri,
                headers: step.headers.into_iter().collect(),
                body: step.body.unwrap_or_default(),
                weight,
                expect,
                thresholds: step.thresholds,
                captures,
            });
        }
        // Every `${name}` in a path, header or body must be produced by some
        // capture; otherwise it would be sent literally.
        let known: std::collections::BTreeSet<&str> = steps
            .iter()
            .flat_map(|step| step.captures.iter().map(|capture| capture.name.as_str()))
            .collect();
        for step in &steps {
            let mut texts: Vec<&str> = vec![step.uri.as_str(), step.body.as_str()];
            for (_, value) in &step.headers {
                texts.push(value.as_str());
            }
            for text in texts {
                let mut rest = text;
                while let Some(start) = rest.find("${") {
                    let after = &rest[start + 2..];
                    let Some(end) = after.find('}') else {
                        bail!("step {} has an unterminated placeholder", step.name);
                    };
                    let name = &after[..end];
                    if !known.contains(name) {
                        bail!(
                            "step {} uses unknown placeholder ${{{name}}}; no step captures it",
                            step.name
                        );
                    }
                    rest = &after[end + 1..];
                }
            }
        }

        let mut cumulative = Vec::with_capacity(steps.len());
        let mut running = 0u64;
        for step in &steps {
            running = running
                .checked_add(u64::from(step.weight))
                .context("scenario weights overflow")?;
            cumulative.push(running);
        }

        let data = match file.data {
            Some(relative) => {
                let path = resolve_data_path(base_dir, &relative)?;
                load_data(&path)?
            }
            None => Vec::new(),
        };

        let think = file
            .think_time
            .as_deref()
            .map(parse_duration)
            .transpose()?
            .unwrap_or_else(|| Duration::from_millis(file.think_time_ms.unwrap_or(0)));
        let warmup = file
            .warmup
            .as_deref()
            .map(parse_duration)
            .transpose()?
            .unwrap_or(Duration::ZERO);
        if !cli.unlimited && warmup > MAX_DURATION {
            bail!("warmup exceeds the default ceiling of {MAX_DURATION:?}; rerun with --unlimited");
        }

        let ramp = if file.ramp.is_empty() {
            None
        } else {
            Some(build_ramp(&file.ramp, cli)?)
        };

        if let Some(ramp) = &ramp {
            if !cli.unlimited {
                let limit = if cli.rate.is_some() {
                    MAX_RATE
                } else {
                    MAX_CONCURRENCY as u64
                };
                if ramp.max_target() > limit {
                    bail!(
                        "scenario stage target {} exceeds the default ceiling of {limit}; rerun with --unlimited",
                        ramp.max_target()
                    );
                }
                if ramp.total() + warmup > MAX_DURATION {
                    bail!(
                        "scenario duration exceeds the default ceiling of {MAX_DURATION:?}; rerun with --unlimited"
                    );
                }
            }
        }

        Ok(Self {
            name: file.name.unwrap_or_else(|| "scenario".to_owned()),
            steps,
            think,
            data,
            ramp,
            warmup,
            base: target.url.clone(),
            cumulative,
        })
    }

    pub fn pick(&self, rng: &mut u64) -> usize {
        let mut x = *rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *rng = x;
        let total = *self.cumulative.last().unwrap_or(&1);
        let point = (x >> 33) % total;
        self.cumulative.partition_point(|bound| *bound <= point)
    }

    pub fn row(&self, index: usize) -> Option<&BTreeMap<String, String>> {
        if self.data.is_empty() {
            None
        } else {
            Some(&self.data[index % self.data.len()])
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScenarioFile {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    think_time: Option<String>,
    #[serde(default)]
    think_time_ms: Option<u64>,
    #[serde(default)]
    warmup: Option<String>,
    #[serde(default)]
    data: Option<PathBuf>,
    steps: Vec<StepFile>,
    #[serde(default)]
    ramp: Vec<StageFile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StepFile {
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "default_method")]
    method: String,
    path: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    weight: Option<u32>,
    #[serde(default)]
    expect: Option<crate::check::Expect>,
    #[serde(default)]
    thresholds: Vec<String>,
    #[serde(default)]
    capture: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StageFile {
    duration: String,
    #[serde(default)]
    rps: Option<u64>,
    #[serde(default)]
    concurrency: Option<u64>,
}

fn default_method() -> String {
    "GET".to_owned()
}

fn parse_duration(raw: &str) -> Result<Duration> {
    crate::timefmt::parse(raw).map_err(|err| anyhow::anyhow!("invalid duration '{raw}': {err}"))
}

fn build_ramp(stages: &[StageFile], cli: &Cli) -> Result<Ramp> {
    if stages.len() > MAX_RAMP_STAGES {
        bail!("a scenario may declare at most {MAX_RAMP_STAGES} ramp stages");
    }
    let open = cli.rate.is_some();
    let mut built = Vec::with_capacity(stages.len());
    for (index, stage) in stages.iter().enumerate() {
        let duration = parse_duration(&stage.duration)
            .with_context(|| format!("ramp stage {} has an invalid duration", index + 1))?;
        if duration.is_zero() {
            bail!("ramp stage {} has zero duration", index + 1);
        }
        let target = match (stage.rps, stage.concurrency) {
            (Some(rps), None) if open => rps,
            (None, Some(concurrency)) if !open => concurrency,
            (Some(_), Some(_)) => bail!(
                "ramp stage {} sets both rps and concurrency; pick one",
                index + 1
            ),
            (None, None) => bail!("ramp stage {} sets neither rps nor concurrency", index + 1),
            _ => bail!(
                "ramp stage {} uses the wrong target for this mode",
                index + 1
            ),
        };
        if target == 0 {
            bail!("ramp stage {} has a zero target", index + 1);
        }
        built.push(Stage { duration, target });
    }
    Ok(Ramp::new(built))
}

fn resolve_uri(base: &Url, path: &str) -> Result<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        bail!("empty path");
    }
    let origin = base.origin().ascii_serialization();
    let joined = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else if trimmed.starts_with('/') {
        format!("{origin}{trimmed}")
    } else {
        // Relative paths resolve under the target's own directory, not the
        // site root.
        let mut directory = base.path().to_owned();
        if !directory.ends_with('/') {
            directory.push('/');
        }
        format!("{origin}{directory}{trimmed}")
    };
    let authority = joined
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or("");
    if authority.contains('{') || authority.contains('}') {
        bail!("placeholders are not allowed in the scheme, host, port or userinfo");
    }
    let sample = joined.replace(['{', '}'], "x");
    let parsed = Url::parse(&sample).with_context(|| format!("invalid step path '{path}'"))?;
    if parsed.origin() != base.origin() {
        bail!(
            "scenario steps must stay on the target origin ({} != {})",
            parsed.origin().ascii_serialization(),
            base.origin().ascii_serialization()
        );
    }
    Ok(joined)
}

fn resolve_data_path(base: &Path, relative: &Path) -> Result<PathBuf> {
    let candidate = relative;
    if candidate.is_absolute() {
        bail!("scenario data file must be a relative path inside the scenario directory");
    }
    if candidate
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("scenario data file must stay inside the scenario directory");
    }
    let base = base
        .canonicalize()
        .with_context(|| format!("could not resolve {}", base.display()))?;
    let joined = base.join(candidate);
    let path = joined
        .canonicalize()
        .with_context(|| format!("could not resolve {}", joined.display()))?;
    if !path.starts_with(&base) {
        bail!("scenario data file must stay inside the scenario directory");
    }
    Ok(path)
}

fn load_data(path: &Path) -> Result<Vec<BTreeMap<String, String>>> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("could not stat data feed {}", path.display()))?
        .len();
    if size > MAX_FEED_BYTES {
        bail!("data feed {} is larger than 16 MiB", path.display());
    }
    let mut reader = csv::Reader::from_path(path)
        .with_context(|| format!("could not open data feed {}", path.display()))?;
    let headers = reader
        .headers()
        .with_context(|| format!("could not read headers from {}", path.display()))?
        .clone();
    if headers.is_empty() {
        bail!("data feed {} has no columns", path.display());
    }
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.with_context(|| format!("invalid row in {}", path.display()))?;
        if rows.len() >= MAX_FEED_ROWS {
            bail!(
                "data feed {} has more than {} rows",
                path.display(),
                MAX_FEED_ROWS
            );
        }
        let mut row = BTreeMap::new();
        for (column, value) in headers.iter().zip(record.iter()) {
            row.insert(column.to_owned(), value.to_owned());
        }
        rows.push(row);
    }
    if rows.is_empty() {
        bail!("data feed {} has no data rows", path.display());
    }
    Ok(rows)
}

pub fn render(template: &str, row: Option<&BTreeMap<String, String>>) -> String {
    let Some(row) = row else {
        return template.to_owned();
    };
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let key = &after[..close];
        match row.get(key) {
            Some(value) => out.push_str(value),
            None => {
                out.push('{');
                out.push_str(key);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{render, Plan, ScenarioFile};
    use crate::cli::Cli;
    use crate::guard::Target;
    use clap::Parser;
    use std::collections::BTreeMap;

    fn target() -> Target {
        crate::guard::validate("http://127.0.0.1:8099/base").unwrap()
    }

    fn cli(open: bool) -> Cli {
        let mut args = vec!["lat", "http://127.0.0.1:8099/"];
        if open {
            args.extend(["--rate", "50"]);
        }
        Cli::parse_from(args)
    }

    fn scenario(json: &str) -> ScenarioFile {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn renders_data_columns() {
        let mut row = BTreeMap::new();
        row.insert("id".to_owned(), "42".to_owned());
        assert_eq!(render("/item/{id}?x={id}", Some(&row)), "/item/42?x=42");
        assert_eq!(render("/item/{missing}", Some(&row)), "/item/{missing}");
        assert_eq!(render("/plain", None), "/plain");
    }

    #[test]
    fn builds_weighted_plan_on_the_target_origin() {
        let file = scenario(
            r#"{
                "name": "browse",
                "think_time": "10ms",
                "ramp": [{"duration": "1s", "rps": 20}, {"duration": "1s", "rps": 40}],
                "steps": [
                    {"name": "home", "path": "/"},
                    {"name": "search", "path": "search?q=rust", "weight": 3}
                ]
            }"#,
        );
        let plan = Plan::build(file, std::path::Path::new("."), &target(), &cli(true)).unwrap();
        assert_eq!(plan.steps.len(), 2);
        // Relative step paths resolve under the target path (/base/), so an
        // API mounted below the site root keeps its prefix.
        assert_eq!(
            plan.steps[1].uri,
            "http://127.0.0.1:8099/base/search?q=rust"
        );
        assert_eq!(plan.think, std::time::Duration::from_millis(10));
        let ramp = plan.ramp.clone().unwrap();
        assert_eq!(ramp.total(), std::time::Duration::from_secs(2));
        assert_eq!(ramp.target_at(std::time::Duration::from_millis(500)), 20);
        assert_eq!(ramp.target_at(std::time::Duration::from_millis(1500)), 40);
        let mut rng = 0x1234_5678_9abc_def0;
        let (mut first, mut second) = (0, 0);
        for _ in 0..400 {
            if plan.pick(&mut rng) == 0 {
                first += 1;
            } else {
                second += 1;
            }
        }
        assert!(
            first > 40 && second > 40,
            "weights look broken: {first}/{second}"
        );
    }

    #[test]
    fn rejects_foreign_origins_and_mismatched_ramps() {
        let file = scenario(r#"{"steps": [{"path": "https://example.com/"}]}"#);
        assert!(Plan::build(file, std::path::Path::new("."), &target(), &cli(true)).is_err());

        let file = scenario(
            r#"{"ramp": [{"duration": "1s", "concurrency": 5}], "steps": [{"path": "/"}]}"#,
        );
        assert!(Plan::build(file, std::path::Path::new("."), &target(), &cli(true)).is_err());
    }

    #[test]
    fn compiles_expectations_and_step_thresholds() {
        let file = scenario(
            r#"{
                "steps": [
                    {
                        "name": "login",
                        "path": "/",
                        "expect": {"status": [200], "contains": "ok"},
                        "thresholds": ["p99=500ms", "check-failure-rate=1%"]
                    }
                ]
            }"#,
        );
        let plan = Plan::build(file, std::path::Path::new("."), &target(), &cli(true)).unwrap();
        assert!(plan.steps[0].expect.is_some());
        assert_eq!(plan.steps[0].thresholds.len(), 2);

        let file = scenario(r#"{"steps": [{"path": "/", "expect": {"regex": "("}}]}"#);
        assert!(Plan::build(file, std::path::Path::new("."), &target(), &cli(true)).is_err());

        let file = scenario(r#"{"steps": [{"path": "/", "thresholds": ["bogus=1"]}]}"#);
        assert!(Plan::build(file, std::path::Path::new("."), &target(), &cli(true)).is_err());
    }
}
fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn render_with(
    template: &str,
    row: Option<&BTreeMap<String, String>>,
    vars: &crate::capture::Vars,
) -> String {
    render(&crate::capture::substitute(template, vars), row)
}

pub fn render_path_with(
    template: &str,
    row: Option<&BTreeMap<String, String>>,
    vars: &crate::capture::Vars,
) -> String {
    render_path(&crate::capture::substitute_path(template, vars), row)
}

pub fn render_path(template: &str, row: Option<&BTreeMap<String, String>>) -> String {
    let Some(row) = row else {
        return template.to_owned();
    };
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let key = &after[..close];
        match row.get(key) {
            Some(value) => out.push_str(&encode_component(value)),
            None => {
                out.push('{');
                out.push_str(key);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

pub fn validate_rendered(rendered: &str, base: &Url) -> Result<()> {
    // Ordinary relative paths cannot change the origin. Only absolute URLs
    // and network-path references need the full parse, which keeps Url::parse
    // out of the per-request hot path.
    if !rendered.contains("://") && !rendered.starts_with("//") {
        return Ok(());
    }
    let parsed =
        Url::parse(rendered).with_context(|| format!("invalid rendered URL '{rendered}'"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("rendered URLs must not contain credentials");
    }
    if parsed.origin() != base.origin() {
        bail!("rendered URL must stay on the target origin");
    }
    Ok(())
}

#[cfg(test)]
mod lat04_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn rejects_authority_placeholders() {
        let base = Url::parse("http://127.0.0.1:8124/").unwrap();
        assert!(resolve_uri(&base, "http://{h}:8124/").is_err());
        assert!(resolve_uri(&base, "/ok").is_ok());
    }

    #[test]
    fn render_path_encodes_values() {
        let mut row = BTreeMap::new();
        row.insert("v".to_owned(), "a/b c".to_owned());
        assert_eq!(render_path("/x/{v}", Some(&row)), "/x/a%2Fb%20c");
    }

    #[test]
    fn rendered_origin_is_enforced() {
        let base = Url::parse("http://127.0.0.1:8124/").unwrap();
        assert!(validate_rendered("http://127.0.0.1:8124/x", &base).is_ok());
        assert!(validate_rendered("http://127.0.0.1:9999/x", &base).is_err());
        assert!(validate_rendered("http://u:p@127.0.0.1:8124/x", &base).is_err());
    }
}

#[cfg(test)]
mod feed_tests {
    use super::*;

    #[test]
    fn rejects_oversized_data_feed() {
        let dir = std::env::temp_dir().join(format!("lat-feed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.csv");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_FEED_BYTES + 1).unwrap();
        drop(file);
        assert!(load_data(&path).is_err());
        std::fs::remove_dir_all(dir).ok();
    }
}
