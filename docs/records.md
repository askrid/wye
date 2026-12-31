# Usage records

Wye writes one line of JSON for each request, when the answer has ended. This one is spread over many lines so that it is easier to read:

```json
{
  "event": "request",
  "v": 3,
  "unix_ms": 1798565751195,
  "endpoint": "/v1/messages",
  "status": 200,
  "outcome": "completed",
  "duration_ms": 4163.01,
  "response_headers_ms": 624.94,
  "first_token_ms": 1180.2,
  "upstream": "aws",
  "client": "claude-cli/2.1.358",
  "session_id": "7f2c4a10-8e1b-4d3a-9c55-2b6e0d1f9a33",
  "request_class": "subagent",
  "agent_type": "Explore",
  "agent_id": "a81bc81b",
  "prompt_id": "0b0f2d3e-11d2-4c1e-9a60-5a1f6f0a2c77",
  "tool_durations": [{ "name": "Grep", "ms": 31 }],
  "model": "claude-opus-5-6",
  "usage_status": "complete",
  "input_tokens": 12,
  "output_tokens": 238,
  "cache_creation_input_tokens": 1530,
  "cache_read_input_tokens": 48210,
  "cost_usd": "0.02669",
  "cost_status": "complete",
  "pricing_version": "list-2026-12-31",
  "tool_calls": { "Bash": 1 },
  "failovers": [{ "upstream": "anthropic", "reason": "429" }]
}
```

A field that has nothing to say is left out. No record has a prompt, an answer or a key in it.

## The request

| Field | Meaning |
|---|---|
| `event` | `request`. Two others can come when the gateway stops, `usage_log_dropped` and `otlp_dropped`, with the number of `records` that were lost |
| `v` | The version of this format, now 3. It goes up when a field is renamed or changes its meaning, but not when a field is added |
| `unix_ms` | When the answer ended, in milliseconds since 1970 |
| `endpoint` | The path, such as `/v1/messages`. For one that isn't [in this table](apps.md#what-goes-through) it's `/v1/*`, because such a path can have the id of a file in it |
| `status` | The HTTP status the caller got, or 499 if the caller left before there was one |
| `outcome` | [How it ended](#outcomes) |
| `upstream_error`, `h2_error_code` | [Why the provider failed](errors.md#when-a-provider-fails) |
| `duration_ms` | How long it took, to the end of the answer |
| `response_headers_ms` | How long until the answer began |
| `first_token_ms` | From Wye 0.3 on, how long until the [first token](usage.md#time-to-the-first-token) of a streamed answer |
| `upstream` | The `id` of the upstream that answered, or of the last one tried |
| `failovers` | The upstreams that didn't take the request before, and why |
| `subject` | Whose token it was |
| `client` | From Wye 0.3 on, the program, by the name it gives itself in `User-Agent`. It can claim any name |
| `session_id` | The session, if the agent [sends its id](coding-agents.md#what-the-log-says) |

## Outcomes

| Outcome | What happened |
|---|---|
| `completed` | The provider answered in full, also if that was an error such as 429 |
| `truncated` | The answer broke off |
| `cancelled` | The caller left before the end |
| `refused` | Wye refused the request, or had too many at once |
| `upstream_error` | The provider couldn't be reached or didn't answer, and the caller got a 502 or 504 |

## Model, tokens and cost

| Field | Meaning |
|---|---|
| `model` | The model that ran, as the provider names it |
| `requested_model` | [The name](models.md) the caller asked for, if the config gave it a model |
| `input_tokens` | Prompt tokens that didn't come from the cache or go into it |
| `cache_read_input_tokens`, `cache_creation_input_tokens` | Prompt tokens read from the cache, and written to it |
| `output_tokens` | What the model wrote, its thinking included |
| `usage_status` | `complete`, `partial` if the stream broke off first, `unknown` if Wye found no numbers, or `none` where it expects none, as in an error or a list of files |
| `cost_usd` | The cost, as an exact decimal |
| `cost_status` | `complete`, `partial` if Wye [couldn't price all of it](usage.md#what-a-cost-leaves-out), or `unknown`, such as for a model without a price. If `usage_status` is `none`, this field is left out |
| `pricing_version` | The [list of prices](usage.md#prices) it was counted with |

OpenAI counts both as part of the input. Wye subtracts them, so the fields mean the same for both providers. Wye 0.2 doesn't know OpenAI's cache writes and leaves them in `input_tokens`.

## Tools, cache and checks

| Field | Meaning |
|---|---|
| `tool_calls` | Tools the answer calls, and how often |
| `cache_miss` | On a request that wrote to the cache and read nothing: `compaction`, `after_compaction` or `unexplained`. The first request of a session or a subagent says `unexplained` too, and only the report [sorts those out](usage.md#cache-misses) |
| `upgrade_issues` | For each model in [`[upgrade_check]`](models.md#before-the-change), the rules that the request breaks, or `{}` if it breaks none |

## Agents and prompts

The agent sends these in headers. Claude Code sends the agent ids always and the rest with `CLAUDE_CODE_GATEWAY_HINT_HEADERS=1`, which `wye run claude` sets. Codex sends the first two rows. From Wye 0.3 on, subagents of OpenCode and Kilo Code have a `request_class` and an `agent_id` too.

| Field | Meaning |
|---|---|
| `request_class` | `main`, `subagent`, `workflow`, `compaction`, `auxiliary` or `other` |
| `agent_id`, `parent_agent_id`, `agent_type` | The subagent, what started it, and its kind |
| `prompt_id` | The prompt you typed that led to this request |
| `compaction`, `after_compaction` | On the request that shortens the conversation and the first one after it: `auto`, `manual`, `reactive` or `other` |
| `tool_durations` | Tools that ran since the agent's last request, and for how long. A request that is sent again after an error has the same list, so `wye report` leaves out the failed ones |

A caller can put anything in these headers. They are good for looking at your own usage. To tell people apart, use `subject`, which comes from the token.

## What isn't recorded

A request that gets a 404 or a 426 from Wye leaves no record, because no provider could have had it. Neither does a request for `/v1/models` that Wye answers from the config.

Records wait in memory until they are written, 4,096 at most. If the disk or a pipe is so slow that more pile up, the rest are lost. The same happens to the records of a write that fails, such as on a full disk. Wye says so in its messages and tries again with the next records. Requests never wait for the log. When the gateway stops, the log gets the number of records that are missing, and `wye report` shows it.

After a failed write, Wye 0.2 writes no more records until you restart it.
