# Tokens and permissions

A gateway that other machines can reach lets in only callers with a token. There are two kinds of token. You make one kind yourself, for a person or a service. The other kind comes from a service that people or jobs sign in with, such as Okta or GitHub Actions.

## Making a token

```bash
wye token alice -c wye.toml
```

This prints a token for Alice and adds an entry to the end of the config:

```toml wye.toml
[[auth.tokens]]
name = "alice"
sha256 = "2cc8b201be057073104f40b7511231b64590ad743259e743e2afb06a5d83b22d"
```

Copy the token now, because it's shown only this once. The config has nothing but its hash, which lets nobody in, so the config can go into a repository. A gateway that runs with this config accepts the token within two seconds, and its log has the name with each of Alice's requests.

A token is valid until you [delete its entry](#revoking-a-token), or until [a day that you write there](#revoking-a-token). The entry can also have [`models`](#models) and [`max_output_tokens`](#output-tokens) of its own, which allow this token less than the others.

A client sends the token where it would send an API key, in `Authorization: Bearer` or in `x-api-key`. Wye puts the provider's key in its place and never passes the token on.

Tokens from elsewhere work too, if they are long and random, such as one from `openssl rand -hex 20`. Then write the entry yourself, with the hash that `printf %s "$TOKEN" | shasum -a 256` prints. Never use a word or a name as a token, because whoever reads the config can try guesses against the hash.

The tokens of Wye 0.2 are different. `wye token issue alice -c wye.toml --out alice.token` signs one with `~/.wye/signing.key`, and it expires after 7 days, or after 30 at most. Its limits are the options `--models` and `--max-output-tokens`.

## Tokens from somebody else

Wye also takes tokens from an OpenID Connect provider, such as your company's sign-in or GitHub Actions. [Teams](teams.md#signing-in-with-company-accounts) shows both. A token has to name its issuer as `iss` and one of the issuer's public keys as `kid`, and be signed with that key, using RS256 unless the config has another `algorithm`. It also needs `aud`, `iat`, `exp`, and the claim you set as `subject_claim`. If that is `email`, someone whose token has no email address is refused.

What such a caller may do is up to the grants in the config, and anything the token itself says about models is ignored. A token can match several grants and then gets the models of all of them. If there are grants and it matches none, it may use no model.

Without any grant, every token of the issuer is let in. That's fine for your company's sign-in. At GitHub, GitLab.com, Buildkite and Google anyone can get a token, so there a grant has to say whose you accept. Wye 0.2 also starts without it.

Wye refuses a token over 8 KiB, which a long list of groups can cause. Wye 0.2 also refuses one that was signed for longer than its `max_gateway_token_ttl`, which is 7 days unless you change it.

If a service of your own signs JSON Web Tokens, it's such an issuer too. It can publish its keys as OpenID Connect describes, or you save them [in a file](teams.md#signing-in-with-company-accounts).

## Models

A caller may use a model if both the config's `models` and the token's allow it. Each is a list of names. A name can end in `*`, which stands for whatever follows, as in `claude-sonnet-*`. For [a name of your own](models.md), Wye checks the model behind the name.

Wye looks only at the request's own `model`. Some requests name a second model further inside, for a tool or as a fallback, and Wye doesn't check the second model. To keep a model out for good, block it at the provider, for the key that the gateway holds. An OpenAI project can [allow or deny models](https://developers.openai.com/api/docs/guides/admin-apis#restrict-model-access-for-projects), and an Anthropic workspace takes [a rate limit of zero](https://platform.claude.com/docs/en/manage-claude/rate-limits-api#set-workspace-rate-limits) for a group of models.

A request can also be a form, as for a transcription or a change to an image. Wye doesn't read forms, so if the models are limited, it refuses them with a 403.

## Output tokens

`max_output_tokens` limits what one request may ask for. It can stand under `[auth]`, for everyone, and in the entry of a token, and the lower number counts. Wye compares it with these fields:

| Endpoint | Field |
|---|---|
| `/v1/messages` | `max_tokens` |
| `/v1/responses` | `max_output_tokens` |
| `/v1/chat/completions` | `max_completion_tokens` or `max_tokens` |
| `/v1/completions` | `max_tokens` |

Claude Code asks for 128,000 tokens with current models. Under a lower limit, all its requests get a 403 until you set [`CLAUDE_CODE_MAX_OUTPUT_TOKENS`](https://code.claude.com/docs/en/env-vars) to the same number.

The OpenAI APIs don't require the field, but under a limit Wye refuses a request that leaves it out. Codex leaves it out, so for people who use Codex, neither `[auth]` nor their token's entry can have this limit.

What a caller uses over a day or a month has no limit here, but [your provider can set one](teams.md#limits).

## When a token is refused

The caller always gets the same answer, a 401 with `invalid or missing gateway token`. To see the reason, give the token to `wye explain`:

```console
$ export WYE_TOKEN=<the token>
$ wye explain -c wye.toml request.json
config: wye.toml
endpoint: POST /v1/messages
decision: refuse 401 authentication_error: token is not in [[auth.tokens]]
```

If `wye explain` accepts a token that the gateway refuses, the gateway still has an older config, and its messages say why.

A valid token that asks for too much gets a 403 instead, which names the model or the limit.

## Revoking a token

Delete its entry from the config. Within two seconds, the gateway refuses the token, while an answer in progress goes on to its end. The other tokens stay valid.

If a token should expire by itself, write the day into its entry:

```toml wye.toml
[[auth.tokens]]
name = "alice"
sha256 = "2cc8b201be057073104f40b7511231b64590ad743259e743e2afb06a5d83b22d"
expires = 2027-04-01
```

The gateway refuses the token from the beginning of that day in UTC. A later day gives Alice more time, and she keeps her token.

To replace a token while it's in use, run `wye token alice` again. A name can have several tokens, so both work until you delete the old one's entry.

A token from a sign-in service expires at the time that the service wrote into it, and Wye can't revoke it sooner. The same is true of the tokens that Wye 0.2 makes, so keep their lifetimes short.

## Without tokens

A gateway without `[auth]` listens only on its own machine, and every program and every user there may use it. Web pages may not. A browser would let them reach it, so Wye answers 403 to a request that has an `Origin` header, a `Sec-Fetch-Site` other than `none`, or a `Host` other than `localhost`, `127.0.0.1` or `[::1]`. A program that calls the gateway by any other name gets that 403 too.
