#!/bin/sh
# Installs the isles command-line tool on macOS and Linux.
#   ISLES_VERSION      release to install, such as 0.1.0 (default: latest)
#   ISLES_INSTALL_DIR  where to put the binary (default: ~/.local/bin)
set -eu

repo="https://github.com/islessh/cli"

fail() {
    echo "isles install: $1" >&2
    exit 1
}

fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        fail "curl or wget is required"
    fi
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        fail "sha256sum or shasum is required"
    fi
}

# Everything runs from main, called on the last line, so that a download cut
# short cannot run half a script.
main() {
    case "$(uname -s)" in
        Linux) os=linux ;;
        Darwin) os=macos ;;
        *) fail "unsupported operating system: $(uname -s)" ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) fail "unsupported architecture: $(uname -m)" ;;
    esac
    asset="isles-$os-$arch"

    if [ -n "${ISLES_VERSION:-}" ]; then
        base="$repo/releases/download/v${ISLES_VERSION#v}"
    else
        base="$repo/releases/latest/download"
    fi
    dir="${ISLES_INSTALL_DIR:-$HOME/.local/bin}"

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT

    fetch "$base/$asset" "$tmp/isles" || fail "could not download $base/$asset"
    fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || fail "could not download $base/SHA256SUMS"

    expected="$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1 }' "$tmp/SHA256SUMS")"
    [ -n "$expected" ] || fail "SHA256SUMS has no entry for $asset"
    actual="$(sha256 "$tmp/isles")"
    [ "$actual" = "$expected" ] || fail "checksum mismatch for $asset: expected $expected, got $actual"

    mkdir -p "$dir"
    chmod 755 "$tmp/isles"
    # Copy next to the destination, then rename: replacing a running binary
    # in place fails on Linux, and the temp directory may be another filesystem.
    cp "$tmp/isles" "$dir/.isles.new"
    mv -f "$dir/.isles.new" "$dir/isles"

    case ":$PATH:" in
        *":$dir:"*) echo "isles installed to $dir/isles" ;;
        *) echo "isles installed to $dir/isles. Add $dir to your PATH, then run: isles login" ;;
    esac
}

main
