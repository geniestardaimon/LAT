use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::cli::Cli;
use crate::metrics::Summary;

pub(crate) const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "cookie",
    "set-cookie",
    "proxy-authorization",
    "x-api-key",
    "x-auth-token",
    "x-access-token",
    "api-key",
    "private-token",
    "x-csrf-token",
    "x-xsrf-token",
    "x-session-token",
];

/// True when a header name is known to carry credentials. The explicit list is
/// extended with patterns so a new `*-token` or `*-key` header is covered too.
pub(crate) fn is_sensitive_header(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    SENSITIVE_HEADERS.contains(&name.as_str())
        || name.contains("token")
        || name.contains("secret")
        || name.contains("password")
        || name.contains("apikey")
        || name == "key"
        || name.ends_with("-key")
}
/// Newest archives kept on disk; older ones are pruned when a run is archived.
use crate::limits::MAX_ARCHIVES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    #[default]
    Closed,
    Open,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FormData {
    pub target: String,
    pub mode: RunMode,
    pub concurrency: usize,
    pub rate: u64,
    pub workers: usize,
    pub duration_s: u64,
    pub method: String,
    pub headers: String,
    pub body: String,
    pub timeout_s: u64,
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
}

impl Default for FormData {
    fn default() -> Self {
        Self {
            target: String::new(),
            mode: RunMode::Closed,
            concurrency: 10,
            rate: 100,
            workers: 64,
            duration_s: 10,
            method: "GET".to_owned(),
            headers: String::new(),
            body: String::new(),
            timeout_s: 10,
            json_path: String::new(),
            csv_path: String::new(),
            unlimited: false,
            scenario: String::new(),
            http2: false,
            insecure: false,
            proxy: String::new(),
            ca_cert: String::new(),
            client_cert: String::new(),
            client_key: String::new(),
            bearer: String::new(),
            basic: String::new(),
            cookie_jar: false,
            html_path: String::new(),
            baseline: String::new(),
            fail_on: String::new(),
        }
    }
}

impl FormData {
    pub fn from_cli(cli: &Cli) -> Self {
        let target = cli
            .target
            .clone()
            .filter(|value| value != "tui")
            .unwrap_or_default();
        Self {
            target,
            mode: if cli.rate.is_some() {
                RunMode::Open
            } else {
                RunMode::Closed
            },
            concurrency: cli.concurrency,
            rate: cli.rate.unwrap_or(100),
            workers: cli.workers,
            duration_s: cli.duration.as_secs(),
            method: cli.method.clone(),
            headers: cli.headers.join("\n"),
            body: cli.body.clone().unwrap_or_default(),
            timeout_s: cli.timeout,
            json_path: cli.json.clone().unwrap_or_default(),
            csv_path: cli.csv.clone().unwrap_or_default(),
            unlimited: cli.unlimited,
            scenario: cli
                .scenario
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            http2: cli.http2,
            insecure: cli.insecure,
            proxy: cli.proxy.clone().unwrap_or_default(),
            ca_cert: cli
                .ca_cert
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            client_cert: cli
                .client_cert
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            client_key: cli
                .client_key
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            bearer: cli.bearer.clone().unwrap_or_default(),
            basic: cli.basic.clone().unwrap_or_default(),
            cookie_jar: cli.cookie_jar,
            html_path: cli.html.clone().unwrap_or_default(),
            baseline: cli.baseline.clone().unwrap_or_default(),
            fail_on: cli.fail_on.join("; "),
        }
    }

