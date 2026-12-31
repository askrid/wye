//! The gated metrics and their limits: `compare` of two reports, `median`
//! to merge rounds into one report, and `diff`, a comparison without limits.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::stats;

/// The most a `*_release_max_us` metric may read, whatever the reference.
const RELEASE_CEILING_US: f64 = 1_000_000.0;

/// Gated metrics as (name, relative tolerance, absolute tolerance). Lower is
/// better for all of them. The tolerances come from the spread of repeated
/// runs of unchanged code on the development laptop, for the TLS and the
/// allocation rows also from twenty gates of commits in December 2026. Two
/// comparisons of unchanged code on GitHub's machines, where the gate runs,
/// stayed within all of them.
///
/// About half of what a run measures has no limit and no row in the gate's
/// table. `wye-bench diff` prints it from the result files: most p99s (time to
/// first byte went from -521 to 1694 µs between identical runs), the memory of
/// the whole process, what the added times are computed from, and most of the
/// variants' latencies. So are the allocations of an agent-shaped upload,
/// which swing about 20% with read timing, except on the `failover_` variant:
/// there every kept chunk is an allocation, which makes the count steady
/// (99.3 and 99.6 in two runs).
const GATES: &[(&str, f64, f64)] = &[
    // Plain HTTP/1.1 upstream.
    ("unary_added_p50_us", 0.20, 40.0),
    ("unary_added_p99_us", 0.50, 400.0),
    ("sse_ttfb_added_p50_us", 0.40, 300.0),
    ("sse_event_added_p50_us", 0.20, 160.0),
    ("sse_event_added_p99_us", 0.50, 150.0),
    ("throughput_cpu_ms_per_mb", 0.12, 0.05),
    ("idle_rss_kb_per_stream", 0.10, 2.0),
    // TLS + HTTP/2 upstream, the production path; noisier on this machine.
    ("tls_unary_added_p50_us", 0.20, 40.0),
    ("tls_sse_ttfb_added_p50_us", 0.40, 300.0),
    ("tls_sse_event_added_p50_us", 0.50, 100.0),
    ("tls_sse_event_added_p99_us", 0.50, 300.0),
    ("tls_throughput_cpu_ms_per_mb", 0.25, 0.05),
    ("tls_idle_rss_kb_per_stream", 0.15, 2.0),
    // CPU per request, and Wye with gateway tokens (plain path): the
    // credential check costs per request, so these catch auth regressions.
    ("unary_cpu_us_per_request", 0.20, 10.0),
    ("tls_unary_cpu_us_per_request", 0.10, 5.0),
    ("auth_unary_cpu_us_per_request", 0.20, 10.0),
    ("auth_unary_added_p50_us", 0.20, 40.0),
    ("auth_sse_ttfb_added_p50_us", 0.40, 350.0),
    ("auth_unary_failed_requests", 0.0, 0.0),
    // Heap allocations (alloc-stats build). Nearly deterministic, so the
    // limits catch one extra allocation per request, stream, or event. A
    // relative part would let one through from 25 a request on.
    ("alloc_unary_per_request", 0.0, 0.5),
    ("alloc_unary_bytes_per_request", 0.02, 256.0),
    ("alloc_auth_unary_per_request", 0.0, 0.5),
    ("alloc_sse_per_stream", 0.02, 0.5),
    ("alloc_sse_per_event", 0.0, 0.05),
    ("alloc_idle_live_bytes_per_stream", 0.05, 1024.0),
    // Idle streams after an agent-sized (512 KB) request, and on the TLS +
    // HTTP/2 upstream: the production shape of per-stream memory.
    (
        "alloc_idle_after_upload_live_bytes_per_stream",
        0.10,
        2048.0,
    ),
    ("alloc_tls_idle_live_bytes_per_stream", 0.05, 1024.0),
    (
        "alloc_tls_idle_after_upload_live_bytes_per_stream",
        0.10,
        2048.0,
    ),
    // A client that stops reading: bounded by the upstream stream window.
    ("alloc_tls_stalled_live_bytes_per_stream", 0.05, 65_536.0),
    // Uploads vary about 5% with how the body arrives in chunks.
    ("alloc_upload_per_request", 0.15, 2.0),
    ("alloc_upload_bytes_per_request", 0.15, 0.0),
    // Realistic workloads: agent-sized uploads and token-paced streams at scale.
    // These load the whole machine, so latency tolerances are wide; CPU per
    // unit of work and memory per stream are the precise signals.
    ("upload_added_p50_us", 0.30, 1_000.0),
    ("upload_cpu_ms_per_mb", 0.20, 0.1),
    ("tls_upload_added_p50_us", 0.50, 1_000.0),
    ("tls_upload_cpu_ms_per_mb", 0.25, 0.1),
    ("tls_paced_event_added_p50_us", 0.50, 1_000.0),
    ("tls_paced_event_added_p99_us", 0.50, 2_000.0),
    ("tls_paced_cpu_us_per_event", 0.25, 2.0),
    ("tls_paced_rss_kb_per_stream", 0.15, 1.0),
    // The agent-shaped upload (plain path), and the variant whose cost grows
    // with the request body: model permissions (`models_`, the repeated-key
    // check).
    ("agent_upload_cpu_ms_per_mb", 0.20, 0.1),
    ("models_unary_cpu_us_per_request", 0.20, 10.0),
    ("models_unary_added_p50_us", 0.20, 40.0),
    ("models_agent_upload_cpu_ms_per_mb", 0.25, 0.1),
    ("alloc_models_unary_per_request", 0.0, 0.5),
    ("agent_upload_failed_requests", 0.0, 0.0),
    ("models_unary_failed_requests", 0.0, 0.0),
    ("models_upload_failed_requests", 0.0, 0.0),
    ("models_agent_upload_failed_requests", 0.0, 0.0),
    // CPU per token-sized event, unpaced (plain path): the Messages usage
    // scanner, and Wye on an OpenAI upstream with the mock framing OpenAI
    // Responses streams and JSON (the Responses scanners).
    ("sse_cpu_us_per_event", 0.25, 0.5),
    ("openai_sse_cpu_us_per_event", 0.25, 0.5),
    ("openai_unary_cpu_us_per_request", 0.20, 10.0),
    ("openai_unary_added_p50_us", 0.20, 40.0),
    ("openai_sse_ttfb_added_p50_us", 0.40, 350.0),
    ("openai_unary_failed_requests", 0.0, 0.0),
    // A Bedrock upstream: every request held until its model and the model
    // id rewritten (`anthropic.` prefix).
    ("bedrock_unary_cpu_us_per_request", 0.20, 10.0),
    ("bedrock_unary_added_p50_us", 0.20, 40.0),
    ("bedrock_unary_failed_requests", 0.0, 0.0),
    ("alloc_bedrock_unary_per_request", 0.0, 0.5),
    ("alloc_bedrock_unary_bytes_per_request", 0.02, 256.0),
    // Two upstreams, which fail over: every request body kept (shared chunks,
    // not copies) until the response arrives. Gated like models_, whose cost
    // also grows with the body.
    ("failover_unary_cpu_us_per_request", 0.20, 10.0),
    ("failover_unary_added_p50_us", 0.20, 40.0),
    ("failover_agent_upload_cpu_ms_per_mb", 0.25, 0.1),
    ("alloc_failover_unary_per_request", 0.0, 0.5),
    ("alloc_failover_unary_bytes_per_request", 0.02, 256.0),
    ("alloc_failover_agent_upload_per_request", 0.15, 2.0),
    ("failover_unary_failed_requests", 0.0, 0.0),
    ("failover_upload_failed_requests", 0.0, 0.0),
    ("failover_agent_upload_failed_requests", 0.0, 0.0),
    // The first upstream rejects every fourth request before reading it:
    // rejected requests move on. An upload rejected after its body was
    // delivered whole is ambiguous and answered as it is, which happens
    // rarely (8 in 19,264 in a 10 s load), hence the allowance on uploads;
    // before the hand-back distinguished an upload cut short, 5% failed.
    ("refused_unary_failed_requests", 0.0, 0.0),
    ("refused_upload_failed_requests", 0.0, 3.0),
    ("refused_agent_upload_failed_requests", 0.0, 3.0),
    // OTLP export runs off the data path, so it must cost no request time.
    ("otlp_unary_cpu_us_per_request", 0.20, 10.0),
    ("otlp_unary_added_p50_us", 0.20, 40.0),
    ("otlp_unary_failed_requests", 0.0, 0.0),
    // Stress (TLS path). Cold connections swing 3-9 ms with machine load, so
    // that gate only catches connections set up one after another. Stalled
    // clients: memory per stream is the precise signal (default HTTP/2
    // windows: 3.3 MB, and other streams failed).
    ("tls_cold_unary_added_p50_us", 1.50, 7_000.0),
    ("tls_mixed_event_added_p50_us", 0.50, 1_000.0),
    ("tls_mixed_event_added_p99_us", 0.50, 2_000.0),
    ("tls_mixed_upload_added_p50_us", 0.50, 1_000.0),
    ("tls_stalled_event_added_p99_us", 0.50, 3_000.0),
    ("tls_stalled_rss_kb_per_stream", 0.20, 200.0),
    ("tls_cold_failed_requests", 0.0, 0.0),
    ("tls_stress_failed_requests", 0.0, 0.0),
    // Any failed request or dropped stream is a regression.
    ("unary_failed_requests", 0.0, 0.0),
    ("upload_failed_requests", 0.0, 0.0),
    ("tls_unary_failed_requests", 0.0, 0.0),
    ("tls_upload_failed_requests", 0.0, 0.0),
    ("tls_paced_failed_streams", 0.0, 0.0),
    // Streams that failed or ended short, in the latency and CPU-per-event
    // scenarios of each gateway variant.
    ("sse_failed_streams", 0.0, 0.0),
    ("tls_sse_failed_streams", 0.0, 0.0),
    ("auth_sse_failed_streams", 0.0, 0.0),
    ("models_sse_failed_streams", 0.0, 0.0),
    ("otlp_sse_failed_streams", 0.0, 0.0),
    ("openai_sse_failed_streams", 0.0, 0.0),
    ("bedrock_sse_failed_streams", 0.0, 0.0),
    ("failover_sse_failed_streams", 0.0, 0.0),
    ("refused_sse_failed_streams", 0.0, 0.0),
    // Guard the property, not the microseconds: a release that waits for the
    // next upstream write would take seconds.
    ("cancel_upstream_release_max_us", 1.0, 20_000.0),
    ("tls_cancel_upstream_release_max_us", 1.0, 20_000.0),
];

