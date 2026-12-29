# <img src="site/assets/icon-dither.svg" alt="" width="36" align="absmiddle"> Wye

[![ci](https://img.shields.io/github/actions/workflow/status/askrid/wye/ci.yml?branch=main&style=flat-square&label=ci&labelColor=151515)](https://github.com/askrid/wye/actions/workflows/ci.yml) [![release](https://img.shields.io/github/v/release/askrid/wye?include_prereleases&style=flat-square&label=release&labelColor=151515&color=f2b544)](https://github.com/askrid/wye/releases) [![license](https://img.shields.io/github/license/askrid/wye?style=flat-square&labelColor=151515&color=3a3a3a)](LICENSE)

**LLM gateway without bloat.**

I tried a few gateways and they were heavy, with a database and a dashboard and a translation layer I didn't need. I wanted one binary that passes the API through and logs what each request cost.

So Wye does less. It sits between Claude Code, Codex, or your app and the model API, and adds about a third of a millisecond. Anthropic Messages, OpenAI Responses, and OpenAI Chat Completions go through as sent. One config file, no database, nothing else to run.

## Quick start

Release 0.2.0 ([status](#status)).

```bash
curl -LsSf https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
```

Or with Rust:

```bash
cargo install --git https://github.com/askrid/wye --tag v0.2.0 wye --locked
```

Set it up and run it in the background. Neither step needs a key, and `wye service install` shows what it will change before it asks:

```bash
wye init
wye service install
```

Use Claude Code as usual, then see what it cost:

```bash
wye claude
wye report
```

By default Wye uses your own Claude login or API key, listens only on this machine, and keeps no key. Claude Code's docs [cover a claude.ai login through a gateway](https://code.claude.com/docs/en/llm-gateway#subscriptions-and-gateways); your plan's limits and billing stay the same.

Linux and macOS binaries are on the [releases page](https://github.com/askrid/wye/releases) ([verifying one](SECURITY.md#releases)). For a shared gateway for a team or an app, see the [guide](docs/guide.md).

After a short Claude Code session:

```console
$ wye report
3 requests in 1 session; outcomes: completed 3

By request class
                                      cache  cache                   time  time
  class           reqs  input output   read  write    hit      cost model tools
  all                3     36    114   149K   4.6K  97.0%   $0.0553   14s  1.8s
  main               3     36    114   149K   4.6K  97.0%   $0.0553   14s  1.8s
...
```

## What it does

- **See what you spend.** Every request gets one JSON line with its tokens, cost, and model, and for Claude Code and Codex the session, subagent, and tool calls. When the prompt cache misses, the line says why. `wye report` sums the file up; with `[telemetry]` the same data goes to your OpenTelemetry backend. ([reading the report](docs/guide.md#reading-wye-report), [telemetry](docs/operations.md#usage-records-and-telemetry), [prices](docs/policy.md#price-table))
- **Give out access, not your key.** Each teammate, CI job, or service gets its own token, signed by Wye or by your identity provider (GitHub Actions, or SSO through Claude Code's `apiKeyHelper`). A token can be limited to certain models and to a maximum output, and Claude Code's model picker then shows only those models. ([teams](docs/guide.md#using-it-for-a-team), [apps](docs/guide.md#using-it-from-apps), [tokens](docs/policy.md#gateway-tokens))
- **Spread load across keys and providers.** Put several Anthropic keys, Bedrock, Claude Platform on AWS, or several OpenAI keys behind one address. Sessions are split by weight, and a request that is rate-limited or turned away as overloaded moves to the next one. ([several upstreams](docs/guide.md#several-upstreams))
- **Change models in one place.** An alias maps a name to a model, for everyone or per person, repository, or service. Before you switch, an upgrade check tells you which requests the new model would reject. ([aliases and upgrades](docs/guide.md#model-aliases-and-upgrades))
- **Check changes before they ship.** `wye explain` shows what the gateway would do with a request, without sending it. `wye policy-test` and `wye policy-diff` run in CI and fail a change that widens access. `wye doctor` checks keys, files, and providers without a paid request. ([commands](docs/operations.md#commands))
- **Keep your clients as they are.** Claude Code, Codex, and apps on the official Anthropic or OpenAI SDKs only need a base URL, and `wye claude` and `wye codex` set it for you. Requests go through untouched, except a model name you mapped, and streams are passed on as they arrive. ([running it](docs/guide.md#running-it), [apps](docs/guide.md#using-it-from-apps))
- **Run one or many.** `wye service` runs it in the background on macOS or Linux. Copies behind a load balancer don't talk to each other, yet each sends a session to the same provider, so prompt caches stay warm. ([deployment](docs/operations.md#deployment))

## Performance

I benchmarked Wye against four other gateways on three fresh AWS `c7i.4xlarge` machines. Each run used the same mock provider and the same two CPU cores for every gateway, each at its [documented best](docs/benchmarks.md#comparison-runs) (LiteLLM with one worker per vCPU). One command reruns it ([reference environment](docs/benchmarks.md#reference-environment)). Each cell is the other gateway's median divided by Wye's (TLS to the provider; stream numbers at 2,000 token-paced streams):

| Gateway | Added latency (p50) | CPU per request | CPU per streamed event | Memory after load |
|---|---|---|---|---|
| [agentgateway](https://github.com/agentgateway/agentgateway) 1.7 (Rust) | 2.8× | 1.9× | 1.2× | 2.1× |
| [Bifrost](https://github.com/maximhq/bifrost) 2.3 (Go) | 9.7× | 8.1× | 4.0× | 28× |
| [LiteLLM](https://github.com/BerriAI/litellm) 1.105 (Python) | 330× | 220× | 9.8× | 19× |
| [KrakenD](https://github.com/krakend/krakend-ce) 3.0 CE (Go) | 1.4× | 1.7× | 1.4× | 1.4× |

The gap grows with load. At 2,000 streams Wye adds 0.28 ms per event at p99. agentgateway adds 1.0 ms, Bifrost 132 ms, LiteLLM 490 ms, and KrakenD, which passes a response on 4 KB at a time, 404 ms ([results](docs/benchmarks.md#results)). In the stress runs LiteLLM failed 104-132 requests and streams on every machine. Wye failed none ([failures](docs/benchmarks.md#failures)).

Others win in three places. KrakenD moves big transfers faster (3.7 against 2.4 GB/s) because it gathers small writes into larger ones. agentgateway is better on cold connections and on memory next to clients that stopped reading, and its delay per event is close to Wye's. LiteLLM uses less memory per idle stream over plain HTTP. [The benchmarks](docs/benchmarks.md#what-they-claim-what-i-measured) put each vendor's own claims next to these numbers, with the method and configs.

| What Wye adds | Plain HTTP/1.1 | TLS + HTTP/2 |
|---|---|---|
| Latency per request (p50 / p99) | 254 / 559 µs | 325 / 628 µs |
| CPU per request | 42 µs | 62.5 µs |
| 2,000 concurrent token-paced streams, delay per event (p50 / p99) | | 77 / 282 µs |
| CPU per event and memory per open stream at that load | | 14 µs, 12.6 KB |
| Memory at idle | 28 MB | 28 MB |

A heavy Claude Code user, five streams at once, costs about 0.4% of a vCPU and 270 KB of memory ([sizing](docs/operations.md#sizing-estimate), an estimate). The delay per event doesn't add up over a stream, so tokens per second stay the same.

Every code change is benchmarked against the commit before it, on the same machine, in alternating rounds (`scripts/check.sh`). If it makes Wye slower or heavier beyond a set tolerance, it doesn't go in.

## How it compares

Most of this follows from two decisions. Wye passes each provider's own API through, and it remembers nothing between requests.

| Teams usually want | Wye |
|---|---|
| Spend by team, user, and app | Yes. Down to the agent session, subagent, and tool, with prompt-cache misses explained |
| Access per caller instead of the provider key | Yes. A gateway token per developer, CI job, or app |
| Spend caps and rate limits | Partly. Per-request output-token ceilings, and the provider's own limits; Wye keeps no counters. Provider-held budgets per team are [planned](docs/roadmap.md#m2-cost-policy-for-claude) |
| Failover and load across keys | Yes. Split by weight ([configuration](#configuration)) |
| Logs, metrics, and traces | Yes. In your OpenTelemetry backend |
| Switching models centrally | Yes. Aliases and upgrade checks |
| Policy you can review and test | Yes. One TOML file in Git, checked in CI by `wye policy-test` and `wye policy-diff` |
| One API for every provider | No. For many providers behind one API, LiteLLM or OpenRouter fit better |
| Guardrails, redaction, response caching | No. [What Wye will not do](#what-wye-will-not-do) says why |
| Scale out by adding replicas | Yes. Behind any load balancer. The provider keys' rate limits are the ceiling; more keys raise it |

If you need more, look at [agentgateway](https://agentgateway.dev). It's a Linux Foundation project in Rust, the closest thing to Wye, and it does more: MCP and A2A traffic, the Kubernetes Gateway API, budgets, rate limits, guardrails, and Gemini. Since 1.7 it also records Claude Code's session. Wye goes further on agents without extra setup (subagent, request class, tool time, a reason for each cache miss), and `wye policy-test` and `wye policy-diff` check its one config file in CI.

If your team runs only Claude Code and has SSO, Anthropic's own self-hosted gateway for Claude Code may suit you better. It keeps up with every Claude Code release.

Why no translation? Provider APIs keep changing. Within one year on Anthropic's API, `thinking.budget_tokens`, sampling parameters, assistant prefill, forced `tool_choice`, and `output_format` all broke on newer models. A gateway that translates everything into one format is always catching up ([what Wye changes](docs/architecture.md#forwarding-contract)).

## Configuration

Here is a config with two providers that fail over to each other, and a price table:

```toml
[server]
listen = "127.0.0.1:8080"

[[upstreams]]
id = "anthropic"
weight = 2         # twice the sessions of the other
provider_key = { env = "ANTHROPIC_API_KEY" }

[[upstreams]]
id = "bedrock-us"
provider = "bedrock"
base_url = "https://bedrock-mantle.us-east-1.api.aws/anthropic"
provider_key = { env = "BEDROCK_API_KEY" }

[pricing]
version = "anthropic-2026-11-01"
[[pricing.prices]]
models = ["claude-opus-5-5"]
input = "4.00"     # USD per million tokens
output = "20.00"
cache_read = "0.20"
cache_write_5m = "5.00"
cache_write_1h = "8.00"
```

Each session sticks to one provider, so its prompt cache stays warm. A rejected request moves to the other one; two keys of one provider work the same way, and `standby = true` keeps one for failover only ([details](docs/guide.md#several-upstreams)). `provider` picks the API: `anthropic` (the default), `bedrock`, and `claude-platform-aws` speak Claude's, `openai` speaks OpenAI's. Secrets come from environment variables or files, never from the config, and an unknown field stops startup. [examples/wye.toml](examples/wye.toml) lists every field with its default and limits, and a test keeps it valid.

`wye explain` tells you what this config would do with a request, without sending it:

```console
$ wye explain -c wye.toml --session session-a request.json
config: wye.toml
endpoint: POST /v1/messages
gateway token: not required (no [auth]); a local client: a loopback Host, no Origin
body: 88 bytes (limit 32 MiB)
model: claude-opus-5-5; allowed by config: any; by token: any
selection: upstream bedrock-us of 2 (cache affinity by session id)
failover: on 429, 529, connect, refused_stream to anthropic in that order, for bodies up to 8 MiB
upstream: POST https://bedrock-mantle.us-east-1.api.aws/anthropic/v1/messages
provider key: x-api-key from $BEDROCK_API_KEY
model id: the body names anthropic.claude-opus-5-5 upstream, the provider's id for claude-opus-5-5
price: claude-opus-5-5 at bedrock-us: input $4.00, output $20.00, cache read $0.20, cache write 5m $5.00, cache write 1h $8.00 per million tokens (pricing version anthropic-2026-11-01)
decision: forward
```

## Status

Everything under [What it does](#what-it-does) is built and tested. I've used Claude Code through Wye on a claude.ai subscription since October 30, 2026.

Claude Code with an API key, Codex, Bedrock, and Claude Platform on AWS have only been tested against mocks so far. `wye service` has run under systemd on Ubuntu 24.04.

Next comes a report of which tokens were wasted and what each fix would save, a smaller model for small background requests, and then budgets per team, held by the provider. Vertex AI and AWS SigV4 aren't built yet. The [roadmap](docs/roadmap.md#status) has the details.

## What Wye will not do

- Keep rate limits, budgets, or quotas across requests. They need shared state, and providers already enforce them per key.
- Break circuits or balance by measured latency. Both remember things between requests; failover handles a rejection within one.
- Translate between APIs, rewrite prompts, switch models when one fails, or cache responses.
- Filter content or store prompts.
- Terminate TLS. Put a load balancer, an ingress, or Caddy in front.
- Run agents or tools.
- Protect a public endpoint from abuse. Per-user sign-in and quotas belong in your backend.
- Grow a dashboard or an admin API. Config lives in Git, and changes go out with a restart or a rolling deploy.

## Documentation

[docs/README.md](docs/README.md) points each question to the page that answers it, and [docs/glossary.md](docs/glossary.md) defines the terms. To work on Wye, start with [docs/development.md](docs/development.md). Tests run against local mock providers and never call a paid API. License: [MIT](LICENSE).
