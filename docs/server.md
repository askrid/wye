# On a server

This page is about running a gateway that other machines use. [Teams](teams.md) and [Apps](apps.md) explain how to make its config and its tokens.

## Docker

On the server, put `wye.toml` into a folder called `wye`. Next to that folder, and with your API keys in `ANTHROPIC_API_KEY` and `OPENAI_API_KEY`, start the gateway:

```bash
docker run -d --name wye --restart unless-stopped \
  -p 127.0.0.1:8080:8080 \
  -v ./wye:/etc/wye:ro \
  -e ANTHROPIC_API_KEY -e OPENAI_API_KEY \
  ghcr.io/askrid/wye:0.2
```

`docker exec wye wye check` tells you whether the gateway reaches the providers (in Wye 0.2, that's `wye doctor`). `docker logs wye` shows its messages, and a line for each request.

Mount the folder, as this command does, and not only the file. A change to the config [applies by itself](config.md), but Vim, `sed -i` and `rsync` put a new file in the old one's place, and a container that has only the file would go on with the old one. Wye 0.2 needs `docker restart wye` after every change.

The command opens the port only to the server itself, because Wye speaks plain HTTP. If your load balancer runs on another machine, write `-p 8080:8080` and let nothing else reach that port.

In a container, Wye has to listen on `0.0.0.0:8080`, as the config from `wye init --shared` does. It refuses to do that without `[auth]`, so nobody opens a gateway to the network by accident.

A key can also come from a file, as in `provider_key = { file = "/run/secrets/anthropic" }`. The image has no shell, so it can't come from [a command](providers.md#a-key-from-a-command) here.

The image holds the released program for x86_64 and arm64, and runs it without root. The tag `0.2` moves with every fix to 0.2, and `0.2.0` always stays the same.

## HTTPS

Something in front of Wye has to hold the certificate. [Caddy](https://caddyserver.com/docs/quick-starts/reverse-proxy) gets one by itself:

```caddyfile Caddyfile
wye.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

I tested this with Caddy 2.11, and streamed answers come through piece by piece. Another proxy may need some settings:

- Let large requests through. Agents send the whole conversation each time, which can be more than a megabyte, and nginx refuses that unless you raise `client_max_body_size`.
- Turn buffering off, or a streamed answer arrives in lumps. In nginx that's `proxy_buffering off`.
- Raise the idle timeout. Wye waits up to 2 minutes for the next piece of a stream, and up to 10 for an answer that isn't streamed. An AWS load balancer hangs up after 60 seconds unless you change it.
- Exempt `/v1/messages` from a web application firewall. It can take the code in a prompt for an attack and answer 403.
- With Wye 0.2, have it remove what it adds about the caller, or that [goes on to the provider](security.md#what-the-provider-gets). In Caddy that's `header_up -X-Forwarded-*`.

A load balancer also answers with a 502 of its own [when it reuses a connection](https://docs.aws.amazon.com/elasticloadbalancing/latest/application/load-balancer-troubleshooting.html#http-502-issues) at the moment Wye closes it. Wye closes an idle connection after 620 seconds, and Wye 0.2 after 30, so let your load balancer close it sooner. Claude Code and the SDKs send such a request again by themselves.

## Without a container

[Install Wye](start.md) on the server and put the config there as `~/.wye/wye.toml`. [`wye start`](commands.md#wye-start) then runs the gateway as a systemd service that belongs to your user. The service doesn't get the keys in your shell's variables, so put each API key into a file next to the config, and name that file in `provider_key`.

If you have a service manager of your own, let it run `wye serve -c <config>`. The gateway writes its messages to stderr, and the usage log to `~/.wye/usage.jsonl` or to the file that `--usage-log` names. Each request in progress takes two open files, so raise the limit to 65536 with `ulimit -n` or its equivalent. `wye start` does that by itself.

## More than one

I haven't run several gateways in production yet. They don't talk to each other or keep anything between requests, so you can run any number of them from the same config behind a load balancer. Its health check is `/readyz`.

```toml wye.toml
[server]
listen = "0.0.0.0:8080"
drain_delay = "10s"
```

With this, a gateway that is told to stop keeps working for ten seconds while `/readyz` already fails, so the load balancer turns away first. Requests still running after that get 30 seconds to finish, which `shutdown_grace` changes. Give your platform a stop timeout five seconds longer than the two together, because the last records are written after them. A second signal, or a second Ctrl-C, ends the open requests and stops Wye at once.

## Sizing

I haven't measured a large team. By [my benchmarks](benchmarks.md), which ran against a stand-in for the provider, someone who has five answers streaming at once takes about 0.4% of a vCPU and 270 KB of memory. That is 14 µs for each of 250 pieces a second, and 53 KB for each stream.
