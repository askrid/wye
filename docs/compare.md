# Other gateways

The gateways I tried had a database, a dashboard and a translation layer. I didn't need them, so Wye has none. If you do, one of these may fit better.

## When to use something else

- **One API for many providers.** [LiteLLM](https://github.com/BerriAI/litellm) calls more than a hundred of them in OpenAI's format, with keys, budgets and an admin page. [OpenRouter](https://openrouter.ai) does it as a service, so you run nothing.
- **Budgets, rate limits and filters.** [agentgateway](https://agentgateway.dev) has them, and handles MCP, A2A and Kubernetes' Gateway API as well. It's also written in Rust and is the closest to Wye. [Bifrost](https://github.com/maximhq/bifrost) has budgets, rate limits and a web page to set them.
- **A team that only uses Claude Code on Anthropic's API.** People can sign in to it with a [Claude Console](https://platform.claude.com) account. Everyone then has a key of their own, you can set [a monthly limit for each person](https://platform.claude.com/docs/en/manage-claude/workspaces#claude-code-workspace), and there's nothing to run.
- **Only Claude Code, with company accounts.** [Anthropic's own gateway](https://code.claude.com/docs/en/claude-apps-gateway) is part of the `claude` program and tested with each release. It can cap what each developer spends per day, week or month. It needs a PostgreSQL database.
- **Only your own numbers.** [ccusage](https://github.com/ryoppippi/ccusage) adds up the logs Claude Code already writes, with no gateway.
- **One app on one provider.** You probably need no gateway.

## What Wye is for

- Seeing which subagent, prompt or tool the tokens went to, and which requests found the prompt cache gone.
- Giving people and services [a token](tokens.md) and keeping the API key.
- [Moving a request](providers.md) to a second provider when the first is overloaded.
- [Finding out](models.md) which requests a newer model would refuse, before you switch.
- Keeping all of that in one file that you can review, and [test in CI](teams.md#changing-the-config).

It is one small program without a database, and it [adds little](benchmarks.md) to a request.

## What it won't do

**Translate between APIs.** Claude goes through Anthropic's API and GPT through OpenAI's. Those keep changing. Within a year, Anthropic's newer models stopped taking fixed thinking budgets, sampling settings and prefilled answers. A gateway that translates has to catch up each time.

**Count across requests.** Budgets and rate limits need a database that all replicas share. Your provider already has both, [per workspace](teams.md#limits).

**Change what you asked for.** It doesn't rewrite prompts, answer from a cache, or quietly use a cheaper model. A request runs as it was sent or fails with a reason.

**Read what you wrote.** It doesn't filter content or look for secrets in it.

**Have a dashboard.** The settings are a file, and `wye report` prints the numbers. If you want charts, [send them to OpenTelemetry](opentelemetry.md).
