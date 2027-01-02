# Teams

One gateway can serve a whole team. It holds the provider's API key, each developer gets a token instead, and the log says whose request was whose. If your team only uses Claude Code on Anthropic's API, [the Claude Console](compare.md#when-to-use-something-else) may be all you need.

I'm a team of one, and on a subscription, so the setup on this page has only run against a mock of Anthropic's API so far. If you try it, please [tell me how it goes](https://github.com/askrid/wye/issues).

## Starting the gateway

1. On your own machine, write the config and make a token for the first developer.

   ```bash
   wye init --shared -c wye.toml
   wye token alice -c wye.toml
   ```

   The config has an entry for Anthropic and one for OpenAI. If you use only one of them, delete the other. The second command prints Alice's token, and [the config keeps only its hash](tokens.md#making-a-token). In Wye 0.2 it's `wye token issue alice -c wye.toml --out alice.token`, and the first command writes no entry for OpenAI unless you add `--openai`.

2. [Run the gateway on a server](server.md) with this config. The server is also where your API keys go. It needs [a certificate](server.md#https), because your team sends it tokens and prompts.

## What each developer does

```bash
export WYE_URL=https://wye.example.com
export WYE_TOKEN=<their token>
wye run claude
```

That needs Wye on the developer's machine (in Wye 0.2 the command is `wye claude`). Without it, plain `claude` reads the address and the token from `~/.claude/settings.json`, and so does VS Code:

```json ~/.claude/settings.json
{
  "env": {
    "ANTHROPIC_BASE_URL": "https://wye.example.com",
    "ANTHROPIC_AUTH_TOKEN": "<their token>",
    "CLAUDE_CODE_GATEWAY_HINT_HEADERS": "1",
    "CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING": "1"
  }
}
```

The third line lets Claude Code say which requests are subagents, compactions or side work. The last one shows a long file write as it's written, which Claude Code otherwise does only without a gateway.

`wye run` starts [other agents](coding-agents.md#for-one-session) the same way. In an agent's own settings, the server's address goes in place of `http://127.0.0.1:9930`, and the token in place of the API key.

## Signing in with company accounts

In a large team, somebody would have to make a token for everyone who joins and delete it when they leave. Claude Code 2.1.347 and newer can use your company's single sign-on (SSO) instead, which is Okta, Entra ID or another OpenID Connect service. It sends the gateway the ID token it gets, and Wye checks that token itself.

Register Claude Code with the service as [Anthropic's guide](https://code.claude.com/docs/en/llm-gateway-rollout#set-up-sign-in-with-company-accounts) describes. Then tell the gateway whose tokens to trust:

```toml wye.toml
[[auth.identity_providers]]
issuer = "https://acme.okta.com"
audience = "0oa1b2c3d4"      # the client ID Okta gave Claude Code
subject_claim = "email"      # the name in the log; the default is `sub`
```

And put the address and the sign-in into Claude Code's managed settings on every machine:

```json managed-settings.json
{
  "env": {
    "ANTHROPIC_BASE_URL": "https://wye.example.com",
    "CLAUDE_CODE_GATEWAY_HINT_HEADERS": "1",
    "CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING": "1"
  },
  "inferenceIdpOidc": {
    "clientId": "0oa1b2c3d4",
    "issuer": "https://acme.okta.com",
    "redirectPort": 53180
  }
}
```

Everyone then runs plain `claude`. Someone who loses their company account loses the gateway as well, once their last ID token runs out. [Okta](https://developer.okta.com/docs/api/openapi/okta-oauth/guides/overview) and [Entra ID](https://learn.microsoft.com/en-us/entra/identity-platform/configurable-token-lifetimes) make ID tokens for an hour unless you change that.

Wye reads the service's public keys at the address in `issuer` when it starts, and again every five minutes, so the service can change its keys without you. If the service doesn't answer later on, the keys that Wye has stay in use. Without any, the gateway doesn't start.

If Wye can't reach the service, or if the service's certificate comes from a CA of your company, save the keys in a file next to the config and name it in `jwks_file`. Their address is the `jwks_uri` in the service's `/.well-known/openid-configuration`. When the service signs with a new key, requests get a 401 until you save the file again. Wye 0.2 needs such a file for every service, with `algorithm = "RS256"` next to it, and a restart when the file changes.

I have tested this with keys of my own, but I haven't signed in with a real service yet. I have only checked that Wye can read the keys of Okta, Entra ID, Auth0, Google, GitHub, GitLab.com and Buildkite.

## GitHub Actions

A workflow can use the token GitHub gives it, so the repository holds no secret:

```toml wye.toml
[[auth.identity_providers]]
issuer = "https://token.actions.githubusercontent.com"
audience = "wye"
subject_claim = "repository"

[[auth.identity_providers.grants]]
claim = "repository_owner"
value = "acme"
models = ["claude-sonnet-*", "claude-haiku-*"]
```

Never leave out the grant. GitHub signs such a token for any workflow in any repository, so without it all of GitHub could use your key. From Wye 0.3 on, the gateway doesn't start without it.

GitHub's own runners reach your gateway over the internet, so if it isn't open to that, use runners of your own. Wye 0.2 also needs `algorithm = "RS256"` and [GitHub's keys in a file](#signing-in-with-company-accounts).

In the workflow, Claude Code runs a small script whenever it needs a fresh token:

```yaml .github/workflows/review.yml
permissions:
  id-token: write
  contents: read
steps:
  - uses: actions/checkout@v7
    with:
      fetch-depth: 2  # the last commit and its parent
  - run: npm install -g @anthropic-ai/claude-code
  - run: >
      claude -p "review the last commit"
      --settings '{"apiKeyHelper": "sh wye-token.sh"}'
    env:
      ANTHROPIC_BASE_URL: https://wye.example.com
      CLAUDE_CODE_API_KEY_HELPER_TTL_MS: "240000"
```

The script asks GitHub for a token that is meant for Wye:

```sh wye-token.sh
curl -fsS -H "Authorization: bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
  "$ACTIONS_ID_TOKEN_REQUEST_URL&audience=wye" | jq -r .value
```

## Limits

A token can allow less than the config does, but never more. Bob's leaves out Opus:

```toml wye.toml
[[auth.tokens]]
name = "bob"
sha256 = "0c651aa63a9c0d1ecd69f20d9c957ef561c801b4c636720ad96b5c48d5d881e4"
models = ["claude-sonnet-*", "claude-haiku-*"]
```

If Bob helps only until the end of March, add `expires = 2027-04-01`, and his token [expires by itself](tokens.md#revoking-a-token).

People who sign in with company accounts get their models from `grants`, for example by group ([the rules](tokens.md#tokens-from-somebody-else)).

There is no budget per person. Wye keeps no running totals, since its replicas would have to share them. To cap spending, give the gateway an API key from a workspace of its own in the Claude Console and set that workspace's [monthly limit](https://platform.claude.com/docs/en/manage-claude/workspaces#setting-workspace-limits).

## Who used what

The usage log has a line for each request, with the name from the token if Wye accepted it. On the server, [`wye report`](usage.md) makes a table by caller from it, with the tokens of each and what they cost. A container prints the lines instead of keeping them in a file, so there the command is longer:

```bash
docker logs wye 2>/dev/null | docker exec -i wye wye report -
```

This is the report on Alice alone:

```bash
docker logs wye 2>/dev/null |
  jq -c 'select(.subject == "alice")' |
  docker exec -i wye wye report -
```

Wye 0.2 has no such table, and needs [prices in its config](usage.md#prices) to count costs.

A container's output is a poor place to keep these lines. Send them to [OpenTelemetry](opentelemetry.md), or write them to a mounted folder. For that, end the `docker run` command with `serve --usage-log /logs/usage.jsonl`, and let the container's user, 65532, write to the folder.

## When someone leaves

[Delete their entry](tokens.md#revoking-a-token) from the config. Someone who signs in with a company account needs nothing more than [the end of that account](#signing-in-with-company-accounts).

Wye 0.2 can't revoke a single token, so give it short lifetimes, with `--ttl 1d` for one token or `max_gateway_token_ttl = "1d"` in the config for all of them.

## Changing the config

If the config is in a repository, CI can check a change to it before anyone merges it. It needs no API key for that, since `--offline` leaves out the keys and the providers:

```bash
git fetch origin main
git show FETCH_HEAD:wye.toml > old.toml
wye check --offline -c wye.toml --against old.toml
```

`wye check` runs the [policy tests](commands.md#wye-check) next to the config, each a request with the answer the gateway should give. `--against` lists every setting that differs from the config on `main`. If the config names a `jwks_file`, compare it with a checkout of `main` in another folder, because Wye looks for that file next to each config. The command exits with 1 if a test fails, and with 3 if the change lets anyone do more, or sends requests or usage records to an address that got none before. Wye 0.2 has `wye policy-test` and `wye policy-diff` for this.

Someone should still read every change to this file. A line that begins with `changes:` can matter too, though the exit status stays 0. Another `provider_key` or `workspace_id` decides who pays, and so can one of the `headers`. Keys and headers can come from a command that runs on the gateway's machine, and whoever made the certificates in a `ca_file` can read the traffic. For `[[aliases]]`, `[pricing]` and the other optional sections, `wye check` says that they differ, but not how.

Once the new file is on the server, the gateway [uses it by itself](config.md).

[examples/team/wye.toml](../examples/team/wye.toml) is a complete config with company sign-in and GitHub Actions, and its tests are next to it.
