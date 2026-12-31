use super::*;

/// The report of one usage log, all of it.
fn report(input: impl BufRead, paint: Paint) -> std::io::Result<String> {
    let mut summary = Summary::default();
    summary.read(input)?;
    Ok(render(&summary, paint))
}

/// `out` with runs of whitespace as one space: lines wrap at 80 columns.
fn flat(out: &str) -> String {
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The rows of the cache misses.
fn misses(out: &str) -> Vec<String> {
    out.lines()
        .skip_while(|l| !l.starts_with("Cache misses"))
        .skip(2) // the title and the header
        .take_while(|l| !l.is_empty())
        .map(flat)
        .collect()
}

/// The report ignores a field it doesn't know, so one renamed in the usage
/// log alone would leave its column empty without an error.
#[test]
fn every_field_of_a_record_comes_from_the_usage_log() {
    let line = crate::usage_log::full_line();
    // All of them by name: a new one has to be checked here too.
    let Record {
        event,
        unix_ms,
        duration_ms,
        status,
        outcome,
        upstream_error,
        upstream,
        subject,
        client,
        model,
        session_id,
        agent_id,
        request_class,
        prompt_id,
        compaction,
        cache_miss,
        usage_status,
        input_tokens,
        output_tokens,
        cache_creation_input_tokens,
        cache_read_input_tokens,
        cost_usd,
        cost_status,
        pricing_version,
        upgrade_issues,
        tool_durations,
        tool_calls,
        failovers,
        records: _, // of `usage_log_dropped`
    } = serde_json::from_slice(&line).unwrap();
    assert_eq!((&*event, unix_ms, duration_ms), ("request", 1, 1.5));
    assert_eq!(status, Some(200));
    let numbers = [
        input_tokens,
        output_tokens,
        cache_creation_input_tokens,
        cache_read_input_tokens,
    ];
    assert_eq!(numbers, [Some(1), Some(2), Some(3), Some(4)]);
    for (name, field) in [
        ("outcome", outcome),
        ("upstream_error", upstream_error),
        ("upstream", upstream),
        ("subject", subject),
        ("client", client),
        ("model", model),
        ("session_id", session_id),
        ("agent_id", agent_id),
        ("request_class", request_class),
        ("prompt_id", prompt_id),
        ("compaction", compaction),
        ("cache_miss", cache_miss),
        ("usage_status", usage_status),
        ("cost_usd", cost_usd),
        ("cost_status", cost_status),
        ("pricing_version", pricing_version),
    ] {
        assert!(field.is_some(), "{name}");
    }
    let lists = [
        ("upgrade_issues", upgrade_issues.len()),
        ("tool_durations", tool_durations.len()),
        ("tool_calls", tool_calls.len()),
        ("failovers", failovers.len()),
    ];
    assert_eq!(lists.map(|(_, len)| len), [1; 4], "{lists:?}");
}

const LOG: &str = r#"{"event":"request","unix_ms":1000,"path":"/v1/messages","status":200,"outcome":"completed","duration_ms":1500.0,"subject":"alice","session_id":"session-aaaa-1","request_class":"main","prompt_id":"prompt-1111","usage_status":"complete","input_tokens":10,"output_tokens":100,"cache_creation_input_tokens":5000,"cache_read_input_tokens":0,"cache_miss":"unexplained"}
{"event":"request","unix_ms":3000,"path":"/v1/messages","status":200,"outcome":"completed","duration_ms":2000.0,"subject":"alice","session_id":"session-aaaa-1","request_class":"subagent","agent_type":"Explore","agent_id":"agent-1","prompt_id":"prompt-1111","usage_status":"complete","input_tokens":10,"output_tokens":50,"cache_creation_input_tokens":800,"cache_read_input_tokens":0,"cache_miss":"unexplained","tool_durations":[{"name":"Bash","ms":742},{"name":"Read","ms":9}],"tool_calls":{"Bash":2,"Grep":1}}
{"event":"request","unix_ms":5000,"path":"/v1/messages","status":200,"outcome":"completed","duration_ms":900.0,"session_id":"session-aaaa-1","request_class":"compaction","compaction":"auto","usage_status":"complete","input_tokens":20,"output_tokens":300,"cache_creation_input_tokens":0,"cache_read_input_tokens":6000}
{"event":"request","unix_ms":2000,"path":"/v1/messages","status":529,"outcome":"refused","duration_ms":0.1,"session_id":"session-bbbb-2","usage_status":"none"}
not json
wye: listening on http://127.0.0.1:8080
{"event":"usage_log_dropped","records":3}
"#;

#[test]
fn summarizes_sessions_classes_and_cache_misses() {
    let out = report(LOG.as_bytes(), Paint::OFF).unwrap();
    assert!(
        flat(&out).starts_with(
            "4 requests in 2 sessions (1 gateway notice and 1 other line skipped); \
             outcomes: completed 3, refused 1 error statuses: 529 1 \
             lost records: 3 could not be written, so the totals are too low "
        ),
        "{out}"
    );
    // Session aaaa and its subagent are conversations of their own.
    assert_eq!(
        misses(&out),
        ["start of a session 1 5.0K", "start of a subagent 1 800"]
    );
    let row = |name: &str| {
        out.lines()
            .find(|l| l.trim_start().starts_with(name))
            .unwrap_or_else(|| panic!("no {name} row in\n{out}"))
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // Nothing is priced, so there is no cost column.
    assert!(!out.contains(" cost "), "{out}");
    // all: 4 requests, input 40, output 450, cache read 6000, write 5800.
    assert_eq!(row("all")[1..6], ["4", "40", "450", "6.0K", "5.8K"]);
    assert_eq!(row("all")[6], "50.7%");
    assert_eq!(row("compaction")[1], "1");
    assert_eq!(row("(unclassified)")[1], "1", "the request without hints");
    // "cache" and "time" over the columns they qualify.
    let header: Vec<&str> = out
        .lines()
        .skip_while(|l| !l.starts_with("By request class"))
        .skip(1)
        .take(2)
        .collect();
    assert_eq!(
        header.iter().map(|l| flat(l)).collect::<Vec<_>>(),
        [
            "cache cache time time",
            "class reqs input output read write hit model tools"
        ],
        "{out}"
    );
    // Each ends where the column it qualifies ends.
    let end = |line: &str, word: &str| line.find(word).map(|i| i + word.len());
    assert_eq!(end(header[0], "cache"), end(header[1], " read"));
    assert_eq!(
        header[0].rfind("time").map(|i| i + 4),
        end(header[1], " tools")
    );
    assert_eq!(row("Bash")[1..], ["2", "1", "0.7s"]);
    assert_eq!(row("Grep")[1..], ["1", "0", "-"]);
    // The subject on a line of its own, under the session's row.
    assert!(flat(&out).contains(" session-a 3 "), "{out}");
    // Session bbbb has no tokens, so it is not ranked.
    assert_eq!(
        out.lines()
            .filter(|l| l.trim_start().starts_with("session-"))
            .count(),
        1,
        "{out}"
    );
    assert!(out.contains("\n    alice, 1 compaction\n"), "{out}");
    assert_eq!(row("prompt-1")[1], "2");
}

/// A Codex id begins with the time and a Goose id with the date, so sessions
/// that start close together differ only further on.
#[test]
fn ids_are_cut_where_they_differ() {
    let ids = [
        "01a2c5e5-e0a4-7cf2",
        "01a2c5e5-f111-7400",
        "20261230_1",
        "20261230_12",
        "7f2c4a10-8e1b-4d3a",
    ];
    let log = ids.map(|id| {
        format!(
            "{{\"event\":\"request\",\"outcome\":\"completed\",\
             \"session_id\":\"{id}\",\"input_tokens\":1}}\n"
        )
    });
    let out = report(log.concat().as_bytes(), Paint::OFF).unwrap();
    let rows = out.lines().skip_while(|l| !l.starts_with("Top sessions"));
    // The title and the two header lines come first.
    let shown: Vec<_> = rows
        .skip(3)
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert_eq!(
        shown,
        [
            "01a2c5e5-e",
            "01a2c5e5-f",
            "20261230_1",
            "20261230_12",
            "7f2c4a10"
        ],
        "{out}"
    );
}

/// Claude Code sends the times of the same calls with every attempt.
#[test]
fn a_tool_counts_once_however_often_its_request_was_sent() {
    let sent = |status: u16| {
        format!(
            "{{\"event\":\"request\",\"status\":{status},\"tool_durations\":\
             [{{\"name\":\"Bash\",\"ms\":7200000}}]}}\n"
        )
    };
    let log = [429, 529, 502, 200].map(sent).concat();
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    assert!(flat(&out).contains(" Bash 0 1 2h00m"), "{out}");
    let all = out.lines().find(|l| l.starts_with("  all ")).unwrap();
    assert!(all.ends_with(" 2h00m"), "{out}");
}

#[test]
fn a_session_starts_at_its_first_cache_write() {
    // Claude Code counts tokens, and some requests are refused, before the
    // first request that writes the prompt cache.
    let log = r#"{"event":"request","unix_ms":1000,"path":"/v1/messages/count_tokens","status":200,"outcome":"completed","session_id":"s","request_class":"auxiliary","usage_status":"none"}
{"event":"request","unix_ms":1100,"path":"/v1/messages","status":429,"outcome":"completed","session_id":"s","request_class":"auxiliary","usage_status":"none"}
{"event":"request","unix_ms":1200,"path":"/v1/messages","status":200,"outcome":"completed","session_id":"s","request_class":"auxiliary","usage_status":"complete","input_tokens":1172,"output_tokens":9,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}
{"event":"request","unix_ms":1300,"path":"/v1/messages","status":200,"outcome":"completed","session_id":"s","request_class":"main","usage_status":"complete","input_tokens":2,"output_tokens":4,"cache_creation_input_tokens":36820,"cache_read_input_tokens":0,"cache_miss":"unexplained"}
"#;
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    assert_eq!(misses(&out), ["start of a session 1 37K"]);
}

#[test]
fn a_miss_is_explained_by_the_requests_before_it() {
    const MINUTE: u64 = 60_000;
    // A request that took ten seconds and ended at this minute.
    let miss = |minute: u64, written: u32, fields: &str| {
        format!(
            "{{\"event\":\"request\",\"unix_ms\":{},\"duration_ms\":10000,\
             \"cache_creation_input_tokens\":{written},\"cache_read_input_tokens\":0,\
             \"cache_miss\":\"unexplained\"{fields}}}\n",
            minute * MINUTE
        )
    };
    let hit = |minute: u64, fields: &str| {
        miss(minute, 0, fields)
            .replace("read_input_tokens\":0", "read_input_tokens\":9")
            .replace(",\"cache_miss\":\"unexplained\"", "")
    };
    let opus = r#","session_id":"s","model":"opus""#;
    let haiku = r#","session_id":"s","model":"haiku""#;
    let agent = r#","session_id":"s","model":"opus","agent_id":"a""#;
    let log = [
        // Not in the order they were sent, as with the logs of two gateways.
        miss(114, 700, opus),
        miss(100, 100, opus),
        hit(104, opus),
        // Four minutes after that hit, and nothing else happened.
        miss(108, 200, opus),
        miss(109, 300, haiku),
        // The subagent's request keeps only its own cache alive.
        miss(110, 400, agent),
        miss(112, 500, r#","model":"opus""#),
        // Claude Code sends no header with a summary it writes ahead of time.
        miss(
            113,
            600,
            &format!("{opus},\"request_class\":\"compaction\""),
        ),
        miss(120, 800, opus),
    ]
    .concat();
    let mut summary = Summary::default();
    summary.read(log.as_bytes()).unwrap();
    assert_eq!(
        misses(&render(&summary, Paint::OFF)),
        [
            "unexplained 2 900",
            "after a pause 1 800",
            "compaction 1 600",
            "no session id 1 500",
            "start of a subagent 1 400",
            "another model 1 300",
            "start of a session 1 100",
        ]
    );

    // A session that began before the window doesn't start in it.
    let mut summary = Summary {
        window: Window {
            since: Some(115 * MINUTE),
        },
        ..Summary::default()
    };
    summary.read(log.as_bytes()).unwrap();
    let out = render(&summary, Paint::OFF);
    assert!(out.starts_with("1 request in 1 session since"), "{out}");
    assert_eq!(misses(&out), ["after a pause 1 800"]);
}

#[test]
fn a_subagent_misses_once_at_its_start() {
    let line = |at: u64, agent: &str| {
        format!(
            r#"{{"event":"request","unix_ms":{at},"path":"/v1/messages","status":200,"outcome":"completed","session_id":"s",{agent}"usage_status":"complete","input_tokens":2,"output_tokens":4,"cache_creation_input_tokens":98000,"cache_read_input_tokens":0,"cache_miss":"unexplained"}}"#
        )
    };
    let log = [
        line(1000, ""),
        line(2000, r#""agent_id":"a1","#),
        line(3000, r#""agent_id":"a2","#),
        // Its own prefix again: a miss nothing explains.
        line(4000, r#""agent_id":"a1","#),
    ]
    .join("\n");
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    assert_eq!(
        misses(&out),
        [
            "start of a subagent 2 196K",
            "start of a session 1 98K",
            "unexplained 1 98K"
        ]
    );
}

#[test]
fn a_log_without_requests_says_where_they_come_from() {
    let out = report(&b"not json\n"[..], Paint::OFF).unwrap();
    assert!(
        out.starts_with("No request records (1 other line skipped)"),
        "{out}"
    );
    let empty = report(&b""[..], Paint::OFF).unwrap();
    assert!(
        empty.starts_with("No request records. The gateway writes"),
        "{empty}"
    );
    assert!(
        flat(&out).ends_with("one to its usage log for each request it gets."),
        "{out}"
    );
}

#[test]
fn a_request_without_tokens_has_no_hit_rate() {
    let failed = LOG.lines().nth(3).unwrap();
    let out = report(failed.as_bytes(), Paint::OFF).unwrap();
    assert!(out.starts_with("1 request in 1 session"), "{out}");
    // One request, no tokens in four columns, and `-` for the hit rate.
    assert!(flat(&out).contains(" all 1 0 0 0 0 - "), "{out}");
}

#[test]
fn sums_costs_exactly_and_marks_lower_bounds() {
    // The last line is from Wye 0.2, which names a price list on an error too.
    let log = r#"{"event":"request","outcome":"completed","request_class":"main","cost_usd":"0.1","cost_status":"complete","pricing_version":"list-2026-12-31"}
{"event":"request","outcome":"completed","request_class":"main","cost_usd":"0.2","cost_status":"complete","pricing_version":"contract"}
{"event":"request","outcome":"completed","request_class":"subagent","cost_usd":"0.05","cost_status":"partial","pricing_version":"list-2026-12-31"}
{"event":"request","outcome":"refused","request_class":"subagent","usage_status":"none"}
{"event":"request","outcome":"completed","status":429,"request_class":"main","usage_status":"none","cost_status":"unknown","pricing_version":"old"}
"#;
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    let cost = |name: &str| {
        out.lines()
            .find(|l| l.trim_start().starts_with(name))
            .unwrap()
            .split_whitespace()
            .nth(7)
            .unwrap()
            .to_owned()
    };
    // 0.1 + 0.2 is exact: no floating-point 0.30000000000000004. An error
    // costs nothing, so it doesn't make the sum a lower bound.
    assert_eq!(cost("main"), "$0.3000");
    assert_eq!(cost("subagent"), "$0.0500+");
    assert_eq!(cost("all"), "$0.3500+");
    assert!(
        out.contains("\nprices: contract, list-2026-12-31\n"),
        "{out}"
    );

    // Where nothing has a price, neither do the tables.
    for unpriced in [
        LOG,
        r#"{"event":"request","model":"my-own-model","output_tokens":5,"cost_status":"unknown"}"#,
    ] {
        let out = report(unpriced.as_bytes(), Paint::OFF).unwrap();
        assert!(!out.contains('$') && !out.contains("cost"), "{out}");
        assert!(!out.contains("prices"), "{out}");
    }

    // A model without a price is missing from the sum.
    let mixed = format!(
        "{}{}",
        r#"{"event":"request","request_class":"main","cost_usd":"0.1","cost_status":"complete","pricing_version":"v"}"#,
        "\n{\"event\":\"request\",\"request_class\":\"main\",\"output_tokens\":5}\n"
    );
    let out = report(mixed.as_bytes(), Paint::OFF).unwrap();
    assert!(out.contains("$0.1000+"), "{out}");
    assert!(
        out.contains("\nprices: v; 1 request without a cost\n"),
        "{out}"
    );
}

#[test]
fn models_and_callers_have_room_for_their_names() {
    let line = |subject: &str, model: &str, input: u64| {
        format!(
            "{{\"event\":\"request\",\"subject\":\"{subject}\",\"model\":\"{model}\",\
             \"input_tokens\":{input}}}\n"
        )
    };
    let alice = line("alice", "claude-haiku-4-5-20251001", 30);
    let log = [
        alice.clone(),
        line("alice", "claude-opus-5-6", 20),
        line("an-app-with-a-long-name@example.com", "claude-opus-5-6", 9),
        // Refused for its token: no caller and no model.
        "{\"event\":\"request\",\"status\":401,\"usage_status\":\"none\"}\n".to_owned(),
    ]
    .concat();
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    for table in [
        "
By model
                                                  cache  cache
  model                       reqs  input output   read  write    hit
  claude-haiku-4-5-20251001      1     30      0      0      0   0.0%
  claude-opus-5-6                2     29      0      0      0   0.0%
",
        "
By caller
                                                  cache  cache
  caller                      reqs  input output   read  write    hit
  alice                          2     50      0      0      0   0.0%
  an-app-with-a-long-name@example.com
                                 1      9      0      0      0   0.0%
",
    ] {
        assert!(out.contains(table), "{out}");
    }
    // A single one would repeat the total.
    let out = report(alice.as_bytes(), Paint::OFF).unwrap();
    assert!(
        !out.contains("By model") && !out.contains("By caller"),
        "{out}"
    );
}

#[test]
fn lists_upgrade_issues_by_target_rule_and_client() {
    let log = r#"{"event":"request","subject":"svc-a","upgrade_issues":{"claude-opus-5-5":["budget_tokens","sampling"]}}
{"event":"request","subject":"svc-b","upgrade_issues":{"claude-opus-5-5":["budget_tokens"]}}
{"event":"request","subject":"svc-a","upgrade_issues":{}}
"#;
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    let line = |rule: &str| {
        out.lines()
            .find(|l| l.contains(rule))
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(line("budget_tokens"), "claude-opus-5-5 budget_tokens 2");
    assert_eq!(line("sampling"), "claude-opus-5-5 sampling 1");
    // The clients on the line below each issue.
    assert!(
        flat(&out).contains("budget_tokens 2 from svc-a, svc-b "),
        "{out}"
    );
}

#[test]
fn splits_cost_by_upstream_when_records_name_one() {
    let log = r#"{"event":"request","outcome":"completed","upstream":"team-a","cost_usd":"0.1","cost_status":"complete"}
{"event":"request","outcome":"completed","upstream":"team-b","cost_usd":"0.2","cost_status":"complete"}
{"event":"request","outcome":"completed","upstream":"team-a","cost_usd":"0.3","cost_status":"complete"}
"#;
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    let section = out.split("\nBy upstream\n").nth(1).unwrap();
    let cost = |name: &str| {
        section
            .lines()
            .find(|l| l.trim_start().starts_with(name))
            .unwrap()
            .split_whitespace()
            .nth(7)
            .unwrap()
            .to_owned()
    };
    assert_eq!(cost("team-a"), "$0.4000");
    assert_eq!(cost("team-b"), "$0.2000");
    // Without upstream names, or with one, no section: it would repeat
    // the "all" row.
    assert!(
        !report(LOG.as_bytes(), Paint::OFF)
            .unwrap()
            .contains("By upstream")
    );
    let one = log.replace("team-b", "team-a");
    let out = report(one.as_bytes(), Paint::OFF).unwrap();
    assert!(!out.contains("By upstream"), "{out}");
    // Nor a ranking of sessions, where no record has one.
    assert!(!out.contains("Top sessions"), "{out}");
}

#[test]
fn every_line_fits_80_columns() {
    let report = |tokens: u64, ms: u64, cost: &str| {
        let model = "m".repeat(100);
        let log = format!(
            r#"{{"event":"request","outcome":"completed","session_id":"s","request_class":"main","model":"{model}","duration_ms":{ms},"input_tokens":{tokens},"output_tokens":{tokens},"cache_creation_input_tokens":{tokens},"cache_read_input_tokens":{tokens},"cache_miss":"unexplained","cost_usd":"{cost}","cost_status":"partial","tool_durations":[{{"name":"Bash","ms":{ms}}}],"failovers":[{{"upstream":"a","reason":"refused_stream"}}]}}
{{"event":"request","outcome":"completed","model":"n"}}"#
        );
        let mut summary = Summary::default();
        summary.read(log.as_bytes()).unwrap();
        summary.total.requests = tokens;
        for error in ["connect_dns", "connect_refused", "connect_timeout"] {
            summary.upstream_errors.insert(error.to_owned(), tokens);
        }
        render(&summary, Paint::OFF)
    };
    let cases = [
        (1, 0, "0", "1 1 1 1 1 33.3% $0.0000+ - -"),
        (
            999,
            49,
            "0.05",
            "999 999 999 999 999 33.3% $0.0500+ <0.1s <0.1s",
        ),
        (
            9_949,
            9_949,
            "99.99",
            "9949 9.9K 9.9K 9.9K 9.9K 33.3% $99.9900+ 9.9s 9.9s",
        ),
        (
            99_999,
            599_000,
            "100",
            "99999 100K 100K 100K 100K 33.3% $100.00+ 9m59s 9m59s",
        ),
        (
            999_499,
            35_999_000,
            "9999.98",
            "999K 999K 999K 999K 999K 33.3% $9999.98+ 9h59m 9h59m",
        ),
        (
            999_500,
            36_000_000,
            "10000.4",
            "1.0M 1.0M 1.0M 1.0M 1.0M 33.3% $10000+ 10h 10h",
        ),
        (
            999_500_000,
            215_999_000,
            "1234567",
            "1.0G 1.0G 1.0G 1.0G 1.0G 33.3% $1234567+ 60h 60h",
        ),
    ];
    for (tokens, ms, cost, expected) in cases {
        let out = report(tokens, ms, cost);
        for line in out.lines() {
            assert!(line.chars().count() <= 80, "{line}");
        }
        assert!(flat(&out).contains(&format!(" all {expected} ")), "{out}");
    }
    // The sums of a corrupt line are wrong, but it doesn't stop the report.
    report(u64::MAX, u64::MAX, "1");
}

/// The rows under `title`: each one's name and its number of requests.
fn rows(out: &str, title: &str) -> Vec<String> {
    let section = out.split(&format!("\n{title}\n")).nth(1);
    section
        .unwrap_or_else(|| panic!("no {title} in\n{out}"))
        .lines()
        .skip(2) // the header
        .take_while(|l| l.starts_with("  "))
        .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn a_table_is_there_when_it_splits_the_total() {
    let line = |fields: &str| format!("{{\"event\":\"request\",\"session_id\":\"s\"{fields}}}\n");
    let report = |lines: &[String]| report(lines.concat().as_bytes(), Paint::OFF).unwrap();
    let claude = line(r#","client":"claude-cli/2.1.358","request_class":"main","input_tokens":5"#);
    let newer = line(r#","client":"claude-cli/2.2.0","request_class":"main","input_tokens":5"#);
    let crush = line(r#","client":"Charm-Crush/v1.2.1","input_tokens":20"#);
    let goose = line(r#","input_tokens":7"#);

    // Two versions of a client are one client.
    let out = report(&[claude.clone(), newer.clone()]);
    assert_eq!(rows(&out, "By request class"), ["all 2", "main 2"]);
    assert!(!out.contains("By client"), "{out}");

    // Goose names no client, as records before Wye 0.3.
    let out = report(&[claude.clone(), goose.clone()]);
    assert_eq!(
        rows(&out, "By request class"),
        ["all 2", "(unclassified) 1", "main 1"]
    );
    assert!(!out.contains("By client"), "{out}");

    let out = report(&[claude, newer, crush.clone(), goose.clone()]);
    assert_eq!(
        rows(&out, "By client"),
        ["Charm-Crush 1", "claude-cli 2", "(unnamed) 1"]
    );

    // No request says what it was for.
    let out = report(&[crush, goose]);
    assert_eq!(rows(&out, "Total"), ["all 2"]);
    assert!(!out.contains("By request class"), "{out}");
}

#[test]
fn two_people_may_have_a_session_of_the_same_id() {
    let line = |subject: &str, tokens: &str| {
        format!(
            "{{\"event\":\"request\",\"session_id\":\"20261230_1\"{subject},\
             \"cache_miss\":\"unexplained\",\"cache_creation_input_tokens\":{tokens}}}\n"
        )
    };
    let (alice, bob) = (r#","subject":"alice""#, r#","subject":"bob""#);
    // A refused request has no subject; it is no session of a third person.
    let refused = "{\"event\":\"request\",\"session_id\":\"20261230_1\",\"status\":401}\n";
    let log = [
        refused.to_owned(),
        line(alice, "100"),
        line(bob, "300"),
        line(alice, "100"),
        refused.to_owned(),
    ];
    let out = report(log.concat().as_bytes(), Paint::OFF).unwrap();
    assert!(out.starts_with("5 requests in 2 sessions;"), "{out}");
    assert_eq!(
        misses(&out),
        ["start of a session 2 400", "unexplained 1 100"]
    );
    let top: Vec<_> = out
        .lines()
        .skip_while(|l| !l.starts_with("Top sessions"))
        .skip(3)
        .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(top, ["20261230 1", "bob", "20261230 4", "alice"], "{out}");
}

#[test]
fn counts_failovers_by_upstream_and_reason() {
    let log = r#"{"event":"request","outcome":"completed","upstream":"b","failovers":[{"upstream":"a","reason":"429"}]}
{"event":"request","outcome":"completed","upstream":"b","failovers":[{"upstream":"a","reason":"429"}]}
{"event":"request","outcome":"completed","upstream":"a","failovers":[{"upstream":"c","reason":"connect"}]}
"#;
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    let section = out.split("\nFailovers:").nth(1).unwrap();
    let rows: Vec<String> = section
        .lines()
        .skip(2)
        .take_while(|l| !l.trim().is_empty())
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(rows, ["a 429 2", "c connect 1"]);
    assert!(
        !report(LOG.as_bytes(), Paint::OFF)
            .unwrap()
            .contains("Failovers")
    );
}

#[test]
fn only_what_happened_is_reported() {
    // Every line a record, none a cache miss: no count of skipped lines,
    // and no cache-miss section.
    let log = r#"{"event":"request","v":2,"endpoint":"/v1/messages","outcome":"completed","session_id":"s","input_tokens":5,"output_tokens":1,"cache_read_input_tokens":90}
"#;
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    assert!(
        flat(&out).starts_with("1 request in 1 session; outcomes: completed 1 Total "),
        "{out}"
    );
    assert!(!out.contains("skipped"), "{out}");
    assert!(!out.contains("Cache misses"), "{out}");
    // A notice alone is named alone.
    let noticed = format!("{log}wye: stopped\n");
    let out = report(noticed.as_bytes(), Paint::OFF).unwrap();
    assert!(
        out.starts_with("1 request in 1 session (1 gateway notice skipped);"),
        "{out}"
    );
}

#[test]
fn the_summary_line_counts_in_the_singular_too() {
    let out = report(
        r#"{"event":"request","outcome":"completed","session_id":"s-1"}
not a record
"#
        .as_bytes(),
        Paint::OFF,
    )
    .unwrap();
    assert!(
        out.starts_with("1 request in 1 session (1 other line skipped)"),
        "{out}"
    );
}

#[test]
fn a_count_stays_on_the_line_of_its_name() {
    // Every padding of the first name moves the break to another place.
    for pad in 0..40 {
        let first = format!("{}cancelled", "a".repeat(pad));
        let log: String = [first.as_str(), "completed", "upstream_error", "refused"]
            .iter()
            .map(|o| {
                format!("{{\"event\":\"request\",\"outcome\":\"{o}\",\"session_id\":\"s\"}}\n")
            })
            .collect();
        let out = report(log.as_bytes(), Paint::OFF).unwrap();
        let summary: Vec<&str> = out.lines().take_while(|l| !l.is_empty()).collect();
        for line in summary.iter().skip(1) {
            assert!(
                !line.starts_with(|c: char| c.is_ascii_digit()),
                "a count wrapped away from its name: {out}"
            );
        }
    }
}

#[test]
fn upstream_errors_are_counted_by_why() {
    let log = r#"{"event":"request","status":502,"outcome":"upstream_error","upstream_error":"connect","session_id":"s"}
{"event":"request","status":504,"outcome":"upstream_error","upstream_error":"timeout","session_id":"s"}
{"event":"request","status":502,"outcome":"upstream_error","upstream_error":"connect","session_id":"s"}
{"event":"request","status":200,"outcome":"truncated","session_id":"s"}
{"event":"request","v":3,"status":502,"outcome":"upstream_error","upstream_error":"connect_dns","session_id":"s"}
{"event":"request","v":3,"status":200,"outcome":"truncated","upstream_error":"idle_timeout","session_id":"s"}
"#;
    let out = flat(&report(log.as_bytes(), Paint::OFF).unwrap());
    assert!(
        out.contains(
            "outcomes: truncated 2, upstream_error 4 error statuses: 502 3, 504 1 \
             upstream errors: connect 2, connect_dns 1, idle_timeout 1, timeout 1 "
        ),
        "{out}"
    );
}

#[test]
fn outcomes_of_older_logs_are_shown_as_written() {
    let log = r#"{"event":"request","status":502,"outcome":"gateway_error","session_id":"s"}
{"event":"request","status":200,"outcome":"failed","session_id":"s"}
"#;
    let out = flat(&report(log.as_bytes(), Paint::OFF).unwrap());
    assert!(
        out.contains("outcomes: failed 1, gateway_error 1 "),
        "{out}"
    );
    assert!(!out.contains("upstream errors"), "{out}");
}

/// 2026-11-07 09:15:00 UTC.
const NOW: u64 = 1_794_042_900;

#[test]
fn a_window_reads_durations_back_from_now_and_utc_dates() {
    let window = |since| Window::parse(since, NOW);
    assert_eq!(window(None), Ok(Window::default()));
    assert_eq!(
        window(Some("7d")),
        Ok(Window {
            since: Some((NOW - 7 * 86_400) * 1000),
        })
    );
    assert_eq!(
        window(Some("2026-11-01")),
        Ok(Window {
            since: Some(1_793_491_200_000),
        })
    );
    assert_eq!(
        window(Some("1w")),
        Err(
            "--since 1w: write it as a time ago (30s, 10m, 8h, 7d) or a UTC date (2026-11-01)"
                .into()
        )
    );
    assert_eq!(
        window(Some("2026-02-30")).unwrap_err(),
        "--since 2026-02-30: write it as a time ago (30s, 10m, 8h, 7d) or a UTC date (2026-11-01)"
    );
}

#[test]
fn records_before_the_window_are_left_out_and_counted() {
    // `unix_ms` 1000 to 5000 in LOG; the window keeps 2000 on.
    let mut summary = Summary {
        window: Window { since: Some(2000) },
        ..Summary::default()
    };
    summary.read(LOG.as_bytes()).unwrap();
    let out = flat(&render(&summary, Paint::OFF));
    assert!(
        out.starts_with(
            "3 requests in 2 sessions since 1970-01-01 00:00:02 UTC (1 record outside it, \
             1 gateway notice and 1 other line skipped); outcomes: completed 2, refused 1 "
        ),
        "{out}"
    );
    let mut empty = Summary {
        window: Window { since: Some(9000) },
        ..Summary::default()
    };
    empty.read(LOG.as_bytes()).unwrap();
    let out = flat(&render(&empty, Paint::OFF));
    assert!(
        out.starts_with(
            "No request records since 1970-01-01 00:00:09 UTC (4 records outside it, 2 \
             gateway notices and 1 other line skipped)."
        ),
        "{out}"
    );
    // The records were lost before the window too.
    assert!(!out.contains("lost records"), "{out}");
}

#[test]
fn a_damaged_line_costs_only_itself() {
    let mut log = LOG.as_bytes().to_vec();
    log.extend(b"{\"event\":\"request\",\"subject\":\"al\xc3\n");
    log.extend(b"\xff\xfe\r\n");
    log.extend(b"{\"event\":\"request\",\"outcome\":\"completed\"}\r\n");
    log.extend(b"{\"event\":\"otlp_dropped\",\"v\":3,\"records\":7}\n");
    let out = report(log.as_slice(), Paint::OFF).unwrap();
    assert!(
        flat(&out).starts_with(
            "5 requests in 2 sessions (2 gateway notices and 3 other lines skipped); \
             outcomes: completed 4, refused 1 "
        ),
        "{out}"
    );
    // Only the usage log's own losses make the totals wrong.
    assert!(out.contains("\nlost records: 3 could not "), "{out}");
}

/// Logs without `v`, and of versions 1 (`path`) and 2 (`endpoint`), add up
/// alike: a log the gateway wrote before an upgrade still counts.
#[test]
fn several_logs_add_up_whatever_their_format_version() {
    let v1 = LOG.replace(r#"{"event":"request","#, r#"{"event":"request","v":1,"#);
    assert!(v1.contains(r#""v":1,"unix_ms":1000,"path":"#));
    let v2 = LOG
        .replace(r#"{"event":"request","#, r#"{"event":"request","v":2,"#)
        .replace(r#""path":"#, r#""endpoint":"#);
    assert!(v2.contains(r#""v":2,"unix_ms":1000,"endpoint":"#));
    let mut summary = Summary::default();
    for log in [LOG, &v1, &v2] {
        summary.read(log.as_bytes()).unwrap();
    }
    let out = flat(&render(&summary, Paint::OFF));
    assert!(
        out.starts_with(
            "12 requests in 2 sessions (3 gateway notices and 3 other lines skipped); \
             outcomes: completed 9, refused 3 "
        ),
        "{out}"
    );
}

#[test]
fn the_home_log_is_read_after_its_rotated_files() {
    let home = wye_testkit::TempDir::new("report-home");
    let env = {
        let home = home.display().to_string();
        move |name: &str| (name == "WYE_HOME").then(|| home.clone())
    };
    let missing = home_logs(&env).unwrap_err();
    assert!(
        missing.starts_with("no usage log at ") && missing.contains("/usage.jsonl yet. "),
        "{missing}"
    );
    let newer = home.join("usage-20261102T000000Z.jsonl");
    let older = home.join("usage-20261101T235959Z.jsonl");
    for file in [
        &newer,
        &older,
        &home.join("wye.log"),
        &home.join("usage.jsonl.bak"),
        &home.join("usage-backup.jsonl"),
    ] {
        std::fs::write(file, "").unwrap();
    }
    assert_eq!(home_logs(&env).unwrap(), [older.clone(), newer.clone()]);
    let log = home.join("usage.jsonl");
    std::fs::write(&log, "").unwrap();
    assert_eq!(home_logs(&env).unwrap(), [older, newer, log]);
}

/// A record's strings are borrowed from the line, but one with an escape
/// is unescaped into a string of its own: its record is read, not skipped.
#[test]
fn a_record_with_escaped_strings_is_read_unescaped() {
    let log = r#"{"event":"request","outcome":"completed","subject":"al\"ice","session_id":"s-1","request_class":"main","input_tokens":1,"tool_calls":{"Bash":1}}
{"event":"request","outcome":"completed","subject":"al\"ice","session_id":"s-1","request_class":"main","input_tokens":1,"tool_calls":{"Bash":2}}
"#;
    let out = report(log.as_bytes(), Paint::OFF).unwrap();
    assert!(
        flat(&out).starts_with("2 requests in 1 session; outcomes: completed 2 "),
        "{out}"
    );
    assert!(out.contains("\n    al\"ice\n"), "{out}");
    let row = |name: &str| {
        out.lines()
            .find(|l| l.trim_start().starts_with(name))
            .map(flat)
            .unwrap_or_else(|| panic!("no {name} row in\n{out}"))
    };
    assert!(row("main ").starts_with("main 2 "), "{out}");
    assert!(row("Bash ").starts_with("Bash 3 "), "{out}");
}
