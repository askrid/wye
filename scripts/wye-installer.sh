#!/bin/sh
# Installs Wye on macOS and Linux:
#
#   curl -LsSf https://github.com/askrid/wye/releases/latest/download/wye-installer.sh | sh
#
# It downloads the archive for this machine, compares it with the checksum in
# the same release, and puts the program in ~/.local/bin, or in $XDG_BIN_HOME
# if that is set. If your shell doesn't look there yet, it adds a line to the
# shell's profile. It leaves nothing else behind.
set -eu

version=0.3.0-rc.1

fail() {
    echo "wye-installer: $1, so nothing was installed" >&2
    exit 1
}

main() {
    case "$(uname -s) $(uname -m)" in
        "Darwin arm64") target=aarch64-apple-darwin ;;
        "Darwin x86_64") target=x86_64-apple-darwin ;;
        "Linux aarch64") target=aarch64-unknown-linux-gnu ;;
        "Linux x86_64") target=x86_64-unknown-linux-gnu ;;
        *) fail "there is no build for $(uname -s) on $(uname -m)" ;;
    esac
    # On an Apple chip, a terminal under Rosetta says x86_64.
    if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
        target=aarch64-apple-darwin
    fi

    dir=${XDG_BIN_HOME:-$HOME/.local/bin}
    mkdir -p "$dir"
    # In the same folder, so that the new program takes the old one's place in
    # one step.
    tmp=$(mktemp -d "$dir/.wye.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    echo "Downloading Wye $version for $target"
    url=https://github.com/askrid/wye/releases/download/v$version/wye-$target.tar.xz
    curl --proto '=https' -LsSf -o "$tmp/archive" "$url"
    curl --proto '=https' -LsSf -o "$tmp/checksum" "$url.sha256"
    actual=$(sha256sum "$tmp/archive" 2>/dev/null || shasum -a 256 "$tmp/archive")
    expected=$(cat "$tmp/checksum")
    [ "${actual%% *}" = "${expected%% *}" ] ||
        fail "the archive doesn't match its checksum"

    # Without -o, root would keep the owner that the files had where they were
    # built.
    tar -xoJf "$tmp/archive" -C "$tmp"
    new=$tmp/wye-$target/wye
    "$new" --version >/dev/null ||
        fail "the program doesn't run here (on Linux it needs glibc 2.34 or newer)"
    mv -f "$new" "$dir/wye"
    echo "Installed $dir/wye"

    other=$(command -v wye || echo "$dir/wye")
    if [ "$other" != "$dir/wye" ]; then
        echo "There is another one, $other. Delete it, or your shell may start that one."
    fi
    case ":$PATH:" in
        *":$dir:"*) ;;
        *) add_to_path ;;
    esac
    echo "\`wye run claude\` starts Claude Code through it. After an update, \`wye start\`"
    echo "restarts the gateway with the new version."
}

add_to_path() {
    line="export PATH=\"$dir:\$PATH\""
    case "$(uname -s) ${SHELL:-}" in
        *"/zsh") profile=${ZDOTDIR:-$HOME}/.zshrc ;;
        "Linux "*"/bash") profile=$HOME/.bashrc ;;
        *"/fish")
            profile=${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish
            line="fish_add_path \"$dir\""
            ;;
        *) profile= ;;
    esac
    if { grep -qsF "$line" "$profile" || printf '\n%s\n' "$line" >>"$profile"; } 2>/dev/null; then
        echo "A line in $profile puts it on your PATH. Open a new terminal to use it."
    else
        echo "Your shell doesn't look there yet. Add $dir to your PATH."
    fi
}

# At the end, so that half a script does nothing.
main
