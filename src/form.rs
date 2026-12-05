use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::cli::Cli;
use crate::metrics::Summary;

const SENSITIVE_HEADERS: [&str; 4] = ["authorization", "cookie", "set-cookie", "x-api-key"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    #[default]
    Closed,
    Open,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
            headers: cli.headers.join("; "),
            body: cli.body.clone().unwrap_or_default(),
            timeout_s: cli.timeout,
            json_path: cli.json.clone().unwrap_or_default(),
            csv_path: cli.csv.clone().unwrap_or_default(),
            unlimited: cli.unlimited,
        }
    }

    pub fn to_cli(&self) -> Result<Cli> {
        let target = self.target.trim();
        if target.is_empty() {
            bail!("target URL is required");
        }
        let headers = split_headers(&self.headers);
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
            scenario: None,
            method: method.to_owned(),
            headers,
            body: (!self.body.is_empty()).then(|| self.body.clone()),
            timeout: self.timeout_s,
            json: non_empty(&self.json_path),
            csv: non_empty(&self.csv_path),
            ndjson: None,
            html: None,
            baseline: None,
            prometheus: None,
            completions: None,
            man: false,
            shards: 1,
            shard_index: None,
            shard_total: None,
            shard_out: None,
            unlimited: self.unlimited,
            assume_authorized: false,
            no_tui: true,
            fail_on: Vec::new(),
            http2: false,
            proxy: None,
            insecure: false,
            ca_cert: None,
            client_cert: None,
            client_key: None,
            cookie_jar: false,
            bearer: None,
            basic: None,
        })
    }

    pub fn headers_list(&self) -> Vec<String> {
        split_headers(&self.headers)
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

pub fn strip_sensitive_headers(raw: &str) -> (String, bool) {
    let mut removed = false;
    let kept: Vec<String> = split_headers(raw)
        .into_iter()
        .filter(|header| {
            let name = header
                .split(':')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if SENSITIVE_HEADERS.contains(&name.as_str()) {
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
    load_profiles_from(&profiles_path()).unwrap_or_default()
}

pub fn load_profiles_from(path: &Path) -> Result<Profiles> {
    let raw = std::fs::read_to_string(path)?;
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
    let json = serde_json::to_string_pretty(profiles)?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, json)
        .with_context(|| format!("could not write {}", temporary.display()))?;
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
    let path = runs_dir().join(format!("{}.json", now_millis()));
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
        target: target.to_owned(),
        mode: mode.to_owned(),
        completed: summary.completed,
        rps: summary.rps,
        p50_ms: summary.latency_ms.p50,
        p99_ms: summary.latency_ms.p99,
        errors: summary.transport_errors,
        config: config.clone(),
    };
    std::fs::write(path, serde_json::to_string_pretty(&record)?)
        .with_context(|| format!("could not archive the run to {}", path.display()))?;
    Ok(path.to_path_buf())
}

pub fn load_runs() -> Vec<RunRecord> {
    load_runs_from(&runs_dir())
}

pub fn load_runs_from(dir: &Path) -> Vec<RunRecord> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut runs: Vec<(String, RunRecord)> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| {
            let raw = std::fs::read_to_string(entry.path()).ok()?;
            let record = serde_json::from_str::<RunRecord>(&raw).ok()?;
            Some((entry.file_name().to_string_lossy().into_owned(), record))
        })
        .collect();
    runs.sort_by(|left, right| {
        right
            .1
            .started_unix
            .cmp(&left.1.started_unix)
            .then_with(|| right.0.cmp(&left.0))
    });
    runs.truncate(50);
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
        let dir = std::env::temp_dir().join(format!("laost-profiles-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("laost-runs-{}", std::process::id()));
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
