# Contributing

Bug reports, questions and changes are all welcome. I maintain Wye alone, so please open an issue before you start on something large. Then we can find out whether it fits before it has cost you a weekend. [The roadmap](docs/roadmap.md) says what I plan to build and what I decided against. If you have found a vulnerability, please send [a private report](SECURITY.md) instead.

For a bug, it helps me most to have the output of `wye --version`, your config without its keys, and the request's line from `~/.wye/usage.jsonl`. That line holds no prompt and no key.

## Building and testing

```bash
git clone https://github.com/askrid/wye && cd wye
ulimit -n 8192
cargo test
```

rustup installs the pinned toolchain by itself. `ulimit` is for macOS, which allows 256 open files. The tests talk to a stand-in for the providers, so they need no key and cost nothing. For an editor, run `rustup component add rust-analyzer rust-src` as well.

To try your build next to a gateway you already run, give it a folder and a port of its own:

```bash
export WYE_HOME=$PWD/target/home WYE_URL=http://127.0.0.1:8081
cargo run -p wye -- init
printf '\n[server]\nlisten = "127.0.0.1:8081"\n' >> "$WYE_HOME/wye.toml"
cargo run -p wye -- serve
```

In a second terminal with the same two variables, `cargo run -p wye -- run claude` then starts Claude Code through it.

| Path | What's in it |
|---|---|
| `crates/gateway-core` | Every decision: config, tokens, models, choice of provider, prices, and the readers of request and response bodies |
| `crates/wye` | The program: server, connections to providers, usage log, commands |
| `crates/wye-testkit` | What tests share: a stand-in provider, certificates, keys |
| `crates/wye-bench` | The benchmark. The comment at the top of its `main.rs` explains what it measures |
| `bench/` | The published results, and the scripts that made them |
| `docs/` | [The documentation](docs/README.md). [How Wye works](docs/architecture.md) is the part to read before a change |
| `examples/` | A config with every setting, and one each for a team and an app |
| `site/` | The front page, and the program that makes the website from it and from `docs/` |

## What a change has to pass

GitHub checks each push to `main` and each pull request. These commands do most of it on your own machine:

```bash
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked --no-deps --workspace --document-private-items
cargo test --locked
site/check.sh
```

The last one builds the website and follows every link. GitHub runs the tests on both Linux and macOS, and there it also starts and stops the gateway with the real systemd and launchd. It runs `cargo deny` too, which looks at the licenses and known vulnerabilities of the dependencies, and the benchmark below.

I push straight to `main`, and nothing runs on my machine when I commit or push. When a check fails on `main`, the next commit fixes it, and nothing is released until then.

### The gate

Wye should never be what a request waits for, so GitHub also benchmarks each change to the code. That benchmark is the gate. It builds two versions and measures them in turn on one machine, three rounds each. A pull request is compared with `main`. A push to `main` is compared with the last release, because small losses add up and each of them passes alone. If a request passes through the same code in both versions, there is nothing to measure. Tests, comments and the commands don't count as such code.

The gate fails when a request or stream fails, or when a number is worse by more than a set margin, twice in a row. For the time added to a small request the margin is 20% plus 40 µs. A single extra allocation per stream event is already too much.

- When it fails, please fix the change or revert it. Loosening a test or a margin only leaves the problem for the next person.
- `scripts/bench.sh gate <commit>` makes the same comparison on your machine. It takes about 10 minutes and keeps every core busy.
- Some slowdowns are worth it. The commit then says why, with the numbers before and after, and ends with a line such as `Bench-accept: unary_added_p50_us`. That number may be worse until the next release.
- An optimization goes in when it wins twice in `scripts/bench.sh ab <wye-a> <wye-b>`, which runs two builds in turn and prints every metric. If it makes something else worse, the commit says why it's worth it.

## Documentation

