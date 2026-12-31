#!/usr/bin/env bash
# The gate: checks everything since the last push at once. Run it before a
# push, on the commit that will be pushed. A commit by itself runs nothing.
#
#   scripts/check.sh
#
# What has changed since origin/main decides what runs:
#
# - The website, a document, or a file that gives one of the site's addresses:
#   site/check.sh, which also follows every link in the repository.
# - Anything but the website and documents: fmt, clippy, rustdoc and all tests.
#   For the README and the documentation alone, only the tests that read them.
# - Code that a request passes through: the benchmark. It runs this checkout
#   and the last push in alternating rounds, and fails on a metric past its
#   limit in a run and its rerun (scripts/bench.sh gate).
#
# When all of it has passed and nothing is uncommitted, the commit is noted in
# the git directory, and .githooks/pre-push lets it onto main.
#
# Two variables adjust it:
#
#   WYE_GATE_AGAINST=<ref>        compare with another commit than origin/main:
#                                 the last release, to look for slow drift
#   WYE_GATE_ACCEPT=<pattern,...> let these metrics regress, only for an
#                                 approved tradeoff; its commit message gives
#                                 the numbers and the reason
set -euo pipefail
cd "$(dirname "$0")/.."

if (( $# )); then echo "usage: scripts/check.sh (no arguments; see the header)" >&2; exit 2; fi
# One heavy job at a time on this machine: builds and benchmarks hold the lock.
[[ -n ${WYE_MACHINE_LOCKED:-} ]] || exec scripts/machine-lock.sh scripts/check.sh
base=${WYE_GATE_AGAINST:-origin/main}
accept=${WYE_GATE_ACCEPT:-}
against=$(git rev-parse --verify --quiet "$base^{commit}") \
  || { echo "check.sh: there is no commit $base to compare with" >&2; exit 2; }
head=$(git rev-parse HEAD)
changed=$(git diff --name-only "$against")
[[ -n $changed ]] || { echo "check.sh: nothing has changed since $base"; exit 0; }

# Runs a step and reports how long it took.
step() {
  local name=$1; shift
  local start=$SECONDS
  echo "==> $name"
  "$@"
  echo "    $name: $((SECONDS - start))s"
}

# The gateway tests and the benchmark open thousands of sockets (2,000 paced
# streams, each a client and an upstream connection); macOS allows 256 open
# files by default.
if (( $(ulimit -n) < 8192 )); then ulimit -n 8192 2>/dev/null || true; fi

# What site/check.sh reads: the site, every document, and what its build
# (site/src/sources.rs) and its checks use besides.
site=(site '*.md' .github/workflows/site.yml examples/wye.toml clippy.toml
  rust-toolchain.toml scripts/machine-lock.sh)
# $changed is one argument per file: no tracked name has a space.
# shellcheck disable=SC2086
if ! git diff --quiet "$against" -- "${site[@]}" \
  || git grep -qF askrid.github.io/wye -- $changed; then
  step site site/check.sh
fi

# --locked: a stale Cargo.lock fails here, as in CI, instead of being
# rewritten and left out of the commit.
if grep -qvE '^site/|\.md$|^\.github/workflows/site\.yml$' <<<"$changed"; then
  step fmt cargo fmt --all --check
  step clippy cargo clippy --locked --all-targets --quiet -- -D warnings
  # The only unsafe code (alloc_stats.rs) builds only with this feature.
  step "clippy alloc-stats" cargo clippy --locked --quiet -p wye --features alloc-stats -- -D warnings
  step rustdoc env RUSTDOCFLAGS='-D warnings' cargo doc --locked --quiet --no-deps --workspace --document-private-items
  step test cargo test --locked --quiet
elif grep -qE '^(README\.md|docs/)' <<<"$changed"; then
  step "test config" cargo test --locked --quiet -p gateway-core config::tests
  step "test commands" cargo test --locked --quiet -p wye --test gateway the_documented
fi

# Tests, comments and the commands are not in a request's way.
measured=(':(glob)crates/*/src/**' ':(glob)crates/*/Cargo.toml' Cargo.toml Cargo.lock
  rust-toolchain.toml scripts/bench.sh ':(exclude,glob)crates/**/tests/**'
  ':(exclude,glob)crates/**/tests.rs' ':(exclude)crates/wye/src/cli.rs'
  ':(exclude)crates/wye/src/cli')
diff=$(git diff -U0 "$against" -- "${measured[@]}")
code=$(grep -E '^[-+]' <<<"$diff" | grep -vE '^(\+\+\+|---) |^[-+][[:space:]]*(//|# |$)' || true)
if [[ -z $code ]]; then
  echo "==> bench: skipped, a request passes through the same code as in $base"
else
  step "build release" cargo build --locked --release --quiet -p wye -p wye-bench
  # Allocation-counting build, in its own target dir so it never replaces the measured binary.
  step "build alloc-stats" cargo build --locked --release --quiet -p wye --features alloc-stats --target-dir target/alloc
  step bench scripts/bench.sh gate "$against" --allow-new ${accept:+--accept "$accept"}
fi

if [[ $(git rev-parse HEAD) == "$head" && -z $(git status --porcelain) ]]; then
  echo "$head $against" > "$(git rev-parse --git-common-dir)/wye-checked"
  echo "==> passed: ${head:0:7} can be pushed"
else
  echo "==> passed, but with uncommitted files, so this isn't noted for a push"
fi
