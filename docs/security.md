# Security and privacy

A gateway sees every prompt and often holds the key that pays for them. This page explains what Wye does with both.

If you find a hole, please [tell me privately on GitHub](https://github.com/askrid/wye/security/advisories/new) and not in a public issue.

## What it keeps

Prompts and answers pass through memory and are never written down. The [usage log](records.md) says when a request came, which model it went to, how many tokens it took and which tools were called. It also has the name that belongs to the caller's token, which can be an email address. Only you can read the file. A gateway in the background also keeps its own messages in `~/.wye/wye.log`.

The provider's key comes from an environment variable, a file or [a command](providers.md#a-key-from-a-command), and goes only to that provider. With the setup that passes on your own login, Wye holds no key at all.

There is no database and no admin page. Someone who takes over the machine gets the keys and the usage log, and sees the requests from then on, but no earlier prompt or answer.

## Where it connects

Wye connects only to the providers in the config, to your OpenTelemetry collector if you set one, and to the [sign-in services](teams.md#signing-in-with-company-accounts) whose tokens you accept, for their public keys. If an entry for Claude [on AWS](providers.md#claude-on-aws) or [on Google Cloud](providers.md#claude-on-google-cloud) has no key, Wye also asks the cloud it runs in for one. It does that at the metadata server of its own machine, and for a pod with IRSA at AWS's Security Token Service. If `HTTPS_PROXY` is set, Wye goes there [through that proxy](providers.md#behind-a-company-proxy), which learns only their names unless you name its certificate in `ca_file`. Wye doesn't look for updates, report crashes or count its users, and no request can make it connect anywhere else.

## What the provider gets

Wye 0.2 doesn't make all of the changes below yet. It passes on cookies and the headers that a proxy adds, and with an Anthropic key that isn't tied to a workspace, it lets a caller name the workspace that pays.

The provider gets the request as it came, with these changes:

- The caller's gateway token is replaced by the provider's key, or removed if the provider needs none. The config also decides who pays. A caller's headers that name a workspace, an organization or a project are dropped, and your [`workspace_id`](config.md) is added if you set one. The entry that a claude.ai login has in `anthropic-beta`, `oauth-2025-04-20`, is dropped with the login.
- Cookies are dropped, and so is what a proxy in front of Wye adds about the caller. That's `Forwarded`, `Via`, `X-Real-IP`, everything that begins with `X-Forwarded-`, and what the sign-in of an AWS load balancer, Cloudflare Access, Google's Identity-Aware Proxy, Azure App Service or oauth2-proxy adds.
- The [`headers`](providers.md#extra-headers) in your config are added, in place of the caller's.
- The model's name is replaced if you [mapped it](models.md), or if the provider has a name of its own for it. Vertex AI gets the name in the address, and the version of Anthropic's API in its place.
- Headers that only concern one connection are dropped, as every proxy has to do.
- The provider is asked not to compress the answer, because Wye reads the token counts in it.

Everything else is passed on unchanged. If your proxy adds other headers that say who someone is, have it remove them. When callers use [their own login](start.md), Wye makes only the last four changes, so cookies and the headers of a proxy go through as well.

## What it doesn't protect against

- Other users of your machine can use a gateway [without tokens](tokens.md#without-tokens), because it serves everyone who is logged in there. If Wye holds the key, they can also read and delete what is stored in that account, such as files and batches.
- Callers with tokens share your account at the provider. Wye doesn't let them [list or delete](apps.md#what-goes-through) what is stored there, but someone who knows the id of another caller's file or answer can name it in a request.
- A stolen token works until you [delete its entry](tokens.md#revoking-a-token) from the config, or until the day that the entry names. The commands that Claude Code runs can read the token, because they get its environment. With `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1`, Claude Code [removes it there](https://code.claude.com/docs/en/env-vars#what-the-subprocess-environment-scrub-removes).
- Whoever can write to the config can run programs as you, because a key can come from a command. `wye start` and `wye check` run it as well. If a config isn't yours, read it before you use it, or look at it with `wye check --offline`, which runs nothing from it.
- Wye checks the request's own `model`, but [not one named further inside](tokens.md#models), such as for a tool.
- Wye can limit [the output of each request](tokens.md#output-tokens), but not the number of requests. For that, you can set [a monthly limit](teams.md#limits) at the provider.
- The usage log isn't an audit trail. If a line can't be written, such as on a full disk, the request goes on without it, and [the log says how many are missing](records.md#what-isnt-recorded) only when the gateway stops. In Wye 0.2, nothing more is written after such a line until a restart.
- [The address for Prometheus](opentelemetry.md#prometheus), if you open one, wants no token. Whoever reaches it sees which models and tools are used, how much, and what that costs, but not by whom.
- Nothing in Wye holds off a flood of requests. On the open internet, put it behind your own backend, a VPN, or a proxy that does that.

Sessions of Claude Code that go through a gateway [aren't eligible](https://code.claude.com/docs/en/llm-gateway-rollout#the-hipaa-configuration-behind-a-gateway) for its HIPAA configuration.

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

[The installer](../scripts/wye-installer.sh) compares the archive with the checksum in the same release. That finds a download that went wrong, but not a release that somebody tampered with. The installer itself isn't signed. In Wye 0.2, it compares them only where the command `sha256sum` exists, which older versions of macOS lack.

Wye's dependencies are pinned by checksum and looked up in the [Rust advisory database](https://rustsec.org) every week. None of this covers my GitHub account. I'm the only maintainer, and whoever took it over could publish a release.
