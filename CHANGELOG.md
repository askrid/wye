# Changelog

## Unreleased

- Breaking, CLI: `wye run <program>` takes the place of `wye claude` and `wye codex`, and starts any program with the gateway's address. Claude Code, Codex, Goose, Kilo Code and OpenCode each get it in their own way, any other program in `ANTHROPIC_BASE_URL` and `OPENAI_BASE_URL`. Everything after the program's name goes to it, so `wye claude -- --resume` is `wye run claude --resume`. The name can be a path, so `WYE_CLAUDE_BIN` and `WYE_CODEX_BIN` are gone.
- Breaking: `wye token alice` makes a token, and takes the place of `wye token keygen` and `wye token issue`. It prints a random token and adds an entry with the token's SHA-256 to the config, as `[[auth.tokens]]`. The token is valid until you delete the entry, or until the day you add to it as `expires`. It used to be signed and to end after 7 to 30 days, and nothing could end it sooner. Tokens of Wye 0.2 don't work any more, and a config with `signing_keys`, `audience` or `max_gateway_token_ttl` under `[auth]` doesn't start. A service of yours that signs tokens becomes an `[[auth.identity_providers]]` entry.
- Breaking, CLI: `wye init` writes a config that you can start with and then edit. For your own machine it has the defaults, and `--shared` writes the one for a server. Each has Anthropic and OpenAI, so `--openai` is gone, and so is `--provider-key`, since the config has a line for each key. `wye init` writes no signing key and no sample policy tests any more.
- Breaking: a policy test names a token of the config, as in `token = "alice"`. For a token of an identity provider, `[token]` has its claims in place of `subject` and `models`, so the test covers the grants too.
- Breaking, config: each `[[upstreams]]` entry has to name its `provider`. An entry without one used to be `anthropic`. The entries that `wye init` wrote for your own login can go, since Wye now does the same without them. To any other, add its `provider`. Until then the new version doesn't start, and says what is wrong.
- Breaking, config: `base_url` is the address that the provider gives for its SDK, for `openai` with the version. OpenRouter's is now `https://openrouter.ai/api/v1`, which Wye used to refuse, and no longer `https://openrouter.ai/api`. Addresses with another version work too, such as `https://api.z.ai/api/paas/v4` and Google's `https://generativelanguage.googleapis.com/v1beta/openai`. For the Anthropic API nothing changes, only that a `/v1` at the end does no harm. An entry without `base_url` stays as it is.
- Breaking, config: the prices `cache_write_5m` and `cache_write_1h` are now called `cache_write` and `cache_write_long`, since they are for OpenAI too, where a write lasts 30 minutes or 12 hours.
- Breaking, config: an identity provider where anyone can get a token needs a grant that says whose to accept. Those are GitHub Actions, GitLab.com, Buildkite and Google. Without a grant, everyone with an account there could use the gateway.
- What OpenAI's models write to the cache is in the log, as `cache_creation_input_tokens`, and has its own price. From GPT-5.6 on, OpenAI charges 1.25 or 2.5 times the input price for it. Wye used to count it as ordinary input, so the cost was too low and still said `complete`.
- A provider on the gateway's own machine, such as Ollama, needs no key. It doesn't get the caller's key or token either.
- An `[[upstreams]]` entry can list the `models` it serves. One gateway can then send Claude's models to Anthropic and others to a server on your machine, on the same API. An entry without a list gets the models that no other one lists, a request moves only between providers that serve its model, and a model that nobody serves gets a 404 that says so. `wye explain` shows the choice, and `wye check --against` reports a model that wasn't served before as wider access.
- `model_prefix` in an `[[upstreams]]` entry goes in front of a model's name, such as `openai/` for OpenRouter. With `us.anthropic.` or `global.anthropic.`, Wye can use Bedrock's `bedrock-runtime`, which AWS recommends, and which alone has Opus 5.6, Sonnet 5.6 and Fable 5.2. A name of Bedrock's own, such as `global.anthropic.claude-opus-5-6`, now goes there as it is. Wye used to put `anthropic.` in front of it.
- `headers` in an `[[upstreams]]` entry adds headers to its requests, such as the token of another gateway in front of the provider. What a header says is text, or comes from a variable, a file or a command.
- Claude on Google's Vertex AI works, with `provider = "vertex"`. The key is a Google access token, which a command prints, and Wye runs that command again before the token ends. In Google Cloud itself, the entry needs no key, since Wye gets the token of the service account it runs as. Agents and SDKs need no setting for it, since they talk to Wye as they would to Anthropic.
- At AWS, an entry for `bedrock` or `claude-platform-aws` needs no key. Wye makes short-term keys from the role of the EC2 instance, the ECS task or the EKS pod that it runs in, and a new one every three minutes.
- With `provider = "anthropic"`, a short-lived access token goes to the provider as `Authorization: Bearer`, the only header in which Anthropic takes one. Wye 0.2 sent it as `x-api-key`, like a key.
- With a key for Bedrock or Vertex AI in the gateway, Claude Code with a claude.ai login no longer gets a 400 for every request. The login adds a beta to each of them, `oauth-2025-04-20`, which both providers refuse. Wye now drops it with the login.
- Breaking, config: `[cache_diagnostics]` is gone, and a config that has it doesn't start. It put hashes of a prompt's parts into the records, as `prompt_hashes`, and no command ever read them.
- Of several entries with one `provider`, one can go without an `id`. Its name is the provider's.
- Wye starts without a config. It then serves the programs on this machine, and passes on to Anthropic or OpenAI the login or key that each of them sends. An `[[upstreams]]` entry for one of the two needs nothing but its `provider`. With `[auth]`, its key is the one in `ANTHROPIC_API_KEY` or `OPENAI_API_KEY`.
- The rest of both APIs goes through too, such as embeddings, images, sound, files, batches and the provider's list of models. Until now, everything but four endpoints got a 404. With `[auth]`, all callers share the account behind the gateway's key, so there Wye still refuses what would let one of them list or delete what another has stored. Without `[auth]`, every program on the machine can now do that, if the gateway has the key.
- Embeddings have a cost in the log.
- A WebSocket gets a 426. Codex's built-in provider tries one first, and then goes on over HTTP at once. After the 404 of Wye 0.2 it tried six more times.
- Breaking, config: the default address is `127.0.0.1:9930`. Port 8080, the old one, is popular with development servers. If your agents' settings name it, change it there, or keep it with `listen = "127.0.0.1:8080"` under `[server]`. `wye run` reads the address from the config.
- Breaking, config: `provider_key = "caller"` takes the place of `forward_caller_credential = true`. Only a provider with a `base_url` needs it. Such an entry can now stand beside others for the same API, if they serve other models.
- Breaking, CLI: the variable `WYE_CONFIG` is gone. Name the config with `-c`, or its folder with `WYE_HOME`.
- Breaking, CLI: `wye serve` keeps the usage log in `~/.wye/usage.jsonl`, where `wye report` looks for it. `--usage-log -` prints the lines, which used to be the default. The container image still prints them.
- Breaking, CLI: `wye start`, `wye stop` and `wye status` take the place of `wye service` and `wye probe`. `wye start` runs the gateway in the background with the config in `~/.wye`, and restarts it after an update. It asks nothing, and `wye stop` undoes it. For a container's health check, use `wye status`.
- A change to the config, or to a file that it names, applies within two seconds and without a restart, while answers in progress go on. If the new config has a mistake, the gateway keeps the old one and says why. Only a new `listen` or `prometheus_listen` and new values of environment variables need a restart.
- A key can come from a command that prints it, such as one that asks your keychain, as in `provider_key = { command = "security find-generic-password -s wye-claude -w" }`. With `every = "4m"`, the command runs again every four minutes, for keys that end, and the gateway goes on with the new key. If it fails, the old key stays in use. `otlp_headers` can come from a command too.
- An identity provider needs no `jwks_file` and no `algorithm` in the config. Wye reads its public keys at the address in `issuer`, when it starts and every five minutes after that, so new keys no longer need you or a restart. With a `jwks_file`, Wye uses that file as before. Two identity providers can now have the same key, as the tenants of Entra ID do.
- With `cert_file` and `key_file` under `[server]`, Wye speaks HTTPS itself, and nothing has to stand in front of it. Programs on other machines then have to use `https://`. A renewed certificate applies within two seconds, and `wye check` says until when it's valid.
- `wye run` and `wye status` trust the CAs in `NODE_EXTRA_CA_CERTS` and `SSL_CERT_FILE`, so the certificate of the gateway that `WYE_URL` names can come from your company's own CA.
- Costs need no prices in the config. Wye knows what Anthropic and OpenAI charged for their models on December 31, 2026, and uses the prices in `[pricing]` before these. The prices at Bedrock and Vertex AI still have to be in the config, since AWS and Google set them. An entry covers a model's dated versions too, such as `claude-haiku-4-5-20251001`. A request whose answer has no token counts, such as an error, no longer has a `cost_status`.
- `wye report` has a table by model and one by caller, and names the list of prices it used.
- `wye run` offers to start the gateway when none runs.
- What `wye run` starts needs no key or login of its own if the gateway has the provider's key. It gets a stand-in, since many programs don't start without a key.
- `wye run claude` no longer goes past the gateway when Claude Code is set up for Amazon Bedrock, Google Cloud or Microsoft Foundry. If the gateway has the key, that setting is off for the session. If it doesn't, `wye run` says so and starts nothing.
- The gateway goes through a company proxy if `HTTPS_PROXY` names one, except to the hosts in `NO_PROXY`. `wye start` takes both from the shell it runs in. Wye 0.2 ignored them, so if your shell has them, requests take another way after the update.
- If your shell names a company proxy, such as in `HTTPS_PROXY`, `wye run` puts the gateway's address into the program's `NO_PROXY`. Without that, Claude Code and several others send the proxy what is meant for the gateway, with your login in it.
- `wye run` no longer starts a program with a token in `WYE_TOKEN` that the gateway refuses. The program used to start, and then show the refusal to every prompt.
- Breaking, installer: it's now short enough to read first. It leaves only the program, and a line in your shell's profile if your shell doesn't look in `~/.local/bin` yet. `XDG_BIN_HOME` picks another folder, in place of `WYE_INSTALL_DIR`. What the old one left in `~/.config/wye` can go.
- Breaking, CLI: `--url` and `--token-file` are gone. The variables `WYE_URL` and `WYE_TOKEN` hold the address of another gateway and the token for it.
- Breaking, CLI: `wye check` takes the place of `wye doctor`, `wye policy-test` and `wye policy-diff`. It checks the config, its keys and providers, and runs the policy tests in the folder next to it. `--offline` leaves out the keys and the providers, for CI, and `--against <old config>` lists what a change allows or forbids.
- Breaking, CLI: `wye explain` has no `--session` any more. Give it the header that your client sends, as in `-H 'x-session-id: 7f2c4a10'`.
- The gateway's messages begin with the time, except on a terminal.
- `wye check` finds a wrong `base_url`, unlike `wye doctor` before it, if the provider answers 404 there. It sends an empty request without a key to the API itself, no longer to the start of the address. No model runs.
- `/v1/models` can be read by clients of OpenAI's API too, and each model has a `display_name`.
- Breaking: `[upgrade_check]` and `wye explain --target-model` refuse a model that Wye has no rules for, and say which it knows. Such a model used to look as if it took every request, a mistyped name too.
- The upgrade check knows Opus 5.6, Sonnet 5.6, Fable 5.2 and Mythos 5.2, and finds the thinking type `between_tools`, which only Sonnet 5.5 takes.
- `wye start` finds more mistakes than `wye service install` did before it stops the old gateway, such as a `ca_file` that holds no certificate or an address that this machine doesn't have.
- `wye check --against` lists every setting that differs. `wye policy-diff` left out `[[aliases]]`, `[pricing]`, `[telemetry]`, `workspace_id`, weights, time limits and more. It also exits with 3 now if requests or usage records go to an address that got none before, or if an entry with another `id` starts to use the gateway's key where callers brought their own.
- A policy test fails when one of its two files is missing. It used to be skipped if only the request was gone. A `status` or `error` that you expect of a request that goes through fails the test too, no longer ignored.
- `wye check` accepts a collector whose certificate comes from an upstream's `ca_file`, as the gateway does. `wye doctor` called such a collector unreachable.
- An empty argument is refused, such as in `wye token "$NAME"` when `NAME` isn't set. In Wye 0.2 that made a token for nobody.
- `wye explain` shows what the provider gets in place of the model's name, for an alias or a provider that has names of its own.
- `wye explain` reads the gateway token from a header given with `-H`, as the gateway does. It used to say that the request had no token.
- `wye run` and `wye status` notice if another program answers at the gateway's address, such as a development server on port 8080. An agent could send its login there.
- Breaking, OpenTelemetry: `gen_ai.usage.input_tokens` counts the whole prompt, as OpenTelemetry defines it. Until now it left out what was read from the cache or written to it. `gen_ai.usage.cache_creation.input_tokens` is `gen_ai.usage.cache_write.input_tokens` now, which is the name OpenTelemetry has today.
- `%20` in `otlp_headers` is a space, as in the lines that OpenTelemetry backends publish for their users. Until now it was sent as written.
- A trace shows a tool call once, also if its request is tried again.
- Metrics of several gateways no longer mix. Each sends a `service.instance.id` of its own.
- Prometheus can read the metrics without a collector, at the address in `prometheus_listen` under `[telemetry]`. That address wants no token, so keep it inside your own network.
- The record of a streamed answer says how long its first token took, in `first_token_ms`. OpenTelemetry and Prometheus get the same as `wye.time_to_first_token`, for each model and provider.
- Breaking, OpenTelemetry: `wye.request.duration` is in seconds, as OpenTelemetry recommends, and no longer in milliseconds. `wye.upgrade.issues` no longer has the caller's name, so no metric does. The records still have it, and `wye report` lists the callers.
- If a collector doesn't take the records, the gateway's messages say why. Until now they were only counted.
- `wye explain` refuses what the gateway refuses with a 415, which is a compressed body or one in another character set than UTF-8, when `-H` gives it that header. It said the request would be forwarded.
- A client that sends `Connection: keep-alive`, as Node and Python do, costs Wye 26 memory allocations a request instead of 28.
- Without streaming, the tokens of an answer that took the provider many model calls, such as a long web search, are counted. From about the eighth call on, the record said `unknown`.
- With a second provider, Wye no longer keeps the rest of an upload that has its answer already. It counted against the 256 MiB for all requests.
- An identity provider's token is accepted when its header has an escaped character, such as the `\/` that PHP writes for a slash. It got a 401.
- The cache miss of a summary that Claude Code writes in the background is `compaction` in the record and the metrics too. It was `unexplained`.
- An HTTP/1.1 answer that ends in trailers is recorded as `completed`. It was `cancelled`, though the client had got all of it.
- An upstream error over HTTP/2 that Wye has no name for is written out among the gateway's messages, as it is over HTTP/1.1. Broken chunks and broken TLS records are now `protocol`, and a connection whose local address is gone is `lost`. All of them were `other`.
- A second Ctrl-C stops `wye serve` at once. The first one says how long open requests have to finish. Until now it said nothing, and the second did nothing.
- A key of an identity provider that anyone can sign for, such as one of only zeros, is an error.
- A port in an address that isn't 1 to 65535 is an error. Wye took `https://example.com:99999` for port 443.
- An error at the start always names the upstream it is about.
- On Linux, a gateway in the background that can't start yet is tried again every five seconds. systemd used to give up on it after five tries in one second, for example while another program still had its port.
- A collector that hangs no longer makes a clean stop look like a crash to launchd or systemd, and the records it didn't take are counted.
- `wye explain` shows the date until which a token is valid, no longer a number of seconds. It refuses `--target-model` for a request to OpenAI's API, which it used to ignore.
- `/healthz` and `/readyz` answer a `HEAD` request too, which some uptime checkers send. It got a 404.
- If `listen` isn't an IP address and a port, as in `localhost:8080`, the error shows what it should look like.
- Errors and `wye check` speak of the Anthropic API and the OpenAI API instead of the Claude route and the OpenAI route.
- `wye run claude` turns on Claude Code's streaming of tool input, which it leaves off at any address but Anthropic's own. Without it, a long file write looks like a hang.
- The gateway's address works with and without `/v1` at its end, for every API and for the model list. Some clients add the `/v1` themselves and others expect it in the address, and the wrong one of the two used to answer every request with a 404.
- The log has the session of most agents, on every API. OpenCode, Kilo Code, Crush, Goose, Grok Build and Mistral Vibe send it in headers that Wye didn't read before, Hermes Agent, Pi, Qwen Code and OpenClaw do so with a setting, and an app can send `x-session-id`. Requests of OpenCode's and Kilo Code's subagents count toward the session that started them, with the class `subagent`. With several providers for one API, a session of these agents now stays with one provider by its own id instead of the token's. One that is open while you update can move once, and then pays for its cache again.
- The log says which program sent a request, in a new field `client` (`wye.client` in OpenTelemetry). It's the first word of the request's `User-Agent`, such as `claude-cli/2.1.358`. `wye report` has a table by client once there are two, and one by class only if a request has a class.
- `wye report` no longer adds up the sessions of two people that have the same id, and each gets a trace of its own. Goose counts the sessions of a day on each machine, so everyone's first is `20261230_1`.
- `wye report` cuts the ids of sessions and prompts where they differ, no longer always after eight characters.
- `wye report` counts the time of a tool once. It used to count it again each time a request was sent again after an error, which made the time up to several times too long.
- `wye report` gives the reason of each cache miss, with how often it came up and how many tokens were written. A pause, a change of model and a request without a session id used to count as unexplained.
- `wye report` goes on after a damaged line, says how many records the gateway couldn't write, and leaves copies such as `usage-backup.jsonl` out. A broken character used to stop it, and copies were counted twice.
- A `+` behind a cost in `wye report` means that a request had no cost, or only part of it. An error or a token count costs nothing and no longer sets it. Long times and large numbers no longer push the columns out of line.
- On the OpenAI APIs, a chunked request of exactly `max_request_body_bytes` got around the output limit if it didn't say its own maximum. Now it's refused like any other.
- An error in the config gives the number of the line and the setting, and no longer the line itself. A key pasted in the wrong place used to end up in the message log that way.
- A cost is `partial` when it leaves out US-only inference at Anthropic, or the tokens of compaction, the advisor tool or a model that refused before another answered. It used to look complete. After such a refusal, the log has the model that answered.
- After a failed write to the usage log, such as on a full disk, Wye goes on with the next records, and its messages say what happened. It used to write no more until a restart, and said nothing.
- If you move or delete the usage log, Wye starts a new one. It used to go on writing to the old file.
- Breaking: with a provider key, a caller can no longer name the workspace that pays (`anthropic-workspace-id`), and answers don't show it. `workspace_id` sets it, now for `anthropic` and `bedrock` too.
- With a provider key, cookies and what a proxy in front of Wye adds about the caller, such as `X-Forwarded-For` or the token of a sign-in, no longer go on to the provider.
- Idle client connections stay open for 620 seconds, no longer 30, so that a load balancer closes them first. When Wye did, the balancer now and then answered with a 502.
- A client that is still uploading when Wye answers, such as with a 413 or a 529, gets the answer now. Before, it often saw a broken connection.
- With three or more providers for one API, a request could go to the third after the second had received all of it and its connection broke. Both may have run and billed it. Now such a request ends with a 502, as it always has with two providers.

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
