#!/bin/sh
# Installs the sheeps binary from a published GitHub release (Linux x86_64).
#
# Usage: install.sh [--quiet] [vMAJOR.MINOR.PATCH]
#   (no argument)       latest published stable release
#   vX.Y.Z              that exact published stable release
#   --quiet             no animation and no step lines (alias: --no-animation)
# Environment:
#   SHEEPS_INSTALL_DIR  destination directory (default: $HOME/.local/bin)
#   SHEEPS_NO_ANIMATION any value turns the animation off
#   NO_COLOR, CI        any value turns the animation off
#
# Requires curl, jq, tar and sha256sum. Nothing is extracted or installed
# until the archive matches its entry in the release's SHA256SUMS.
# The animation also uses `date +%s` (GNU, BSD and busybox date); without it
# the speed and ETA are not shown.
#
# The animation runs only on an interactive terminal and draws only to stderr.
# It reads no network data. Its inputs are the phase text, the archive size
# from the release metadata (accepted only as a plain decimal number, 1 to 15
# digits) and the size of the local download file.
set -eu

repo=luis-ota/sheeps
api=https://api.github.com/repos/$repo/releases
downloads=https://github.com/$repo/releases/download
usage='usage: install.sh [--quiet] [vMAJOR.MINOR.PATCH]'

quiet=0
anim_on=0
anim_pid=
animator=0
child=
staged=
tmp=
unicode=0
drawn=0
stop=0
sleeper=
cols=0
init_cols=${COLUMNS:-}

# stop_anim ends the animation, if running, and waits until it has cleared its
# area, so whatever is printed next starts at the top of that area.
stop_anim() {
  if [ -n "$anim_pid" ]; then
    kill -TERM "$anim_pid" 2>/dev/null || :
    wait "$anim_pid" 2>/dev/null || :
    anim_pid=
  fi
}

fail() { stop_anim; printf 'error: %s\n' "$*" >&2; exit 1; }

# Accepts only a single-line vMAJOR.MINOR.PATCH.
valid_tag() {
  nl='
'
  case $1 in *"$nl"*) return 1 ;; esac
  printf '%s' "$1" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
}

# detect_locale: unicode art and bars only when the locale is UTF-8.
detect_locale() {
  loc=${LC_ALL:-${LC_CTYPE:-${LANG:-}}}
  case $(printf '%s' "$loc" | tr '[:upper:]' '[:lower:]') in
    *utf-8* | *utf8*) unicode=1 ;;
  esac
}

# animation_allowed: true only for an interactive terminal that can draw. The
# width check leaves room for the longest progress line (see progress_row).
animation_allowed() {
  if [ "$quiet" -eq 1 ] || [ ! -t 1 ] || [ ! -t 2 ]; then return 1; fi
  case ${TERM:-} in '' | dumb) return 1 ;; esac
  if [ -n "${NO_COLOR+x}" ] || [ -n "${CI+x}" ] || [ -n "${SHEEPS_NO_ANIMATION+x}" ]; then
    return 1
  fi
  cols=${init_cols:-${COLUMNS:-}}
  case $cols in '' | *[!0-9]*) cols=$({ stty size < /dev/tty; } 2>/dev/null | awk '{ print $2 }') ;; esac
  case $cols in '' | *[!0-9]*) cols=0 ;; esac
  [ "$cols" -gt 0 ] || cols=80
  [ "$cols" -ge 70 ]
}

# phase TEXT: the step now running. Written for the animation; printed as a
# plain line when there is no animation (and not --quiet).
phase() {
  printf '%s\n' "$1" > "$tmp/phase"
  if [ "$anim_on" -eq 0 ] && [ "$quiet" -eq 0 ]; then printf '%s\n' "$1" >&2; fi
}

# get URL DESTINATION: HTTPS only, bounded time, modest retries. Runs curl in
# the background so a signal can stop it at once (see cleanup).
get() {
  curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL \
    --max-time 120 --retry 2 --retry-delay 2 -o "$2" "$1" 2> "$tmp/curl.err" &
  child=$!
  if wait "$child"; then
    child=
    return 0
  fi
  child=
  stop_anim
  if [ -s "$tmp/curl.err" ]; then cat "$tmp/curl.err" >&2; fi
  return 1
}

