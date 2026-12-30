# Commands

`wye --help` lists the commands, and `wye <command> --help` the options of a command. This page has what the help leaves out.

| Command | What it does |
|---|---|
| `wye init` | Writes a [config](start.md#choosing-a-setup) to start from |
| `wye service` | Runs the gateway in the background: `install`, `status`, `restart`, `uninstall` |
| `wye serve` | Runs it in the foreground |
| `wye claude`, `wye codex` | Start Claude Code or Codex through the gateway. [Other agents](coding-agents.md) take its address in their own settings |
| `wye report` | Sums up the [usage log](usage.md) |
| `wye token` | Makes signing keys and [tokens](tokens.md): `keygen`, `issue` |
| `wye doctor` | Checks a config, finds its keys, and tries to reach its providers. It doesn't try the keys |
| `wye explain` | [Shows what the gateway would do](#wye-explain) with a request |
| `wye policy-test` | [Checks sample requests](#wye-policy-test) against the answers you expect |
| `wye policy-diff` | Shows what [a change to the config](teams.md#changing-the-config) allows or forbids |
| `wye probe` | Asks whether a gateway is up |

## `wye claude` and `wye codex`

These give the agent the gateway's address for one session and change none of its files. An argument that Wye doesn't know goes to the agent, with everything after it, as in `wye claude --continue`. `--url` or `WYE_URL` names a gateway on another machine, which has to be `https`, and `--token-file` or `WYE_TOKEN` the token for it.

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
| `wye.toml` | The config |
| `policy-tests/` | Its tests |
| `usage.jsonl` | The usage log. When it's full, it's renamed to `usage-<time>.jsonl` |
| `wye.log` | Messages of the gateway in the background, such as why it didn't start |
| `signing.key` | The key that signs tokens. The gateway never reads it |

A `wye.toml` in the folder you are in counts only if you name it with `-c`. A config decides where your keys are sent, so a config that came with a cloned repository must not apply by itself.

## Environment variables

| Variable | What it sets |
|---|---|
| `WYE_CONFIG` | The config, when there is no `-c` |
| `WYE_HOME` | The folder for your files, instead of `~/.wye` |
| `WYE_URL` | The gateway for `wye claude`, `wye codex` and `wye probe` |
| `WYE_TOKEN` | The gateway token for `wye claude`, `wye codex` and `wye explain` |
| `WYE_CLAUDE_BIN`, `WYE_CODEX_BIN` | Where Claude Code or Codex is, if it isn't on your `PATH` |
| `NO_COLOR` | Any value turns colors off |

## Exit statuses

| Status | Meaning |
|---|---|
| 0 | Done |
| 1 | Failed, or a check found a problem |
| 2 | The command was written wrong |
| 3 | Done, but look at it: `explain` met a refusal, `policy-diff` found that someone can do more, or `service status` found the gateway stopped or not installed |
