# Changelog

## Unreleased

This release makes Wye easier to set up, and it works with more agents and providers. On your own machine, you don't write a config any more. You install Wye, and then type `wye run` and the name of your agent:

```bash
curl -LsSf https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
wye run claude
```

I renamed a good many things on the way there, some of them for the second time, so an update from Wye 0.2 takes a few steps.

### Updating from 0.2

1. Install the new version with the first line above. The gateway that runs stays at 0.2 until step 3.
2. If your config is still the one that `wye init` or `wye init --openai` wrote, delete `~/.wye/wye.toml`, because Wye now does the same without it. Otherwise, run `wye check --offline -c <config>`, change what it names, and run it again until it passes. If your callers have tokens, it also asks for new ones, because Wye no longer signs them. `wye token <name>` makes one and adds it to the config.
3. Hand out the new tokens, if you have any, and run `wye start`, or restart the gateway in your own way. From then on, it refuses the old ones.
4. Start your agents with `wye run claude` instead of `wye claude`. The port is now 9930 and no longer 8080, so change it in each agent that has the gateway's address in its settings. To keep the old port, write `listen = "127.0.0.1:8080"` under `[server]`.

The check can't tell you about these changes, so please read them too:

- If the gateway has the provider's key and no `[auth]`, every program on its machine can now list and delete what is stored in that account, such as files and batches. [Tokens](https://askrid.github.io/wye/docs/tokens/) prevent that.
- With `provider = "openai"`, the `base_url` now includes the version, as in the address that a service gives for OpenAI's SDK. For OpenRouter, write `https://openrouter.ai/api/v1`. Without `--offline`, `wye check` notices the old address.
- The gateway goes through the proxy in `HTTPS_PROXY`, except to the hosts in `NO_PROXY`. `wye start` takes both from your shell. Wye 0.2 ignored them.
- If the gateway has the provider's key, Wye drops the header `anthropic-workspace-id`, with which a caller could choose the workspace that pays. Set `workspace_id` in the provider's entry instead.
- `wye serve` writes the usage log to `~/.wye/usage.jsonl`. To print the lines as before, add `--usage-log -`. The container image still prints them.
- In OpenTelemetry, `wye.request.duration` is in seconds and no longer in milliseconds, `gen_ai.usage.input_tokens` includes what was read from the cache or written to it, and `gen_ai.usage.cache_creation.input_tokens` is now `gen_ai.usage.cache_write.input_tokens`. The metric `wye.upgrade.issues` no longer has the caller's name, which the log and `wye report` still have.
- The new installer leaves only the program, and a line in your shell's profile if it's needed. You can delete `~/.config/wye`, where the old one kept its receipt.

If you type an old command, Wye tells you the new one. These are all the new names:

