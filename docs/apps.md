# Apps

The official Anthropic and OpenAI SDKs read their address and key from the environment, so putting an app behind Wye takes no code change. On your own machine, from Wye 0.3 on, [`wye run`](commands.md#wye-run) sets the address. The app keeps its key, and needs none if the gateway has one:

```bash
wye run python app.py
```

On a server, set both yourself. Anthropic's SDKs read these:

```bash
export ANTHROPIC_BASE_URL=https://wye.example.com
export ANTHROPIC_API_KEY=<its token>
```

And OpenAI's read these:

```bash
export OPENAI_BASE_URL=https://wye.example.com/v1
export OPENAI_API_KEY=<its token>
```

LangChain, LiteLLM, Pydantic AI and the OpenAI Agents SDK read them too. So do the Vercel AI SDK and Mastra, but with Wye 0.2 those want `/v1` at the end of both addresses. From Wye 0.3 on, every address works with and without it.

The OpenAI Agents SDK also sends a trace of each run straight to OpenAI, past Wye, with your Wye token as the key. The trace has in it what your tools were given and what they returned, and with Chat Completions the prompts too. `OPENAI_AGENTS_DISABLE_TRACING=1` turns it off.

Wye belongs behind your backend. It knows your services but not your users, so signing users in and limiting each of them stays the backend's job.

## One gateway for one app

Run `wye serve` on the same host or in the same pod, and give the app the address `http://127.0.0.1:9930` (in Wye 0.2, the port is 8080). The app keeps its API key, and Wye passes it on. From Wye 0.3 on, this needs no config. In a pod, give [the image](server.md#docker) the arguments `serve --usage-log -`. Without them it insists on a config.

If the key should be with the gateway and not with the app, write a config that names it, and start the gateway with `wye serve -c wye.toml`:

```toml wye.toml
[[upstreams]]
provider = "anthropic"
provider_key = { env = "ANTHROPIC_API_KEY" }
```

The app can then send any text as its key, since the SDKs insist on one.

There are no tokens here, so the log can't say which service sent a request, and every service may use every model. The app has to call the gateway as `localhost` or by a loopback address such as `127.0.0.1`. A request by any other name gets a 403, which keeps web pages out.

## One gateway for several services

Each service gets a [token](tokens.md) of its own and sends it as its API key:

```bash
wye init --shared -c wye.toml
wye token support-bot -c wye.toml
```

The log then says which service sent a request, and `models` and `max_output_tokens` in the token's entry limit what it may ask for. [On a server](server.md) explains how to run the gateway.

In Wye 0.2, the second command is `wye token issue support-bot -c wye.toml --out bot.token`. Its tokens expire after 30 days at the latest, so there you need a job that makes new ones.

A service can also ask for a name such as `support-reply` and leave the choice of model to the gateway's config. [Changing models](models.md) shows how.

## Conversations

From Wye 0.3 on, your app can say which requests belong to one conversation. Send an id of your own for it in the header `x-session-id`:

```python
client.messages.create(
    model="claude-opus-5-6",
    max_tokens=1000,
    messages=messages,
    extra_headers={"x-session-id": conversation_id},
)
```

`wye report` then shows what each conversation cost, and with [several providers](providers.md#sharing-sessions-between-providers) a conversation stays with the one that has it in its cache. The id can have up to 128 letters, digits, `-`, `_`, `.` and `:`. It's in the log and goes on to the provider, so don't use a name or an email address.

## What goes through

Without tokens, Wye passes on every ordinary request in Anthropic's API and in OpenAI's, files and batches included. A gateway with [tokens](tokens.md) passes on these endpoints:

| Endpoint | What it's for |
|---|---|
| `/v1/messages`, `/v1/messages/count_tokens` | Claude |
| `/v1/responses`, also with `/compact` or `/input_tokens` after it | OpenAI's models |
| `/v1/chat/completions`, `/v1/completions` | OpenAI's older APIs, and everything that copies them |
| `/v1/embeddings`, `/v1/rerank` | Search. OpenAI itself has no `rerank`, but other services do |
| `/v1/images/generations`, `/v1/images/edits`, `/v1/images/variations` | Images |
| `/v1/audio/speech`, `/v1/audio/transcriptions`, `/v1/audio/translations` | Audio |
| `/v1/moderations`, `/v1/decisions` | Classification |

Anything else gets a 404 there. All callers share your account at the provider, so through the other endpoints one service could list or delete the files and batches of another. If a service needs these, run [a gateway of its own](#one-gateway-for-one-app) without tokens for it, or let it call the provider directly. `/v1/models` answers if the config has [a list of models](models.md#a-list-of-models).

`/v1/files` and `/v1/models` exist in both APIs. A request with the header `anthropic-version`, which Anthropic's SDKs always send, goes to Anthropic, and any other to OpenAI.

OpenAI's Realtime API doesn't go through, with tokens or without, because it needs a WebSocket. Wye answers that with a 426.

Anthropic's SDKs read the results of a batch straight from Anthropic, at the address that its answer names. If only the gateway has the key, ask the gateway for `/v1/messages/batches/<id>/results` instead.

The log has the tokens of each answer that reports them. For text and embeddings it also has the cost, but [not for images, audio and batches](usage.md#what-a-cost-leaves-out). A streamed chat completion reports its tokens only if the request has `stream_options={"include_usage": True}`. Wye doesn't add that, so without it the log has the request but no tokens.

Wye 0.2 passes on only `/v1/messages`, `/v1/messages/count_tokens`, `/v1/responses` and `/v1/chat/completions`, with tokens and without.

[examples/app/wye.toml](../examples/app/wye.toml) is a config for a product's backend, with a token per service, a second provider to fall back to, and model names that the config decides.
