# Operations

Wye is an ordinary process. The deployment owns IaC, DNS, certificates, infrastructure secrets, scheduling, and autoscaling.

## Distribution

- Release archives
  - A `v*` tag on a commit that passed `ci` on `main` publishes a GitHub Release.
  - The release has `.tar.xz` archives for x86_64 and arm64 Linux (glibc 2.35 or newer) and macOS, SHA-256 checksums, build provenance attestations (`gh attestation verify <archive> --repo askrid/wye`), and a shell installer.
  - The binaries are the benchmarked `release` build with debug info stripped (the `dist` profile). A panic's backtrace (`RUST_BACKTRACE=1`) names functions, not files and lines.
  - No Windows build.
  - [development.md](development.md#releases) says how the release is built.
- Container image `ghcr.io/askrid/wye`
  - For linux/amd64 and linux/arm64, published by each release from 0.1.0 on.
  - Tagged `<version>`, plus `<major>.<minor>` and `latest` for a release that is not a prerelease.
  - Holds the release's own Linux binary, unchanged, on distroless `base-nossl` (glibc, no shell, non-root).
  - Adds one library, `libgcc_s` for unwinding, taken from distroless `cc`.
  - Has a `HEALTHCHECK` that runs `wye probe` against `/readyz`, an SBOM, and build provenance (`gh attestation verify oci://ghcr.io/askrid/wye:<version> --repo askrid/wye`).
  - The `Dockerfile` also builds it from source, with the same profile (`docker build .`).
  - Inside a container Wye listens on `0.0.0.0`, which requires `[auth]`.
  - `scripts/image-smoke.sh` builds the image, or with `WYE_IMAGE` takes a given one without building it. It checks that the image's `wye` runs without a warning from the dynamic loader, and that the gateway becomes healthy, answers `/readyz`, and refuses an unauthenticated request.
- A Docker Compose example and a Helm chart are planned ([roadmap](roadmap.md#m1-team-ready-claude-code)).

## CLI

`wye --help` lists the commands, and `wye <command> --help` a command's options. Both are generated from the table the parser reads, so help cannot drift. Options follow the GNU conventions (any order, `--name value` or `--name=value`, `-c` for `--config`, and `--` before arguments that start with a dash).

A command exits with one of four statuses.

- `0`: done.
- `1`: failed, with an error on stderr, or a check found problems (`doctor`, `policy-test`, `probe`, and `service status` for a service that does not answer and did not stop cleanly).
- `2`: wrong usage (an unknown command or option, a missing argument, or a value it cannot read, such as `--ttl 1w`).
- `3`: done, with something a script should act on (`explain` found a refusal, `policy-diff` widened access, `service status` found nothing installed or a gateway that stopped cleanly).

A command's output follows these rules.

- Help and `wye report` fit 80 columns. `explain` prints one long line per step, for `grep`.
- A command's result goes to stdout (a report, a token, the plan `service` shows). Messages go to stderr (progress, what `init` wrote, and the next steps).
- A reader going away (`wye report | head`) ends a command quietly.
- On a terminal, color marks only what carries meaning, with bold headings, cyan for a command to copy, and green or red for verdicts and errors.

### Files

A user's files live in `~/.wye`, or `$WYE_HOME`.

| File | What it is | Written by | Read by |
|---|---|---|---|
| `wye.toml` | The config | `wye init` | every command that takes `-c` |
| `policy-tests/` | Sample requests and the decisions they expect, next to the config | `wye init` | `wye policy-test`, `wye explain` |
| `usage.jsonl`, `usage-*.jsonl` | The usage log and its rotated files: usage records | `wye service`, or `wye serve --usage-log` | `wye report` |
| `wye.log` | The message log: the background gateway's messages | `wye service` | you, when it does not answer |
| `signing.key` | The signing key, mode 600 | `wye init --shared`, `wye token keygen` | `wye token issue`; never the gateway |
| `anthropic.key`, `openai.key` | Provider keys, next to a config that names them | you | the gateway |

- A command that reads a config takes `-c <path>`, else `$WYE_CONFIG`, else `~/.wye/wye.toml`. `wye init` creates it there too.
- A `wye.toml` in the working directory is read only when named (`-c wye.toml`, or `export WYE_CONFIG=$PWD/wye.toml` in a config repository). A config decides where your credentials go, so the one in a repository you just cloned must not apply by itself.
- `serve`, `doctor`, `explain`, and `policy-test` print the config they read, and errors name it.

### Environment variables

`wye` reads these variables.

| Variable | Meaning | Used by |
|---|---|---|
| `WYE_CONFIG` | The config, when `-c` is not given; the container image sets `/etc/wye/wye.toml` | every command that takes `-c` |
| `WYE_HOME` | Your files (default `~/.wye`) | every command |
| `WYE_URL` | The gateway (default `http://127.0.0.1:8080`) | `claude`, `codex`, `probe` |
| `WYE_TOKEN` | The gateway token itself; removed from the agent's environment | `claude`, `codex`, `explain` |
| `WYE_CLAUDE_BIN`, `WYE_CODEX_BIN` | Another path to the agent | `claude`, `codex` |
| `NO_COLOR`, `TERM` | No color when `NO_COLOR` is set or `TERM=dumb` | every command |

- `wye --help` lists them all except `TERM`, and `WYE_CLAUDE_BIN` and `WYE_CODEX_BIN`, which are for tests and agents that run a stand-in.
- A flag beats its variable.
- Set but empty counts as unset, except for `WYE_TOKEN`. An empty `WYE_TOKEN` is an error, so the agent is not left on its own login.
- `--token-file` takes a path, while `WYE_TOKEN` holds the token itself. A secret never goes in a flag's value, which other users of the machine can read in `ps`.

The config's [secrets](glossary.md#the-product) written `{ env = "NAME" }` name variables of your choosing, read once at startup. These are the usual names.

| Field | Usual variable | Holds |
|---|---|---|
| `provider_key` | `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` | A provider key |
| `cache_diagnostics.hash_key` | `WYE_CACHE_HASH_KEY` | The key for prompt-section hashes |
| `telemetry.otlp_headers` | `OTLP_HEADERS` | Headers for OTLP export |

`wye claude` and `wye codex` set these for the agent.

| Variable | Set to |
|---|---|
| `ANTHROPIC_BASE_URL` | The gateway |
| `ANTHROPIC_AUTH_TOKEN` | The gateway token, if there is one |
| `CLAUDE_CODE_GATEWAY_HINT_HEADERS` | `1`, unless you set it |
| `WYE_CODEX_TOKEN` | The token Codex sends, which is the gateway token, else your `OPENAI_API_KEY` ([`wye codex`](#agent-wrapper)) |

With a gateway token, `ANTHROPIC_API_KEY` is removed from the agent's environment, since Claude Code would prefer it.

The SDKs read their own `ANTHROPIC_BASE_URL`, `ANTHROPIC_API_KEY`, `OPENAI_BASE_URL`, and `OPENAI_API_KEY` ([using it from apps](guide.md#using-it-from-apps)). Claude Code reads its own `CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY` and `CLAUDE_CODE_API_KEY_HELPER_TTL_MS`. Variables for the benchmark and scripts are in [development.md](development.md#scripts-and-benchmark-variables).

### Commands

What `--help` does not say, in the order `wye --help` lists the commands. The [command-line conventions](development.md#command-line-conventions) cover what every command keeps (streams, flags, the environment, asking first, exit status).

With no argument, every command does what its name says on the config it finds, or fails with one line that says what to run next. `wye explain` names a sample from `policy-tests/`. `wye claude` and `wye probe` say to run `wye init` when nothing answers and there is no config. `wye token keygen` refuses to replace the key `wye token issue` signs with.

**`wye serve`** writes usage records to stdout, or with `--usage-log <path>` to that file.

- The file is appended to, and created with mode 600.
- At 64 MiB the gateway finishes the line it is writing, renames the file beside itself with the UTC time (`usage.jsonl` becomes `usage-20261107T091500Z.jsonl`), and starts a new file at the path. A record never spans two files, and the names sort in the order written.
- Rotated files are never deleted. Remove them when you no longer need their records.
- A rename that fails is reported once in the message log, and records keep going to the current file.
- A container or a replica keeps stdout for its platform's log collector.

**`wye service install`**, **`status`**, **`restart`**, **`uninstall`**: [running as a service](#running-as-a-service). `install` and `uninstall` print on stdout what they will change, then ask on stderr. `-y` skips the question, and `--dry-run` only shows.

**`wye claude`** and **`wye codex`**: [agent wrapper](#agent-wrapper).

**`wye report [<usage-log>...]`** reads the files it is given, in order (`-` for standard input). With none, it reads `~/.wye/usage.jsonl` and its rotated files, oldest first. The guide explains [reading it](guide.md#reading-wye-report).

- `--since` takes a time back from now (`30m`, `24h`, `7d`) or a UTC date (`2026-11-01`, meaning its midnight UTC). A record counts from then on, by its `unix_ms`. The first line names the window and how many records fell before it.
- To end the window, filter in a pipe.
- Lines that are not records are skipped, and counted when there are any.
- Records of every format version are read.

```bash
wye report --since 7d                     # the last week, rotated files included
cat replica-*.jsonl | wye report -        # usage logs collected from replicas
jq -c 'select(.unix_ms < 1794096000000)' usage.jsonl | wye report -   # before Nov 8
```

**`wye init`** writes the config `-c` names, else the one later commands would read ([choosing a setup](guide.md#choosing-a-setup)).

- It omits `[server]` with its loopback `listen` (`--shared` writes `0.0.0.0:8080`), the providers' base URLs, and the upstreams' ids, since the defaults give them.
- What it wrote and the next steps go to stderr. The steps pass `-c` only when later commands would not find the config by themselves.
- Next to the config it writes `policy-tests/`, with these cases.
  - A Messages request that forwards; with `--shared`, from a caller with a gateway token.
  - With `--openai`, a Responses request.
  - With `--shared`, a request without a gateway token, refused with `401`.
- The cases match the config it wrote, so `wye policy-test` passes until a config change alters one of those decisions. An existing case is kept as it is.
- With `--shared`, the signing key goes to `~/.wye/signing.key`. The next steps say to keep it off the hosts that serve, since it issues gateway tokens and `wye serve` never reads it.

**`wye token keygen`** writes a new signing key to `--out <path>`, created with mode 600 and never over an existing file.

- It prints on stdout the `signing_keys` line for the key's public half, to put under `[auth]`. When rotating, append the key to the list until the old key's tokens expire.
- Without `--out`, it writes `~/.wye/signing.key`, the key `wye token issue` signs with, unless one is there.

**`wye token issue <subject>`** signs a gateway token offline ([policy.md](policy.md#gateway-tokens)). It never runs inside the gateway.

- The token's `kid` is the key's [thumbprint](glossary.md#access). The key must be in the config's `signing_keys`, so a rotated key needs no flag.
- A `--ttl` above `max_gateway_token_ttl` is refused, as the gateway would refuse the token.
- A service that mints tokens does the same with a config of its own.

**`wye doctor`** checks what `serve` will need and says what to change, one line per check. It resolves secrets with the same functions as `serve`, so a check fails exactly when startup would. Every check runs, so one pass lists every problem.

- Each upstream's provider key is present, not blank, and valid in an HTTP header. The key is never printed. The line says how it will be sent.
- Each secret file (`{ file = "..." }`) is closed to group and others, and so is the signing key `wye token issue` uses by default (`~/.wye/signing.key`) when this machine has one. Otherwise the check fails with the `chmod 600` to run. `serve` warns of an open secret file in the message log, and starts. A Kubernetes secret volume is mounted `0644` unless its `defaultMode` says otherwise.
- A Bedrock upstream's base URL ends in `/anthropic`, where its Messages endpoint is.
- Each upstream answers at its base URL. One unauthenticated `HEAD`, trusting its `ca_file`, proves DNS, TCP, TLS, and HTTP, and bills nothing.
- It also checks the identity providers' key sets, the cache-diagnostics hash key's length, and the OTLP headers and endpoint.

Model availability per upstream is not checked yet.

**`wye explain`** prints each step `serve` would take for one request, offline, calling the same functions in the same order.

1. Endpoint (`--endpoint`, default `/v1/messages`).
2. Gateway token, verified at the current time, from `--token-file`, else `$WYE_TOKEN`, as the agent wrappers present it. Without `[auth]`, whether a web page may have sent the request ([policy.md](policy.md#a-gateway-without-auth)), from `--header 'Origin: ...'` and a `Host` that defaults to a local client's, the listen address.
3. Body size, alias, model permission, output-token ceiling.
4. [Upstream selection](glossary.md#requests-and-where-they-go) and failover order, the upstream URL and credential (a provider key by name, never value, or the caller's own under passthrough), and the provider's model id.
5. The price, and whether cache diagnostics would hash the request.
6. With `--target-model` or `[upgrade_check]`, what each target would reject, the fix, and the source.

- A refusal prints the status and error the gateway would send.
- The body is read as the gateway reads it, up to its `model`, then the rest when permissions or a ceiling apply.
- `explain` does not evaluate run-time conditions (the concurrency and connection limits, the held-bytes budget, upstream failures).
- It reads no request header beyond `Host`, `Origin`, `Sec-Fetch-Site`, and the session id. So it does not show the `415` the gateway answers to a compressed or non-UTF-8 body under a policy.

**`wye policy-test [<dir>]`** checks cases. A case `<name>.expect.toml` states the decision for the request body `<name>.json`.

- Fields: `decision = "forward"` or `"refuse"`, and optionally `status`, `error`, `model` (the [served model](glossary.md#models)), `upstream`, `endpoint` (default `/v1/messages`), `session`, and a `[token]` table (`subject`, `models`, `max_output_tokens`).
- Tokens would expire in CI, so a case states the token's claims, and they are taken as verified. Signature, issuer, audience, key, and expiry are not checked.
- It first reads the identity providers' key sets, as `serve` does at startup. It reads no secret, so CI needs no credentials. `wye doctor` checks the secrets.
- Without `<dir>`, the cases are in `policy-tests/` next to the config, where `wye init` writes samples.
- [`examples/team/`](../examples/team) and [`examples/app/`](../examples/app) each have a config and its cases, and the test suite runs them.

**`wye policy-diff <old> <new>`** prints what a config change widens, narrows, or only changes. It exits 3 when anything widens, so CI can ask for a second review. Key sets are read relative to each config, so compare against a checkout of the base, with `git worktree add ../base main && wye policy-diff ../base/wye.toml wye.toml`.

- Widening: authentication removed, a listener moved beyond loopback or onto every interface, a model newly allowed by `[auth] models` or an identity provider's grant, a raised or removed `max_output_tokens`, a longer `max_gateway_token_ttl`, a newly trusted [issuer](glossary.md#access), a route for an API that had none, and an upstream that starts sending a provider key where callers brought their own.
- A newly trusted issuer is a signing key (by its [thumbprint](glossary.md#access)), Wye tokens, an identity provider, a key in its key set, or a changed audience, algorithm, or subject claim.
- Model patterns compare by coverage, so `claude-*` → `claude-opus-*` narrows. Output-token ceilings and trusted issuers compare by value.
- Listed for review only: upstreams added, removed, or moved within a route, and a changed provider-key source. Where requests go is not who may send them.
- Not compared: aliases (permissions apply to the served model) and tokens (a token can only narrow what config allows).

**`wye probe [<url>]`** sends one `GET` and exits 0 only for a 2xx answer within 5 s. A URL without a path names a gateway, and `probe` asks its `/healthz`; the gateway's `/` serves nothing. A URL with a path is asked as given, such as `/readyz` for a load balancer's view.

### Agent wrapper

**`wye claude`** checks that the gateway answers `/healthz`, sets the [variables above](#environment-variables), and replaces itself with `claude` (Unix `exec`). Signals, the terminal, and the exit code are Claude Code's own, and nothing is written. Without a gateway token, Claude Code keeps its own login or API key.

- `claude` is found on `PATH`. A shell alias is not applied.
- With a gateway token, Claude Code gets it as `ANTHROPIC_AUTH_TOKEN`, which every tool and hook Claude Code runs inherits. A command it runs can read the token and use it until it expires. To keep the token out of the environment, have Claude Code fetch it with [`apiKeyHelper`](#token-renewal) instead, and run `wye claude` without `--token-file` or `WYE_TOKEN`.
- Arguments after `--`, or from the first one wye does not know, go to Claude Code unchanged (`wye claude --resume <id>`; `wye claude -- --help` for its own help).
- A gateway beyond this machine must be `https`, since plain http would carry the gateway token, or Claude Code's own login, in the clear.
- Claude Code sends hint headers (request class, prompt id, tool times) to a custom base URL only when asked. `CLAUDE_CODE_GATEWAY_HINT_HEADERS` asks.
- The URL and the hint setting also go to Claude Code as `--settings`. Claude Code's daemon starts background sessions (`wye claude --bg "task"`), and the daemon does not inherit the wrapper's environment.
- The gateway token never goes in `--settings`, since other local users can read a command line. A background session behind `[auth]` gets its token from [`apiKeyHelper`](#token-renewal).
- `CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1` makes Claude Code's `/model` picker read `GET /v1/models` when the config has `[discovery]`.

**`wye codex`** takes the same options and environment.

- The gateway needs an OpenAI upstream (`provider = "openai"`). With `[auth]`, use a gateway token without an [output-token ceiling](policy.md#per-request-ceilings).
- It runs `codex` with command-line config overrides that define a provider `wye` (`base_url` = the gateway plus `/v1`, `wire_api = "responses"`, `env_key = "WYE_CODEX_TOKEN"`) and select it.
- `WYE_CODEX_TOKEN` holds the gateway token. Without one, for a gateway on this machine, it holds your own `OPENAI_API_KEY`, which a passthrough gateway forwards and one with a provider key replaces. Otherwise it holds a placeholder.
- A ChatGPT sign-in talks to another service and cannot pass through a gateway, so Codex needs an API key here.
- `~/.codex/config.toml` is not touched. Arguments after wye's own go to Codex (`wye codex exec "fix the tests"`).
- [architecture.md](architecture.md#codex-integration) says what Codex sends.

## Deployment

| Setup | Topology | Integration |
|---|---|---|
| This machine: passthrough or provider key (`wye init`, `wye init --provider-key`) | Native binary, as a user service | `wye service install`, then `wye claude` |
| Shared (`wye init --shared`): a team, or an app's services | Containers or VMs behind HTTPS | SDK base URL + gateway token |

A sidecar beside an app ([guide](guide.md#using-it-from-apps)) is the provider-key setup on loopback in the app's host or pod. It has not yet run in production. Other shapes, such as Kubernetes across regions or a serverless platform, are untested.

Wye speaks plain HTTP. A gateway beyond one machine goes behind something that terminates TLS (a platform's load balancer, an ingress, or a proxy on the same host). `wye claude` and `wye codex` [refuse](#agent-wrapper) a remote gateway over plain http.

[Caddy](https://caddyserver.com/docs/quick-starts/reverse-proxy) gets a certificate on its own and flushes event streams as they arrive. It has not yet run against Wye. This Caddyfile puts it in front of a gateway on the same host.

```text
wye.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

- Whatever sits in front must not buffer event streams (nginx: `proxy_buffering off`).
- Its idle timeout must exceed silent gaps in a stream, around 300 s. The AWS ALB default of 60 s is too short.
- An app server that relays streams needs a server model suited to long-lived streams, such as ASGI rather than blocking WSGI workers.

### Running as a service

On one machine, `wye service install` keeps the gateway running across logins, through the operating system's own service manager, as you. It restarts the gateway if it stops (on Linux, if it fails). It needs no sudo and changes nothing outside your home directory.

- On macOS it writes a LaunchAgent, `~/Library/LaunchAgents/dev.wye.gateway.plist`.
- On Linux it writes a systemd user unit, `~/.config/systemd/user/wye.service`.
- Either runs `wye serve --config <config> --usage-log <home>/usage.jsonl` (the usage log, [rotated](#commands)), with stdout and stderr appended to the message log `wye.log`.
- With `--usage-log`, nothing else goes to stdout. Anything that ever did would be a message, so it is kept in the message log rather than lost in `/dev/null`.
- `--dry-run` prints the plan and the file, and changes nothing.
- Before it changes anything, it shows what it will do and asks. `--yes` skips the question. Without a terminal `--yes` is required, else the command exits 2.

Before installing, Wye checks, as the service will start it, that the config parses, that every file it names is readable, and that no secret comes from an environment variable. A service does not inherit your shell's environment.

- Secrets go in files next to the config, readable only by you, as `provider_key = { file = "anthropic.key" }`. `wye init` writes it that way. `hash_key` and `otlp_headers` take the same `{ file = "..." }`.
- If another gateway already answers on the config's port, such as `wye serve` in a terminal, the install stops.
- Under systemd, it refuses paths that contain spaces, quotes, `$`, or a backslash.

```bash
wye service status      # installed? what it runs, its logs, whether it answers
wye service restart     # after a config edit or a new wye
wye service uninstall   # shows what it stops and removes, and asks; your files stay
```

- `restart` refuses a config that would not start, and leaves the running service as it was.
- When this `wye` or the config's drain and grace settings call for a new service definition, `restart` writes one and has the service manager load it.
- For another config, or a `wye` at another path, run `wye service install` again (`-c <path>`). It replaces the definition.
- Replacing a running service waits for its gateway to finish its requests, up to the stop timeout. The stop timeout is the config's drain delay and shutdown grace plus 5 s, 35 s by default. New connections are refused until then. Open streams end after the grace, and Claude Code retries them.

The service definition sets the open-file limit to 65536, soft and hard (launchd's `SoftResourceLimits` and `HardResourceLimits`, systemd's `LimitNOFILE`). Without it, launchd would start the gateway with 256 and systemd with 1024. Open client connections are at most twice [`server.max_concurrent_requests`](policy.md#local-resource-bounds), 20,000 by default. They need about twice as many open files, a client and an upstream connection each, so 40,000 by default. A service definition of your own sets the limit the same way.

`wye serve` run by hand or in a container keeps the limit it inherits. From a shell that is `ulimit -n`, often 256 on macOS and 1024 on Linux; raise it with `ulimit -n 65536`. In a container it is the runtime's. Docker's default is far higher, and Kubernetes inherits the node runtime's.

On Linux, a user service stops when you log out unless lingering is on (`loginctl enable-linger`). The usage log is rotated at 64 MiB, and its rotated files are kept until you delete them ([`wye serve`](#commands)).

### Token renewal

Short-lived tokens need a command that fetches a fresh one, so nobody pastes tokens. Claude Code's [`apiKeyHelper`](https://code.claude.com/docs/en/llm-gateway-connect) setting runs a shell command that prints the token. Claude Code sends the output as both `Authorization: Bearer` and `x-api-key`, and caches it for five minutes (`CLAUDE_CODE_API_KEY_HELPER_TTL_MS` changes that).

- `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` take precedence over the helper. Leave both unset, and run `wye claude` without `--token-file` or `WYE_TOKEN`.
- Managed settings can distribute the helper.
- Each new token takes one full verification per connection. After that the [per-connection cache](policy.md#gateway-tokens) applies.

In GitHub Actions, the job's [identity-provider token](glossary.md#access) (GitHub's OIDC token) is the gateway token, so the repository holds no secret. Wye trusts the issuer through [`[[auth.identity_providers]]`](policy.md#identity-provider-tokens).

```toml
[[auth.identity_providers]]
issuer = "https://token.actions.githubusercontent.com"
audience = "wye-prod"
algorithm = "RS256"
# from https://token.actions.githubusercontent.com/.well-known/jwks
jwks_file = "github.jwks"
subject_claim = "repository"       # usage per repository
[[auth.identity_providers.grants]]
claim = "repository_owner"
value = "acme"
models = ["claude-sonnet-*", "claude-haiku-*"]
```

On every helper run, the job asks GitHub for a token with Wye's audience.

```sh
#!/bin/sh
# scripts/wye-token.sh: prints a fresh GitHub Actions OIDC token for Wye.
curl -fsS -H "Authorization: bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
  "$ACTIONS_ID_TOKEN_REQUEST_URL&audience=wye-prod" | jq -r .value
```

```yaml
permissions:
  id-token: write                  # lets the job request OIDC tokens
  contents: read
steps:
  - uses: actions/checkout@v7
  - run: |
      mkdir -p .claude
      echo '{"apiKeyHelper": "sh scripts/wye-token.sh"}' > .claude/settings.local.json
      claude -p "fix the failing tests"
    env:
      ANTHROPIC_BASE_URL: https://wye.internal.example.com
      CLAUDE_CODE_API_KEY_HELPER_TTL_MS: "240000"   # refresh within the token's lifetime
```

GitHub does not document the token's lifetime; its example token is valid for five minutes. Keep the helper's cache lifetime below it. Wye refuses an expired token with `401`, and `max_gateway_token_ttl` bounds what it accepts.

Developers use the same setting, with a helper that prints a token from an issuer Wye trusts. The issuer is the team's IdP (an `[[auth.identity_providers]]` entry), or an internal service that authenticates the developer by SSO and mints a short-lived gateway token with `wye token issue`. The signing key stays in that service. Offboarding then happens at the IdP. The next renewal fails, and the last token expires on its own ([revocation](policy.md#revocation)).

### Several replicas

Several replicas run as identical processes that read the same config, behind a load balancer whose health check is [`/readyz`](#health-and-shutdown). Wye keeps no state and has no peer discovery, so every deployment of several replicas has this shape. An Auto Scaling group, ECS, Docker Swarm, Nomad, or VMs behind HAProxy all fit. None has run Wye yet.

- On container platforms, `provider_key = { file = "/run/secrets/..." }` reads the provider key from a mounted secret file at startup.
- [`wye probe`](#commands) is the health check for images without `curl`.
- The [guide](guide.md#several-upstreams) covers several upstreams behind one route.

### Sizing (estimate)

This is an estimate from the [reference environment](benchmarks.md#current-harness-and-baseline) (TLS + HTTP/2 to the upstream, on a `c7i.4xlarge`), not a production measurement.

- A heavy Claude Code user makes about 5 concurrent streams, 250 events/s, and 150 KB/s of resent context.
- Such a user costs Wye about 4 ms of CPU per second, 0.4% of a vCPU, from 14 µs per paced event and 1.12 ms per uploaded MB.
- Memory is about 270 KB, from 53 KB of heap per stream after a large request and 12.6 KB per paced stream without one.
- A 2-vCPU instance would serve roughly 370 such users at 70% CPU, or 1,100 at a third of that load.
- Provider rate limits bind first. Run two small instances for availability, not capacity.
- Confirm with `wye-bench` on the target instance type.

Wye does not lower a stream's tokens per second. It adds a roughly constant delay per event that does not accumulate ([measured](benchmarks.md#current-harness-and-baseline)), small against the provider's 10-20 ms between tokens. Model permissions and cache diagnostics add overhead per request and per uploaded MB, not per streamed event.

## Health and shutdown

- `/healthz` says the process is up. `wye probe`, `wye claude`, and `wye service` ask it.
- `/readyz` also fails while draining. Load balancers and container health checks use it.
- Neither depends on the OpenTelemetry backend, so a transient outage there does not block inference.

On SIGTERM, shutdown has two phases.

1. Draining (`server.drain_delay`, default `"0s"`). `/readyz` returns 503 while `/healthz` stays 200, and new connections and requests are still served, so a load balancer removes the replica before connections are refused. Set it to cover the load balancer's probe interval and endpoint propagation (in Kubernetes, typically 5-15 s), instead of a `preStop` sleep.
2. Grace (`server.shutdown_grace`, default `"30s"`). The listener closes, active requests may finish, and whatever remains is cancelled. Cancelling a stream closes its upstream request.

Give the platform a stop timeout (Kubernetes: `terminationGracePeriodSeconds`) above the sum of both.

## Usage records and telemetry

- Wye writes one usage record per request, as a JSON line, to the usage log (stdout, or the file `--usage-log` names).
- With `[telemetry] otlp_endpoint`, it also exports each record as OTLP over HTTP with JSON encoding, as a log record and a span, plus cumulative metrics.
- There is no Prometheus endpoint. A collector is optional.
- Records never contain prompts, completions, or credentials.
- Records and metrics are not a quota ledger, since records can be lost and counters reset ([policy.md](policy.md#state-boundary)).

This record comes from a Claude Code session that failed over.

```json
{
  "event": "request",
  "v": 3,
  "unix_ms": 1793178637975,
  "endpoint": "/v1/messages",
  "status": 200,
  "outcome": "completed",
  "duration_ms": 4100.42,
  "response_headers_ms": 651.8,
  "upstream": "bedrock-us",
  "subject": "alice",
  "session_id": "7f2c4a10-8e1b-4d3a-9c55-2b6e0d1f9a33",
  "request_class": "main",
  "requested_model": "claude-coding",
  "model": "claude-opus-5-5",
  "usage_status": "complete",
  "input_tokens": 12,
  "output_tokens": 38,
  "cache_creation_input_tokens": 1530,
  "cache_read_input_tokens": 48210,
  "cost_usd": "0.0181",
  "cost_status": "complete",
  "pricing_version": "anthropic-2026-11-01",
  "tool_calls": { "Bash": 1 },
  "failovers": [{ "upstream": "anthropic", "reason": "429" }]
}
```

Records reach the usage log and OTLP through bounded queues.

- Records pass a 4,096-record queue to one writer task.
- OTLP batches go at 512 records or after 1 s, through a queue of 8 batches, with a 10 s timeout per export.
- Anything dropped is counted and written to the usage log at shutdown, as `usage_log_dropped` and `otlp_dropped` events, each with its `records` count.
- A blocked usage log keeps OTLP running. Up to 4,096 records, as many as the queue holds, are kept for the log's next write, and the rest are counted as dropped.
- `telemetry.otlp_headers` names the [secret](glossary.md#the-product), an environment variable or a file, that holds extra export headers (`key=value,key2=value2`).
- The export client trusts the upstreams' roots, every `ca_file` included.

Client-supplied values are labels, never authorization.

- Closed vocabularies map to fixed strings.
- Ids outside 1-128 bytes of letters, digits, `-`, `_`, `.`, `:` are dropped.
- Records carry no `provider`. The `upstream` id names the upstream, and config maps it to its provider.

### Request and outcome

- `event`, `unix_ms`, `endpoint`, `status`: `request`, time, [endpoint](glossary.md#requests-and-where-they-go), HTTP status.
- `v`: the record format's version, `3`. It comes right after `event` on every line, the `usage_log_dropped` and `otlp_dropped` events included. It goes up with any change that renames a field or changes its meaning; a new field leaves it. Not exported over OTLP.
  - Version 2 named only the phase in `upstream_error` (`connect`, `timeout`, `reset`), on `upstream_error` outcomes only.
  - Version 1 also named the endpoint `path`.
  - Lines written before versions have no `v`.
  - `wye report` reads all four.
- `outcome`: recorded when the response body is dropped, so every outcome is counted. An upstream's answer, error statuses included, is `completed`, `cancelled`, or `truncated`. Wye's own answer is `refused`, `upstream_error`, or `gateway_error`.
  - `completed`: the upstream's response body ended.
  - `cancelled`: the client left first. A client that leaves before the response headers gets `status` `499`.
  - `truncated`: the upstream's response broke after its headers were sent, by the idle timeout or a failed connection.
  - `refused`: Wye's [refusal](glossary.md#decisions), its overload included. No upstream response.
  - `upstream_error`: no usable upstream response ([upstream error](glossary.md#requests-and-where-they-go)).
  - `gateway_error`: Wye's own fault, such as the `500` for an alias it could not apply.
- `upstream_error`, on `upstream_error` and `truncated` outcomes only: why the upstream gave no usable response, or broke its response after the headers. A client that leaves is `cancelled`, never an upstream error.
  - Before a connection, with `502` and the [failover reason](glossary.md#requests-and-where-they-go) `connect`:
    - `connect_dns`: the host name did not resolve.
    - `connect_refused`: the upstream refused the TCP connection.
    - `connect_unreachable`: no route to its network or host, as while this machine's network is down.
    - `connect_timeout`: no connection and TLS handshake within `connect_timeout`.
    - `connect_tls`: the TLS handshake failed (a certificate Wye does not trust, a TLS alert, or the connection closed or reset during it).
    - `connect_other`.
  - `timeout`: no response headers within `response_header_timeout`, with `504`.
  - On an open connection, before the response headers (`502`) or after them (`truncated`):
    - `closed`: the upstream closed the connection, also after an HTTP/2 `GOAWAY` that covered the request.
    - `reset`: the connection was reset.
    - `lost`: the operating system dropped the connection (the upstream stopped acknowledging what Wye sent, `ETIMEDOUT`, or its network or host became unreachable).
    - `goaway`: an HTTP/2 `GOAWAY` that refused the request, with the failover reason `refused_stream`.
    - `stream_reset`: the upstream reset the request's HTTP/2 stream. With `REFUSED_STREAM`, the failover reason is `refused_stream`.
    - `protocol`: a response Wye could not read as HTTP, or HTTP/2 frames its client refused.
    - `other`: none of these. The message log gets one line naming the error's chain, `wye: upstream error other: ...`.
  - `idle_timeout`, on `truncated` only: the upstream sent nothing for `stream_idle_timeout`.
- `h2_error_code`, with `goaway` and `stream_reset` only: the HTTP/2 error code the upstream sent, by its RFC 9113 name (`NO_ERROR`, `INTERNAL_ERROR`, `REFUSED_STREAM`, `ENHANCE_YOUR_CALM`, ...), or `UNKNOWN` for a code outside it.
- `duration_ms`, `response_headers_ms`: milliseconds, in all and to the response headers.
- `upstream`: the upstream's `id`, by default its provider's name, such as `anthropic`. Absent for requests refused before upstream selection.
- `failovers`, such as `[{"upstream": "a", "reason": "429"}]`: attempts rejected before the one that answered, in order, each with its [failover reason](glossary.md#requests-and-where-they-go) ([failover](architecture.md#failover)). Absent when there were none.
- `subject`: the gateway token's subject, with `[auth]`.
- `session_id`: the client's session (Claude Code's or Codex's), kept only as a bounded string ([labels](#usage-records-and-telemetry)).

### Model, usage, and cost

- `requested_model`: the [alias](architecture.md#model-aliases-and-upgrade-checks) the client named, only when an alias was resolved.
- `model`: the [served model](glossary.md#models).
- `usage_status`: `complete` | `partial` | `unknown` | `none`. Streaming and non-streaming (JSON) responses are read. `none` means the response carries no usage, as for errors, `count_tokens`, or other content types.
- `upgrade_issues`: target model → rules it would reject, for checked requests only ([upgrade checks](architecture.md#model-aliases-and-upgrade-checks)). `{}` when there are none.
- `cost_usd`, `cost_status`, `pricing_version`: an exact decimal string; `complete` | `partial` | `unknown`; `pricing.version`, else a hash of the price table ([version](policy.md#price-table)). Present with [`[pricing]`](policy.md#price-table). `cost_usd` appears only when a cost was computed.
- `input_tokens`, `output_tokens`, `cache_creation_input_tokens`, `cache_read_input_tokens`: counts as the provider reports them. On the OpenAI APIs, the cached share of `input_tokens` (Chat: `prompt_tokens`) is moved to `cache_read_input_tokens`, so `input_tokens` excludes cache reads on every API.

### Agent

- `request_class` (`main` | `subagent` | `workflow` | `compaction` | `auxiliary` | `other`): Claude Code's hint header. For Codex, it comes from `x-openai-subagent` ([mapping](architecture.md#codex-integration)).
- `agent_type`, `agent_id`, `parent_agent_id`, `prompt_id`: bounded strings. Claude Code sends `agent_id`s on every subagent request. The rest need `CLAUDE_CODE_GATEWAY_HINT_HEADERS=1`, which `wye claude` sets. Codex sends thread ids as agent ids, the subagent kind as `agent_type`, and no prompt id.
- `compaction`, `after_compaction` (`auto` | `manual` | `reactive` | `other`): hint headers, on the compaction request and on the first main request after it.
- `tool_durations`, such as `[{"name": "Bash", "ms": 742}]`: tool calls since the agent's previous request, at most 32.
- `tool_calls`, such as `{"Bash": 2, "Read": 1}`: tool calls the response started (`tool_use` blocks, Responses call items, Chat tool calls). At most 8 names; the rest go under `(other)`. Inputs are never read.

### Cache

- `cache_miss` (`compaction` | `after_compaction` | `unexplained`): a cache write with no cache read. The first cache write of a session or a subagent also reads `unexplained`.
- `prompt_hashes`: keyed prompt hashes, with [`[cache_diagnostics]`](architecture.md#cache-diagnostics), for sampled sessions only. They are 16-hex HMAC-SHA256 tags, in `status`, `tools` and `system` (`count`, `hash`), `messages`, `breakpoint_count`, up to 4 `breakpoints`, and the last 8 `message_prefixes`. No Wye command reads them yet. [Cache-break forensics](research.md#what-the-request-scanner-could-also-find) is the planned reader.

### OTLP logs

Each record becomes a log record at `{otlp_endpoint}/v1/logs`, with the resource attributes `service.name` (`telemetry.service_name`, default `wye`) and `service.version`. It carries these attributes:

- OpenTelemetry semantic conventions where they exist: `gen_ai.provider.name`, `gen_ai.request.model` (`requested_model`), `gen_ai.response.model`, `gen_ai.usage.*_tokens`, `http.route`, `http.response.status_code`, `session.id`, `enduser.id`.
- `gen_ai.provider.name` is the provider of the upstream that served the request: `anthropic` (also for `claude-platform-aws`), `aws.bedrock`, or `openai`. For a request refused before an upstream was chosen, it is the endpoint's provider (`anthropic` or `openai`).
- The agent fields of either client: `gen_ai.agent.id`, `gen_ai.agent.name` for the agent type, `wye.parent_agent_id`, `wye.request_class`, `wye.prompt_id`, `wye.compaction`, `wye.after_compaction`.
- `wye.*` for the rest: `wye.outcome`, `wye.upstream_error`, `wye.h2_error_code`, `wye.duration_ms`, `wye.response_headers_ms`, `wye.usage_status`, `wye.upstream`, `wye.cost_usd`, `wye.cost_status`, `wye.pricing_version`, `wye.cache_miss`. `wye.tool_calls`, `wye.failovers`, `wye.prompt_hashes`, and `wye.upgrade_issues` are JSON strings.

### OTLP metrics

Metrics are cumulative since process start and exported every 10 s and at shutdown. Each has at most 256 attribute sets. They are per process; the OpenTelemetry backend sums them.

| Metric | Kind | Attributes |
|---|---|---|
| `wye.requests` | sum | `http.route`, `wye.upstream`, `http.response.status_code`, `wye.outcome` |
| `wye.request.duration` | histogram, ms (5 ms to 300 s) | `http.route`, `wye.outcome` |
| `wye.tokens` | sum | `gen_ai.token.type`, `gen_ai.response.model`, `wye.request_class`, `wye.upstream` |
| `wye.cost` | sum, USD | `gen_ai.response.model`, `wye.request_class`, `wye.upstream` |
| `wye.upgrade.issues` | sum | `wye.upgrade.target`, `wye.upgrade.rule`, `enduser.id` |
| `wye.failovers` | sum | `wye.failover.upstream`, `wye.failover.reason` |
| `wye.tool.calls` | sum | `gen_ai.tool.name` |
| `wye.cache.misses` | sum | `wye.cache_miss` |
| `wye.requests.active` | gauge | |
| `wye.records.dropped` | sum | |

- `wye.cost` counts complete and partial costs, with `[pricing]`.
- In `wye.requests`, `wye.outcome` takes the record's `outcome` values.
- `wye.upgrade.issues` counts [upgrade issues](glossary.md#models), one per target model and rule a checked request breaks.
- `wye.failovers` counts rejected attempts. `wye.failover.upstream` is the upstream that rejected one, and `wye.failover.reason` a status, `connect`, or `refused_stream`.
- `wye.records.dropped` counts records the usage log dropped, OTLP log records and spans dropped by full queues or failed exports, and records past the series cap. A request that loses both its log record and its span counts twice.
- `wye.upstream`, in `wye.requests`, `wye.tokens`, and `wye.cost`, is the upstream that answered. It is absent for requests refused before upstream selection.

### OTLP traces

Each request gets one server span, named `POST` and the endpoint, such as `POST /v1/messages`. The span carries the record's attributes and a `response headers` event.

- Its status is `ERROR` for the outcomes `upstream_error`, `gateway_error`, and `truncated`, and for an upstream's 5xx.
- A `refused` request, Wye's overload included, leaves the status unset, as OpenTelemetry does for a server's 4xx.

Its parent is the first of these that applies.

1. A valid `traceparent` header.
2. With a client session id (Claude Code's or Codex's), the session's trace. Its trace id is the first 16 bytes of SHA-256 of the prefixed session id, the same on every replica, so a whole session is one timeline.
3. A new trace.

Each reported tool call becomes a sibling span `execute_tool <name>` (`gen_ai.operation.name` `execute_tool`, `gen_ai.tool.name`, `wye.tool.duration_ms`). It ends when the request starts. That end is approximate, since Claude Code's times exclude prompts and hooks. There are no synthetic prompt or subagent spans, since no single request knows it is the first. The `traceparent` sent upstream is the caller's.

## Failure behavior

- **Bad config or missing secret**: startup fails with a message that says what to fix. Secret values are never printed.
- **Invalid or expired gateway token**: `401`, before any upstream contact.
- **No eligible route**: `404 no route serves ...`.
- **Slow downstream**: flow control is bounded ([upstream connections](architecture.md#upstream-connections)), so streams that share its upstream connection are unaffected. A client that accepts no bytes for 60 s is disconnected, and its upstream request is cancelled.
- **Client body breaks** (bad framing, cut off mid-upload): `400`, recorded as `refused`. The upstream request is aborted and not failed over.
- **Client stops sending while its body is held**: `408` after 60 s without bytes, or after 5 minutes without reaching its `model`. Its held bytes and permit are released.
- **Request body breaks the policy or the size limit mid-upload**: the upstream request is aborted before the provider sees the body whole. The client gets the refusal's own `400`, `403`, or `413`, from HTTP/1.1 and HTTP/2 upstreams alike.
- **Upstream error or rejection before output**: `502` or `504`, recorded as `upstream_error` with its kind. On a route of two or more upstreams, the request goes to the session's next upstream when the rejection proves the request was not processed ([failover](architecture.md#failover)).
- **Partial stream failure**: the stream ends. Output is never replayed.
  - A successful Messages event stream that stalls past `stream_idle_timeout`, or breaks at an event boundary, ends with an Anthropic `error` event (`overloaded_error`) and a clean close, so clients see a retryable API error.
  - A Responses stream in the same case just ends, which Codex and the OpenAI SDKs retry.
  - A failure mid-event still drops the stream, since appending would corrupt the event.
- **Client disconnect**: Wye cancels the upstream request where possible, frees resources, and records an uncertain cost.
- **Telemetry export failure**: inference continues. Lost records are counted in `wye.records.dropped` and the shutdown `otlp_dropped` event.
- **One replica dies**: the others accept new connections. Its streams fail.
- **Fleet restart**: in-flight requests fail. There is no state to restore.
- **Mixed config versions during rollout**: one replica's config decides each request, and records do not yet say which.
