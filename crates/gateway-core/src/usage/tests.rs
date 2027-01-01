use super::*;
use proptest::prelude::*;

/// The bytes the usage scanners' grammars turn on, for
/// [`arbitrary_chunks`](crate::test_support::arbitrary_chunks).
pub(in crate::usage) const VOCABULARY: &[u8] = b"{}[],:\"\\ \n0datevnmolusgyp_";

/// Shape of a real Messages stream, including a `ping` and a multi-byte
/// character.
const STREAM: &str = concat!(
    "event: message_start\n",
    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-sonnet-5-5\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":1200,\"cache_creation_input_tokens\":300,\"cache_read_input_tokens\":4000,\"output_tokens\":1}}}\n\n",
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: ping\n",
    "data: {\"type\": \"ping\"}\n\n",
    "event: content_block_delta\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"héllo — wörld\"}}\n\n",
    "event: content_block_stop\n",
    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":57}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

const EXPECTED: Usage = Usage {
    input_tokens: Some(1200),
    output_tokens: Some(57),
    cache_creation_input_tokens: Some(300),
    cache_read_input_tokens: Some(4000),
    cache_creation_short_tokens: None,
    cache_creation_long_tokens: None,
    unpriced: false,
};

fn scan(chunks: &[&[u8]]) -> MessagesUsageScanner {
    let mut scanner = MessagesUsageScanner::new();
    for chunk in chunks {
        scanner.feed(chunk);
    }
    scanner
}

#[test]
fn reads_final_usage_and_model() {
    let s = scan(&[STREAM.as_bytes()]);
    assert_eq!(s.usage(), EXPECTED);
    assert_eq!(s.model(), Some("claude-sonnet-5-5"));
    assert_eq!(s.status(), UsageStatus::Complete);
}

#[test]
fn every_two_way_split_gives_the_same_result() {
    let bytes = STREAM.as_bytes();
    for at in 0..=bytes.len() {
        let (a, b) = bytes.split_at(at);
        let s = scan(&[a, b]);
        assert_eq!(s.usage(), EXPECTED, "split at {at}");
        assert_eq!(s.status(), UsageStatus::Complete, "split at {at}");
        assert!(s.has_output(), "split at {at}");
    }
}

proptest! {
    #[test]
    fn arbitrary_chunking_gives_the_same_result(sizes in proptest::collection::vec(1usize..64, 1..400)) {
        let mut scanner = MessagesUsageScanner::new();
        crate::test_support::feed_sized(STREAM.as_bytes(), &sizes, |chunk| scanner.feed(chunk));
        prop_assert_eq!(scanner.usage(), EXPECTED);
        prop_assert_eq!(scanner.status(), UsageStatus::Complete);
    }

    #[test]
    fn arbitrary_bytes_never_panic(chunks in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..256), 0..32)) {
        let mut scanner = MessagesUsageScanner::new();
        for chunk in &chunks {
            scanner.feed(chunk);
        }
        let _ = scanner.status();
    }
}

#[test]
fn crlf_line_ends_are_accepted() {
    let s = scan(&[STREAM.replace('\n', "\r\n").as_bytes()]);
    assert_eq!(s.usage(), EXPECTED);
}

#[test]
fn stream_cut_before_message_delta_is_partial() {
    let cut = STREAM.find("event: message_delta").unwrap();
    let s = scan(&[&STREAM.as_bytes()[..cut]]);
    assert_eq!(s.status(), UsageStatus::Partial);
    assert_eq!(s.usage().input_tokens, Some(1200));
    assert_eq!(s.usage().output_tokens, Some(1));
}

#[test]
fn no_usage_events_is_unknown() {
    let s = scan(&[b"event: ping\ndata: {}\n\n"]);
    assert_eq!(s.status(), UsageStatus::Unknown);
    assert_eq!(s.usage(), Usage::default());
}

#[test]
fn malformed_usage_event_is_unknown() {
    let s = scan(&[b"event: message_delta\ndata: {not json\n\n"]);
    assert_eq!(s.status(), UsageStatus::Unknown);
}

#[test]
fn oversized_usage_event_is_unknown_and_bounded() {
    let mut s = MessagesUsageScanner::new();
    s.feed(b"event: message_start\ndata: {\"message\":{\"pad\":\"");
    let filler = vec![b'x'; 8 * 1024];
    for _ in 0..32 {
        s.feed(&filler);
    }
    assert!(s.lines.line.len() <= MAX_USAGE_LINE_BYTES);
    s.feed(b"\"}}\n\n");
    assert_eq!(s.status(), UsageStatus::Unknown);
}

