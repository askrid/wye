use proptest::prelude::*;

use super::*;

fn findings(body: &str) -> Findings {
    let mut scanner = UpgradeScanner::new();
    scanner.feed(body.as_bytes());
    scanner.findings()
}

fn rules(body: &str, target: &str) -> Vec<&'static str> {
    let target = Target::new(target).unwrap();
    target.issues(findings(body)).map(Rule::name).collect()
}

/// A Claude Code-shaped request that every current model accepts.
const CLEAN: &str = r#"{"model":"claude-opus-5","max_tokens":32000,"stream":true,
  "system":[{"type":"text","text":"You are Claude Code."}],
  "thinking":{"type":"adaptive"},
  "tools":[{"name":"Read","description":"Reads \"files\"","input_schema":{"type":"object","properties":{"role":{"type":"string"}}}}],
  "tool_choice":{"type":"auto"},
  "messages":[{"role":"user","content":[{"type":"text","text":"fix it"}]},
              {"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"role":"assistant"}}]},
              {"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"{\"role\":\"system\"}"}]}]}"#;

#[test]
fn a_clean_request_breaks_no_rule_on_any_model() {
    for target in MODELS.iter().flat_map(|(names, _)| *names) {
        assert!(rules(CLEAN, target).is_empty(), "{target}");
    }
}

/// One fixture per rule: the request field, and a model that rejects it and
/// one that accepts it.
#[test]
fn each_rule_is_caught_on_its_models_only() {
    for (body, rule, rejects, accepts) in [
        (
            r#"{"thinking":{"type":"disabled"}}"#,
            "thinking_disabled",
            "claude-sonnet-5-5",
            "claude-opus-5",
        ),
        (
            r#"{"thinking":{"type":"between_tools"}}"#,
            "between_tools",
            "claude-sonnet-5-6",
            "claude-sonnet-5-5",
        ),
        (
            r#"{"thinking":{"budget_tokens":1024,"type":"enabled"}}"#,
            "budget_tokens",
            "claude-opus-4-7",
            "claude-opus-4-6",
        ),
        (
            r#"{"tool_choice":{"type":"tool","name":"Read"}}"#,
            "forced_tool_choice",
            "claude-opus-5-5",
            "claude-sonnet-5",
        ),
        (
            r#"{"tool_choice":{"type":"any"}}"#,
            "forced_tool_choice",
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
        ),
        (
            r#"{"tools":[{"type":"bash_20250124"},{"type":"computer_20251124","name":"computer"}]}"#,
            "computer_tool",
            "claude-fable-5-2",
            "claude-fable-5-1",
        ),
        (
            r#"{"temperature":0.2,"messages":[]}"#,
            "sampling",
            "claude-opus-4-8",
            "claude-opus-4-6",
        ),
        (
            r#"{"top_k":5}"#,
            "sampling",
            "claude-haiku-5-5",
            "claude-sonnet-4-6",
        ),
        (
            r#"{"messages":[{"role":"system","content":"x"},{"role":"user","content":"y"}]}"#,
            "system_role",
            "claude-opus-4-7",
            "claude-opus-5-5",
        ),
    ] {
        assert_eq!(rules(body, rejects), [rule], "{body} on {rejects}");
        assert!(rules(body, accepts).is_empty(), "{body} on {accepts}");
        // Dated ids belong to their family.
        assert_eq!(
            rules(body, &format!("{rejects}-20261001")),
            [rule],
            "{body}"
        );
    }
}

/// A model without rules would otherwise seem to take every request.
#[test]
fn only_a_model_of_the_table_is_a_target() {
    for unknown in [
        "claude-opus-5-55",
        "claude-opus-5-5-x",
        "claude-opus-5-5-2026",
        "claude-haiku-4-5",
        "gpt-5.6",
        "claude-*",
        "",
    ] {
        assert!(Target::new(unknown).is_err(), "{unknown}");
    }
    let message = Target::new("claude-opus-9").unwrap_err().to_string();
    assert!(
        message.starts_with(
            "there are no rules for \"claude-opus-9\", only for claude-opus-5-6, claude-sonnet-5-6, "
        ),
        "{message}"
    );
    assert!(message.ends_with(", claude-sonnet-4-6"), "{message}");
}

/// Every model of the table rejects a prefill, so no pair of models shows it.
#[test]
fn only_the_last_message_counts_as_prefill() {
    let earlier =
        r#"{"messages":[{"role":"assistant","content":"a"},{"role":"user","content":"b"}]}"#;
    let last = r#"{"messages":[{"role":"user","content":"a"},{"role":"assistant","content":"{"}]}"#;
    for target in MODELS.iter().flat_map(|(names, _)| *names) {
        assert!(rules(earlier, target).is_empty(), "{target}");
        assert_eq!(rules(last, target), ["prefill"], "{target}");
    }
}

#[test]
fn every_two_way_split_gives_the_same_findings() {
    let body = r#"{"temperature":1,"thinking":{"type":"enabled","budget_tokens":9},"tools":[{"type":"computer_20250124"}],"tool_choice":{"type":"any"},"messages":[{"role":"system","content":"s \"q\" \\"},{"role":"assistant","content":"p"}]}"#;
    let whole = findings(body);
    assert_eq!(
        rules(body, "claude-opus-5-5"),
        [
            "budget_tokens",
            "forced_tool_choice",
            "computer_tool",
            "prefill",
            "sampling"
        ]
    );
    assert!(whole.system_role);
    for at in 0..=body.len() {
        let (a, b) = body.as_bytes().split_at(at);
        let mut scanner = UpgradeScanner::new();
        scanner.feed(a);
        scanner.feed(b);
        assert_eq!(scanner.findings(), whole, "split at {at}");
    }
}

#[test]
fn escaped_or_malformed_input_matches_nothing() {
    assert_eq!(
        findings(r#"{"thinking":{"type":"dis\u0061bled"}}"#).thinking,
        Some(Thinking::Other)
    );
    assert_eq!(
        findings(r#"["thinking",{"type":"disabled"}]"#),
        Findings::default()
    );
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic(
        chunks in crate::test_support::arbitrary_chunks(b"{}[],:\"\\ thinkgoolesmaryp_"),
    ) {
        let mut scanner = UpgradeScanner::new();
        for chunk in &chunks {
            scanner.feed(chunk);
        }
        let _ = scanner.findings();
    }
}
