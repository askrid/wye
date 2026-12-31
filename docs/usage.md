# Usage and cost

Each request that goes through Wye leaves one line in `~/.wye/usage.jsonl`, with its model, tokens and time, and none of its text. `wye report` adds the lines up:

```
$ wye report
3 requests in 1 session; outcomes: completed 3
prices: list-2026-12-31

By request class
                                      cache  cache                   time  time
  class           reqs  input output   read  write    hit      cost model tools
  all                3     36    114   149K   4.6K  97.0%   $0.0553   14s  1.8s
  main               3     36    114   149K   4.6K  97.0%   $0.0553   14s  1.8s
...
```

`wye report --since 7d` covers the last week, and `--since 2026-12-01` everything since that day began in UTC. To read other logs, name the files, or pipe them in with `cat replica-*.jsonl | wye report -`.

## Reading the report

- `class` is what the agent says a request was for. `main` is your conversation, `subagent` and `workflow` are agents it started, `compaction` is the summary that shortens a long conversation, and `auxiliary` is side work such as session titles. Claude Code and Codex say it for every request. Those of [other agents](coding-agents.md#what-the-log-says) and of SDKs are mostly `(unclassified)`. If no request has a class, the table is only the total.
- `cache read` counts prompt tokens the provider still had in its cache, and `cache write` the ones it stored for the next request. `input` is the rest of the prompt.
- `hit` is the share of the prompt that came from the cache.
- `cost` is what the API charges for these tokens, by [the list of prices](#prices) named at the top. If some requests have no cost, such as those to a model that isn't on the list, that line says how many. A `+` means that the row has such a request, or one with [only part of its cost](#what-a-cost-leaves-out).
- `time model` adds up how long the requests took, and `time tools` how long Claude Code says its tools ran. Agents work in parallel, so either can be longer than you waited.

Most parts below the table appear only when there is something in them.

"By model", "By caller", "By client" and "By upstream" split the same numbers further, each once there are two. A caller is the name in a [token](tokens.md). A client is a program, under the name it gives itself, so your own app may appear as its SDK, such as `OpenAI`. An upstream is a [provider](providers.md). Of these tables, Wye 0.2 has only the last.

"Failovers" counts how often a provider [didn't take a request](providers.md), and "Upgrade issues" the requests that [the model you plan to move to](models.md) would reject.

"Top tools", "Top sessions" and "Top prompts" each list ten. The ids are the agent's own, cut short. A prompt's row includes the subagents it started, and only Claude Code sends prompt ids.

## Cache misses

An agent sends the whole conversation with every request, and the provider reads most of it from its cache. When the cache is gone, all of it is processed and stored again. With Opus 5.6 on a Claude plan that costs 40 times as much as reading it, and it [counts toward your limits](https://code.claude.com/docs/en/costs#why-usage-climbs-in-a-long-session).

A miss is a request that writes to the cache and reads nothing from it. The report counts misses by reason, with the tokens they wrote:

| Reason | What happened |
|---|---|
| `start of a session`, `start of a subagent` | The first request had nothing to read yet |
| `compaction`, `after a compaction` | The conversation was shortened, so what the provider had stored no longer fits |
| `after a pause` | The conversation had sent nothing for five minutes or longer, so its cache may have expired |
| `another model` | The conversation's first request to this model. Each model has a cache of its own |
| `no session id` | The program doesn't say which conversation the request belongs to |
| `unexplained` | Nothing in the log explains it. Claude Code's docs list [what else empties the cache](https://code.claude.com/docs/en/prompt-caching#actions-that-invalidate-the-cache) |

Claude Code keeps a main conversation in the cache for an hour on a Claude plan and for five minutes with an API key, where [a setting](https://code.claude.com/docs/en/prompt-caching#choose-the-ttl-yourself) makes it an hour too. Subagents have five minutes on both.

For the 102 requests in the README, I counted those of class `main` that came more than an hour after the last `main` request of their session and read nothing from the cache. The log covers October 30 to December 27, 2026.

This lists the ten largest misses that are neither a start nor a compaction, with the session and the time in UTC:

```bash
jq -sr 'map(select(.cache_creation_input_tokens > 0))
  | group_by([.session_id, .agent_id])[]
  | sort_by(.unix_ms)[1:][]  # without the first request of each
  | select(.cache_miss == "unexplained")
  | [.cache_creation_input_tokens, .session_id,
     (.unix_ms / 1000 | todate)]
  | @tsv' ~/.wye/usage.jsonl | sort -rn | head
```

Wye 0.2 calls a pause and another model unexplained too.

## Prices

Wye knows what Anthropic and OpenAI charge for text and embeddings. I copied the prices from [Anthropic's page](https://platform.claude.com/docs/en/about-claude/pricing) and [OpenAI's](https://developers.openai.com/api/docs/pricing) on December 31, 2026, and the report names [the list](../crates/gateway-core/src/pricing/list.txt) by that day, `list-2026-12-31`. It comes with the program. For a model or a price that is newer, update Wye or enter the price yourself.

On a Claude or ChatGPT plan, the cost is what the API would have charged for the same tokens, not something you pay.

Prices of your own go in the config, and Wye uses them before the ones it knows. You need them for a discount, for Bedrock and Vertex AI, where [AWS](https://aws.amazon.com/bedrock/pricing/) and [Google](https://cloud.google.com/vertex-ai/generative-ai/pricing#claude-models) set the prices, and for the models of any other provider:

```toml ~/.wye/wye.toml
[pricing]
version = "our-discount-2027"  # any name; each record keeps it

[[pricing.prices]]
models = ["claude-opus-5-6"]
input = "3.40"
output = "17.00"
cache_read = "0.17"
cache_write = "4.25"
cache_write_long = "6.80"
```

These are dollars per million tokens. `cache_write` is the price of writing to the cache for the usual time, which is five minutes at Anthropic and 30 at OpenAI. `cache_write_long` is the price for the longer time, an hour at Anthropic and 12 hours at OpenAI. The name of a model covers its dated versions too, such as `claude-haiku-4-5-20251001`. [The configuration](config.md) also has prices for some providers only, and others for long prompts.

A request gets its cost when it ends. New prices count from then on, and earlier lines stay as they are.

Wye 0.2 knows no prices, so all of them have to be in the config. It calls the last two `cache_write_5m` and `cache_write_1h`.

## What a cost leaves out

A cost covers tokens at list prices. When Wye can't price all of a request, the record says `partial` and the report adds a `+`:

- a Claude stream that broke off before its last usage numbers (a broken OpenAI stream has no cost at all)
- cache tokens without a price
- web search and other tools the provider bills per use
- fast mode, and any service tier but the standard one (OpenAI's flex tier costs half, so there the true cost is lower)
- US-only inference at Anthropic, which [costs 1.1 times as much](https://platform.claude.com/docs/en/manage-claude/data-residency#pricing)
- tokens that Anthropic only reports per iteration, which are those of compaction on its side, of the advisor tool, and of a model that refused before another answered

Wye 0.2 leaves out the last two as well, and what OpenAI charges for writing to the cache from GPT-5.6 on, but still calls such a cost complete.

Wye can't see these, so a cost that looks complete can still be wrong:

- OpenAI's regional processing [adds 10%](https://developers.openai.com/api/docs/pricing) for models released since March 5, 2026
- OpenAI bills a shell in its own container by time
- another service behind a [`base_url`](providers.md) can charge something else for the same model
- Anthropic [doesn't bill some refusals](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/pricing) that come before any output, though it reports their tokens

These have no cost in the log:

- images and sound, which have several prices, such as one for the words in a prompt and another for the pictures (the log has their tokens if the provider reports them)
- batches, videos and fine-tuning, which the provider bills some time after the request that started them, so the report can't add a `+` for them either

## Time to the first token

From Wye 0.3 on, the log also says how long it took until a streamed answer brought its first text, thinking or tool call. This prints the median for each provider and model, in milliseconds:

```bash
jq -sr 'map(select(.first_token_ms)) | group_by([.upstream, .model])[]
  | [.[0].upstream, .[0].model,
     (map(.first_token_ms) | sort[length / 2 | floor])]
  | @tsv' ~/.wye/usage.jsonl
```

Claude models from 4.7 on [don't show their thinking](https://platform.claude.com/docs/en/build-with-claude/streaming#thinking-delta) unless the program asks for it. Their first token then comes after the thinking, so the time includes it.

## The log file

Wye keeps the log at `~/.wye/usage.jsonl`. At 64 MiB it rotates the log, which renames the file, for example to `usage-20261107T091500Z.jsonl`, and starts a new one. The report reads both. Wye never deletes a log, so remove old ones when you no longer want them. From 0.3 on, you can move or delete the current one too, and Wye starts a new one.

`wye serve --usage-log` names another file, or `-` to print the lines to its standard output, as the container image does. In Wye 0.2, `wye serve` always prints them unless you name a file. [Usage records](records.md) explains every field.
