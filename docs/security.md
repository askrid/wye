# Security and privacy

A gateway sees every prompt and often holds the key that pays for them. This page says what Wye does with both.

If you find a hole, please [tell me privately on GitHub](https://github.com/askrid/wye/security/advisories/new) and not in a public issue.

## What it keeps

Prompts and answers pass through memory and are never written down. The [usage log](records.md) says when a request came, which model it went to, how many tokens it took, which tools were called, and whose token it had, which can be an email address. Only you can read the file. A gateway in the background also keeps its own messages in `~/.wye/wye.log`.

The provider's key is read from an environment variable or a file when the gateway starts, and goes only to that provider. With the setup that passes on your own login, Wye holds no key at all.

There is no database and no admin page. Someone who takes over the machine gets the keys and the usage log, and sees the requests from then on, but no earlier prompt or answer.

## Where it connects

Wye connects only to the providers in the config, and to your OpenTelemetry collector if you set one. It doesn't look for updates, report crashes or count its users, and no request can make it connect anywhere else.

## What the provider gets

The provider gets the request as it came, with these changes:

- The caller's gateway token is replaced by the provider's key, or taken out if the provider needs none. The config also decides who pays. A caller's headers that name a workspace, an organization or a project are dropped, and your [`workspace_id`](config.md) is added if you set one.
- Cookies are dropped, and so is what a proxy in front of Wye adds about the caller. That's `Forwarded`, `Via`, `X-Real-IP`, everything that begins with `X-Forwarded-`, and what the sign-in of an AWS load balancer, Cloudflare Access, Google's Identity-Aware Proxy, Azure App Service or oauth2-proxy adds.
- The model's name is replaced if you [mapped it](models.md), or if the provider has a name of its own for it.
- Headers that only concern one connection are dropped, as every proxy has to do.
- The provider is asked not to compress the answer, because Wye reads the token counts in it.

Everything else goes along unchanged. If your proxy adds other headers that say who someone is, please have it remove them. When callers use [their own login](start.md), only the last three changes are made.

Wye 0.2 passes on cookies and what a proxy adds. With a key of Anthropic's that isn't tied to a workspace, it also lets a caller name the one that pays.

## What it doesn't protect against

- **Other users of your machine.** A gateway [without tokens](tokens.md#without-tokens) serves everyone who is logged in there.
- **A stolen token.** It works until it expires, so [keep their lives short](tokens.md#revoking-a-token). The commands that Claude Code runs can read the token, because they get its environment. `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1` [takes it out there](https://code.claude.com/docs/en/env-vars#what-the-subprocess-environment-scrub-removes).
- **A second model inside a request.** Wye checks the request's own `model`, [not one named further inside](tokens.md#models), such as for a tool.
- **Heavy use.** Wye can limit [one request](tokens.md#output-tokens), but not how many there are. For that, you can set [a monthly limit](teams.md#limits) at the provider.
- **Gaps in the log.** The usage log isn't an audit trail. If a line can't be written, such as on a full disk, the request goes on without it, and [the log says how many are missing](records.md#what-isnt-recorded) only when the gateway stops. In Wye 0.2, nothing more is written after such a line until a restart.
- **The open internet.** Nothing in Wye holds off a flood of requests. Please put it behind your own backend, a VPN, or a proxy that does that.

If your organization uses Claude Code's HIPAA configuration, please note that Anthropic [excludes sessions that go through a gateway](https://code.claude.com/docs/en/llm-gateway-rollout#the-hipaa-configuration-behind-a-gateway) from it.

## Releases

GitHub Actions builds every release from its tag. For each archive and for the container image, it signs a statement that says which build made it. With the [GitHub CLI](https://cli.github.com) you can check the archive you downloaded:

```bash
gh attestation verify wye-aarch64-apple-darwin.tar.xz \
  --repo askrid/wye --source-ref refs/tags/v0.2.0 \
  --signer-workflow askrid/wye/.github/workflows/release.yml
```

And the container image:

```bash
gh attestation verify oci://ghcr.io/askrid/wye:0.2.0 \
  --repo askrid/wye --source-ref refs/tags/v0.2.0 \
  --signer-workflow askrid/wye/.github/workflows/image.yml
```

The installer compares the archive with a checksum it carries, but only where the `sha256sum` command exists, which older versions of macOS lack. The installer itself isn't signed.

Wye's dependencies are pinned by checksum and looked up in the [Rust advisory database](https://rustsec.org) every week. None of this covers my GitHub account. I'm the only maintainer, and whoever took it over could publish a release.
