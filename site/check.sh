#!/usr/bin/env bash
# The website's check: formatting, lints, tests, a build of site/out (which
# fails on a missing source, a broken link here or in the repository's
# Markdown, or a resource from another origin), and the size of the pages.
# GitHub runs it on every push to main and every pull request, and deploys
# only what has passed (.github/workflows/site.yml). It never builds the
# gateway.
set -euo pipefail
cd "$(dirname "$0")"

if (( $# )); then echo "usage: site/check.sh (no arguments; see the header)" >&2; exit 2; fi

# Run under the machine lock, so the build never lands in the middle of a
# benchmark of the gateway on the same machine.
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
# license), text gzipped, the font and icon as they are. A new asset is
# counted until it is named here.
budget=$((40 * 1024))
gz() { gzip -9c "$1" | wc -c; }
total=$(gz out/index.html)
while IFS= read -r -d '' asset; do
  case $asset in
    out/assets/share.jpg | out/assets/*-180.png | *.txt) ;;
    *.woff2 | *.png) total=$(( total + $(wc -c <"$asset") )) ;;
    *) total=$(( total + $(gz "$asset") )) ;;
  esac
done < <(find out/assets -type f -print0)
echo "site: a first visit weighs $(( total / 1024 )) KiB of its $(( budget / 1024 )) KiB budget"
if (( total > budget )); then
  echo "site: over budget" >&2
  exit 1
fi

# A page of the documentation loads the same font and icon. On its own it fits
# in what a server sends before it hears back, ten packets, so that it is
# there after one round trip.
most=$((14 * 1024))
largest=0
while IFS= read -r -d '' page; do
  size=$(gz "$page")
  if (( size > most )); then
    echo "site: $page is $size bytes compressed, over the $most of a page" >&2
    exit 1
  fi
  if (( size > largest )); then largest=$size; fi
done < <(find out/docs -name index.html -print0)
echo "site: the largest page of the documentation is $(( largest / 1024 )) KiB of its $(( most / 1024 ))"
