# Errors

An error from the provider reaches you as the provider wrote it. When Wye itself has to refuse a request, or can't reach the provider, it answers in the same format, so agents and SDKs treat it like any other API error.

`wye report` counts the errors at its top. This command lists the latest requests that didn't end well, with their times in UTC:

```bash
jq -r 'select(.outcome != "completed")
  | [(.unix_ms / 1000 | todate), .status, .outcome, .upstream_error]
  | @tsv' ~/.wye/usage.jsonl | tail
```

`refused` means Wye turned the request down, and `upstream_error` that it got no answer from the provider. A provider's own error counts as `completed`, with its `status`.

## The gateway isn't running

`wye start` starts it. If it doesn't stay up, `wye status` shows its last message, which is also the end of `~/.wye/wye.log`:

| Message | What to do |
|---|---|
| `the port is in use` | Another program has the port, or another gateway. Stop it, or change the setting that the message names |
| `environment variable … is not set` | Set it where the gateway starts. In the background it doesn't get the keys in your shell's variables, so put yours in a file and write `provider_key = { file = "anthropic.key" }` |
| `the command failed …`, `the command printed nothing` | It's the [command that prints a key](providers.md#a-key-from-a-command), and the rest of the message is what it said. If it works in your shell, it may need the whole path of a program here, or a variable that the gateway doesn't have |
| `unknown field` | A name in the config is misspelt. The message has the line, and the names that exist |
| `… is not a loopback address` | Only a gateway with [tokens](tokens.md) may listen beyond its own machine |

`wye check`, or `wye doctor` in Wye 0.2, finds a misspelt name, a missing key, a provider that doesn't answer, and most wrong addresses before you start anything.

## Answers from Wye

| Status | Message | Why |
|---|---|---|
| 400 | `request has no model`, and others like it | The body isn't the JSON that the API expects |
| 400 | `this gateway has a certificate …` | Its address begins with `https://`. Plain `http://` works only [on the gateway's own machine](server.md#a-certificate-of-your-own) |
| 401 | `invalid or missing gateway token` | `wye explain` [knows the reason](tokens.md#when-a-token-is-refused) |
| 403 | `… may not use the model …` | [The token or the config](tokens.md#models) doesn't allow it |
| 403 | `… exceeds the output-token ceiling …` or `… is required: the output-token ceiling is …` | The request asks for more output than allowed, or doesn't say how much. [Claude Code and Codex](tokens.md#output-tokens) both run into this |
| 403 | `… can't read which one a form names` | The token or the config limits the models, and the request is a form, as for a transcription. Wye reads the model [only in JSON](tokens.md#models) |
| 403 | `a gateway without [auth] serves programs on this machine …` | The request came from a web page, or used a name other than `localhost` ([more](tokens.md#without-tokens)) |
| 404 | `no upstream serves …` | The config has no provider for this API, or [none for this model](providers.md#models-from-several-providers). The message says what to add |
| 404 | `the callers of this gateway share an account …` | A gateway with tokens passes on only [some endpoints](apps.md#what-goes-through) |
| 404 | `unsupported endpoint` | The path doesn't begin with `/v1`. In Wye 0.2, it's often the address, with [a `/v1` too many or too few](coding-agents.md#address-and-key), or one of the many endpoints [that 0.2 doesn't pass on](apps.md#what-goes-through) |
| 408 | `request body stalled …` | Wye was waiting for the model's name in the request, and nothing came for a minute or it took over five |
| 413 | `request body exceeds the gateway limit` | It's over 32 MiB, or the `max_request_body_bytes` you set |
| 415 | `the request body must …` | To check or change the model, Wye has to read the body, so it can't be compressed |
| 426 | `Wye passes on no WebSockets …` | OpenAI's Realtime API [needs one](apps.md#what-goes-through). Codex and OpenCode try one first and then go on without |
| 502 | `upstream request failed` | [No answer from the provider](#when-a-provider-fails) |
| 504 | `upstream did not respond in time` | The same, after waiting 10 minutes |
| 529 | `gateway is …` | More requests at once than `max_concurrent_requests`, or too many bytes in them. The OpenAI endpoints get a 503. Clients try again by themselves |

A 529 with any other message is the provider's, and so is any other 404. If every model gets such a 404, the provider's [`base_url`](providers.md#other-services) is wrong.

## When a provider fails

The caller sees only that it failed, as a 502, a 504 or an answer that breaks off. The reason is `upstream_error` in the record:

| Value | What happened |
|---|---|
| `connect_dns` | The provider's name couldn't be looked up. This machine may be offline, or only [a proxy](providers.md#behind-a-company-proxy) leads out of its network |
| `connect_proxy` | The proxy in `HTTPS_PROXY` couldn't be reached, or refused to connect. The gateway's messages say which |
| `connect_refused`, `connect_unreachable` | Nothing answers at that address, or no network leads there |
| `connect_timeout` | No connection after 10 seconds |
| `connect_tls` | The certificate isn't trusted, or the connection was cut before it was encrypted. If a company proxy opens encrypted traffic, name its certificate with `ca_file` |
| `timeout` | Connected, but no answer after 10 minutes |
| `idle_timeout` | A stream was silent for 2 minutes |
| `closed`, `reset`, `lost` | The connection ended while Wye was waiting or reading |
| `goaway`, `stream_reset` | The provider broke off over HTTP/2, and `h2_error_code` has its reason |
| `protocol` | What came back wasn't valid TLS or HTTP |
| `connect_other`, `other` | None of these. The gateway's messages have the whole error |

The three waiting times are [settings of each upstream](config.md).

With [a second provider](providers.md), a request of up to 8 MiB that couldn't connect goes there, and you see an error only if that fails too.

## Answers that stop halfway

A stream that breaks is never started again, because part of the answer is already with you. On `/v1/messages`, Wye ends it with an `overloaded_error` event where it can, which clients take as an error they may retry. On the OpenAI endpoints it just ends, and Codex and OpenAI's SDKs notice that the end is missing.

When you stop an answer yourself, Wye cancels it at the provider too. The record says `cancelled`, and its token counts are only what had arrived by then.

## A 429 at the start of a session

With a claude.ai login, many sessions begin with a 429. It comes from a small request that Claude Code makes on the side, marked `auxiliary` in the record. Nothing is wrong, and you don't have to do anything.
