# Security and policy

What Wye authorizes and enforces per request, what it cannot enforce without shared state, and its security requirements.

## Gateway tokens

[Provider keys](glossary.md#requests-and-where-they-go) authenticate Wye to providers, not callers to Wye. Callers present signed [gateway tokens](glossary.md#access).

- Without an `[auth]` section, Wye listens on loopback only and serves no web page ([below](#a-gateway-without-auth)).
- With one, Wye may listen on any address, and every request to an API endpoint must carry a valid gateway token.

A Wye token carries these claims ([identity-provider tokens](#identity-provider-tokens) differ):

```json
{
  "iss": "wye",
  "sub": "team-research",
  "aud": "wye-prod",
  "iat": 1791996400,
  "exp": 1792000000,
  "models": ["claude-sonnet-*", "claude-haiku-*"],
  "max_output_tokens": 4096
}
```

- Tokens are signed outside the runtime, by `wye token issue` (offline, from a private key file) or by a service of your own that produces the same format.
- Replicas hold verification keys only, `[auth] signing_keys` (Ed25519 public keys), so keys can rotate.
- A Wye token's `iss` is always `wye`, and its `aud` is `[auth] audience`.
- Its `kid` is its key's [JWK thumbprint](https://www.rfc-editor.org/rfc/rfc7638) (base64url SHA-256 of `{"crv":"Ed25519","kty":"OKP","x":"<key>"}`), so config lists keys without ids.

Tokens are compact JWTs. One strict parser reads them, whatever their issuer.

- A token is refused with `401 authentication_error`, before any upstream contact, for any of these.
  - Another `alg`.
  - An unknown header field, including `crit`.
  - A `kid` that is neither the thumbprint of a key in `signing_keys` nor in an issuer's key set.
  - A bad signature.
  - The wrong `iss` or `aud`.
  - Expiry.
  - `iat` or `nbf` more than 60 s ahead.
  - `exp - iat` above `max_gateway_token_ttl` (default `"7d"`). Config refuses more than `"30d"`, since a token cannot be [revoked](#revocation) before it expires.
- Claims are parsed only after the signature verifies.
- The token is read from `Authorization: Bearer` or `x-api-key`. Wye replaces it with the provider key and never forwards it.
- The last verified token is cached per connection. A request that repeats it skips signature verification; Wye compares the bytes in constant time and rechecks expiry. The cache holds one token and dies with the connection. Keys are fixed for the process lifetime, so its answers equal a fresh check.
- On a reused connection, authenticated requests have the same overhead as unauthenticated ones ([the `auth_` variant](benchmarks.md#variants)).

The key fixes the algorithm; the token never chooses it. Wye tokens use Ed25519, and each identity provider one configured algorithm. General JWT algorithm negotiation (`alg: none`, HMAC/RSA confusion) is a well-known source of verification bugs. A pinned `alg` removes that class of bug, and ordinary JWT tooling can still read the encoding.

A token can assert a maximum per request, never the cumulative amount spent. Deriving a narrower token without the issuer is research ([narrowable tokens](research.md#3-narrowable-tokens-for-agent-swarms)). Short TTLs reduce exposure but do not make tokens single-use. Proof of possession helps against theft, not against an authorized client that replays calls.

### Identity-provider tokens

Wye also accepts JWTs issued directly by a trusted OIDC identity provider, so teams need no token-minting service. GitHub Actions or another workload identity serves CI. The team's IdP, through `apiKeyHelper`, serves developers.

Each `[[auth.identity_providers]]` entry pins these fields.

- `issuer`.
- `audience`.
- `algorithm`: `RS256`, `ES256`, or `EdDSA`. Never HMAC, and never read from the token.
- `jwks_file`: the identity provider's published JSON Web Key Set, committed next to the config and read at startup. Keys of other types, curves, or algorithms, and keys marked for encryption, are skipped.

With an identity provider, the `audience` and `signing_keys` of Wye tokens become optional, so a deployment can trust only its IdP. An identity provider's `issuer` cannot be `wye` while `signing_keys` are set, since Wye's own tokens claim it.

- Key selection
  - A token's `kid` selects its key, and every key belongs to one issuer. A `kid` used by two issuers, or by an issuer and a key's thumbprint in `signing_keys`, fails startup.
  - The header must name that issuer's algorithm. After the signature verifies, the claims must name that issuer, so claims are still parsed only after the signature.
  - An identity provider's token headers may carry extra fields (`typ`, `x5t`), which are ignored. `crit` is refused.
- Claims
  - `iss`, `aud`, `exp`, and `iat` are required, with the same rules as Wye tokens (`max_gateway_token_ttl`, 60 s skew for `iat` and `nbf`).
  - `subject_claim` names the claim that holds the [subject](glossary.md#access) in the usage log and telemetry. It defaults to `sub`; for example, `email`, or `repository` for GitHub Actions. A token without it is refused.
  - An identity provider's `models` or `max_output_tokens` claims are ignored, since limits come from config.
- [Grants](glossary.md#access)
  - `[[auth.identity_providers.grants]] claim = "groups", value = "ml-team", models = ["claude-sonnet-*"]` grants models to tokens whose claim equals the value, or is a list that contains it.
  - A token gets the union of its matching grants, still within `[auth] models`.
  - With grants configured, a token that matches none may use no model (`403 permission_error`). An issuer without grants leaves `[auth] models` in charge.
- Tradeoffs
  - RSA and ECDSA verification and a generic claims object are a larger surface than the fixed Ed25519 format.
  - The per-connection cache applies as it does to Wye tokens.
- Key rotation
  - Pinned keys need a config change when the IdP rotates them. Commit the new set before the IdP starts signing with it. Identity providers publish upcoming keys ahead of use.
  - Fetching the JWKS at runtime would remove that step, but adds network I/O and cached state. It stays a later, explicit option.

### Revocation

A gateway token cannot be revoked before it expires, since Wye keeps no shared state and has no admin API. Offboarding takes effect when the person's last token expires.

- Disable the person at the issuer or IdP.
- Keep `max_gateway_token_ttl` short.
- Renew tokens automatically ([token renewal](operations.md#token-renewal)).

Removing a signing key from config refuses every token it signed, once every replica runs that config. A deny list in config is [planned](roadmap.md#m1-team-ready-claude-code).

### A gateway without `[auth]`

Without gateway tokens, reaching the port is the credential. A loopback gateway serves every program of every user on its machine. Another local account can spend the provider key it holds, or send its own credential through it. On a machine with other users, configure `[auth]`.

A web page the user visits also runs on the machine. Through DNS rebinding (a name of the attacker's that resolves to `127.0.0.1`), its script could send requests to the port and read the replies. A cross-origin `fetch` could send them blind. So without `[auth]`, Wye refuses a request with `403 permission_error`, before any upstream contact, when:

- its `Host` is missing, or is not `localhost`, `127.0.0.1`, or `[::1]` (with or without a port);
- it carries an `Origin` header;
- or it carries `Sec-Fetch-Site` with any value but `none` (a navigation the user typed).

Browsers send these headers. Claude Code, Codex, and the SDKs send the `Host` their base URL names, and no `Origin`. Checked with Claude Code 2.1.318, which sends `Host: 127.0.0.1:<port>` and no `Origin` or `Sec-Fetch-*`. A program that reaches the gateway by another name, such as an `/etc/hosts` alias, is refused too, so use `localhost`.

`/healthz`, `/readyz`, and Claude Code's `HEAD /api/hello` answer anyone, since they carry nothing. With `[auth]`, the gateway token decides, whatever the headers. `wye explain --header` shows the decision for given headers.

### Caller-credential passthrough

`forward_caller_credential = true` on a route's only upstream is the passthrough setup, for one developer. `wye init` writes it by default. Each caller's own credential goes upstream, whether Claude Code's claude.ai login, an API key, or, on the OpenAI route, an OpenAI API key.

Claude Code supports a login behind a gateway when only `ANTHROPIC_BASE_URL` is set. Wye forwards the login together with the OAuth capability in `anthropic-beta`. A ChatGPT sign-in cannot pass through, since Codex sends it to ChatGPT's backend, not to OpenAI's API. Codex needs an API key here (`wye codex` sends `OPENAI_API_KEY`).

- Loopback bind only. Startup fails when passthrough is combined with a non-loopback listener. Requests a web page may have sent are refused ([above](#a-gateway-without-auth)).
- No gateway token, so no identity and no model permissions.
- A login's usage counts against the caller's plan. An API key's usage bills the API.
- No per-request ceilings beyond the [local resource bounds](#local-resource-bounds). Output-token ceilings are configured in `[auth]`, which passthrough excludes. A cost ceiling would not apply to a plan, which is not billed per token.
- Usage records and telemetry are still attributed by `x-claude-code-session-id` and the agent headers.
- [`examples/developer/wye.toml`](../examples/developer/wye.toml) is a complete config.

## Model permissions

`[auth] models` lists the models any token may use. A token's `models` claim (`wye token issue --models claude-sonnet-*,claude-haiku-*`) narrows the list and never widens it. An entry is an exact name, or a prefix ending in `*`, which covers dated ids and Claude Code's background Haiku model. With [model aliases](architecture.md#model-aliases-and-upgrade-checks), permissions apply to the [served model](glossary.md#models).

- [The hold](glossary.md#requests-and-where-they-go)
  - With either list, Wye holds the request body only until its top-level `model` is read. Claude Code sends `model` first, so this is usually one chunk.
  - When no feature needs the model (neither list, no alias, no output-token ceiling, no provider with its own model ids), the body is not read.
  - Held bytes across all requests are bounded by twice `server.max_request_body_bytes`. Each chunk counts at least 1 KiB for the memory it pins ([local resource bounds](#local-resource-bounds)).
  - A client that stalls while held gets `408`, and its held bytes are released ([limits](operations.md#failure-behavior)).
- Refusals, before upstream contact
  - A forbidden model gets `403 permission_error`. The error names the model as the client sent it, an alias rather than what it maps to.
  - A missing, non-string, escaped, or repeated `model`, an escaped or non-ASCII top-level key, or a body that is not a JSON object gets `400 invalid_request_error`.
  - A compressed body or a charset other than UTF-8 gets `415`, on any `Content-Encoding` or `Content-Type` line. So do two `Content-Type` lines. A provider that decoded such a body could find other keys in the same bytes.
- Strict JSON
  - The body is read as strict UTF-8 JSON, the way a conforming provider reads it.
  - A byte outside JSON's grammar (the NUL bytes of UTF-16 text, an unquoted key, a comment, a second value after the object) is refused, not skipped.
  - Top-level keys compare ignoring ASCII case, since some decoders bind `MODEL` to `model`.
- Scope
  - Permissions read the top-level `model`. A model named inside the body, such as the `model` of a Responses `image_generation` tool, is not checked.
- The tail check
  - JSON allows a repeated key, and a provider might honor a later `"model"`. So the rest of the body is lexed as it streams.
  - A second top-level `model`, or an escaped top-level key, fails the body and aborts the upstream request.
  - The check adds CPU overhead per MB on structure-dense bodies ([benchmarks.md](benchmarks.md#variants)). It can go if the provider is verified to reject duplicate keys.

## Per-request ceilings

[Admission](glossary.md#decisions) refuses requests that break model permissions, size limits, or output-token ceilings, or (planned) a cost ceiling.

An [output-token ceiling](glossary.md#access) is the stricter of `[auth] max_output_tokens` and the token's `max_output_tokens` claim (`wye token issue --max-output-tokens 8000`). It bounds one field per endpoint.

| Endpoint | Field |
|---|---|
| `/v1/messages` | `max_tokens` (required by the API) |
| `/v1/responses` | `max_output_tokens` |
| `/v1/chat/completions` | `max_completion_tokens`, or the older `max_tokens`; a body naming both is refused |

On the OpenAI APIs the field is optional, and its absence means the model's maximum. So under a ceiling, a request without it is refused (`max_output_tokens is required`) before the provider sees a complete request. Codex does not set it, so give Codex users a token without a ceiling.

- The field is read with the same scanner and hold as [model permissions](#model-permissions), only when a ceiling applies, and is never rewritten. Without a ceiling, a value such as `null` or `4096.0` is the provider's to judge.
- Above the ceiling: `403 permission_error` before upstream contact, when the field is read during the hold. Otherwise the upstream request is aborted mid-body, so the provider never sees it whole, and the answer is still `403`.
- Not a non-negative integer, or repeated: `400`.
- `count_tokens` generates nothing and is not bounded.
- The ceiling bounds one generation. Chat Completions' `n` asks for several choices, each up to the ceiling, so a request may generate `n` times as much. `n` is not read yet.

### Provable cost ceiling

Planned ([roadmap](roadmap.md#m2-cost-policy-for-claude)), not built. An output-token ceiling is not a cost ceiling. A cost ceiling needs a conservative bound on every billable dimension (input tokens, output tokens including hidden reasoning tokens, provider-hosted tools, service tiers, any other usage charge), and tokenization and billing differ by provider. Where Wye cannot establish a safe bound, hard mode refuses the request or labels enforcement estimated-only. An estimate is never advertised as a guaranteed ceiling. [research.md](research.md#6-provable-cost-bound) has the bound and what it needs verified.

## Price table

Prices are declarative and versioned, and live in `wye.toml` next to the policy that uses them, so a price change is a reviewed commit like any other. Wye ships no built-in price table. One would go silently stale the day a provider changed its prices.

```toml
[pricing]
version = "anthropic-2026-11-01"     # optional; recorded with every cost

# USD per million tokens, as decimal strings.
[[pricing.prices]]
models = ["claude-opus-5-5"]         # same patterns as [auth] models
input = "4.00"
output = "20.00"
cache_read = "0.20"                  # 0.05 x input here; 0.1 x on most models
cache_write_5m = "5.00"              # 1.25 x input
cache_write_1h = "8.00"              # 2 x input

[[pricing.prices]]
models = ["claude-sonnet-5-5"]
input = "2.00"
output = "10.00"
cache_read = "0.10"
cache_write_5m = "2.50"
cache_write_1h = "4.00"

[[pricing.prices]]
models = ["claude-sonnet-5"]
input = "2.00"
output = "10.00"
cache_read = "0.20"
cache_write_5m = "2.50"
cache_write_1h = "4.00"

[[pricing.prices]]
models = ["claude-haiku-5-5"]
input = "0.10"
output = "0.50"
# cache_read, cache_write_5m, cache_write_1h: copy from the provider's
# pricing page; until set, requests that use the cache cost "partial".
[[pricing.prices.tiers]]             # prompt-length tier
above_prompt_tokens = 100000
input = "0.50"
output = "2.50"
```

Every record carries the table's version as `pricing_version`. Without `version`, the version is 16 hex digits of a hash of the parsed entries, in order. The hash is the same on every replica and run, ignores comments and layout, and changes with any price, model pattern, upstream, or tier. A name of your own reads better in a report.

Three rules pick the price.

- Tiers: a tier lists the prices that change above `above_prompt_tokens` (input plus cache reads and writes), and inherits the rest from its entry. Tiers are sorted by threshold. The highest one the request reaches applies to the whole request.
- Matching: by the model the provider reports in the response, not the one requested, so neither an alias nor a provider's own model id can misprice. A model with no match costs `unknown`, never $0.
- Per upstream: Claude through another provider ([across providers](architecture.md#claude-across-providers)), or another account or region, can be billed at different prices and regional premiums. Such an entry names `upstreams = ["aws-east"]`, with [upstream](glossary.md#requests-and-where-they-go) ids from the route config (by default the provider's name, such as `bedrock`). Config refuses unknown ids. For requests served there, entries with `upstreams` are tried before those without.

Cost is computed in integers.

- Each price is parsed once at startup into integer pico-USD per token. `"0.10"` per million is 100,000 pico-USD per token. A price with more than six decimals, a negative one, or one that overflows is a config error.
- A request's cost is the sum of tokens × price, in checked `u64` arithmetic, whose range covers millions of dollars per request. It fails closed, so an overflow marks the cost `unknown`.
- Anthropic reports cache writes by TTL, as `usage.cache_creation.ephemeral_5m_input_tokens` and `ephemeral_1h_input_tokens`, and the usage scanner reads both.
- Cache writes the split does not cover (no split reported, or a total `cache_creation_input_tokens` larger than it) are priced at `cache_write_1h` when it is set, else at `cache_write_5m`, so the reported cost does not undercount. The cost is then `partial`.

Some costs are partial or unknown.

- Fast mode, priority or other service tiers, regional inference premiums, and server tools billed per use (web search) are reported in `usage` but not priced by the table. A request that used any of them is `partial`, with the token cost still recorded. A request counts as using one when `usage.server_tool_use` has a positive count, or its `service_tier` or `speed` is other than `standard`.
- Batch requests do not pass through the gateway.
- A stream that ended before its final usage is `partial`.
- A record without observed usage (a gateway or provider error, `count_tokens`, a response that is neither SSE nor JSON) is `unknown`, never $0.

The same table prices OpenAI Responses and Chat Completions.

- `/v1/responses` and `/v1/chat/completions` are priced by the reported model. Entries are model patterns, so `gpt-5.5-*` and `claude-*` live side by side.
- OpenAI's `input_tokens` (Chat: `prompt_tokens`) include cached tokens. Wye records the cached share (`input_tokens_details.cached_tokens`, Chat: `prompt_tokens_details.cached_tokens`) as `cache_read_input_tokens`, and the rest as `input_tokens`. So `cache_read` prices the cached share, and records mean the same as on Messages.
- Reasoning tokens are part of `output_tokens`, as OpenAI bills them.
- Hosted tools billed per call (`web_search`, `file_search`, `code_interpreter`, `image_generation`) and a `service_tier` other than `default` make the cost `partial`.
- A stream cut before its terminal event has no usage, since OpenAI reports usage only there, so its cost is `unknown`.

With `[pricing]`, every usage record carries its cost, computed in the usage writer task, off the request path. OTLP carries it too. The `wye.cost` metric is a USD double, for display; the exact value is the record's `cost_usd` ([fields](operations.md#usage-records-and-telemetry)).

## State boundary

Wye has no external store and no coordination, by design, so it cannot enforce exact cumulative quotas across replicas. [research.md](research.md#rejected-approaches) has the approaches weighed and rejected for them.

| Control | Built into Wye? | Reason |
|---|---|---|
| Signature, identity, expiry, audience | Yes | Request plus static public key |
| Model permissions and static policy | Yes | Request plus immutable config |
| Per-request output-token ceilings | Yes, where the protocol gives enforceable bounds | Request-local |
| Per-request cost ceiling | Planned, not built ([provable cost ceiling](#provable-cost-ceiling)) | Hard only when all billable charges are bounded |
| Global RPM / TPM | No | Needs accumulated consumption and coordination |
| Global concurrent streams | No | Needs coordinated permits |
| Team or monthly budget | Not in Wye; delegated to the [provider](#provider-held-budgets) | Needs an authoritative ledger; the provider has one |
| Single-use gateway tokens | No | Needs replay tracking |
| Historical usage and cost charts | Via your [OpenTelemetry backend](glossary.md#usage-and-cost) | Observation, not enforcement |
| Provider-side quotas | External | Wye does not depend on them for correctness |

Rate limiting is stateful even when the state is ephemeral, so a local token bucket is excluded. External ingress or application rate limiting is the deployment's responsibility.

### Local resource bounds

Limits that protect one process are allowed. They answer "can this process serve another request now", not "has this caller used too much", so they are not quotas. Nothing queues without bound.

Two limits are configured, `server.max_concurrent_requests` and `server.max_request_body_bytes`. The rest follow from those two or are fixed, so no setting can break the relation between them (a held budget smaller than one body, fewer connections than requests in flight).

- `server.max_concurrent_requests` (default 10,000)
  - Beyond it, Wye answers with an overload error, so clients back off and retry. On the Messages endpoints that is Anthropic's `overloaded_error` with status `529`. On the OpenAI endpoints it is status `503` in OpenAI's error shape.
  - Both carry `retry-after: 1` and `x-should-retry: true`.
  - A request holds its permit until its response body ends.
- `server.max_request_body_bytes` (default 32 MiB, Anthropic's limit)
  - A body past it gets `413`.
- Held bytes, while Wye reads `model` ([the hold](#model-permissions)), across all requests
  - At most twice `max_request_body_bytes`, 64 MiB by default. So one body that names its model last may be held whole. With less, such a body would be refused, and retried, forever.
  - Each chunk counts at least 1 KiB for the memory it pins.
  - Beyond the bound, the same overload error. A request whose own held chunks alone would pass the bound gets `413` instead, since a retry could not succeed.
- Kept bytes, so that [failover](glossary.md#requests-and-where-they-go) can resend a body
  - At most 8 MiB per request (a Claude Code turn is 1-8 MB) and 256 MiB across all requests. Each chunk counts at least 1 KiB.
  - A larger body, or one past the process-wide bound, is forwarded without failover, never refused.
  - The kept bound is separate from the held one, so kept bodies never starve the hold.
- A 32 KiB read buffer per client connection, which also bounds request headers. Larger headers get `431`.
- Open client connections, idle ones included
  - At most twice `max_concurrent_requests` (20,000 by default), for the idle connections clients keep, and at most 1,048,576.
  - At the limit, Wye stops accepting until one closes. New connections wait in the kernel's listen queue, and past its length the kernel refuses them. Accepting and closing them instead would cost work per connection and invite an immediate retry.
  - Each connection is a file descriptor, and so is its upstream connection while a request is in flight. So the limit needs an open-file limit of about twice its value, four times `max_concurrent_requests`. Wye does not change its own ([where it comes from](operations.md#running-as-a-service)).
  - Past the open-file limit, accepting fails and pauses for 100 ms at a time.
- Client writes: a client that accepts no response bytes for 60 s is disconnected, which releases its permit and buffers.
- The bounded usage-log and OTLP queues ([operations.md](operations.md#usage-records-and-telemetry)).

[`examples/wye.toml`](../examples/wye.toml) has the defaults.

### Provider-held budgets

Planned next after [fewer expensive tokens](roadmap.md#m2c-fewer-expensive-tokens), not built. These are cumulative spend limits enforced by the provider that bills, which already keeps an authoritative ledger. Each budget owner's gateway tokens would reach only upstreams that hold its own provider key, whose spend limit the provider enforces. Wye would keep no ledger, and replicas would need no coordination ([design](roadmap.md#m2-cost-policy-for-claude)).

## Security requirements

- Provider keys never leave the gateway or its deployment environment.
- Gateway tokens are verified before any upstream contact.
- Browsers never get a provider key or gateway token. A gateway without `[auth]` listens on loopback only and refuses requests a web page may have sent.
- Upstream URLs come only from trusted config.
- Inbound headers, JSON bodies, parsed SSE events, outbound buffers, redirects, and timeouts are bounded ([local resource bounds](#local-resource-bounds)).
- Replicas hold public keys only. Signing keys stay out of the data plane.
- Errors, usage records, and telemetry never contain prompts or secrets.
- Public applications supply their own abuse prevention and global limits.

No exactly-once delivery, exactly-once billing, or durable execution is guaranteed.
