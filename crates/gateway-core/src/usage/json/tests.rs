use proptest::prelude::*;

use super::*;
use crate::{
    test_support::{arbitrary_chunks, feed_cut},
    usage::tests::VOCABULARY,
};

const MESSAGE: &str = r#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"a \"usage\":{\"input_tokens\":99} lookalike"},{"type":"tool_use","id":"tu_1","name":"Bash","input":{"command":"ls","name":"not-a-tool","usage":{"input_tokens":7}}}],"stop_reason":"tool_use","usage":{"input_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":5,"output_tokens":20,"service_tier":"standard"}}"#;

const RESPONSE: &str = r#"{"id":"resp_1","object":"response","status":"completed","model":"gpt-5.5-2026-10-01","output":[{"type":"reasoning","summary":[]},{"type":"function_call","call_id":"c1","name":"shell","arguments":"{\"usage\":1}"},{"type":"web_search_call","status":"completed"},{"type":"message","content":[{"type":"output_text","text":"hi"}]}],"service_tier":"default","usage":{"input_tokens":1000,"input_tokens_details":{"cached_tokens":600},"output_tokens":40,"output_tokens_details":{"reasoning_tokens":30}}}"#;

fn scan(api: Api, body: &str) -> JsonUsageScanner {
    let mut s = JsonUsageScanner::new(api);
    s.feed(body.as_bytes());
    s
}

#[test]
fn reads_a_messages_body() {
    let s = scan(Api::Messages, MESSAGE);
    assert_eq!(s.status(), UsageStatus::Complete);
    assert_eq!(s.model(), Some("claude-opus-5-5"));
    let usage = s.usage();
    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.cache_read_input_tokens, Some(5));
    assert_eq!(usage.output_tokens, Some(20));
    assert!(!usage.unpriced);
    let tools = s.finish().tool_calls.unwrap();
    assert_eq!(tools.iter().collect::<Vec<_>>(), [("Bash", 1)]);
}

#[test]
fn reads_a_responses_body() {
    let s = scan(Api::Responses, RESPONSE);
    assert_eq!(s.status(), UsageStatus::Complete);
    assert_eq!(s.model(), Some("gpt-5.5-2026-10-01"));
    let usage = s.usage();
    assert_eq!(usage.input_tokens, Some(400));
    assert_eq!(usage.cache_read_input_tokens, Some(600));
    assert_eq!(usage.output_tokens, Some(40));
    assert!(usage.unpriced, "a hosted web search");
    let tools = s.finish().tool_calls.unwrap();
    assert_eq!(
        tools.iter().collect::<Vec<_>>(),
        [("shell", 1), ("web_search", 1)]
    );
}