    pub fn to_cli(&self) -> Result<Cli> {
        let target = self.target.trim();
        if target.is_empty() {
            bail!("target URL is required");
        }
        let headers = split_header_lines(&self.headers);
        let method = self.method.trim();
        if method.is_empty() {
            bail!("HTTP method is required");
        }
        Ok(Cli {
            target: Some(target.to_owned()),
            concurrency: self.concurrency,
            rate: (self.mode == RunMode::Open).then_some(self.rate),
            workers: self.workers,
            duration: Duration::from_secs(self.duration_s),
            scenario: non_empty(&self.scenario).map(PathBuf::from),
            config: None,
            method: method.to_owned(),
            headers,
            body: (!self.body.is_empty()).then(|| self.body.clone()),
            timeout: self.timeout_s,
            json: non_empty(&self.json_path),
            junit: None,
            csv: non_empty(&self.csv_path),
            ndjson: None,
            html: non_empty(&self.html_path),
            baseline: non_empty(&self.baseline),
            prometheus: None,
            prometheus_token: None,
            completions: None,
            man: false,
            shards: 1,
            shard_index: None,
            shard_total: None,
            shard_out: None,
            unlimited: self.unlimited,
            assume_authorized: false,
            acknowledge_risk: false,
            no_tui: true,
            fail_on: split_headers(&self.fail_on),
            http2: self.http2,
            no_http2: false,
            no_cookie_jar: false,
            proxy: non_empty(&self.proxy),
            insecure: self.insecure,
            ca_cert: non_empty(&self.ca_cert).map(PathBuf::from),
            client_cert: non_empty(&self.client_cert).map(PathBuf::from),
            client_key: non_empty(&self.client_key).map(PathBuf::from),
            cookie_jar: self.cookie_jar,
            bearer: non_empty(&self.bearer),
            basic: non_empty(&self.basic),
            transport: crate::cli::Transport::Hyper,
            poisson: false,
            slo: None,
            rate_min: None,
            rate_max: None,
            ws: false,
            ws_message: "ping".to_owned(),
            sse: false,
            agents: None,
            agent_token: None,
            command: None,
        })
    }

    pub fn headers_list(&self) -> Vec<String> {
        split_header_lines(&self.headers)
    }

    pub fn storage_safe(&self) -> (Self, bool) {
        let (headers, removed_headers) = strip_sensitive_headers(&self.headers);
        let removed_body = !self.body.is_empty();
        // Never keep a placeholder that could be replayed as a request body.
        let body = String::new();
        // The target may carry a query-string API key; archives and profiles
        // must not keep it even though the run itself needs the raw URL.
        let target = crate::report::redact_url(&self.target);
        let removed_target = target != self.target;
        let removed = removed_headers
            || removed_body
            || removed_target
            || !self.bearer.is_empty()
            || !self.basic.is_empty()
            || proxy_has_userinfo(&self.proxy);
        let proxy = strip_proxy_userinfo(&self.proxy);
        (
            Self {
                target,
                headers,
                proxy,
                body,
                bearer: String::new(),
                basic: String::new(),
                ..self.clone()
            },
            removed,
        )
    }
}

fn proxy_has_userinfo(proxy: &str) -> bool {
    proxy
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default().contains('@'))
        .unwrap_or(false)
}

fn strip_proxy_userinfo(proxy: &str) -> String {
    match proxy.split_once("://") {
        Some((scheme, rest)) if rest.contains('@') => {
            let host = rest.rsplit('@').next().unwrap_or(rest);
            format!("{scheme}://{host}")
        }
        _ => proxy.to_owned(),
    }
}

pub const CONFIG_COMMENT: &str =
    "LAT run configuration. CLI flags win, then this file, then defaults.";

pub fn load_config(path: &Path) -> Result<FormData> {
    let raw = crate::paths::read_limited(path, crate::paths::MAX_STATE_BYTES)
        .with_context(|| format!("could not read the config file {}", path.display()))?;
    let mut value: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("_comment");
    }
    serde_json::from_value(value)
        .with_context(|| format!("{} does not match the LAT config schema", path.display()))
}

pub fn write_default_config(path: &Path) -> Result<()> {
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let data = FormData::default();
    let mut value = serde_json::to_value(&data)?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "_comment".to_owned(),
            serde_json::Value::String(CONFIG_COMMENT.to_owned()),
        );
    }
    let body = serde_json::to_string_pretty(&value)?;
    crate::paths::write_private(path, body.as_bytes())
        .with_context(|| format!("could not write {}", path.display()))
}

