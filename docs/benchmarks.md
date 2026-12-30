# Benchmarks

I ran Wye and four other gateways on the same cloud machine, against a stand-in for the provider, and measured how much latency each one adds and what it takes in CPU and memory. The numbers are from November 5, 2026. All five have had releases since then.

## Results

| Measurement | Wye | agentgateway 1.7 | Bifrost 2.3 | KrakenD 3.0 | LiteLLM 1.105 |
|---|--:|--:|--:|--:|--:|
| Added time, median (ms) | 0.33 | 0.91 | 3.2 | 0.46 | 107 |
| Added time, p99 (ms) | 0.63 | 1.7 | 14 | 2.9 | 185 |
| Added time, 1 MB (ms) | 1.8 | 13 | 79 | 1.9 | 129 |
| Event delay, median (ms) | 0.08 | 0.11 | 8.4 | 209 | 11 |
| Event delay, p99 (ms) | 0.28 | 1.0 | 132 | 404 | 490 |
| CPU per request (µs) | 63 | 118 | 506 | 105 | 13,800 |
| CPU per event (µs) | 14 | 17 | 58 | 20 | 140 |
| Memory at the start (MB) | 28 | 61 | 358 | – | 2,140 |
| Memory at the end (MB) | 194 | 405 | 5,400 | 279 | 3,700 |

Added time is how much longer a small request takes than without a gateway, with 32 of them running at once. The third row is the median for requests of 1 MB, 16 at once, because Claude Code sends the whole conversation each time, and a long conversation gets that big. Event delay is the same for one piece of a streamed answer. For that, 2,000 streams run at once and send a piece every 20 ms, about as fast as a model writes.

Each number is the median of three fresh AWS machines (`c7i.4xlarge`), and every gateway had the same two cores. I didn't measure KrakenD's memory at the start, and it skipped the idle and the stalled streams, so its memory at the end comes from less work.

KrakenD's free edition passes an answer on when 4 KB of it have gathered, so a small event waits for the ones after it. Its paid edition can stream without that.

I also ran 1,000 streams beside large uploads, and again beside 200 clients that had stopped reading. LiteLLM failed between 104 and 132 requests and streams on each machine. Wye, agentgateway and Bifrost failed none, and KrakenD didn't take part.

## Does it matter

For one person, hardly. A model takes seconds to answer, and even the slowest of these gateways adds about 0.1 seconds. It starts to matter when many agents share a small machine.

## Where the others are better

- **KrakenD** moves large answers faster, 3.7 GB/s against 2.4, because it gathers small writes into bigger ones.
- **agentgateway** is faster on the first requests after it starts, 1.3 ms against 2.3, and holds less memory for a client that stops reading, 22 KB against 537.
- **LiteLLM** needs less memory for a stream that sits idle over plain HTTP, 4 KB against 32.

## What the numbers leave out

- The provider was a program on the same machine that answers at once. There was no network in between, and no model thinking.
- LiteLLM is its Python proxy here. It also has a gateway in Rust, which was still a beta.

Vendors' own numbers are often lower because they count less. Bifrost's 11 µs [leaves out](https://docs.getbifrost.ai/benchmarking/t3.xl) JSON handling and the HTTP call. LiteLLM's 8 ms is [what the proxy reports about itself](https://docs.litellm.ai/docs/benchmarks). Here, everything between the client and the provider counts.

## How the others were set up

I set each one up as its documentation suggests for this kind of traffic, and turned off what Wye doesn't do.

- **agentgateway 1.7.0**, the release binary, with one model in `detect` passthrough, no access log, and room for requests of 32 MiB.
- **Bifrost 2.3.2**, the official binary, with the pools and buffers of its own published benchmark, no request log and no retries. The requests look like Claude Code's, because those are the ones it passes on byte for byte.
- **KrakenD CE 3.0.1**, with `no-op` encoding and no access log.
- **LiteLLM 1.105.0** on CPython 3.12, with a pass-through endpoint, no database, and one worker per CPU.

Two of them drop or refuse answers that don't look like Anthropic's. Every gateway therefore got complete Messages streams, and replies with `model`, `stop_reason` and `stop_sequence`.

The repository has [the configs](../crates/wye-bench/src/gateway_process/competitors.rs) and [all the numbers](../bench/reference/results/2026-11-05-7a83fae/median.json), with a folder for each of the three machines beside them. If you know a better config, please [open an issue](https://github.com/askrid/wye/issues).

## Running it yourself

This compares Wye with no gateway at all, on your own machine:

```bash
git clone https://github.com/askrid/wye && cd wye
cargo build --release
ulimit -n 8192
target/release/wye-bench run --wye target/release/wye --out results.json
```

After the build it takes about three minutes, and nothing else should run meanwhile. `ulimit` is for macOS, which allows 256 open files where the benchmark opens thousands of connections.

`--agentgateway`, `--bifrost`, `--krakend` and `--litellm` each add another gateway and take the path of its program. Everything runs three times and the medians count, so `--repeat 1` gives a quick first look.

To repeat the table at the top, [`run.sh`](../bench/reference/run.sh) starts a fresh AWS machine, runs all five gateways on it, copies the results and deletes the machine, for about $0.40. The table has the median of three such runs. The comment at the script's top says what it needs.

The same program runs before a change to Wye's code goes in, against the version before it. If the change makes Wye slower or heavier by more than a set margin, it stays out, unless the commit says why it's worth it.
