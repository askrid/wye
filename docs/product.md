# Product

Wye is a gateway between AI agents or AI-native apps and the model providers. Clients keep the provider's official SDK and native API. A new provider feature works on the endpoints Wye serves the day it ships. The choice of model and provider, provider keys, limits, failover, upgrades, telemetry, and cost move out of client code into one config, reviewed in Git. Wye decides each request on its own and keeps no state. It is one binary and one TOML file, with no database.

The [README](../README.md#what-it-does) says what Wye does, who it is for, and why native APIs pass through. [roadmap.md](roadmap.md) has the status and the order of the next work.

Spend is part of why Wye exists. A team stopped using an AI gateway once its model spend became hard to justify or control. Wye bounds spend without a ledger of its own ([what it can enforce](policy.md#state-boundary)).

## Principles

Every feature follows these principles. A feature that cannot is not built.

- **Native and transparent.** Each client's native API passes through to its own provider. Wye forwards bodies unchanged beyond the [allowlist](architecture.md#forwarding-contract). New provider features work through Wye without a Wye release. Usage records carry ids, counts, and keyed hashes, never prompt text. An endpoint counts as supported only once tests cover its request fields, tool-call identifiers and argument fragments, event ordering, finish reasons, errors, usage, and cancellation.
- **Report, don't rewrite.** When a client's request will break, on a model upgrade or under policy, Wye refuses it explicitly or reports it. It never silently changes what the client asked for. The model is the one field it changes, and only where reviewed config says so. That is an alias, a provider's own model id such as Bedrock's, or a planned [size-aware model routing](glossary.md#planned) rule the operator turns on. The change is never hidden. The response names the model that ran, and the usage record keeps both.
- **Request-local and stateless.** A decision uses only the request, its [gateway token](glossary.md#access), and the immutable config. Correlation across requests happens in the user's [OpenTelemetry backend](glossary.md#usage-and-cost), whichever vendor runs it. Nothing moves between replicas ([policy.md](policy.md#state-boundary)).
- **Fast and light.** The request path reads headers. It reads the body only where a policy or a scan needs it. Keying, encoding, and aggregation happen in the usage writer task. A streamed event allocates nothing. Every queue and metric series has a fixed bound. Body scans are opt-in and sampled, unless they are cheap enough to run on every request.
- **Little to set up.** The defaults work, so a local gateway needs a few config lines. Any SDK needs only `base_url` and a token. Each agent needs one command (`wye claude`, `wye codex`). Errors say what to change. Binaries and images are prebuilt, and no cloud platform is required. A feature that needs a manual to set up is not done.
- **One responsibility.** Wye carries inference traffic only. It has no agent loop, tool execution, MCP proxying, dashboard, or stored usage history.

## Non-goals

The [README](../README.md#what-wye-will-not-do) lists what Wye will not do. [policy.md](policy.md#state-boundary) says why cumulative limits are out, and [research.md](research.md#rejected-approaches) records the approaches weighed for them.

## Positioning

This survey is from 2026-10; agentgateway was rechecked on 2026-11-13. Competitor features change quickly. Re-check them before publishing any comparison.

- **No gateway**: SDK calls go straight to the provider. Each service has its own API key, and the provider console has workspaces, spend limits, and usage reports. Each agent has its own telemetry. Wye moves provider keys, models, limits, and failover out of application code. It adds one telemetry and cost model across clients, and upgrade checks. For a few services on one provider, no gateway is enough.
- **Claude apps gateway**: Anthropic's self-hosted Claude Code gateway, with SSO sign-in, model access by IdP group, and OTLP. Wye adds service and CI tokens, SDK apps and other agents, aliases, Claude through several providers, and policy tests. A team that uses only Claude Code and has SSO should prefer it, because it tracks every Claude Code release by construction.
- **LiteLLM**: the common open-source gateway. It has a unified API across many providers, virtual keys, budgets, fallbacks, and an admin UI, and it needs a database for spend. Wye needs no database. It passes native APIs through, so it has no feature lag. It uses less CPU per streamed event in the same benchmark ([benchmarks.md](benchmarks.md#results)). It supports far fewer providers, by design.
- **Newer lean gateways** (agentgateway, Bifrost, Portkey, Helicone's gateway, and others): fast open-source gateways, several with dashboards, budgets, and many providers. agentgateway 1.7 (2026-10-27) also records Claude Code's session and summarizes its request log (`agctl standalone analytics`). Wye adds subagent, request-class, and tool-time attribution without extra config, a cause for each prompt-cache miss, stateless GitOps policy, and upgrade checks. These gateways compete on speed too. In each comparison on the same machine, Wye used less CPU per request ([performance](../README.md#performance)).
- **Hosted gateways** (Cloudflare, Vercel, Kong, OpenRouter): managed, with nothing to run. Wye is self-hosted, so the customer controls the path and the data.
- **Observability tools** (Langfuse, Arize, provider analytics): traces and analytics of LLM calls, through SDKs or exports. Wye records usage at the gateway from verified gateway tokens, with no instrumentation, so a client cannot switch it off. It does not replace evaluation tooling.
- **Local usage tools** (surveyed 2026-10-30): Claude Code's own [`/usage`](https://code.claude.com/docs/en/costs), [status line](https://code.claude.com/docs/en/statusline), and opt-in [OTel events](https://code.claude.com/docs/en/monitoring-usage) show one session's cost, main-thread cache misses with their likely cause, and plan limits. Without a backend they keep no history. [ccusage](https://github.com/ryoppippi/ccusage) reports history from transcripts, with no timing or tools. In one checked log it missed 59 auxiliary requests, a compaction, and a 429, about 7.5% of API-equivalent spend. [better-ccflare](https://github.com/tombii/better-ccflare) and [Bifrost](https://docs.getbifrost.ai/cli-agents/claude-code) keep per-request bodies in SQLite. Wye records every request, auxiliary ones included, with subagent, tool, and cache-miss structure, and needs no database. The planned [waste report](roadmap.md#m2c-fewer-expensive-tokens) is meant to make Wye worth installing on its own.

### Lasting differences

Speed, statelessness, and a single binary are necessary, and others can copy them. Two bodies of knowledge take time to build and need upkeep. The first is how agents use the API, turned into attribution and explanations. The second is each model's breaking changes, turned into upgrade checks, so teams upgrade models by config and with evidence. Two more things add to these. Wye proves correctness per client release, since Claude Code's gateway contract changes with each release. And it keeps policy as code without a database.

Provider gateways can add the same analytics for their own clients. Lean gateways can add agent awareness. Neither serves several clients and providers behind one native-passthrough policy and one telemetry and cost model, with CI and service identities, and with the data in the team's own [OpenTelemetry backend](glossary.md#usage-and-cost).
