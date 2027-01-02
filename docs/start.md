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

On your own machine, Wye needs no config. To change something, such as the providers, let `wye init` write one. It says what Wye does by itself, and a change to it applies [as soon as you save it](config.md).

The gateway can also hold an API key and send that for every program, whatever the program sends itself. For this, take the `#` from the line `provider_key` in the config and put the key into the file that the line names. A program that `wye run` starts then needs no login or key of its own. Everyone who has an account on the machine can then send requests at your expense. If you share the machine, run `wye token <your name>`, and from then on the gateway refuses a request without [a token](tokens.md).

For a server that [a team](teams.md) or [your apps](apps.md) use, `wye init --shared` writes the config. Every caller needs a token there, and the gateway takes the API keys from its environment. It can't pass on the callers' own logins.

In Wye 0.2, `wye init` has to write a config in every case. With `--provider-key`, it's one for a gateway that holds Anthropic's key, and `--openai` adds OpenAI.

## Other ways to install

[The installer](../scripts/wye-installer.sh) is short, in case you'd like to read it before you run it. It downloads the archive for your machine (macOS or Linux, x86_64 or arm64) and puts `wye` in `~/.local/bin`. If your shell doesn't look there yet, it adds a line to the shell's profile. It leaves nothing else behind. For another folder, end the command with `XDG_BIN_HOME=<folder> sh` in place of `sh`. The Linux build needs glibc 2.34 or newer, as in Ubuntu 22.04, Debian 12, Amazon Linux 2023 and Red Hat Enterprise Linux 9. There is no build for Windows.

Wye 0.2 has a longer installer. It also leaves `~/.local/bin/env` and `~/.config/wye`, and `WYE_INSTALL_DIR` picks its folder.

With Rust 1.99 or newer, Cargo builds the same release:

```bash
cargo install --git https://github.com/askrid/wye --tag v0.2.0 wye --locked
```

The archives are also on the [releases page](https://github.com/askrid/wye/releases), and the container image is `ghcr.io/askrid/wye` ([running it](server.md)). [Security](security.md#releases) explains how to check what built them.

## Updating and removing

To update, run the installer again and then `wye start`, which restarts the gateway. In Wye 0.2, that is `wye service restart`.

To remove Wye, run `wye stop`, or `wye service uninstall` in Wye 0.2, and delete `~/.local/bin/wye`. Your config and usage log stay in `~/.wye` until you delete that folder too.