# ---- animation -------------------------------------------------------------
# Runs in a background subshell and draws only to stderr. Its state comes from
# files written by the installer ($tmp/phase, $tmp/total) and from the size of
# $tmp/download.

ANIM_ROWS=9
CARD_COUNT=8
BAR_W=20

# card_text INDEX: one feature per card. Each status describes this release:
# "in this release" is built into it, "experimental" is in it but unfinished,
# "planned" is not built, "not wired yet" is built but not reachable from sheeps.
card_text() {
  case $1 in
    0) card_title='tui: sheep faces that hop and blink'; card_status='in this release' ;;
    1) card_title='onboarding: a guided first run'; card_status='in this release' ;;
    2) card_title='chat: talk to the flock'; card_status='experimental' ;;
    3) card_title='accounts: codex and openai pools'; card_status='experimental' ;;
    4) card_title='install: sha256 checked before extract'; card_status='in this release' ;;
    5) card_title='pastures: permission fences'; card_status='planned' ;;
    6) card_title='browser and web tools'; card_status='not wired yet' ;;
    *) card_title='capataz: proposes, never approves'; card_status='planned' ;;
  esac
}

# accessory_for INDEX: the hat or flower on the sheep (unicode only), copied
# from crates/sheeps/src/tui/sheep.rs and padded to 8 columns, the sheep's width.
accessory_for() {
  case $(($1 % 6)) in
    0) acc=' ▄ ▄ ▄  '; acc_color=93 ;;
    1) acc=' ▄▀█▀▄  '; acc_color=95 ;;
    2) acc=' ▄▄▄▄▄  '; acc_color=93 ;;
    3) acc='   ▄█   '; acc_color=35 ;;
    4) acc='▄▀▀▀▀▀▀▄'; acc_color=36 ;;
    *) acc='   ▄▀▄  '; acc_color=95 ;;
  esac
}

# fmt_bytes N: FMT becomes a human size. fmt_secs N: FMT becomes a duration.
fmt_bytes() {
  if [ "$1" -ge 1048576 ]; then
    FMT="$(($1 / 1048576)).$(($1 % 1048576 * 10 / 1048576)) MiB"
  elif [ "$1" -ge 1024 ]; then
    FMT="$(($1 / 1024)).$(($1 % 1024 * 10 / 1024)) KiB"
  else
    FMT="$1 B"
  fi
}

fmt_secs() {
  if [ "$1" -ge 60 ]; then
    FMT="$(($1 / 60))m$(($1 % 60))s"
  else
    FMT="$1s"
  fi
}

# bar_fill N: FILLED holds N fill glyphs, REST the empty slots.
bar_fill() {
  FILLED='' REST='' i=0
  while [ "$i" -lt "$BAR_W" ]; do
    if [ "$i" -lt "$1" ]; then FILLED="$FILLED$g_fill"; else REST="$REST$g_empty"; fi
    i=$((i + 1))
  done
}

# bar_slide POS: SLIDE is an empty bar with a 4-glyph block at POS (no ETA).
bar_slide() {
  SLIDE='' i=0
  while [ "$i" -lt "$BAR_W" ]; do
    if [ "$i" -ge "$1" ] && [ "$i" -lt $(($1 + 4)) ]; then
      SLIDE="$SLIDE$g_slide"
    else
      SLIDE="$SLIDE "
    fi
    i=$((i + 1))
  done
}

# sprite_row ROW: one line of the sheep (8 columns) and, on rows 2 and 3, the card.
sprite_row() {
  printf '\033[2K  ' >&2
  if [ "$1" -eq "$acc_row" ] && [ -n "$acc" ]; then
    printf '\033[%sm%s\033[0m' "$acc_color" "$acc" >&2
  elif [ "$1" -eq "$face" ]; then
    printf '\033[97m%s\033[0m' "$art0" >&2
  elif [ "$1" -eq $((face + 1)) ]; then
    printf '\033[97m%s\033[0m' "$art1" >&2
  elif [ "$1" -eq $((face + 2)) ]; then
    printf '\033[97m%s\033[0m' "$art2" >&2
  else
    printf '        ' >&2
  fi
  printf '   ' >&2
  case $1 in
    2) printf '\033[1m%s\033[0m' "$card_title" >&2 ;;
    3) printf '\033[92m%s\033[0m' "$card_status" >&2 ;;
  esac
  printf '\n' >&2
}

