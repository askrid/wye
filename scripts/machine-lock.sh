#!/usr/bin/env bash
# Runs a command while holding the machine lock, so heavy jobs on this
# machine (a gate's builds and benchmark, an A/B run, a site build with
# screenshots) run one at a time and none skews another's measurements.
#
#   scripts/machine-lock.sh <command> [arguments...]
#
# The lock is one file in the git common directory, so every worktree of the
# repository shares it. The command finds WYE_MACHINE_LOCKED set, and jobs it
# starts run directly. In CI, which runs one job per machine, and on Linux,
# which has no lockf, the command runs without a lock.
set -euo pipefail

if (( $# == 0 )); then
  echo "usage: scripts/machine-lock.sh <command> [arguments...]" >&2
  exit 2
fi
nested=${WYE_MACHINE_LOCKED:-}
# Also without a lock: check.sh and bench.sh start themselves again through
# this script until they find it.
export WYE_MACHINE_LOCKED=1
if [[ -n $nested || -n ${CI:-} || ! -x /usr/bin/lockf ]]; then
  exec "$@"
fi

lock="$(git rev-parse --path-format=absolute --git-common-dir)/wye-machine.lock"
if ! /usr/bin/lockf -k -s -t 0 "$lock" true; then
  echo "machine-lock: another heavy job holds $lock; waiting" >&2
fi
exec /usr/bin/lockf -k "$lock" "$@"
