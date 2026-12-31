# Teams

One gateway can serve a whole team. It holds the provider's API key, each developer gets a token instead, and the log says whose request was whose. If your team only uses Claude Code on Anthropic's API, [the Claude Console](compare.md#when-to-use-something-else) may be all you need.

I use Wye alone and on a subscription. The setup on this page has only run against a stand-in for Anthropic so far, so if you try it, please [tell me how it goes](https://github.com/askrid/wye/issues).

## Starting the gateway

1. On your own machine, write the config and make a token for the first developer.

   ```bash
   wye init --shared -c wye.toml
   wye token alice -c wye.toml
   ```

   The config has an entry for Anthropic and one for OpenAI. If you use only one of them, delete the other. The second command prints Alice's token, and [the config keeps only its hash](tokens.md#making-a-token). In Wye 0.2 it's `wye token issue alice -c wye.toml --out alice.token`, and the first command writes no entry for OpenAI unless you add `--openai`.

2. On the server, next to `wye.toml` and with your API keys in `ANTHROPIC_API_KEY` and `OPENAI_API_KEY`, start the gateway.

   ```bash
   docker run -d --name wye --restart unless-stopped \
     -p 127.0.0.1:8080:8080 \
     -v ./wye.toml:/etc/wye/wye.toml:ro \
     -e ANTHROPIC_API_KEY -e OPENAI_API_KEY \
     ghcr.io/askrid/wye:0.2
   ```

3. Put something with a certificate in front, such as [Caddy](server.md#https). Wye speaks plain HTTP, so the command above opens the port only to the server itself.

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
algorithm = "RS256"
jwks_file = "okta.jwks"      # Okta's public keys, saved next to the config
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

The address of the public keys is the `jwks_uri` in the service's `/.well-known/openid-configuration`. Save them as `okta.jwks`, and in a container mount that file too, with `-v ./okta.jwks:/etc/wye/okta.jwks:ro`.

Wye never fetches these keys. When the service signs with a new key, requests get a 401 until you save the file again, so have a scheduled job do that with `curl -fsS -o okta.jwks <jwks_uri>`. (Wye 0.2 also needs a restart then.) I have tested this with keys of my own, but not yet with a real sign-in service.

## GitHub Actions

A workflow can use the token GitHub gives it, so the repository holds no secret:

```toml wye.toml
[[auth.identity_providers]]
issuer = "https://token.actions.githubusercontent.com"
audience = "wye"
algorithm = "RS256"
jwks_file = "github.jwks"
subject_claim = "repository"

[[auth.identity_providers.grants]]
claim = "repository_owner"
value = "acme"
models = ["claude-sonnet-*", "claude-haiku-*"]
```

Never leave out the grant. GitHub signs such a token for any workflow in any repository, so without it all of GitHub could use your key. From Wye 0.3 on, the gateway doesn't start without it.

Save GitHub's keys from `https://token.actions.githubusercontent.com/.well-known/jwks` as `github.jwks`. GitHub's own runners reach your gateway over the internet, so if it isn't open to that, use runners of your own.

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

People who sign in with company accounts get their models from `grants`, for example by group ([the rules](tokens.md#tokens-from-somebody-else)).

There is no budget per person. Wye keeps no running totals, since its replicas would have to share them. To cap spending, give the gateway an API key from a workspace of its own in the Claude Console and set that workspace's [monthly limit](https://platform.claude.com/docs/en/manage-claude/workspaces#setting-workspace-limits).

## Who used what

The container prints a line per request, with the name from the token if Wye accepted it. [The report](usage.md) has a table by caller, with the tokens of each and what they cost:

```bash
docker logs wye 2>/dev/null | wye report -
```

This is the report on Alice alone:

```bash
docker logs wye 2>/dev/null |
  jq -c 'select(.subject == "alice")' | wye report -
```

Wye 0.2 has no such table, and needs [prices in its config](usage.md#prices) to count costs.

A container's output is a poor place to keep these lines. Send them to [OpenTelemetry](opentelemetry.md), or write them to a mounted folder. For that, end the `docker run` command with `serve --usage-log /logs/usage.jsonl`, and let the container's user, 65532, write to the folder.

## When someone leaves

[Delete their entry](tokens.md#ending-a-token) from the config. Someone who signs in with a company account needs nothing more than [the end of that account](#signing-in-with-company-accounts).

Wye 0.2 can't end a single token early, so give it short lifetimes, with `--ttl 1d` for one token or `max_gateway_token_ttl = "1d"` in the config for all of them.

## Changing the config

If the config is in a repository, CI can check a change to it before anyone merges it. It needs no API key for that, since `--offline` leaves out the keys and the providers:

```bash
git fetch origin main
git worktree add --detach ../main FETCH_HEAD
wye check --offline -c wye.toml --against ../main/wye.toml
```

`wye check` runs the [policy tests](commands.md#wye-check) next to the config, each a request with the answer the gateway should give. `--against` lists every setting that differs from the config on `main`, which needs a checkout of its own because its `.jwks` files are read from the folder it's in. The command exits with 1 if a test fails, and with 3 if the change lets anyone do more, or sends requests or usage records to an address that got none before. Wye 0.2 has `wye policy-test` and `wye policy-diff` for this.

Someone should still read every change to this file. A line that begins with `changes:` can matter too, though the exit status stays 0. Another `provider_key` or `workspace_id` decides who pays, and whoever made the certificates in a `ca_file` can read the traffic. For `[[aliases]]`, `[pricing]` and the other optional sections, `wye check` says that they differ, but not how.

Once the new file is on the server, the gateway [uses it by itself](config.md), unless [a container](server.md#docker) keeps it from seeing the file.

[examples/team/wye.toml](../examples/team/wye.toml) is a complete config with company sign-in and GitHub Actions, and its tests are next to it.
