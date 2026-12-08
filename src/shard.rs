use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use hdrhistogram::serialization::{Deserializer, Serializer, V2Serializer};
use hdrhistogram::Histogram;
use serde::{Deserialize, Serialize};

/// Serializes histogram blobs as base64 strings instead of JSON number arrays
/// (which expand four to six times and can push a long run past the 16 MiB
/// state cap).
mod base64_bytes {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

use crate::metrics::{summarize, Percentiles, Sample, StepSummary, Summary, WorkerStats};

#[derive(Clone, Serialize, Deserialize)]
pub struct SampleBlob {
    pub sample: Sample,
    #[serde(with = "base64_bytes")]
    pub latency: Vec<u8>,
    #[serde(with = "base64_bytes")]
    pub corrected: Vec<u8>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct ShardStats {
    pub attempted: u64,
    pub completed: u64,
    pub transport_errors: u64,
    #[serde(default)]
    pub http_errors: u64,
    #[serde(default)]
    pub server_errors: u64,
    #[serde(default)]
    pub checks_failed: u64,
    #[serde(default)]
    pub capture_errors: u64,
    pub ok: u64,
    pub bytes: u64,
    #[serde(with = "base64_bytes")]
    pub latency: Vec<u8>,
    #[serde(with = "base64_bytes")]
    pub ttfb: Vec<u8>,
    #[serde(with = "base64_bytes")]
    pub corrected: Vec<u8>,
    #[serde(with = "base64_bytes")]
    pub queue: Vec<u8>,
    pub status: BTreeMap<u16, u64>,
    pub steps: Vec<ShardStep>,
}

#[derive(Serialize, Deserialize)]
pub struct ShardStep {
    pub name: String,
    pub attempted: u64,
    pub completed: u64,
    pub transport_errors: u64,
    #[serde(default)]
    pub http_errors: u64,
    #[serde(default)]
    pub checks_failed: u64,
    #[serde(default)]
    pub capture_errors: u64,
    pub ok: u64,
    pub bytes: u64,
    #[serde(with = "base64_bytes")]
    pub latency: Vec<u8>,
    #[serde(with = "base64_bytes")]
    pub ttfb: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
pub struct ShardReport {
    pub tool: String,
    pub version: String,
    pub target: String,
    pub elapsed_s: f64,
    pub dropped: u64,
    pub stats: ShardStats,
    pub timeline: Vec<SampleBlob>,
}

pub fn encode(hist: &Histogram<u64>) -> Vec<u8> {
    let mut out = Vec::new();
    V2Serializer::new()
        .serialize(hist, &mut out)
        .expect("serializing an in-memory histogram cannot fail");
    out
}

/// The serialized payload length lives in the second big-endian word. A crafted
/// value would make the deserializer allocate that many bytes, so reject any
/// declaration larger than the message itself before decoding.
pub fn validate_payload_len(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 8 {
        bail!("histogram payload is truncated");
    }
    let declared = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if declared > bytes.len() {
        bail!(
            "histogram payload length {declared} exceeds the {} byte message",
            bytes.len()
        );
    }
    Ok(())
}

pub fn decode(bytes: &[u8]) -> Result<Histogram<u64>> {
    if bytes.len() > 1_048_576 {
        bail!("shard histogram is too large");
    }
    validate_payload_len(bytes)?;
    let mut cursor = bytes;
    Deserializer::new()
        .deserialize(&mut cursor)
        .context("shard histogram is not valid")
}

impl ShardReport {
    pub fn from_parts(
        target: &str,
        elapsed_s: f64,
        dropped: u64,
        stats: &WorkerStats,
        steps: &[(String, crate::metrics::StepStats)],
        timeline: &[SampleBlob],
    ) -> Self {
        Self {
            tool: "lat".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            target: target.to_owned(),
            elapsed_s,
            dropped,
            stats: ShardStats {
                attempted: stats.attempted,
                completed: stats.completed,
                transport_errors: stats.transport_errors,
                http_errors: stats.http_errors,
                server_errors: stats.server_errors,
                checks_failed: stats.checks_failed,
                capture_errors: stats.capture_errors,
                ok: stats.ok,
                bytes: stats.bytes,
                latency: encode(&stats.latency_us),
                ttfb: encode(&stats.ttfb_us),
                corrected: encode(&stats.corrected_us),
                queue: encode(&stats.queue_us),
                status: stats.status.clone(),
                steps: steps
                    .iter()
                    .map(|(name, step)| ShardStep {
                        name: name.clone(),
                        attempted: step.attempted,
                        completed: step.completed,
                        transport_errors: step.transport_errors,
                        http_errors: step.http_errors,
                        checks_failed: step.checks_failed,
                        capture_errors: step.capture_errors,
                        ok: step.ok,
                        bytes: step.bytes,
                        latency: encode(&step.latency_us),
                        ttfb: encode(&step.ttfb_us),
                    })
                    .collect(),
            },
            timeline: timeline.to_vec(),
        }
    }

