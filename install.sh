#!/bin/sh
# Installs the latest Rustease release for the current user. No sudo needed.
set -eu

url="https://github.com/dontditchmitch/Rustease/releases/latest/download/rustease-linux-x86_64"
dir="$HOME/.local/bin"

fail() {
    echo "rustease install: $1" >&2
    exit 1
}

main() {
    [ "$(uname -s)" = "Linux" ] || fail "this script is for Linux only"
    [ "$(uname -m)" = "x86_64" ] || fail "no download for $(uname -m); build from source with: cargo install --path ."

    mkdir -p "$dir"
    temp=$(mktemp "$dir/rustease.XXXXXX")
    trap 'rm -f "$temp"' EXIT

    echo "Downloading Rustease..."
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$temp" "$url" || fail "the download failed"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$temp" "$url" || fail "the download failed"
    else
        fail "install curl or wget first"
    fi

    chmod 755 "$temp"
    version=$("$temp" --version) || fail "it does not run here (it needs glibc 2.34 or newer); build from source instead"
    mv -f "$temp" "$dir/rustease"
    echo "Installed $version in $dir/rustease"

    case ":$PATH:" in
        *":$dir:"*) echo "Start it with: rustease" ;;
        *)
            echo "$dir is not on your PATH. To fix that, run this and open a new terminal:"
            echo "    echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.profile"
            echo "Until then, start it with: $dir/rustease"
            ;;
    esac
    command -v curl >/dev/null 2>&1 || echo "Note: install curl so Rustease can update itself."
}

# Everything is inside main so a half-downloaded script does nothing.
main
