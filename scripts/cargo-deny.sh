#!/usr/bin/env bash
# Runs cargo-deny with the given arguments on a GitHub runner (Linux, x86-64),
# which has none installed. For your own machine: cargo install cargo-deny.
#
# It is downloaded with the workflow's token (GH_TOKEN), because anonymous
# downloads from the runners returned no archive on 2026-11-08, three runs in
# a row, and checked against its published SHA-256 before it runs.
set -euo pipefail

version=0.20.2
sha256=9f12ed4c49936e09b48bf862b595cde2fe64fcbd9d74dfacac6131ca824c8d5f
name=cargo-deny-$version-x86_64-unknown-linux-musl
dir=${RUNNER_TEMP:?is set on GitHub runners only}

if [ ! -x "$dir/$name/cargo-deny" ]; then
    gh release download "$version" --repo EmbarkStudios/cargo-deny \
        --pattern "$name.tar.gz" --dir "$dir"
    echo "$sha256  $dir/$name.tar.gz" | sha256sum --check
    tar -xzf "$dir/$name.tar.gz" -C "$dir"
fi
exec "$dir/$name/cargo-deny" "$@"
