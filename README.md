# <img src="site/assets/icon-pipe.svg" alt="" width="36" align="absmiddle"> Wye

[![ci](https://img.shields.io/github/actions/workflow/status/askrid/wye/ci.yml?branch=main&label=ci)](https://github.com/askrid/wye/actions/workflows/ci.yml) [![release](https://img.shields.io/github/v/release/askrid/wye)](https://github.com/askrid/wye/releases) [![license](https://img.shields.io/github/license/askrid/wye)](LICENSE)

**Lightweight LLM gateway**

Wye sits between your coding agents or your apps and the model provider. Requests for Anthropic's Messages API and OpenAI's Responses and Chat Completions APIs go through as they were sent, and Wye writes down how many tokens each one took. That adds about a third of a millisecond. Wye is one Rust program with one config file, and it has no database and no dashboard.

There are [good gateways](https://askrid.github.io/wye/docs/compare/) that do a great deal more. I needed only a small part of that, so I wrote a small one. It is named after the pipe fitting, which has no dashboard either.

## Getting started

This installs Wye on macOS or Linux:

```bash
curl -LsSf https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
```

Then, in a new terminal, this keeps it running in the background:

```bash
wye init
wye service install
```

After that, `wye claude` starts Claude Code through Wye. From version 0.3 on, the command is `wye run claude`. Your API key or Claude login goes on to the provider, and Wye doesn't keep it. The documentation has the settings for Codex, OpenCode, Copilot CLI, Goose and [eleven other agents](https://askrid.github.io/wye/docs/coding-agents/), and for [your own apps](https://askrid.github.io/wye/docs/apps/).

## Where the tokens go

Every request leaves [one line in a log](https://askrid.github.io/wye/docs/usage/), without any of its text, and `wye report` adds the lines up. This is two months of Claude Code:

```
$ wye report
...
By request class
                                      cache  cache         time  time
  class           reqs  input output   read  write    hit model tools
  all            19934    13M    20M   6.2G   141M  97.6%   56h   96h
  main            7520    18K   8.5M   3.6G    90M  97.6%   24h   56h
  subagent        7101    14K   8.2M   1.8G    44M  97.6%   22h   40h
...
```

The class `main` is the conversation itself, without its subagents. [102 of its 7,520 requests](https://askrid.github.io/wye/docs/usage/#cache-misses) came after a break of more than an hour, when the cache had expired and the whole conversation had to be processed again. They account for 52M of the 90M tokens that `main` wrote to the cache.

## What else it does

- On a server, Wye holds the API key, and each teammate, service or CI job gets [a token of its own](https://askrid.github.io/wye/docs/teams/).
- When a provider is overloaded, a request can go to [a second one](https://askrid.github.io/wye/docs/providers/).
- Before you move to a newer model, Wye can tell you [which of your requests would be rejected](https://askrid.github.io/wye/docs/models/).
- All settings are in one file, and you can [test a change to it in CI](https://askrid.github.io/wye/docs/teams/#changing-the-config).

## Speed

I measured these gateways on the same kind of AWS machine, with a stand-in for the provider. The numbers are medians.

| Gateway | Added time | CPU per request | Memory after load |
|---|--:|--:|--:|
| Wye | 0.33 ms | 63 µs | 194 MB |
| [KrakenD](https://github.com/krakend/krakend-ce) 3.0 CE (Go) | 0.46 ms | 105 µs | 279 MB |
| [agentgateway](https://github.com/agentgateway/agentgateway) 1.7 (Rust) | 0.91 ms | 118 µs | 405 MB |
| [Bifrost](https://github.com/maximhq/bifrost) 2.3 (Go) | 3.2 ms | 506 µs | 5,400 MB |

KrakenD is faster with large answers, and agentgateway with the first requests after it starts. A newer agentgateway may also do better than 1.7 did, because [since 1.8](https://github.com/agentgateway/agentgateway/releases/tag/v1.8.0) it passes these requests on without parsing them. I measured LiteLLM too, but [a mistake of mine](https://askrid.github.io/wye/docs/benchmarks/#results) slowed it down, so it's missing here until I have measured it again. I know Wye better than the others, so if I set one of them up badly, please [tell me](https://github.com/askrid/wye/issues). The [benchmarks page](https://askrid.github.io/wye/docs/benchmarks/) lists all the numbers and explains how to reproduce them.

## What it doesn't do

Wye doesn't translate between APIs, enforce budgets or rate limits, answer from a cache or filter what you send. If you need one of these, [LiteLLM](https://github.com/BerriAI/litellm) or [agentgateway](https://agentgateway.dev) will suit you better.

## Status

I have used Claude Code through Wye with a claude.ai login since October 30, 2026. The other agents, API keys, and Claude on AWS and Google Cloud have only been tested against stand-ins for the providers so far. If you try one of them, I'd like to [hear how it went](https://github.com/askrid/wye/issues), most of all if it didn't work.

The [roadmap](https://askrid.github.io/wye/docs/roadmap/) lists what comes next and the bugs I know of. Help is welcome, and [CONTRIBUTING.md](CONTRIBUTING.md) is the place to start. Please report security problems [privately](SECURITY.md).

Most of the hard work is done by [hyper](https://hyper.rs), [tokio](https://tokio.rs) and [rustls](https://github.com/rustls/rustls). Thank you to everyone who works on them. Wye itself is under the [MIT license](LICENSE).
