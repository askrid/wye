#!/usr/bin/env bash
# The website's check: formatting, lints, tests, a build of site/out (which
# fails on a missing source, a broken local link, or a resource from another
# origin), and the page budget. The pre-commit hook runs it for a commit that
# changes the site or a file the site reads. It never builds the gateway.
set -euo pipefail
cd "$(dirname "$0")"

if (( $# )); then echo "usage: site/check.sh (no arguments; see the header)" >&2; exit 2; fi

# The build shares this machine with the gateway's commit gate: run under the
# machine lock, so it never lands in the middle of a benchmark.
if [[ -z ${SITE_CHECK_LOCKED:-} ]]; then
  SITE_CHECK_LOCKED=1 exec ../scripts/machine-lock.sh ./check.sh
fi

cargo fmt --check
cargo clippy --locked --all-targets --quiet -- -D warnings
cargo test --locked --quiet
cargo run --locked --quiet

# What a first visit downloads, compressed as a server sends it: the front
# page with its stylesheet inline, and every file under out/assets but those
# a visit never fetches (the share image, the home-screen icon, the font's
# license), text gzipped, the font and images as they are. A new asset is
# counted until it is named here.
budget=$((110 * 1024))
gz() { gzip -9c "$1" | wc -c; }
total=$(gz out/index.html)
while IFS= read -r -d '' asset; do
  case $asset in
    out/assets/share.jpg | out/assets/*-180.png | *.txt) ;;
    *.woff2 | *.png | *.avif) total=$(( total + $(wc -c <"$asset") )) ;;
    *) total=$(( total + $(gz "$asset") )) ;;
  esac
done < <(find out/assets -type f -print0)
echo "site: a first visit weighs $(( total / 1024 )) KiB of its $(( budget / 1024 )) KiB budget"
if (( total > budget )); then
  echo "site: over budget" >&2
  exit 1
fi
