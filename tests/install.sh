#!/bin/sh
# Offline tests for install.sh. A curl shim serves fixture files, so no test
# touches the network. A tar shim logs every call, which proves that nothing is
# extracted before the checksum has been verified.
#
# Dependencies:
#   - sh and dash (the suite runs under both: `sh` and `dash tests/install.sh`)
#   - GNU coreutils >= 8.31: `env --default-signal`, which resets the signals
#     the test runner may ignore, and `sleep 0.12` (also in the animation)
#   - util-linux: script(1) for the pseudo-terminal runs, and a UTF-8 locale
#     (C.UTF-8) for wc -m
#   - procps ps, awk, GNU sed (\x1b escapes), sha256sum, tar, jq, curl (shim)
#   - date with %s, used by the installer's speed measurement
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-install-test.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT

real_tar=$(command -v tar)
real_sleep=$(command -v sleep)
bin=$work/bin
mkdir -p "$bin" "$work/home"
export HOME="$work/home" REAL_TAR="$real_tar" TAR_LOG="$work/tar.log"
: > "$TAR_LOG"

# A copy of the installer under a unique path, so the leftover-process check
# matches only the processes of this test run.
inst=$work/inst
mkdir -p "$inst"
cp "$root/install.sh" "$inst/install.sh"

# Wrapper: records the installer's pid and its session id, then replaces itself
# with the installer. script(1) gives each run its own session, and every
# process the run starts (the animation subshell and its sleep, the download)
# stays in that session, so the session id finds leftovers exactly. The single
# quotes are deliberate: $$, $1 and $2 must expand inside the wrapper.
wrap=$work/wrap.sh
# shellcheck disable=SC2016
printf '%s\n' '#!/bin/sh' 'c=${COLUMNS:-}' 'echo $$ > "$1"' 'ps -o sid= -p $$ | tr -d " " > "$2"' 'shift 2' 'if [ -n "$c" ]; then COLUMNS=$c; export COLUMNS; fi' 'exec sh "$@"' > "$wrap"

# A sleep that refuses fractional seconds, to exercise the whole-second fallback.
mkdir -p "$work/sleepint"
# shellcheck disable=SC2016
printf '%s\n' '#!/bin/sh' 'case $1 in *.*) exit 1 ;; esac' "exec $real_sleep \"\$@\"" > "$work/sleepint/sleep"
chmod +x "$work/sleepint/sleep"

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
# TEST_SLOW=N: the archive arrives in two parts, N seconds apart.
# TEST_HANG=1: the archive download blocks until it is killed; its pid is
# written to $FIXTURES/curl.pid.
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
case $key in
  dl_sheeps-*)
    if [ -n "${TEST_HANG:-}" ]; then
      echo $$ > "$FIXTURES/curl.pid"
      : > "$FIXTURES/started"
      exec sleep 60
    fi
    if [ -n "${TEST_SLOW:-}" ]; then
      size=$(wc -c < "$FIXTURES/$key" | tr -d ' ')
      head -c $((size / 2)) "$FIXTURES/$key" > "$out"
      : > "$FIXTURES/started"
      sleep "$TEST_SLOW"
    fi
    ;;
esac
cp "$FIXTURES/$key" "$out"
EOF
chmod +x "$bin/uname" "$bin/tar" "$bin/curl"

PATH=$bin:$PATH
export PATH

esc=$(printf '\033')

# release TAG DRAFT PRERELEASE: release metadata as the GitHub API returns it.
release() {
  printf '{"tag_name":"%s","draft":%s,"prerelease":%s,"name":"fixture"}\n' "$1" "$2" "$3"
}