/// What a comparison lets pass.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Allowed {
    /// The metrics that may regress, for an approved tradeoff: names, or
    /// patterns such as `alloc_*` and `*_failed_requests`. They read
    /// `accepted` instead of `REGRESSED` past their limit.
    pub(crate) accept: Vec<String>,
    /// A metric the reference lacks passes as `new` instead of failing: the
    /// reference is another commit's run, which may predate the metric.
    pub(crate) allow_new: bool,
}

impl Allowed {
    fn accepts(&self, name: &str) -> bool {
        self.accept
            .iter()
            .any(|p| match (p.strip_prefix('*'), p.strip_suffix('*')) {
                (Some(suffix), _) => name.ends_with(suffix),
                (None, Some(prefix)) => name.starts_with(prefix),
                (None, None) => name == p,
            })
    }
}

/// Prints a comparison table; returns false if a metric regressed or is
/// missing, unless that is accepted.
pub(crate) fn compare(reference: &str, current: &str, allowed: &Allowed) -> bool {
    let (reference, current) = (load(reference), load(current));
    if reference["machine"] != current["machine"] {
        eprintln!("warning: the reference ran on a different machine; comparison is unreliable");
    }
    println!(
        "{:36} {:>10} {:>10} {:>10}  result",
        "metric", "reference", "current", "limit"
    );
    let mut ok = true;
    for &(name, rel, abs) in GATES {
        let accepted = allowed.accepts(name);
        let (b, c) = match (
            reference["metrics"][name].as_f64(),
            current["metrics"][name].as_f64(),
        ) {
            (b, Some(c)) if b.is_some() || allowed.allow_new => (b, c),
            // `missing` fails the gate, and `absent` doesn't.
            _ => {
                println!("{name:36} {}", if accepted { "absent" } else { "missing" });
                ok &= accepted;
                continue;
            }
        };
        let limit = limit(name, rel, abs, b);
        let result = match limit {
            Some(limit) if c > limit && accepted => "accepted",
            Some(limit) if c > limit => {
                ok = false;
                "REGRESSED"
            }
            _ if b.is_none() => "new",
            _ => "ok",
        };
        let shown = |value: Option<f64>| value.map_or("-".to_owned(), |v| format!("{v:.2}"));
        println!(
            "{name:36} {:>10} {c:>10.2} {:>10}  {result}",
            shown(b),
            shown(limit)
        );
    }
    ok
}

