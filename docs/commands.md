# Commands

`wye --help` lists the commands, and `wye <command> --help` the options of a command. This page explains what the help leaves out.

| Command | What it does |
|---|---|
| `wye run` | [Starts a program](#wye-run) through the gateway |
| `wye start` | Runs the gateway [in the background](#wye-start), now and at every login |
| `wye stop` | Stops it, and removes the service |
| `wye status` | Shows whether it runs, and where its files are |
| `wye report` | Sums up the [usage log](usage.md) |
| `wye serve` | Runs the gateway in the foreground, as on [a server](server.md) |
| `wye init` | Writes a [config](start.md#choosing-a-setup) to start from |
| `wye token` | Makes a [token](tokens.md#making-a-token) for a person or a service |
| `wye check` | [Checks a config](#wye-check), its keys, its providers and its policy tests |
| `wye explain` | [Shows what the gateway would do](#wye-explain) with a request |

Wye 0.2 has `wye service install`, `status`, `restart` and `uninstall` where it now has `wye start`, `wye status` and `wye stop`. In place of `wye check`, it has `wye doctor`, `wye policy-test` and `wye policy-diff`, and `wye token` is `wye token keygen` and `wye token issue`.

## `wye run`

`wye run <program>` starts the program with the gateway's address, for one session, and changes none of its files. Everything after the program's name goes to the program, as in `wye run claude --continue`. Wye 0.2 has only `wye claude` and `wye codex`.

How a program gets the address depends on its name:

| Program | How it gets the address |
|---|---|
| `claude` | `ANTHROPIC_BASE_URL`, with [two more settings](coding-agents.md#claude-code) that Claude Code needs behind a gateway |
| `codex` | A model provider named `wye`, in `-c` options |
| `goose` | `ANTHROPIC_HOST` and `OPENAI_BASE_URL` |
| `opencode` | `OPENCODE_CONFIG_CONTENT` |
| any other | `ANTHROPIC_BASE_URL` and `OPENAI_BASE_URL` |

The SDKs of Anthropic and OpenAI read the last two, so `wye run python app.py` works. Aider, Kilo Code and Qwen Code read them too. Other agents, such as Crush and Pi, don't, and go straight to the provider without a word. `wye run` prints a line about it for every program it doesn't know. Put the address in [the agent's own settings](coding-agents.md) then.

Codex, Kilo Code and OpenCode can run your sessions in a server in the background, which keeps the settings it started with. A session from `wye run` stays out of it, and Codex shows a warning that says so. Hermes Agent always uses such a server, so it needs the address in its settings.

`wye run` looks for the gateway on this machine, at the address in its config, and offers to start it if it isn't running. `WYE_URL` names one on another machine, which has to be `https`, and `WYE_TOKEN` holds the token for it. If the gateway doesn't accept the token, `wye run` says so and doesn't start the program. Without a token, the program sends its own login or API key. If it has neither, and the gateway on this machine has the provider's key, `wye run` gives it a stand-in for the key, because many programs don't start without one.

Claude Code can have a login, a key or [a cloud provider](coding-agents.md#claude-code) from several places, so `wye run` asks it first, with `claude auth status`. If it would go past the gateway, `wye run` says so and doesn't start it.

If you pass Claude Code `--settings` of your own, it reads only yours. Put `ANTHROPIC_BASE_URL` under `env` there, or a session you start with `--bg` goes past the gateway.

A session started with `--bg` doesn't get the gateway token either. If your gateway wants a token, put it [in Claude Code's settings](teams.md#what-each-developer-does).

## `wye start`

The gateway in the background is a service of your own, a LaunchAgent on macOS and a systemd user unit on Linux. It needs no `sudo`, and `wye stop` removes it again.

The service is `wye serve` without any option, so it has the config in `~/.wye`, if you wrote one. Of your shell's variables it gets only those for [a proxy](providers.md#behind-a-company-proxy), so an API key goes in a file next to the config, as in `provider_key = { file = "anthropic.key" }`, or [in your keychain](providers.md#a-key-from-a-command).

After an update of Wye, or when the config has a new `listen` or `prometheus_listen`, or your shell another proxy, run `wye start` again. It checks the config before it touches the gateway that runs, and then restarts it. Answers in progress have 30 seconds to finish, or the `shutdown_grace` in your config. Any other change to the config [applies by itself](config.md).

On Linux, the gateway stops when you log out, unless you run `loginctl enable-linger` once.

## `wye explain`

`wye explain` takes a request from a file and goes through the gateway's steps with it, without sending it anywhere:

```console
$ wye explain request.json
config: ~/.wye/wye.toml
endpoint: POST /v1/messages
gateway token: not required (no [auth]); a local client: a loopback Host, no Origin
body: 87 bytes (limit 32 MiB)
alias: claude-coding resolves to claude-opus-5-6
model: claude-opus-5-6; allowed by config: any; by token: any
selection: upstream anthropic of 2 (the only one not standby)
failover: on 429, 529, connect, refused_stream to aws (standby) in that order, for bodies up to 8 MiB
upstream: POST https://api.anthropic.com/v1/messages
change: "model":"claude-coding" becomes "model":"claude-opus-5-6"
credential: the key from $ANTHROPIC_API_KEY
price: claude-opus-5-6 at anthropic: input $4.00, output $20.00, cache read $0.20, cache write $5.00, long cache write $8.00 per million tokens (pricing version list-2026-12-31)
decision: forward
```

For a request that Wye would refuse, the last line has the status and the reason. The caller may be told less, as with [a bad token](tokens.md#when-a-token-is-refused).

## `wye check`

`wye check` reads a config, finds the keys, and asks each provider whether it answers. It sends no key along, so no model runs and nothing is billed, and it can't tell whether a key is right. If the config accepts tokens of [a sign-in service](tokens.md#tokens-from-somebody-else), it also reads that service's public keys. If the gateway has [a certificate](server.md#a-certificate-of-your-own), `wye check` says until when it's valid.

If there are policy tests next to the config, `wye check` runs them too. `--offline` leaves out the keys and asks nobody, and `--against` compares the config with an older one. A pull request that changes the config [can use both](teams.md#changing-the-config).

A policy test is two files in the folder `policy-tests/`. One is a request, such as `contractor-opus.json`. The other, `contractor-opus.expect.toml`, says what should happen to it:

```toml contractor-opus.expect.toml
decision = "refuse"          # or "forward"
status = 403
error = "permission_error"

[token]
iss = "https://acme.okta.com"
email = "sam@contractor.example"
groups = ["contractors"]
```

Only `decision` is required. For a request that goes through, you can also state the `model` it runs on and the `upstream` it goes to, and for any request its `endpoint` and `session`.

`[token]` is what the token of [a sign-in service](tokens.md#tokens-from-somebody-else) says about its owner, and the config's grants decide what that allows. For a token of the config itself, write its name instead, as in `token = "alice"`. The test needs no real token in either case. Without `token`, the caller has none.

In Wye 0.2, `[token]` has the `subject` and the `models` that the caller ends up with, so the grants aren't tested.

## Files

| In `~/.wye` | What it is |
|---|---|
| `wye.toml` | The config, if you have one |
| `policy-tests/` | Its [tests](#wye-check), if you write some |
| `usage.jsonl` | The usage log. When it's full, it's renamed to `usage-<time>.jsonl` |
| `wye.log` | The messages of the gateway in the background, such as why it didn't start |

A `wye.toml` in the folder you are in counts only if you name it with `-c`. A config decides where your keys are sent, so a config that came with a cloned repository must not apply by itself.

## Environment variables

| Variable | What it sets |
|---|---|
| `WYE_HOME` | The folder for your files, instead of `~/.wye` |
| `WYE_URL` | The gateway for `wye run` and `wye status`, if it isn't the one on this machine |
| `WYE_TOKEN` | The gateway token for `wye run` and `wye explain` |
| `HTTPS_PROXY`, `NO_PROXY` | [The proxy](providers.md#behind-a-company-proxy) that leads to other machines, and the hosts that need none |
| `NODE_EXTRA_CA_CERTS`, `SSL_CERT_FILE` | A file with [your company's CA](server.md#a-certificate-of-your-own), which `wye run` and `wye status` then trust. The gateway reads neither |
| `NO_COLOR` | Any value turns colors off |

## Exit statuses

| Status | Meaning |
|---|---|
| 0 | Done |
| 1 | Failed, or a check found a problem |
| 2 | A mistake in the command itself, such as an unknown option |
| 3 | Done, but look at it: `explain` met a refusal, `check` found [a change that widens access](teams.md#changing-the-config), or `status` found no gateway |

`wye run` ends with the status of the program it started.
