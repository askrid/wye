# Apps

The official Anthropic and OpenAI SDKs read their address and key from the environment, so putting an app behind Wye takes no code change. On your own machine, from Wye 0.3 on, [`wye run`](commands.md#wye-run) sets the address, and the app keeps its key:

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

In Wye 0.2, the second command is `wye token issue support-bot -c wye.toml --out bot.token`. Its tokens end after 30 days at the latest, so there you need a job that makes new ones.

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

| Endpoint | Used by |
|---|---|
| `/v1/messages`, `/v1/messages/count_tokens` | Anthropic's SDKs, and agents with Claude models |
| `/v1/responses` | OpenAI's SDKs, and agents with OpenAI's models |
| `/v1/chat/completions` | OpenAI's SDKs, and everything that copies its older API |

Everything else gets a 404, including embeddings, batches and file uploads. Send those to the provider directly. `/v1/models` answers only if the config has [a list of models](models.md#a-list-of-models).

A streamed chat completion reports its tokens only if the request has `stream_options={"include_usage": True}`. Wye doesn't add that, so without it the log has the request but no tokens.

[examples/app/wye.toml](../examples/app/wye.toml) is a config for a product's backend, with a token per service, a second provider to fall back to, and model names that the config decides.
