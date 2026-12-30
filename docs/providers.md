# Several providers

When Anthropic turns a request away, Wye can send it to another place that serves the same model, and the client sees only the answer. Each place is an `[[upstreams]]` entry in the config, with an API key of its own. A subscription can't move, because a Claude login works only at Anthropic.

## A second provider for bad days

```toml wye.toml
[[upstreams]]
provider_key = { env = "ANTHROPIC_API_KEY" }

[[upstreams]]
id = "aws"
provider = "claude-platform-aws"
base_url = "https://aws-external-anthropic.us-west-2.api.aws"
workspace_id = "wrkspc_01AbCdEf23GhIj"
provider_key = { env = "CLAUDE_PLATFORM_AWS_KEY" }
standby = true               # only when the first can't take a request
```

A request moves when the first provider answers 429 or 529 or can't be reached, and only before any of the answer has gone to the client. Other errors go back to the client as they came, because the provider may have started on the request. Claude Code and the SDKs try such a request again by themselves.

Requests over 8 MiB don't move either. Wye would have to keep a copy of the whole body to send it again.

In the log, `upstream` names the provider that answered, or the last one tried, and `failovers` lists the providers that didn't take the request.

## What counts as a second provider

Anthropic sets rate limits per organization, so a second key from the same organization runs into the same limit. You need another organization or another platform. Claude Platform on AWS is run by Anthropic, has the same models, and has [capacity of its own](https://platform.claude.com/docs/en/build-with-claude/claude-platform-on-aws). A new account there starts with the lowest rate limits, so ask for higher ones before you need them.

## What a session loses when it moves

- **The prompt cache.** It belongs to one account, so the turn that moves pays for its whole context again. The next turn goes back to the first provider.
- **Earlier reasoning.** Opus 5.6, Sonnet 5.6, Sonnet 5.5, Haiku 5.5 and Fable 5.2 can read their own earlier thinking only in the account that wrote it. Another account answers [without it](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking#account-bound-thinking).
- **Sometimes the answer.** Claude Code [can get a 403](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking#another-organization-403) when a conversation goes on in another organization, and an account at Claude Platform on AWS always has an organization of its own. If you get that error, send the prompt again once Anthropic takes requests, or start a new session.
- **Stored OpenAI conversations.** If the first turn went to the second account, later turns that name it with `previous_response_id` go back to the first and get a 404. Use a single OpenAI upstream for apps that do this.

I have tested moves against servers of my own, not with two real accounts, so try a move yourself before you count on it.

## Sharing sessions between providers

Without `standby`, the providers share the sessions, and `weight = 3` gives one of them three times as many. A session stays with its provider, which keeps its prompt cache in use. Wye goes by the session id that [the agent sends](coding-agents.md#what-the-log-says), or else by the name in the token. Requests with neither all go to the same provider.

This shows which one a session gets:

```bash
wye explain --session <id> request.json
```

When you add or remove a provider, or change its `id` or `weight`, some sessions move to another one, and each pays for its whole context again. For 400,000 tokens of Opus 5.6 that's $2.00 to $3.20, where reading them from the cache costs $0.08.

## The providers

Wye doesn't look at the model when it picks, so all the Claude providers you list have to serve every model you use.

- **`anthropic`** is the default.
- **`claude-platform-aws`** needs the address with your region, a workspace id, and an API key from the AWS Console. AWS also has short-term keys, but they end after 12 hours at most, and Wye reads a key only when it starts.
- **`bedrock`** takes `https://bedrock-mantle.<region>.api.aws/anthropic` and a Bedrock API key. Opus 5.6, Sonnet 5.6 and Fable 5.2 aren't there. AWS has them [only at `bedrock-runtime`](https://docs.aws.amazon.com/bedrock/latest/userguide/models-endpoint-availability.html), under names such as `us.anthropic.claude-opus-5-6`, and Wye 0.2 can't send such a name. `bedrock-mantle` also [lacks](https://platform.claude.com/docs/en/build-with-claude/claude-in-amazon-bedrock#features-not-supported) web search, web fetch, code execution and uploaded files, and takes no images or documents by URL.
- **`openai`** serves the Responses and Chat Completions APIs, beside any Claude providers.

I haven't yet run Claude Platform on AWS or Bedrock against the real services, and I haven't tried Microsoft Foundry on Azure at all. Google's Vertex AI is [planned](roadmap.md#next).

An upstream that passes on your own login has to be the only one for its API. If `wye init` set you up that way, a second provider means giving Wye an API key for the first as well. When Wye runs as a service, put the keys in files, as in `provider_key = { file = "anthropic.key" }`, since a service doesn't see the variables in your shell.
