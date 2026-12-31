# How Wye works

This page follows a request through Wye and gives the reason for each step. Most of the design comes from two decisions.

The first is that Wye passes each provider's own API through. It doesn't translate, so a new field or a new kind of event works the day the provider ships it, and Wye [has nothing to catch up with](compare.md#what-it-doesnt-do).

The second is that it remembers nothing between requests. A decision uses the request, its token, the config, and the time. Copies of a gateway agree without talking to each other, any of them can take any request, and there's no database. In return, Wye can't count anything across requests, so it has no rate limits and no budgets ([more on that](roadmap.md#decided-against)).

## Terms

The code and the documentation use one name for each thing.

| Term | Meaning |
|---|---|
| Upstream | One account at a provider, an `[[upstreams]]` entry in the config |
| Route | The upstreams that speak one API. The OpenAI route has `openai`, the Anthropic route all others |
| Standby | An upstream that's used only for failover |
| Provider key | What Wye shows a provider |
| Gateway token | What a caller shows Wye. Its subject is the name that the log has for the caller |
| Model permissions | The models a request may use: the config's list, narrowed by the token |
| Alias | A name that the config maps to a model. A request names the requested model, and the served model runs |
| The hold | Reading a request until its `model` is known, before anything is sent |
| Kept body | What Wye keeps of a request so that it can send it again |
| Refusal | Wye turns a request down |
| Rejection | An upstream turns it down, in a way that proves it wasn't processed |
| Failover | Sending a rejected request to the next upstream |
| Cache affinity | Keeping a session on the upstream that has its prompt cache |
| Request class | What a request is for: `main`, `subagent`, `workflow`, `compaction`, `auxiliary` or `other` |
| Usage record | The line about one request in the usage log. Wye's own messages go to the message log |
| Upgrade issue | Something in a request that a newer model would reject |

## The path of a request

`gateway-core` makes every decision and opens no socket. `wye` reads the sockets, hands over bytes and headers, and acts on the answer. In order, with files from `crates/wye/src` unless they say otherwise:

1. `server.rs` accepts the connection and hands the request to the gateway that the config has made. When the config changes, `cli/serve/config_files.rs` makes another one, which gets the requests from then on.
2. `gateway.rs` looks at the path. `api.rs` in `gateway-core` lists the endpoints that Wye knows, and [any other](#what-wye-doesnt-read) under `/v1` goes on unread. Clients disagree about who adds the `/v1`, so any number of them at the start will do, and the provider gets exactly one. Health checks, the config's model list and Claude Code's warm-up request are answered here.
3. `auth.rs` checks the token. Without `[auth]`, a request that a web page could have sent is refused instead.
4. `gateway/forward.rs` takes one of the `max_concurrent_requests` places, which the request keeps until its answer ends.
5. `gateway/admit.rs` refuses a body that is declared too long, holds one if something needs its model, then applies aliases, model permissions and the output limit.
6. `route.rs` in `gateway-core` ranks the upstreams that serve the model.
7. `upstream.rs` sends the request, and `failover.rs` keeps it ready for the next upstream.
8. `usage_log/observed.rs` wraps the answer. It passes on each piece as it arrives, reads the token counts on the way, and writes one record when it's dropped, however the request ended.

## The body of a request

A body streams through without being read, unless something needs its model. That can be a list of models, an output limit, an alias, a `model_prefix`, or [Vertex AI](#what-differs-between-providers). Then Wye holds the request until it has seen the top-level `model`. Claude Code, Codex and the SDKs send that first, so it's usually one piece.

All held bodies together may take twice `max_request_body_bytes`, so that a single request with its model at the end still fits. Beyond that, a request gets an overload error. One that sends nothing for 60 seconds while it's held, or takes 5 minutes, gets a 408.

### Reading what the provider will read

A check is worth nothing if the provider then reads a different model from the same bytes. The scanner is strict for that reason:

- JSON allows a key twice, and the last one often wins. So Wye reads on after the hold, and cancels the request at the provider when a second `model` turns up. It does this only under model permissions or an output limit. Without them, a second `model` gets around nothing.
- `model` and the keys next to it can't be written with escapes. Upper and lower case count as the same, because some decoders treat them so.
- Compressed bodies, and any character set but UTF-8, get a 415.
- Bytes that can't occur in JSON are refused.

It's a scanner and doesn't check the whole grammar. A missing comma gets through, for example, so a provider that accepts broken JSON could still see something else. I know of none.

An output limit works the same way. Wye reads `max_tokens`, `max_output_tokens` or `max_completion_tokens`, whichever the API uses. If the field comes after the hold and is too high, the request is cancelled before the provider has all of it. On the OpenAI APIs a missing field means the model's maximum, so under a limit it's refused.

### What Wye changes

Everything else is passed on byte for byte. Adding to this list is a design decision.

- `model`, for an alias or a provider's `model_prefix`. The new name replaces the old one in place, and `content-length` follows. For Vertex AI, the name moves to the address and `anthropic_version` takes its place.
- The address, `host`, and headers that concern only one connection.
- `accept-encoding` becomes `identity`. Anthropic would otherwise answer with Brotli, which hides the token counts. An answer gets 10 to 30 KB larger that way. Unpacking a copy would cost about as much CPU per event as everything else together.
- The credential. With a provider key, Wye puts it in place of the caller's, and a provider without a key gets no credential. It also drops the headers that choose who pays, adds the config's `workspace_id`, and takes the headers that name your account out of the answer.
- Cookies, and what a proxy in front of Wye adds about the caller, are dropped too with a provider key. `is_proxys` in `upstream.rs` lists the names.

### What Wye doesn't read

What one request stores under `/v1/files` or `/v1/batches`, a later one looks for. So every request to an endpoint that Wye doesn't know goes to the same upstream, at any size and without failover. With `[auth]` it gets a 404 instead, because one caller could list or delete what another has stored in the shared account.

A form, such as a recording to transcribe, isn't read either, so under model permissions it gets a 403.

## Choosing an upstream

An upstream that lists `models` serves those, and one without a list serves what no other lists. A standby's list only says what it can stand in for, and takes nothing from the others.

A prompt cache belongs to one account, and with Claude, reading it costs a tenth of the normal price or less. So a session should stay where its cache is.

`route.rs` uses weighted rendezvous hashing. Each upstream gets a score from a hash of its id and the session's, adjusted by its weight, and the highest score wins. Every copy of the gateway arrives at the same upstream. A new upstream takes over only the sessions it wins, and the order in the config matters only among standbys. Without a session id the token's subject takes its place, and without either, all requests go to the same upstream.

A test pins the results for fixed ids. A different hash would move every session at once during a rolling update, and each would pay for its cache again.

A weight counts sessions, so one busy session can still use up one account.

## Failover

If the first upstream processed a request and Wye sends it to another, you pay twice. So Wye moves on only when something proves that it wasn't processed:

- a 429 or a 529
- no connection, or one that broke before the whole request was delivered
- an HTTP/2 stream that the upstream turned down with `REFUSED_STREAM`, which [the standard](https://www.rfc-editor.org/rfc/rfc9113#section-8.7) calls safe to repeat

After a 5xx, a timeout, or a connection lost once the request was complete, nobody knows. The client gets the error then, and also when an answer breaks after its first byte. Wye never repeats a request at the same upstream, because Claude Code and the SDKs do that already.

The next upstream is the second in the ranking, and standbys come last. The session's next turn goes back to the first, where its cache is.

To be able to send a body again, Wye keeps the pieces it has sent, up to 8 MiB for a request and 256 MiB for all of them. They're shared with the connection and not copied. An upstream can reject a request that's still being uploaded. The next upstream then gets the kept pieces, followed by the rest as it arrives. Larger requests are sent without a second chance.

## Connections to a provider

hyper's pool opens one HTTP/2 connection to a host, and all its streams share a lock. With many streams, that lock cost more than everything else together. `upstream/pool.rs` has 64 pools instead and picks the one with the fewest streams, so someone who sends one request after another still uses a single connection. With 256 pools, the connections cost more CPU than the waiting did.

A laptop that sleeps loses its connections without noticing, because the clock that measures idle time stops as well. The next request would go out on a dead connection, and on a Mac that slept for ten minutes, it would fail after about 17 seconds. `upstream/clock.rs` compares two clocks once a second to detect the sleep, and then opens new ones.

Each stream may have 256 KiB on its way, and the connection as much as HTTP/2 allows. With hyper's defaults, three clients that stopped reading were enough to block every other stream on the same connection.

## The answer

Wye asks the provider for the next piece once the client has taken the last. When a client leaves, the request is cancelled at the provider.

The token counts are in a different place for each API, and each has its own scanner with a fixed amount of memory. Something that doesn't fit makes the count `unknown`, and the answer goes on.

- Messages streams report at the start and at the end, so one that was cut off still has some counts.
- Responses streams report only in their last event, which repeats the whole answer and can be megabytes long.
- Chat Completions streams report at the end, if the request asked for it.
- JSON answers have the counts after the text.

Wye adds something of its own in one case. If a Messages stream breaks between two events, it ends with an `overloaded_error` event, as Anthropic's own streams do, and clients try again. On the OpenAI APIs the stream just ends, which their clients recognize.

The record goes through a queue to one task that computes the cost, adds to the metrics, writes the log and exports to OpenTelemetry. If it can't keep up, records are dropped and counted, and no stream waits.

## Errors and timeouts

Wye's own errors have the format of the API, because clients decide from them whether to try again. An overload is a 529 on Messages and a 503 on the OpenAI APIs, each with `retry-after: 1`. A provider's error is passed on word for word, since Claude Code even looks at the wording.

Besides those of a held body there are six timeouts, and none for a request as a whole, because a long answer isn't an error:

- 10 seconds to connect, encryption included
- 10 minutes until the answer starts, since an answer that isn't streamed sends nothing until it's complete
- 2 minutes of silence in a stream, during which a working one would have sent a `ping`
- 60 seconds in which a client takes nothing
- 2 seconds of silence from a client still uploading after an early answer, such as a 413, and 30 in all, because closing at once would cost it the answer
- 620 seconds for a client to send the headers of its next request, so that a load balancer closes idle connections before Wye does

## Tokens

A token that `wye token` makes is 160 random bits, and the config has its SHA-256. Wye hashes what a caller sends and looks the hash up. A fast hash will do, because nobody can guess 160 random bits, and the hash itself lets nobody in.

I gave up signed tokens after version 0.2, because nothing can end one early.

The tokens of identity providers are JWTs, and one strict parser reads them. The config decides the algorithm and the token has no say. That closes the usual holes, such as `alg: none`, or a public key used as a shared secret.

- The token's `iss` picks the issuer, and its `kid` one of that issuer's keys. No other claim counts until the signature has been verified.
- Verifying takes 23 µs with RS256 and 53 µs with ES256 or EdDSA on my laptop. Wye does it for every request, so nothing has to remember who was let in.
- Wye reads an issuer's keys when it starts and every five minutes, never because of a request. Otherwise a token with a made-up `kid` could make it ask. While the issuer is down, the old keys count.

### Without tokens

Wye listens only on the local machine then, and whoever reaches the port may use it. That could be a web page you have open, because a page can make its own name point to `127.0.0.1`. So a request is refused if its `Host` isn't `localhost` or a loopback address, if it has an `Origin`, or if `Sec-Fetch-Site` says that it comes from a page. Browsers send these, while Claude Code, Codex and the SDKs don't.

## Costs

Prices are whole pico-dollars per token, so $0.10 for a million tokens is 100,000, and no floating point is involved. Prices in the config come before the ones built in. The price is that of the model the provider says it ran, not of the one requested.

If a request used something without a price, such as a tool billed by use, its cost is `partial`. Without any price or count it's `unknown`.

## What the clients expect

### Claude Code

These come from its [guide for gateways](https://code.claude.com/docs/en/llm-gateway-protocol), which changes with the client. Tests hold them.

- Its URL ends in `?beta=true`, and the query string is passed on.
- All `anthropic-*` headers and body fields stay as they are. A beta header belongs to a field, and dropping one of the two breaks the next release.
- So do `retry-after`, `x-should-retry` and the rate limit headers in an answer. Claude Code stops trying if `retry-after` is over 60.
- Every event is passed on, `ping` included. A stream that ends before `message_stop` counts as broken.
- The first block of `system` names the client, and Anthropic removes it by its position. Nothing may go in front of it.
- `HEAD /api/hello` gets an empty 200, without a token.
- Headers name the session, the subagent, the class of the request and the time that tools took. Wye reads them for the record. They're whatever the client sent, so they're limited in size and never decide about access.

### Codex

From its source, at `970111f`:

- Its built-in provider tries a WebSocket first, as OpenCode does. After a 426 it goes on over HTTP at once, and after a 404 it would try six more times. `wye run codex` defines a provider that doesn't try.
- It sends the whole conversation each time and no `previous_response_id`, so any upstream can answer.
- `thread-id` and `x-openai-subagent` name its subagents.
- It tries again after a 5xx and never after a 429.

### Other agents

Most [other agents](coding-agents.md#what-the-log-says) name their session in a header of their own. `usage_log/agent.rs` lists these headers, and Wye looks for all of them on every API. The first that has a value counts. For a subagent of OpenCode or Kilo Code that's `x-parent-session-id`, the session that started it. Copilot CLI has its session only in the body, as `prompt_cache_key`, and Wye would have to hold back a request to find it.

Several agents first ask for paths that Wye doesn't have, such as `/props` or `/api/tags`, and go on after the 404.

## What differs between providers

The enum `config::Provider` holds it, and `naming.rs` writes a model as each one wants it. Anthropic and Bedrock take a key as `x-api-key`, the others as `Authorization`. Access tokens always go as `Authorization`, because Anthropic and Google look for them nowhere else.

If a name for Bedrock doesn't begin with `claude-`, Wye takes it for one of Bedrock's own and leaves it alone.

Vertex AI reads from the address which model runs and whether to stream the answer. Claude Code writes `stream` at the end of a request, so Wye holds all of it. With Vertex AI in the config, that applies to every request on the Anthropic API.

## The upgrade check

`upgrade.rs` has a table of what each Claude model rejects, with the page of Anthropic's docs that says so. If the config asks for it, Wye reads the few fields that the table names while a request passes through, and only reports. `sample_percent` limits this to a share of the sessions. A hash of the session id decides which, so copies of the gateway choose the same ones.

## Limits

You set `max_concurrent_requests` and `max_request_body_bytes`, and the others follow from those or are fixed, so that no two settings contradict each other. Open connections are limited to twice the number of requests, for the idle ones that clients keep. A client's connection takes a file descriptor and so does the provider's, which is why a full gateway needs about four times `max_concurrent_requests` open files.

A client's connection has a 32 KiB buffer to read, which also limits its headers, and 128 KiB to send. Every fixed limit is a constant with its reason next to it.

## Rules

Every change has to keep these. One [known bug](roadmap.md#known-bugs) breaks the second in a rare case.

1. An answer is never collected before it's passed on.
2. Memory stays bounded, however slow a client is or however large a request.
3. When a client leaves, its request frees what it held and is cancelled at the provider.
4. Wye changes only what's [listed above](#what-wye-changes), and never raises a limit that a caller has set.
5. Failover repeats only a request that was rejected, and never after the first byte of an answer.
6. The token and the model are checked before the provider hears of a request. If a later part of the body breaks a rule, the provider never gets the whole request.
7. No decision depends on another request, except that the gateway as a whole has limits.
8. Counting tokens never changes or delays an answer.
9. Only the config says where requests go, and only the environment through which proxy.
10. Prompts, keys and tokens never appear in an answer, a record or telemetry.
11. `wye explain` says what the gateway would do, because both call the same functions.

Wye can't promise that a request runs or is billed exactly once. Only the provider could.

## What was tried

Over plain HTTP, nearly all of Wye's time goes to system calls. Over TLS, the largest part is one write per event to each client, then reading from the provider and waiting for the lock of an HTTP/2 connection. Most of the memory of a stream is hyper's buffers for the client's connection.

Two things helped besides what the sections above explain:

- Fixed buffers per client. With 16 KiB to read, uploads took far more CPU. Left alone, the kernel gives 4 MiB to a client that doesn't read.
- `memchr` to find fields. A loop over bytes put CPU per MB over [the gate's](../CONTRIBUTING.md#the-gate) limit.

These didn't:

- mimalloc took more memory and more CPU per MB.
- Copying a request's kept pieces into one buffer saved allocations and cost CPU and memory.
- Hashing the parts of a prompt, to say later which one broke the cache, took a request like Claude Code's from 0.52 to 1.19 ms of CPU per MB, and nothing read the hashes.
- Thin LTO saved a few percent of CPU, made rebuilds slower and the binary no smaller.
- Opening connections ahead of time helps little. The first requests of a new process take 2.3 ms longer, mostly because the code runs for the first time.

A smaller binary is undecided. Fat LTO makes it 7.1 MB instead of 10.2 and saves about 5% of CPU, and one codegen unit makes it 7.6 MB and saves 2%. With either, events got slower in one of two comparisons, and the gate would take one to four minutes longer.

The measurements behind these are in `git log -p -- docs/research.md`.
