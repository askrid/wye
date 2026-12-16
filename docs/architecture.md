# Architecture

Each replica is one process. It passes each client's [native API](glossary.md#requests-and-where-they-go) through to a provider that serves it (the Anthropic Messages API for Claude Code and Anthropic SDK clients, the OpenAI Responses and Chat Completions APIs for Codex and OpenAI SDK clients). Wye never translates between provider APIs ([product.md](product.md#non-goals)).

## System view

```text
                         Git repository
                           wye.toml
                              │
                   CI checks + GitOps rollout
                              │
            deploy same config version to replicas
                              │
App / Claude Code / Codex ──> ingress / Kubernetes Service
                              │
                    ┌─────────┴─────────┐
                    ▼                   ▼
              Wye replica A       Wye replica B
                    │                   │
            authenticate        authenticate
            request policy      request policy
            select / forward    select / forward
            stream / cancel     stream / cancel
                    └─────────┬─────────┘
                              ▼
                        LLM providers

              Each Wye replica ──OTLP──> OpenTelemetry backend
```

Replicas never communicate at request time. A new request may land on any ready replica. A stream stays on its replica until it ends.

Immutable configuration, connection pools, and in-flight request state fit a stateless gateway. Persistent conversations, global quotas, and cumulative spend accounting do not.

The infrastructure provides service discovery, TLS and ingress, scheduling, replica count, rollout, secret delivery, and any aggregate rate limiting. Wye provides its listener, graceful shutdown, and health endpoints ([operations.md](operations.md)).

## Request path

