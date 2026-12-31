# Usage and cost

Each request that goes through Wye leaves one line in `~/.wye/usage.jsonl`, with its model, tokens and time, and none of its text. `wye report` adds the lines up:

```
$ wye report
3 requests in 1 session; outcomes: completed 3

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
- `cost` appears once the config has [prices](#adding-prices). A `+` behind it means that the true cost is higher, because the row has a request without a cost, or with [only part of it](#what-a-cost-leaves-out).
- `time model` adds up how long the requests took, and `time tools` how long Claude Code says its tools ran. Agents work in parallel, so either can be longer than you waited.

Most parts below the table appear only when there is something in them.

"By client" and "By upstream" split the same numbers by program and by [provider](providers.md), once there are two. "By client" is new in Wye 0.3. It lists a program under the name it gives itself, so your own app may appear as its SDK, such as `OpenAI`.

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

## Adding prices

`wye init` writes no prices, since a built-in table would be wrong the day a provider changes one. These are [Anthropic's](https://platform.claude.com/docs/en/about-claude/pricing) from December 30, 2026, in dollars per million tokens. Add them to `~/.wye/wye.toml`:

```toml ~/.wye/wye.toml
[pricing]
version = "anthropic-2026-12-30"  # any name; each line keeps it

[[pricing.prices]]
models = ["claude-opus-5-6", "claude-opus-5-5"]
input = "4.00"
output = "20.00"
cache_read = "0.20"
cache_write = "5.00"
cache_write_long = "8.00"

[[pricing.prices]]
models = ["claude-sonnet-5-6", "claude-sonnet-5-5"]
input = "2.00"
output = "10.00"
cache_read = "0.10"
cache_write = "2.50"
cache_write_long = "4.00"

[[pricing.prices]]
models = ["claude-fable-5-2"]
input = "8.00"
output = "40.00"
cache_read = "0.20"
cache_write = "10.00"
cache_write_long = "16.00"

[[pricing.prices]]
models = ["claude-haiku-5-5"]
input = "0.10"
output = "0.50"
cache_read = "0.01"
cache_write = "0.125"
cache_write_long = "0.20"

# Haiku 5.5 costs more when the prompt is longer than this.
[[pricing.prices.tiers]]
above_prompt_tokens = 100000
input = "0.50"
output = "2.50"
cache_read = "0.05"
cache_write = "0.625"
cache_write_long = "1.00"
```

Then run `wye start`, or `wye service restart` in Wye 0.2. Requests get a cost from then on, and earlier lines stay without one. [OpenAI's prices](https://developers.openai.com/api/docs/pricing) go in the same way.

`cache_write` is the price of writing to the cache for the usual time, which is five minutes at Anthropic and 30 at OpenAI. `cache_write_long` is for the longer one, an hour and 12 hours. In Wye 0.2, they are called `cache_write_5m` and `cache_write_1h`.

On a Claude plan, the cost is what the API would have charged for the same tokens, not something you pay.

This lists the models that still have no price:

```bash
jq -r 'select(.cost_status == "unknown" and .usage_status != "unknown"
  and .model) | .model' ~/.wye/usage.jsonl | sort | uniq -c
```

## What a cost leaves out

A cost covers tokens at the list prices you entered. When Wye can't price all of a request, the record says `partial` and the report adds a `+`:

- a Claude stream that broke off before its last usage numbers (a broken OpenAI stream has no cost at all)
- cache tokens without a price in the config
- web search and other tools the provider bills per use
- fast mode, and any service tier but the standard one
- US-only inference at Anthropic, which [costs 1.1 times as much](https://platform.claude.com/docs/en/manage-claude/data-residency#pricing)
- tokens that Anthropic only reports per iteration, which are those of compaction on its side, of the advisor tool, and of a model that refused before another answered

Wye 0.2 calls a cost complete when one of the last two is missing, or what OpenAI charges for writing to the cache, from GPT-5.6 on.

Wye can't see these, so a cost that looks complete can still be wrong:

- OpenAI's regional processing [adds 10%](https://developers.openai.com/api/docs/pricing) for models released since March 5, 2026
- OpenAI bills a shell in its own container by time
- Anthropic [doesn't bill some refusals](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/pricing) that come before any output, though it reports their tokens

## The log file

Wye keeps the log at `~/.wye/usage.jsonl`. At 64 MiB it rotates the log, which renames the file, for example to `usage-20261107T091500Z.jsonl`, and starts a new one. The report reads both. Wye never deletes a log, so remove old ones when you no longer want them. From 0.3 on, you can move or delete the current one too, and Wye starts a new one.

`wye serve --usage-log` names another file, or `-` to print the lines to its standard output, as the container image does. In Wye 0.2, `wye serve` always prints them unless you name a file. [Usage records](records.md) explains every field.