#[test]
fn long_lines_of_other_events_are_not_kept() {
    let mut s = MessagesUsageScanner::new();
    // The first words can be in the first delta, so more is kept until then.
    for limit in [MAX_BLOCK_LINE_BYTES, CLASSIFY_PREFIX_BYTES] {
        s.feed(b"event: content_block_delta\ndata: ");
        s.feed(&vec![b'x'; 100_000]);
        assert!(s.lines.line.len() <= limit);
        s.feed(b"\n\n");
        s.feed(STREAM.as_bytes());
        assert_eq!(s.usage(), EXPECTED);
        assert_eq!(s.status(), UsageStatus::Complete);
    }
}

/// The first token is the first of the model's own words, whatever else the
/// stream has said before.
#[test]
fn output_begins_with_text_thinking_or_a_tool_call() {
    let start = STREAM.split_inclusive("\n\n").next().unwrap();
    let block = |part: &str| {
        (
            "content_block_start",
            format!(r#""content_block":{{{part}}}"#),
        )
    };
    let delta = |part: &str| ("content_block_delta", format!(r#""delta":{{{part}}}"#));
    assert!(!scan(&[start.as_bytes()]).has_output());
    for ((event, part), expected) in [
        (block(r#""type":"text","text":"""#), false),
        (block(r#""type":"thinking","thinking":"""#), false),
        (block(r#""type":"tool_use","name":"Bash""#), true),
        (
            block(r#""type":"server_tool_use","name":"web_search""#),
            true,
        ),
        (delta(r#""type":"text_delta","text":"""#), false),
        (delta(r#""type":"text_delta","text":"\n""#), true),
        (delta(r#""type":"thinking_delta","thinking":"Hm""#), true),
        // Thinking that the model doesn't show.
        (
            delta(r#""type":"thinking_delta","thinking":"","estimated_tokens":50"#),
            false,
        ),
        (
            delta(r#""type":"signature_delta","signature":"EqoB""#),
            false,
        ),
        (
            delta(r#""type":"citations_delta","citation":{"cited_text":"x"}"#),
            true,
        ),
        // Two that can't be read.
        (delta(r#""type":["#), true),
        (("content_block_delta", r#""text":"Hi""#.to_owned()), true),
    ] {
        let event = format!("event: {event}\ndata: {{\"index\":0,{part}}}\n\n");
        let s = scan(&[start.as_bytes(), event.as_bytes()]);
        assert_eq!(s.has_output(), expected, "{event}");
        assert_eq!(s.status(), UsageStatus::Partial, "{event}");
    }
}

fn tool_block(index: usize, name: &str) -> String {
    format!(
        "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":{index},\"content_block\":{{\"type\":\"tool_use\",\"id\":\"toolu_{index}\",\"name\":\"{name}\",\"input\":{{}}}}}}\n\n\
         event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":{index},\"delta\":{{\"type\":\"input_json_delta\",\"partial_json\":\"{{\\\"command\\\": \\\"ls\\\"}}\"}}}}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":{index}}}\n\n"
    )
}

#[test]
fn counts_tool_use_blocks_by_name_across_any_split() {
    let stream = [
        STREAM
            .split("event: message_delta")
            .next()
            .unwrap()
            .to_owned(),
        tool_block(1, "Bash"),
        tool_block(2, "Read"),
        tool_block(3, "Bash"),
        format!(
            "event: message_delta{}",
            STREAM.split("event: message_delta").nth(1).unwrap()
        ),
    ]
    .concat();
    let bytes = stream.as_bytes();
    for at in 0..=bytes.len() {
        let (a, b) = bytes.split_at(at);
        let s = scan(&[a, b]);
        let tools: Vec<_> = s.tools.as_deref().unwrap().iter().collect();
        assert_eq!(tools, [("Bash", 2), ("Read", 1)], "split at {at}");
        assert_eq!(s.status(), UsageStatus::Complete, "split at {at}");
        assert_eq!(s.usage(), EXPECTED, "split at {at}");
    }
    assert!(scan(&[STREAM.as_bytes()]).tools.is_none(), "text only");
}

#[test]
fn tool_names_are_bounded() {
    let long = "x".repeat(MAX_TOOL_NAME_BYTES + 1);
    let mut stream: String = (0..MAX_TOOL_NAMES + 2)
        .map(|i| tool_block(i, &format!("t{i}")))
        .collect();
    stream.push_str(&tool_block(20, &long));
    stream.push_str(&tool_block(21, "has space"));
    let s = scan(&[stream.as_bytes()]);
    let tools = s.tools.as_deref().unwrap();
    assert_eq!(tools.iter().count(), MAX_TOOL_NAMES);
    assert_eq!(
        tools.other(),
        4,
        "two beyond the table, one too long, one not a token"
    );
    // An oversized block start is skipped without marking usage unknown.
    let big = format!(
        "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"content_block\":{{\"type\":\"text\",\"text\":\"{}\"}}}}\n\n",
        "y".repeat(10_000)
    );
    let s = scan(&[STREAM.as_bytes(), big.as_bytes()]);
    assert_eq!(s.status(), UsageStatus::Complete);
}

#[test]
fn reads_cache_write_ttls_and_flags_unpriced_extras() {
    let start = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\
                 \"usage\":{\"input_tokens\":10,\"output_tokens\":1,\"cache_creation_input_tokens\":30,\
                 \"cache_creation\":{\"ephemeral_5m_input_tokens\":10,\"ephemeral_1h_input_tokens\":20},\
                 \"service_tier\":\"standard\"}}}\n\n";
    let usage = scan(&[start.as_bytes()]).usage();
    assert_eq!(usage.cache_creation_short_tokens, Some(10));
    assert_eq!(usage.cache_creation_long_tokens, Some(20));
    assert!(!usage.unpriced);

    for extra in [
        r#""server_tool_use":{"web_search_requests":2,"note":"x","nested":{"a":1}}"#,
        r#""service_tier":"priority""#,
        r#""speed":"fast""#,
        r#""inference_geo":"us""#,
        r#""iterations":[{"type":"compaction","input_tokens":180000},{"type":"message"}]"#,
        r#""iterations":[{"type":"message"},{"type":"advisor_message","model":"claude-opus-5-6"}]"#,
    ] {
        let delta = format!(
            "event: message_delta\ndata: {{\"type\":\"message_delta\",\"usage\":{{\"output_tokens\":5,{extra}}}}}\n\n"
        );
        let usage = scan(&[start.as_bytes(), delta.as_bytes()]).usage();
        assert!(usage.unpriced, "{extra}");
        assert_eq!(usage.output_tokens, Some(5), "{extra}");
    }
    // Zero counts and unexpected values are not per-use charges.
    let delta = "event: message_delta\ndata: {\"type\":\"message_delta\",\
                 \"usage\":{\"output_tokens\":5,\"server_tool_use\":{\"web_search_requests\":0,\"x\":[1]}}}\n\n";
    let usage = scan(&[start.as_bytes(), delta.as_bytes()]).usage();
    assert!(!usage.unpriced);
    // As most answers have it.
    let delta = "event: message_delta\ndata: {\"type\":\"message_delta\",\
                 \"usage\":{\"output_tokens\":5,\"inference_geo\":\"global\",\
                 \"iterations\":[{\"type\":\"message\",\"input_tokens\":10,\"output_tokens\":5}]}}\n\n";
    let usage = scan(&[start.as_bytes(), delta.as_bytes()]).usage();
    assert!(!usage.unpriced);
}

/// The stream has named the model that refused by the time another answers,
/// and the counts are the second one's.
#[test]
fn after_a_fallback_the_model_is_the_one_that_answered() {
    let start = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-fable-5\",\
                 \"usage\":{\"input_tokens\":535,\"output_tokens\":1}}}\n\n";
    let delta = "event: message_delta\ndata: {\"type\":\"message_delta\",\
                 \"usage\":{\"input_tokens\":412,\"output_tokens\":264,\"iterations\":[\
                 {\"type\":\"message\",\"model\":\"claude-fable-5\",\"input_tokens\":535,\"output_tokens\":0},\
                 {\"type\":\"fallback_message\",\"model\":\"claude-opus-4-8\",\"input_tokens\":412,\"output_tokens\":264}]}}\n\n";
    let s = scan(&[start.as_bytes(), delta.as_bytes()]);
    assert_eq!(s.model(), Some("claude-opus-4-8"));
    assert_eq!(s.usage().input_tokens, Some(412));
    assert!(s.usage().unpriced, "the refused attempt may be billed too");
}

#[test]
fn an_overlong_model_name_is_not_kept() {
    // Every record, OTLP batch, and metric series carries the model, so an
    // upstream must not be able to make it 64 KiB.
    let long = "m".repeat(1000);
    let start = format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"model\":\"{long}\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}}}\n\n"
    );
    assert_eq!(scan(&[start.as_bytes()]).model(), None);
    let fits = start.replace(&long, &"m".repeat(MAX_RECORDED_MODEL_BYTES));
    assert_eq!(
        scan(&[fits.as_bytes()]).model().map(str::len),
        Some(MAX_RECORDED_MODEL_BYTES)
    );
}

#[test]
fn escaped_strings_in_usage_events_are_read() {
    // Read without allocating when plain; an escape makes an owned copy.
    let start = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":\
                 {\"model\":\"claude-\\u006fpus\",\"usage\":{\"input_tokens\":1,\
                 \"output_tokens\":1,\"service_tier\":\"stand\\u0061rd\"}}}\n\n";
    let s = scan(&[start.as_bytes()]);
    assert_eq!(s.model(), Some("claude-opus"));
    assert_eq!(s.status(), UsageStatus::Partial);
    assert!(!s.usage().unpriced, "an escaped \"standard\" is standard");
}