    pub fn read(path: &std::path::Path) -> Result<Self> {
        let raw = crate::paths::read_limited(path, crate::paths::MAX_STATE_BYTES)
            .with_context(|| format!("could not read the shard report {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("shard report {} is not valid JSON", path.display()))
    }

    pub fn write(&self, path: &std::path::Path) -> Result<()> {
        let json = serde_json::to_string(self)?;
        crate::paths::write_private(path, json.as_bytes())
            .with_context(|| format!("could not write the shard report {}", path.display()))
    }
}

fn merge_hist(into: &mut Histogram<u64>, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        bail!("a shard histogram payload is empty; refusing to lose samples");
    }
    let hist = decode(bytes)?;
    into.add(&hist)
        .map_err(|err| anyhow::anyhow!("{err}"))
        .context("could not merge shard histograms")?;
    Ok(())
}

pub fn merge(reports: &[ShardReport]) -> Result<Summary> {
    let mut stats = WorkerStats::new();
    let mut elapsed_s = 0.0f64;
    let mut dropped = 0u64;
    let mut steps: Vec<(String, WorkerStats)> = Vec::new();
    let mut timeline: Vec<(Sample, Histogram<u64>, Histogram<u64>)> = Vec::new();

    for report in reports {
        if !report.elapsed_s.is_finite() || report.elapsed_s < 0.0 || report.elapsed_s > 1e12 {
            bail!("shard report has an invalid elapsed time");
        }
        let shard = &report.stats;
        stats.attempted = stats.attempted.saturating_add(shard.attempted);
        stats.completed = stats.completed.saturating_add(shard.completed);
        stats.transport_errors = stats
            .transport_errors
            .saturating_add(shard.transport_errors);
        stats.http_errors = stats.http_errors.saturating_add(shard.http_errors);
        stats.server_errors = stats.server_errors.saturating_add(shard.server_errors);
        stats.checks_failed = stats.checks_failed.saturating_add(shard.checks_failed);
        stats.ok = stats.ok.saturating_add(shard.ok);
        stats.bytes = stats.bytes.saturating_add(shard.bytes);
        merge_hist(&mut stats.latency_us, &shard.latency)?;
        merge_hist(&mut stats.ttfb_us, &shard.ttfb)?;
        merge_hist(&mut stats.corrected_us, &shard.corrected)?;
        merge_hist(&mut stats.queue_us, &shard.queue)?;
        for (code, count) in &shard.status {
            let entry = stats.status.entry(*code).or_insert(0);
            *entry = entry.saturating_add(*count);
        }
        elapsed_s = elapsed_s.max(report.elapsed_s);
        dropped = dropped.saturating_add(report.dropped);

        for step in &shard.steps {
            let index = match steps.iter().position(|(name, _)| name == &step.name) {
                Some(index) => index,
                None => {
                    steps.push((step.name.clone(), WorkerStats::new()));
                    steps.len() - 1
                }
            };
            let target = &mut steps[index].1;
            target.attempted = target.attempted.saturating_add(step.attempted);
            target.completed = target.completed.saturating_add(step.completed);
            target.transport_errors = target
                .transport_errors
                .saturating_add(step.transport_errors);
            target.http_errors = target.http_errors.saturating_add(step.http_errors);
            target.checks_failed = target.checks_failed.saturating_add(step.checks_failed);
            target.capture_errors = target.capture_errors.saturating_add(step.capture_errors);
            target.ok = target.ok.saturating_add(step.ok);
            target.bytes = target.bytes.saturating_add(step.bytes);
            merge_hist(&mut target.latency_us, &step.latency)?;
            merge_hist(&mut target.ttfb_us, &step.ttfb)?;
        }

        for blob in &report.timeline {
            // Shards can start at different wall times; merge by the absolute
            // second, never by array position.
            let index = match timeline
                .iter()
                .position(|(sample, _, _)| sample.second == blob.sample.second)
            {
                Some(index) => index,
                None => {
                    timeline.push((
                        blob.sample.clone(),
                        crate::metrics::new_hist(),
                        crate::metrics::new_hist(),
                    ));
                    timeline.len() - 1
                }
            };
            let slot = &mut timeline[index];
            slot.0.rps += blob.sample.rps;
            slot.0.completed += blob.sample.completed;
            slot.0.errors += blob.sample.errors;
            if blob.sample.second > slot.0.second {
                slot.0.second = blob.sample.second;
            }
            merge_hist(&mut slot.1, &blob.latency)?;
            merge_hist(&mut slot.2, &blob.corrected)?;
        }
    }

    timeline.sort_by(|left, right| left.0.second.total_cmp(&right.0.second));
    let elapsed = Duration::from_secs_f64(elapsed_s.max(1e-9));
    let mut summary = summarize(stats, elapsed, dropped);
    summary.timeline = timeline
        .into_iter()
        .map(|(mut sample, latency, corrected)| {
            let interval = Percentiles::from_hist_us(&latency);
            let fixed = Percentiles::from_hist_us(&corrected);
            sample.p50_ms = interval.p50;
            sample.p99_ms = interval.p99;
            sample.corrected_p50_ms = fixed.p50;
            sample.corrected_p99_ms = fixed.p99;
            sample
        })
        .collect();
    summary.steps = steps
        .into_iter()
        .map(|(name, merged)| StepSummary {
            name,
            attempted: merged.attempted,
            completed: merged.completed,
            errors: merged.transport_errors,
            http_errors: merged.http_errors,
            ok: merged.ok,
            checks_failed: merged.checks_failed,
            capture_errors: merged.capture_errors,
            bytes: merged.bytes,
            // Steps are active for the whole merged window; see engine::step_summary.
            rps: merged.completed as f64 / elapsed_s.max(1e-9),
            latency_ms: Percentiles::from_hist_us(&merged.latency_us),
            ttfb_ms: Percentiles::from_hist_us(&merged.ttfb_us),
        })
        .collect();
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats_with(micros: u64) -> WorkerStats {
        let mut stats = WorkerStats::new();
        stats.attempted = 1;
        stats.completed = 1;
        stats.ok = 1;
        stats.latency_us.record(micros).unwrap();
        stats.ttfb_us.record(micros / 2).unwrap();
        stats.corrected_us.record(micros).unwrap();
        stats.queue_us.record(0).unwrap();
        stats
    }

    #[test]
    fn histograms_are_base64_strings_on_the_wire() {
        let report = ShardReport::from_parts("http://x/", 1.0, 0, &stats_with(1_000), &[], &[]);
        let value = serde_json::to_value(&report).unwrap();
        assert!(
            value["stats"]["latency"].is_string(),
            "latency must be base64 text"
        );
        assert!(
            value["stats"]["queue"].is_string(),
            "queue must be base64 text"
        );
        let decoded: ShardReport = serde_json::from_value(value).unwrap();
        assert!(decode(&decoded.stats.latency).is_ok());
    }

    #[test]
    fn empty_histogram_payload_is_an_error() {
        let mut stats = WorkerStats::new();
        assert!(merge_hist(&mut stats.latency_us, &[]).is_err());
    }

    #[test]
    fn shard_round_trip_merges_counters_and_histograms() {
        let a = ShardReport::from_parts("http://x/", 2.0, 0, &stats_with(1_000), &[], &[]);
        let b = ShardReport::from_parts("http://x/", 2.0, 3, &stats_with(3_000), &[], &[]);
        let summary = merge(&[a, b]).unwrap();
        assert_eq!(summary.completed, 2);
        assert_eq!(summary.dropped, 3);
        assert!(summary.latency_ms.p50 >= 1.0);
        assert!(summary.latency_ms.max >= 3.0);
    }
}
