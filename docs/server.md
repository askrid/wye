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

The command opens the port only to the server itself, because Wye speaks plain HTTP unless it has [a certificate](#a-certificate-of-your-own). If your load balancer runs on another machine, write `-p 8080:8080` and let nothing else reach that port.

In a container, Wye has to listen on `0.0.0.0:8080`, as the config from `wye init --shared` does. It refuses to do that without `[auth]`, so nobody opens a gateway to the network by accident.

A key can also come from a file, as in `provider_key = { file = "/run/secrets/anthropic" }`. The image has no shell, so it can't come from [a command](providers.md#a-key-from-a-command) here.

The image holds the released program for x86_64 and arm64. It runs as user 65532 and not as root, so that user has to be able to read the config and the files it names. The tag `0.2` moves with every fix to 0.2, and `0.2.0` always stays the same.

## HTTPS

Other machines send the gateway tokens and prompts, so they should reach it over HTTPS. [Caddy](https://caddyserver.com/docs/quick-starts/reverse-proxy) can stand in front of Wye, and gets a certificate for a public name by itself:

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

## A certificate of your own

If you already have a certificate, such as one from your company's CA, Wye can use it itself, and nothing has to stand in front. Wye 0.2 can't do that.

```toml wye.toml
[server]
listen = "0.0.0.0:8080"
cert_file = "fullchain.pem"
key_file = "privkey.pem"
```

`cert_file` holds the server's certificate first, and after it those that lead to the CA. `key_file` holds its private key, without a password. Both are PEM files, and the user that runs Wye has to be able to read them. certbot gives its files the same names, but [only root can read them](https://eff-certbot.readthedocs.io/en/stable/using.html#where-are-my-certificates) until you change that.

The gateway's address now begins with `https://`. With Docker, `-p 443:8080` opens it on the usual port, so the address is `https://wye.example.com`. Plain `http://` works only on the machine that Wye runs on, which for a container is the container itself. Everybody else gets a 400 that says why.

When you renew the certificate, put the new files in place of the old ones. The gateway uses them for new connections within two seconds, and answers in progress go on. [`wye check`](commands.md#wye-check) says until when a certificate is valid, and whether the file lacks one between it and a public CA.

If the certificate comes from a CA of your own, each program has to trust that CA. Of 17 coding agents I tried, 15 do once `NODE_EXTRA_CA_CERTS` and `SSL_CERT_FILE` both name the CA's file, and so do the SDKs of Anthropic and OpenAI, `wye run` and `wye status`. Some programs then trust only what is in the second file, so put the public CAs into it as well. Goose reads `GOOSE_CA_CERT_PATH` instead, and for Copilot CLI I found no way.

## Without a container

[Install Wye](start.md) on the server and put the config there as `~/.wye/wye.toml`. [`wye start`](commands.md#wye-start) then runs the gateway as a systemd service that belongs to your user. The service doesn't get the keys in your shell's variables, so put each API key into a file next to the config, and name that file in `provider_key`.

If you have a service manager of your own, let it run `wye serve -c <config>`. The gateway writes its messages to stderr, and the usage log to `~/.wye/usage.jsonl` or to the file that `--usage-log` names. Each request in progress takes two open files, so raise the limit to 65536 with `ulimit -n` or its equivalent. `wye start` does that by itself.

## More than one

I haven't run several gateways in production yet. They don't talk to each other or keep anything between requests, so you can run any number of them from the same config behind a load balancer. Its health check is `/readyz`, over HTTPS if the gateway has a certificate.

```toml wye.toml
[server]
listen = "0.0.0.0:8080"
drain_delay = "10s"
```

With this, a gateway that is told to stop keeps working for ten seconds while `/readyz` already fails, so the load balancer turns away first. Requests still running after that get 30 seconds to finish, which `shutdown_grace` changes. Give your platform a stop timeout five seconds longer than the two together, because the last records are written after them. A second signal, or a second Ctrl-C, ends the open requests and stops Wye at once.

## Sizing

I haven't measured a large team. By [my benchmarks](benchmarks.md), which ran against a stand-in for the provider, someone who has five answers streaming at once takes about 0.4% of a vCPU and 270 KB of memory. That is 14 µs for each of 250 pieces a second, and 53 KB for each stream. The programs talked to Wye over plain HTTP there. I haven't measured what [a certificate of your own](#a-certificate-of-your-own) adds.
