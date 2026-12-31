#!/usr/bin/env bash
# Benchmarks two Wye builds in alternating rounds on one machine, so clock
# speed, heat, and background load weigh on both alike: a stored result
# from another day would carry that day's machine state.
#
#   scripts/bench.sh gate [<ref>]                 this checkout against a commit,
#                                                 or against the last release
#   scripts/bench.sh ab <wye-a> <wye-b> [rounds]  two binaries: every metric and
#                                                 b's change, no verdict
#
# gate: builds <ref> in a worktree (target/reference, kept between runs, so a
# new reference rebuilds only what changed), then `wye-bench gate` runs both
# commits in alternating rounds, every side with its own wye-bench, compares
# them under both commits' limits, and reruns once on a regression; it fails
# only on a metric past its limit in both runs, or on any failed request or
# stream (crates/wye-bench/src/gate.rs). Results go to target/bench, where
# compare.txt holds the last comparison. GitHub runs it for every push to main
# and every pull request (.github/workflows/ci.yml).
#
# A regression worth its price passes when a commit since <ref> names the
# metric in a last line, such as `Bench-accept: unary_added_p50_us`.
#
# ab: for effects below the gate's tolerances. `wye-bench alternate` runs
# each binary once per round (median of 3 each), then `wye-bench diff`.
set -euo pipefail

usage() {
  sed -n '6,9p' "$0" | sed 's/^# //' >&2
  exit 2
}
command=${1:-}
case $command in
  gate) (( $# <= 2 )) || usage ;;
  # Resolved before the cd, so paths relative to the caller's directory work.
  ab) (( $# >= 3 )) || usage; set -- ab "$(realpath "$2")" "$(realpath "$3")" "${4:-3}" ;;
  *) usage ;;
esac
cd "$(dirname "$0")/.."
# One heavy job at a time on this machine (scripts/machine-lock.sh).
[[ -n ${WYE_MACHINE_LOCKED:-} ]] || exec scripts/machine-lock.sh scripts/bench.sh "$@"
# Thousands of sockets: 2,000 paced streams, each a client and an upstream
# connection; macOS allows 256 open files by default.
if (( $(ulimit -n) < 8192 )); then ulimit -n 8192 2>/dev/null || true; fi
tree=target/reference

# Checks out commit $1 in the worktree.
checkout_reference() {
  if [[ -e $tree/.git ]]; then
    git -C "$tree" checkout --quiet --detach --force "$1"
  else
    # A restored build cache (CI) holds the tree's target/ but no worktree:
    # keep the build across the worktree's re-creation.
    rm -rf target/reference-target
    if [[ -d $tree/target ]]; then mv "$tree/target" target/reference-target; fi
    rm -rf "$tree"
    git worktree prune
    git worktree add --quiet --detach "$tree" "$1"
    if [[ -d target/reference-target ]]; then mv target/reference-target "$tree/target"; fi
  fi
}

build() {
  (cd "$1" &&
    cargo build --locked --release --quiet -p wye -p wye-bench &&
    cargo build --locked --release --quiet -p wye --features alloc-stats --target-dir target/alloc)
}

case $command in
  gate)
    # The release before this commit, whose own tag doesn't count.
    ref=${2:-$(git describe --tags --abbrev=0 --match 'v*' --exclude '*-*' HEAD^)}
    sha=$(git rev-parse --verify --quiet "$ref^{commit}") || { echo "unknown commit: $ref" >&2; exit 2; }
    # Tests, comments and the commands are not in a request's way.
    measured=(':(glob)crates/*/src/**' ':(glob)crates/*/Cargo.toml' Cargo.toml Cargo.lock
      rust-toolchain.toml scripts/bench.sh ':(exclude,glob)crates/**/tests/**'
      ':(exclude,glob)crates/**/tests.rs' ':(exclude)crates/wye/src/cli.rs'
      ':(exclude)crates/wye/src/cli')
    diff=$(git diff -U0 "$sha" -- "${measured[@]}")
    # No grep -q: it would end the pipe early, which pipefail takes for a failure.
    code=$(grep -E '^[-+]' <<<"$diff" | grep -vE '^(\+\+\+|---) |^[-+][[:space:]]*(//|# |$)' || true)
    if [[ -z $code ]]; then
      echo "==> skipped: a request passes through the same code as in $ref"
      exit 0
    fi
    accepted=$(git log --format='%(trailers:key=Bench-accept,valueonly,separator=%x2C)' "$sha..HEAD" |
      sed '/^$/d' | paste -sd , -)
    start=$SECONDS
    checkout_reference "$sha"
    build "$tree"
    build .
    echo "    build: $((SECONDS - start))s"
    echo "==> benchmark against $ref${accepted:+, accepting $accepted}"
    ./target/release/wye-bench gate --reference "$tree" --current . --out target/bench \
      --allow-new ${accepted:+--accept "$accepted"}
    ;;
  ab)
    cargo build --locked --release --quiet -p wye-bench
    bench=./target/release/wye-bench out=target/bench/ab
    "$bench" alternate --side "a=$bench,$2" --side "b=$bench,$3" \
      --rounds "$4" --repeat 3 --out "$out"
    "$bench" diff "$out/a.json" "$out/b.json"
    ;;
esac
