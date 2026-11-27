#!/bin/sh
# Builds the release binary for Linux x86_64 and packages it with checksums.
# Shared by CI (package job, no publish) and the release workflow.
#
# Usage: scripts/package-linux.sh vMAJOR.MINOR.PATCH OUTPUT_DIR
set -eu

fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

[ "$#" -eq 2 ] || fail 'usage: scripts/package-linux.sh vMAJOR.MINOR.PATCH OUTPUT_DIR'
tag=$1
out=$2
printf '%s\n' "$tag" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || fail "invalid tag: $tag"
[ "$(uname -s)" = Linux ] || fail 'packaging supports Linux only'
[ "$(uname -m)" = x86_64 ] || fail 'packaging supports x86_64 only'

cargo build --locked --release -p sheeps
bin=target/release/sheeps
[ -x "$bin" ] || fail 'release binary was not produced'
"$bin" --help > /dev/null || fail 'smoke test failed: sheeps --help'

archive="sheeps-$tag-x86_64-unknown-linux-gnu.tar.gz"
stage=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-package.XXXXXXXX") || fail 'cannot create staging directory'
trap 'rm -rf -- "$stage"' EXIT
cp "$bin" LICENSE README.md "$stage/"
mkdir -p "$out"
tar -C "$stage" -czf "$out/$archive" sheeps LICENSE README.md
(cd "$out" && sha256sum "$archive" > SHA256SUMS)
printf 'Packaged %s\n' "$out/$archive"