# progress_row: the bar, then bytes, speed and ETA. The ETA is shown only when
# the archive size is known and a speed has been measured. The whole line fits
# in $cols: the speed and then the ETA are dropped first, then the text is cut.
progress_row() {
  info='' eta_text='' speed_text='' kind=slide
  if [ "$downloading" -eq 1 ] && [ "$speed" -ge 0 ]; then
    fmt_bytes "$speed"
    speed_text="$FMT/s"
  fi
  if [ "$downloading" -eq 1 ] && [ "$known" -eq 1 ]; then
    kind=known
    pct=$((bytes * 100 / total))
    if [ "$pct" -gt 100 ]; then pct=100; fi
    bar_fill $((pct * BAR_W / 100))
    fmt_bytes "$bytes"
    info="$FMT of "
    fmt_bytes "$total"
    info="$info$FMT"
    if [ "$total" -le "$bytes" ]; then
      eta_text='eta 0s'
    elif [ "$speed" -gt 0 ]; then
      fmt_secs $(((total - bytes) / speed))
      eta_text="eta $FMT"
    elif [ "$speed" -eq 0 ]; then
      eta_text='eta --'
    else
      eta_text='eta unknown'
    fi
  else
    bar_slide $((frame % (BAR_W - 3)))
    if [ "$downloading" -eq 1 ]; then
      fmt_bytes "$bytes"
      info="$FMT so far"
      eta_text='eta unknown'
    fi
  fi
  # Row = "  [" + bar + "]" + text: 3 + BAR_W + 1 + text, kept below $cols.
  limit=$((cols - BAR_W - 5))
  text="  $info  $speed_text  $eta_text"
  if [ "${#text}" -gt "$limit" ]; then text="  $info  $eta_text"; fi
  if [ "${#text}" -gt "$limit" ]; then text="  $info"; fi
  if [ "${#text}" -gt "$limit" ]; then text=$(printf '%.*s' "$limit" "$text"); fi
  printf '\033[2K  [' >&2
  if [ "$kind" = known ]; then
    printf '\033[92m%s\033[90m%s\033[0m' "$FILLED" "$REST" >&2
  else
    printf '\033[92m%s\033[0m' "$SLIDE" >&2
  fi
  printf ']%s\n' "$text" >&2
}

# read_state: reads the phase and the total from files, measures the bytes on
# disk and, when date works, updates the speed once per second of wall clock.
read_state() {
  phase_text=''
  if [ -f "$tmp/phase" ]; then read -r phase_text < "$tmp/phase" || :; fi
  total=''
  if [ -f "$tmp/total" ]; then read -r total < "$tmp/total" || :; fi
  bytes=0
  if [ -f "$tmp/download" ]; then bytes=$(wc -c < "$tmp/download" | tr -d ' ') || bytes=0; fi
  known=0
  case $total in '' | 0* | *[!0-9]*) ;; *) if [ "$total" -gt 0 ]; then known=1; fi ;; esac
  downloading=0
  case $phase_text in downloading*) downloading=1 ;; esac
  if [ "$clock_ok" -eq 1 ]; then
    now=$(date +%s 2>/dev/null) || now=$sample_t
    if [ "$now" -gt "$sample_t" ]; then
      speed=$(((bytes - sample_b) / (now - sample_t)))
      if [ "$speed" -lt 0 ]; then speed=0; fi
      sample_t=$now
      sample_b=$bytes
    fi
  fi
}

