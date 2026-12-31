# Roadmap

This page lists what I plan to build, what I know to be wrong or missing, and what I decided against. I have put no dates on anything, because they would be wrong. The [changelog](../CHANGELOG.md) says what each release brought.

## Next

I would like to build these in this order:

1. **A report of wasted tokens.** `wye report` should name the largest wastes, what each of them cost, and the setting or habit that avoids it. Candidates are conversations picked up again after their cache had expired, tool output that every later turn reads again, tools that are sent with each request and never called, and background requests on a large model. [The numbers behind this](#where-the-tokens-go) are below.
2. **A smaller model for small background requests.** You'd have to turn it on. Wye would decide from the headers and the size of a request, so copies of the gateway agree without talking. It would never touch the main conversation. A large background request stays as it is too, because it reads the main conversation's cache and each model has its own.
3. **Budgets that the provider holds.** Each team gets its own workspace and key at the provider, with a spending limit there, and Wye sends the team's requests to it. Before I build this, I need to know how strictly and how quickly each provider enforces its limit.
4. **Tests with the real services.** Claude Code with a claude.ai login is the only setup that has run against its provider so far. API keys, the other agents, Bedrock and Claude Platform on AWS each need a real session. They'd also show whether a provider ever bills a request it answered with a 429 or a 529. Failover assumes that none does.
5. **A limit on the price of one request.** A token is at least one byte of text, so the size of a request, the context window and the output limit give a price it can't exceed. That's a guard against a runaway request. The real price is often ten times lower, since most input comes from the cache.
6. **A Compose example**, and later a Helm chart.
7. **Vertex AI.** It wants the model in the URL and `anthropic_version` in the body, so Wye has to cut one field and add another.

## Smaller things

- In each record: the time to the first token, the provider's request id, a version of the config, and cache writes split by lifetime.
- Fuzzing for the parsers, which have property tests. It needs a nightly toolchain.
- Another place to build the Linux programs of a release. GitHub's Ubuntu 22.04 does it now and goes away on April 17, 2027. Programs built on the next one need a newer glibc and may not start on Ubuntu 22.04 or Debian 12.
- `stream_options.include_usage` for Chat Completions. Without it OpenAI sends no token counts in a stream, and I don't know yet which SDKs stumble over the extra message.
- A comparison of large requests to Anthropic over HTTP/1.1 and HTTP/2. Its servers let a request send 64 KB before they allow more, so HTTP/2 may be the slower one. `scripts/upload-latency.sh` measures it, and needs an API key but costs nothing.
- Benchmarks against current versions, LiteLLM's Rust gateway and Envoy AI Gateway, plus nginx to show what a proxy that does nothing costs. A separate machine for the load, to reach 10,000 streams, and a run of several hours.

## Known bugs

- When Anthropic is overloaded, Claude Code gets a 529 and tries again. If Wye moves the request to another organization instead, the provider can answer with a 403 about the thinking from earlier in the conversation, and Claude Code stops.
- With Chat Completions' `n`, one request can ask for several answers. The output limit then applies to each of them, and not to all of them together.
- A body sent in chunks with padded sizes takes 8 to 32 KB of memory for each piece that Wye holds, but counts as only 1 KB. To use this against a gateway, someone needs a token and gigabytes of upload.
- `wye-bench` leaves its gateways running when something kills only the benchmark.

## Limits I accept

I am leaving these as they are for now, for the reason given with each.

- A conversation stored at OpenAI breaks when a failover moves one of its turns, because the next turn goes back to a provider that doesn't have it. Wye would have to remember who answered, and it remembers nothing.
- Model permissions read the request's `model`. A model named deeper inside isn't checked, such as that of OpenAI's `image_generation` tool, or of Anthropic's `advisor` tool and `fallbacks`. Each provider has several such places, some of them inside the messages, so a list would need constant care.
- A streamed image, transcription or speech is in the log without its tokens, because each of these streams reports them in a form of its own.
- A client that reads very slowly keeps its stream, because the timeout starts over with every byte it takes. A minimum speed would also cut off people on slow phones. `max_concurrent_requests` limits how many can do it.
- An upload that stops halfway is reported as a timeout of the provider, after 10 minutes. If the provider had already answered, nothing ends it, and it keeps one of the gateway's connections until one side closes. A timer for uploads would run for every request and could end slow ones.
- Wye sends no pings over HTTP/2. If a network path dies without a sign, its requests wait for their timeouts. Some providers close connections that ping too often, so I'd have to try it with each.
- Each metric has room for 256 series, first come first served, so one client can fill the list of tools. (`wye.tokens` has room for 256 of each kind of token.) `wye.records.dropped` counts what didn't fit.

## Ideas

None of these is a promise. They would all run alongside the request or offline, and change nothing in it.

- One line for each prompt you typed, with the cost of everything it set off.
- `wye statusline`, which puts the same in Claude Code's status line.
- The reason why a cache broke. Comparing two requests of a session would show whether its tools, its system prompt or a message changed.
- A note when the same file is read twice, found by hashing pieces of a request.
- A count of keys that were sent to a model by accident, by kind and never with the key itself. It would only report them, because blocking would end the session.
- Signed records, each with the hash of the one before, so that a missing one shows.
- Answers to questions about the config, such as who can reach Opus.
- A second connection attempt when the first is slow, though never a second request.

## Decided against

Wye keeps nothing between requests, so copies of it never have to agree. That rules out a number of things, however they're built:

- Rate limits, quotas and budgets across requests. A database makes even one gateway something to back up. Counters that copies share either slow each request or let some through. A balance inside a token can be spent twice, on two copies.
- Caching answers, or remembering that a provider was slow.
- Getting certificates by itself, as Caddy does. Every copy would order its own, or they'd need a place to share one.
- Ending an agent's loop, or capping a session.

Others go against passing requests on as they are:

- Shortening or compressing prompts. One changed byte in a cached prompt turns reads into writes, and at Opus 5.5's prices those cost 25 to 40 times as much.
- Adding cache markers to requests that have none. The report of wasted tokens will name them instead.
- Repairing a broken stream by asking again. That can bill twice, and Claude Code retries by itself.
- Judging prompts to choose a model, or changing it in the middle of a conversation. The agent knows much better than Wye what it is doing.

## Before 1.0

Wye becomes 1.0 when all of this is true:

- Each API, provider and feature that the site names has passed a test against the real service.
- Every rule in [the design](architecture.md#rules) has a test that fails without it.
- Claims about saved money come with usage, prices and a measure of quality.
- There's a Compose example and a Helm chart, and neither needs a database.

## Where the tokens go

On November 1, 2026, I looked at 595 requests of three Claude Code sessions. All of them went to Opus 5.5 on a claude.ai plan, and I counted them at API prices:

| Part of the cost | Share |
|---|--:|
| Reading the cache | 43% |
| Writing the cache | 31% |
| Output | 18% |
| Input that wasn't cached | 7% |

Nearly all input came from the cache, and reading it was still the largest part, because the median request of a main conversation carried 400,000 tokens. Five requests that rebuilt a large conversation made up 19% of the cost. Four of them came after a break of 7 to 16 hours, when any cache has expired. Background requests were 15%, all on Opus, and most of them small.

It is a small sample of one person's work, so I wouldn't rely on the second digit.
