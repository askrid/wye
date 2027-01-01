use proptest::prelude::*;

use super::*;
use crate::{
    test_support::{arbitrary_chunks, feed_cut},
    usage::tests::VOCABULARY,
};

/// A streamed chat completion with a tool call and, when asked for, usage.
fn stream(with_usage: bool) -> String {
    let mut s = String::from(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-5.5\",\"service_tier\":\"default\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}],\"usage\":null}\n\n\
         data: {\"id\":\"c1\",\"model\":\"gpt-5.5\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"the \\\"usage\\\":{} word\"}}],\"usage\":null}\n\n\
         data: {\"id\":\"c1\",\"model\":\"gpt-5.5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"\"}}]}}],\"usage\":null}\n\n\
         data: {\"id\":\"c1\",\"model\":\"gpt-5.5\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"name\\\":\\\"x\\\"}\"}}]}}],\"usage\":null}\n\n",
    );
    if with_usage {
        s.push_str("data: {\"id\":\"c1\",\"model\":\"gpt-5.5-2026-10-01\",\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":20,\"total_tokens\":120,\"prompt_tokens_details\":{\"cached_tokens\":60},\"completion_tokens_details\":{\"reasoning_tokens\":5}}}\n\n");
    }
    s.push_str("data: [DONE]\n\n");
    s
}

fn scan(bytes: &[u8]) -> ChatUsageScanner {
    let mut s = ChatUsageScanner::new();
    s.feed(bytes);
    s
}

#[test]
fn reads_the_usage_chunk_and_tool_calls() {
    let s = scan(stream(true).as_bytes());
    assert_eq!(s.status(), UsageStatus::Complete);
    assert_eq!(s.model(), Some("gpt-5.5-2026-10-01"));
    let usage = s.usage();
    assert_eq!(usage.input_tokens, Some(40));
    assert_eq!(usage.cache_read_input_tokens, Some(60));
    assert_eq!(usage.output_tokens, Some(20));
    assert!(!usage.unpriced);
    // The argument delta's escaped "name" is not a second call.
    let tools = s.finish().tool_calls.unwrap();
    assert_eq!(tools.iter().collect::<Vec<_>>(), [("get_weather", 1)]);
}

#[test]
fn cache_writes_are_for_the_shorter_lifetime() {
    let details = "\"cached_tokens\":60";
    let written = format!("{details},\"cache_write_tokens\":30");
    let usage = scan(stream(true).replace(details, &written).as_bytes()).usage();
    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.cache_creation_input_tokens, Some(30));
    assert_eq!(usage.cache_creation_short_tokens, Some(30));
}

#[test]
fn without_include_usage_the_usage_is_unknown() {
    let s = scan(stream(false).as_bytes());
    assert_eq!(s.status(), UsageStatus::Unknown);
    assert_eq!(s.model(), Some("gpt-5.5"), "from the first chunk");
}

/// The first token is the first of the model's own words. Services with the
/// same API have fields of their own for its thinking.
#[test]
fn output_begins_with_text_thinking_or_a_tool_call() {
    let call = |function: &str| {
        let call = format!(r#"{{"index":0,"id":"c","type":"function","function":{{{function}}}}}"#);
        format!(r#"{{"delta":{{"tool_calls":[{call}]}}}}"#)
    };
    for (choice, expected) in [
        ("", false),
        (
            r#"{"delta":{"role":"assistant","content":"","refusal":null}}"#,
            false,
        ),
        (
            r#"{"delta":{"content":null,"reasoning_details":[]}}"#,
            false,
        ),
        (
            r#"{"delta":{},"finish_reason":"stop","logprobs":{"token":"x"}}"#,
            false,
        ),
        (r#"{"delta":{"content":"Hi"}}"#, true),
        (r#"{"delta":{"content":"","reasoning_content":"Hm"}}"#, true),
        (r#"{"delta":{"refusal":"No"}}"#, true),
        (&call(r#""name":"f","arguments":"""#), true),
        (&call(r#""arguments":"""#), false),
        (r#"{"text":"","index":0}"#, false),
        (r#"{"text":"Hi","index":0}"#, true),
    ] {
        for usage in ["null", r#"{"prompt_tokens":1}"#] {
            let chunk = format!("data: {{\"choices\":[{choice}],\"usage\":{usage}}}\n\n");
            assert_eq!(scan(chunk.as_bytes()).has_output(), expected, "{chunk}");
        }
    }
    // One that can't be read, and two lines that are no chunks.
    for (data, expected) in [(r#"{"choices":0}"#, true), ("[DONE]", false), ("", false)] {
        let line = format!("data: {data}\n\n");
        assert_eq!(scan(line.as_bytes()).has_output(), expected, "{line}");
    }
}

/// Azure's first chunk is about the prompt, and names no model.
#[test]
fn the_model_can_come_in_a_later_chunk() {
    let about_the_prompt = r#"{"model":"","choices":[],"prompt_filter_results":[]}"#;
    let stream = format!("data: {about_the_prompt}\n\n{}", stream(false));
    assert_eq!(scan(stream.as_bytes()).model(), Some("gpt-5.5"));
}

#[test]
fn a_cut_or_odd_usage_chunk_is_unknown() {
    let full = stream(true);
    let cut = &full[..full.find("\"total_tokens\"").unwrap()];
    assert_eq!(scan(cut.as_bytes()).status(), UsageStatus::Unknown);
    let odd = stream(true).replace("\"prompt_tokens\":100", "\"prompt_tokens\":\"many\"");
    assert_eq!(scan(odd.as_bytes()).status(), UsageStatus::Unknown);
}

#[test]
fn a_service_tier_other_than_default_is_unpriced() {
    let flex = stream(true).replace(
        "\"model\":\"gpt-5.5-2026-10-01\",",
        "\"model\":\"gpt-5.5\",\"service_tier\":\"flex\",",
    );
    assert!(scan(flex.as_bytes()).usage().unpriced);
}

proptest! {
    #[test]
    fn any_chunking_reads_the_same(cuts in proptest::collection::vec(0usize..1500, 0..12)) {
        let full = stream(true);
        let whole = scan(full.as_bytes());
        let mut s = ChatUsageScanner::new();
        feed_cut(full.as_bytes(), cuts, |piece| s.feed(piece));
        prop_assert_eq!(s.usage(), whole.usage());
        prop_assert_eq!(s.model(), whole.model());
        prop_assert_eq!(s.status(), UsageStatus::Complete);
        prop_assert_eq!(s.tools.as_deref(), whole.tools.as_deref());
        prop_assert!(s.has_output());
    }

    #[test]
    fn arbitrary_bytes_never_panic(chunks in arbitrary_chunks(VOCABULARY)) {
        let mut s = ChatUsageScanner::new();
        for chunk in &chunks {
            s.feed(chunk);
        }
        let _ = (s.status(), s.usage(), s.model());
    }
}

#[test]
fn an_overlong_model_name_is_not_kept() {
    let long = "m".repeat(1000);
    let s = scan(stream(true).replace("gpt-5.5", &long).as_bytes());
    assert_eq!(s.model(), None);
}
