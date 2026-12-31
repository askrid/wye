# Configuration

Wye reads one TOML file. That is `~/.wye/wye.toml`, unless you name another with `-c` or in the variable `WYE_CONFIG`. This much is enough:

```toml ~/.wye/wye.toml
[[upstreams]]
provider = "anthropic"
provider_key = { env = "ANTHROPIC_API_KEY" }
```

- **Values.** The ones shown for `[server]` and `[[upstreams]]` are the defaults, where there is one. The other sections are off until you add them, and show examples.
- **Durations** are a whole number and a unit, such as `30s`, `10m`, `8h` or `7d`.
- **Paths** start from the folder the config is in.
- **Keys and other secrets** don't go into the config. You name an environment variable, as `{ env = "NAME" }`, or a file that only you can read, as `{ file = "path" }`.

Wye doesn't reload the file. It reads all of it when it starts, and refuses to start on a name it doesn't know. [`wye doctor`](commands.md) checks a config, finds its keys, and tries the address of each provider.

{{reference examples/wye.toml}}
