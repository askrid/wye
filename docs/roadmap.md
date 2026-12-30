# Roadmap

What I plan to build, what I know is wrong or missing, and what I've decided against. What each release brought is in the [changelog](../CHANGELOG.md).

## Next

In this order:

1. **Any agent.** Wye passes on [every agent's requests](coding-agents.md), but it knows which session they belong to only from Claude Code and Codex. OpenCode, Crush, Goose and others say it as well, each in a header of its own, and Wye should read those. The address should work with and without `/v1`, so that it's the same for all of them.
2. **A report of wasted tokens.** `wye report` should name what cost the most and price a fix for it. Candidates are conversations picked up again after their cache had expired, tool output that every later turn reads again, tools that are sent with each request and never called, and background requests on a large model. [The numbers behind this](#where-the-tokens-go) are below.
3. **A smaller model for small background requests.** You'd have to turn it on. Wye would decide from the headers and the size of a request, so copies of the gateway agree without talking. It would never touch the main conversation. A large background request stays as it is too, because it reads the main conversation's cache and each model has its own.
4. **Budgets that the provider holds.** Each team gets its own workspace and key at the provider, with a spending limit there, and Wye sends the team's requests to it. Before I build this, I need to know how strictly and how quickly each provider enforces its limit.
5. **Tests with the real services.** Claude Code with a claude.ai login is the only setup that has run against its provider so far. API keys, the other agents, Bedrock and Claude Platform on AWS each need a real session. They'd also show whether a provider ever bills a request it answered with a 429 or a 529. Failover assumes that none does.
6. **A limit on the price of one request.** A token is at least one byte of text, so the size of a request, the context window and the output limit give a price it can't exceed. That's a guard against a runaway request. The real price is often ten times lower, since most input comes from the cache.
7. **A Compose example**, and later a Helm chart.
8. **Tokens you can narrow yourself.** From your own token you'd make one for a CI job or a subagent, with fewer models and a shorter life, without asking anyone.
9. **Vertex AI, and AWS credentials** in place of Bedrock keys.

## Smaller things

- A list of tokens to refuse, so that someone who leaves doesn't keep access until their token expires.
- In each record: the time to the first token, the provider's request id, a version of the config, and cache writes split by lifetime.
- `wye report` by person and by model, with prices applied to older logs too.
- Reading a provider's key file again when it changes. Claude Platform on AWS has keys that last 12 hours.
- Skipping a provider that doesn't serve the requested model.
- Bedrock's other endpoint, `bedrock-runtime`. AWS [recommends it](https://docs.aws.amazon.com/bedrock/latest/userguide/endpoints.html) for new applications and has Opus 5.6, Sonnet 5.6 and Fable 5.2 only there. Their names begin with `us.` or `global.`, and Wye can only put `anthropic.` in front of a model.
- Fuzzing for the parsers, which have property tests. It needs a nightly toolchain.
- `stream_options.include_usage` for Chat Completions. Without it OpenAI sends no token counts in a stream, and I don't know yet which SDKs stumble over the extra message.
- Benchmarks against current versions, LiteLLM's Rust gateway and Envoy AI Gateway, plus nginx to show what a proxy that does nothing costs. A separate machine for the load, to reach 10,000 streams, and a run of several hours.

## Known bugs

- With three or more providers on one API, a request can reach two of them: the first rejects it, the connection to the second breaks after it was sent, and it goes to the third. With two that can't happen.
- After one failed write, such as on a full disk, the usage log gets nothing more until a restart. Only the metric `wye.records.dropped` shows it.
- When Anthropic is overloaded, Claude Code gets a 529 and tries again. If Wye moves the request to another organization instead, it can come back with a 403 about the conversation's earlier thinking, and Claude Code stops.
- `wye policy-diff` doesn't compare aliases, prices, `workspace_id`, `[telemetry]` and several other settings. It lists a new `base_url`, but exits with 0 as if nobody could do more.
- Chat Completions' `n` asks for several answers, and each may be as long as the output limit.
- A body sent in chunks with padded sizes takes 8 to 32 KB for each piece that Wye holds, and counts as 1 KB. It takes someone with a token and gigabytes of upload.
- `wye claude` starts Claude Code even when the token in `WYE_TOKEN` has expired.
- `wye service uninstall` takes any failure of `launchctl bootout` as "wasn't running".
- `wye-bench` leaves its gateways running when something kills only the benchmark.
- On Linux, `scripts/check.sh` and `scripts/bench.sh` start themselves over forever, and so does the benchmark of a pull request on GitHub. `scripts/machine-lock.sh` finds no `lockf` there and runs the command without saying that it has been asked.

## Limits I accept

Each of these has a reason that weighs more than the gap, as far as I can tell now.

- A conversation stored at OpenAI breaks when a failover moves one of its turns, because the next turn goes back to a provider that doesn't have it. Wye would have to remember who answered, and it remembers nothing.
- Model permissions read the request's `model`. A model named deeper inside isn't checked, such as that of OpenAI's `image_generation` tool, or of Anthropic's `advisor` tool and `fallbacks`. Each provider has its own, so a list would need constant care.
- A client that reads very slowly keeps its stream, because the timeout starts over with every byte it takes. A minimum speed would also cut off people on slow phones. `max_concurrent_requests` limits how many can do it.
- An upload that stops halfway is reported as a timeout of the provider, after 10 minutes. A timer for uploads would run for every request and could end slow ones.
- Wye sends no pings over HTTP/2. If a network path dies without a sign, its requests wait for their timeouts. Some providers close connections that ping too often, so I'd have to try it with each.
- Each OpenTelemetry metric has room for 256 series, first come first served, so one client can fill the list of tools. `wye.records.dropped` counts what didn't fit.

## Ideas

None of these is a promise. They'd all run beside the request or offline, and change nothing in it.

- **What a prompt cost.** One line for each thing you typed, with everything it set off.
- **`wye statusline`**, which puts the same in Claude Code's status line.
- **Why the cache broke.** Records can already hold hashes of the tools, the system prompt and the messages. Comparing two requests would show which of them changed.
- **The same file read twice**, found by hashing pieces of a request.
- **Keys sent to a model by accident.** A count per kind, never the key. It would only report. Blocking would end the session.
- **Signed records**, each with the hash of the one before, so that a missing one shows.
- **Questions about the config**, such as who can reach Opus.
- **A second connection attempt** when the first is slow, though never a second request.

## Decided against

Wye keeps nothing between requests, so copies of it never have to agree. That rules out a number of things, however they're built:

- Rate limits, quotas and budgets across requests. A database makes even one gateway something to back up. Counters that copies share either slow each request or let some through. A balance inside a token can be spent twice, on two copies.
- Caching answers, or remembering that a provider was slow.
- Ending an agent's loop, or capping a session.

Others go against passing requests on as they are:

- Shortening or compressing prompts. One changed byte in a cached prompt turns reads into writes, and at Opus 5.5's prices those cost 25 to 40 times as much.
- Adding cache markers to requests that have none. The report of wasted tokens will name them instead.
- Repairing a broken stream by asking again. That can bill twice, and Claude Code retries by itself.
- Judging prompts to choose a model, or changing it in the middle of a conversation. The agent knows better what it's doing.

## Before 1.0

- Each API, provider and feature that the site names has passed a test against the real service.
- Every rule in [the design](architecture.md#rules) has a test that fails without it.
- Claims about saved money come with usage, prices and a measure of quality.
- There's a Compose example and a Helm chart, and neither needs a database.

## Where the tokens go

Measured on November 1, 2026 in 595 requests of three Claude Code sessions, all with Opus 5.5 on a claude.ai plan, at API prices:

| Part of the cost | Share |
|---|--:|
| Reading the cache | 43% |
| Writing the cache | 31% |
| Output | 18% |
| Input that wasn't cached | 7% |

Nearly all input came from the cache, and reading it was still the largest part, because the median request of a main conversation carried 400,000 tokens. Five requests that rebuilt a large conversation made up 19% of the cost. Four of them came after a break of 7 to 16 hours, when any cache has expired. Background requests were 15%, all on Opus, and most of them small.

It's a small sample from one kind of work. Yours will differ.