# release_sized TAG DRAFT PRERELEASE FILE: the same, with the archive's size in
# assets, as the real API reports it.
release_sized() {
  size=$(wc -c < "$4" | tr -d ' ')
  printf '{"tag_name":"%s","draft":%s,"prerelease":%s,"name":"fixture","assets":[{"name":"%s","size":%s}]}\n' \
    "$1" "$2" "$3" "$ARCHIVE" "$size"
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
  release_sized v1.2.3 false false "$CASE/dl_$ARCHIVE" > "$CASE/api_latest"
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

# tty_install OUT [NAME=VALUE ...] -- [ARGS...]: runs the installer copy on a
# pseudo-terminal against the current CASE. The environment is cleared first,
# so NO_COLOR, CI and the others come only from the arguments given here. Any
# signal the test runner ignores is reset first (env --default-signal), because
# an ignored INT cannot be trapped. TTY_PATH, when set, replaces PATH. Sets
# $session to the session id of the run, for leftovers. Returns the status.
tty_install() {
  out=$1; shift
  extra=''
  while [ "$#" -gt 0 ] && [ "$1" != -- ]; do extra="$extra $1"; shift; done
  [ "$#" -eq 0 ] || shift
  cmd="env --default-signal=INT,HUP,TERM -i PATH=${TTY_PATH:-$PATH} HOME=$HOME TERM=xterm-256color LANG=C.UTF-8 REAL_TAR=$REAL_TAR TAR_LOG=$TAR_LOG FIXTURES=$CASE SHEEPS_INSTALL_DIR=$CASE/dest$extra sh $wrap $CASE/pid $CASE/sid $inst/install.sh $*"
  rc=0
  script -qfec "$cmd" /dev/null > "$out" 2>&1 || rc=$?
  session=$(cat "$CASE/sid" 2>/dev/null) || session=''
  return "$rc"
}

# has_text FILE TEXT: FILE contains TEXT.
has_text() { grep -Fq -- "$2" "$1"; }

# has_escape FILE: FILE contains at least one escape byte.
has_escape() { grep -Fq -- "$esc" "$1"; }

# cursor_hidden FILE: the cursor was hidden at some point.
cursor_hidden() { has_text "$1" "${esc}[?25l"; }

# cursor_restored FILE: the last cursor-hide is followed by a cursor-show.
cursor_restored() {
  awk 'index($0, "\033[?25l") { l = NR } index($0, "\033[?25h") { h = NR } END { exit !(h > 0 && h >= l) }' "$1"
}

# result_after_animation FILE TEXT: every animation line comes before the first
# line with TEXT, and the area was cleared on that line or before it.
result_after_animation() {
  awk -v t="$2" '
    index($0, "\033[2K") { f = NR }
    index($0, "\033[J") { c = NR }
    index($0, t) && !x { x = NR }
    END { exit !(x > 0 && (f == 0 || f < x) && c > 0 && c <= x) }' "$1"
}

# no_frame_after_restore FILE: no animation line is drawn after the last cursor-show.
no_frame_after_restore() {
  awk 'index($0, "\033[?25h") { h = NR } index($0, "\033[2K") { f = NR } END { exit !(f == 0 || f < h) }' "$1"
}

# leftovers: every process still in the session of the last run. Once the
# installer has exited, nothing in that session should remain: not the
# animation subshell, not its sleep, not the download stub. Matching by session
# (not by command name) means another user's `sleep 1` never counts.
leftovers() {
  [ -n "$session" ] || { echo 'leftovers: no session recorded' >&2; return 0; }
  ps -eo sid=,pid=,args= | awk -v s="$session" '$1 == s { print }'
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
case_os() {
  new_case os
  env TEST_OS=Darwin FIXTURES="$CASE" SHEEPS_INSTALL_DIR="$CASE/dest" sh "$root/install.sh"
}
case_arch() {
  new_case arch
  env TEST_ARCH=aarch64 FIXTURES="$CASE" SHEEPS_INSTALL_DIR="$CASE/dest" sh "$root/install.sh"
}
case_archive_download_fail() {
  new_case archivefail
  rm -f "$CASE/dl_$ARCHIVE"
  run_install
}
case_checksum_download_fail() {
  new_case sumfail
  rm -f "$CASE/dl_SHA256SUMS"
  run_install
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
case_plain() { new_case plain; run_install; }
case_no_animation_flag() { new_case noanimflag; run_install --no-animation; }
case_quiet_flag() { new_case quietflag; run_install --quiet; }
case_bad_flag() { new_case badflag; run_install --bogus; }

# Happy paths: install, explicit tag, idempotent reinstall.
case_packaged_bundle() {
  new_case packaged
  printf 'Apache-2.0\n' > "$CASE/src/LICENSE"
  printf '# sheeps\n' > "$CASE/src/README.md"
  "$REAL_TAR" --sort=name --mtime='@0' --owner=0 --group=0 --numeric-owner \
    -C "$CASE/src" -cf "$CASE/package.tar" sheeps LICENSE README.md
  gzip -n -c "$CASE/package.tar" > "$CASE/dl_$ARCHIVE"
  hash=$(sha256sum "$CASE/dl_$ARCHIVE" | cut -d' ' -f1)
  printf '%s  %s\n' "$hash" "$ARCHIVE" > "$CASE/dl_SHA256SUMS"
  release_sized v1.2.3 false false "$CASE/dl_$ARCHIVE" > "$CASE/api_latest"
  run_install
}
case_duplicate_member() {
  new_case dupmember
  "$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps sheeps
  hash=$(sha256sum "$CASE/dl_$ARCHIVE" | cut -d' ' -f1)
  printf '%s  %s\n' "$hash" "$ARCHIVE" > "$CASE/dl_SHA256SUMS"
  release_sized v1.2.3 false false "$CASE/dl_$ARCHIVE" > "$CASE/api_latest"
  run_install
}
expect_ok 'installs the latest stable release' case_latest
cmp -s "$CASE/src/sheeps" "$CASE/dest/sheeps" || fail 'installed binary differs from archive content'
[ -x "$CASE/dest/sheeps" ] || fail 'installed binary is not executable'
pass 'installed binary matches the archive and is executable'
expect_ok 'installs from a package-linux.sh style archive (sheeps, LICENSE, README.md)' case_packaged_bundle
cmp -s "$CASE/src/sheeps" "$CASE/dest/sheeps" || fail 'installed binary differs from packaged archive content'
if [ -e "$CASE/dest/LICENSE" ] || [ -e "$CASE/dest/README.md" ]; then
  fail 'extra archive members were installed into destination'
fi
pass 'packaged archive installs only sheeps'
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
expect_fail 'refuses an unsupported OS' 'unsupported platform' case_os
expect_fail 'refuses an unsupported architecture' 'unsupported platform' case_arch
expect_fail 'fails when archive download fails after metadata succeeds' 'archive download failed' case_archive_download_fail
expect_fail 'fails when SHA256SUMS download fails after metadata succeeds' 'checksum file download failed' case_checksum_download_fail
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

# ---- hostile archives -------------------------------------------------------
# Each archive below is hostile in one way, and each one carries a checksum that
# matches it: a compromised publisher would publish exactly these bytes, so the
# checksum alone must not be the only guard. The installer gets a dedicated
# TMPDIR, $CASE/install-tmp, and must refuse without writing anything outside
# its own temporary directory: the canary is unchanged, $CASE/escaped (the
# target of every escape below) is never created, and install-tmp is empty
# when the run ends (its temporary directory has been removed).

# seal_hostile: the checksum and release metadata for the archive just built.
seal_hostile() {
  hash=$(sha256sum "$CASE/dl_$ARCHIVE" | cut -d' ' -f1)
  printf '%s  %s\n' "$hash" "$ARCHIVE" > "$CASE/dl_SHA256SUMS"
  release_sized v1.2.3 false false "$CASE/dl_$ARCHIVE" > "$CASE/api_latest"
}

# hostile_run NAME MESSAGE: the install must fail with MESSAGE and leave nothing
# behind outside its temporary directory.
hostile_run() {
  name=$1; message=$2
  mkdir -p "$CASE/install-tmp"
  printf 'canary\n' > "$CASE/canary"
  expect_fail "$name" "$message" env TMPDIR="$CASE/install-tmp" FIXTURES="$CASE" SHEEPS_INSTALL_DIR="$CASE/dest" sh "$root/install.sh"
  [ ! -e "$CASE/dest/sheeps" ] || fail "$name: a binary was installed"
  [ ! -e "$CASE/escaped" ] || fail "$name: a file was written outside the temporary directory"
  [ "$(cat "$CASE/canary")" = canary ] || fail "$name: the canary file changed"
  [ -z "$(ls -A "$CASE/install-tmp")" ] || { ls -A "$CASE/install-tmp" >&2; fail "$name: left files in its temporary directory"; }
}

# A symlink member named sheeps to an existing regular file (the canary). Only
# the -L check refuses it: -f and -s would both accept the target.
new_case hostile_symlink_existing
rm -f "$CASE/src/sheeps"
ln -s "$CASE/canary" "$CASE/src/sheeps"
"$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps
seal_hostile
hostile_run 'refuses a sheeps symlink to an existing file' 'not a regular non-empty file'

# A symlink member named sheeps, absolute target.
new_case hostile_symlink_abs
rm -f "$CASE/src/sheeps"
ln -s "$CASE/escaped" "$CASE/src/sheeps"
"$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps
seal_hostile
hostile_run 'refuses a sheeps symlink with an absolute target' 'not a regular non-empty file'

# A symlink member named sheeps, relative target that climbs out of the extraction.
new_case hostile_symlink_rel
rm -f "$CASE/src/sheeps"
ln -s ../../../escaped "$CASE/src/sheeps"
"$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps
seal_hostile
hostile_run 'refuses a sheeps symlink climbing out with ../' 'not a regular non-empty file'

# A hardlink member named sheeps to a member that the install does not extract.
# The extra member is refused before extraction.
new_case hostile_hardlink
rm -f "$CASE/src/sheeps"
printf 'payload\n' > "$CASE/src/payload"
ln "$CASE/src/payload" "$CASE/src/sheeps"
"$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" payload sheeps
seal_hostile
hostile_run 'refuses a sheeps hardlink with an extra member' 'archive has unexpected members'

# A valid sheeps member next to a ../ member. Only sheeps would be extracted,
# but the archive is not the one the release publishes, so it is refused.
new_case hostile_mixed_dotdot
printf 'payload\n' > "$CASE/src/payload"
"$REAL_TAR" -P --transform='s,^payload$,../../../escaped,' -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps payload
"$REAL_TAR" -tzf "$CASE/dl_$ARCHIVE" | grep -Fxq '../../../escaped' || fail 'fixture lost its ../ member name'
seal_hostile
hostile_run 'refuses a valid sheeps archive with an extra ../ member' 'archive has unexpected members'
expect_fail 'refuses an archive with duplicate members' 'archive has duplicate members' case_duplicate_member

# No sheeps member; the only member has a ../ name that would escape the
# extraction directory. The installer must not extract it.
new_case hostile_dotdot
rm -f "$CASE/src/sheeps"
printf 'payload\n' > "$CASE/src/payload"
"$REAL_TAR" -P --transform='s,^payload$,../../../escaped,' -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" payload
"$REAL_TAR" -tzf "$CASE/dl_$ARCHIVE" | grep -Fxq '../../../escaped' || fail 'fixture lost its ../ member name'
seal_hostile
hostile_run 'refuses an archive whose only member climbs out with ../' 'archive does not contain sheeps'

# No sheeps member; the only member has an absolute path.
new_case hostile_absolute
rm -f "$CASE/src/sheeps"
printf 'payload\n' > "$CASE/src/payload"
"$REAL_TAR" -P --transform="s,^payload\$,$CASE/escaped," -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" payload
"$REAL_TAR" -tzf "$CASE/dl_$ARCHIVE" | grep -Fxq "$CASE/escaped" || fail 'fixture lost its absolute member name'
seal_hostile
hostile_run 'refuses an archive whose only member has an absolute path' 'archive does not contain sheeps'

# ---- output modes -----------------------------------------------------------

expect_fail 'refuses an unknown flag' 'usage: install.sh' case_bad_flag

expect_ok 'plain output (pipes, redirects) has no escape codes' case_plain
has_escape "$work/err" && fail 'plain stderr has escape codes'
has_escape "$work/out" && fail 'plain stdout has escape codes'
has_text "$work/err" 'downloading archive' || fail 'plain output lacks step lines'
pass 'plain output shows step lines without escape codes'

expect_ok '--no-animation is accepted and prints no escape codes' case_no_animation_flag
has_escape "$work/err" && fail '--no-animation stderr has escape codes'
pass '--no-animation prints plain output'

expect_ok '--quiet is accepted and prints only the result' case_quiet_flag
has_text "$work/err" 'downloading' && fail '--quiet printed step lines'
has_text "$work/out" 'installed v1.2.3' || fail '--quiet hid the result'
pass '--quiet prints only the result'

# ---- terminal: animation on, and off in every case that must be off ---------

new_case tty_on
tty_install "$work/tty_on.out" --
has_text "$work/tty_on.out" 'installed' || fail 'interactive install did not finish'
cmp -s "$CASE/src/sheeps" "$CASE/dest/sheeps" || fail 'interactive install produced a different binary'
cursor_hidden "$work/tty_on.out" || fail 'interactive run never drew the animation'
cursor_restored "$work/tty_on.out" || fail 'cursor not restored on success'
result_after_animation "$work/tty_on.out" 'installed' || fail 'result printed before the animation cleared'
no_frame_after_restore "$work/tty_on.out" || fail 'animation drew after the cursor was restored'
has_text "$work/tty_on.out" 'fetching release metadata' || fail 'animation shows no phase text'
[ -z "$(leftovers)" ] || { leftovers >&2; fail 'animation left a process behind'; }
pass 'interactive install animates, clears its area and restores the cursor'

for off in 'NO_COLOR=1' 'CI=1' 'SHEEPS_NO_ANIMATION=1' 'TERM=dumb' 'COLUMNS=40' 'COLUMNS=69' 'NO_COLOR='; do
  new_case "tty_off_$(printf '%s' "$off" | tr -c 'A-Za-z0-9' _)"
  tty_install "$work/off.out" "$off" --
  if cursor_hidden "$work/off.out"; then
    fail "animation not disabled by $off"
  fi
  has_text "$work/off.out" 'installed' || fail "install failed with $off"
  pass "animation is off with $off"
done

new_case tty_flag
tty_install "$work/flag.out" -- --no-animation
if cursor_hidden "$work/flag.out"; then fail '--no-animation did not disable the animation'; fi
has_text "$work/flag.out" 'installed' || fail '--no-animation install failed on a terminal'
pass '--no-animation disables the animation on a terminal'

# ---- terminal: width ------------------------------------------------------

new_case tty_width
tty_install "$work/width.out" COLUMNS=70 TEST_SLOW=2 --
cursor_hidden "$work/width.out" || fail 'COLUMNS=70 should animate'
widest=$(sed -e 's/\x1b\[[0-9;?]*[A-Za-z]//g' -e 's/\r//' "$work/width.out" | grep '^ ' \
  | while IFS= read -r l; do printf '%s' "$l" | LC_ALL=C.UTF-8 wc -m; done | sort -n | tail -1)
if [ -z "$widest" ] || [ "$widest" -gt 70 ]; then
  fail "animation line is $widest columns wide, wanted at most 70"
fi
pass 'animation lines fit in a 70-column terminal'

# A long line in a 70-column terminal: a 2 GiB declared archive (the bar text
# then reads "... of 2048.0 MiB"), with a measured speed of about 1.4 MiB/s.
# The text is 46 columns with the speed and 35 without it, so the speed is cut
# and the ETA is kept. Every animation line must still fit in 70 columns.
new_case tty_wide
head -c 3145728 /dev/urandom > "$CASE/src/sheeps"
"$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps
hash=$(sha256sum "$CASE/dl_$ARCHIVE" | cut -d' ' -f1)
printf '%s  %s\n' "$hash" "$ARCHIVE" > "$CASE/dl_SHA256SUMS"
printf '{"tag_name":"v1.2.3","draft":false,"prerelease":false,"name":"fixture","assets":[{"name":"%s","size":2147483648}]}\n' \
  "$ARCHIVE" > "$CASE/api_latest"
tty_install "$work/wide.out" COLUMNS=70 TEST_SLOW=2 --
has_text "$work/wide.out" 'installed' || fail 'wide-line install did not finish'
sed -e 's/\x1b\[[0-9;?]*[A-Za-z]//g' -e 's/\r//' "$work/wide.out" | grep '^ ' > "$work/wide.lines"
widest=$(while IFS= read -r l; do printf '%s' "$l" | LC_ALL=C.UTF-8 wc -m; done < "$work/wide.lines" | sort -n | tail -1)
if [ -z "$widest" ] || [ "$widest" -gt 70 ]; then
  fail "wide animation line is $widest columns, wanted at most 70"
fi
grep -F ' of 2048.0 MiB' "$work/wide.lines" > /dev/null || fail 'wide case shows no 2 GiB total'
# Frames with a measured speed have an ETA number. Those are the long lines:
# they must keep the ETA and must not show the speed. (A frame with no bytes
# in its window reads "0 B/s  eta --", which fits, so it is not checked here.)
grep -F ' of 2048.0 MiB' "$work/wide.lines" | grep -E 'eta [0-9]+' > "$work/wide.cut"
[ -s "$work/wide.cut" ] || fail 'wide case never measured a speed'
grep -Eq '/s' "$work/wide.cut" && fail 'wide case: the speed was not cut from the long line'
pass 'a long line in 70 columns drops the speed, keeps the ETA and fits'

# The longest declared size (15 digits, 999999999999999 bytes, shown as
# 953674316.4 MiB) with a slow speed (about 30 KiB/s): the ETA is then about 17
# columns. Speed and ETA are both dropped, and the line keeps only the bytes.
new_case tty_wide_eta
head -c 61440 /dev/urandom > "$CASE/src/sheeps"
"$REAL_TAR" -C "$CASE/src" -czf "$CASE/dl_$ARCHIVE" sheeps
hash=$(sha256sum "$CASE/dl_$ARCHIVE" | cut -d' ' -f1)
printf '%s  %s\n' "$hash" "$ARCHIVE" > "$CASE/dl_SHA256SUMS"
printf '{"tag_name":"v1.2.3","draft":false,"prerelease":false,"name":"fixture","assets":[{"name":"%s","size":999999999999999}]}\n' \
  "$ARCHIVE" > "$CASE/api_latest"
tty_install "$work/wide_eta.out" COLUMNS=70 TEST_SLOW=2 --
has_text "$work/wide_eta.out" 'installed' || fail 'slow-speed wide install did not finish'
sed -e 's/\x1b\[[0-9;?]*[A-Za-z]//g' -e 's/\r//' "$work/wide_eta.out" | grep '^ ' > "$work/wide_eta.lines"
widest=$(while IFS= read -r l; do printf '%s' "$l" | LC_ALL=C.UTF-8 wc -m; done < "$work/wide_eta.lines" | sort -n | tail -1)
if [ -z "$widest" ] || [ "$widest" -gt 70 ]; then
  fail "15-digit line is $widest columns, wanted at most 70"
fi
grep -F ' of 953674316.4 MiB' "$work/wide_eta.lines" > "$work/wide_eta.total" || fail 'no 15-digit total shown'
# A line with a measured speed has an ETA number and must lose both. The only
# lines that may still show a speed are zero-speed frames ("0 B/s  eta --").
grep -Eq 'eta [0-9]' "$work/wide_eta.total" && fail 'ETA not cut from the 15-digit line'
if grep -Eq '/s' "$work/wide_eta.total" && grep -E '/s' "$work/wide_eta.total" | grep -Fvq 'eta --'; then
  fail 'speed not cut from a measured 15-digit line'
fi
grep -Eq 'MiB$' "$work/wide_eta.total" || fail 'bytes are not shown when speed and ETA are cut'
pass 'the longest size in 70 columns drops the speed and the ETA and keeps the bytes'

# ---- terminal: ETA and animation content, with a slow archive ---------------

new_case tty_eta_known
tty_install "$work/known.out" TEST_SLOW=2 --
has_text "$work/known.out" 'installed' || fail 'slow install did not finish'
grep -Eq 'eta [0-9]+' "$work/known.out" || fail 'known size shows no measured ETA'
has_text "$work/known.out" ' of ' || fail 'known size shows no total'
has_text "$work/known.out" 'tui: sheep faces' || fail 'animation shows no feature card'
has_text "$work/known.out" '██▀▀▀▀██' || fail 'animation does not draw the sheep face'
result_after_animation "$work/known.out" 'installed' || fail 'slow install: result printed before the animation cleared'
no_frame_after_restore "$work/known.out" || fail 'slow install: frame after cursor restore'
[ -z "$(leftovers)" ] || { leftovers >&2; fail 'slow install left a process behind'; }
pass 'known archive size gives a measured ETA and the real sheep art'

new_case tty_eta_unknown
release v1.2.3 false false > "$CASE/api_latest"
tty_install "$work/unknown.out" TEST_SLOW=2 --
has_text "$work/unknown.out" 'installed' || fail 'unknown-size install did not finish'
grep -Eq 'eta [0-9]+' "$work/unknown.out" && fail 'unknown size shows a fake ETA'
has_text "$work/unknown.out" 'eta unknown' || fail 'unknown size does not say the ETA is unknown'
has_text "$work/unknown.out" ' so far' || fail 'unknown size shows no byte count'
pass 'unknown archive size shows bytes and speed, with no ETA number'

# Sizes that are not plain decimals without leading zeros are unknown, never
# arithmetic input: a string with a leading zero, and more than 15 digits.
for bad in '"0019"' '"0010"' '12345678901234567890'; do
  new_case "tty_size_$(printf '%s' "$bad" | tr -c '0-9' _)"
  printf '{"tag_name":"v1.2.3","draft":false,"prerelease":false,"name":"fixture","assets":[{"name":"%s","size":%s}]}\n' \
    "$ARCHIVE" "$bad" > "$CASE/api_latest"
  tty_install "$work/size.out" TEST_SLOW=2 --
  has_text "$work/size.out" 'installed' || fail "install failed with size $bad"
  grep -Eq 'eta [0-9]+' "$work/size.out" && fail "size $bad produced an ETA"
  has_text "$work/size.out" 'eta unknown' || fail "size $bad was not treated as unknown"
  pass "size $bad is treated as unknown"
done

new_case tty_ascii
tty_install "$work/ascii.out" LANG=C TEST_SLOW=2 --
has_text "$work/ascii.out" 'installed' || fail 'ASCII install did not finish'
has_text "$work/ascii.out" '[oooooo]' || has_text "$work/ascii.out" '[o]  [o]' || fail 'ASCII fallback draws no plain sheep'
if has_text "$work/ascii.out" '██'; then fail 'ASCII fallback drew unicode art'; fi
pass 'a non-UTF-8 locale uses the ASCII sheep and bars'

new_case tty_fallback_sleep
TTY_PATH="$work/sleepint:$PATH"
tty_install "$work/fallback.out" TEST_SLOW=2 --
TTY_PATH=''
has_text "$work/fallback.out" 'installed' || fail 'whole-second sleep fallback did not finish'
cursor_hidden "$work/fallback.out" || fail 'whole-second fallback never animated'
result_after_animation "$work/fallback.out" 'installed' || fail 'fallback: result printed before the animation cleared'
[ -z "$(leftovers)" ] || { leftovers >&2; fail 'whole-second fallback left a process behind'; }
pass 'whole-second sleep fallback animates and finishes cleanly'

# ---- terminal: failures after the download print their message in full ------

new_case tty_bad_checksum
printf 'tampered' >> "$CASE/dl_$ARCHIVE"
if tty_install "$work/badsum.out" TEST_SLOW=2 --; then fail 'a bad checksum on a terminal was accepted'; fi
has_text "$work/badsum.out" 'error: checksum mismatch' || fail 'checksum message missing on a terminal'
cursor_hidden "$work/badsum.out" || fail 'checksum case never animated during the download'
result_after_animation "$work/badsum.out" 'checksum mismatch' || fail 'checksum message printed over the animation'
cursor_restored "$work/badsum.out" || fail 'cursor not restored after a checksum failure'
[ -z "$(leftovers)" ] || { leftovers >&2; fail 'checksum failure left a process behind'; }
pass 'a checksum failure after the download prints its message and clears the animation'

if [ "$(id -u)" -eq 0 ]; then
  pass 'read-only destination case skipped: root ignores directory permissions'
else
  new_case tty_readonly
  mkdir -p "$CASE/dest"
  chmod 555 "$CASE/dest"
  if tty_install "$work/readonly.out" TEST_SLOW=2 --; then
    chmod 755 "$CASE/dest"
    fail 'an unwritable destination was accepted'
  fi
  chmod 755 "$CASE/dest"
  has_text "$work/readonly.out" 'error: cannot stage the binary in' || fail 'read-only destination message missing'
  result_after_animation "$work/readonly.out" 'cannot stage the binary' || fail 'read-only message printed over the animation'
  cursor_restored "$work/readonly.out" || fail 'cursor not restored after a write failure'
  pass 'a read-only destination prints its message after the animation has cleared'
fi

new_case tty_error
rm -f "$CASE/api_latest"
if tty_install "$work/error.out" --; then fail 'an error on a terminal was accepted'; fi
has_text "$work/error.out" 'error: no published release found' || fail 'terminal error message missing'
cursor_restored "$work/error.out" || fail 'cursor not restored after an error'
result_after_animation "$work/error.out" 'error:' || fail 'error printed before the animation cleared'
no_frame_after_restore "$work/error.out" || fail 'frame drawn after an error'
[ -z "$(leftovers)" ] || { leftovers >&2; fail 'error path left a process behind'; }
pass 'an error on a terminal clears the animation, restores the cursor and leaves no process'

# ---- terminal: signals --------------------------------------------------------

# signal_case SIG EXPECTED_STATUS NAME [TTY_PATH]: starts a download that never
# ends, sends SIG to the installer, and checks the exit status, the cursor, the
# download process and every leftover.
signal_case() {
  sig=$1; want=$2; name=$3
  new_case "$name"
  pidfile=$CASE/installer.pid
  cmd="env --default-signal=INT,HUP,TERM -i PATH=${4:-$PATH} HOME=$HOME TERM=xterm-256color LANG=C.UTF-8 REAL_TAR=$REAL_TAR TAR_LOG=$TAR_LOG FIXTURES=$CASE SHEEPS_INSTALL_DIR=$CASE/dest TEST_HANG=1 sh $wrap $pidfile $CASE/sid $inst/install.sh"
  script -qfec "$cmd" /dev/null > "$work/$name.out" 2>&1 &
  script_pid=$!
  i=0
  while [ ! -f "$CASE/started" ] && [ "$i" -lt 30 ]; do sleep 1; i=$((i + 1)); done
  [ -f "$CASE/started" ] || fail "$name: the slow download never started"
  kill "-$sig" "$(cat "$pidfile")"
  i=0
  while kill -0 "$script_pid" 2>/dev/null && [ "$i" -lt 15 ]; do sleep 1; i=$((i + 1)); done
  if kill -0 "$script_pid" 2>/dev/null; then
    kill -KILL "$script_pid" 2>/dev/null || :
    fail "$name: installer did not stop on SIG$sig"
  fi
  status=0
  wait "$script_pid" || status=$?
  session=$(cat "$CASE/sid")
  [ "$status" -eq "$want" ] || fail "$name: exit status $status, wanted $want"
  cursor_restored "$work/$name.out" || fail "$name: cursor not restored"
  [ -f "$CASE/curl.pid" ] || fail "$name: the download pid was never recorded"
  if kill -0 "$(cat "$CASE/curl.pid")" 2>/dev/null; then fail "$name: download left running"; fi
  [ -z "$(leftovers)" ] || { leftovers >&2; fail "$name: left a process behind"; }
  pass "SIG$sig stops the animation and download, exits $want, restores the cursor, leaves no process"
}

signal_case INT 130 signal_int
signal_case HUP 129 signal_hup
signal_case TERM 143 signal_term
signal_case TERM 143 signal_term_fallback "$work/sleepint:$PATH"

# The leftover check itself must catch an orphan sleep of the animation. The
# orphan is a paused sleep in this run's session, the way the animation's sleep
# would be if the installer had left it behind.
session=$(ps -o sid= -p $$ | tr -d ' ')
sleep 30 &
orphan=$!
found=$(leftovers)
kill -KILL "$orphan" 2>/dev/null || :
wait "$orphan" 2>/dev/null || :
case $found in
  *'sleep 30'*) pass 'the leftover check detects an orphaned sleep in the run session' ;;
  *) fail 'the leftover check missed an orphaned animation sleep' ;;
esac

echo 'Installer fixture tests passed.'
