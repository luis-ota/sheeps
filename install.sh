#!/bin/sh
set -eu

fail() { printf 'error: %s\n' "$*" >&2; exit 1; }
command -v curl >/dev/null 2>&1 || fail 'curl is required'
command -v jq >/dev/null 2>&1 || fail 'jq is required'
command -v sha256sum >/dev/null 2>&1 || fail 'sha256sum is required'
command -v tar >/dev/null 2>&1 || fail 'tar is required'

[ "$#" -le 1 ] || fail 'usage: install.sh [vMAJOR.MINOR.PATCH]'
requested=${1:-latest}
case "$requested" in
  latest) endpoint=latest ;;
  *)
    printf '%s\n' "$requested" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || fail 'expected a stable version such as v1.2.3'
    endpoint="tags/$requested" ;;
esac

case "$(uname -s):$(uname -m)" in
  Linux:x86_64|Linux:amd64) target=x86_64-unknown-linux-gnu ;;
  *) fail 'unsupported platform; only Linux x86_64 is planned' ;;
esac

tmp=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-install.XXXXXXXX") || fail 'cannot create temporary directory'
staged=
cleanup() { [ -z "$staged" ] || rm -f -- "$staged"; rm -rf -- "$tmp"; }
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

api=https://api.github.com/repos/luis-ota/sheeps/releases
curl --proto '=https' --proto-redir '=https' -fsSL "$api/$endpoint" -o "$tmp/release.json" || fail 'release not found or inaccessible (the repository may be private)'
tag=$(jq -er 'select(.draft == false and .prerelease == false) | .tag_name | strings' "$tmp/release.json") || fail 'not a published stable release'
printf '%s\n' "$tag" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || fail 'invalid release tag'
[ "$requested" = latest ] || [ "$requested" = "$tag" ] || fail 'release tag mismatch'
archive="sheeps-$tag-$target.tar.gz"
base="https://github.com/luis-ota/sheeps/releases/download/$tag"
curl --proto '=https' --proto-redir '=https' -fsSL "$base/$archive" -o "$tmp/$archive" || fail 'archive download failed'
curl --proto '=https' --proto-redir '=https' -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" || fail 'checksum download failed'
hash=$(awk -v name="$archive" '$2 == name { print $1; n++ } END { if (n != 1) exit 1 }' "$tmp/SHA256SUMS") || fail 'missing or duplicate checksum'
printf '%s\n' "$hash" | grep -Eq '^[a-fA-F0-9]{64}$' || fail 'invalid checksum'
(cd "$tmp" && printf '%s  %s\n' "$hash" "$archive" | sha256sum -c -) || fail 'checksum mismatch'

tar -xOzf "$tmp/$archive" sheeps > "$tmp/sheeps" || fail 'cannot extract binary'
[ -s "$tmp/sheeps" ] || fail 'empty binary'
dest=${SHEEPS_INSTALL_DIR:-"$HOME/.local/bin"}
mkdir -p -- "$dest" || fail 'cannot create install directory'
staged=$(mktemp "$dest/.sheeps.XXXXXXXX") || fail 'cannot stage binary'
cat "$tmp/sheeps" > "$staged"
chmod 755 "$staged"
mv -f -- "$staged" "$dest/sheeps"
staged=
printf 'Installed %s to %s/sheeps\n' "$tag" "$dest"
