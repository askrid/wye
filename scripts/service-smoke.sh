#!/usr/bin/env bash
# Runs `wye start`, `status` and `stop` with the machine's own launchd or
# systemd. The tests have stand-ins for both, since a machine has room for only
# one gateway of a user, and it may be in use.
#
#   scripts/service-smoke.sh    needs target/debug/wye, which `cargo test` builds
#
# It kills, replaces and stops the gateway of the user who runs it, so it does
# nothing on any machine but GitHub's.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo "this is for GitHub's machines" >&2; exit 2; }
cd "$(dirname "$0")/.."
url=http://127.0.0.1:9930
wye=$HOME/.local/bin/wye

if [[ $(uname) == Darwin ]]; then
    pid() { launchctl print "gui/$UID/dev.wye.gateway" | awk '$1 == "pid" { print $3 }'; }
else
    pid() { systemctl --user show --property MainPID --value wye.service; }
    # The session that somebody who logs in has.
    sudo loginctl enable-linger "$USER"
    export XDG_RUNTIME_DIR=/run/user/$UID
    for _ in $(seq 1 10); do
        [[ -S $XDG_RUNTIME_DIR/bus ]] && break
        sleep 1
    done
fi

# As the installer does: a new file in the old one's place.
install_wye() {
    mkdir -p "${wye%/*}"
    cp target/debug/wye "$wye.new"
    mv "$wye.new" "$wye"
}

# Runs `wye $3 ...`, which has to end with the code $1 and to say $2.
says() {
    local want=$1 part=$2 code=0 out
    shift 2
    out=$("$wye" "$@" 2>&1) || code=$?
    printf '$ wye %s\n%s\n\n' "$*" "$out"
    [[ $code == "$want" && $out == *"$part"* ]] && return
    printf 'It ended with %s. Expected were %s and: %s\n' "$code" "$want" "$part"
    cat "$HOME/.wye/wye.log" || true
    exit 1
}

# Waits for the gateway, which starts again by itself. systemd tries it every
# 5 seconds, and launchd every 10.
comes_back() {
    for _ in $(seq 1 30); do
        sleep 1
        curl -sf --max-time 2 -o /dev/null "$url/readyz" && break
    done
    says 0 "runs at $url, for" status
}

install_wye
says 3 "Wye isn't running" status
says 0 "Wye runs at $url now" start
says 0 "runs at $url, for" status
says 0 "Wye runs at $url already" start

echo "The gateway crashes."
old=$(pid)
kill -9 "$old"
comes_back
new=$(pid)
[[ $new != "$old" ]] || { echo "still process $old"; exit 1; }

echo "An update."
sleep 1 # Wye compares the times in seconds.
install_wye
says 0 "The program has changed" status
says 0 "Wye runs at $url now" start
says 0 "Wye runs at $url already" start

echo "A proxy. Its password has what launchd or systemd could take for their own."
export HTTPS_PROXY=$'http://me:%40<$x\'"\\>&@127.0.0.1:9'
says 0 "the proxy that your shell names" status
says 0 "Proxy      http://127.0.0.1:9" start
got=$(ps eww -o command= -p "$(pid)")
[[ $got == *"HTTPS_PROXY=$HTTPS_PROXY"* ]] || { echo "It got another one: $got"; exit 1; }
unset HTTPS_PROXY
says 0 "Wye is stopped" stop

# Writes a config whose key is `$1`.
key_from() {
    printf '[[upstreams]]\nprovider = "anthropic"\nprovider_key = { %s }\n' "$1" >"$HOME/.wye/wye.toml"
}

echo "It crashes, and its key can't be read for a while."
echo sk-none >"$HOME/.wye/smoke.key"
key_from 'file = "smoke.key"'
says 0 "Wye runs at $url now" start
rm "$HOME/.wye/smoke.key"
kill -9 "$(pid)"
sleep 8
echo sk-none >"$HOME/.wye/smoke.key"
comes_back
says 0 "Wye is stopped" stop

echo "A command prints the key, on a Mac from the keychain."
if [[ $(uname) == Darwin ]]; then
    security add-generic-password -a "$USER" -s wye-smoke -w sk-none
    key_from 'command = "security find-generic-password -s wye-smoke -w"'
else
    key_from 'command = "cat smoke.key"'
fi
says 0 "Wye runs at $url now" start
says 0 "Wye is stopped" stop
says 3 "Wye isn't running" status
echo "service smoke test passed"