`docs/` holds the documentation, and each file in it is a page of [the website](https://askrid.github.io/wye/docs/). `docs/README.md` lists them, and the site shows them in its order. What only matters to someone changing Wye is here, or next to the code it explains. The README is for people who have never heard of Wye, and leaves the rest to the site.

`site/check.sh` writes the site to `site/out` and follows every link. `python3 -m http.server --directory site/out 8000` shows it on `http://localhost:8000`.

- A change and its documentation go in one commit.
- Each fact has one home, and other pages link to it. The settings live in `examples/wye.toml`, which the site turns into its Configuration page. Tests check that every setting is in it, and that every config in the documentation loads.
- The site describes `main`. Where the last release is different, say so in a sentence that names it, as in "Wye 0.2 has no such setting". The site then puts a line under the page's title that explains this to its readers.
- Write as you would explain it to a guest, in whole sentences and plain words. Say what you don't know as plainly as what you know.
- Describe what exists. Plans belong in the roadmap.
- Take commands, output and messages from the program, not from memory.
- Don't claim a speed without published results that others can reproduce, and say when a number comes from a test.
- Say which API, provider and feature you mean, because the others often differ.
- One line per paragraph and list item. Tables hold short values.
- Link to another page by its file, as in `teams.md#limits`. That works on GitHub, and the build turns it into the page's address.
- Commands go in a `bash` block and Prometheus queries in a `promql` block. Both wrap. A file goes in a block with its language and its name, as in `toml ~/.wye/wye.toml`, where a line has room for 79 characters. Each block gets a button that copies it, so it has to work when it's pasted as a whole.
- In `examples/wye.toml`, a line that begins with `# ` explains what comes after it, `#key = value` without the space is a setting that is off, and a `#` alone starts a new paragraph.
- The front page is README.md from its headline on, so a change to README.md changes the website too.

## Writing code

Requests have to arrive as they were sent, and that comes before speed. After that, the path of a request avoids copies, locks and waiting.

### Structure

- `gateway-core` makes the decisions. It opens no socket or file and never asks for the time, so a test can call every decision directly. The rest is in `wye`. Its commands call `gateway-core` too, and never reach into the path of a request.
- Write each decision once. `wye explain` and the policy tests of `wye check` call the same functions as the gateway, so their answers can't differ from it.
- Turn input into a type where it's read. Later code then only meets configs, tokens, patterns and prices that have been checked.
- Use a guard for anything that has to be given back, such as a permit, a counter, a share of a budget or the record of a request. Tokio cancels a task by dropping it, and then only a guard's `Drop` still runs.
- Give every buffer, queue and wait a limit, and count what a thing really takes. A body sent byte by byte needs far more memory than its length, so each piece that's held counts as at least 1 KiB.
- Closed sets are enums, matched without `dyn`. A trait needs two implementations, and a public item more than one user.
- A new provider is a variant of an enum. It doesn't get a crate.

### The path of a request

- Pass bodies on in the pieces they arrive in. Don't collect a streamed answer, and don't write a request again from parsed JSON. To change one value, replace its bytes.
- Don't block a worker. More than about 100 µs of CPU goes to `spawn_blocking`.
- Don't take a lock. Where one can't be avoided, never hold it across an `.await`.
- Don't panic. `unwrap`, `expect` and indexing fail the lint outside tests.
- Prepare whatever doesn't depend on the request in `Gateway::new`. A stream event should allocate nothing.
- Each spawned task has an owner that waits for it or stops it. At each `select!`, write down what happens to the branch that loses.
- Usage records never slow a request. When their queue is full, they're dropped and counted.

### Everywhere

- Errors are enums, one for each concern. No `anyhow`.
- Money is a whole number of pico-dollars. If a sum overflows, the cost is unknown.
- The type of a secret hides it from `Debug` and can't be serialized.
- `unsafe` appears only in `alloc_stats.rs`, which no release contains.
- Every module and public item has a doc comment. Its first line says what the thing is, and the rest gives the reasons. Comments wrap at 80 columns.
- A module with children is `foo.rs` and `foo/`. A file that passes 400 lines needs a reason.
- A dependency needs a reason in its commit, and `default-features = false`.
- Tests don't depend on real time or a real provider. Code that parses what strangers send gets property tests.
- A fix comes with a test that fails without it.
- Tuning such as `#[inline]`, SIMD or a build profile needs a measurement before and after. [How Wye works](docs/architecture.md#what-was-tried) lists what was tried already.

### Commands

Someone who has learned one command should be able to guess the next.

- The result goes to stdout, everything about running the command to stderr. There's no `--json` or `--filter`, because the usage log is JSON already and `jq` can read it.
- What a command works on is an argument, and how it works is a flag. A flag means the same everywhere, with the same default.
- A key or token never goes in a flag, because `ps` shows it to everyone. It comes from a file or an environment variable.
- Wye writes only its own files, such as the config and the logs. Everything else goes to stdout, and the shell puts it where it belongs.
- A command does what its name says and asks nothing. It asks only before something its name doesn't say, as `wye run` does before it starts the gateway. What Wye didn't write, it neither changes nor deletes.
- It exits with `0` when done, `1` when something failed, `2` when it was called wrongly, and `3` when it worked and a script should look at the result.
- Color appears only on a terminal, and only where it means something.

## Commits

[Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/), such as `fix(usage): count reasoning tokens once`. The body says why, with the measurements and what you decided against.

- One type for each commit: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `build`, `ci`, `chore` or `revert`.
- `perf` needs a measured gain. `refactor` changes no behavior and says so.
- The first line is imperative and lowercase, has no period, and stays under 72 characters.

| Scope | Covers |
|---|---|
| `gateway` | The path of a request in `crates/wye`: connections, forwarding, streaming, timeouts, shutdown |
| `routing` | Choosing a provider, failover, what differs between providers |
| `policy` | Tokens, model permissions, output limits, aliases, the model list |
| `usage` | Records, costs, prices, reasons for a cache miss |
| `telemetry` | OpenTelemetry and Prometheus |
| `upgrade` | The upgrade check |
| `config` | Settings and their validation |
| `cli` | Commands |
| `bench`, `gate`, `testkit` | The benchmark, the comparison of two versions with it, what tests share |
| `site`, `readme`, `changelog` | The site, the README, the changelog |
| `release`, `deps` | Releases and the image, dependencies |

Leave the scope out when a change spans the repository.

## What only the maintainer does

### Releases

1. Compare [the list of prices](crates/gateway-core/src/pricing/list.txt) with the two pages it names, and give it the day's date.
2. Raise `version` in `crates/wye/Cargo.toml` and `scripts/wye-installer.sh`, and write it in `CHANGELOG.md` where it says `Unreleased`.
3. Run `cargo test`. It fails until the installer and the commands in `docs/` name the new version, and [Usage and cost](docs/usage.md) the new list.
4. Remove the notes on what the last version does differently: `grep -rn 'Wye 0\.' README.md docs examples`.
5. Commit, push to `main`, and wait for `ci` to pass.
6. `git tag -a v0.3.0 -m "wye 0.3.0" && git push origin v0.3.0`.

When a release workflow has changed since the last release, I try it with a release candidate first. The steps are the same with the version `0.3.0-rc.1`, except that `CHANGELOG.md` and the documentation stay as they are. GitHub's `releases/latest` and the image's `latest` pass over a release candidate, so its installer is at `releases/download/v0.3.0-rc.1/wye-installer.sh`.

GitHub Actions builds and publishes the archives, the installer and the container image. It publishes nothing if `ci` hasn't passed on that commit. `release.yml` is made by [dist](https://github.com/axodotdev/cargo-dist) from `dist-workspace.toml`, so change that and run `dist generate`.

A push to `main` publishes the website.

### Published benchmarks

[`bench/reference/run.sh`](bench/reference/run.sh) runs all five gateways on new AWS machines, and the comment at its top says how. The results go in `bench/reference/results`, and the numbers in [Benchmarks](docs/benchmarks.md) and in the README's table.

### Review rounds

A review of one change sees only the files it touches. Before a release I read the whole repository, one concern at a time: requests that are malformed or hostile, peers that are slow or never stop, every number and name in the documentation against the code, and tests that can't fail.

A finding counts once it's been followed through the code. What doesn't get fixed goes in the roadmap, as [a bug](docs/roadmap.md#known-bugs) or as [a limit I accept](docs/roadmap.md#limits-i-accept), with the reason.