# anim_draw: one frame. The block is ANIM_ROWS lines; each frame moves back up
# to its first line and rewrites it inside one synchronized update.
anim_draw() {
  read_state
  hop=0
  case $((frame % 10)) in 0 | 1) hop=1 ;; esac
  blink=0
  if [ $((frame % 37)) -eq 36 ]; then blink=1; fi
  card=$(((frame / cardframes) % CARD_COUNT))
  card_text "$card"
  accessory_for "$card"
  if [ "$unicode" -eq 1 ]; then
    art0='██▀▀▀▀██'
    art2='▀██▄▄██▀'
    if [ "$blink" -eq 1 ]; then art1='█▄▄  ▄▄█'; else art1='█▄▀  ▀▄█'; fi
  else
    art0='[oooooo]'
    art2='[o____o]'
    acc=''
    if [ "$blink" -eq 1 ]; then art1='[-]  [-]'; else art1='[o]  [o]'; fi
  fi
  # A hop lifts the whole sheep one row; the card stays on rows 2 and 3.
  if [ "$hop" -eq 1 ]; then acc_row=0; else acc_row=1; fi
  face=$((acc_row + 1))
  if [ "$drawn" -eq 1 ]; then printf '\033[%dA\r' "$ANIM_ROWS" >&2; fi
  drawn=1
  printf '\033[?2026h' >&2
  sprite_row 0
  sprite_row 1
  sprite_row 2
  sprite_row 3
  sprite_row 4
  printf '\033[2K\n' >&2
  progress_row
  printf '\033[2K  \033[1m%s\033[0m\n' "$phase_text" >&2
  printf '\033[2K  \033[90m%s\033[0m\n' 'status: in this release, experimental, planned, not wired yet' >&2
  printf '\033[?2026l' >&2
}

# anim_clear: removes the block and restores the cursor. It only moves up if a
# frame was drawn, so it never erases output that came before the block.
anim_clear() {
  if [ "$drawn" -eq 1 ]; then printf '\033[%dA\r' "$ANIM_ROWS" >&2; fi
  printf '\033[J\033[0m\033[?25h' >&2
  drawn=0
}

# animate OWNER: the loop. TERM sets stop and kills the sleep. The flag is
# checked again after the sleep starts, so a TERM that lands between starting
# the sleep and recording its pid still ends the loop at once.
animate() {
  owner=$1
  set +e
  animator=1
  trap - EXIT
  trap 'stop=1; if [ -n "$sleeper" ]; then kill "$sleeper" 2>/dev/null || :; fi' TERM
  frame=0
  clock_ok=1
  sample_t=$(date +%s 2>/dev/null) || clock_ok=0
  case $sample_t in '' | *[!0-9]*) clock_ok=0 ;; esac
  if [ "$clock_ok" -eq 0 ]; then sample_t=0; fi
  sample_b=0
  speed=-1
  while [ "$stop" -eq 0 ] && kill -0 "$owner" 2>/dev/null; do
    anim_draw
    frame=$((frame + 1))
    sleep "$delay" &
    sleeper=$!
    if [ "$stop" -ne 0 ]; then kill "$sleeper" 2>/dev/null || :; fi
    wait "$sleeper" 2>/dev/null || :
    sleeper=''
  done
  anim_clear
}

# start_anim: hides the cursor and starts the animation in the background.
start_anim() {
  anim_on=1
  if [ "$unicode" -eq 1 ]; then
    g_fill='█'
    g_empty='░'
    g_slide='▓'
  else
    g_fill='#'
    g_empty='-'
    g_slide='='
  fi
  # Fractional sleep is not POSIX; fall back to whole seconds where it fails.
  if (sleep 0.1) 2>/dev/null; then
    delay=0.12
    cardframes=30
  else
    delay=1
    cardframes=4
  fi
  printf '\033[?25l' >&2
  animate "$$" &
  anim_pid=$!
}

cleanup() {
  if [ "$animator" -eq 1 ]; then return 0; fi
  stop_anim
  if [ -n "$child" ]; then
    kill "$child" 2>/dev/null || :
    wait "$child" 2>/dev/null || :
    child=
  fi
  if [ -n "$staged" ]; then rm -f -- "$staged"; fi
  if [ -n "$tmp" ]; then rm -rf -- "$tmp"; fi
  if [ "$anim_on" -eq 1 ]; then printf '\033[0m\033[?25h' >&2; fi
  return 0
}

# ---- arguments and platform ------------------------------------------------

positional=0
requested=
for arg in "$@"; do
  case $arg in
    --quiet | --no-animation) quiet=1 ;;
    -*) fail "$usage" ;;
    *) positional=$((positional + 1)); requested=$arg ;;
  esac
done
[ "$positional" -le 1 ] || fail "$usage"
requested=${requested:-latest}
if [ "$requested" = latest ]; then
  endpoint=latest
else
  valid_tag "$requested" || fail 'expected a stable version such as v1.2.3'
  endpoint=tags/$requested
fi

for cmd in curl jq tar sha256sum; do
  command -v "$cmd" > /dev/null 2>&1 || fail "$cmd is required"
