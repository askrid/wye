# Wye docs

Start with the [README](../README.md#what-it-does). It says what Wye does, how fast it is, and [how it compares](../README.md#how-it-compares). The [glossary](glossary.md) defines Wye's terms, and the [guide](guide.md) shows how to use each part.

Each document owns one concern. The others link to it instead of restating it ([conventions](development.md#documentation)).

## Use it

- [guide.md](guide.md): choosing a setup, running it, reading `wye report`, teams, apps, several upstreams, costs, model aliases and upgrades, an OpenTelemetry backend, troubleshooting, FAQ.
- [examples/wye.toml](../examples/wye.toml): every field, with its default, limits, and meaning. A test parses it with every section enabled.
- [CHANGELOG.md](../CHANGELOG.md): what each release contains and what it leaves unverified.

## Run it

- [operations.md](operations.md): distribution, CLI, deployment topologies, token renewal, health and shutdown, usage records and telemetry, failure behavior.

## Trust it

- [benchmarks.md](benchmarks.md): Wye's overhead against four other gateways, their own claims beside it, the method, the reference environment, the gate's evidence.
- [policy.md](policy.md): what Wye authorizes and enforces, what it cannot enforce without shared state, security requirements.
- [SECURITY.md](../SECURITY.md): reporting a vulnerability, what a running gateway holds and reaches, how a release is built and how to verify one.
- [architecture.md](architecture.md): how a request flows, components, runtime, forwarding, upstream selection and failover, providers, streaming, configuration, invariants, open design decisions.

## Change it

- [development.md](development.md): repository layout, commit gate, CI, benchmark scenarios, releases, code rules, documentation conventions, commit messages, review rounds.
- [roadmap.md](roadmap.md): status, open work, exit criteria, open findings, release checklists.
- [research.md](research.md): facts to verify, related work, feature directions with the cost bound, visibility for one developer, where the tokens go, rejected approaches, performance techniques.
- [product.md](product.md): why Wye exists, its principles, its non-goals, and where it stands among alternatives.