| Wye 0.2 | Now |
|---|---|
| `wye claude`, `wye codex` | `wye run claude`, `wye run codex` |
| `wye claude -- --resume` | `wye run claude --resume` |
| `wye service install`, `wye service restart` | `wye start` |
| `wye service uninstall` | `wye stop` |
| `wye service status`, `wye probe <address>` | `wye status`, which reads the address from the config |
| `wye doctor` | `wye check` |
| `wye policy-test` | `wye check --offline` |
| `wye policy-diff <old> <new>` | `wye check --offline -c <new> --against <old>`, unless the old one is from 0.2 |
| `wye token keygen`, `wye token issue alice` | `wye token alice` |
| `--ttl`, `--models`, `--max-output-tokens` of `wye token issue` | `expires`, `models`, `max_output_tokens` in [the token's entry](https://askrid.github.io/wye/docs/tokens/#making-a-token) |
| `wye init --openai`, `wye init --provider-key` | `wye init`, whose config has a line for each provider's key |
| `wye explain --session <id>` | `wye explain -H 'x-session-id: <id>'` |
| `--url`, `--token-file` of `wye claude` | the variable `WYE_URL`, and `WYE_TOKEN` with the token itself |
| `WYE_CONFIG` | `-c <config>`, or `WYE_HOME` for the folder |
| `WYE_CLAUDE_BIN`, `WYE_CODEX_BIN` | a path that ends in the name, as in `wye run ~/nightly/codex` |
| `WYE_INSTALL_DIR` | `XDG_BIN_HOME` |
| `[[upstreams]]` without a `provider` | `provider = "anthropic"` |
| `forward_caller_credential = true` | delete it, or write `provider_key = "caller"` if the `[[upstreams]]` entry has a `base_url` |
| `signing_keys`, `audience`, `max_gateway_token_ttl` under `[auth]` | delete them |
| a service of your own that signs tokens | [an identity provider](https://askrid.github.io/wye/docs/tokens/#tokens-from-somebody-else) |
| `cache_write_5m`, `cache_write_1h` | `cache_write`, `cache_write_long` |
| `[cache_diagnostics]` | delete it, since no command ever read what it recorded |
| `[token]` in a policy test | `token = "alice"`, or [the claims](https://askrid.github.io/wye/docs/commands/#wye-check) from an identity provider |

### New

- `wye run` starts [any program](https://askrid.github.io/wye/docs/commands/#wye-run). Claude Code, Codex, Goose, Kilo Code and OpenCode each get the gateway's address in their own way, and every other program gets it in `ANTHROPIC_BASE_URL` and `OPENAI_BASE_URL`. Some agents read neither of the two and need the address [in their settings](https://askrid.github.io/wye/docs/coding-agents/). If no gateway runs, `wye run` offers to start one.
- Without a config, the gateway passes on the login or API key that each program sends. If the gateway has the provider's key, a program that `wye run` starts needs none of its own.
- Embeddings, images, audio, files, batches and nearly everything else in the APIs of Anthropic and OpenAI go through. Wye 0.2 passed on four endpoints and answered 404 to all others. OpenAI's Realtime API still doesn't go through, because it needs a WebSocket. With tokens, neither does [what would let one caller list or delete](https://askrid.github.io/wye/docs/apps/#what-goes-through) what another has stored.
- Costs need no prices in the config. Wye knows what Anthropic and OpenAI charged on December 31, 2026, for embeddings too, and uses [your own prices](https://askrid.github.io/wye/docs/usage/#prices) first. You still need those for Bedrock and Vertex AI.
- A change to the config [applies within two seconds](https://askrid.github.io/wye/docs/config/), and so does a change to a file that it names, such as a key. Answers in progress go on. If the new config has a mistake, the gateway keeps the old one and says why.
- One gateway can send [some models to one provider and the rest to another](https://askrid.github.io/wye/docs/providers/#models-from-several-providers), for example Claude's to Anthropic and Qwen's to Ollama on your own machine. Each `[[upstreams]]` entry can list the `models` it serves. A provider on the gateway's own machine needs no key.
- Wye supports Claude on [Google's Vertex AI](https://askrid.github.io/wye/docs/providers/#claude-on-google-cloud), with `provider = "vertex"`, and on [Bedrock](https://askrid.github.io/wye/docs/providers/#claude-on-aws) also through `bedrock-runtime`, the endpoint that AWS recommends and the only one with Opus 5.6, Sonnet 5.6 and Fable 5.2. If Wye itself runs in Google Cloud or on AWS, it needs no key for these. So far I have tested all of this only against mock servers, and not at Google or AWS.
- `model_prefix` puts something in front of each model's name, like the `openai/` that OpenRouter wants. [`headers`](https://askrid.github.io/wye/docs/providers/#extra-headers) adds headers to the requests for a provider, for example the token of another gateway in between.
- A key can come from [a command that prints it](https://askrid.github.io/wye/docs/providers/#a-key-from-a-command), for example one that asks your keychain. If the key expires, `every = "4m"` runs the command again every four minutes.
- With `cert_file` and `key_file` under `[server]`, Wye [speaks HTTPS itself](https://askrid.github.io/wye/docs/server/#a-certificate-of-your-own) and needs no proxy in front of it.
- A [token](https://askrid.github.io/wye/docs/tokens/) is an entry in the config now and needs no signing key. To revoke it, [delete the entry](https://askrid.github.io/wye/docs/tokens/#revoking-a-token). In Wye 0.2, you couldn't revoke a single token before its time was up.
- Wye fetches the public keys of an identity provider from its `issuer`, when it starts and every five minutes. The config needs no `jwks_file` for that, and new keys need no restart.
- The log has the session of [most agents](https://askrid.github.io/wye/docs/coding-agents/#what-the-log-says), not only of Claude Code and Codex, and the name of the program that sent a request. An app can name a conversation in the header `x-session-id`.
- `wye report` has a table by model, one by caller and one by program. It gives the reason for each cache miss, with the tokens that were written again.
- The log and the metrics have [the time to the first token](https://askrid.github.io/wye/docs/usage/#time-to-the-first-token) of a streamed answer. Prometheus can read the metrics [from the gateway itself](https://askrid.github.io/wye/docs/opentelemetry/#prometheus), without a collector.
- `wye check` finds a wrong `base_url`, if the provider answers 404 there. With `--against`, it lists every setting that differs, and also exits with 3 if requests or usage records go to an address that got none before.
- The upgrade check knows Opus 5.6, Sonnet 5.6, Fable 5.2 and Mythos 5.2.

### Security

These went wrong in Wye 0.2, and are reasons to update:

- `wye claude` took whatever answered at the gateway's address for the gateway, for example a development server on port 8080. Claude Code could send your login there. `wye run` notices such a server and doesn't start the agent.
- If your shell named a company proxy, Claude Code and several other agents sent that proxy what was meant for the gateway, with your login in it. `wye run` puts the gateway's address into `NO_PROXY` now. For an agent that you start without `wye run`, [set `NO_PROXY` yourself](https://askrid.github.io/wye/docs/coding-agents/#address-and-key).
- GitHub Actions, GitLab.com, Buildkite and Google give a token to everyone with an account there. As an identity provider in the config, none of them needed a grant, so all of these people could use the gateway. Now the gateway doesn't start without [a grant](https://askrid.github.io/wye/docs/teams/#github-actions) that says whose tokens to accept.
- The config accepted a public key for which anyone can forge a signature, such as one of only zeros.
- An error in the config quoted the line, so a key that was pasted in the wrong place ended up in the gateway's messages. If that has happened to you, replace the key.
- If the gateway had the provider's key, the provider also got the caller's cookies, and what a proxy in front of Wye adds about the caller, such as `X-Forwarded-For` or a sign-in token.
- On the OpenAI APIs, a request of exactly `max_request_body_bytes` got around `max_output_tokens`, if it came in chunks and named no maximum of its own.

### Fixed

These went wrong in Wye 0.2 too:

- With three or more providers for one API, a request could go to the third after the second had received all of it and then lost the connection. Both may have run and billed it. Such a request ends with a 502 now, as it always has with two providers.
- If Claude Code was set up for Amazon Bedrock, Google Cloud or Microsoft Foundry, `wye claude` started it and it went past the gateway. `wye run claude` turns that setting off for the session, or starts nothing if the gateway doesn't have the key.
- With a key for Bedrock in the gateway, Claude Code with a claude.ai login got a 400 for every request.
- If the `provider_key` was an access token instead of a key, such as Anthropic's that begin with `sk-ant-oat`, Wye sent it as `x-api-key`, where Anthropic doesn't take it.
- An agent got a 404 for every request if the gateway's address in its settings had an extra `/v1` or lacked one. Both addresses work now.
- Behind a load balancer, a request now and then got a 502, because Wye closed idle connections after 30 seconds and the balancer had just picked one. They stay open for 620 seconds now.
- A client that was still uploading when Wye answered, for example with a 413 or a 529, often saw a broken connection instead of the answer.
- When Wye refused a request before all of it had arrived, its answer didn't say that the connection ends. The next request on that connection got no answer.
- Claude Code showed a long file write only once all of it was there, which looks like a hang. `wye run claude` turns on its streaming of tool input, and [a line in its settings](https://askrid.github.io/wye/docs/coding-agents/#claude-code) does the same.
- Codex tried a WebSocket seven times before it went on over HTTP. Wye now answers the first one with a 426, and Codex goes on at once.
- Some costs were too low and still looked complete. What OpenAI charges for writing to the cache, from GPT-5.6 on, is part of them now. If a cost leaves something out, such as US-only inference or compaction at Anthropic, it says `partial`.
- An answer without streaming had no token counts if the provider needed many model calls for it, as for a long web search.
- `wye report` added up the sessions of two people that had the same id, counted copies such as `usage-backup.jsonl`, and stopped at a broken character. If a request was sent again after an error, the report counted the time of a tool again, and a trace showed the tool's call twice.
- `[upgrade_check]` and `wye explain --target-model` passed every request for a model that Wye has no rules for, such as a mistyped name. They refuse such a model now.
- After a failed write to the usage log, for example on a full disk, Wye wrote no more records until a restart, and said nothing. If you moved or deleted the log, it went on writing to the old file.
- On Linux, systemd gave up on the gateway after five tries within a second, for example while another program still had its port. It now tries again every five seconds.
- In OpenTelemetry, the metrics of several gateways got mixed up. A collector that hung made a clean stop look like a crash to launchd or systemd, and if it refused records, Wye didn't say why.
- A token from an identity provider got a 401 if its header had an escaped character, such as the `\/` that PHP writes for a slash.
- `wye policy-test` skipped a test whose request was missing, and ignored a `status` or `error` that the test expected of a request that goes through.
- A second Ctrl-C did nothing. It now stops `wye serve` at once.
- `/healthz` and `/readyz` answered 404 to a `HEAD` request, which some uptime checkers send.

## 0.2.0

This release is about requests that fail on their way to the provider. Fewer of them do, and for the rest the usage log says what went wrong.

- After a laptop has slept, Wye opens a new connection to the provider. It used to send the next request over one from before the sleep. The provider had usually closed that by then, and the request ended with a 502 after 15 to 21 seconds. Most of the 502s I had seen were of this kind.
- Idle connections to a provider are closed after 90 to 180 seconds. They used to stay open until the next request.
- A request moves to the next provider when the first one refuses its HTTP/2 stream, since a refused request was never processed. In the log that is `refused_stream`.
- Breaking, records: the format is `"v":3`, and `upstream_error` names the cause. `connect` became `connect_dns`, `connect_refused`, `connect_unreachable`, `connect_timeout`, `connect_tls` and `connect_other`. `reset` became `closed`, `reset`, `lost`, `goaway`, `stream_reset`, `protocol` and `other`. A `truncated` record has a cause as well, and `h2_error_code` is the provider's own code after a `goaway` or a `stream_reset`. `wye report` reads the older formats too.
- When none of these names fits, the gateway's messages say all that is known about the failure. Three had been logged as `other` before, which told me very little.
- `wye service status` can tell a gateway that was stopped from one that crashed. For a stopped one it names `wye service restart` and exits with 3 instead of 1.
- serde_json and serde are at versions without RUSTSEC-2026-0649, -0650 and -0659. Wye doesn't use the part of serde_json that these are about.
- Connections to providers have no post-quantum key exchange yet, because Wye uses rustls with `ring`, which has none.

## 0.1.0

The first release that isn't a candidate. I made the config and the commands smaller while nobody depended on them yet, so a config from 0.1.0-rc.2 needs changes. [The changelog as it was at 0.1.0](https://github.com/askrid/wye/blob/v0.1.0/CHANGELOG.md#010) lists every old name with its new one.

- An installer puts `wye` in `~/.local/bin` and needs no Rust. If you have another one in `~/.cargo/bin`, please remove that, and run `wye service install` again.
- There is a container image for amd64 and arm64, `ghcr.io/askrid/wye`. Like the archives, it comes with a signed statement of which build made it.
- The programs carry no debug information any more. The one for Linux on x86-64 went from 42.2 to 9.7 MB.
- Breaking, config: there is one list of `[[upstreams]]`, and the `provider` of each entry decides which APIs it serves. An entry with `standby = true` gets a request only when the others fail. Moving a request to another provider needs no setting any more.
- Breaking, config: every secret is written as `{ env = "..." }` or `{ file = "..." }`, and every length of time as in `"30s"` or `"8h"`. Limits that Wye can work out or fix by itself are no longer settings.
- Breaking, config: signing keys are a plain list, `[auth] signing_keys`, and `issuer` is gone. Older tokens have to be issued again. A token lives for 30 days at most.
- `[server]` can be left out, and so can the `base_url` of Anthropic and OpenAI. `[pricing] version` can too.
- Your own OpenAI API key can pass through Wye, as your Claude login could before. A ChatGPT login can't, so Codex needs an API key.
- `wye serve --usage-log <path>` writes the usage log to a file, and starts a new one when that has 64 MiB. `wye report` finds them all by itself, and `--since 7d` leaves out what is older.
- Breaking, records: `path` is now `endpoint`, `v` is the version of the format, and every request that went to a provider has its `upstream`.
- Breaking, CLI: `wye validate` is gone, because `wye policy-test` checks the config as well. The same flag, exit code and default now mean the same in every command.
- Breaking: a gateway without tokens answers only requests for `localhost`, `127.0.0.1` and `[::1]`, and none that a browser sends for a web page. A page you visit could otherwise spend your key and read the answers.
- Breaking: records go to an OpenTelemetry collector on another machine only over https.
- With a provider key, answers no longer show the provider's name for your organization. A caller's own login stays out of HTTP/2's compression table, which other callers' requests to the same provider share.
- `wye doctor` fails when others on the machine can read a secret file, and says how to change that.
- Open client connections are limited to twice `max_concurrent_requests`, and the service gets a limit of 65,536 open files. macOS would have given it 256.
- The published benchmark runs on new AWS machines, together with the other gateways. The earlier numbers were from my own laptop.

## 0.1.0-rc.2

From this version on, each thing has one name in the config, the records and the commands, so a config from 0.1.0-rc.1 needs the new names. [The changelog as it was at 0.1.0-rc.2](https://github.com/askrid/wye/blob/v0.1.0-rc.2/CHANGELOG.md#010-rc2) lists them with the old ones.

- The license is MIT, and no longer the WTFPL.
- My example prices charged cache reads of Opus 5.5 and Sonnet 5.5 at twice their real price. If you copied them, please set `cache_read` to `"0.20"` for Opus 5.5 and to `"0.10"` for Sonnet 5.5.
- Where an output limit applies, a request with a second JSON value after the first is now refused. On the OpenAI APIs it used to get through, and the provider might have read only the first value, which carried no limit.
- OpenTelemetry no longer adds to the records that are lost when the program that reads the usage log falls behind.
- `wye init` also writes a few tests, so `wye policy-test` has something to do from the start. A command without arguments does its work, or says what to type.
- `examples/` has a folder for each use, for one developer, for a team and for an app.

## 0.1.0-rc.1

The first version that anyone else could download, made to find out whether the release works. It had been tested and measured on one machine, and used with Claude Code on a claude.ai subscription.

- It forwarded Anthropic Messages, OpenAI Responses and OpenAI Chat Completions, and streamed answers piece by piece.
- It could use several providers for one API, keep a session on one of them, and move a request to the next one before the first byte of an answer.
- It had tokens with limits on models and output, aliases for models, the upgrade check, the usage log with costs and cache misses, OpenTelemetry, and the commands to go with them.
- Bedrock, Claude Platform on AWS and Codex had only been tested against stand-ins, built from their documentation and source.
