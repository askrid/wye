# Coding agents

Any agent that speaks Anthropic's Messages API, or OpenAI's Responses or Chat Completions API, can use Wye. You give it Wye's address in place of the provider's. This page lists that setting for [Aider](#aider), [Claude Code](#claude-code), [Cline](#cline), [Codex](#codex), [Continue](#continue), [Copilot CLI](#copilot-cli), [Crush](#crush), [Goose](#goose), [Grok Build](#grok-build), [Hermes Agent](#hermes-agent), [Kilo Code](#kilo-code), [Mistral Vibe](#mistral-vibe), [OpenClaw](#openclaw), [OpenCode](#opencode), [Pi](#pi) and [Qwen Code](#qwen-code).

I use Claude Code through Wye myself. The others I've only run in a terminal, in [these versions](#versions), with a stand-in for the provider. If one gives you trouble, please [tell me](https://github.com/askrid/wye/issues).

## For one session

This starts Claude Code through Wye and changes none of its files:

```bash
wye run claude
```

`aider`, `codex`, `goose`, `kilo`, `opencode` and `qwen` work in place of `claude`. The other agents on this page need the address in their settings. [Commands](commands.md#wye-run) explains how each of them gets it. Wye 0.2 has only `wye claude` and `wye codex`.

To send every session through Wye, put the address in the agent's settings.

## Address and key

The address is `http://127.0.0.1:9930` for Claude models and `http://127.0.0.1:9930/v1` for OpenAI's. Some agents want the `/v1` for both. From Wye 0.3 on, either address works for all of them. In Wye 0.2, the port is 8080, and the wrong address gets every request a 404 that says `unsupported endpoint`.

The key stays the one your agent uses already, and Wye passes it on. If the gateway wants a [token](tokens.md), put that in its place. If the gateway has the key itself, any text will do. Most agents don't start without some.

If your config lists providers and OpenAI isn't one of them, its models need another entry:

```toml ~/.wye/wye.toml
[[upstreams]]
provider = "openai"
```

In Wye 0.2, the entry also needs the line `forward_caller_credential = true`. Run `wye service restart` after that.

The files below hold only what Wye needs, and for some agents a line that puts the [session](#what-the-log-says) in the log. If you have the file already, add the lines to it.

After your first prompt, `wye report` should show a request. If it doesn't, the agent still goes straight to the provider. Some do that without a word when you only set `ANTHROPIC_BASE_URL` or `OPENAI_BASE_URL`.

If your shell names [a company proxy](providers.md#behind-a-company-proxy), in `HTTPS_PROXY` or `HTTP_PROXY`, set `NO_PROXY=127.0.0.1` too. Several agents, Claude Code among them, otherwise send that proxy what is meant for Wye, with your login in it. `wye run` sets it for the program that it starts.

## Aider

```yaml ~/.aider.conf.yml
openai-api-base: http://127.0.0.1:9930/v1
set-env:
  - ANTHROPIC_API_BASE=http://127.0.0.1:9930
```

## Claude Code

This sends every session through Wye, in the background and in VS Code too:

```json ~/.claude/settings.json
{
  "env": {
    "ANTHROPIC_BASE_URL": "http://127.0.0.1:9930",
    "CLAUDE_CODE_GATEWAY_HINT_HEADERS": "1",
    "CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING": "1"
  }
}
```

The second line lets Claude Code tell Wye which requests are subagents, compactions or side work. The third shows a long file write as it's written. Without it the file arrives only when all of it is there, which can look like a hang. `wye run claude` sets both for you.

With these lines, Claude Code can't work while the gateway is stopped. Delete all three before you remove Wye. The desktop app is [set up in its own menu](https://code.claude.com/docs/en/llm-gateway-connect#desktop-app).

A claude.ai login works, and [your plan's limits and billing](https://code.claude.com/docs/en/llm-gateway#subscriptions-and-gateways) stay as they are. If `ANTHROPIC_API_KEY` is set in your shell, Claude Code uses the key instead and the API bills you, as it would without Wye. Remote Control doesn't work, because Claude Code turns it off behind any gateway.

If Claude Code is set up for Amazon Bedrock, Google Cloud or Microsoft Foundry, it goes there by itself, past Wye. Put [that provider](providers.md) into Wye's config instead. `wye run claude` then turns Claude Code's own setting off for its session. If you use the lines above, delete the variable that begins with `CLAUDE_CODE_USE_` from Claude Code's settings or your shell. If you have no claude.ai login, set `ANTHROPIC_AUTH_TOKEN` to any text too, because Claude Code doesn't start without a login or a key.

## Cline

For OpenAI's models:

```bash
cline auth --provider openai-native --apikey "$OPENAI_API_KEY" \
  --modelid gpt-6.3-astra --baseurl http://127.0.0.1:9930/v1
```

For Claude the command takes no address:

```bash
cline auth --provider anthropic --apikey "$ANTHROPIC_API_KEY" \
  --modelid claude-opus-5-6
```

Then add `"baseUrl": "http://127.0.0.1:9930/v1",` above the `apiKey` in `~/.cline/data/settings/providers.json`.

## Codex

Codex needs an OpenAI API key here, since a ChatGPT login can't go through a gateway. Export it as `OPENAI_API_KEY`, for `wye run codex` as well. The first line has to stand above every `[section]` in the file.

```toml ~/.codex/config.toml
model_provider = "wye"

[model_providers.wye]
name = "Wye"
base_url = "http://127.0.0.1:9930/v1"
env_key = "OPENAI_API_KEY"
```

## Continue

```yaml ~/.continue/config.yaml
name: My config
version: 1.0.0
schema: v1
models:
  - name: Claude Opus
    provider: anthropic
    model: claude-opus-5-6
    apiKey: ${{ secrets.ANTHROPIC_API_KEY }}
    apiBase: http://127.0.0.1:9930/v1
  - name: GPT Astra
    provider: openai
    model: gpt-6.3-astra
    apiKey: ${{ secrets.OPENAI_API_KEY }}
    apiBase: http://127.0.0.1:9930/v1
```

## Copilot CLI

```json ~/.copilot/providers.json
{
  "providers": [
    {
      "name": "claude",
      "type": "anthropic",
      "baseUrl": "http://127.0.0.1:9930",
      "apiKey": "<your Anthropic key>"
    },
    {
      "name": "openai",
      "type": "openai",
      "wireApi": "responses",
      "baseUrl": "http://127.0.0.1:9930/v1",
      "apiKey": "<your OpenAI key>"
    }
  ],
  "models": [
    { "id": "claude-opus-5-6", "provider": "claude" },
    { "id": "gpt-6.3-astra", "provider": "openai" }
  ]
}
```

Start Copilot again and pick the model with `/model`. The models that come with a Copilot subscription don't go through Wye, because GitHub runs them.

## Crush

```json ~/.config/crush/crush.json
{
  "providers": {
    "anthropic": { "base_url": "http://127.0.0.1:9930" },
    "openai": { "base_url": "http://127.0.0.1:9930/v1" }
  }
}
```

## Goose

```yaml ~/.config/goose/config.yaml
ANTHROPIC_HOST: http://127.0.0.1:9930
OPENAI_HOST: http://127.0.0.1:9930
```

## Grok Build

```toml ~/.grok/config.toml
[model.opus]
model = "claude-opus-5-6"
api_backend = "messages"
base_url = "http://127.0.0.1:9930/v1"
env_key = "ANTHROPIC_API_KEY"

[model.astra]
model = "gpt-6.3-astra"
api_backend = "responses"
base_url = "http://127.0.0.1:9930/v1"
env_key = "OPENAI_API_KEY"
```

`grok -m opus` starts it with the first one. For a session's title Grok Build also asks for `grok-4.6`. Your provider refuses that request, and the session goes on without a title.

## Hermes Agent

```yaml ~/.hermes/config.yaml
model:
  provider: wye
  default: claude-opus-5-6
providers:
  wye:
    base_url: http://127.0.0.1:9930
    api_mode: anthropic_messages
    key_env: ANTHROPIC_API_KEY
    session_affinity_header: x-session-id
```

For OpenAI's models, use the address with `/v1`, `codex_responses` and `OPENAI_API_KEY`.

## Kilo Code

```json ~/.config/kilo/kilo.jsonc
{
  "provider": {
    "anthropic": { "options": { "baseURL": "http://127.0.0.1:9930/v1" } },
    "openai": { "options": { "baseURL": "http://127.0.0.1:9930/v1" } }
  }
}
```

## Mistral Vibe

```toml ~/.vibe/config.toml
active_model = "opus"

[[providers]]
name = "wye"
api_base = "http://127.0.0.1:9930"
api_style = "anthropic"
api_key_env_var = "ANTHROPIC_API_KEY"

[[models]]
name = "claude-opus-5-6"
provider = "wye"
alias = "opus"
```

The first line has to stand above every `[section]` in the file. For OpenAI's models, use the address with `/v1`, `openai-responses` and `OPENAI_API_KEY`.

## OpenClaw

```json ~/.openclaw/openclaw.json
{
  "models": {
    "providers": {
      "anthropic": { "baseUrl": "http://127.0.0.1:9930" },
      "openai": { "baseUrl": "http://127.0.0.1:9930/v1" }
    }
  }
}
```

## OpenCode

```json ~/.config/opencode/opencode.jsonc
{
  "$schema": "https://opencode.ai/config.json",
  "providers": {
    "anthropic": { "settings": { "baseURL": "http://127.0.0.1:9930/v1" } },
    "openai": { "settings": { "baseURL": "http://127.0.0.1:9930/v1" } }
  }
}
```

## Pi

```json ~/.pi/agent/models.json
{
  "providers": {
    "anthropic": {
      "baseUrl": "http://127.0.0.1:9930",
      "compat": { "sendSessionAffinityHeaders": true }
    },
    "openai": { "baseUrl": "http://127.0.0.1:9930/v1" }
  }
}
```

## Qwen Code

```json ~/.qwen/settings.json
{
  "outboundCorrelation": { "allowDynamicHeaderValues": true },
  "modelProviders": {
    "anthropic": [
      {
        "id": "claude-opus-5-6",
        "envKey": "ANTHROPIC_API_KEY",
        "baseUrl": "http://127.0.0.1:9930",
        "generationConfig": {
          "customHeaders": { "x-session-id": "${session_id}" }
        }
      }
    ],
    "openai": [
      {
        "id": "gpt-6.3-astra",
        "envKey": "OPENAI_API_KEY",
        "baseUrl": "http://127.0.0.1:9930/v1",
        "generationConfig": {
          "customHeaders": { "x-session-id": "${session_id}" }
        }
      }
    ]
  }
}
```

Pick the model with `/model`.

## What doesn't work

Gemini CLI speaks only Google's own API, and Wye doesn't pass that on. [Warp](https://docs.warp.dev/agents/inference/custom-inference-endpoint/) and the [Grok Build app](https://docs.grok.com/build/agents-window/help/models-and-usage/api-keys) send every request through their makers' servers, which can't reach a gateway on your machine.

## What the log says

Every agent's requests are in the [log](usage.md) with their model, tokens and time, and the tools the model called.

Most agents send the id of their session as well, in a header. From Wye 0.3 on, the log has it. Wye 0.2 reads only the headers of Claude Code and Codex.

| Agent | Session in the log |
|---|---|
| Claude Code, Codex, Kilo Code, OpenCode | Yes, with its subagents |
| Crush, Goose, Grok Build, Mistral Vibe | Yes |
| Hermes Agent, Pi, Qwen Code | Yes, with the files above |
| OpenClaw | For a Claude model that you list in its file with `"compat": { "sendSessionAffinityHeaders": true }` |
| Aider, Cline, Continue, Copilot CLI | No |

From Wye 0.3 on, the log also says which program sent a request, as the program calls itself: `claude-cli/2.1.358`, `codex_exec/0.180.0` or `opencode/latest/2.7.0/cli`. Goose gives no name. Aider, Cline, Continue, Hermes Agent and OpenClaw give that of a library they use, such as `OpenAI/Python`.

`wye report` shows what each session cost, and with [several providers](providers.md#sharing-sessions-between-providers) a session stays with one of them. A subagent of Crush, Goose, Grok Build or Hermes Agent is a session of its own.

Only Claude Code and Codex say what each request was for. `wye report` counts the others' as `(unclassified)`, except for the subagents of Kilo Code and OpenCode.

## Versions

I tried these on December 30, 2026. The links go to what each agent's documentation says about the setting.

| Agent | Version |
|---|---|
| [Aider](https://aider.chat/docs/config/aider_conf.html) | 0.86.2 |
| [Claude Code](https://code.claude.com/docs/en/llm-gateway-connect) | 2.1.358 |
| [Cline](https://docs.cline.bot/cli/cli-reference) | CLI 3.0.77 |
| [Codex](https://learn.chatgpt.com/docs/config-file/config-reference) | 0.180.0 |
| [Continue](https://docs.continue.dev/reference) | CLI 1.5.47 |
| [Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-llm-models) | 1.0.126 |
| [Crush](https://crush.charm.land/providers/custom/) | 1.2.1 |
| [Goose](https://goose-docs.ai/docs/getting-started/providers/) | 1.64.0 |
| [Grok Build](https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-pager/docs/user-guide/11-custom-models.md) | 1.0.122 |
| [Hermes Agent](https://hermesagent.com/docs/integrations/providers) | 1.1.2 |
| [Kilo Code](https://kilo.ai/docs/ai-providers/openai-compatible) | CLI 7.11.3 |
| [Mistral Vibe](https://docs.mistral.ai/vibe/code/cli/configuration-reference) | 3.2.9 |
| [OpenClaw](https://docs.openclaw.ai/gateway/config-tools/custom-providers) | 2026.12.24 |
| [OpenCode](https://opencode.ai/docs/providers) | 2.7.0 |
| [Pi](https://docs.earendil.com/pi/latest/models) | 1.12.0 |
| [Qwen Code](https://qwenlm.github.io/qwen-code-docs/en/users/configuration/model-providers/) | 0.35.0 |
