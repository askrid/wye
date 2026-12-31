# Configuration

From Wye 0.3 on, you don't need a config to start. Without one, Wye serves the programs on your machine, and each request goes on to Anthropic or OpenAI with the login or key that the program sent.

To change something, write it in `~/.wye/wye.toml`, or in another file that you name with `-c`. It needs only the settings you change. With this one, an API key pays for Claude instead of your own login:

```toml ~/.wye/wye.toml
[[upstreams]]
provider = "anthropic"
provider_key = { env = "ANTHROPIC_API_KEY" }
```

- As soon as you list a provider, Wye uses only those you list. For OpenAI's models, the config above needs a second `[[upstreams]]` with `provider = "openai"`.
- The values shown below for `[server]` and `[[upstreams]]` are the defaults. The other sections are off until you add them, and show examples.
- Durations are a whole number and a unit, such as `30s`, `10m`, `8h` or `7d`.
- Paths start from the folder the config is in.
- Keys and other secrets don't go into the config. You name an environment variable, as `{ env = "NAME" }`, or a file that only you can read, as `{ file = "path" }`.

Wye doesn't reload the file. It reads all of it when it starts, and refuses to start on a name it doesn't know. [`wye check`](commands.md#wye-check), or `wye doctor` in Wye 0.2, finds mistakes in a config before that.

{{reference examples/wye.toml}}
