# Benchmarks

On November 5, 2026, I ran Wye and four other gateways on the same kind of cloud machine, against a stand-in for the provider. I measured how much time each one adds to a request, and how much CPU and memory it needs. All five have had releases since then, so their numbers may be different by now.

I wrote one of the five, so please read this with that in mind. The end of the page says how to reproduce all of it.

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

Added time is how much longer a small request takes than it would without a gateway, with 32 of them running at once. The third row is the median for requests of 1 MB, 16 at once. A coding agent sends the whole conversation with each request, and a long one gets that big. Event delay is the added time for one piece of a streamed answer. For that, 2,000 streams run at once and send a piece every 20 ms, which is about as fast as a model writes.

Each number is the median of three fresh AWS machines (`c7i.4xlarge`), and every gateway had the same two cores. I didn't measure KrakenD's memory at the start. I also left it out of the tests with idle and stalled streams, so its memory at the end comes from less work.

I had set agentgateway 1.7 to pass each request on without parsing it, but it parsed them all the same. [Version 1.8](https://github.com/agentgateway/agentgateway/releases/tag/v1.8.0) follows that setting, so it may well be faster than these numbers.

LiteLLM's times and CPU are too high, and that is my mistake. My requests named a model that doesn't exist. LiteLLM looks up a price for each request, and when it found none for mine, it wrote an error of more than 50 lines to its log. On my laptop, such a request took it 14 ms of CPU, and one that named a real model took 6.

I noticed both only in January 2027. The next run will have the newer versions and a real model.

KrakenD's free edition passes an answer on in pieces of 4 KB, so a small event waits for the ones after it. Its paid edition can stream without this wait.

I also ran 1,000 streams together with large uploads, and again with 200 clients that had stopped reading. With LiteLLM, between 104 and 132 requests and streams failed on each machine, and the errors in its log may have caused that too. With Wye, agentgateway and Bifrost none did, and KrakenD didn't take part.

## Does it matter

If you work alone, you will hardly notice the difference between these gateways. A model takes seconds to answer, and even the slowest of them adds no more than about 0.1 seconds. It starts to matter when many agents share a small machine.

## Where the others are better

- KrakenD moves large answers faster than Wye, at 3.7 GB/s against 2.4, because it gathers small writes into bigger ones.
- agentgateway is faster with the first requests after it starts, at 1.3 ms against 2.3. It also holds less memory for a client that stops reading, 22 KB against 537.
- LiteLLM needs less memory for a stream that sits idle over plain HTTP, 4 KB against 32.

## What the numbers leave out

- The provider was a program on the same machine that answers at once, so the numbers include no network and no model.
- By LiteLLM I mean its Python proxy. The project also has a gateway in Rust, which was still a beta.

Two of the projects publish lower numbers for themselves, because they measure something else. Bifrost's 11 µs [doesn't include](https://docs.getbifrost.ai/benchmarking/t3.xl) JSON handling and the HTTP call, and LiteLLM's 8 ms is [what the proxy reports about itself](https://docs.litellm.ai/docs/benchmarks). I measured everything between the client and the provider.

## How the others were set up

I set each one up as its documentation suggests for this kind of traffic, and turned off what Wye doesn't do, so that all of them had about the same work.

- agentgateway 1.7.0, the release binary, with one model in `detect` passthrough, which [had no effect](#results), no access log, and room for requests of 32 MiB.
- Bifrost 2.3.2, the official binary, with the pools and buffers of its own published benchmark, no request log and no retries. The requests look like Claude Code's, because those are the ones it passes on byte for byte.
- KrakenD CE 3.0.1, with `no-op` encoding and no access log.
- LiteLLM 1.105.0 on CPython 3.12, with a pass-through endpoint, no database, and one worker per CPU.

Two of them drop or refuse answers that don't look like Anthropic's. Every gateway therefore got complete Messages streams, and replies with `model`, `stop_reason` and `stop_sequence`.

The repository has [the configs](../crates/wye-bench/src/gateway_process/competitors.rs) and [all the numbers](../bench/reference/results/2026-11-05-7a83fae/median.json), with a folder for each of the three machines next to them. I know Wye better than I know the others. If I set one of them up badly, please [tell me](https://github.com/askrid/wye/issues), so that I can measure it again.

## Running it yourself

This compares Wye with no gateway at all, on your own machine:

```bash
git clone https://github.com/askrid/wye && cd wye
cargo build --release
ulimit -n 8192
target/release/wye-bench run --wye target/release/wye --out results.json
```

After the build it takes about three minutes, and the numbers are only good if nothing else runs meanwhile. `ulimit` is for macOS, which allows 256 open files where the benchmark opens thousands of connections.

`--agentgateway`, `--bifrost`, `--krakend` and `--litellm` each add another gateway and take the path of its program. `--litellm-rust` takes the same program as `--litellm` and turns on its Rust server. Everything runs three times, and the result has the medians. For a quick first look there is `--repeat 1`.

To reproduce the table at the top, [`run.sh --commit 7a83fae`](../bench/reference/run.sh) starts a fresh AWS machine, runs the versions in the table on it, copies the results and deletes the machine, for about $0.40. The table has the median of three such runs. The comment at the top of the script lists what it needs.

GitHub runs the same program after each push that changes how Wye handles a request, and compares it with the last release. If Wye got slower or heavier by more than a set margin, I fix that before the next release, or a commit says why it is worth it.
