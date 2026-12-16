# Research

Open questions, ideas, and experiments. Nothing here is a product promise. [benchmarks.md](benchmarks.md) has measured results, and [roadmap.md](roadmap.md) has status and build order.

## Questions to test

- Does skipping to the next `"` or `\` with `memchr2` inside long strings, instead of reading a byte at a time, cut the request scanners' CPU per MB enough to run cache diagnostics on every session? `memchr2` uses SIMD inside the `memchr` crate Wye already depends on, so Wye adds no `unsafe` code of its own. It differs from the rejected SWAR string-end search and from the full SIMD stage-1 scanner ([verdicts](#rejected-or-not-adopted)). Most of a Claude Code body is long strings, which is where a skip pays. Measure with `scripts/bench.sh ab` on `diag_agent_upload_cpu_ms_per_mb` and `models_agent_upload_cpu_ms_per_mb`.
- How fast does a disconnect release upstream work, and does the provider stop generation or billing?
- How much does cache affinity raise cache hit rate and lower billed cost on real agent workloads?
- Which results hold only against the mock?

A gateway adds a hop and cannot beat direct access on latency. Real-provider experiments are opt-in and record model, usage, cache behavior, pricing, and billed cost.

## Verification needed

Each entry gives a feature, the provider fact it assumes, and how to check that fact. Each fact is confirmed with a source before its feature ships. The cost bound and agent-aware routing list their own facts below.

- **[Provider-held budgets](policy.md#provider-held-budgets)**: which providers enforce workspace spend limits as hard stops, and with what lag. Check: drive a low-limit project past its limit.
- **M0**: Claude Code's gateway contract, per release. Check: the [gateway guide](https://code.claude.com/docs/en/llm-gateway-protocol), and contract tests per release.
- **M3**: Codex's transport and base-URL support for Responses, read from Codex's source (970111f) and its gateway guide on 2026-10-26 ([architecture.md](architecture.md#codex-integration)). Check: one real Codex session through Wye.
- **Responses cost**: OpenAI `input_tokens` include `cached_tokens`, and `output_tokens` include reasoning tokens. Check: the OpenAI API reference, and one recorded response with a cache hit.
- **`include_usage` default**: which SDKs tolerate the extra usage chunk with empty `choices`. Check: SDK conformance tests.
- **Bedrock provider** (built with `x-api-key`): Bedrock's Messages endpoint takes its API key in `x-api-key` (per Anthropic's page) or `Authorization: Bearer` (per AWS's page), and takes `anthropic.`-prefixed ids for every current model. Check: one request with each header, and a recorded stream.
- **Signing streamed bodies** ([M4](architecture.md#claude-across-providers)): Bedrock's Messages endpoint and Claude Platform on AWS accept SigV4 with `UNSIGNED-PAYLOAD`. Check: one signed request per endpoint.
- **M4**: Vertex's streaming URL and framing, and `count_tokens` and `anthropic-beta` on each Claude provider. Check: platform docs, and one recorded stream per provider.
- **Codex for one developer without an OpenAI key**: whether Codex on a ChatGPT login can go through a loopback gateway, given its endpoint, request encoding, and terms of use. Check: Codex's source, OpenAI's terms, and one session through a loopback gateway.
- **Failover without duplicate billing**: a `429` or `529` from each Claude provider means the request was not processed. Check: provider docs and billing records.
- **[Upgrade checks](architecture.md#model-aliases-and-upgrade-checks)**: each rule (a field a model rejects), built from Anthropic's migration guide (2026-10-26). Check: one opt-in live request per rule.

## Related work

Each entry gives the work, its core idea, and how it fits a gateway with no shared state. Summaries come from abstracts, so check figures before citing them. Work that needs shared state is under [rejected approaches](#rejected-approaches).

- ***The Tail at Scale***: hedged requests. Fit: request-local, but risks duplicate billing.
- **Netflix `concurrency-limits`**: adaptive admission derived from RTT. Fit: needs local state across requests.
- **Maglev / rendezvous hashing**: stable selection when membership changes. Fit: deterministic; the basis of cache affinity.
- **FrugalGPT / RouteLLM**: offline, quality-aware model selection. Fit: works if the policy is static at runtime.
- **Macaroons / Biscuit**: offline attenuated authorization (team → project → subagent) without contacting an issuer. Fit: covers authorization, not cumulative usage; see [narrowable tokens](#3-narrowable-tokens-for-agent-swarms).
- **[TraceLab](https://arxiv.org/abs/2606.30560)** (2026): ~4,300 Claude Code and Codex sessions, with long loops, long contexts, short outputs, and imperfect cache hits. Fit: a benchmark workload, and evidence for cache-miss diagnostics.
- **[CacheWise](https://huggingface.co/papers/2606.16824.md)**, **[Agentic Coding in the Wild](https://www.microsoft.com/en-us/research/publication/agentic-coding-in-the-wild-characterizing-github-copilot-at-production-scale/)** (2026): agent traces with large repeated prefixes, and loops coupled 1:1 with tool calls. Fit: uploads and per-event overhead matter, not bulk throughput.
- **[CacheRoute](https://arxiv.org/pdf/2608.19677)**, **[KV-cache-aware load balancing](https://www.arxiv.org/pdf/2601.18999)** (2026): prefix-affinity routing raises cache hits from 64% to 93%, and affinity can cost capacity. Fit: motivates a stateless load bound on cache affinity.
- **[R2-Router](https://arxiv.org/abs/2602.02823)**, **[When Routing Collapses](https://arxiv.org/abs/2602.03478)**, **[ContextualRouter](https://aclanthology.org/2026.eacl-srw.22)** (2026): route by model and output budget; routers drift to the strongest model; kNN matches complex routers. Fit: simple routing tables fit static config.
- **[IETF Attenuating Agent Tokens](https://datatracker.ietf.org/doc/html/draft-niyikiza-oauth-attenuating-agent-tokens-00)** (draft): JWT-based offline attenuation for agent delegation. Fit: a standard format for narrowable tokens.

## Feature directions

Every direction here is request-local, keeps config in Git, and leaves analysis to the user's [OpenTelemetry backend](glossary.md#usage-and-cost). Wye already has [cache-miss diagnostics](architecture.md#cache-diagnostics), clean stream endings ([failure behavior](operations.md#failure-behavior)), and [aliases and upgrade checks](architecture.md#model-aliases-and-upgrade-checks), each documented where it lives.

### 1. Agent-aware routing

The agent keeps the phase decision, because only the agent knows the phase; Claude Code does not signal plan mode to a gateway (decided 2026-11-01). Wye holds the request-local policy around that decision. The policy is aliases, model permissions, and the allowlisted `model` rewrite within one model family. It keys on Claude Code's request-class and agent-type headers, and is fitted offline from the cost per [request class](glossary.md#usage-and-cost).

[Size-aware model routing](glossary.md#planned) for small auxiliary requests comes first ([M2c](roadmap.md#m2c-fewer-expensive-tokens)). Routing by subagent type comes later, and applies to every turn of that subagent so its cache survives. Before any of it becomes a default, it needs `CLAUDE_CODE_GATEWAY_HINT_HEADERS=1`, each class's share from opt-in telemetry, and each class's quality on a smaller model in a task-level evaluation.

Wye does not propose classifying prompt content or switching a conversation's model mid-session.

Agents already route by phase (Claude Code's [`opusplan`](https://code.claude.com/docs/en/model-config) and [subagent models](https://code.claude.com/docs/en/sub-agents), [Codex](https://learn.chatgpt.com/docs/config-file/config-reference), [Aider](https://aider.chat/docs/usage/modes.html), [Cline](https://docs.cline.bot/core-workflows/plan-and-act)). Routers that classify each request (Cursor, [Copilot](https://docs.github.com/en/copilot/concepts/models/auto-model-selection), [OpenRouter](https://openrouter.ai/docs/guides/routing/routers/auto-router), [LiteLLM](https://docs.litellm.ai/docs/proxy/auto_routing)) pin a session, or switch only at cache boundaries, because each model has [its own cache](https://code.claude.com/docs/en/prompt-caching). 2026 studies find that routing needs the agent's own trajectory ([SWE-Router](https://arxiv.org/abs/2607.00053), [Agent-as-a-Router](https://arxiv.org/abs/2606.22902)).

### 3. Narrowable tokens for agent swarms

With [narrowable tokens](glossary.md#planned) (planned), a holder derives a narrower gateway token offline (team → developer → CI job → subagent), narrowing its models, output-token ceiling, and expiry. Such a token caps each request, never cumulative spend. Replay within the validity window stays possible.

### 4. Signed usage receipts

I propose a signed receipt per request, written to the usage log and OTLP. It holds the subject, session, model, status, reported usage, the provider's `request-id`, and `prev`, the hash of the previous receipt from the same process. It is a compact JWS with `alg` pinned to `EdDSA`. Each process keeps its own hash chain, so a deletion breaks a chain without coordination. `wye receipt verify` checks signatures and gaps offline. The receipt holds no body hash, because SHA-256 of 1 MiB takes 2.16 ms, more than Wye's whole upload overhead. Each signature costs 13.7 µs in the writer task, ~1.5% of a core at 1,000 requests/s. A receipt attests what Wye forwarded and what the provider reported, not what the provider billed.

### 5. Queryable and provable policy

This is Zelkova-style analysis over static config, beyond what `wye explain` does for one request. The CI check, [`wye policy-diff`](operations.md#commands), is built. The question form, such as "who can reach Opus?" or "which subjects or grants reach this model?", is open. It needs the token side as data.

### 6. Provable cost bound

Planned for [M2](roadmap.md#m2-cost-policy-for-claude). The rule it serves is in [policy.md](policy.md#provable-cost-ceiling). The bound needs no tokenizer dependency and no network call. It uses the [price table](policy.md#price-table) and each model's context window.

```text
max_input_tokens = min(input_bytes, model_context_window) + provider_overhead
max_cost = max_input_tokens × highest_input_price_reachable
         + output_ceiling   × output_price_per_token