#[test]
fn server_tools_and_tiers_are_unpriced() {
    let search = MESSAGE.replace(
        r#""service_tier":"standard""#,
        r#""server_tool_use":{"web_search_requests":1}"#,
    );
    assert!(scan(Api::Messages, &search).usage().unpriced);
    let flex = RESPONSE
        .replace(r#""service_tier":"default""#, r#""service_tier":"flex""#)
        .replace(r#"{"type":"web_search_call","status":"completed"},"#, "");
    assert!(scan(Api::Responses, &flex).usage().unpriced);
}

#[test]
fn a_cut_or_odd_body_is_unknown() {
    let cut = &MESSAGE[..MESSAGE.len() - 30];
    assert_eq!(scan(Api::Messages, cut).status(), UsageStatus::Unknown);
    assert_eq!(scan(Api::Messages, "[1,2]").status(), UsageStatus::Unknown);
    assert_eq!(
        scan(Api::Messages, r#"{"model":"m","usage":null}"#).status(),
        UsageStatus::Unknown
    );
    // A long completion does not matter.
    let long = MESSAGE.replace("lookalike", &"x".repeat(2 << 20));
    assert_eq!(scan(Api::Messages, &long).usage().output_tokens, Some(20));
}

/// Anthropic lists each model call behind an answer, and a search can take
/// dozens of them.
#[test]
fn a_long_list_of_model_calls_is_read() {
    let with = |calls: usize| {
        let list = vec![r#"{"type":"message","input_tokens":1000,"output_tokens":100}"#; calls];
        MESSAGE.replace(
            r#""service_tier":"standard""#,
            &format!(r#""iterations":[{}]"#, list.join(",")),
        )
    };
    for size in [1, 1000, usize::MAX] {
        let mut s = JsonUsageScanner::new(Api::Messages);
        for piece in with(100).as_bytes().chunks(size) {
            s.feed(piece);
        }
        assert_eq!(s.usage().output_tokens, Some(20), "in pieces of {size}");
    }
    let endless = scan(Api::Messages, &with(2000));
    assert_eq!(endless.status(), UsageStatus::Unknown);
}

proptest! {
    #[test]
    fn any_chunking_reads_the_same(cuts in proptest::collection::vec(0usize..700, 0..10), responses: bool) {
        let (api, body) = if responses { (Api::Responses, RESPONSE) } else { (Api::Messages, MESSAGE) };
        let whole = scan(api, body);
        let mut s = JsonUsageScanner::new(api);
        feed_cut(body.as_bytes(), cuts, |piece| s.feed(piece));
        prop_assert_eq!(s.usage(), whole.usage());
        prop_assert_eq!(s.model(), whole.model());
        prop_assert_eq!(s.status(), UsageStatus::Complete);
        prop_assert_eq!(s.fields.tools.as_deref(), whole.fields.tools.as_deref());
    }

    #[test]
    fn arbitrary_bytes_never_panic(
        chunks in arbitrary_chunks(VOCABULARY),
        api in prop::sample::select(vec![Api::Messages, Api::Responses, Api::ChatCompletions]),
    ) {
        let mut s = JsonUsageScanner::new(api);
        for chunk in &chunks {
            s.feed(chunk);
        }
        let _ = (s.status(), s.usage(), s.model());
    }
}

#[test]
fn reads_a_chat_completion_body() {
    let body = r#"{"id":"c1","object":"chat.completion","model":"gpt-5.5","choices":[{"index":0,"message":{"role":"assistant","content":"x","tool_calls":[{"id":"t","type":"function","function":{"name":"f","arguments":"{}"}}]}}],"service_tier":"default","usage":{"prompt_tokens":50,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":10}}}"#;
    let s = scan(Api::ChatCompletions, body);
    assert_eq!(s.status(), UsageStatus::Complete);
    assert_eq!(s.model(), Some("gpt-5.5"));
    let usage = s.usage();
    assert_eq!(usage.input_tokens, Some(40));
    assert_eq!(usage.cache_read_input_tokens, Some(10));
    assert_eq!(usage.output_tokens, Some(7));
}

/// An embedding writes nothing, so its price needs an output of zero. An
/// answer that leaves out what it wrote stays without one.
#[test]
fn reads_what_an_embedding_took() {
    let body = |usage: &str| {
        format!(
            r#"{{"object":"list","data":[{{"object":"embedding","index":0,"embedding":[0.1,-2e-3]}}],"model":"text-embedding-3-small","usage":{usage}}}"#
        )
    };
    let read = |usage: &str| {
        let s = scan(Api::ChatCompletions, &body(usage));
        (s.usage().input_tokens, s.usage().output_tokens)
    };
    assert_eq!(
        read(r#"{"prompt_tokens":8,"total_tokens":8}"#),
        (Some(8), Some(0))
    );
    assert_eq!(
        read(r#"{"prompt_tokens":8,"total_tokens":9}"#),
        (Some(8), Some(1))
    );
    assert_eq!(read(r#"{"prompt_tokens":8}"#), (Some(8), None));
    assert_eq!(
        read(r#"{"prompt_tokens":8,"total_tokens":7}"#),
        (Some(8), None)
    );
}

/// Some models that write down speech are billed by the minute.
#[test]
fn a_usage_without_tokens_is_unknown() {
    let transcript = |usage: &str| {
        let body = format!(r#"{{"text":"hi","usage":{usage}}}"#);
        scan(Api::Responses, &body).status()
    };
    assert_eq!(
        transcript(r#"{"type":"duration","seconds":3}"#),
        UsageStatus::Unknown
    );
    assert_eq!(
        transcript(
            r#"{"type":"tokens","input_tokens":14,"input_token_details":{"audio_tokens":14},"output_tokens":45,"total_tokens":59}"#
        ),
        UsageStatus::Complete
    );
}
