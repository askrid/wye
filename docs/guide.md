# User guide

How to use Wye, task by task, with an [FAQ](#faq) at the end. For reference, see [operations.md](operations.md) for the CLI, deployment, and usage records, [policy.md](policy.md) for tokens, permissions, and pricing, and [examples/wye.toml](../examples/wye.toml) for every config field.

- Set it up: [installing](#installing), [choosing a setup](#choosing-a-setup), [running it](#running-it)
- See what your agents used and spent: [reading `wye report`](#reading-wye-report)
- Share one gateway with a team: [using it for a team](#using-it-for-a-team)
- Connect your own apps: [using it from apps](#using-it-from-apps)
- Spread load across accounts and providers: [several upstreams](#several-upstreams)
- Put dollars on usage: [seeing costs](#seeing-costs)
- Move to a new model safely: [model aliases and upgrades](#model-aliases-and-upgrades)
- Send usage to Grafana, Datadog, or another [OpenTelemetry backend](#sending-usage-to-your-opentelemetry-backend)
- Change the config or Wye itself: [changing or upgrading](#changing-or-upgrading)
- Fix something: [troubleshooting](#troubleshooting)

## Installing

Install the latest release with the shell installer. It needs no Rust.

```bash
curl --proto '=https' --tlsv1.2 -LsSf \
    https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
```

The installer downloads the archive for your machine (macOS or Linux, x86_64 or arm64) and checks it against the SHA-256 written into the installer. It puts `wye` in the first of `$XDG_BIN_HOME`, `$XDG_DATA_HOME/../bin`, and `~/.local/bin`, and adds that directory to `PATH` in your shell's profile. `WYE_NO_MODIFY_PATH=1` leaves the profile alone. `WYE_INSTALL_DIR` picks another directory.

Or build the latest release from source with Cargo (Rust 1.99 or later). It installs into `~/.cargo/bin`. Without `--tag`, it builds the unreleased `main`.

```bash
cargo install --git https://github.com/askrid/wye --tag v0.2.0 wye --locked
```

Linux and macOS archives are on the [releases page](https://github.com/askrid/wye/releases). `gh attestation verify <archive> --repo askrid/wye` shows the tag and commit an archive was built from ([SECURITY.md](../SECURITY.md#releases)).

Keep one `wye` on `PATH`.

- When you move from `cargo install` to the installer, run `cargo uninstall wye`.
- When you move from the installer of 0.1.0-rc.2 or earlier, which also put `wye` in `~/.cargo/bin`, run `rm ~/.cargo/bin/wye`. The new installer warns when the old binary shadows it.
- If you use the service, run `wye service install` again afterwards, so it runs the new path ([running as a service](operations.md#running-as-a-service)).

The container image `ghcr.io/askrid/wye` runs the gateway on linux/amd64 and linux/arm64. Inside a container Wye listens on `0.0.0.0`, which requires `[auth]`. Mount a config that has `[auth]` ([for a team](#using-it-for-a-team)) at `/etc/wye/wye.toml`.

```bash
docker run -p 8080:8080 -v ./wye.toml:/etc/wye/wye.toml:ro -e ANTHROPIC_API_KEY \
    ghcr.io/askrid/wye:0.2
```

| Image tag | Points to |
|---|---|
| `0.2.0` | That release |
| `0.2` | The newest 0.2 release |
| `latest` | The newest release |

A prerelease gets only its own tag. `gh attestation verify oci://ghcr.io/askrid/wye:<version> --repo askrid/wye` shows the tag and commit an image was built from.

## Choosing a setup

`wye init` writes a config and prints the next steps. It never writes over an existing file. Next to the config it writes `policy-tests/`, sample requests that `wye policy-test` checks against the config ([what they cover](operations.md#commands)).

The config is one of three [setups](glossary.md#the-product). The setup depends on who reaches the gateway and whose credential pays.

| | The caller's own credential | A provider key the gateway holds |
|---|---|---|
| **This machine only** (loopback) | `wye init`: you, with your claude.ai login or API key | `wye init --provider-key`: you with a company key, or a sidecar beside one app |
| **Other machines** ([gateway tokens](glossary.md#access)) | Not possible. A shared gateway cannot forward callers' credentials. | `wye init --shared`: a team, or an app's services |

- Passthrough (`wye init`) holds no secret.
- Provider key (`--provider-key`) reads an Anthropic API key from `anthropic.key` next to the config, at startup. That [provider key](glossary.md#requests-and-where-they-go) replaces whatever a caller sends.
- Shared (`--shared`) listens on every interface and takes the provider key from `ANTHROPIC_API_KEY` in the deployment. It creates the [signing key](glossary.md#access) `~/.wye/signing.key` (mode 600), unless one is there to reuse.

Each writes `~/.wye/wye.toml`. `-c <path>` names another path. For a shared config kept in a config repository, where it is reviewed, run `wye init --shared -c wye.toml` there ([for a team](#using-it-for-a-team)).

`--openai` adds an OpenAI upstream for Codex and the OpenAI SDKs. Its credential follows the setup. Passthrough sends the caller's own `OPENAI_API_KEY`, provider key reads `openai.key` next to the config, and shared takes `OPENAI_API_KEY` from the deployment.

With passthrough, a claude.ai login counts against your plan, and an API key bills the API. As without Wye, an exported `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN` takes over from your login. Codex needs an exported `OPENAI_API_KEY`, which `wye codex` sends. A ChatGPT sign-in talks to another service and cannot pass through a gateway.

## Running it

Run the gateway in the background, as a LaunchAgent on macOS or a systemd user unit on Linux.

```bash
wye service install     # shows what it sets up and asks
wye service status
wye service uninstall   # the config, the usage log, and the message log stay
```

A service does not inherit your shell's environment, so it refuses a config that reads secrets from environment variables. `wye init` and `wye init --provider-key` write none ([running as a service](operations.md#running-as-a-service)).

Or run it in a terminal.

```bash
wye serve --usage-log ~/.wye/usage.jsonl   # messages go to stderr
```

Then start your agent with `wye claude` or `wye codex`. Both set the agent's base URL and leave its other settings alone. `wye claude --bg "task"` starts a background session, which also goes through the gateway.

## Reading `wye report`

`wye report` summarizes the [usage log](glossary.md#usage-and-cost) `~/.wye/usage.jsonl` and its rotated files. It needs no OpenTelemetry backend. Name other files to read those instead, or `-` for standard input. `--since 7d` keeps the last week ([options](operations.md#commands)). The [README](../README.md#quick-start) shows a sample.

The report has these parts, in order.

- The first lines count requests, sessions, outcomes, error statuses, and upstream errors by kind (`connect_refused`, `timeout`, `closed`, ...). They also name the window, if one was given, and the lines skipped, if any. A `429` [rejection](glossary.md#requests-and-where-they-go) is the upstream's answer, so its outcome reads `completed` and its status is listed among the error statuses ([outcomes](operations.md#usage-records-and-telemetry)).
- "By request class", and "By upstream" when there are two or more [upstreams](glossary.md#requests-and-where-they-go), show tokens, cache-hit rate (cache reads as a share of prompt tokens), cost with `[pricing]`, and time in the model and in tools. Requests without a class hint, such as an SDK's, are in the `(unclassified)` [request class](glossary.md#usage-and-cost). A cost marked `+` includes partial or unknown costs, or records written without `[pricing]`.
- "Failovers" appears when records have failovers.
- "Cache misses" appears when there are any. A cache miss is a cache write with nothing read. The first write of a session or a subagent is expected, even after `count_tokens` or refused requests. So are compactions and the request after one. Look into the unexplained ones.
- "Upgrade issues" appears when records have them.
- "Tools" lists the calls the model requested, and the calls and time Claude Code reported.
- "Top sessions by tokens" and "Top prompts by tokens" list the ten with the most tokens.

`wye report` skips input lines that are not usage records and counts them. It reads logs of every record format version.

## Using it for a team

In your config repository, write a shared config, issue a token, and run the [container image](#installing).

```bash
wye init --shared -c wye.toml                       # and ~/.wye/signing.key
wye token issue alice -c wye.toml --out alice.token # valid for a week
docker run -p 8080:8080 -v ./wye.toml:/etc/wye/wye.toml:ro -e ANTHROPIC_API_KEY \
    ghcr.io/askrid/wye:0.2
```

Put the gateway behind HTTPS. `wye claude` and `wye codex` require HTTPS for a remote gateway. Use a load balancer, an ingress, or Caddy, which gets and renews a certificate by itself ([example](operations.md#deployment)).

Each developer then runs this.

```bash
export WYE_URL=https://wye.example.com WYE_TOKEN=<their token>
wye claude
```

- Without Wye installed, Claude Code takes `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` instead.
- `wye token issue --models` and `--max-output-tokens` narrow what one token may do. A token never widens the config ([gateway tokens](policy.md#gateway-tokens)).
- A token cannot be revoked, only outlived, so keep lifetimes short ([revocation](policy.md#revocation)). With `apiKeyHelper` or CI identity, nobody pastes tokens ([token renewal](operations.md#token-renewal)).
- `wye codex` needs an OpenAI upstream, from `wye init --shared --openai`, and `-e OPENAI_API_KEY` on the container.
- `wye policy-diff` in CI flags a config change that widens access.
- [examples/team/](../examples/team) is a complete team config with its policy tests. It has developers through SSO, CI jobs through GitHub Actions tokens, two Anthropic keys with failover, prices, and telemetry.

## Using it from apps

The official SDKs read their base URL and key from the environment, so an app needs no code change.

```bash
ANTHROPIC_BASE_URL=https://wye.example.com ANTHROPIC_API_KEY=<key> python app.py
OPENAI_BASE_URL=https://wye.example.com/v1 OPENAI_API_KEY=<key> node app.js
```

Wye sits between your backend and the provider, never in front of your users. Your users sign in to your backend, which keeps their authentication and quotas. Only the backend calls Wye.

Run Wye in one of two places.

- Beside the app, with `wye init --provider-key -c <path>`. It is a sidecar on the same host or pod, on loopback, and holds the provider key. There are no tokens to manage. Without `[auth]`, records name no [subject](glossary.md#access), so there are no per-service model permissions, output-token ceilings, or canaries by subject. A sidecar has [not yet run in production](operations.md#deployment).
- One internal gateway for several services, with `wye init --shared`. Each service gets its own gateway token, so permissions, ceilings, aliases, and usage are per service. Deploy it as in [using it for a team](#using-it-for-a-team).

What the app sends as its API key depends on the setup.

| Setup | The app's API key |
|---|---|
| Shared, or any config with `[auth]` | Its gateway token, read from `x-api-key` or `Authorization: Bearer` |
| Passthrough | The app's own API key, which goes through |
| Provider key | Any non-empty placeholder, since the SDKs refuse to send a request without one |

Streamed chat completions report usage only with `stream_options={"include_usage": True}`. Wye does not add it.

[examples/app/](../examples/app) is a complete config for a product's backend, with its policy tests. It has a gateway token per service, model aliases with a canary, Anthropic with Claude Platform on AWS as failover, OpenAI, an upgrade check, and prices.

## Several upstreams

When one provider key's rate limits are not enough, or spend is split across accounts, list each provider key as its own `[[upstreams]]` entry. An entry's `provider` decides which [route](glossary.md#requests-and-where-they-go) it serves. `anthropic` (the default), `claude-platform-aws`, and `bedrock` serve the Claude route, and `openai` serves the OpenAI route. An upstream is named by its provider unless it sets `id`. Two upstreams of one provider each need an `id`.

```toml
[[upstreams]]
id = "key-a"
weight = 2                     # twice the sessions of key-b
provider_key = { env = "ANTHROPIC_KEY_A" }

[[upstreams]]
id = "key-b"
provider_key = { env = "ANTHROPIC_KEY_B" }
```

- Each session stays on one upstream, so its prompt cache keeps hitting ([cache affinity](architecture.md#cache-affinity)). The upstream is chosen from the session id, or, for SDK callers without one, from the gateway token's subject. Without either, as for a local app with no gateway token, every request goes to the same upstream.
- Weights share sessions, not tokens. Adding an upstream moves only the sessions it now wins. Removing one moves only its own sessions, and their next turn writes the cache again at the new upstream.
- A [rejected](glossary.md#requests-and-where-they-go) request goes to the session's next upstream in the same turn, never after output has started ([failover](architecture.md#failover)). With one upstream, a `429` goes back to the client, and its retry reaches the same upstream.
- `standby = true` keeps an upstream out of the session split. A standby takes a request only when every upstream of its route that is not standby rejected it. Standbys are tried in config order. A standby takes no `weight`, and a route needs at least one upstream that is not standby.
- Claude Platform on AWS and Bedrock mix in through `provider` ([examples/wye.toml](../examples/wye.toml)). Several OpenAI upstreams (`provider = "openai"`) work the same way.
- A route of several upstreams holds their provider keys, so it cannot use passthrough, which needs a route with one upstream.
- Under `wye service`, read each provider key from a file, as `provider_key = { file = "anthropic-a.key" }` ([why](operations.md#running-as-a-service)).
- `wye explain --session <id>` shows which upstream a session uses. Records, OTLP, and `wye report` split usage and cost by `upstream`.

## Seeing costs

`wye init` writes no prices.

1. Copy the `[pricing]` block from [policy.md](policy.md#price-table) into your config.
2. Check each price against the provider's pricing page.
3. Restart the gateway ([changing or upgrading](#changing-or-upgrading)).

Every record then carries `cost_usd`, and `wye report` shows a cost column.

- On a claude.ai plan, the cost is what the same tokens would cost on the API, not what you pay.
- Prices can differ per upstream (Bedrock, a region). An entry with `upstreams = [...]` applies only to those upstreams.

## Model aliases and upgrades

Clients send an [alias](glossary.md#models), so moving every client to a new model is one reviewed change. Before you move, [upgrade checks](glossary.md#models) report which live Anthropic Messages requests the new model would reject.

```toml
[[aliases]]
name = "claude-coding"                # what clients send as their model
model = "claude-sonnet-5"             # what runs today
when = [{ subjects = ["team-canary-*"], model = "claude-sonnet-5-5" }]

[upgrade_check]
targets = ["claude-sonnet-5-5"]
```

1. Point clients at the alias. Claude Code takes `ANTHROPIC_MODEL=claude-coding`, and an app sends `model="claude-coding"`. Claude Code's model picker lists only names that contain `claude` or `anthropic`.
2. Read the upgrade issues in `wye report`, or run `wye explain --target-model claude-sonnet-5-5 request.json` for one request. Fix what they name in the client. Upgrade checks only report; Wye never changes a request to fit.
3. Move a [canary](glossary.md#models) group first with `when`. It matches token subjects, so it needs `[auth]`. Then move everyone by changing `model`.

Records show both the requested and the [served model](glossary.md#models). Permissions apply to the served model. [architecture.md](architecture.md#model-aliases-and-upgrade-checks) explains how aliases and upgrade checks work.

## Sending usage to your OpenTelemetry backend

Add `[telemetry]` with an OTLP/HTTP endpoint. It can be a collector or a backend that takes OTLP directly.

```toml
[telemetry]
otlp_endpoint = "http://localhost:4318"
otlp_headers = { file = "otlp.headers" }   # "key=value,...": a hosted backend's API key
```

Each request becomes a log record and a span, each Claude Code session becomes one trace, and metrics count them ([what is exported](operations.md#usage-records-and-telemetry)). Records still go to the usage log. Under `wye service`, OTLP headers come from a file, as here, not from the environment ([running as a service](operations.md#running-as-a-service)).

## Changing or upgrading

1. Edit the config, or install a new `wye`.
2. Run `wye doctor`.
3. Run `wye service restart`, or restart `wye serve` in its terminal.

[Running as a service](operations.md#running-as-a-service) says what a restart checks and how long it waits for open streams.

## Troubleshooting

Run `wye doctor` first. It checks secrets, files, and upstreams, lists every problem, and bills nothing.

Startup failures and the gateway's messages go to stderr. Under the service, stderr goes to the message log, `~/.wye/wye.log`. Request failures are not logged there. Each request's `status` and `outcome` are in the usage log. When Wye answers `502` or `504` itself, or a response is cut off after its headers, the record's `upstream_error` says why, such as `connect_dns`, `timeout`, or `lost`. `wye report` counts them ([fields](operations.md#usage-records-and-telemetry)).

`wye explain request.json` shows, offline, what the gateway would do with one request and why it would refuse it.

- `no gateway at http://127.0.0.1:8080`: nothing answers `/healthz` there. Run `wye service status`, then read the end of `~/.wye/wye.log`. Or start a gateway with `wye serve`, or name another with `--url` or `WYE_URL`.
- `cannot listen on ...: the port is in use`: something holds the port, perhaps another gateway. Stop it, or change `server.listen` and set `WYE_URL`.
- `401 invalid or missing gateway token`: every gateway-token failure gets this one message, on purpose. `wye explain --token-file <file> request.json` says which failure it was (expired, wrong audience, unknown key). Any other `401` comes from the provider.
- `403 permission_error`: the gateway token may not use that model, or the request asks for more than its [output-token ceiling](glossary.md#access). Run `wye explain`, and see [permissions](policy.md#model-permissions).
- `404 no route serves ...`: no route serves that API. Add the entry the message names, such as an `[[upstreams]]` entry with `provider = "openai"`.
- `408 request body stalled`: while Wye read `model`, the client sent nothing for 60 s, or had not reached `model` after 5 minutes. Check the client's network.
- `415 the request body must...`: the body was compressed or not UTF-8 during [the hold](glossary.md#requests-and-where-they-go). Send plain UTF-8 JSON.
- `529 overloaded_error` (`503` on the OpenAI APIs): Wye sent it if the message says `gateway is...`. Wye is then past `max_concurrent_requests`, or past the bytes it may hold while reading `model` (twice `max_request_body_bytes`). Otherwise it comes from the provider. Clients retry on their own. If it persists, raise the limit.
- One `429` at each session start: this is Claude Code's probe on a claude.ai login, and Anthropic answers it the same way with or without Wye. Nothing to do.

[Failure behavior](operations.md#failure-behavior) lists the rest.

## FAQ

### Does it change my requests?

Only `model`, when config maps an alias or the provider has its own model id, and the headers any gateway replaces (hop-by-hop headers and the caller's authorization). A request Wye cannot allow is refused, never altered ([forwarding contract](architecture.md#forwarding-contract)).

### Does it see my prompts?

Prompts pass through. Wye reads only the fields its policy and records need. Records never contain prompts, completions, or credentials ([usage records](operations.md#usage-records-and-telemetry)).

### What does it store?

Nothing between requests. Its only files are the ones you give it ([files](operations.md#files)).

### Why not a config in the working directory?

A config decides where your credentials go, so Wye reads one only when you name it ([files](operations.md#files)).

### Does my subscription work?

Yes, for Claude Code on a claude.ai plan (Pro or Max), with the passthrough setup (`wye init`), on this machine only ([caller-credential passthrough](policy.md#caller-credential-passthrough)). Claude Code's docs [describe a claude.ai login through a gateway](https://code.claude.com/docs/en/llm-gateway#subscriptions-and-gateways). The login stays the credential, and the plan's usage limits and billing apply.

### Can I cap what a team spends?

Per request, yes, with an output-token ceiling. Across requests, not in Wye, which keeps no counters. Provider-held budgets are [planned](roadmap.md#m2-cost-policy-for-claude).
