# Tokens and permissions

A gateway that other machines can reach lets in only callers with a token. The token says who the caller is, until when it's good, and which models it may use. Wye checks its signature with the public key in the config, so it keeps no list of users and asks no other service.

## Making a token

`wye init --shared` makes the signing key and puts its public half in the config. Tokens are signed on your own machine:

```bash
wye token issue alice -c wye.toml --ttl 7d \
  --models 'claude-sonnet-*,claude-haiku-*'
```

Everything after the name is optional. Without `--ttl` the token lasts as long as the config allows, which is 7 days unless you change it.

A client sends the token where it would send an API key, in `Authorization: Bearer` or in `x-api-key`. Wye puts the provider's key in its place and never passes the token on.

A token is a JWT, so a service of your own can make tokens too. Alice's token says this:

```json
{
  "iss": "wye",
  "aud": "wye",
  "sub": "alice",
  "iat": 1798565673,
  "exp": 1799170473,
  "models": ["claude-sonnet-*", "claude-haiku-*"]
}
```

`iss` is always `wye`, and `aud` is the `audience` in the config. The header has `"alg": "EdDSA"` and, as `kid`, the [thumbprint](https://www.rfc-editor.org/rfc/rfc7638) of the public key. Apart from `typ`, Wye allows no other field in the header.

## Tokens from somebody else

Wye also takes tokens from an OpenID Connect provider, such as your company's sign-in or GitHub Actions. [Teams](teams.md#signing-in-with-company-accounts) shows both. A token has to name its key as `kid`, and be signed with that key from the issuer's `jwks_file`, using the `algorithm` in the config. It also needs `iss`, `aud`, `iat`, `exp`, and the claim you set as `subject_claim`. If that is `email`, someone whose token has no email address is refused.

What such a caller may do is up to the grants in the config, and anything the token itself says about models is ignored. A token can match several grants and then gets the models of all of them. If there are grants and it matches none, it may use no model.

Without any grant, every token of the issuer is let in. That's fine for your company's sign-in. At GitHub, GitLab.com, Buildkite and Google anyone can get a token, so there a grant has to say whose you accept. Wye 0.2 also starts without it.

Two limits can surprise you. Wye refuses a token that was signed for longer than `max_gateway_token_ttl`, however little of that time is left. It also refuses a token over 8 KiB, which a long list of groups can cause.

## Models

A caller may use a model if both the config's `models` and the token's allow it. Each is a list of names. A name can end in `*`, which stands for whatever follows, as in `claude-sonnet-*`. For [a name of your own](models.md), Wye checks the model behind the name.

Wye looks only at the request's own `model`. Some requests name a second model further inside, for a tool or as a fallback, and Wye doesn't check the second model. To keep a model out for good, block it at the provider, for the key that the gateway holds. An OpenAI project can [allow or deny models](https://developers.openai.com/api/docs/guides/admin-apis#restrict-model-access-for-projects), and an Anthropic workspace takes [a rate limit of zero](https://platform.claude.com/docs/en/manage-claude/rate-limits-api#set-workspace-rate-limits) for a group of models.

## Output tokens

`max_output_tokens` limits what one request may ask for. It can stand in the config and in a token, which gets it from `--max-output-tokens`, and the lower number counts. Wye compares it with these fields:

| Endpoint | Field |
|---|---|
| `/v1/messages` | `max_tokens` |
| `/v1/responses` | `max_output_tokens` |
| `/v1/chat/completions` | `max_completion_tokens` or `max_tokens` |

Claude Code asks for 128,000 tokens with current models. Under a lower limit, all its requests get a 403 until you set [`CLAUDE_CODE_MAX_OUTPUT_TOKENS`](https://code.claude.com/docs/en/env-vars) to the same number.

The OpenAI APIs don't require the field, but under a limit Wye refuses a request that leaves it out. Codex leaves it out, so people who use Codex need a token, and a config, without this limit.

What a caller uses over a day or a month has no limit here, but [your provider can set one](teams.md#limits).

## When a token is refused

The caller always gets the same answer, a 401 with `invalid or missing gateway token`. To see the reason, give the token to `wye explain`:

```console
$ WYE_TOKEN=$(cat alice.token) wye explain -c wye.toml request.json
config: wye.toml
endpoint: POST /v1/messages
decision: refuse 401 authentication_error: token has expired
```

A valid token that asks for too much gets a 403 instead, which names the model or the limit.

## Revoking a token

You can't revoke a single token before it expires, so keep their lifetimes short. To end all the tokens you have issued at once, make a new key:

```bash
wye token keygen --out new.key
```

Put the `signing_keys` line it prints in place of the one in the config, and restart the gateway. From then on, sign with `--signing-key new.key`.

To change the key without shutting anyone out, list the old key and the new one in `signing_keys`. When the last token of the old key has expired, remove that key and restart again.

## Without tokens

A gateway without `[auth]` listens only on its own machine, and every program and every user there may use it. Web pages may not. A browser would let them reach it, so Wye answers 403 to a request that has an `Origin` header, a `Sec-Fetch-Site` other than `none`, or a `Host` other than `localhost`, `127.0.0.1` or `[::1]`. A program that calls the gateway by any other name gets that 403 too.
