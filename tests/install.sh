#!/bin/sh
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/fixtures" "$tmp/source" "$tmp/home"
export FIXTURES="$tmp/fixtures" HOME="$tmp/home" SHEEPS_INSTALL_DIR="$tmp/home/bin"
export PATH="$tmp/bin:$PATH"

cat > "$tmp/bin/uname" <<'EOF'
#!/bin/sh
case "$1" in -s) echo "${TEST_OS:-Linux}" ;; -m) echo "${TEST_ARCH:-x86_64}" ;; esac
EOF
cat > "$tmp/bin/curl" <<'EOF'
#!/bin/sh
set -eu
url= out=
while [ "$#" -gt 0 ]; do
  case "$1" in
    --proto|--proto-redir) shift 2 ;;
    -fsSL) shift ;;
    -o) out=$2; shift 2 ;;
    https://*) url=$1; shift ;;
    *) exit 1 ;;
  esac
done
case "$url" in
  https://api.github.com/repos/luis-ota/sheeps/releases/*) file=release.json ;;
  https://github.com/luis-ota/sheeps/releases/download/v1.2.3/*) file=${url##*/} ;;
  *) exit 1 ;;
esac
cp "$FIXTURES/$file" "$out"
EOF
chmod +x "$tmp/bin/uname" "$tmp/bin/curl"
printf '%s\n' '{"tag_name":"v1.2.3","draft":false,"prerelease":false}' > "$FIXTURES/release.json"
printf 'fixture executable\n' > "$tmp/source/sheeps"
name=sheeps-v1.2.3-x86_64-unknown-linux-gnu.tar.gz
tar -C "$tmp/source" -czf "$FIXTURES/$name" sheeps
(cd "$FIXTURES" && sha256sum "$name" > SHA256SUMS)

sh "$root/install.sh"
cmp "$tmp/source/sheeps" "$SHEEPS_INSTALL_DIR/sheeps"
sh "$root/install.sh" v1.2.3
cmp "$tmp/source/sheeps" "$SHEEPS_INSTALL_DIR/sheeps"
if sh "$root/install.sh" v1.2.4; then echo 'tag mismatch accepted' >&2; exit 1; fi
if TEST_ARCH=aarch64 sh "$root/install.sh"; then echo 'unsupported architecture accepted' >&2; exit 1; fi
if sh "$root/install.sh" '../bad'; then echo 'invalid tag accepted' >&2; exit 1; fi
printf 'corruption' >> "$FIXTURES/$name"
if sh "$root/install.sh"; then echo 'corrupt archive accepted' >&2; exit 1; fi
cmp "$tmp/source/sheeps" "$SHEEPS_INSTALL_DIR/sheeps"
printf '%s\n' '{"tag_name":"v1.2.3","draft":true,"prerelease":false}' > "$FIXTURES/release.json"
if sh "$root/install.sh"; then echo 'draft accepted' >&2; exit 1; fi
echo 'Installer fixture tests passed.'