impl FormData {
    pub fn apply_to_cli(&self, cli: &mut Cli) {
        if cli.target.is_none() && !self.target.trim().is_empty() {
            cli.target = Some(self.target.trim().to_owned());
        }
        if self.mode == RunMode::Open && cli.rate.is_none() {
            cli.rate = Some(self.rate.max(1));
        }
        if cli.concurrency == 10 && self.concurrency != 10 {
            cli.concurrency = self.concurrency;
        }
        if cli.workers == 64 && self.workers != 64 {
            cli.workers = self.workers;
        }
        if cli.duration == Duration::from_secs(10) && self.duration_s != 10 {
            cli.duration = Duration::from_secs(self.duration_s);
        }
        if cli.method == "GET" && !self.method.trim().is_empty() && self.method != "GET" {
            cli.method = self.method.trim().to_owned();
        }
        if cli.headers.is_empty() {
            cli.headers = self.headers_list();
        }
        if cli.body.is_none() && !self.body.is_empty() {
            cli.body = Some(self.body.clone());
        }
        if cli.timeout == 10 && self.timeout_s != 10 {
            cli.timeout = self.timeout_s;
        }
        if cli.json.is_none() {
            cli.json = non_empty(&self.json_path);
        }
        if cli.csv.is_none() {
            cli.csv = non_empty(&self.csv_path);
        }
        if cli.html.is_none() {
            cli.html = non_empty(&self.html_path);
        }
        if cli.baseline.is_none() {
            cli.baseline = non_empty(&self.baseline);
        }
        if cli.scenario.is_none() {
            cli.scenario = non_empty(&self.scenario).map(PathBuf::from);
        }
        if !cli.unlimited && self.unlimited {
            cli.unlimited = true;
        }
        if !cli.http2 && self.http2 {
            cli.http2 = true;
        }
        if !cli.insecure && self.insecure {
            cli.insecure = true;
        }
        if cli.proxy.is_none() {
            cli.proxy = non_empty(&self.proxy);
        }
        if cli.ca_cert.is_none() {
            cli.ca_cert = non_empty(&self.ca_cert).map(PathBuf::from);
        }
        if cli.client_cert.is_none() {
            cli.client_cert = non_empty(&self.client_cert).map(PathBuf::from);
        }
        if cli.client_key.is_none() {
            cli.client_key = non_empty(&self.client_key).map(PathBuf::from);
        }
        if !cli.cookie_jar && self.cookie_jar {
            cli.cookie_jar = true;
        }
        if cli.bearer.is_none() {
            cli.bearer = non_empty(&self.bearer);
        }
        if cli.basic.is_none() {
            cli.basic = non_empty(&self.basic);
        }
        if cli.fail_on.is_empty() {
            cli.fail_on = split_headers(&self.fail_on);
        }
    }
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn split_headers(raw: &str) -> Vec<String> {
    raw.split([';', '\n'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Split a header block into individual headers. Newlines always separate
/// headers; a semicolon separates headers only when the following segment looks
/// like `Name:`, so a Cookie value such as `a=b; c=d` stays intact.
pub fn split_header_lines(raw: &str) -> Vec<String> {
    let mut headers = Vec::new();
    for line in raw.split('\n') {
        let mut current = String::new();
        for segment in line.split(';') {
            let starts_header = segment
                .split_once(':')
                .map(|(name, _)| {
                    let name = name.trim();
                    !name.is_empty()
                        && name
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
                })
                .unwrap_or(false);
            if current.trim().is_empty() {
                current = segment.trim().to_owned();
            } else if starts_header {
                headers.push(current.trim().to_owned());
                current = segment.trim().to_owned();
            } else {
                current.push(';');
                current.push_str(segment);
            }
        }
        if !current.trim().is_empty() {
            headers.push(current.trim().to_owned());
        }
    }
    headers
}

pub fn strip_sensitive_headers(raw: &str) -> (String, bool) {
    let mut removed = false;
    let kept: Vec<String> = split_header_lines(raw)
        .into_iter()
        .filter(|header| {
            let name = header.split(':').next().unwrap_or_default().trim();
            if is_sensitive_header(name) {
                removed = true;
                false
            } else {
                true
            }
        })
        .collect();
    (kept.join("; "), removed)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profiles {
    pub version: u32,
    pub profiles: BTreeMap<String, FormData>,
}

impl Default for Profiles {
    fn default() -> Self {
        Self {
            version: 1,
            profiles: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub started_unix: u64,
    pub target: String,
    pub mode: String,
    pub completed: u64,
    pub rps: f64,
    pub p50_ms: f64,
    pub p99_ms: f64,
    pub errors: u64,
    pub config: FormData,
}

pub fn data_dir() -> PathBuf {
    crate::paths::data_dir()
}

pub fn profiles_path() -> PathBuf {
    data_dir().join("profiles.json")
}

pub fn runs_dir() -> PathBuf {
    data_dir().join("runs")
}

pub fn load_profiles() -> Profiles {
    let path = profiles_path();
    match load_profiles_from(&path) {
        Ok(profiles) => profiles,
        Err(err) => {
            if path.exists() {
                let backup = path.with_extension("json.corrupt");
                let moved = std::fs::rename(&path, &backup).is_ok();
                eprintln!(
                    "lat: could not read profiles ({err:#}); {}",
                    if moved {
                        format!("kept a copy at {}", backup.display())
                    } else {
                        "starting with an empty profile list".to_owned()
                    }
                );
            }
            Profiles::default()
        }
    }
}

pub fn load_profiles_from(path: &Path) -> Result<Profiles> {
    let raw = crate::paths::read_limited(path, crate::paths::MAX_STATE_BYTES)?;
    let mut profiles: Profiles = serde_json::from_str(&raw)?;
    if profiles.version == 0 {
        profiles.version = 1;
    }
    Ok(profiles)
}

pub fn save_profiles(profiles: &Profiles) -> Result<()> {
    save_profiles_to(profiles, &profiles_path())
}

pub fn save_profiles_to(profiles: &Profiles, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut profiles = profiles.clone();
    profiles.version = profiles.version.max(2);
    let json = serde_json::to_string_pretty(&profiles)?;
    let unique = format!(
        "json.{}.{}.tmp",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    );
    let temporary = path.with_extension(unique);
    crate::paths::write_private(&temporary, json.as_bytes())?;
    std::fs::rename(&temporary, path)
        .with_context(|| format!("could not replace {}", path.display()))?;
    Ok(())
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub fn archive_run(
    target: &str,
    mode: &str,
    config: &FormData,
    summary: &Summary,
) -> Result<PathBuf> {
    let dir = runs_dir();
    let base = now_millis();
    let mut suffix = 0u64;
    let path = loop {
        let name = if suffix == 0 {
            format!("{base}.json")
        } else {
            format!("{base}-{suffix}.json")
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            break candidate;
        }
        suffix += 1;
    };
    archive_run_to(&path, target, mode, config, summary)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn archive_run_to(
    path: &Path,
    target: &str,
    mode: &str,
    config: &FormData,
    summary: &Summary,
) -> Result<PathBuf> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let record = RunRecord {
        started_unix: now_unix(),
        target: crate::report::redact_url(target),
        mode: mode.to_owned(),
        completed: summary.completed,
        rps: summary.rps,
        p50_ms: summary.latency_ms.p50,
        p99_ms: summary.latency_ms.p99,
        errors: summary.transport_errors,
        config: config.clone(),
    };
    let body = serde_json::to_string_pretty(&record)?;
    crate::paths::write_private(path, body.as_bytes())
        .with_context(|| format!("could not archive the run to {}", path.display()))?;
    prune_archives(path.parent());
    Ok(path.to_path_buf())
}

/// Keeps the newest [`MAX_ARCHIVES`] archives and removes the rest.
fn prune_archives(dir: Option<&Path>) {
    let Some(dir) = dir else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let path = entry.path();
            path.is_file()
                && path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .and_then(|stem| stem.split('-').next())
                    .is_some_and(|stem| {
                        !stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit())
                    })
        })
        .filter_map(|entry| {
            let path = entry.path();
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    for (_, path) in files.into_iter().skip(MAX_ARCHIVES) {
        let _ = std::fs::remove_file(path);
    }
}

pub fn load_runs() -> Vec<RunRecord> {
    load_runs_from(&runs_dir())
}

pub fn load_runs_from(dir: &Path) -> Vec<RunRecord> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| {
            let path = entry.path();
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    files.truncate(MAX_ARCHIVES);
    let mut runs: Vec<(String, RunRecord)> = files
        .into_iter()
        .filter_map(|(_, path)| {
            let raw = crate::paths::read_limited(&path, crate::paths::MAX_STATE_BYTES).ok()?;
            let record = serde_json::from_str::<RunRecord>(&raw).ok()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((name, record))
        })
        .collect();
    runs.sort_by(|left, right| {
        right
            .1
            .started_unix
            .cmp(&left.1.started_unix)
            .then_with(|| right.0.cmp(&left.0))
    });
    runs.into_iter().map(|(_, record)| record).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_headers_on_semicolons_and_newlines() {
        let headers = split_headers("Accept: */*; X-Test: 1\nAuthorization: Bearer x");
        assert_eq!(
            headers,
            vec![
                "Accept: */*".to_owned(),
                "X-Test: 1".to_owned(),
                "Authorization: Bearer x".to_owned()
            ]
        );
    }

    #[test]
    fn strips_sensitive_headers() {
        let (kept, removed) = strip_sensitive_headers("Accept: */*; Authorization: Bearer x");
        assert!(removed);
        assert_eq!(kept, "Accept: */*");
    }

    #[test]
    fn form_data_round_trips_through_json() {
        let data = FormData {
            target: "http://127.0.0.1:1/".to_owned(),
            mode: RunMode::Open,
            rate: 250,
            headers: "X-Test: yes".to_owned(),
            ..FormData::default()
        };
        let json = serde_json::to_string(&data).unwrap();
        let restored: FormData = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.target, data.target);
        assert_eq!(restored.mode, RunMode::Open);
        assert_eq!(restored.rate, 250);
    }

    #[test]
    fn to_cli_maps_the_form() {
        let data = FormData {
            target: "http://127.0.0.1:1/".to_owned(),
            mode: RunMode::Open,
            rate: 42,
            headers: "A: b; C: d".to_owned(),
            ..FormData::default()
        };
        let cli = data.to_cli().unwrap();
        assert_eq!(cli.rate, Some(42));
        assert_eq!(cli.headers, vec!["A: b".to_owned(), "C: d".to_owned()]);
    }

    #[test]
    fn profiles_round_trip() {
        let dir = std::env::temp_dir().join(format!("lat-profiles-{}", std::process::id()));
        let path = dir.join("profiles.json");
        let mut profiles = Profiles::default();
        profiles
            .profiles
            .insert("local".to_owned(), FormData::default());
        save_profiles_to(&profiles, &path).unwrap();
        let restored = load_profiles_from(&path).unwrap();
        assert!(restored.profiles.contains_key("local"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn run_records_are_sorted_newest_first() {
        let dir = std::env::temp_dir().join(format!("lat-runs-{}", std::process::id()));
        let summary = Summary::empty();
        let data = FormData::default();
        archive_run_to(
            &dir.join("1700000000-old.json"),
            "http://a/",
            "closed-loop",
            &data,
            &summary,
        )
        .unwrap();
        archive_run_to(
            &dir.join("1700000001-new.json"),
            "http://b/",
            "closed-loop",
            &data,
            &summary,
        )
        .unwrap();
        let runs = load_runs_from(&dir);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].target, "http://b/");
        std::fs::remove_dir_all(dir).ok();
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;
    use clap::Parser;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("lat-{name}-{}", std::process::id()))
    }

    #[test]
    fn config_defaults_fill_missing_fields() {
        let path = temp("config.json");
        std::fs::write(
            &path,
            r#"{"target":"http://127.0.0.1:9/","rate":42,"_comment":"hi"}"#,
        )
        .unwrap();
        let data = load_config(&path).unwrap();
        assert_eq!(data.target, "http://127.0.0.1:9/");
        assert_eq!(data.rate, 42);
        assert_eq!(data.concurrency, 10);
        assert_eq!(data.method, "GET");
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn cli_values_win_over_config() {
        let path = temp("precedence.json");
        std::fs::write(&path, r#"{"target":"http://config/","concurrency":40}"#).unwrap();
        let data = load_config(&path).unwrap();
        let mut cli = Cli::parse_from(["lat", "http://cli/", "-c", "25"]);
        data.apply_to_cli(&mut cli);
        assert_eq!(cli.target.as_deref(), Some("http://cli/"));
        assert_eq!(cli.concurrency, 25);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn init_refuses_to_overwrite() {
        let path = temp("init.json");
        std::fs::write(&path, "{}").unwrap();
        assert!(write_default_config(&path).is_err());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn storage_safe_strips_credentials() {
        let data = FormData {
            headers: "Authorization: Bearer x; Accept: */*".to_owned(),
            bearer: "secret".to_owned(),
            proxy: "http://user:pass@127.0.0.1:8080".to_owned(),
            ..FormData::default()
        };
        let (safe, removed) = data.storage_safe();
        assert!(removed);
        assert!(safe.bearer.is_empty());
        assert_eq!(safe.proxy, "http://127.0.0.1:8080");
        assert!(!safe.headers.contains("Authorization"));
        assert!(safe.body.is_empty());
    }

    #[test]
    fn storage_safe_redacts_the_target_query() {
        let data = FormData {
            target: "https://api.test/x?token=secret#frag".to_owned(),
            ..FormData::default()
        };
        let (safe, removed) = data.storage_safe();
        assert!(removed);
        assert!(!safe.target.contains("token"));
        assert!(!safe.target.contains("secret"));
        assert!(!safe.target.contains("frag"));
    }

    #[test]
    fn explicit_concurrency_is_not_overridden_by_an_open_config() {
        let data = FormData {
            mode: RunMode::Open,
            rate: 250,
            concurrency: 40,
            ..FormData::default()
        };
        let mut cli = Cli::parse_from(["lat", "http://cli/", "-c", "7"]);
        data.apply_with(&mut cli, |id| id == "concurrency").unwrap();
        assert!(
            cli.rate.is_none(),
            "a config rate must not win over explicit -c"
        );
        assert_eq!(cli.concurrency, 7);
    }

    #[test]
    fn prune_keeps_unrelated_json_files() {
        let dir = std::env::temp_dir().join(format!("lat-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let keep = dir.join("notes.json");
        std::fs::write(&keep, "{}").unwrap();
        for index in 0..(MAX_ARCHIVES + 5) {
            let path = dir.join(format!("{}.json", 1_700_000_000_000u64 + index as u64));
            std::fs::write(&path, "{}").unwrap();
        }
        prune_archives(Some(&dir));
        assert!(keep.exists(), "prune removed an unrelated json file");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn config_cannot_set_network_or_output_fields() {
        for data in [
            FormData {
                proxy: "http://127.0.0.1:8080".to_owned(),
                ..FormData::default()
            },
            FormData {
                headers: "Authorization: Bearer secret".to_owned(),
                ..FormData::default()
            },
            FormData {
                json_path: "report.json".to_owned(),
                ..FormData::default()
            },
            FormData {
                bearer: "secret".to_owned(),
                ..FormData::default()
            },
        ] {
            let mut cli = Cli::parse_from(["lat", "http://127.0.0.1/"]);
            assert!(data.apply_with(&mut cli, |_| false).is_err());
        }
    }

    #[test]
    fn v1_profiles_still_load() {
        let path = temp("profiles-v1.json");
        std::fs::write(
            &path,
            r#"{"version":1,"profiles":{"old":{"target":"http://x/","mode":"closed","concurrency":10,"rate":100,"workers":64,"duration_s":10,"method":"GET","headers":"","body":"","timeout_s":10,"json_path":"","csv_path":"","unlimited":false}}}"#,
        )
        .unwrap();
        let profiles = load_profiles_from(&path).unwrap();
        assert_eq!(profiles.version, 1);
        assert!(profiles.profiles.contains_key("old"));
        std::fs::remove_file(path).ok();
    }
}
impl FormData {
    pub fn apply_with(&self, cli: &mut Cli, explicit: impl Fn(&str) -> bool) -> anyhow::Result<()> {
        if self.unlimited || self.insecure {
            anyhow::bail!(
                "config file cannot enable unlimited or insecure; pass the flags on the command line"
            );
        }
        // A repository-provided config must not redirect traffic, attach
        // credentials or choose where reports land; those stay on the command
        // line where the operator sees them.
        for (field, value) in [
            ("proxy", self.proxy.trim()),
            ("headers", self.headers.trim()),
            ("bearer", self.bearer.trim()),
            ("basic", self.basic.trim()),
            ("ca_cert", self.ca_cert.trim()),
            ("client_cert", self.client_cert.trim()),
            ("client_key", self.client_key.trim()),
            ("json_path", self.json_path.trim()),
            ("csv_path", self.csv_path.trim()),
            ("html_path", self.html_path.trim()),
        ] {
            if !value.is_empty() {
                anyhow::bail!("config file cannot set {field}; pass it on the command line");
            }
        }
        if !explicit("target") && cli.target.is_none() && !self.target.trim().is_empty() {
            cli.target = Some(self.target.trim().to_owned());
        }
        if !explicit("rate")
            && !explicit("concurrency")
            && self.mode == RunMode::Open
            && cli.rate.is_none()
        {
            // An explicit -c selects closed-loop; a config file must not
            // silently turn it into an open-loop rate.
            cli.rate = Some(self.rate.max(1));
        }
        if !explicit("concurrency") {
            cli.concurrency = self.concurrency.max(1);
        }
        if !explicit("workers") {
            cli.workers = self.workers.max(1);
        }
        if !explicit("duration") {
            cli.duration = Duration::from_secs(self.duration_s);
        }
        if !explicit("method") && !self.method.trim().is_empty() {
            cli.method = self.method.trim().to_owned();
        }
        if !explicit("headers") {
            cli.headers = self.headers_list();
        }
        if !explicit("body") {
            cli.body = (!self.body.is_empty()).then(|| self.body.clone());
        }
        if !explicit("timeout") {
            cli.timeout = self.timeout_s.max(1);
        }
        if !explicit("json") {
            cli.json = non_empty(&self.json_path);
        }
        if !explicit("csv") {
            cli.csv = non_empty(&self.csv_path);
        }
        if !explicit("html") {
            cli.html = non_empty(&self.html_path);
        }
        if !explicit("baseline") {
            cli.baseline = non_empty(&self.baseline);
        }
        if !explicit("scenario") {
            cli.scenario = non_empty(&self.scenario).map(PathBuf::from);
        }
        if explicit("no_http2") {
            cli.http2 = false;
        } else if !explicit("http2") && self.http2 {
            cli.http2 = true;
        }
        if explicit("no_cookie_jar") {
            cli.cookie_jar = false;
        } else if !explicit("cookie_jar") && self.cookie_jar {
            cli.cookie_jar = true;
        }
        if !explicit("proxy") {
            cli.proxy = non_empty(&self.proxy);
        }
        if !explicit("ca_cert") {
            cli.ca_cert = non_empty(&self.ca_cert).map(PathBuf::from);
        }
        if !explicit("client_cert") {
            cli.client_cert = non_empty(&self.client_cert).map(PathBuf::from);
        }
        if !explicit("client_key") {
            cli.client_key = non_empty(&self.client_key).map(PathBuf::from);
        }
        if !explicit("bearer") {
            cli.bearer = non_empty(&self.bearer);
        }
        if !explicit("basic") {
            cli.basic = non_empty(&self.basic);
        }
        if !explicit("fail_on") {
            cli.fail_on = split_headers(&self.fail_on);
        }
        Ok(())
    }
}

#[cfg(test)]
mod apply_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn explicit_cli_wins_over_config() {
        let mut cli = Cli::try_parse_from(["lat", "-c", "10"]).unwrap();
        let data = FormData {
            concurrency: 50,
            ..FormData::default()
        };
        data.apply_with(&mut cli, |id| id == "concurrency").unwrap();
        assert_eq!(cli.concurrency, 10);
    }

    #[test]
    fn config_values_apply_when_not_explicit() {
        let mut cli = Cli::try_parse_from(["lat"]).unwrap();
        let data = FormData {
            concurrency: 50,
            ..FormData::default()
        };
        data.apply_with(&mut cli, |_| false).unwrap();
        assert_eq!(cli.concurrency, 50);
    }

    #[test]
    fn config_cannot_enable_safety_switches() {
        let mut cli = Cli::try_parse_from(["lat"]).unwrap();
        let data = FormData {
            unlimited: true,
            ..FormData::default()
        };
        assert!(data.apply_with(&mut cli, |_| false).is_err());
    }
}