```

- Input: a byte-level BPE token covers at least one byte, so input tokens ≤ UTF-8 bytes. The body's size over-counts, since it includes JSON syntax. The context window caps the count, because the provider rejects a larger request. Verify per tokenizer, template tokens included, from its construction and from adversarial requests checked against reported usage.
- Output: Wye would insert or lower the output-token field to `output_ceiling` ([allowlisted rewrite](architecture.md#forwarding-contract)). The ceiling must count reasoning tokens. Verify per model with low limits and reasoning on, against usage.
- Images: add each model's per-image token maximum instead of counting base64 bytes. Anthropic bills by pixel dimensions, capped after resizing.
- Cache: reads bill at or below the input price and are ignored. Writes use the highest write price the request can trigger; a 1-hour TTL costs more than 5 minutes.
- Prompt-length tiers: price the whole bound at the tier its worst case reaches, input bytes plus `output_ceiling`.
- Provider-added input: add each documented overhead, such as chat-template tokens and the tool-use system prompt that `tools` adds. Verify the overheads, the image maximum, and the tiers from provider docs and from requests with and without images and `tools`.
- Refused under the cost ceiling: audio and files (priced by separate formulas), hosted tools billed per call, priority or other service tiers, any field the price table does not cover, images until their maximum is verified, and any model whose bounds are unverified.

The bound is loose on purpose, so it always holds. Telemetry would report it beside the actual cost. Agent traffic reads most input from the cache at 5 to 10 percent of the input price, while the bound assumes writes, so the bound can exceed actual cost by an order of magnitude. It guards against runaway requests, such as an enormous context at the most expensive tier or an unbounded output. It is not a budget. Still open are the ratio of bound to actual cost on real Claude Code sessions, from opt-in telemetry, and a tighter bound that subtracts non-billable framing.

### 7. Reliability

- Connect-only hedging: race a second connection attempt, never a second request.
- Deterministic simulation testing: Wye, mock, and clients in a simulated network with seeded faults.
- Proof-of-possession tokens: bind gateway tokens to a client key.

### Agent-native directions

Claude Code tells a gateway enough to act on without exposing prompts ([contract](architecture.md#claude-code-gateway-contract), [prompt caching for agents](https://arxiv.org/abs/2601.06007)). Wye uses it for attribution by session, subagent, and request class, for cache-miss reasons, for one trace per session (checked in Jaeger across two replicas), and for tool calls. All of these are built. [Report-only secret detection](#what-the-request-scanner-could-also-find) is open.

### Visibility for one developer

Only a gateway can add what this section lists (2026-10-30). [Positioning](product.md#positioning) covers today's tools. No tool prices what-ifs for the prompt cache, the carried cost of tool output, or a per-prompt bill. The first two are the [M2c](roadmap.md#m2c-fewer-expensive-tokens) waste report. The ideas below go beyond it. They run in the usage writer task or an offline CLI, never on the request path.

- **A per-prompt bill with labels.** Main, subagent, and auxiliary requests roll up per prompt. Each prompt is labeled with its first line, which the CLI joins in from Claude Code's local transcripts (they carry `promptId`), so prompt text never enters the usage log.
- **`wye statusline`.** It reads the end of the usage log for the status line's session and prompt. It shows this prompt's cost with its subagents and retries, the last cache rebuild, and the costliest carried tool. It is the delivery channel for the waste report and the per-prompt bill.
- **Complete API-equivalent spend.** Subscription value at API prices, including what transcripts miss. Prices applied at report time would price old logs too; a log written without `[pricing]` has no `cost_usd`.
- **Failure summary.** 429, 529, and 5xx answers, cancellations, and time lost, with the expected session-start probe counted apart.

Live 5h/7d headroom is not worth building, because Claude Code already reads it from the headers Wye forwards. Whether the status line's `rate_limits` works behind Wye is unverified; it likely does, for the same reason.

### Where the tokens go

This is the evidence behind [M2c](roadmap.md#m2c-fewer-expensive-tokens). It was measured on 2026-11-01 from one developer's usage log, and covers 595 Claude Code requests in 3 sessions, all on Opus 5.5 through a claude.ai subscription. Spend is in units of the input price, at Opus 5.5's [ratios](https://platform.claude.com/docs/en/about-claude/pricing). Output is 5 and cache read 0.05. Cache write is 2 on the main agent, which gets Claude Code's 1-hour TTL on a subscription ([caching](https://code.claude.com/docs/en/prompt-caching)), and 1.25 elsewhere (5 minutes). The usage log does not split writes by TTL, so writes follow Claude Code's defaults. The sample is one developer and one model, and the shares will differ by workload.

| Spend | Share |
|---|---|
| Cache reads (97.6% of prompt tokens) | 43.2% |
| Of those, main-thread context beyond 200k tokens | 20.7% |
| Cache writes | 31.3% |
| Of those, 5 requests rebuilding large conversations | 19.1% |
| Of those, other session and subagent starts | 2.5%, expected |
| Output | 18.3% |
| Uncached input | 7.3% |
| Auxiliary requests (176, all on Opus) | 14.8% |
| Of those, the 141 under 50k tokens | 10.8% |

The median main request carried 400k tokens. Sessions ran to about 968k before their one compaction. Four of the 5 rebuilds came after 7.5-15.6 idle hours, past any cache TTL, at 181k-497k tokens each. The fifth opened a session with 879k.

- Shortening or compressing prompts at the gateway would raise the bill and break report-don't-rewrite. At Opus 5.5's prices, a changed byte in a cached prefix turns reads at 0.05 into writes at 1.25 or 2, 25 to 40 times the price.
- What can be cut is context carried from turn to turn, conversations resumed after a break, rebuilds with a cause to fix, and the main model on small background work. Only the user or the agent can act on a resumed conversation, by clearing, compacting, or starting fresh first. On a subscription, Claude Code runs every background request on the main model ([source](https://code.claude.com/docs/en/llm-gateway-protocol)). Only small requests should move. Each model has its own cache, so a large auxiliary request, which reads the main thread's cache, would rebuild that context at write prices.
- TTL advice must be computed per user, from timestamps. This user already had the 1-hour TTL and lost the cache after hours, while an API key defaults to 5 minutes. Idle time past the TTL shows only across requests. One request cannot tell that it starts a session or a subagent, so its record says `cache_miss: unexplained`, and `wye report` counts those first writes as starts.

### What the request scanner could also find

Proposed 2026-11-07. Each idea runs in the request scanner or offline from the usage log. Each keeps no prompt text and reports a fix with its price, and none changes a request. Prices below are the [policy.md](policy.md#price-table) example for Opus 5.5 ($4 input, $0.20 cache read, $5 or $8 cache write, per million tokens).

- **Cache-break forensics.** `wye report` compares the [`prompt_hashes`](operations.md#usage-records-and-telemetry) of a session's consecutive requests. For each cache miss, it names the first section whose hash changed, in the cache's order (tools, system, then messages), with what the miss cost, and sums these across sessions, replicas, and clients. A 400k-token turn that reads its cache costs about $0.08, and one that rewrites it costs $2.00 to $3.20, which is why one cause matters. The report can tell four causes apart. Tool definitions were reordered or edited (same count, new hash), as by an MCP server that lists its tools differently on each start. The system prompt changed, as when `CLAUDE.md` or a hook is edited mid-session. The model switched, and each model has its own cache. The session sat idle past the TTL, which timestamps show, priced against Claude Code's `promptCacheTtl` and `subagentPromptCacheTtl`. It names a section, not a line; a hash per tool definition would name the tool. No Wye command reads the hashes yet, so this is their planned reader. Today the comparison is left to a query in the user's OpenTelemetry backend, and Claude Code's own `last_miss_cause` covers its main thread only.
- **Duplicate content within a request.** Content-defined chunks of the request's string values find the same file read twice, or a tool output repeated in one context. The chunks come from a rolling hash, so boundaries survive edits, and each is counted under the cache-diagnostics key. The record carries only how many bytes repeat and in how many places. The waste report prices them as tokens re-read every turn until compaction. It is stateless, because it compares one request's content with itself.
- **Report-only secret detection.** A multi-pattern search over request bodies for credential formats (`sk-ant-`, `sk-`, `AKIA`, `ghp_`, `xoxb-`, private-key headers) records a count per kind, never a value. `wye report` and an OTLP metric show which sessions and subjects sent one to a provider. For a team, this answers what no provider dashboard does, such as "3 sessions sent an AWS key to the model this week". It only reports, like upgrade checks. Blocking would end a session, and redacting would break its cache. Both are guardrails, which Wye will not do. The `aho-corasick` crate's Teddy algorithm runs such searches with SIMD; a hand-written scan of a few prefixes is the alternative (open on the [roadmap](roadmap.md)).

All three cost CPU per uploaded MB. Cache diagnostics already raise upload CPU from 0.60 to 1.49 ms per MB in the [reference environment](benchmarks.md#reference-environment), which is why they are sampled per session. The first of the [questions to test](#questions-to-test) decides whether they can run on every request.

## Rejected approaches

Each of these needs state shared across requests or replicas, which Wye does not keep ([state boundary](policy.md#state-boundary)). The [README](../README.md#what-wye-will-not-do) lists what Wye will not do.

- Semantic or response caching, global rate limits, redemption-based tokens, and adaptive per-node concurrency.
- Loop detection or spend caps per session, prompt rewriting for cache efficiency beyond the [allowlist](architecture.md#forwarding-contract), and blocking tool calls. Agent control is a non-goal.
- Signed balances: if a token says `$20 remaining` and Wye returns a new `$18` token, a client can still reuse the original on another replica, because signature verification does not track redemption.
- A delayed cutoff: feeding OTLP usage to an external aggregator that triggers a GitOps policy rollout gives monitoring, not a budget. Export loss, aggregation windows, rollout delay, and in-flight requests all cause overshoot.
- Redis, PostgreSQL, or SQLite ledgers: they solve global quotas but add state and an operational dependency. SQLite makes even one instance stateful.
- Peer-to-peer actors: ownership, replication, fencing, quorum, and failover keep state inside the gateway. Total cluster loss destroys unpersisted balances.
- Escrow or quota leasing: reduces coordination, but still needs durable ownership and recovery.
- Gossip or bounded-counter CRDTs: converge eventually, but cannot cap concurrent overspend without coordination.
- RLN, nullifiers, Privacy Pass, offline e-cash, one-time credentials, hash chains, proof of work: preventing or detecting double spending needs remembered redemption state or a trusted counter.
- Trusted hardware: could hold monotonic state on the client, but is impractical as a default for Codex or generic applications.

## Performance techniques

Each technique is a hypothesis until `wye-bench` measures it ([method](benchmarks.md#method)). Each verdict gets one line; the full runs are in git history.

### Profiles

- Plain path: almost all system calls (`writev`, `recvfrom`).
- TLS path: h2's per-connection mutex dominated at first, until streams were [spread over 64 connections](#adopted).
- Paced load, TLS (2026-10-24, `sample`, 2,000 streams): most busy samples are `writev` to clients, one write per event, which token pace makes inherent. Next come `recvfrom` from the upstream and waits on h2's per-connection lock (`poll_data`, `is_end_stream`). Wye's own code is a small share.
- Memory per stream (2026-10-25, `heap` and `malloc_history`, 2,000 paced TLS streams): most of a stream's heap is the fixed read and write buffers of hyper's HTTP/1.1 client connection. Next come its dispatcher, the Tokio task, request headers, and the timer and service closure. hyper 1.x exposes only a cap on those buffers (`max_buf_size`, set to 32 KiB), so shrinking them needs a hyper change.

### Adopted

- **HTTP/2 to the provider**: negotiated by ALPN, verified against `api.anthropic.com`.
- **Spread streams over 64 connections**: on one connection, every stream waited on h2's lock. Spreading cut TLS CPU per MB and unary added latency, and raised throughput, for more memory after load.
- **Uncompressed responses from the upstream** (`accept-encoding: identity`, 2026-10-17): in the first real session, every stream was recorded `usage_status: unknown`. Claude Code asks for `gzip, deflate, br, zstd`, Anthropic answers with Brotli, and the mock never compresses. 353 real responses were rebuilt as streams and compressed with a flush per event, at 8, 16, and 32 B deltas. Identity is 35.9, 21.5, and 14.3 KB per response (151, 173, and 211 B per event). gzip -6 compresses 4.0, 3.5, and 3.1×; Brotli q4 5.7, 4.5, and 3.6× (q11, 0.1× more); zstd -3 5.8, 4.6, and 3.7×. So identity adds 10-30 KB per response, ~28 kbit/s while streaming, or 0.12 ms per event on a 10 Mbit/s link against a 20 ms token gap. Decompressing a copy was rejected. Its CPU per event is on the order of Wye's whole relay overhead, it needs a decoder window per stream whose size an attacker sets, and it allocates per event. The case for `identity` is in [architecture.md](architecture.md#forwarding-contract).
- **OpenAI usage scanners: whole field name per line, searchers built once per stream** (2026-10-26, release micro-benchmark, 200,000 token-sized events, best of 7): both scanners got faster. The gate measures Responses through the [`openai_` variant](benchmarks.md#variants).
- **JSON usage scanner on unary responses** (2026-10-26, when the mock's unary replies became `application/json`, as real ones are): one allocation and a few KB per response, with CPU per request within noise.
- **Maximum HTTP/2 connection window, 256 KiB per stream** (bug fix, 2026-10-24): with hyper's defaults (5 MiB connection, 2 MiB stream), 200 stalled clients made hundreds of other streams fail; now none fail. A stalled stream holds about twice its window, down from megabytes with the defaults and with 1 MiB (the first fix). Bulk CPU per MB is slightly higher than at 1 MiB, and token streams are unaffected.
- **Client write-stall timeout**: a connection whose writes make no progress for 60 s (`CLIENT_WRITE_TIMEOUT`) is closed, which ends a stalled stream. It costs nothing while writes never block, because the timer is allocated at the first blocked write.
- **Per-connection token cache**: CPU per authenticated request falls to that of an unauthenticated one ([`auth_`](benchmarks.md#variants): 42.5 against 42 µs on the reference host), for one cached token per connection.
- **Shared cached identity (`Arc`) and borrowed log line**: allocations per authenticated request fall to those of an unauthenticated one (20.5 against 20.6 on the reference host).
- **32 KiB client-connection buffer cap** (approved tradeoff): a stream's buffers shrink back after a large request (53 KB of heap per idle TLS stream after 512 KB, on the reference host), for slightly more CPU on plain uploads. 16 KiB cost far more upload CPU.
- **Client socket send buffer fixed at 128 KiB** (2026-10-29): with autotuning, a non-reading client's kernel send buffer grew to 4 MiB, outside Wye's bounds, until the stalled-client test exhausted a 7 GB macOS CI runner's 96 MB network pool. Now 256 stalled clients take 32 MB (64 MB on Linux, which doubles the value set). A/B: bulk CPU per MB within noise, other overhead unchanged.
- **Boxed request-body state**: holding 88 bytes inline added 2.8 KB per idle plain stream, because hyper stores 32 requests per connection inline.
- **SIMD `memchr` usage scanning**: a byte loop raised CPU per MB past the gate's tolerance; `memchr` stays within it.
- **Forced inlining of the prompt lexer**: a measurably faster scanner.
- **Fast cancellation as a metric**: gated. On the reference host the upstream is released 53-64 µs p50 after a client disconnects ([baseline](benchmarks.md#current-harness-and-baseline)).

### Rejected or not adopted

- **256 lanes instead of 64**: rejected (2026-10-24, two alternating 20 s paced runs). Both runs had more CPU per event, and idle memory was higher. More connections add more overhead than the contention they remove.
- **Adaptive write coalescing, lazy idle deadline, SWAR string-end search** (against a byte loop): rejected, no gain.
- **mimalloc**: rejected for more idle memory, RSS, and CPU per MB.
- **Failover: copy kept bodies into one buffer per request**: rejected (2026-10-26, `failover_` variant, two runs). It made fewer allocations per agent upload, but cost more CPU per MB on both upload shapes, more heap per agent upload, and one more allocation per unary request. The kept chunks stay ([their overhead](benchmarks.md#variants)).
- **SIMD stage-1 prompt scanner** (cache diagnostics): not adopted. The scalar scanner is already close to a naive lexer on Claude Code-shaped bodies. A full SIMD scanner, extrapolated from a prototype, would still miss the 10% overhead target, and would bring the first `unsafe` code to the request path. Cache diagnostics are sampled per session instead.
- **Fat LTO** (`lto = "fat"`, 2026-11-12, two A/B runs): not adopted; its build time needs approval. The x86_64 macOS binary is 30% smaller (10.2 to 7.1 MB; the stripped x86_64 Linux one would be about 6.8 MB), and the median CPU metric is 4.4 and 5.8% lower. But in one run, TLS paced events were 18% slower at p50 and p99, and mixed-load events 45% slower at p99; the other run showed no penalty. A release rebuild takes 66 s after a change to `crates/wye` and 78 s after one to `gateway-core` (7 and 19 s with the release profile). The gate pays that four times per commit, about 4 minutes more.
- **Fat LTO, one codegen unit**: not adopted. CPU per MB was lower, but event p99 was worse in both A/B runs, and the build much longer. Remeasured 2026-11-12, it gave the smallest binary (6.3 MB, 38% smaller) and rebuilds of 60 and 88 s. Its one A/B run fell in a period of CPU throttling, so only its CPU change, a median 6.2% lower, is usable.
- **One codegen unit** (`codegen-units = 1`, 2026-11-12, two A/B runs): candidate; its build time needs approval. The binary is 25% smaller (10.2 to 7.6 MB; about 7.3 MB stripped on x86_64 Linux), and the median CPU metric is 1.6 and 2.5% lower, below the gate's sensitivity. Event latency was unchanged in one run; in the other, TLS paced events were 14% slower at p50 and 7% at p99. A release rebuild takes 19 s after a change to `crates/wye` and 49 s after one to `gateway-core`, 1-2 minutes more per gate. A first run during CPU throttling was discarded.
- **Thin LTO**: not adopted (2026-10-30, two A/B runs); its tradeoff needs approval. CPU was a few percent lower on nearly every metric, below the gate's sensitivity, with no event p99 penalty. But cache-diagnostics upload CPU per MB was higher in both runs, and a release rebuild after a `gateway-core` change was slower, a cost paid several times per gate run. Remeasured 2026-11-12 in two more runs, with a third discarded for CPU throttling: no smaller binary (0.4%), the median CPU metric 2.1 and 2.5% lower, cache-diagnostics upload CPU unchanged, no event latency penalty, and rebuilds of 17 and 26 s.
- **Transparent stream repair**: rejected, because it changes semantics and billing. Claude Code retries.

### Other verdicts

- **One h2 lock per frame**: candidate. The A/B was inconclusive, with one run better and one worse.
- **Fewer runtime threads**: a deployment knob (`TOKIO_WORKER_THREADS`), not a default. Fewer threads cut CPU per MB and per paced event, but unary latency under load rises (2026-10-25, TLS, single runs at 16, 4, and 2 workers).
- **Pre-warmed connections**: low value. The first 32 requests on a new process add 2.3 ms p50 on the reference host ([benchmarks](benchmarks.md#current-harness-and-baseline)), mostly first execution of the TLS and h2 code. After one warm-up request they add less (concurrent handshakes), and a single cold connection adds nothing measurable.
- **kTLS + splice; thread-per-core runtime**: research only.
