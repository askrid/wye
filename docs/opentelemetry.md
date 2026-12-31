# OpenTelemetry and Prometheus

When a request has finished, Wye can send its record to an OpenTelemetry collector, or straight to a backend that takes OTLP over HTTP. The usage log gets it as before. If you have Prometheus and no collector, it can [read the metrics](#prometheus) from the gateway itself.

```toml wye.toml
[telemetry]
otlp_endpoint = "http://localhost:4318"
otlp_headers = { env = "OTLP_HEADERS" }   # for a backend that wants a key
service_name = "wye"                      # the default
```

Wye adds `/v1/logs`, `/v1/metrics` and `/v1/traces` to the endpoint and sends JSON, so a backend that takes only protobuf or gRPC needs a collector in between. Plain HTTP works only for a collector on the same machine.

Headers are written as `name=value`, with commas between them. If a value has a space or a comma in it, write `%20` or `%2C`, as in `Authorization=Basic%20abc`. That is the format of `OTEL_EXPORTER_OTLP_HEADERS`, so you can copy the line your backend shows you. When Wye runs as a service, keep them in a file, with `{ file = "otlp-headers" }`, or let [a command](providers.md#a-key-from-a-command) print them.

No prompt or answer is ever sent, and neither is a key. If the backend is down or refuses them, requests go on as usual and those records are lost. The gateway's messages say why.

## Metrics

| Metric | Split by |
|---|---|
| `wye.requests` | endpoint, provider, status, outcome |
| `wye.request.duration`, in seconds | endpoint, outcome |
| `wye.time_to_first_token`, in seconds | model, request class, provider |
| `wye.requests.active` | |
| `wye.tokens` | kind of token, model, request class, provider |
| `wye.cost`, in USD | model, request class, provider |
| `wye.cache.misses` | reason |
| `wye.tool.calls` | tool |
| `wye.failovers` | provider, reason |
| `wye.upgrade.issues` | next model, rule |
| `wye.records.dropped` | |

They count from the gateway's start, and a change to the config doesn't set them back. A collector gets them every 10 seconds. Wye 0.2 sends the duration in milliseconds.

No metric has a caller's name on it. For the cost per person, add up `wye.cost_usd` in the logs by `enduser.id`. It is sent as text to stay exact, so it has to be turned into a number first.

Several gateways can send to the same backend. Each picks a random `service.instance.id` when it starts, so the backend can tell their metrics apart and add them up. (Wye 0.2 doesn't send one, so give each gateway its own `service_name` there.)

## Prometheus

From Wye 0.3 on, Prometheus can read the metrics without a collector in between, at an address of their own:

```toml wye.toml
[telemetry]
prometheus_listen = "127.0.0.1:9931"
```

From the next start of the gateway on, they are at `http://127.0.0.1:9931/metrics`. This is the part for Prometheus' own config:

```yaml
scrape_configs:
  - job_name: wye
    static_configs:
      - targets: ["127.0.0.1:9931"]
```

A collector would give Prometheus the same names, so a dashboard works either way. Dots become underscores, the unit comes last, and what only grows ends in `_total`. So `wye.requests` is `wye_requests_total`, and `wye.request.duration` is `wye_request_duration_seconds`. This query gives the cost of each model since the gateway's start:

```promql
sum by (gen_ai_response_model) (wye_cost_USD_total)
```

For one day it would be `increase(wye_cost_USD_total[1d])`, which is an estimate. It leaves out what a model had cost when Prometheus first saw it, and that is everything if the model was used only once. [`wye report --since 1d`](usage.md) gives the exact sum.

This address wants no token. Whoever reaches it sees which models and tools are used, how much, and what that costs, but no prompts, keys or callers' names. On a server, open it only to your own network. In a container, listen on `0.0.0.0:9931` and leave the port out of the `-p` options, since Prometheus can reach it over a network that the two containers share.

The gateway's own address doesn't have the metrics. With `[auth]`, the token of any caller would open everyone's numbers there.

## Traces

Each request is a span, such as `POST /v1/messages`, and each tool call that Claude Code reports is one too, such as `execute_tool Bash`. A failed request brings no tool calls into the trace, because its retry reports the same ones again. All spans of one session are in one trace, even when different gateways served them, so you see a session as a timeline. A request that brings a `traceparent` header joins that trace instead.

## Logs

Each record of the [usage log](records.md) becomes a log entry. Where OpenTelemetry has a name for something, that name is used:

| In the log file | In OpenTelemetry |
|---|---|
| `endpoint` | `http.route` |
| `status` | `http.response.status_code` |
| `subject` | `enduser.id` |
| `session_id` | `session.id` |
| `requested_model` | `gen_ai.request.model` |
| `model` | `gen_ai.response.model` |
| `input_tokens` and the two for the cache, added up | `gen_ai.usage.input_tokens` |
| `output_tokens` | `gen_ai.usage.output_tokens` |
| `cache_read_input_tokens` | `gen_ai.usage.cache_read.input_tokens` |
| `cache_creation_input_tokens` | `gen_ai.usage.cache_write.input_tokens` |
| `first_token_ms` | `gen_ai.response.time_to_first_chunk`, in seconds |
| `agent_id`, `agent_type` | `gen_ai.agent.id`, `gen_ai.agent.name` |
| the others, such as `upstream` | `wye.` and the name, such as `wye.upstream` |
| `tool_durations` | only the [spans](#traces) of the tools |
| `unix_ms` | the time of the entry |

Lists and tables, such as `failovers` and `tool_calls`, arrive as one text in JSON. Each entry also has `gen_ai.provider.name`.

OpenTelemetry counts the whole prompt as `gen_ai.usage.input_tokens`, also what came from the cache or went into it, so a dashboard made for another tool shows the right number here. Wye 0.2 left the cache out, and it called the tokens written to the cache `gen_ai.usage.cache_creation.input_tokens`.
