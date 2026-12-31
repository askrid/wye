# Get started

Wye is one program that sits between your coding agent, or your app, and the model API. On macOS or Linux, two steps put your agent behind it.

1. Install Wye. If your shell can't find `wye` afterwards, open a new terminal.

   ```bash
   curl -LsSf https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
   ```

2. Start your agent through it. The first time, Wye asks whether to run the gateway in the background, now and at every login.

   ```bash
   wye run claude
   ```

   `aider`, `codex`, `goose`, `kilo`, `opencode` and `qwen` work in place of `claude`. For any other agent, or to send every session through Wye, put the address `http://127.0.0.1:9930` in the agent's settings. [Coding agents](coding-agents.md) has the lines to copy.

After a few prompts, `wye report` shows [where the tokens went](usage.md).

Wye 0.2 needs `wye init` and `wye service install` between the two steps. Its commands for the second are `wye claude` and `wye codex`, and its port is 8080.

The API key or Claude login your agent uses goes on to the provider, and Wye keeps neither. Your plan or your key is billed as it would be without Wye.

## Running it

`wye status` shows whether the gateway runs, and where its files are. `wye stop` stops it and `wye start` starts it, now and at every login. Everything Wye keeps for you is in one folder, `~/.wye`.

## Choosing a setup

`wye init` writes one of three configs. They differ in who can reach the gateway and whose key pays.

- `wye init` is for your own machine. The API key or Claude login your agent sends goes through, and the gateway holds no key.
- `wye init --provider-key anthropic` is for your own machine too, but the gateway sends an API key it reads from `~/.wye/anthropic.key`, whatever the caller sends.
- `wye init --shared --provider-key anthropic` is for a server that [a team](teams.md) or [your apps](apps.md) use. Every caller needs a [gateway token](tokens.md), and the gateway takes the API key from its environment. It can't pass callers' own logins through.

For OpenAI's key, write `--provider-key openai`, and for both keys give the option twice. In Wye 0.2, `--provider-key` takes no name and stands for Anthropic's key, `--shared` works without it, and `--openai` adds OpenAI.

The first two setups ask nobody for a token. In the second, everyone who has an account on the machine could spend your API key. On a machine you share, use the third, and change `listen` in its config to `127.0.0.1:9930` so that no other machine can reach it.

## Other ways to install

The installer picks the archive for your machine (macOS or Linux, x86_64 or arm64) and puts `wye` in `~/.local/bin`, or in `$XDG_BIN_HOME` or `$XDG_DATA_HOME/../bin` if you use those. It adds that directory to your `PATH` in the shell's profile. `WYE_INSTALL_DIR` picks another directory, and `WYE_NO_MODIFY_PATH=1` leaves the profile alone. The Linux build needs glibc 2.35 or newer, as in Ubuntu 22.04 and Debian 12. There is no build for Windows.

With Rust 1.99 or newer, Cargo builds the same release:

```bash
cargo install --git https://github.com/askrid/wye --tag v0.2.0 wye --locked
```

The archives are also on the [releases page](https://github.com/askrid/wye/releases), and the container image is `ghcr.io/askrid/wye` ([running it](server.md)). [Security](security.md#releases) explains how to check what built them.

## Updating and removing

To update, run the installer again and then `wye start`, which restarts the gateway. In Wye 0.2, that is `wye service restart`.

To remove Wye, run `wye stop`, or `wye service uninstall` in Wye 0.2, and delete `~/.local/bin/wye`. Your config and usage log stay in `~/.wye` until you delete that folder too.
