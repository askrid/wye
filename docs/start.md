# Get started

Wye is one program that sits between Claude Code, Codex, or your app and the model API. On macOS or Linux, four steps put your own Claude Code behind it.

1. Install Wye. If your shell can't find `wye` afterwards, open a new terminal.

   ```bash
   curl -LsSf https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
   ```

2. Write its config, `~/.wye/wye.toml`.

   ```bash
   wye init
   ```

3. Run the gateway on `127.0.0.1:8080` in the background, now and at every login. The command shows what it will set up, and asks first.

   ```bash
   wye service install
   ```

4. Start Claude Code through the gateway. Plain `claude` still goes straight to Anthropic.

   ```bash
   wye claude
   ```

After a few prompts, `wye report` shows [where the tokens went](usage.md).

A claude.ai login works, and [your plan's limits and billing](https://code.claude.com/docs/en/llm-gateway#subscriptions-and-gateways) stay as they are. If `ANTHROPIC_API_KEY` is set in your shell, Claude Code uses the key instead and the API bills you, as it would without Wye.

Remote Control doesn't work, because Claude Code turns it off behind any gateway. A long file write also arrives only when all of it is written, which can look like a hang, unless you set [`CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING=1`](https://code.claude.com/docs/en/env-vars).

## Every session

`wye claude` covers what you start with it. To send every Claude Code session on your machine through Wye, in the background and in VS Code too, put this in `~/.claude/settings.json`:

```json ~/.claude/settings.json
{
  "env": {
    "ANTHROPIC_BASE_URL": "http://127.0.0.1:8080",
    "CLAUDE_CODE_GATEWAY_HINT_HEADERS": "1",
    "CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING": "1"
  }
}
```

The second line lets Claude Code tell Wye which requests are subagents, compactions or side work, and the third is for the long file writes. From then on Claude Code can't work while the gateway is stopped, so take all three lines out before you remove Wye. The desktop app is [set up in its own menu](https://code.claude.com/docs/en/llm-gateway-connect#desktop-app).

## Codex

Codex needs an OpenAI API key here, since a ChatGPT login can't go through a gateway. Run `wye init --openai` instead of `wye init`, or add this to a config you already have:

```toml ~/.wye/wye.toml
[[upstreams]]
provider = "openai"
forward_caller_credential = true
```

In that case, run `wye service restart` so that the gateway reads it. Then export `OPENAI_API_KEY` and start Codex with `wye codex`.

## Choosing a setup

`wye init` writes one of three configs. They differ in who can reach the gateway and whose key pays.

- `wye init` is for your own machine. Your Claude login, or the API key you send, goes through, and the gateway holds no key.
- `wye init --provider-key` is for your own machine too, but the gateway sends an API key it reads from `~/.wye/anthropic.key`, whatever the caller sends.
- `wye init --shared` is for a server that [a team](teams.md) or [your apps](apps.md) use. Every caller needs a [gateway token](tokens.md), and the gateway takes the API key from its environment. It can't pass callers' own logins through.

The first two ask nobody for a token. With `--provider-key`, everyone who has an account on the machine could spend your API key. On a machine you share, use `--shared` instead, and change `listen` in its config to `127.0.0.1:8080` so that no other machine can reach it.

## Other ways to install

The installer picks the archive for your machine (macOS or Linux, x86_64 or arm64) and puts `wye` in `~/.local/bin`, or in `$XDG_BIN_HOME` or `$XDG_DATA_HOME/../bin` if you use those. It adds that directory to your `PATH` in the shell's profile. `WYE_INSTALL_DIR` picks another directory, and `WYE_NO_MODIFY_PATH=1` leaves the profile alone. The Linux build needs glibc 2.35 or newer, as in Ubuntu 22.04 and Debian 12. There is no build for Windows.

With Rust 1.99 or newer, Cargo builds the same release:

```bash
cargo install --git https://github.com/askrid/wye --tag v0.2.0 wye --locked
```

The archives are also on the [releases page](https://github.com/askrid/wye/releases), and the container image is `ghcr.io/askrid/wye` ([running it](server.md)). [Security](security.md#releases) says how to check what built them.

## Updating and removing

To update, run the installer again and then `wye service restart`. After a change to the config, `wye doctor` checks it and `wye service restart` applies it.

To remove Wye, run `wye service uninstall` and delete `~/.local/bin/wye`. Your config and usage log stay in `~/.wye` until you delete that folder too.
