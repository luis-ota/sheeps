#!/bin/sh
# Offline tests for install.sh. A curl shim serves fixture files, so no test
# touches the network. A tar shim logs every call, which proves that nothing is
# extracted before the checksum has been verified.
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-install-test.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT

real_tar=$(command -v tar)
bin=$work/bin
mkdir -p "$bin" "$work/home"
export HOME="$work/home" REAL_TAR="$real_tar" TAR_LOG="$work/tar.log"
: > "$TAR_LOG"

fail() { printf 'not ok - %s\n' "$*" >&2; exit 1; }
pass() { printf 'ok - %s\n' "$1"; }

cat > "$bin/uname" <<'EOF'
#!/bin/sh
case "$1" in
  -s) echo "${TEST_OS:-Linux}" ;;
  -m) echo "${TEST_ARCH:-x86_64}" ;;
esac
EOF

cat > "$bin/tar" <<'EOF'
#!/bin/sh
printf '%s\n' "$*" >> "$TAR_LOG"
exec "$REAL_TAR" "$@"
EOF

# curl shim: enforces the HTTPS flags, rejects unknown URLs, and serves the
# fixture named after the URL path (404 when the fixture is absent).
cat > "$bin/curl" <<'EOF'
#!/bin/sh
set -eu
proto= redir= out= url=
while [ "$#" -gt 0 ]; do
  case "$1" in
    --proto) proto=$2; shift 2 ;;
    --proto-redir) redir=$2; shift 2 ;;
    --max-time|--retry|--retry-delay) shift 2 ;;
    --tlsv1.2|-fsSL) shift ;;
    -o) out=$2; shift 2 ;;
    https://*) url=$1; shift ;;
    *) echo "curl shim: unexpected argument $1" >&2; exit 98 ;;
  esac
done
[ "$proto" = '=https' ] || { echo 'curl shim: --proto =https missing' >&2; exit 97; }
[ "$redir" = '=https' ] || { echo 'curl shim: --proto-redir =https missing' >&2; exit 97; }
case "$url" in
  https://api.github.com/repos/luis-ota/sheeps/releases/*)
    key=api_$(printf '%s' "${url#https://api.github.com/repos/luis-ota/sheeps/releases/}" | tr / _) ;;
  https://github.com/luis-ota/sheeps/releases/download/*)
    key=dl_${url##*/} ;;
  *) echo "curl shim: unexpected URL $url" >&2; exit 96 ;;
esac
[ -f "$FIXTURES/$key" ] || exit 22
cp "$FIXTURES/$key" "$out"
EOF
chmod +x "$bin/uname" "$bin/tar" "$bin/curl"

PATH=$bin:$PATH
export PATH

# release TAG DRAFT PRERELEASE: release metadata as the GitHub API returns it.
release() {
  printf '{"tag_name":"%s","draft":%s,"prerelease":%s,"name":"fixture"}\n' "$1" "$2" "$3"
}

# new_case NAME: a directory with a valid stable v1.2.3 release.
new_case() {
  CASE=$work/$1
  ARCHIVE=sheeps-v1.2.3-x86_64-unknown-linux-gnu.tar.gz
  mkdir -p "$CASE/src"
  printf 'fixture executable\n' > "$CASE/src/sheeps"
  "$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps
  hash=$(sha256sum "$CASE/dl_$ARCHIVE" | cut -d' ' -f1)
  printf '%s  %s\n' "$hash" "$ARCHIVE" > "$CASE/dl_SHA256SUMS"
  release v1.2.3 false false > "$CASE/api_latest"
  cp "$CASE/api_latest" "$CASE/api_tags_v1.2.3"
  : > "$TAR_LOG"
}

# run_install [args]: runs the installer against the current CASE.
run_install() {
  FIXTURES="$CASE" SHEEPS_INSTALL_DIR="$CASE/dest" sh "$root/install.sh" "$@"
}

# expect_ok NAME CMD...: must succeed.
expect_ok() {
  name=$1; shift
  if ! "$@" > "$work/out" 2> "$work/err"; then
    cat "$work/err" >&2
    fail "$name"
  fi
  pass "$name"
}

# expect_fail NAME MESSAGE CMD...: must fail with MESSAGE on stderr.
expect_fail() {
  name=$1; message=$2; shift 2
  if "$@" > "$work/out" 2> "$work/err"; then
    fail "$name: accepted"
  fi
  grep -Fq -- "$message" "$work/err" || { cat "$work/err" >&2; fail "$name: wrong error, wanted: $message"; }
  pass "$name"
}

# Each helper below rebuilds the fixture so a case cannot leak into the next.

case_latest() { new_case latest; run_install; }
case_explicit() { new_case explicit; run_install v1.2.3; }
case_reinstall() { new_case reinstall; run_install && run_install; }

