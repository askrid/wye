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
- Keys and other secrets don't go into the config. You name an environment variable, as `{ env = "NAME" }`, or a file that only you can read, as `{ file = "path" }`. A key can also come from [a command](providers.md#a-key-from-a-command), such as one that asks your keychain.

When you save the config, the gateway that runs uses it within two seconds. The same is true of the files that it names, such as a key. Answers in progress go on as they began. If there is a mistake, such as a setting that Wye doesn't know, the gateway keeps the old config, and `wye status` and the gateway's messages say what is wrong. If the reason is somewhere else, such as a sign-in service that doesn't answer, the gateway tries again every minute. Only a new `listen` or `prometheus_listen` and new values of environment variables need a restart. Wye 0.2 reads its config only when it starts.

[`wye check`](commands.md#wye-check), or `wye doctor` in Wye 0.2, finds the mistakes in a config before a gateway uses it.

{{reference examples/wye.toml}}
