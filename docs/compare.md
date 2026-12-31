# Other gateways

Wye leaves out a great deal that other gateways have, so for many teams one of them is the better choice. For each job below I name the one I would pick. I have run LiteLLM, agentgateway and Bifrost for the [benchmarks](benchmarks.md), and I know the rest from their documentation. If I describe your project wrongly, please [tell me](https://github.com/askrid/wye/issues), so that I can correct it.

## When to use something else

- For many providers behind one API, I would take [LiteLLM](https://github.com/BerriAI/litellm). It calls more than a hundred of them in OpenAI's format, and has keys, budgets and an admin page. [OpenRouter](https://openrouter.ai) does this as a service, so you don't have to run anything.
- For budgets, rate limits and filters there is [agentgateway](https://agentgateway.dev), which also handles MCP, A2A and Kubernetes' Gateway API. It is written in Rust as well, and of all these it is the closest to Wye. [Bifrost](https://github.com/maximhq/bifrost) has budgets and rate limits too, with a web page to set them.
- If your team only uses Claude Code on Anthropic's API, everyone can sign in with a [Claude Console](https://platform.claude.com) account. Each person then has a key of their own, and you can set [a monthly limit for each of them](https://platform.claude.com/docs/en/manage-claude/workspaces#claude-code-workspace). You don't have to run anything for this either.
- If people should sign in to Claude Code with their company accounts, [Anthropic's own gateway](https://code.claude.com/docs/en/claude-apps-gateway) is part of the `claude` program and is tested with each release. It can cap what each developer spends per day, week or month. It needs a PostgreSQL database.
- To see only your own numbers, you don't need a gateway. [ccusage](https://github.com/ryoppippi/ccusage) adds up the logs that Claude Code already writes.
- With one app on one provider, you may not need a gateway either.

## When to use Wye

Wye passes requests on as they came and keeps count of the tokens. It shows which subagent, prompt or tool they went to, and which requests missed the prompt cache. For a team it holds the API key and gives each person or service [a token](tokens.md) instead. It can [move a request](providers.md) to a second provider when the first is overloaded. Before you switch to a newer model, it can [tell you](models.md) which of your requests that model would reject.

It is one small program without a database, and it [adds little time](benchmarks.md) to a request. The settings are one file, which you can review and [test in CI](teams.md#changing-the-config).

## What it doesn't do

Wye doesn't translate between APIs. Claude goes through Anthropic's API and GPT through OpenAI's, and both keep changing. Within a year, Anthropic's newer models stopped taking fixed thinking budgets, sampling settings and prefilled answers. A gateway that translates has to follow every such change. That is a lot of work, and LiteLLM already does it.

Budgets and rate limits are missing too. They need one count for everybody, so all copies of the gateway would have to share a database. Your provider already has both limits, [per workspace](teams.md#limits).

A request runs as it was sent, or it fails with a reason. Wye never rewrites a prompt, answers from a cache or picks a cheaper model than the one you asked for, and it doesn't look for secrets in what you send. I [plan one exception](roadmap.md#next), a smaller model for small background requests, and you would have to turn it on.

There is no dashboard. `wye report` prints the numbers, and if you would like charts, [OpenTelemetry or Prometheus](opentelemetry.md) can have them too.