/// The most `name` may read given the reference's value `reference`, or, for
/// a metric the reference lacks, only a limit that does not depend on it.
fn limit(name: &str, rel: f64, abs: f64, reference: Option<f64>) -> Option<f64> {
    // An absolute count: failures the reference had are no allowance.
    if stats::counts_failures(name) {
        return Some(abs);
    }
    // A broken reference (5 s, the scenario's timeout) is no allowance either:
    // past a second, the upstream request was not released.
    let release = name.ends_with("_release_max_us");
    let Some(b) = reference else {
        return release.then_some(RELEASE_CEILING_US);
    };
    // Added latency can be near zero or negative (noise); the absolute floor
    // absorbs that.
    let limit = b.max(0.0) * (1.0 + rel) + abs;
    Some(if release {
        limit.min(RELEASE_CEILING_US)
    } else {
        limit
    })
}

/// Writes to `out` the report of `runs` (results of one `wye-bench run`
/// each) merged per metric ([`stats::merge`]): rounds alternated with
/// another binary merge as one run of `--repeat` would.
pub(crate) fn median(out: &str, runs: &[&str]) {
    let reports: Vec<Value> = runs.iter().map(|path| load(path)).collect();
    let metrics: Vec<BTreeMap<String, f64>> = reports
        .iter()
        .map(|report| {
            report["metrics"]
                .as_object()
                .unwrap()
                .iter()
                // `null`: a gateway produced no samples.
                .map(|(name, value)| (name.clone(), value.as_f64().unwrap_or(f64::NAN)))
                .collect()
        })
        .collect();
    let mut report = reports[0].clone();
    report["repeat"] = runs.len().into();
    report["metrics"] = serde_json::to_value(stats::merge(&metrics)).unwrap();
    std::fs::write(out, serde_json::to_string_pretty(&report).unwrap() + "\n").unwrap();
}

