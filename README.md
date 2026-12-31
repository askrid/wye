# <img src="site/assets/icon-wye.svg" alt="" width="36" align="absmiddle"> Wye

[![ci](https://img.shields.io/github/actions/workflow/status/askrid/wye/ci.yml?branch=main&label=ci)](https://github.com/askrid/wye/actions/workflows/ci.yml) [![release](https://img.shields.io/github/v/release/askrid/wye)](https://github.com/askrid/wye/releases) [![license](https://img.shields.io/github/license/askrid/wye)](LICENSE)

**LLM gateway without bloat.**

I tried a few gateways and they were heavy, with a database and a dashboard and a translation layer I didn't need. I wanted one binary that passes the API through and logs what each request cost.

So Wye does less. It sits between your coding agent or your app and the model API, and adds about a third of a millisecond. Anthropic Messages, OpenAI Responses, and OpenAI Chat Completions go through as sent, whichever program sends them. One config file, no database, nothing else to run.

## Getting started

On macOS or Linux, this installs `wye`:

```bash
curl -LsSf https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
```

And this runs it in the background. Open a new terminal first if your shell can't find `wye`.

```bash
wye init
wye service install
```

Then start your agent with `wye run claude`. `aider`, `codex`, `goose`, `kilo`, `opencode` and `qwen` work in place of `claude`. (Wye 0.2 needs `wye init --openai` for OpenAI's models, and has only `wye claude` and `wye codex`.) For Copilot CLI, Crush, Pi and others, [Coding agents](https://askrid.github.io/wye/docs/coding-agents/) has the lines to copy.

Your API key or Claude login goes through, and Wye keeps neither. Afterwards `wye report` shows where the tokens went. This is two months of Claude Code:

```
$ wye report
...
By request class
                                      cache  cache         time  time
  class           reqs  input output   read  write    hit model tools
  all            19934    13M    20M   6.2G   141M  97.6% 55h58m 96h08m
  main            7520    18K   8.5M   3.6G    90M  97.6% 24h13m 55h49m
  subagent        7101    14K   8.2M   1.8G    44M  97.6% 21h43m 40h18m
  auxiliary       5064    13M   1.7M   719M   4.7M  97.6% 6h05m     -
  compaction        82   592K   1.2M    35M   883K  95.9% 2h33m     -
  (unclassified)   167   143K   574K   229K   1.1M  15.9% 1h21m     -
...
```

[The documentation](https://askrid.github.io/wye/docs/) goes on from here, with other setups and other ways to install.

## What it does

- **See what you spend.** Every request leaves one line with its model, tokens and time. Once you add prices, it has the cost too. With Claude Code and Codex the line also says which session and subagent the request belongs to, and from 0.3 on with most other agents. ([Usage and cost](https://askrid.github.io/wye/docs/usage/))
- **Give out access.** Each teammate, CI job or service gets a token of its own, which can be limited to certain models, and nobody else needs your API key. ([Teams](https://askrid.github.io/wye/docs/teams/), [Apps](https://askrid.github.io/wye/docs/apps/))
- **Have a second provider ready.** When the first is overloaded or can't be reached, the request goes to the next one. Otherwise a session stays where its prompt cache is. From 0.3 on, one gateway can also send some models to one provider and the rest to another. ([Providers](https://askrid.github.io/wye/docs/providers/))
- **Change models.** The config can give a model a name of your own, so a change is one line. For the models it knows, Wye tells you beforehand which of your requests a newer one would refuse. ([Changing models](https://askrid.github.io/wye/docs/models/))
- **Check changes.** The config is one file, and `wye policy-test` and `wye policy-diff` check a change to it in CI. ([Changing the config](https://askrid.github.io/wye/docs/teams/#changing-the-config))

## What it doesn't do

It doesn't translate between APIs, keep budgets or rate limits, answer from a cache, or filter what you send, and it has no dashboard. For one API over many providers there's [LiteLLM](https://github.com/BerriAI/litellm), and for budgets and rate limits [agentgateway](https://agentgateway.dev), which is written in Rust too. [Other gateways](https://askrid.github.io/wye/docs/compare/) says when I'd use which.

## Speed

I ran four other gateways on the same kind of AWS machine, with the same two cores and the same stand-in for the provider, and divided their numbers by Wye's:

| Gateway | Added time, median | CPU per request | CPU per streamed event | Memory after load |
|---|--:|--:|--:|--:|
| [agentgateway](https://github.com/agentgateway/agentgateway) 1.7 (Rust) | 2.8× | 1.9× | 1.2× | 2.1× |
| [Bifrost](https://github.com/maximhq/bifrost) 2.3 (Go) | 9.7× | 8.1× | 4.0× | 28× |
| [LiteLLM](https://github.com/BerriAI/litellm) 1.105 (Python) | 330× | 220× | 9.8× | 19× |
| [KrakenD](https://github.com/krakend/krakend-ce) 3.0 CE (Go) | 1.4× | 1.7× | 1.4× | 1.4× |

KrakenD moves big answers faster, and agentgateway is quicker on its first requests. [Benchmarks](https://askrid.github.io/wye/docs/benchmarks/) has the numbers themselves and the command to measure them again.

## Status

I've used Claude Code through Wye on a claude.ai subscription since October 30, 2026. API keys, the other agents, Bedrock and Claude Platform on AWS have only been tested against mocks so far, so if you try one, please [tell me how it goes](https://github.com/askrid/wye/issues).

The [roadmap](https://askrid.github.io/wye/docs/roadmap/) has what comes next and what I know to be wrong. If you want to change something yourself, start with [CONTRIBUTING.md](CONTRIBUTING.md). For a security problem, see [SECURITY.md](SECURITY.md). The license is [MIT](LICENSE).
