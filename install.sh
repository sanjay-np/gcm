#!/bin/sh
# Keep the installation in a function so a partial curl response cannot run it.
set -eu

fail() {
    printf 'gcm: %s\n' "$*" >&2
    exit 1
}

install_gcm() {
    case "$(uname -s)" in
        Darwin) os=macos ;;
        Linux) os=linux ;;
        *) fail "Only macOS and Linux are supported by this installer." ;;
    esac
    case "$(uname -m)" in
        arm64|aarch64) arch=arm64 ;;
        x86_64|amd64) arch=x86_64 ;;
        *) fail "Unsupported processor. Expected x86_64 or ARM64." ;;
    esac

    dir=${GCM_INSTALL_DIR:-"$HOME/.local/bin"}
    case "$dir" in
        /*) ;;
        *) fail "GCM_INSTALL_DIR must be an absolute path." ;;
    esac
    mkdir -p "$dir"
    marker="$dir/.gcm-release"
    if [ -L "$dir/gcm" ] || [ -L "$marker" ] || [ -d "$dir/gcm" ] || [ -d "$marker" ]; then
        fail "Refusing to replace a symlink or directory in $dir."
    fi
    if [ -e "$dir/gcm" ] || [ -e "$marker" ]; then
        [ -f "$marker" ] && [ "$(cat "$marker")" = "sanjay-np/gcm" ] ||
            fail "An existing installation is in $dir. Choose another GCM_INSTALL_DIR."
    fi

    asset="gcm-$os-$arch"
    base='https://github.com/sanjay-np/gcm/releases/latest/download'
    tmp=$(mktemp -d "$dir/.gcm-tmp.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    printf 'Downloading %s...\n' "$asset" >&2
    for file in SHA256SUMS "$asset"; do
        curl -qfsSL --proto '=https' --retry 3 "$base/$file" -o "$tmp/$file"
    done

    expected=$(awk -v file="$asset" '$2 == file {print $1}' "$tmp/SHA256SUMS")
    [ "${#expected}" -eq 64 ] || fail "Missing or invalid checksum for $asset."
    if command -v sha256sum >/dev/null 2>&1; then
        hash=$(sha256sum < "$tmp/$asset")
    elif command -v shasum >/dev/null 2>&1; then
        hash=$(shasum -a 256 < "$tmp/$asset")
    else
        fail "Install sha256sum or shasum to verify the download."
    fi
    [ "${hash%% *}" = "$expected" ] || fail "Checksum mismatch for $asset."

    chmod 755 "$tmp/$asset"
    "$tmp/$asset" --version
    printf '%s\n' 'sanjay-np/gcm' > "$tmp/marker"
    mv -f "$tmp/marker" "$marker"
    mv -f "$tmp/$asset" "$dir/gcm"
    printf 'Installed %s/gcm\n' "$dir"
    case ":$PATH:" in
        *":$dir:"*) ;;
        *) printf 'Add %s to PATH to use gcm in your shell.\n' "$dir" ;;
    esac
}

install_gcm