/// Prints every metric of two reports and `b`'s change relative to `a`,
/// with no limits and no verdict: for effects below the gate's tolerances
/// (`scripts/bench.sh ab`).
pub(crate) fn diff(a: &str, b: &str) {
    println!("{:36} {:>10} {:>10} {:>8}", "metric", "a", "b", "change");
    for line in diff_lines(&load(a), &load(b)) {
        println!("{line}");
    }
}

/// One line per metric of `a`: both values and `b`'s change.
fn diff_lines(a: &Value, b: &Value) -> Vec<String> {
    let Some(metrics) = a["metrics"].as_object() else {
        return Vec::new();
    };
    metrics
        .iter()
        .map(|(name, value)| {
            // `null`: a gateway produced no samples.
            let x = value.as_f64().unwrap_or(f64::NAN);
            let y = b["metrics"][name].as_f64().unwrap_or(f64::NAN);
            let change = if x != 0.0 && x.is_finite() && y.is_finite() {
                format!("{:+.1}%", 100.0 * (y - x) / x.abs())
            } else {
                "-".to_owned()
            };
            format!("{name:36} {x:>10.2} {y:>10.2} {change:>8}")
        })
        .collect()
}

fn load(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;
    use wye_testkit::TempDir;

    use super::*;

    /// Writes a report as `dir/name` and returns its path. `changed` are its
    /// metrics that differ from a run where every one reads 100, and no
    /// request fails; `null` is a metric that the run lacks.
    fn report(dir: &Path, name: &str, changed: Value) -> String {
        let mut metrics: BTreeMap<&str, Value> = GATES
            .iter()
            .map(|&(name, ..)| {
                (
                    name,
                    json!(if stats::counts_failures(name) {
                        0.0
                    } else {
                        100.0
                    }),
                )
            })
            .collect();
        for (name, value) in changed.as_object().unwrap() {
            assert!(metrics.insert(name, value.clone()).is_some(), "{name}");
        }
        let path = dir.join(name);
        let report = json!({"machine": {}, "metrics": metrics});
        std::fs::write(&path, report.to_string()).unwrap();
        path.display().to_string()
    }

    #[test]
    fn a_pattern_accepts_the_metrics_it_names() {
        let allowed = Allowed {
            accept: vec![
                "alloc_*".into(),
                "*_failed_requests".into(),
                "sse_failed_streams".into(),
            ],
            ..Allowed::default()
        };
        for name in [
            "alloc_unary_per_request",
            "tls_upload_failed_requests",
            "sse_failed_streams",
        ] {
            assert!(allowed.accepts(name), "{name}");
        }
        for name in ["unary_added_p50_us", "tls_sse_failed_streams"] {
            assert!(!allowed.accepts(name), "{name}");
        }
        assert!(!Allowed::default().accepts("unary_added_p50_us"));
    }

    #[test]
    fn a_regression_fails_unless_it_is_accepted() {
        let dir = TempDir::new("bench-gate");
        let base = report(&dir, "base.json", json!({}));
        let strict = Allowed::default();
        assert!(compare(&base, &base, &strict));
        let accept = |name: &str| Allowed {
            accept: vec![name.into()],
            ..Allowed::default()
        };
        for (name, value) in [
            ("unary_added_p50_us", json!(900.0)),
            ("alloc_unary_per_request", json!(110.0)),
            // The run lacks it.
            ("unary_added_p50_us", Value::Null),
        ] {
            let worse = report(&dir, "worse.json", json!({name: value}));
            assert!(!compare(&base, &worse, &strict), "{name}");
            assert!(
                !compare(&base, &worse, &accept("tls_unary_added_p50_us")),
                "{name}"
            );
            assert!(compare(&base, &worse, &accept(name)), "{name}");
        }
        // A metric that is new needs its own permission.
        let new = Allowed {
            allow_new: true,
            ..Allowed::default()
        };
        let older = report(
            &dir,
            "older.json",
            json!({"bedrock_unary_failed_requests": null}),
        );
        assert!(!compare(&older, &base, &strict));
        assert!(compare(&older, &base, &new));
    }

    #[test]
    fn failures_and_release_times_have_absolute_limits() {
        let dir = TempDir::new("bench-abs");
        let release = "cancel_upstream_release_max_us";
        let compared = |name: &str, reference: Value, current: Value| {
            let reference = report(&dir, "reference.json", json!({name: reference}));
            let current = report(&dir, "current.json", json!({name: current}));
            let new = Allowed {
                allow_new: true,
                ..Allowed::default()
            };
            compare(&reference, &current, &new)
        };
        // The reference failing 5 requests allows the current commit none, and
        // a reference stuck at the 5 s timeout allows no more than a second.
        assert!(!compared("unary_failed_requests", json!(5.0), json!(3.0)));
        assert!(compared("unary_failed_requests", json!(5.0), json!(0.0)));
        assert!(!compared(release, json!(5_000_000.0), json!(2_000_000.0)));
        // A metric the reference lacks still has its absolute limit.
        assert!(!compared("unary_failed_requests", Value::Null, json!(4.0)));
        assert!(!compared(release, Value::Null, json!(2_000_000.0)));
        assert!(compared(release, Value::Null, json!(100.0)));
    }

    #[test]
    fn median_merges_rounds_into_one_report() {
        let dir = TempDir::new("bench-median");
        let rounds: Vec<String> = [(3.0, Some(0.0)), (1.0, None), (2.0, Some(2.0))]
            .iter()
            .enumerate()
            .map(|(i, (latency, failed))| {
                let path = dir.join(format!("round-{i}.json")).display().to_string();
                let report = json!({
                    "machine": {"os": "test"},
                    "repeat": 1,
                    "metrics": {"unary_added_p50_us": latency, "unary_failed_requests": failed},
                });
                std::fs::write(&path, report.to_string()).unwrap();
                path
            })
            .collect();
        let out = dir.join("median.json").display().to_string();
        median(&out, &rounds.iter().map(String::as_str).collect::<Vec<_>>());
        let merged = load(&out);
        assert_eq!(merged["machine"]["os"], "test");
        assert_eq!(merged["repeat"], 3);
        assert_eq!(merged["metrics"]["unary_added_p50_us"], 2.0);
        // Failure counts take the worst round, and a round without samples
        // is worse than any: one round of three failing still fails.
        assert!(merged["metrics"]["unary_failed_requests"].is_null());
    }

    #[test]
    fn diff_shows_each_change_and_nothing_it_cannot_compute() {
        let a = json!({"metrics": {"x": 200.0, "zero": 0.0, "none": null, "gone": 1.0}});
        let b = json!({"metrics": {"x": 150.0, "zero": 5.0, "none": 3.0}});
        let lines = diff_lines(&a, &b);
        let change = |name: &str| {
            let line = lines.iter().find(|l| l.starts_with(name)).unwrap();
            line.split_whitespace().last().unwrap().to_owned()
        };
        assert_eq!(change("x "), "-25.0%");
        // No change against zero, a missing sample, or a metric b lacks.
        assert_eq!(change("zero"), "-");
        assert_eq!(change("none"), "-");
        assert_eq!(change("gone"), "-");
    }
}