case_prerelease() {
  new_case prerelease
  release v1.2.3 false true > "$CASE/api_latest"
  run_install
}
case_draft() {
  new_case draft
  release v1.2.3 true false > "$CASE/api_latest"
  run_install
}
case_no_release() {
  new_case norelease
  rm -f "$CASE/api_latest"
  run_install
}
case_tag_mismatch() {
  new_case mismatch
  release v1.2.4 false false > "$CASE/api_tags_v1.2.3"
  run_install v1.2.3
}
case_tag_newline() {
  new_case tagnewline
  printf '{"tag_name":"v1.2.3\\nx","draft":false,"prerelease":false}\n' > "$CASE/api_latest"
  run_install
}
case_arg_newline() {
  new_case argnewline
  run_install "$(printf 'v1.2.3\nx')"
}
case_bad_arg() {
  new_case badarg
  run_install '../bad'
}
case_arch() {
  new_case arch
  env TEST_ARCH=aarch64 FIXTURES="$CASE" SHEEPS_INSTALL_DIR="$CASE/dest" sh "$root/install.sh"
}
case_no_checksum_line() {
  new_case nosum
  : > "$CASE/dl_SHA256SUMS"
  run_install
}
case_wrong_name() {
  new_case wrongname
  hash=$(cut -d' ' -f1 "$CASE/dl_SHA256SUMS")
  printf '%s  other.tar.gz\n' "$hash" > "$CASE/dl_SHA256SUMS"
  run_install
}
case_duplicate_checksum() {
  new_case dupsum
  cat "$CASE/dl_SHA256SUMS" "$CASE/dl_SHA256SUMS" > "$CASE/sums.tmp"
  mv "$CASE/sums.tmp" "$CASE/dl_SHA256SUMS"
  run_install
}
case_corrupt_archive() {
  new_case corrupt
  printf 'tampered' >> "$CASE/dl_$ARCHIVE"
  run_install
}
case_archive_without_sheeps() {
  new_case nosheeps
  printf 'other\n' > "$CASE/src/other"
  "$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" other
  hash=$(sha256sum "$CASE/dl_$ARCHIVE" | cut -d' ' -f1)
  printf '%s  %s\n' "$hash" "$ARCHIVE" > "$CASE/dl_SHA256SUMS"
  run_install
}
case_dest_is_dir() {
  new_case destdir
  mkdir -p "$CASE/dest/sheeps"
  run_install
}
case_no_home() {
  new_case nohome
  env -u HOME -u SHEEPS_INSTALL_DIR FIXTURES="$CASE" sh "$root/install.sh"
}

# Happy paths: install, explicit tag, idempotent reinstall.
expect_ok 'installs the latest stable release' case_latest
cmp -s "$CASE/src/sheeps" "$CASE/dest/sheeps" || fail 'installed binary differs from archive content'
[ -x "$CASE/dest/sheeps" ] || fail 'installed binary is not executable'
pass 'installed binary matches the archive and is executable'
expect_ok 'installs an explicit tag' case_explicit
expect_ok 'reinstall over an existing binary is idempotent' case_reinstall

# Refusals, each with a specific message.
expect_fail 'refuses a prerelease' 'draft or prerelease' case_prerelease
expect_fail 'refuses a draft' 'draft or prerelease' case_draft
expect_fail 'reports a missing release' 'no published release found' case_no_release
expect_fail 'refuses a tag that differs from the request' 'release tag mismatch' case_tag_mismatch
expect_fail 'refuses a metadata tag with a line break' 'invalid release tag' case_tag_newline
expect_fail 'refuses a requested version with a line break' 'expected a stable version' case_arg_newline
expect_fail 'refuses a path-like version' 'expected a stable version' case_bad_arg
expect_fail 'refuses an unsupported architecture' 'unsupported platform' case_arch
expect_fail 'refuses a missing checksum entry' 'no checksum for' case_no_checksum_line
expect_fail 'refuses a checksum for another file name' 'no checksum for' case_wrong_name
expect_fail 'refuses duplicate checksum entries' 'duplicate checksum entries' case_duplicate_checksum
expect_fail 'refuses a corrupt archive' 'checksum mismatch' case_corrupt_archive
expect_fail 'refuses an archive without sheeps' 'archive does not contain sheeps' case_archive_without_sheeps
expect_fail 'refuses a destination that is a directory' 'is a directory' case_dest_is_dir
expect_fail 'refuses to run without HOME or SHEEPS_INSTALL_DIR' 'HOME is not set' case_no_home

# Nothing is extracted before the checksum passes: a corrupt archive must never
# reach tar, and a failed install must leave an existing binary untouched.
# These build their own fixture inline so CASE is not replaced mid-test.
new_case nothing_before_checksum
printf 'tampered' >> "$CASE/dl_$ARCHIVE"
expect_fail 'corrupt archive fails the checksum' 'checksum mismatch' run_install
[ ! -s "$TAR_LOG" ] || { cat "$TAR_LOG" >&2; fail 'tar ran before the checksum passed'; }
pass 'no tar call happens before the checksum passes'

new_case keeps_old
mkdir -p "$CASE/dest"
printf 'previous version\n' > "$CASE/dest/sheeps"
printf 'tampered' >> "$CASE/dl_$ARCHIVE"
expect_fail 'failed install keeps the previous binary' 'checksum mismatch' run_install
[ "$(cat "$CASE/dest/sheeps")" = 'previous version' ] || fail 'previous binary was modified'
pass 'previous binary is untouched after a failed install'

echo 'Installer fixture tests passed.'
