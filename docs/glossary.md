# Glossary

One name for each thing Wye does. The docs, the website, the CLI, and the code use these terms. "Not" lists names retired for the concept, so a reader never wonders whether two words mean two things.

## The product

- **Wye**: the product. *The gateway*: a running Wye process. *Replica*: one of several identical gateways behind a load balancer. Not: the server, the proxy.
- **Config**: the one TOML file a gateway reads at startup (`wye.toml`). [examples/wye.toml](../examples/wye.toml) has every field, with its default. Not: policy (for the whole file). A config *field* (`listen`, `[auth] models`) sits in a *section* (`[auth]`). Not: option (a command-line flag), key (a secret).
- **Secret**: a value the config names but never holds, as `{ env = "NAME" }` (an environment variable) or `{ file = "path" }` (a file, relative to the config). Wye reads it once at startup. A secret holds a provider key, the cache diagnostics key, or OTLP headers. Not: credential (for these).
- **Setup**: what `wye init` writes. Two choices make it, who can reach the gateway (this machine, or other machines with gateway tokens) and whose credential pays (the caller's, or a provider key Wye holds). The three setups are *passthrough* (the default; this machine, the caller's own login or key, no secret in Wye), *provider key* (`--provider-key`; this machine, Wye holds the provider key), and *shared* (`--shared`; gateway tokens, every interface, the provider key from the deployment's environment). A shared gateway cannot pass callers' credentials through. Not: team setup, api-key setup.

## Requests and where they go

- **Endpoint**: an API path Wye serves, such as `/v1/messages` or `/v1/responses`. Not: route (for a path).
- **Native API**: a provider's own API, passed through without translation (Anthropic Messages, OpenAI Responses, OpenAI Chat Completions).
- **Route**: the upstreams that serve one native API, derived from their providers. The *Claude route* serves Anthropic Messages through `anthropic`, `claude-platform-aws`, and `bedrock`; the *OpenAI route* serves Responses and Chat Completions through `openai`. Not: a config section (there is none; upstreams are one `[[upstreams]]` list).
- **Upstream**: one provider account a route sends requests to, configured as one `[[upstreams]]` entry with an `id`, a provider, a base URL, and its provider key. The `id` defaults to its provider's name and is unique across all upstreams. The base URL defaults to the provider's API, for `anthropic` and `openai`. Not: account (except to explain it), key, candidate, backend.
- **Provider**: who serves an upstream (`anthropic`, `claude-platform-aws`, `bedrock`, or `openai`). Not: provider for an identity provider.
- **Base URL**: where an upstream's requests go. Not: endpoint (for an upstream).
- **Provider key**: the key Wye presents to an upstream, an upstream's `provider_key` secret. Not: credential, the operator's key, bare "key".
- **Upstream selection**: how a route picks the upstream for a request, by cache affinity among its upstreams that are not standby. A *standby* (`standby = true`) takes a request only when failover has moved past every other upstream. Standbys are tried in config order. Not: routing (for this), ordered, primary.
- **Cache affinity**: how a route shares sessions among its upstreams that are not standby, by `weight`. Each session, else each subject, stays on one upstream, so its prompt cache stays warm. Its input is the *affinity key* (the session id, else the subject). Not: session affinity, sticky.
- **Rejection**: an attempt's result that proves the upstream did not process the request (`429`, `529`, a connection that failed before the body was delivered whole, or an HTTP/2 stream the upstream refused). Failover acts on it. Not: refusal (that is Wye's).
- **Upstream error**: a request's outcome when no upstream gave a usable answer, so Wye answers `502` or `504` itself. Its kind says why. It is a failed connect (`connect_dns`, `connect_refused`, `connect_tls`, ...), `timeout` (no response headers in time), or a connection that failed after connecting (`closed`, `reset`, `lost`, `goaway`, ...). A `truncated` response records its kind too ([the kinds](operations.md#request-and-outcome)). A rejected connection that is not failed over ends as an upstream error. Not: refusal.
- **Failover**: resending a rejected request to the route's next upstream, before any output. Every route of two or more upstreams does it. The rejection's kind is the *failover reason* (`429`, `529`, `connect`, `refused_stream`). Not: retry, fallback.
- **The hold**: Wye reading a request body until its top-level `model` is known, before it forwards anything. It happens when a feature needs the model (model permissions, an output-token ceiling, an alias, a provider's own model id). Not: buffering.
- **Kept body**: the bytes of an upload Wye keeps so failover can resend them, up to 8 MiB per request and 256 MiB across the process ([local resource bounds](policy.md#local-resource-bounds)). Not: held (that is the hold).
- **Agent wrapper**: `wye claude` or `wye codex`, which start the agent pointed at the gateway. Not: client wrapper.

## Access

- **Gateway token**: what a caller presents to Wye instead of a provider key. It is a signed JWT, either a *Wye token* (from `wye token issue`) or an *identity-provider token* (from GitHub Actions, or SSO through `apiKeyHelper`). Wye replaces it with the provider key. Not: credential, scoped key. In a paragraph that also counts model tokens, always say "gateway token".
- **Issuer**: who signs gateway tokens, Wye (with its *signing key*) or an identity provider. Not: signer, token service.
- **Key thumbprint**: a signing key's JWK thumbprint (RFC 7638), the `kid` of every Wye token it signs, and how `wye explain` and `wye policy-diff` name the key. Not: key id (for Wye's own keys).
- **Identity provider (IdP)**: an external issuer configured in `[[auth.identity_providers]]`, whose keys Wye pins in config. Not: bare "provider".
- **Subject**: the identity a gateway token names (`sub`, or the issuer's `subject_claim`).
- **Grant**: an `[[auth.identity_providers.grants]]` rule that gives an identity-provider token its models by the value of one of its claims.
- **Model permissions**: the models a request may use, the config's model list (`[auth] models`) narrowed by the token's `models` claim or by grants. Wye refuses any other model before upstream work. Not: allowlist, ceiling (for models).
- **Output-token ceiling**: the largest output-token value a request may ask for, the stricter of `[auth] max_output_tokens` and the token's claim. Not: limit, cap.
- **Caller credential**: the caller's own claude.ai login or provider API key. *Caller-credential passthrough*: Wye forwards it unchanged instead of a provider key (loopback only; the passthrough setup).

## Models

- **Alias**: a model name clients send that config maps to a model, per subject, through `[[aliases]]`; a `when` rule rolls a new model out to some subjects first. Not: stable name (as a term).
- **Canary**: the subjects an alias's `when` rule moves to a new model before everyone else. Not: staged rollout, rollout rule.
- **Requested model** and *served model*: the model a request named, and the model that ran after an alias (`requested_model` and `model` in records). Not: resolved model.
- **Model discovery**: `GET /v1/models` answered from the config's *catalog* (`[discovery]`), narrowed to the caller's model permissions, so Claude Code's model picker shows only usable models.
- **Upgrade check**: a report of which requests a *target model* would reject (`[upgrade_check]`, `wye explain --target-model`). Each finding is an *upgrade issue*, one rule the request breaks. It only reports; the request is never changed.

## Decisions

- **Policy**: the rules in config that decide a request (model permissions, output-token ceilings, aliases, upstream selection, failover). Not: the whole config, retry policy.
- **Admission**: the checks before forwarding (gateway token, model permissions, output-token ceiling, body bounds) that end in a decision.
- **Decision**: what Wye does with one request, to *forward* it or *refuse* it with an error the client reads. Not: reject (that is the upstream's).
- **Refusal**: Wye's own error answer, in the endpoint's error shape, with `400`, `401`, `403`, `404`, `408`, `413`, or `415`, or `529`/`503` when it is overloaded.
- **Checks**: the offline commands that show or test what the gateway would do. They are `wye explain` (one request's decision), `wye policy-test` (expected decisions, and the key sets, in CI), `wye policy-diff` (whether a config change widens access), and `wye doctor` (secrets, files, and upstreams).

## Usage and cost

- **Agent**: the client program, such as Claude Code or Codex. Within a session, the *main agent* and its *subagents*.
- **Session**: the client's id for a whole Claude Code or Codex conversation.
- **Request class**: what a request is for, one of `main`, `subagent`, `workflow`, `compaction`, `auxiliary` (small background requests), or `other`. Not: work type.
- **Usage record**: one JSON line per request with its tokens, cost, served model, session, request class, and outcome; with `[telemetry]`, also an OTLP log record and span. Not: request record, log line, event.
- **Usage log**: where usage records go, stdout or the file `wye serve --usage-log` names (`~/.wye/usage.jsonl` under `wye service`). At its [size limit](operations.md#commands), that file becomes a *rotated file* beside it (`usage-20261107T091500Z.jsonl`). Wye never deletes rotated files. The *message log* (`~/.wye/wye.log`) holds Wye's own messages. Not: the log (alone), stdout log.
- **Cost**: dollars computed per request from the price table. *Spend*: cost over time. *Overhead*: what Wye itself uses (latency, CPU, memory). Not: cost (for Wye's CPU or memory).
- **Price table**: prices per model and upstream in `[pricing]`, with a version every record carries (written, or a hash of the prices). A model the table does not name costs `unknown`, never $0. Not: pricing metadata.
- **Cache miss**: a request that wrote the prompt cache and read nothing from it, recorded with its reason (`compaction`, `after_compaction`, `unexplained`). `wye report` counts session and subagent starts as expected.
- **Cache diagnostics**: keyed hashes of a request's prompt sections (`[cache_diagnostics]`), sampled per session, that name which section changed before a cache miss.
- **Telemetry**: OTLP export of usage records, metrics, and traces (`[telemetry]`), to your *OpenTelemetry backend*. Not: telemetry (for the usage log), observability backend, OTel backend.

## Development

- **Commit gate**: `scripts/check.sh`, run before each commit that changes code. It runs formatting, lints, tests, builds, and a benchmark against the parent commit, in alternating rounds ([development.md](development.md#commit-gate)). Not: benchmark gate, regression gate.
- **Reference environment**: the pinned cloud instance the published benchmark numbers come from, started by hand with `bench/reference/run.sh` ([benchmarks.md](benchmarks.md#reference-environment)). A gate run's *reference* is another thing, the commit it compares against. Not: benchmark server, cloud gate.

## Planned

Terms for designs that are not built yet; [roadmap.md](roadmap.md) has their status.

- **Cost ceiling**: a per-request limit on cost, refused before the provider is called when its bound would exceed it.
- **Provider-held budgets**: spend limits per team, enforced by the provider on each team's own key.
- **Narrowable tokens**: a gateway token whose holder can derive a narrower one for a subagent or a job, without the issuer.
- **Size-aware model routing**: sending small background requests to a smaller model, by rule.
