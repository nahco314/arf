#!/bin/sh
# Installs arf and cargo-arf.
#
#   curl -fsSL https://github.com/nahco314/arf/releases/latest/download/install.sh | sh
#
# Environment variables:
#   ARF_VERSION        the version to install, such as 0.1.0 (default: the latest)
#   ARF_INSTALL_DIR    where to install (default: $CARGO_HOME/bin if it exists, or ~/.local/bin)
#   ARF_DOWNLOAD_BASE  where to download from, laid out like the releases page of GitHub
set -eu

fail() {
    echo "error: $*" >&2
    exit 1
}

target() {
    os=$(uname -s)
    arch=$(uname -m)
    # A shell under Rosetta 2 reports x86_64 on Apple silicon.
    if [ "$os" = Darwin ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = 1 ]; then
        arch=arm64
    fi
    case $arch in
        arm64 | aarch64) arch=aarch64 ;;
        x86_64 | amd64) arch=x86_64 ;;
        *) os=unknown ;;
    esac
    case $os in
        Darwin) echo "$arch-apple-darwin" ;;
        Linux) echo "$arch-unknown-linux-musl" ;;
        MINGW* | MSYS* | CYGWIN*) fail "on Windows, use install.ps1 in PowerShell" ;;
        *) fail "there is no binary for $(uname -s) $(uname -m); build arf from source with cargo" ;;
    esac
}

download() {
    if command -v curl >/dev/null; then
        curl -fsSL -o "$2" "$1" || fail "could not download $1"
    elif command -v wget >/dev/null; then
        wget -qO "$2" "$1" || fail "could not download $1"
    else
        fail "curl or wget is needed"
    fi
}

sha256() {
    if command -v sha256sum >/dev/null; then
        sha256sum "$1"
    elif command -v shasum >/dev/null; then
        shasum -a 256 "$1"
    else
        fail "sha256sum or shasum is needed"
    fi | cut -d ' ' -f 1
}

main() {
    base=${ARF_DOWNLOAD_BASE:-https://github.com/nahco314/arf/releases}
    version=${ARF_VERSION:-latest}
    case $version in
        latest) url=$base/latest/download ;;
        *) url=$base/download/v${version#v} ;;
    esac
    dir=${ARF_INSTALL_DIR:-}
    if [ -z "$dir" ]; then
        dir=${CARGO_HOME:-$HOME/.cargo}/bin
        [ -d "$dir" ] || dir=$HOME/.local/bin
    fi
    target=$(target)
    archive=arf-$target.tar.gz

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    download "$url/$archive" "$tmp/$archive"
    download "$url/SHA256SUMS" "$tmp/SHA256SUMS"
    expected=$(awk -v name="$archive" '$2 == name { print $1 }' "$tmp/SHA256SUMS")
    [ -n "$expected" ] || fail "SHA256SUMS does not list $archive"
    actual=$(sha256 "$tmp/$archive")
    [ "$actual" = "$expected" ] || fail "the checksum of $archive does not match"
    tar -xzf "$tmp/$archive" -C "$tmp"

    mkdir -p "$dir"
    for bin in arf cargo-arf; do
        # Replaces the file at once, even while the old one is running.
        cp "$tmp/$bin" "$dir/.$bin.new"
        chmod 755 "$dir/.$bin.new"
        mv -f "$dir/.$bin.new" "$dir/$bin"
    done
    echo "Installed $("$dir/arf" --version) to $dir"
    case :$PATH: in
        *":$dir:"*) ;;
        *) echo "$dir is not on your PATH. Add it to use \`arf\` and \`cargo arf\`:
  export PATH=\"$dir:\$PATH\"" ;;
    esac
}

# Runs only when the whole script has arrived.
main
