use super::*;
use crate::usage_log::{
    Outcome, RejectedAttempt, UpstreamError, line::with_full, upgrade_issues::UpgradeIssues,
};

fn line<'a>(endpoint: &'a str, status: u16, ms: f64, model: Option<&'a str>) -> Line<'a> {
    Line {
        endpoint,
        status,
        duration_ms: ms,
        request_class: Some("main"),
        model,
        usage_status: "complete",
        input_tokens: Some(10),
        output_tokens: Some(5),
        cache_read_input_tokens: Some(0),
        ..Line::blank()
    }
}

/// What a gateway without requests in progress has counted: `lines`.
fn counted(lines: &[Line<'_>]) -> Metrics {
    let metrics = Metrics::new(Gauge::default());
    lines.iter().for_each(|line| metrics.record(line));
    metrics
}

/// The metric `name` as a collector gets it.
fn exported(metrics: &Metrics, name: &str) -> serde_json::Value {
    let export: serde_json::Value =
        serde_json::from_slice(&metrics.otlp(br#"{"attributes":[]}"#)).unwrap();
    let list = &export["resourceMetrics"][0]["scopeMetrics"][0]["metrics"];
    let metric = list.as_array().unwrap().iter().find(|m| m["name"] == name);
    metric.unwrap().clone()
}

/// The points of the counter `name`: each number, and the attributes' values.
fn points(metrics: &Metrics, name: &str) -> Vec<(String, Vec<String>)> {
    let text = |value: &serde_json::Value| {
        let value = value.as_object().unwrap().values().next().unwrap();
        value.as_str().unwrap().to_owned()
    };
    let points = exported(metrics, name)["sum"]["dataPoints"].clone();
    let points = points.as_array().unwrap().iter().map(|point| {
        let attributes = point["attributes"].as_array().unwrap();
        (
            point["asInt"].as_str().unwrap().to_owned(),
            attributes.iter().map(|a| text(&a["value"])).collect(),
        )
    });
    points.collect()
}

#[test]
fn totals_are_cumulative_and_encode_as_otlp_json() {
    let active = Gauge::default();
    let _in_progress = [active.reserve(), active.reserve()];
    let mut metrics = Metrics::new(active);
    metrics.start_ns = 1;
    metrics.lost_to_log = 2.into();
    metrics.lost_to_otlp = 3.into();
    for (status, ms, model, cost) in [
        (200, 3.0, Some("m"), None),
        (200, 700.0, Some("m"), Some(1_500_000_000_000)),
        (529, 1.0, None, None),
    ] {
        metrics.record(&Line {
            cost,
            ..line("/v1/messages", status, ms, model)
        });
    }
    let requests = exported(&metrics, "wye.requests");
    assert_eq!(requests["unit"], "{request}");
    let requests = &requests["sum"]["dataPoints"];
    assert_eq!(requests.as_array().unwrap().len(), 2);
    assert_eq!(requests[0]["asInt"], "2");
    assert_eq!(requests[0]["startTimeUnixNano"], "1");
    assert_eq!(requests[1]["attributes"][1]["value"]["intValue"], "529");

    let duration = exported(&metrics, "wye.request.duration");
    assert_eq!(duration["unit"], "s");
    let duration = &duration["histogram"]["dataPoints"][0];
    assert_eq!(duration["count"], "3");
    assert_eq!(duration["sum"], 0.704);
    let buckets = duration["bucketCounts"].as_array().unwrap();
    let bounds = duration["explicitBounds"].as_array().unwrap();
    assert_eq!(buckets.len(), bounds.len() + 1);
    assert_eq!((&bounds[0], &bounds[7]), (&0.005.into(), &1.0.into()));
    assert_eq!(buckets[0], "2", "1 and 3 ms fall in the first bucket");
    assert_eq!(buckets[7], "1", "700 ms falls in the 1 s bucket");

    let tokens = points(&metrics, "wye.tokens");
    let kinds = tokens.iter().map(|(n, of)| (&**n, &*of[0], &*of[2]));
    assert_eq!(
        kinds.collect::<Vec<_>>(),
        [("20", "input", "main"), ("10", "output", "main")],
        "zero counts are skipped"
    );

    let cost = exported(&metrics, "wye.cost");
    assert_eq!(cost["unit"], "USD");
    let cost = cost["sum"]["dataPoints"].as_array().unwrap();
    assert_eq!((cost.len(), &cost[0]["asDouble"]), (1, &1.5.into()));

    assert_eq!(points(&metrics, "wye.records.dropped")[0].0, "5");
    let active = exported(&metrics, "wye.requests.active");
    assert_eq!(active["gauge"]["dataPoints"][0]["asInt"], "2");
}

/// Under the names that a collector's Prometheus exporter would give them.
#[test]
fn prometheus_gets_every_metric_as_text() {
    let active = Gauge::default();
    let _in_progress = active.reserve();
    let metrics = Metrics::new(active);
    metrics.lost_to_log.fetch_add(7, Ordering::Relaxed);
    with_full(|line| metrics.record(line));
    metrics.record(&line("/v1/messages", 400, 400_000.0, None));
    metrics.record(&line("/v1/messages", 400, 50.0, None));
    let text = metrics.prometheus();
    let (before, after) = text.split_once("# HELP wye_request_duration_").unwrap();
    assert_eq!(
        before,
        r#"# HELP wye_requests_total Requests that have ended
# TYPE wye_requests_total counter
wye_requests_total{http_route="/v1/messages",wye_upstream="a",http_response_status_code="200",wye_outcome="upstream_error"} 1
wye_requests_total{http_route="/v1/messages",http_response_status_code="400",wye_outcome="completed"} 2
"#
    );
    let (duration, after) = after.split_once("# HELP wye_time_to_first_").unwrap();
    let (_, second) = duration
        .split_once("_count{http_route=\"/v1/messages\",wye_outcome=\"upstream_error\"} 1\n")
        .unwrap();
    let series = r#"http_route="/v1/messages",wye_outcome="completed""#;
    assert_eq!(
        second.replace(series, "*"),
        r#"wye_request_duration_seconds_bucket{*,le="0.005"} 0
wye_request_duration_seconds_bucket{*,le="0.01"} 0
wye_request_duration_seconds_bucket{*,le="0.025"} 0
wye_request_duration_seconds_bucket{*,le="0.05"} 1
wye_request_duration_seconds_bucket{*,le="0.1"} 1
wye_request_duration_seconds_bucket{*,le="0.25"} 1
wye_request_duration_seconds_bucket{*,le="0.5"} 1
wye_request_duration_seconds_bucket{*,le="1"} 1
wye_request_duration_seconds_bucket{*,le="2.5"} 1
wye_request_duration_seconds_bucket{*,le="5"} 1
wye_request_duration_seconds_bucket{*,le="10"} 1
wye_request_duration_seconds_bucket{*,le="30"} 1
wye_request_duration_seconds_bucket{*,le="60"} 1
wye_request_duration_seconds_bucket{*,le="300"} 1
wye_request_duration_seconds_bucket{*,le="+Inf"} 2
wye_request_duration_seconds_sum{*} 400.05
wye_request_duration_seconds_count{*} 2
"#
    );
    let of = r#"gen_ai_response_model="m",wye_request_class="compaction",wye_upstream="a""#;
    let (first_token, after) = after.split_once("# HELP wye_tokens_").unwrap();
    let sum_and_count = r#"wye_time_to_first_token_seconds_sum{*} 0.001
wye_time_to_first_token_seconds_count{*} 1
"#;
    let first_token = first_token.replace(of, "*");
    assert!(first_token.ends_with(sum_and_count), "{first_token}");
    let after: Vec<_> = after.lines().filter(|line| !line.contains('#')).collect();
    assert_eq!(
        after[1..].join("\n").replace(of, "*"),
        r#"wye_tokens_total{gen_ai_token_type="input",*} 1
wye_tokens_total{gen_ai_token_type="output",*} 2
wye_tokens_total{gen_ai_token_type="cache_read",*} 4
wye_tokens_total{gen_ai_token_type="cache_creation",*} 3
wye_cost_USD_total{*} 0.000000000005
wye_upgrade_issues_total{wye_upgrade_target="claude-opus-5-5",wye_upgrade_rule="sampling"} 1
wye_failovers_total{wye_failover_upstream="b",wye_failover_reason="connect"} 1
wye_tool_calls_total{gen_ai_tool_name="Bash"} 1
wye_cache_misses_total{wye_cache_miss="compaction"} 1
wye_cache_misses_total{wye_cache_miss="after_compaction"} 0
wye_cache_misses_total{wye_cache_miss="unexplained"} 0
wye_records_dropped_total 7
wye_requests_active 1"#
    );
    let kinds = text.lines().filter_map(|line| line.strip_prefix("# TYPE "));
    let not_counters: Vec<_> = kinds
        .filter(|kind| !kind.ends_with("_total counter"))
        .collect();
    assert_eq!(
        not_counters,
        [
            "wye_request_duration_seconds histogram",
            "wye_time_to_first_token_seconds histogram",
            "wye_requests_active gauge"
        ]
    );
}

/// A provider's answer names the model, so the text may hold anything.
#[test]
fn a_label_can_hold_any_text() {
    let odd = "a\"b\\c\nd{e}é";
    let metrics = counted(&[line("/v1/messages", 200, 1.0, Some(odd))]);
    let text = metrics.prometheus();
    let expected = r#"gen_ai_response_model="a\"b\\c\nd{e}é",wye_request_class="main"} 10"#;
    assert!(text.contains(expected), "{text}");
    let point = &points(&metrics, "wye.tokens")[0];
    assert_eq!(point.1[1], odd);
}

#[test]
fn series_beyond_the_limit_are_counted_not_kept() {
    let routes: Vec<String> = (0..MAX_SERIES + 5).map(|i| format!("/r{i}")).collect();
    let lines: Vec<_> = routes.iter().map(|r| line(r, 200, 1.0, None)).collect();
    let metrics = counted(&lines);
    assert_eq!(points(&metrics, "wye.requests").len(), MAX_SERIES);
    let dropped = points(&metrics, "wye.records.dropped");
    assert_eq!(dropped[0].0, "10", "5 request and 5 duration series");
}

#[test]
fn cache_misses_are_counted_by_reason() {
    let missed = |cache_miss| Line {
        cache_miss,
        ..line("/v1/messages", 200, 1.0, None)
    };
    let metrics = counted(&[
        missed(Some(CacheMiss::Unexplained)),
        missed(Some(CacheMiss::AfterCompaction)),
        missed(Some(CacheMiss::Unexplained)),
        missed(None),
    ]);
    let counts = points(&metrics, "wye.cache.misses");
    let counts: Vec<_> = counts.iter().map(|(n, of)| (&*of[0], &**n)).collect();
    assert_eq!(
        counts,
        [
            ("compaction", "0"),
            ("after_compaction", "1"),
            ("unexplained", "2")
        ]
    );
}

#[test]
fn tool_calls_are_summed_by_name() {
    let mut scanner = gateway_core::usage::MessagesUsageScanner::new();
    for name in ["Bash", "Read", "Bash"] {
        scanner.feed(
            format!(
                "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"content_block\":{{\"type\":\"tool_use\",\"name\":\"{name}\",\"input\":{{}}}}}}\n\n"
            )
            .as_bytes(),
        );
    }
    let calls = scanner.finish().tool_calls.unwrap();
    let called = || Line {
        tool_calls: Some(crate::usage_log::line::ToolCallsField(&calls)),
        ..line("/v1/messages", 200, 1.0, None)
    };
    let metrics = counted(&[called(), called()]);
    let calls = points(&metrics, "wye.tool.calls");
    let calls: Vec<_> = calls.iter().map(|(n, of)| (&*of[0], &**n)).collect();
    assert_eq!(calls, [("Bash", "4"), ("Read", "2")]);
}

#[test]
fn providers_and_request_classes_split_a_model() {
    let sent = |upstream, request_class| Line {
        upstream: Some(upstream),
        request_class: Some(request_class),
        cost: Some(1_000_000_000_000),
        ..line("/v1/messages", 200, 3.0, Some("m"))
    };
    let metrics = counted(&[
        sent("a", "main"),
        sent("b", "main"),
        sent("a", "subagent"),
        sent("a", "main"),
    ]);
    let requests = points(&metrics, "wye.requests");
    let requests: Vec<_> = requests.iter().map(|(n, of)| (&**n, &*of[1])).collect();
    assert_eq!(requests, [("3", "a"), ("1", "b")]);
    let tokens = points(&metrics, "wye.tokens");
    let input = tokens.iter().filter(|(_, of)| of[0] == "input");
    let input: Vec<_> = input.map(|(n, of)| (&**n, &*of[2], &*of[3])).collect();
    assert_eq!(
        input,
        [
            ("20", "main", "a"),
            ("10", "main", "b"),
            ("10", "subagent", "a")
        ]
    );
    let costs = exported(&metrics, "wye.cost")["sum"]["dataPoints"].clone();
    let costs = costs.as_array().unwrap().iter();
    let costs: Vec<_> = costs.map(|point| &point["asDouble"]).collect();
    assert_eq!(costs, [2.0, 1.0, 1.0]);
}

/// Answers that aren't streamed have none.
#[test]
fn first_tokens_are_timed_by_model_and_provider() {
    let answered = |upstream, first_token_ms| Line {
        upstream: Some(upstream),
        first_token_ms,
        ..line("/v1/messages", 200, 3_000.0, Some("m"))
    };
    let metrics = counted(&[
        answered("a", Some(250.0)),
        answered("a", None),
        answered("b", None),
        answered("c", Some(40.0)),
        answered("a", Some(1_500.0)),
    ]);
    let times = exported(&metrics, "wye.time_to_first_token");
    assert_eq!(times["unit"], "s");
    let points = times["histogram"]["dataPoints"].as_array().unwrap().iter();
    let points: Vec<_> = points
        .map(|point| {
            let upstream = &point["attributes"][2]["value"]["stringValue"];
            serde_json::json!([upstream, point["count"], point["sum"]])
        })
        .collect();
    assert_eq!(
        serde_json::json!(points),
        serde_json::json!([["a", "2", 1.75], ["c", "1", 0.04]])
    );
}

/// Zero would say that it was free.
#[test]
fn a_model_without_a_price_has_no_cost() {
    let metrics = counted(&[line("/v1/messages", 200, 1.0, Some("m"))]);
    assert_eq!(points(&metrics, "wye.tokens").len(), 2);
    assert!(points(&metrics, "wye.cost").is_empty());
}

#[test]
fn upstream_errors_of_every_kind_are_one_outcome_series() {
    let failed = |error| Line {
        outcome: Outcome::UpstreamError(error),
        ..line("/v1/messages", 502, 1.0, None)
    };
    let metrics = counted(&[
        failed(UpstreamError::ConnectRefused),
        failed(UpstreamError::Reset),
    ]);
    let requests = points(&metrics, "wye.requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "2");
    assert_eq!(requests[0].1.last().unwrap(), "upstream_error");
    let durations = &exported(&metrics, "wye.request.duration")["histogram"]["dataPoints"];
    assert_eq!(durations.as_array().unwrap().len(), 1);
}

#[test]
fn failovers_name_the_rejecting_upstream_apart_from_the_answering_one() {
    let rejected = [RejectedAttempt {
        upstream: "a".into(),
        reason: FailoverReason::RateLimited,
    }];
    let metrics = counted(&[Line {
        upstream: Some("b"),
        failovers: &rejected,
        ..line("/v1/messages", 200, 1.0, None)
    }]);
    let failovers = points(&metrics, "wye.failovers");
    assert_eq!(failovers, [("1".into(), vec!["a".into(), "429".into()])]);
}

/// Dashboards are shared more widely than the report that names people.
#[test]
fn an_upgrade_issue_is_counted_without_a_name() {
    let metrics = counted(&[]);
    with_full(|line| {
        for subject in [Some("alice"), Some("bob")] {
            metrics.record(&Line {
                subject,
                upgrade_issues: line.upgrade_issues.as_ref().map(|issues| UpgradeIssues {
                    findings: issues.findings,
                    targets: issues.targets,
                }),
                ..self::line("/v1/messages", 400, 1.0, None)
            });
        }
    });
    let issues = points(&metrics, "wye.upgrade.issues");
    assert_eq!(
        issues,
        [(
            "2".into(),
            vec!["claude-opus-5-5".into(), "sampling".into()]
        )]
    );
}
