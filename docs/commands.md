# Commands

`wye --help` lists the commands, and `wye <command> --help` the options of a command. This page explains what the help leaves out.

| Command | What it does |
|---|---|
| `wye init` | Writes a [config](start.md#choosing-a-setup) to start from |
| `wye service` | Runs the gateway in the background: `install`, `status`, `restart`, `uninstall` |
| `wye serve` | Runs it in the foreground |
| `wye run` | [Starts a program](#wye-run) with the gateway's address |
| `wye report` | Sums up the [usage log](usage.md) |
| `wye token` | Makes signing keys and [tokens](tokens.md): `keygen`, `issue` |
| `wye doctor` | Checks a config, finds its keys, and tries the address of each provider. It doesn't try the keys, and no model runs |
| `wye explain` | [Shows what the gateway would do](#wye-explain) with a request |
| `wye policy-test` | [Checks sample requests](#wye-policy-test) against the answers you expect |
| `wye policy-diff` | Shows what [a change to the config](teams.md#changing-the-config) allows or forbids |
| `wye probe` | Asks whether a gateway is up |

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

`wye run` looks for the gateway on this machine, at the address in its config. `--url` or `WYE_URL` names one on another machine, which has to be `https`, and `--token-file` or `WYE_TOKEN` the token for it. The options go in front of the program's name. Without a token, the program sends its own login or API key.

If you pass Claude Code `--settings` of your own, it reads only yours. Put `ANTHROPIC_BASE_URL` under `env` in it, or a session you start with `--bg` goes past the gateway.

A session started with `--bg` doesn't get the gateway token either. If your gateway wants a token, put it [in Claude Code's settings](teams.md#what-each-developer-does).

## `wye explain`

It takes a request from a file and goes through the gateway's steps with it, without sending anything:

```console
$ wye explain --session 7f2c4a10 request.json
config: ~/.wye/wye.toml
endpoint: POST /v1/messages
gateway token: not required (no [auth]); a local client: a loopback Host, no Origin
body: 87 bytes (limit 32 MiB)
alias: claude-coding resolves to claude-opus-5-6; the body names claude-opus-5-6 upstream
model: claude-opus-5-6; allowed by config: any; by token: any
selection: upstream anthropic of 2 (the only one not standby)
failover: on 429, 529, connect, refused_stream to aws (standby) in that order, for bodies up to 8 MiB
upstream: POST https://api.anthropic.com/v1/messages
provider key: x-api-key from $ANTHROPIC_API_KEY
decision: forward
```

For a request that Wye would refuse, the last line has the status and the reason. The caller may be told less, as with [a bad token](tokens.md#when-a-token-is-refused).

## `wye policy-test`

A test is two files in `policy-tests/`, next to the config. One is a request, such as `contractor-opus.json`. The other, `contractor-opus.expect.toml`, says what should happen to it:

```toml contractor-opus.expect.toml
decision = "refuse"          # or "forward"
status = 403
error = "permission_error"

[token]
subject = "sam@contractor.example"
models = ["claude-sonnet-*", "claude-haiku-*"]
```

Only `decision` is required. For a request that goes through, you can also state the `model` it runs on and the `upstream` it goes to, and for any request its `endpoint` and `session`. `[token]` is what the caller's token says, so the test needs no real one. Without `[token]`, the caller has none.

The tests say nothing about the [grants](tokens.md#tokens-from-somebody-else) for a company sign-in, since `models` under `[token]` is already what the grants would give. To check a grant, pass a real token to `wye explain` with `--token-file`.

## Files

| In `~/.wye` | What it is |
|---|---|
| `wye.toml` | The config, if you have one |
| `policy-tests/` | Its tests |
| `usage.jsonl` | The usage log. When it's full, it's renamed to `usage-<time>.jsonl` |
| `wye.log` | Messages of the gateway in the background, such as why it didn't start |
| `signing.key` | The key that signs tokens. The gateway never reads it |

A `wye.toml` in the folder you are in counts only if you name it with `-c`. A config decides where your keys are sent, so a config that came with a cloned repository must not apply by itself.

## Environment variables

| Variable | What it sets |
|---|---|
| `WYE_HOME` | The folder for your files, instead of `~/.wye` |
| `WYE_URL` | The gateway for `wye run` and `wye probe` |
| `WYE_TOKEN` | The gateway token for `wye run` and `wye explain` |
| `NO_COLOR` | Any value turns colors off |

## Exit statuses

| Status | Meaning |
|---|---|
| 0 | Done |
| 1 | Failed, or a check found a problem |
| 2 | A mistake in the command itself, such as an unknown option |
| 3 | Done, but look at it: `explain` met a refusal, `policy-diff` found [a change that widens access](teams.md#changing-the-config), or `service status` found the gateway stopped or not installed |

`wye run` ends with the status of the program it started.