done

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
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

detect_locale
if animation_allowed; then
  start_anim
fi

# ---- download and verify ----------------------------------------------------

meta=$tmp/release.json
phase 'fetching release metadata'
get "$api/$endpoint" "$meta" || fail "no published release found for $requested (or the network failed; the repository may be private)"
jq -e '.draft == false and .prerelease == false' "$meta" > /dev/null 2>&1 \
  || fail 'release metadata is not a published stable release (draft or prerelease)'
tag=$(jq -er '.tag_name | strings' "$meta" 2> /dev/null) || fail 'release metadata has no tag_name'
valid_tag "$tag" || fail 'invalid release tag'
if [ "$requested" != latest ] && [ "$requested" != "$tag" ]; then
  fail "release tag mismatch: asked for $requested, got $tag"
fi

archive=sheeps-$tag-x86_64-unknown-linux-gnu.tar.gz
# The size is only for display: the bar, the bytes and the ETA. Accepted only
# as a plain decimal with no leading zero and at most 15 digits; anything else
# means "unknown", and the animation then shows no ETA.
size=$(jq -r --arg n "$archive" \
  '[.assets[]? | select(.name == $n) | .size] | if length == 1 then .[0] else empty end' \
  "$meta" 2> /dev/null) || size=
case $size in '' | 0* | *[!0-9]*) size= ;; esac
if [ "${#size}" -gt 15 ]; then size=; fi
if [ -n "$size" ]; then printf '%s\n' "$size" > "$tmp/total"; else printf 'unknown\n' > "$tmp/total"; fi

phase 'downloading archive'
get "$downloads/$tag/$archive" "$tmp/download" || fail 'archive download failed'
phase 'fetching checksums'
get "$downloads/$tag/SHA256SUMS" "$tmp/SHA256SUMS" || fail 'checksum file download failed'

phase 'verifying checksum'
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
printf '%s  download\n' "$hashes" > "$tmp/archive.sha256" || fail 'cannot write the checksum file'
(cd "$tmp" && sha256sum -c archive.sha256 > /dev/null 2>&1) \
  || fail 'checksum mismatch: the archive is corrupt or does not belong to this release'

# ---- install: local work that prints its own errors, so the animation stops first

stop_anim
phase 'extracting sheeps'
tar -tzf "$tmp/download" > "$tmp/members" 2> /dev/null || fail 'cannot list the archive'
grep -Fxq sheeps "$tmp/members" || fail 'archive does not contain sheeps'
# The release ships sheeps plus optional LICENSE and README.md. Any other
# member, path traversal, or duplicate entry means the archive is not the one
# this installer expects.
awk '
  $0 == "sheeps" || $0 == "LICENSE" || $0 == "README.md" {
    if (seen[$0]++) exit 2
    next
  }
  { exit 1 }
' "$tmp/members" || {
  rc=$?
  case $rc in
    2) fail 'archive has duplicate members' ;;
    *) fail 'archive has unexpected members' ;;
  esac
}
mkdir "$tmp/extract" || fail 'cannot create a temporary directory for extraction'
tar -xzf "$tmp/download" -C "$tmp/extract" sheeps 2> /dev/null || fail 'cannot extract sheeps from archive'
bin=$tmp/extract/sheeps
if [ -L "$bin" ] || [ ! -f "$bin" ] || [ ! -s "$bin" ]; then
  fail 'archive entry sheeps is not a regular non-empty file'
fi

mkdir -p -- "$dest" || fail "cannot create $dest"
target=$dest/sheeps
[ ! -d "$target" ] || fail "$target is a directory; remove it or set SHEEPS_INSTALL_DIR to another directory"

phase 'installing'
# Atomic replace: stage next to the target, then rename over it.
staged=$(mktemp "$dest/.sheeps.XXXXXXXX") || fail "cannot stage the binary in $dest"
cat "$bin" > "$staged" || fail "cannot write the binary to $staged"
chmod 755 "$staged" || fail "cannot set permissions on $staged"
mv -f -- "$staged" "$target" || fail "cannot install to $target"
staged=

stop_anim
printf 'installed %s to %s\n' "$tag" "$target"
case ":$PATH:" in
  *":$dest:"*) ;;
  *) printf 'note: %s is not on PATH\n' "$dest" >&2 ;;
esac
