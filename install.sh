#!/bin/sh
# Installs the sheeps binary from a published GitHub release (Linux x86_64).
#
# Usage: install.sh [vMAJOR.MINOR.PATCH]
#   (no argument)  latest published stable release
#   vX.Y.Z         that exact published stable release
# Environment:
#   SHEEPS_INSTALL_DIR  destination directory (default: $HOME/.local/bin)
#
# Requires curl, jq, tar and sha256sum. Nothing is extracted or installed
# until the archive matches its entry in the release's SHA256SUMS.
set -eu

repo=luis-ota/sheeps
api=https://api.github.com/repos/$repo/releases
downloads=https://github.com/$repo/releases/download

fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

# Accepts only a single-line vMAJOR.MINOR.PATCH.
valid_tag() {
  nl='
'
  case $1 in *"$nl"*) return 1 ;; esac
  printf '%s' "$1" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
}

for cmd in curl jq tar sha256sum; do
  command -v "$cmd" > /dev/null 2>&1 || fail "$cmd is required"
done

[ "$#" -le 1 ] || fail 'usage: install.sh [vMAJOR.MINOR.PATCH]'
requested=${1:-latest}
if [ "$requested" = latest ]; then
  endpoint=latest
else
  valid_tag "$requested" || fail 'expected a stable version such as v1.2.3'
  endpoint=tags/$requested
fi

os=$(uname -s)
arch=$(uname -m)
if [ "$os" != Linux ] || { [ "$arch" != x86_64 ] && [ "$arch" != amd64 ]; }; then
  fail "unsupported platform: $os $arch (published binaries: Linux x86_64)"
fi

if [ -n "${SHEEPS_INSTALL_DIR:-}" ]; then
  dest=$SHEEPS_INSTALL_DIR
else
  [ -n "${HOME:-}" ] || fail 'HOME is not set; set SHEEPS_INSTALL_DIR to choose a destination'
  dest=$HOME/.local/bin
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-install.XXXXXXXX") || fail 'cannot create temporary directory'
staged=
cleanup() {
  [ -z "$staged" ] || rm -f -- "$staged"
  rm -rf -- "$tmp"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

# get URL DESTINATION: HTTPS only, bounded time, modest retries.
get() {
  curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL \
    --max-time 120 --retry 2 --retry-delay 2 -o "$2" "$1"
}

meta=$tmp/release.json
get "$api/$endpoint" "$meta" || fail "no published release found for $requested (or the network failed; the repository may be private)"
jq -e '.draft == false and .prerelease == false' "$meta" > /dev/null \
  || fail 'release metadata is not a published stable release (draft or prerelease)'
tag=$(jq -er '.tag_name | strings' "$meta") || fail 'release metadata has no tag_name'
valid_tag "$tag" || fail 'invalid release tag'
if [ "$requested" != latest ] && [ "$requested" != "$tag" ]; then
  fail "release tag mismatch: asked for $requested, got $tag"
fi

archive=sheeps-$tag-x86_64-unknown-linux-gnu.tar.gz
get "$downloads/$tag/$archive" "$tmp/$archive" || fail 'archive download failed'
get "$downloads/$tag/SHA256SUMS" "$tmp/SHA256SUMS" || fail 'checksum file download failed'

# Find the single SHA256SUMS entry for this exact file name (text or binary mode).
hashes=$(awk -v name="$archive" '{ f = $2; if (substr(f, 1, 1) == "*") f = substr(f, 2) } f == name { print $1 }' "$tmp/SHA256SUMS") \
  || fail 'cannot read SHA256SUMS'
count=$(printf '%s' "$hashes" | awk 'NF { n++ } END { print n + 0 }')
case $count in
  0) fail "no checksum for $archive in SHA256SUMS" ;;
  1) ;;
  *) fail "duplicate checksum entries for $archive" ;;
esac
printf '%s' "$hashes" | grep -Eq '^[0-9a-fA-F]{64}$' || fail 'invalid checksum entry'
printf '%s  %s\n' "$hashes" "$archive" > "$tmp/archive.sha256"
(cd "$tmp" && sha256sum -c archive.sha256 > /dev/null) \
  || fail 'checksum mismatch: the archive is corrupt or does not belong to this release'

# Only now is the archive opened. It must contain exactly one regular 'sheeps'.
tar -tzf "$tmp/$archive" | grep -Fxq sheeps || fail 'archive does not contain sheeps'
mkdir "$tmp/extract"
tar -xzf "$tmp/$archive" -C "$tmp/extract" sheeps || fail 'cannot extract sheeps from archive'
bin=$tmp/extract/sheeps
if [ -L "$bin" ] || [ ! -f "$bin" ] || [ ! -s "$bin" ]; then
  fail 'archive entry sheeps is not a regular non-empty file'
fi

mkdir -p -- "$dest" || fail "cannot create $dest"
target=$dest/sheeps
[ ! -d "$target" ] || fail "$target is a directory; remove it or set SHEEPS_INSTALL_DIR to another directory"

# Atomic replace: stage next to the target, then rename over it.
staged=$(mktemp "$dest/.sheeps.XXXXXXXX") || fail "cannot stage the binary in $dest"
cat "$bin" > "$staged"
chmod 755 "$staged"
mv -f -- "$staged" "$target"
staged=

printf 'Installed %s to %s\n' "$tag" "$target"
case ":$PATH:" in
  *":$dest:"*) ;;
  *) printf 'note: %s is not on PATH\n' "$dest" >&2 ;;
esac
