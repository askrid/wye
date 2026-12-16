# Roadmap

This page holds the status, the build order, open work, and exit criteria. Each milestone leaves a runnable system with focused tests. The git log has what was built when, and [CHANGELOG.md](../CHANGELOG.md) has what each release contains.

## Status

Release `0.2.0` is tested and benchmarked on one machine. Its Linux service and image are checked on Ubuntu 24.04. It has served Claude Code on a claude.ai subscription since 2026-10-30, with streaming, tool use, prompt caching, extended thinking, token counting, and background sessions.

Work continues in this order:

1. Fewer expensive tokens ([M2c](#m2c-fewer-expensive-tokens)).
2. Provider-held budgets ([M2](#m2-cost-policy-for-claude)).
3. The live checks: M0's API-key session, M3's Codex session, M4's live requests, and `wye service` on Linux.
4. The cost ceiling (M2).
5. A Compose example ([M1](#m1-team-ready-claude-code)).
6. Narrowable tokens (M1).
7. Vertex AI and AWS SigV4 ([M4](#m4-claude-across-providers-and-accounts)).

After these come model routing by subagent type, beyond size ([research](research.md#1-agent-aware-routing)), a Helm chart, and other agents on their native APIs.

### M0: Claude Code through Wye

Built and gated. The API-key half of the exit is open.

Exit: a real Claude Code session works through Wye with streaming, tool use, prompt caching, extended thinking, and token counting, both with an API key and with a claude.ai login through passthrough.

### M1: team-ready Claude Code

These are built:

- Wye tokens and identity-provider tokens.
- Model permissions and output-token ceilings.
- `apiKeyHelper` renewal ([operations.md](operations.md#token-renewal)).
- The usage scanner, and OTLP logs, metrics, and traces.
- `wye claude`, `wye service`, and `wye probe`.
- Every secret from a file (`{ file = "..." }`).
- An OCI image with a smoke test.
- Release archives, a shell installer, and a published image (`ghcr.io/askrid/wye`), all from a `v*` tag.

These are open:

- A Compose example and a Helm chart (internal service, health probes, secret references).
- A deny list in config (token subjects or key ids), so offboarding need not wait for the last token to expire. It takes effect on the next restart or rollout ([revocation](policy.md#revocation)).
- A Docker Swarm service that updates without dropping streams.
- [Narrowable tokens](research.md#3-narrowable-tokens-for-agent-swarms) for a subagent or a CI job.

Exit: a team runs Claude Code through a shared Wye with per-developer gateway tokens. It sees usage per developer and session in its existing [OpenTelemetry backend](glossary.md#usage-and-cost).

### M1b: agent-aware visibility

Retry headers, `GET /v1/models`, spend by [request class](glossary.md#usage-and-cost), cache-miss reasons, session traces, `wye report` (also over a time window), and tool calls are built.

These are open:

- Report-only secret detection, sampled per session. It needs a dependency decision and a measured overhead per MB. Values never leave the process ([background](research.md#what-the-request-scanner-could-also-find)).
- Usage records gain the time to first token, the config version (to see a rollout's mixed window), and the provider's request id (for support tickets).
- `wye report` by subject and by model.

Exit: a team sees each Claude Code session as a structure (prompts, subagents, compactions, tools), in its own OpenTelemetry backend or with `wye report`. Cost shows by request class, and every unexpected cache miss is flagged. The gateway keeps no state, and no gated metric is worse.

### M2: cost policy for Claude

The [price table](policy.md#price-table) is built and shows in records, OTLP, `wye report`, and `wye explain`. Cache diagnostics are built.

These are open:

- Provider-held budgets. The provider's own spend ledger caps each team, and Wye keeps no state.
  - Each budget owner (team, project, environment) gets its own provider workspace and API key, with a spend limit set at the provider.
  - An upstream lists the token subjects it serves, as patterns like those of model permissions. Failover stays among that owner's upstreams, because another owner's upstream would spend another budget.
  - An exhausted limit comes back as an explicit budget error.
  - Each provider sets how strict its limit is. It may be a hard stop or only an alert, possibly late. Check Anthropic's first ([research](research.md#verification-needed)). With the cost ceiling, the requests in flight at the cutoff bound the overshoot.
  - Prompt caches are per account, so budget owners share no cache. That is usually the isolation wanted.
- The [cost ceiling](research.md#6-provable-cost-bound) as a runaway guard for Claude models whose bounds are verified, capped by the context window. Every other model is labelled estimated-only. It is off by default on the Claude Code route.
- `wye explain` and policy tests report which upstream and budget a request uses, and the cost decision.

Exit: Anthropic workspace limits cap a team's monthly Claude spend, with no Wye state. Every request reports a provable or explicitly estimated cost bound next to its actual cost.

### M2b: model aliases and upgrade checks

Built ([architecture.md](architecture.md#model-aliases-and-upgrade-checks)). The exit is open.

Exit: a team moves a model alias for all its services by one reviewed config change, after the upgrade check showed no failing client.

### M2c: fewer expensive tokens

Not started. In agent traffic, most prompt tokens are already cache reads. The spend that can be cut is context carried from turn to turn, cache rebuilds, and large models on small background work ([evidence](research.md#where-the-tokens-go)). Wye never shortens or compresses a prompt.

- **Waste report.** `wye report` reads the usage log offline, names the expensive tokens, and prices a fix for each. It reports these:
  - Context carried past a threshold, and what clearing or compacting earlier would have cost.
  - The context each tool's output added, from the tool-time hint. That is the prompt's growth between two requests, times the requests that re-read it until compaction, at the cache-read price ("Bash output re-read 180 times cost $41").
  - Cache rebuilds with their cause, from cache diagnostics.
  - The cache TTL, 5 minutes or 1 hour, that would have cost least for this user's idle gaps, subagents included ("subagent cache writes expired unread: $X; a 1h TTL would save $Y"). The report names Claude Code's `promptCacheTtl` and `subagentPromptCacheTtl` settings.
  - Background and subagent requests on large models.
  - Tool definitions sent on every request and never called.

  Usage records gain the two inputs the report lacks. These are cache writes split by TTL, which the usage scanner already parses, and the size of the tools section.
- **Size-aware model routing.** An opt-in policy sends small requests of one class, auxiliary first, to a smaller model through the allowlisted `model` rewrite.
  - It decides from headers and the body's length. Every replica agrees, and it reads nothing beyond what an alias already reads.
  - It never touches a main-thread request, or a request large enough to be reading another model's cache.
  - It is off by default until quality is measured per request class ([research](research.md#1-agent-aware-routing)). `wye explain` shows the decision.
- **Savings estimate.** A request whose model Wye changed records what the same tokens would have cost at the requested model's price. `wye report` and an OTLP metric sum these, with the reason, as "saved by Wye". That sum stays apart from "waste found", which is what the report's fixes would save and which Wye does not claim. Savings with no per-request counterfactual, such as cache hits that cache affinity keeps, are not counted.

Wye does not add cache markers to app requests that send none (decided 2026-11-01). That would be a rewrite beyond the allowlist. The waste report names those requests and prices what markers would save.

Exit: on real logs, every line of waste the report names comes with a priced fix, and every saved dollar it shows traces to usage records. Size-aware model routing saves measurable spend on auxiliary requests with no measured loss of quality. No gated metric is worse.

### M3: Codex

These are built:

- The OpenAI route, which passes Responses and Chat Completions through, with a provider key or the caller's own OpenAI API key.
- Refusals in the OpenAI error shape.
- Model permissions and output-token ceilings.
- Usage and cost on all three APIs, non-streaming JSON included.
- `wye codex` ([architecture.md](architecture.md#codex-integration)), with Codex's headers mapped onto the same record fields.
- Stored responses that reach their upstream by cache affinity ([upstream-held state](architecture.md#upstream-held-state)).

These are open:

- A real Codex workflow that streams and calls tools through Wye, and tool-event fixtures recorded from it. It needs an OpenAI key.
- The `include_usage` decision ([open design decisions](architecture.md#open-design-decisions)).
- The OpenAI SDK, with equivalent unary and streaming behavior.
- Codex on a ChatGPT login, passed through as Claude Code's claude.ai login is, once its endpoint and terms are checked ([research](research.md#verification-needed)).

Exit: a team runs Claude Code and Codex through one Wye, under one policy, and sees both in one telemetry model.

### M4: Claude across providers and accounts

Routes with several [upstreams](glossary.md#requests-and-where-they-go), cache affinity with standby upstreams, failover before output, and Claude Platform on AWS and Bedrock with API keys are built ([selection and failover](architecture.md#upstream-selection-and-failover), [providers](architecture.md#claude-across-providers)).

The auth questions are in [open design decisions](architecture.md#open-design-decisions). These are open:

- One live request each on Bedrock and Claude Platform on AWS, and contract tests per provider against recorded responses.
- An opt-in smoke test per provider against the real service, for SDK compatibility. It does not replace the deterministic protocol tests.
- SigV4 for Bedrock and Claude Platform on AWS.
- Google Vertex AI, with the model in the URL, the `anthropic_version` splice (property-tested to keep every other byte unchanged), and access tokens.
- Re-reading a provider key file (`provider_key = { file = "..." }`) when it changes, so short-lived provider keys need no restart. Claude Platform on AWS issues 12-hour ones. The config itself still changes only by restart.
- Excluding an upstream for a model or feature it does not serve.

Exit: a team serves Claude Code from at least two providers and keeps prompt-cache hit rates within a few points of a single provider. It rides out one provider's overload without failed turns, and sees cost per provider.

### M5: benchmarks and optimization

The [commit gate](development.md#commit-gate) has run since M0, with provider, failover, and rejection variants. The agentgateway, Bifrost, LiteLLM, and KrakenD comparisons also started early. Numbers from three [reference-environment](benchmarks.md#reference-environment) runs of one commit are published ([results](benchmarks.md#results)).

These are open:

- A floor baseline, nginx or Envoy streaming with `proxy_buffering off`, for the overhead of a proxy that does nothing.
- Replay of the public TraceLab coding-agent trace for context sizes, output lengths, and turn gaps ([related work](research.md#related-work)).
- A separate load machine, because the load generator saturates first at multi-core load. The reference environment gives the gateway 4 vCPUs of 16. Then 10k streams.
- Soak (`wye-bench load --scenario paced`, for hours) and capacity per core (`--scenario capacity`) in the reference environment. Its published results have neither yet.
- A mock upstream that varies time to first token. Token rate, stream length, and a rejection rate already vary.
- The next competitors, each in passthrough at its best case. Check each one's license, version, and Claude Code support first, and record the result and configuration in [benchmarks.md](benchmarks.md).
  - LiteLLM's Rust gateway, next. Its July 2026 benchmark claims 0.7 ms p99 overhead against Bifrost's 4.5 ms.
  - Envoy AI Gateway, the infrastructure-standard data plane with LLM routing.
  - Helicone AI Gateway (Rust), with the same language and speed pitch.
  - Portkey gateway (Node), a popular open-source gateway.
- Targeted optimization of memory, time to first token, backpressure, and CPU.

Exit: comparative results document actual performance, workload assumptions, and tradeoffs. No speedup goal stands without a measurement behind it.

### M6: optional extensions

`wye policy-diff`, the CI half of [queryable policy](research.md#5-queryable-and-provable-policy), is built. An edge (WASM) adapter, [signed usage receipts](research.md#4-signed-usage-receipts), the rest of queryable policy, connect-only hedging, and other request-local experiments are not started.

Exit: each extension preserves, or explicitly revises, the statelessness and compatibility guarantees.

## Open findings

Review rounds ([development.md](development.md#review-rounds)) found these and have not fixed them yet. Each says why. The next round starts here.

- No minimum read rate. A client that accepts one window update a minute keeps its stream, its permit, and the memory of a [stalled stream](benchmarks.md#current-harness-and-baseline), because the write timeout resets on any progress. Open: `max_concurrent_requests` bounds it. A rate floor needs a per-stream throughput measure, and slow mobile links are legitimate.
- Upstream HTTP/2 connections send no keepalive pings. When a network path dies silently while the host is awake, its requests wait until `response_header_timeout` (`"10m"`), or until `stream_idle_timeout` (`"2m"`) once a stream has started. A sleep of the host is [detected](architecture.md#upstream-connections). Open: some front ends answer frequent pings with `GOAWAY`, so this needs a check against each provider.
- Chat Completions' `n` asks for several choices, each up to the output-token ceiling, so one request may generate `n` times the ceiling ([policy.md](policy.md#per-request-ceilings)). Open: reading `n` adds one more field under the hold, and whether to refuse or multiply is a policy choice.
- Model permissions read only the top-level `model`. A model named inside the body, such as a Responses `image_generation` tool's, is not checked ([policy.md](policy.md#model-permissions)). Open: each such field is provider-specific, so a list of them is a design change.
- OTLP metric series are first come, first served, 256 per metric. One client can fill the tool-name or subject series for the life of the process. Open: `wye.records.dropped` counts the excess. Per-attribute caps need a design.
- A chunked body whose chunk-size lines are padded (HTTP/1.1 allows leading zeros) can pin 8-32 KiB of the connection's read buffer per held or kept chunk, which counts as 1 KiB. Under such a client, the hold and failover budgets bound their charges, not memory. Open: a strict bound would copy each held or kept chunk, one more allocation per request (gated), or cap chunk-size framing, which hyper does not expose. The attack takes an authenticated client uploading gigabytes.
- A client that stalls mid-upload after the hold is reported as an upstream timeout (504) after `response_header_timeout` (`"10m"`). It keeps its permit and, on a failover route, its share of the kept-body budget. Decided (2026-11-02): no idle timer on uploads. It would add a timer to every request and a new way for slow uploads to fail.
- `wye-bench` leaves its gateways running when a signal reaches it alone, as a `kill` of its pid does. A terminal's Ctrl-C reaches its gateways too. Open: a signal handler (Tokio's `signal` feature) would stop them. A Ctrl-C, the usual way to stop a gate run, already does.
- The parsers of untrusted input have no `cargo-fuzz` targets. Property tests cover the scanners. Open: fuzzing needs a nightly toolchain, which is the maintainer's decision.
- `wye service uninstall` ignores any `bootout` failure (exit 3 means not loaded). Open: launchctl's other failure modes are unverified.
- Idle upstream sockets after a burst stay open until the peer closes them, because no `pool_timer` is set. Open: the fix needs a test that does not wait 90 s.
- `wye doctor` does not warn about a provider key file others can read. Mounted secrets are often 0444, so the check would need to tell them apart.
- `wye claude` starts the agent with an expired gateway token, and the agent then gets 401s. Wye could read the token's `exp` locally first.
- `wye report` has no cost column until the config has `[pricing]`, which `wye init` does not write ([why](policy.md#price-table); [visibility ideas](research.md#visibility-for-one-developer)).

## First release (0.1)

These had to be true to tag it:

- [x] The release workflow publishes a GitHub Release from a `v*` tag ([`v0.1.0-rc.1`](https://github.com/askrid/wye/releases/tag/v0.1.0-rc.1)).
- [x] `gh attestation verify` passes on its archives.
- [x] `wye service` has run on a real Linux machine (Ubuntu 24.04 on EC2, 2026-11-12).
- [ ] One full Claude Code session with an API key. Not run for 0.1.0. The README says this path is tested only against mocks.
- [x] A container image on GHCR, published by the release workflow from 0.1.0 on.

CONTRIBUTING, issue forms, Discussions, and a code of conduct wait while the project has one maintainer.

## Before 1.0

Every [invariant](architecture.md#invariants) and [security requirement](policy.md#security-requirements) is held by a test. These must also be true:

- [ ] Each endpoint × provider × feature in the support matrix passes conformance and integration tests, and the matrix is generated from their results.
- [ ] Claude Code and Codex at their target versions, Chat Completions with OpenAI, and each Claude provider pass contract tests against the live service.
- [ ] The image, the Compose example, and the Helm release need no datastore.
- [ ] Cost-saving claims are backed by usage, pricing, and task-quality evidence.
- [x] Model permissions and output-token ceilings read the body as strict UTF-8 JSON, as the provider's parser does. A body another decoder could read differently (another charset, a content encoding, bytes outside JSON, keys differing only in case) is refused (`crates/gateway-core/src/policy/tests.rs`, `crates/wye/tests/gateway/gateway_tokens.rs`).
- [x] `wye explain` answers as `serve` does, word for word, and an endpoint no route serves is refused (`crates/wye/tests/gateway/explain.rs`).
- [x] Shutdown drains streams within a configured deadline (`crates/wye/tests/gateway/lifecycle.rs`).
- [x] `wye claude` and `wye codex` start their agents against the gateway without changing the user's own configuration (`crates/wye/src/cli/wrapper.rs`).