1. Validate endpoint, framing, and request size.
2. Verify the signed [gateway token](glossary.md#access) against its issuer's keys in config. Without `[auth]`, refuse a request a web page may have sent ([policy.md](policy.md#a-gateway-without-auth)).
3. Enforce static model permissions, output-token ceilings, and (planned) the cost ceiling ([policy.md](policy.md)).
4. Resolve a model alias. Select the route that serves this endpoint natively, and among its [upstreams](glossary.md#requests-and-where-they-go) the one [cache affinity](#cache-affinity) picks. Standbys serve only on failover.
5. Apply allowlisted rewrites (the [served model](glossary.md#models), the provider's model id, [size-aware model routing](glossary.md#planned)).
6. Forward upstream, unchanged beyond the allowlist.
7. Stream incrementally with downstream backpressure. Preserve tool calls and event semantics.
8. Propagate cancellation, apply [failover](glossary.md#requests-and-where-they-go), and release request resources.
9. Extract reported usage, or mark it unknown. Export telemetry asynchronously.

The cost ceiling ([M2](roadmap.md#m2-cost-policy-for-claude)) and size-aware model routing ([M2c](roadmap.md#m2c-fewer-expensive-tokens)) are planned. The rest is built for all three APIs.

## Runtime stack

| Concern | Technology |
|---|---|
| Async execution | Tokio |
| HTTP | Hyper 1.x, `hyper-util`, `http-body-util` |
| TLS | Rustls upstream (`ring` provider, without post-quantum key exchange), built-in web PKI roots plus an upstream's `ca_file`; the deployment terminates inbound TLS |
| Tokens | `ring` Ed25519, ECDSA P-256, and RSA verification, `base64` |
| Hashing | `xxhash-rust` xxh3 (prompt hashes), `ring` HMAC-SHA256 (their exported tags) and SHA-256 (session trace ids) |
| Config / JSON | Serde, `toml`, `serde_json`; hand-written streaming scanners for request bodies and SSE (`memchr`) |
| Buffers | `bytes` and streaming bodies |
| Instrumentation | Usage records in the usage log and as OTLP logs, metrics, and spans |

rustls deprecates its `ring` provider from 0.23.48. A move to `aws-lc-rs` waits for its own benchmark.

The OTLP exporter is hand-written, OTLP/HTTP JSON on the existing hyper client, instead of the OpenTelemetry Rust SDK and its gRPC stack.

Direct Hyper gives explicit control over request and response bodies. Reconsider Axum if endpoints and middleware grow enough to justify it.

## Public API

Wye implements these endpoints:

- `POST /v1/messages`, `POST /v1/messages/count_tokens`: Anthropic Messages, passed through natively for Claude Code and Anthropic SDK clients when an upstream serves the Claude route (provider `anthropic`, `claude-platform-aws`, or `bedrock`).
- `POST /v1/responses`: OpenAI Responses, passed through natively for Codex and OpenAI SDK clients when an upstream serves the OpenAI route (provider `openai`; [Codex integration](#codex-integration)). Records carry its usage and cost ([usage extraction](#usage-extraction)).
- `POST /v1/chat/completions`: OpenAI Chat Completions, passed through natively for OpenAI SDK clients and OpenAI-compatible agents, on the same OpenAI route.
- `GET /healthz`, `GET /readyz`: operational probes. `HEAD /api/hello`: Claude Code's warm-up probe.
- `GET /v1/models`: with `[discovery]`, the [catalog](glossary.md#models) narrowed to the caller's model permissions. It is authenticated when `[auth]` is set, returns one page (`has_more: false`), contacts no upstream, and writes no usage record. Claude Code queries it only with `CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1`, with a 3-second timeout, and keeps ids containing `claude` or `anthropic`. Codex's catalog request (`GET /v1/models?client_version=...`, its own format) gets `404`, so Codex uses its bundled catalog.

Every other path gets `404 not_found_error`. So does an API whose route is not configured, with a message naming the config section that would serve it.

An `ANTHROPIC_BASE_URL` or `OPENAI_BASE_URL` override works only when the client respects it and uses an implemented endpoint. Base-URL compatibility is not compatibility with proprietary SDK extensions.

### Claude Code gateway contract

Claude Code documents what a gateway must do ([gateway compatibility guide](https://code.claude.com/docs/en/llm-gateway-protocol)). Acceptance tests encode these rules:

- Match on path, not full URL. Inference posts to `/v1/messages?beta=true`; forward the query string.
- Forward all `anthropic-*` request headers and all body fields unchanged, as open lists. Never allowlist `anthropic-beta` values. Capabilities pair a beta header with a body field, and stripping one half produces `400`s on the next Claude Code release.
- Forward `retry-after`, `x-should-retry`, and `anthropic-ratelimit-unified-*` response headers, and forward upstream error bodies unmodified. Claude Code's retry and capability-recovery logic matches upstream error wording.
- Relay every SSE event, including `ping`. Claude Code aborts an idle stream, and treats a stream that ends before `message_delta`/`message_stop` as dropped.
- Forward the `system` array unchanged. Its first block is an attribution block the Anthropic API strips by position.
- Consume, never require, `x-claude-code-session-id`, `x-claude-code-agent-id`, `x-claude-code-parent-agent-id`, and the gateway hint headers (`x-claude-code-request-class`, `-agent-type`, `-compaction`, `-context-compacted`, `-prompt-id`, `-prev-tool-durations`). Wye uses them for attribution in usage records, [agent-native visibility](research.md#agent-native-directions), and, later, [agent-aware routing](research.md#1-agent-aware-routing). A custom base URL receives hint headers only when developers set `CLAUDE_CODE_GATEWAY_HINT_HEADERS=1`, as `wye claude` does. Values are client-supplied. Bound and validate them before they become record fields, and never let them authorize anything.
- Answer the best-effort `HEAD /api/hello` warm-up probe with an empty `200` before authentication. It carries no data and reaches no upstream.
- `/v1/messages/count_tokens` is unbilled. It requires authentication and model permission, but skips the output-token ceiling (and, once built, the cost ceiling).
- Gateway-generated errors use Anthropic's error JSON shape and status codes, so Claude Code's retry and recovery logic reads them as it reads upstream errors. Wye's own `529 overloaded_error` comes from the concurrency or held-bytes limit, always before any upstream contact. It carries `retry-after: 1` and `x-should-retry: true`. `retry-after` must be whole seconds, at most 60, or Claude Code stops retrying.
- Gateway sessions are not eligible for Claude Code's HIPAA configuration. Regulated teams must know this before adopting Wye.
- Claude Code sends background requests to a second, smaller model unless one is pinned. Model permissions must cover that model, or those requests fail.
- Interactive and background sessions open with a one-token probe (`max_tokens: 1`, no tools, not streamed). With a claude.ai login behind a custom base URL, Anthropic answers it with `429 rate_limit_error`, with or without Wye in the path (checked 2026-10-30). Claude Code carries on, so one 429 per session start in the usage log is expected.

The guide changes with the client. Re-run the contract tests against each targeted Claude Code release.

### Codex integration

This is what Codex sends a custom provider, from its source (openai/codex at `970111f`, read 2026-10-26) and its gateway guide (learn.chatgpt.com, "Gateway compatibility").

- A custom `[model_providers.<id>]` with `wire_api = "responses"` gets `POST {base_url}/responses` over HTTP with SSE. Its `supports_websockets` defaults to false, so it uses no WebSocket transport. The built-in `openai` provider, also reached through `openai_base_url`, tries WebSockets first and falls back to HTTP. That is why `wye codex` defines its own provider.
- The bearer token comes from the environment variable the provider's `env_key` names, sent as `Authorization: Bearer`. With `[auth]` it is a gateway token, which Wye verifies and replaces with the provider key. With passthrough it is the caller's own `OPENAI_API_KEY`, which `wye codex` sets there. A ChatGPT sign-in cannot pass through, because it talks to ChatGPT's backend, not to OpenAI's API at a base URL. Codex compresses request bodies with zstd only with a ChatGPT login on the built-in provider, never for an API-key custom provider, so Wye reads plain JSON. Codex serializes `model` first ("gateways may inspect request bodies incrementally"), so [the hold](glossary.md#requests-and-where-they-go) usually reads one chunk.
- Wye maps Codex's attribution headers onto the fields Claude Code's headers fill (implemented).
  - `session-id` → `session_id` (and cache affinity, and the session trace).
  - `thread-id` → `agent_id` and `x-codex-parent-thread-id` → `parent_agent_id` (a thread is one agent's conversation).
  - `x-openai-subagent` → `agent_type`, and [`request_class`](glossary.md#usage-and-cost) (`collab_spawn` → `subagent`, `compact` → `compaction`, `review` and `memory_consolidation` → `auxiliary`, unknown → `other`). Codex omits the header only on the main thread. So a request without it is `main` when its `originator` names Codex (`codex_cli_rs`, ...), and unclassified from other clients.
  - `x-codex-turn-metadata` (JSON, with the request kind) is not read. The request path reads only headers.
- Over HTTP, Codex replays the whole input each turn and sends no `previous_response_id`, which is WebSocket-only. So no upstream-held state pins a request yet.
- Retries: `request_max_retries` (default 4) on 5xx and transport errors, never on `429`; `stream_max_retries` (5) for interrupted streams. So Wye's overload answer on Responses is `503` with `retry-after`, which Codex and the OpenAI SDKs retry.

Gateway-generated errors on `/v1/responses` use OpenAI's shape `{"error": {"message", "type", "param", "code"}}`. `type` is `invalid_request_error` or `server_error`, and `code` names Wye's reason (`permission_error`, `authentication_error`, `overloaded_error`, ...).

## Forwarding contract

### Bodies

Preserve request JSON, unknown fields, tool definitions, and provider-native options. The body streams upstream and is never re-serialized.

`server.max_request_body_bytes` (default 32 MiB, Anthropic's limit) counts the bytes the client sent. A declared length past it gets `413` at once. A body without one gets `413` when it passes the limit mid-upload. [Model permissions or output-token ceilings](policy.md#model-permissions), aliases, and a provider with its own model ids all need the model. With any of them, Wye holds only the start of the body, until it has read the top-level `model`. The hold stays within the held-bytes bound, twice `max_request_body_bytes` ([local resource bounds](policy.md#local-resource-bounds)).

Never buffer the generated response. Relay SSE bytes without parsing or rebuilding events. HTTP chunks are not SSE event boundaries. Preserve non-streaming JSON and upstream error bodies.

### Request rewrites

Wye rewrites only an explicit allowlist of request fields. Everything else passes through byte for byte, and a rewrite splices the new value in place. The list gives each field, when it is rewritten, and how.

- **`model`**, for a [model alias](#model-aliases-and-upgrade-checks) (implemented), a Claude provider's model id (Bedrock, implemented), or size-aware model routing (planned, [roadmap](roadmap.md#m2c-fewer-expensive-tokens)): replace an alias with the model config maps it to, with the model a rule picks for the request class, or with the selected provider's id for the same model (`anthropic.claude-opus-5-5` on Bedrock). Never a different model family.
- **`model` → URL, `anthropic_version`**, for Vertex AI (planned): Vertex names the model in the URL and needs `"anthropic_version": "vertex-2023-10-16"` in the body. The top-level `model` member is cut and the version member spliced in. Every other byte is unchanged.
- **`max_tokens` / `max_completion_tokens` / `max_output_tokens`**, in hard cost mode (planned): insert the output bound used in the [cost ceiling](research.md#6-provable-cost-bound) when the field is absent. Lower a caller's value only when the route explicitly accepts truncation; otherwise refuse. Never raise a caller's value. On Messages, never lower it below `thinking.budget_tokens`; refuse instead.
- **`stream_options.include_usage`**, for streaming Chat Completions with usage accounting (planned, an [open decision](#open-design-decisions)): OpenAI streams no usage without it ([usage extraction](#usage-extraction)). Clients that want usage set it themselves.

Each rewrite is set in config (aliases for every route, model ids by the upstream's provider), covered by tests, and reported by `wye explain`. Adding a field to this list is a design change.

### Headers and destination

- Strip hop-by-hop headers, including those named by `Connection`. Forward only appropriate end-to-end headers.
- Replace caller authorization (`Authorization` or `x-api-key`) with the configured [provider key](glossary.md#requests-and-where-they-go), except in explicit loopback [caller-credential passthrough](policy.md#caller-credential-passthrough).
- With the provider key, drop the caller's `OpenAI-Organization` and `OpenAI-Project`, which would choose what the provider key bills. Also drop the response's `anthropic-organization-id`, `openai-organization`, and `openai-project`, which name the operator's account to the token holder. In passthrough the account is the caller's, and these headers stay.
- Replace `accept-encoding` with `identity`. Claude Code asks for Brotli and Anthropic complies, which would hide usage from the [observer](#usage-extraction). An uncompressed response adds only bytes, while decompressing a copy adds CPU per event ([measured](research.md#performance-techniques)).
- The caller never selects the upstream destination, so Wye is no open proxy and has no SSRF surface. Preserve the configured base-path prefix.

### Backpressure and cancellation

Polling the downstream body applies backpressure. There are no unbounded queues or detached readers. A client disconnect releases or cancels upstream work, verified by integration tests. Tokens already generated may still be billed.

### Errors

Before downstream headers are sent, a local failure produces Wye's own error answer in the client-facing API's error shape. Its record names a refusal (`refused`), an upstream that gave no usable response (`upstream_error`), or Wye's own fault (`gateway_error`) ([outcomes](operations.md#usage-records-and-telemetry)). An `upstream_error` records its [kind](operations.md#request-and-outcome), which is a failed connect, the response header timeout, or a connection that failed after connecting. Upstream error bodies pass through unmodified. The request body can raise a refusal after forwarding began, through a late output-token field, a repeated `model`, or the size limit. That refusal aborts the upstream request and gets its own status, from an HTTP/1.1 or HTTP/2 upstream alike (`upstream/refusal.rs`).

After headers are sent, an upstream failure ends the stream (`truncated`, with the same kinds plus `idle_timeout`). It cannot become a new JSON error response. `upstream/error.rs` reads the kind from the failure's error chain, and only when a request fails.

### Timeouts

Wye has four timeouts on the upstream and client sides, and two on a held body. It has no total request timeout, which would kill valid generations.

- Connect: short, covering the TCP connect and the TLS handshake together. A peer that stalls the handshake fails as a refused connection, so failover applies.
- Response headers: several minutes, because a non-streaming generation sends no headers until it completes. Claude Code falls back to non-streaming requests after a stream failure.
- Streaming inactivity: longer than the provider's `ping` interval.
- Client write: a connection whose response writes make no progress for 60 s (`CLIENT_WRITE_TIMEOUT`) is closed, which cancels its upstream request. A client that stops reading leaves its response unpolled, so the inactivity timer never runs.
- Held body: while Wye reads `model`, 60 s without a byte, or 5 minutes in all, gets `408` (`HOLD_IDLE_TIMEOUT`, `HOLD_TIMEOUT`).

Shutdown is in [operations.md](operations.md#health-and-shutdown).

### Usage extraction

A bounded, read-only observer reads the same bytes Wye relays. It never delays, buffers, or changes them. An oversized or malformed event marks usage `unknown` instead of failing the stream. `UsageScanner`, an enum, picks the scanner per API. Each scanner's limits are documented on its constants and under [Fixed limits](#fixed-limits).

A body wrapper emits one record when the body is dropped, so every outcome is recorded. A request the client leaves before its response headers is recorded as cancelled, with nginx's status `499`. A body also counts as completed once its declared length is delivered. The client connection stops polling then, and an HTTP/2 upstream may send its end-of-stream frame after the data.

- **Messages streams** always carry usage (`message_start`, `message_delta`), so no rewrite is needed. Tool names come from `content_block_start`.
- **Responses streams** carry usage only in the terminal event, whose data line holds the whole response, often megabytes. Wye lexes it with constant memory, so a lookalike `"usage"` in generated text is never read. `response.output_item.added` names tool calls, and hosted tools billed per call mark the cost partial. A stream cut before the terminal event is `unknown`. There is no `partial`, because OpenAI sends no interim counts.
- **Chat Completions streams** carry usage only in a final chunk the client asks for with `stream_options.include_usage`. Wye does not add the field, so a stream without it records `unknown`. Adding it is an open [rewrite](#request-rewrites) decision, since the extra chunk with empty `choices` trips some clients. `prompt_tokens` include cached tokens and are split like Responses' `input_tokens`.
- **Non-streaming JSON** (all three APIs) carries `model` and `usage` as top-level members after the generated content. A constant-memory lexer keeps those and counts tool calls among `content` blocks or `output` items. Chat's tool calls sit in `choices` and are not counted. A body cut off before `usage` is `unknown`.
- Error responses, `count_tokens` (which generates nothing), and responses that are neither SSE nor JSON carry no usage (`none`).

## Upstream selection and failover

Upstreams are one list, `[[upstreams]]`. Each serves the route its `provider` speaks. `anthropic`, `claude-platform-aws`, and `bedrock` serve the Claude route, and `openai` serves the OpenAI route. A route's upstreams all serve the same models. Wye picks deterministically, the same way on every replica, by [cache affinity](#cache-affinity) among the route's upstreams that are not `standby`, weighted by configured shares. Standbys take requests only on [failover](#failover), in config order. Excluding an upstream by the request's model, or by a feature it is known not to support, is not built. No health state is shared or remembered between requests. Each upstream keeps its own connection lanes and provider key. `forward_caller_credential` works only on a route's only upstream.

### Cache affinity

Provider prompt caches are per account, and sometimes per region. Cached input is priced at a large discount. Upstream selection that spreads one session across accounts or providers forfeits that discount.

When a route has several upstreams that are not standby, Wye chooses among them by weighted rendezvous hashing (`gateway-core/src/route.rs`). The key is the client's session id (Claude Code's or Codex's), else the token subject, else nothing. Without `[auth]` a request has no subject, so every request without a session id picks the same upstream.

Each upstream scores `weight / -ln(u)`, with `u` from an xxh3 hash of the key seeded by the upstream's id. The highest score wins, so a key lands on an upstream with probability proportional to its weight. The same session reaches the same upstream from any replica, with no shared state. It moves only when its upstream leaves the route or the weights change. Adding an upstream moves only the keys it now wins, and reordering the config moves nothing. A test pins the choice for fixed keys, because a change of hash or scoring would move every session during a rolling update.

Hashing a stable request prefix for SDK callers without a session id is not implemented, because it would need the body before choosing. Its cost benefit is a hypothesis to measure ([research.md](research.md#questions-to-test)).

Pure [cache affinity](glossary.md#requests-and-where-they-go) can overload one upstream when a few keys dominate traffic, a capacity loss that recent serving research reports ([related work](research.md#related-work)). The load bound must stay stateless. Wye implements a static share per upstream in config (`weight`). It spreads sessions, not tokens, so one heavy session still stays on one upstream. A placement plan fitted offline from telemetry and committed to config is open. Every replica would still compute the same choice.

### Upstream-held state

Some requests reference state stored by a specific provider account (Responses `previous_response_id` with `store=true`, stored conversations, uploaded file IDs, and provider cache entries). Wye stores none of it, but [upstream selection](glossary.md#requests-and-where-they-go) must respect it.

- A request that references upstream-held state is pinned to the upstream that can resolve it, or refused with an explicit error. It is never sent to another upstream.
- Determine that upstream statelessly, from the route configuration (a route with a single eligible upstream) or the gateway token. If neither identifies it, refuse.

A route with one upstream resolves every stored response. With several OpenAI upstreams, [cache affinity](#cache-affinity) already sends every request of a session to the same upstream (without a session id, every request of a token subject). So a `previous_response_id` reaches the upstream that stored the response, as long as the route's upstreams and weights do not change. After a change, a moved session's next reference fails with OpenAI's own `404`, not a misrouted success. Response ids do not name their upstream, so Wye cannot refuse such a request itself.

### Failover

Wye does not retry an ambiguous failure, or fail over after output. The request may already have incurred charges, and switching providers after output starts cannot preserve the response. Wye does not retry the same provider either. Clients retry on their own, guided by the `x-should-retry` and `retry-after` headers Wye forwards. Gateway retries would multiply attempts and risk duplicate billing.

The one exception is failover to the route's next upstream. Every route of two or more upstreams has it; a route of one cannot. It happens only after a [rejection](glossary.md#requests-and-where-they-go) that proves the request was not processed, and only before any response byte reached the client, so it cannot duplicate billing. A `429`, a `529`, a refused connection, a connection lost before the request body was delivered whole, or an HTTP/2 stream the upstream refused moves the request to the next upstream in its ranking. The ranking is the next-highest rendezvous score among the upstreams that are not standby, then the standbys in config order, so every replica fails a session over to the same second upstream. An incomplete request cannot have been processed. That covers a provider that rejects early and closes during the upload. A refused stream is a `GOAWAY` whose last stream id is below the request's, or a `RST_STREAM` with `REFUSED_STREAM`. It was not processed, however much of the body arrived (RFC 9113, section 8.7). A `GOAWAY` that covers the request, followed by the connection's end, or a stream reset with another code, may have been processed. A `5xx` after the provider may have accepted the request gets no failover, and no setting adds another reason. Do not claim exactly-once execution.

Resending needs the body, which hyper consumes. `wye/src/failover.rs` keeps each chunk it sends, as shared `Bytes`, not copies. It keeps up to `FAILOVER_MAX_BODY_BYTES` per request (8 MiB) and `MAX_TOTAL_KEPT_BYTES` across the process (256 MiB). That bound is separate from the held-bytes bound, so kept bodies never starve the hold that reads `model`.

A dropped attempt hands back its sent chunks, plus the unread rest of the client's body, through a oneshot channel. So a rejection that arrives mid-upload moves on too. The next upstream gets the sent bytes, then the rest as the client sends it. A body over either bound, or an attempt still holding its body 100 ms after the rejection (hyper still writing), is answered as it is. It is never refused and never partly resent.

Records, OTLP logs, and the `wye.failovers` metric name each rejected attempt's upstream and reason ([telemetry](operations.md#usage-records-and-telemetry)). Claude Code retries on its own, so failover improves latency and availability but is not needed for correctness. A failover costs that turn its prompt-cache discount at the new provider. Cache affinity brings the next turn back.

## Providers

Anthropic, Claude Platform on AWS, and Bedrock serve the Messages API. OpenAI serves `/v1/responses` and `/v1/chat/completions`. Vertex is planned (M4).

A closed `Provider` enum (`config::Provider`) selects how Wye authenticates (`x-api-key` or `Authorization: Bearer`), any header the provider requires (Claude Platform on AWS's workspace), and its model-id prefix (Bedrock's `anthropic.`). A closed `Api` enum (`gateway-core/src/api.rs`) holds what differs per native API (the output-token fields, the session header, the route that serves it). `wye/src/gateway/responses.rs` writes Wye's own answers in each API's error shape.

Passing provider-native options through does not mean Wye interprets or enforces them.

### Upstream connections

hyper-util's client pool keeps a single HTTP/2 connection per host and never opens another, so requests beyond the provider's concurrent-stream limit would queue inside it. `upstream/pool.rs` keeps 64 lanes, each a client with its own connection, connected lazily. Each request takes a slot on the least loaded lane, and its response body holds the slot until the stream ends. Sequential traffic reuses one connection, `k` concurrent requests use up to `k`, and beyond 64 the load stays even. The spreading is deliberate. `h2` guards all streams of one connection with one mutex, and packing streams onto a connection made that lock the dominant overhead of the TLS path.

A connection pooled while the host sleeps is likely dead when it wakes. The provider may have dropped it. macOS drops it too, at its fifth retransmission timeout once the host slept ten minutes or more (XNU's `TCP_SLEEP_TOO_LONG`), about 17 s after a request is written into it. The pool's idle timeout (90 s) does not see the sleep, because monotonic time stops during a suspend, and Tokio's clock and `Instant` read monotonic time (`CLOCK_UPTIME_RAW` on macOS, `CLOCK_MONOTONIC` on Linux). So `upstream/clock.rs` gives the pools a clock that counts sleeps. A task compares wall-clock time with monotonic time once a second. When the wall clock ran more than 2 s ahead, the host slept, and the pools' clock moves forward by the sleep plus the idle timeout. Every connection pooled before the sleep is then past the idle timeout, and the next request on its lane opens a new one. Requests in flight on an old connection finish or fail as they would. A request reads this clock where the pool read `Instant::now()` before, at the cost of one relaxed atomic load. For up to a second after a wake, until the next check, a request may still go out on an old connection. With this clock, the pool also closes connections idle past the timeout, checking every 90 s, instead of dropping them at the next request.

Streams on a lane share its HTTP/2 connection window. With hyper's default (5 MiB, 2 MiB per stream), three clients that stopped reading filled it and stalled every other stream on the lane. So the connection window is the protocol maximum, and buffering is bounded per stream instead, by a 256 KiB window ([memory per stalled stream](benchmarks.md#current-harness-and-baseline)). A stalled client holds only its own stream, and only until the client write timeout (60 s).

On the client side, each connection's kernel send buffer is fixed at 128 KiB (`server.rs`) instead of autotuning to as much as 4 MiB. Linux doubles the value, so it is 256 KiB there. The worst case, every in-flight request stalled at once, is `max_concurrent_requests` × (a stalled stream's memory plus this buffer).

### Claude across providers

Claude Platform on AWS and Bedrock with API keys are implemented. Vertex and SigV4 are planned. [Upstream selection and failover](#upstream-selection-and-failover) work the same across providers.

Four providers sell the same Claude models. All four speak the Anthropic Messages API, with small, known differences. So Wye can serve one Claude Code fleet from several of them, choosing per request and failing over.

Each provider's endpoint, request, stream, auth, and model id:

- **Anthropic**: `api.anthropic.com/v1/messages`. Messages over SSE. Auth: `x-api-key`. Model id: `claude-opus-5-5`.
- **Claude Platform on AWS** (Anthropic-operated): `aws-external-anthropic.{region}.api.aws/v1/messages`. Messages, same-day parity, over SSE. Auth: SigV4 (`aws-external-anthropic`) or short-term API key; workspace id required. Model id: `claude-opus-5-5`.
- **Amazon Bedrock**, Messages endpoint (Opus 4.7 and later): `bedrock-mantle.{region}.api.aws/anthropic/v1/messages`. Messages over SSE. Auth: SigV4 (`bedrock-mantle`) or a Bedrock API key in `x-api-key`. Model id: `anthropic.claude-opus-5-5`.
- **Google Vertex AI**: `aiplatform.googleapis.com/v1/projects/{p}/locations/{loc}/publishers/anthropic/models/{model}:streamRawPredict`. Messages without `model`, with `anthropic_version`; SSE (to verify). Auth: OAuth access token (`Authorization: Bearer`). Model id: `claude-opus-5-5`.

Sources: Anthropic's platform pages for Bedrock, Vertex, and Claude Platform on AWS (read 2026-10-22). The legacy Bedrock `InvokeModel` path streams AWS event-stream frames, not SSE. It would need re-framing per event, so it is excluded. Partner platforms lack some first-party features (Files API, URL sources, some server tools, `fallbacks`). A request that uses one fails at that provider with the provider's own error, and Wye does not hide the difference.

Claude Platform on AWS (implemented, API keys only) uses `provider = "claude-platform-aws"`, with `base_url = "https://aws-external-anthropic.{region}.api.aws"` and the required `workspace_id`. Wye sends the provider key as `Authorization: Bearer`, and `anthropic-workspace-id`, on every request. Requests, responses, and model ids are the first-party API's, so nothing else changes (platform.claude.com, "Claude Platform on AWS", read 2026-10-26). Its short-term API keys last at most 12 hours, and Wye reads provider keys at startup. So a deployment on them restarts, or rolls, within that window until a key refresher lands. SigV4 (service `aws-external-anthropic`) is an [open decision](#open-design-decisions).

Amazon Bedrock (implemented with API keys, [not yet checked against the live service](roadmap.md#status)) uses `provider = "bedrock"` with `base_url = "https://bedrock-mantle.{region}.api.aws/anthropic"`.

- Wye sends the Bedrock API key as `x-api-key`, as Anthropic's page says for the standard SDK. AWS's page shows `Authorization: Bearer`. [One live request](research.md#verification-needed) will settle it.
- Model ids carry an `anthropic.` prefix. On a route with a Bedrock upstream, Wye holds each request until its `model` and gives each attempt its upstream's id. `claude-opus-5-5` becomes `anthropic.claude-opus-5-5` for Bedrock and stays as sent for the others, with `content-length` adjusted. Routes without a Bedrock upstream are unchanged.
- Records, OTLP, and pricing see the model the provider reports. The live check will show whether Bedrock reports its `anthropic.` id there, which a price entry would then need to name.
- A failover resend gets the next upstream's id, in the bytes already sent or in the unread rest. A value split between the two, by a rejection in the middle of the first chunk, is answered as it is.

Records, OTLP, and `wye report` split usage and cost (implemented) by the upstream's `id`, which names the account and defaults to the provider's name. Config maps the id to its provider. Partner and regional prices differ, so price table entries can be scoped to upstreams ([policy.md](policy.md#price-table)).

## Model aliases and upgrade checks

### Aliases

A client sends an alias, and config decides the model.

```toml
[[aliases]]
name = "claude-coding"
model = "claude-opus-5-5"
# Canary: tokens whose subject matches get another model first.
when = [{ subjects = ["team-canary-*"], model = "claude-sonnet-5-5" }]
```

- Resolution reads the top-level `model` through the existing [policy scanner](policy.md#model-permissions) hold, and splices the served model's name in place of the alias. Claude Code and the SDKs send `model` first. Configuring `[[aliases]]` makes the hold apply to every request. The held chunks are sliced around the value, so only the new name is allocated, every other byte is unchanged, and `content-length` is adjusted by the difference. Names that are not aliases pass through untouched, so aliases are opt-in per request.
- Canary: `when` rules match the token's subject, exactly or by a prefix ending in `*`, as in model permissions. The first match wins, and callers without a token get the alias's `model`. Resolution is one step. An alias names a model, never another alias.
- Model permissions apply to the served model, and the price table to the model the provider reports, which is the served one. `GET /v1/models` lists aliases after the catalog's models, each one when the model it resolves to for that caller is permitted. Claude Code's model picker keeps only ids containing `claude` or `anthropic`, so aliases meant for it are named accordingly (`claude-coding`).
- Visibility: records carry `requested_model` ([operations.md](operations.md#usage-records-and-telemetry)). `wye explain` prints the resolution, and a policy test can pin the served model, so a rollout is reviewed like any policy change.
- Overhead: with aliases alone, the rest of the body is not lexed, unlike with model permissions ([their cost](benchmarks.md#variants)).
- Mapping one name to several providers of a model is [a route](#upstream-selection-and-failover), not a second alias mechanism.

### Upgrade checks

Moving an alias, or a client, to a new model fails in production when the new model rejects what the old one accepted. Wye ships a rule table of each model's breaking request changes. Every rule cites the provider's migration notes and has its own test. `gateway-core/src/upgrade.rs` holds the models each rule applies to (dated ids included), the caveats, and the source section. The table gives each rule and the field it reads.

| Rule | Field |
|---|---|
| `thinking_disabled` | `thinking.type` `disabled` |
| `budget_tokens` | `thinking.type` `enabled`, a manual budget |
| `forced_tool_choice` | `tool_choice.type` `any` or `tool` |
| `computer_tool` | `tools[].type` `computer_20250124` or `computer_20251124` |
| `prefill` | the last `messages[]` entry is an assistant turn |
| `sampling` | `temperature`, `top_p`, or `top_k` |
| `system_role` | a `messages[]` entry with role `system` |

Source: Anthropic's model migration guide, its per-model sections (the [Opus 5.5 guide](https://platform.claude.com/docs/en/models/opus-5-5/migration-guide) read 2026-10-26, the models per rule re-read 2026-10-30). Only rejections the body shows are rules. The effort level, the platform, and a parameter left at its default can make a listed model accept the request. The deprecated `output_format` is rejected without a beta header on every model, so it is not an upgrade rule.

- Scan: for sampled requests, a constant-memory structure scanner on the forwarded body reads only the fields the rules name (keys at the first three levels; `thinking.type`, `tool_choice.type`, `tools[].type`, `messages[].role`). It records which rules each target breaks. Sampling is by Claude Code session id, or by the token's subject for SDK callers without one, the same on every replica.
- Records: `upgrade_issues` in the usage record (`{"claude-opus-5-5": ["budget_tokens", "prefill"]}`; `{}` for a checked request no target rejects), and the `wye.upgrade.issues` metric (one per target and rule). The [OpenTelemetry backend](glossary.md#usage-and-cost) then shows which clients would fail before the switch.
- Offline: `wye explain --config wye.toml --target-model claude-opus-5-5 request.json` prints each issue with the fix and its source. `--target-model` is repeatable; without it, the configured targets apply. `wye report` lists issues by target, rule, and client.
- Report only: the request is forwarded unchanged ([non-goal](product.md#non-goals)). The rule table is versioned with Wye.

## Cache diagnostics

Opt-in keyed hashes of a request's prompt sections (`[cache_diagnostics]`, `gateway-core/src/prompt.rs`) name which section changed before a [cache miss](glossary.md#usage-and-cost). Each record holds hashes of `tools` and `system` with their counts, the message count, up to four `cache_control` breakpoints, and the last eight message-prefix hashes (`prompt_hashes` in [records](operations.md#usage-records-and-telemetry)). The OpenTelemetry backend compares consecutive requests of a session in cache order (tools, system, messages), and the first mismatch names the cause. No Wye command reads the hashes yet; [cache-break forensics](research.md#what-the-request-scanner-could-also-find) is the planned reader.

- One hash per section, not one cumulative hash. Sections may arrive in any order, and cumulative hashing would need buffering.
- `cache_control` members and whitespace outside strings are excluded. Claude Code moves the marker every turn.
- xxh3 in process. Every exported hash is HMAC-SHA256 under a shared key, truncated to 64 bits, so hashes compare across replicas but cannot be matched against guessed prompts. The key is required.
- A constant-memory scanner. A body it cannot follow is recorded `unknown` and forwarded unchanged. Property tests cover random bodies, whitespace, and chunkings.
- Sampled per session (`sample_percent`) by a hash of the session id, so every replica agrees. Sampling, not a faster scanner, bounds the overhead ([benchmarks.md](benchmarks.md#variants), [the SIMD verdict](research.md#performance-techniques)).

## Configuration

One TOML file, loaded at startup, is the source of truth for routes and their providers, token verification, limits, aliases, and prices. Every secret has one shape, `{ env = "NAME" }` or `{ file = "path" }` (`config::Secret`), and is never stored in Git, images, or IaC state. Durations are written as on the command line, `"30s"`, `"10m"`, `"8h"`, `"7d"` (`gateway_core::duration`).

The runtime resolves secrets. The core validates configuration without resolving them. At startup, refuse unknown fields, invalid URLs or limits, broken references, duplicate IDs, unsupported provider/API pairs, missing provider keys, and a policy that needs prices without them. Never print secrets or log request bodies by default.

There is no hot reload. A change needs a restart, or a rolling deploy. Recording the config version, to diagnose rollout skew, is [planned](roadmap.md#m1b-agent-aware-visibility).

### Schema

[`examples/wye.toml`](../examples/wye.toml) is the reference, with every field, its default, its limits, and what it does. A test parses it with every section enabled, which keeps it valid. Config defaults are the `DEFAULT_*` constants in `gateway-core/src/config.rs`. The limits a config may set (16 upstreams per route, 256 aliases, ...) are `MAX_*` constants beside their types. `examples/wye.toml` states those an operator sets, and validation errors name the rest, such as the format of an upstream id.

### Fixed limits

Bounds that operators should not need to tune are compile-time constants. Each is documented where it is used, with its value and the measurement behind it.

| Constant | File | Bounds |
|---|---|---|
| `LANES` | `wye/src/upstream/pool.rs` | HTTP/2 connections per upstream host ([why](#upstream-connections)) |
| `POOL_IDLE_TIMEOUT`, `SLEEP_CHECK_INTERVAL`, `SLEEP_THRESHOLD` | `wye/src/upstream/clock.rs` | How long an upstream connection stays pooled while idle (90 s); how often, and past what gap between wall-clock and monotonic time, Wye counts a sleep of the host ([why](#upstream-connections)) |
| `STREAM_WINDOW`, `CONNECTION_WINDOW` | `wye/src/upstream.rs` | Response bytes buffered per upstream stream; the connection window (protocol maximum) |
| `MAX_CONNECTION_BUFFER` | `wye/src/server.rs` | A client connection's read buffer, request headers included |
| `CLIENT_SEND_BUFFER` | `wye/src/server.rs` | A client connection's kernel send buffer |
| `HANDBACK_WAIT` | `wye/src/gateway/forward.rs` | A rejected attempt's hand-back of its body for failover |
| `MAX_TOTAL_KEPT_BYTES`, `FAILOVER_MAX_BODY_BYTES` | `gateway-core/src/config.rs`, `gateway-core/src/route.rs` | Bytes kept for failover across the process (256 MiB) and per request (8 MiB) ([local resource bounds](policy.md#local-resource-bounds)) |
| `MAX_CONNECTIONS` | `gateway-core/src/config.rs` | The most open client connections, whatever `max_concurrent_requests` asks (1,048,576) |
| `CLIENT_WRITE_TIMEOUT` | `gateway-core/src/config.rs` | A client's longest stall in accepting response bytes (60 s) |
| `MIN_CHUNK_CHARGE` | `wye/src/request_body.rs` | The least a held or kept chunk counts against the held and kept bounds (1 KiB), so tiny chunks cannot pin more than those say |
| `HOLD_IDLE_TIMEOUT`, `HOLD_TIMEOUT` | `wye/src/request_body.rs` | A held body's longest silence and total time to `model` ([timeouts](#timeouts)) |
| `QUEUE_CAPACITY` | `wye/src/usage_log.rs` | Usage records waiting for the writer; more are dropped and counted |
| `WRITE_BATCH` | `wye/src/usage_log/writer.rs` | Records formatted into one write, which bounds the write buffer (below) |
| `ROTATE_BYTES` | `wye/src/usage_log/file.rs` | A `--usage-log` file's size before the writer renames it and starts a new one (64 MiB) |
| `MAX_BATCH_RECORDS`, `EXPORT_QUEUE`, `EXPORT_TIMEOUT` | `wye/src/usage_log/otlp.rs` | OTLP batch size, batches waiting, one export attempt |
| `OTLP_FLUSH_INTERVAL`, `OTLP_METRICS_INTERVAL` | `wye/src/usage_log/writer.rs` | Export of a partial batch and of the metrics |
| `MAX_SERIES` | `wye/src/usage_log/metrics.rs` | Attribute sets per OTLP metric |
| `LOG_FLUSH_TIMEOUT` | `wye/src/server.rs` | Shutdown's wait for the usage log |
| `STOP_WAIT` | `wye/src/main.rs` | The exit's wait on blocking work, such as a write to a stdout nobody reads |
| `ACCEPT_ERROR_PAUSE` | `wye/src/server.rs` | The pause after an accept error (such as running out of file descriptors), which would otherwise spin a core |
| `MAX_TOKEN_BYTES`, `MAX_JWKS_BYTES` | `gateway-core/src/token.rs`, `token/keys.rs` | A presented gateway token; an identity provider's key set |
| `CLOCK_SKEW_SECS` | `gateway-core/src/token.rs` | How far a token's `iat` or `nbf` may lie ahead of this clock |
| `MAX_TIMER` | `gateway-core/src/config/validate.rs` | Any configured timeout or interval (one day), so no deadline overflows |
| `MAX_USAGE_LINE_BYTES`, `MAX_BLOCK_START_LINE_BYTES`, `CLASSIFY_PREFIX_BYTES`, `MAX_TOOL_NAMES`, `MAX_TOOL_NAME_BYTES`, `MAX_RECORDED_MODEL_BYTES` | `gateway-core/src/usage.rs` | Messages SSE lines, tool names, and a recorded model name (below) |
| `MAX_ITEM_LINE_BYTES` | `gateway-core/src/usage/responses.rs` | A Responses `response.output_item.added` line |
| `MAX_LINE_BYTES` | `gateway-core/src/usage/chat.rs` | A Chat Completions `data:` line kept across chunks |
| `MAX_USAGE_BYTES`, `MAX_FIELD_BYTES` | `gateway-core/src/usage/fields.rs` | A JSON `usage` object, also a Responses terminal event's; its `model` and `service_tier` |
| `MAX_MODEL_BYTES` | `gateway-core/src/policy.rs` | A `model` value the policy scanner reads |
| `KEY_CAP` | `gateway-core/src/policy/scanner.rs`, `gateway-core/src/prompt/scanner.rs` | A key kept for comparison (24 bytes, enough for `max_completion_tokens`; 16 for prompt sections) |
| `KEY_DEPTHS`, `CAPTURE` | `gateway-core/src/upgrade/scanner.rs` | Nesting levels whose keys upgrade checks track; a key or watched value kept |
| `MAX_BREAKPOINTS`, `MESSAGE_PREFIXES` | `gateway-core/src/prompt.rs` | Cache breakpoints recorded per request (Anthropic accepts four); message prefix hashes kept |
| `EVENT_NAME_BYTES` | `gateway-core/src/usage/responses.rs` | A Responses event name kept; longer names are other events |
| `Nesting::TRACKED` | `gateway-core/src/json.rs` | Bracket levels whose kinds are checked; deeper JSON skips the check |
| `MAX_LABEL_BYTES`, `MAX_TOOL_ENTRIES` | `gateway-core/src/agent.rs` | A client-sent agent id or type; tool durations read per request |

- `WRITE_BATCH`: while a write waits with OTLP on, up to `QUEUE_CAPACITY` records taken for export are kept for the next.
- The `usage.rs` constants bound, in order: a usage-bearing Messages SSE line; a `content_block_start` line; the start of any other line, enough to recognize `event:`; tool names counted per response, and the longest counted by name; a model name kept in a usage record.

## Invariants

1. No full-response buffering for streaming.
2. Bounded memory under a slow downstream consumer.
3. Client cancellation releases gateway resources and attempts upstream cancellation.
4. Tool-call and event streams preserve ordering and identifiers for supported pairs.
5. Failover resends only a rejected request, before any response byte.
6. A configuration snapshot is consistent within a request.
7. Authentication and model permissions are checked before upstream work. Output-token ceilings and the size limit are also checked as the body streams, and a violation aborts the upstream request before the provider has the whole body.
8. No request depends on cross-request quota or history.
9. Only allowlisted request fields are rewritten. A caller's limit is never raised.
10. Usage observation never alters, delays, or buffers forwarded bytes.
11. Requests referencing upstream-held state reach the upstream that holds it, or are refused.
12. Admission, the route, and the upstream are pure functions of request, token, config, and the time, which `serve` and `wye explain` share. Explain answers as the gateway does (a `gateway` test sends both the same requests), and replicas agree.

## Open design decisions

- **`include_usage` injection**: per route. The default is undecided until client compatibility is tested.
- **Configuration reload**: a startup snapshot first. Hot reload only on demand, and without disrupting streams.
- **SigV4 for AWS providers**: sign per request (an HMAC chain, microseconds) with an unsigned payload hash, if Bedrock and Claude Platform on AWS accept it (to verify). Hashing a streamed body first would mean buffering it. Otherwise, support only their API keys.
- **Vertex access tokens**: token exchange inside Wye (service-account key, RS256 JWT, one call per hour, in-memory cache), or an external refresher writing a token file. Undecided.
- **Package registries**: `wye` is taken on crates.io, as is `gateway-core`, so publishing there needs other names. Meanwhile, releases ship as GitHub archives.
