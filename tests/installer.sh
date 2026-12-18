#!/bin/sh
# Serve a local release through a curl stand-in. Never touch the user's installation.
set -eu

asset=${1:?pass the expected release asset name}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export GCM_INSTALL_DIR="$tmp/bin with spaces"
export FIXTURE="$tmp/release"
mkdir -p "$FIXTURE" "$tmp/tools"
cp target/release/gcm "$FIXTURE/$asset"
(cd "$FIXTURE" && shasum -a 256 "$asset" > SHA256SUMS)
cat > "$tmp/tools/curl" <<'CURL'
#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
    case "$1" in
        https://github.com/sanjay-np/gcm/releases/latest/download/*) file=${1##*/} ;;
        -o) cp "$FIXTURE/$file" "$2"; exit ;;
    esac
    shift
done
exit 1
CURL
chmod +x "$tmp/tools/curl"
export PATH="$tmp/tools:$PATH"

gcm="$GCM_INSTALL_DIR/gcm"
sh install.sh
"$gcm" --version
"$gcm" update
printf 'corrupt' >> "$FIXTURE/$asset"
if "$gcm" update 2>"$tmp/error"; then
    echo 'Accepted corrupt release' >&2
    exit 1
fi
grep -q 'Checksum mismatch' "$tmp/error"
cmp "$gcm" target/release/gcm
"$gcm" uninstall
test ! -e "$gcm"
test ! -e "$GCM_INSTALL_DIR/.gcm-release"
printf 'unrelated' > "$gcm"
if sh install.sh 2>"$tmp/error"; then
    echo 'Replaced unmanaged executable' >&2
    exit 1
fi
grep -q 'existing installation' "$tmp/error"
test "$(cat "$gcm")" = unrelated
