#!/bin/sh
# testes do install.sh com curl, tar, uname e sudo mockados.
# não acessa a rede, não executa o binário do artefato e não compila rust.
#
# uso: sh tests/install/run.sh

set -u

script_dir=$(dirname "$0")
script_dir=$(cd "$script_dir" && pwd)
repo_root=$(cd "$script_dir/../.." && pwd)
installer="$repo_root/install.sh"
mocks_dir="$script_dir/mocks"

tmp_root=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-installer-tests.XXXXXX") || {
	printf 'erro: não foi possível criar diretório de teste\n' >&2
	exit 1
}

cleanup() {
	if [ -n "${tmp_root:-}" ] && [ -d "$tmp_root" ]; then
		rm -rf "$tmp_root"
	fi
}
trap cleanup 0
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

total=0
passed=0
failed=0
run_status=0
case_dir=''

sha256_file() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$1" | cut -d' ' -f1
	elif command -v shasum >/dev/null 2>&1; then
		shasum -a 256 "$1" | cut -d' ' -f1
	else
		openssl dgst -sha256 "$1" | sed 's/.*= //'
	fi
}

target_for() {
	case "$1-$2" in
		Linux-x86_64) printf '%s' 'x86_64-unknown-linux-musl' ;;
		Linux-aarch64) printf '%s' 'aarch64-unknown-linux-musl' ;;
		Darwin-x86_64) printf '%s' 'x86_64-apple-darwin' ;;
		Darwin-aarch64) printf '%s' 'aarch64-apple-darwin' ;;
		*) return 1 ;;
	esac
}

new_case() {
	case_dir="$tmp_root/$1"
	mkdir -p "$case_dir/bin" "$case_dir/home" "$case_dir/fixtures" "$case_dir/payload"

	cp "$mocks_dir/uname" "$case_dir/bin/uname"
	cp "$mocks_dir/curl" "$case_dir/bin/curl"
	cp "$mocks_dir/tar" "$case_dir/bin/tar"
	cp "$mocks_dir/sudo" "$case_dir/bin/sudo"
	chmod 755 "$case_dir/bin/uname" "$case_dir/bin/curl" "$case_dir/bin/tar" "$case_dir/bin/sudo"

	cat >"$case_dir/payload/sheeps" <<'PAYLOAD'
#!/bin/sh
printf 'binário executado\n' >>"${MOCK_EXEC_MARKER:-/dev/null}"
PAYLOAD
	chmod 755 "$case_dir/payload/sheeps"

	mock_os='Linux'
	mock_arch='x86_64'
	mock_curl_fail='0'
	mock_tar_fail='0'
	mock_tar_symlink='0'
	mock_tar_bad_layout='0'
	requested_version=''
	release_base_override=''
	test_home="$case_dir/home"
	test_install_dir="$case_dir/install"
	mock_curl_log="$case_dir/curl.log"
	mock_tar_log="$case_dir/tar.log"
	mock_sudo_log="$case_dir/sudo.log"
	mock_exec_marker="$case_dir/executed.marker"
}

make_fixtures() {
	fixture_os=$1
	fixture_arch=$2
	fixture_version=$3
	fixture_bad_hash=${4:-0}

	fixture_target=$(target_for "$fixture_os" "$fixture_arch") || {
		printf 'fixture: plataforma inválida %s %s\n' "$fixture_os" "$fixture_arch" >&2
		return 1
	}
	fixture_asset="sheeps-${fixture_target}.tar.gz"
	printf 'conteúdo de teste de %s\n' "$fixture_asset" >"$case_dir/fixtures/$fixture_asset"

	fixture_hash=$(sha256_file "$case_dir/fixtures/$fixture_asset") || return 1
	if [ "$fixture_bad_hash" = '1' ]; then
		fixture_hash='0000000000000000000000000000000000000000000000000000000000000000'
	fi

	{
		printf '# sheeps release manifest v1\n'
		printf '# version: %s\n' "$fixture_version"
		printf '%s  %s\n' "$fixture_hash" "$fixture_asset"
		printf '%064d  sheeps-outro.tar.gz\n' 0
	} >"$case_dir/fixtures/sheeps-manifest.txt"

	fixture_asset_name=$fixture_asset
}

run_install() {
	env \
		PATH="$case_dir/bin:$PATH" \
		HOME="$test_home" \
		TMPDIR="$tmp_root" \
		MOCK_OS="$mock_os" \
		MOCK_ARCH="$mock_arch" \
		MOCK_FIXTURES="$case_dir/fixtures" \
		MOCK_PAYLOAD="$case_dir/payload" \
		MOCK_CURL_FAIL="$mock_curl_fail" \
		MOCK_TAR_FAIL="$mock_tar_fail" \
		MOCK_TAR_SYMLINK="$mock_tar_symlink" \
		MOCK_TAR_BAD_LAYOUT="$mock_tar_bad_layout" \
		MOCK_CURL_LOG="$mock_curl_log" \
		MOCK_TAR_LOG="$mock_tar_log" \
		MOCK_SUDO_LOG="$mock_sudo_log" \
		MOCK_EXEC_MARKER="$mock_exec_marker" \
		SHEEPS_INSTALL_DIR="$test_install_dir" \
		SHEEPS_VERSION="$requested_version" \
		SHEEPS_RELEASE_BASE_URL="$release_base_override" \
		sh "$installer" "$@"
}

run_capture() {
	if run_install "$@" >"$case_dir/stdout" 2>"$case_dir/stderr"; then
		run_status=0
	else
		run_status=$?
	fi
}

assert_status() {
	if [ "$run_status" -eq "$1" ]; then
		return 0
	fi
	printf 'esperava status %s, obtive %s\n' "$1" "$run_status" >&2
	return 1
}

assert_contains() {
	if grep -F -- "$2" "$1" >/dev/null 2>&1; then
		return 0
	fi
	printf 'não encontrei "%s" em %s\n' "$2" "$1" >&2
	return 1
}

assert_not_contains() {
	if grep -F -- "$2" "$1" >/dev/null 2>&1; then
		printf 'não esperava "%s" em %s\n' "$2" "$1" >&2
		return 1
	fi
	return 0
}

assert_exists() {
	if [ -e "$1" ]; then
		return 0
	fi
	printf 'esperava que existisse: %s\n' "$1" >&2
	return 1
}

assert_not_exists() {
	if [ ! -e "$1" ] && [ ! -L "$1" ]; then
		return 0
	fi
	printf 'esperava que não existisse: %s\n' "$1" >&2
	return 1
}

assert_executable() {
	if [ -f "$1" ] && [ -x "$1" ]; then
		return 0
	fi
	printf 'esperava arquivo executável: %s\n' "$1" >&2
	return 1
}

assert_same_file() {
	if cmp -s "$1" "$2"; then
		return 0
	fi
	printf 'arquivos diferentes: %s e %s\n' "$1" "$2" >&2
	return 1
}

assert_no_sudo() {
	assert_not_exists "$mock_sudo_log"
}

assert_no_stage_dir() {
	for entry in "$test_install_dir"/.sheeps-install.*; do
		if [ -e "$entry" ] || [ -L "$entry" ]; then
			printf 'sobrou área temporária: %s\n' "$entry" >&2
			return 1
		fi
	done
	return 0
}

assert_all_urls_https() {
	if [ ! -f "$mock_curl_log" ]; then
		printf 'esperava downloads registrados em %s\n' "$mock_curl_log" >&2
		return 1
	fi
	if grep -v '^https://' "$mock_curl_log" >/dev/null 2>&1; then
		printf 'encontrei url não https em %s\n' "$mock_curl_log" >&2
		return 1
	fi
	return 0
}

assert_line_count() {
	assert_file=$1
	assert_expected=$2
	if [ ! -f "$assert_file" ]; then
		printf 'arquivo ausente: %s\n' "$assert_file" >&2
		return 1
	fi
	assert_actual=$(wc -l <"$assert_file" | tr -d ' ')
	if [ "$assert_actual" -eq "$assert_expected" ]; then
		return 0
	fi
	printf 'esperava %s linhas em %s, obtive %s\n' "$assert_expected" "$assert_file" "$assert_actual" >&2
	return 1
}

test_help() {
	new_case help
	run_capture --help
	assert_status 0 || return 1
	assert_contains "$case_dir/stdout" 'uso:' || return 1
	assert_contains "$case_dir/stdout" '--dry-run' || return 1
	assert_not_exists "$test_install_dir" || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_version() {
	new_case version
	run_capture --version
	assert_status 0 || return 1
	assert_contains "$case_dir/stdout" 'sheeps-installer 1.0.0' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_unknown_option() {
	new_case unknown_option
	run_capture --nao-existe
	assert_status 2 || return 1
	assert_contains "$case_dir/stderr" 'opção desconhecida' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_dry_run_linux_x86_64() {
	new_case dry_linux
	make_fixtures Linux x86_64 0.1.0 || return 1
	run_capture --dry-run
	assert_status 0 || return 1
	assert_contains "$case_dir/stdout" 'alvo: x86_64-unknown-linux-musl' || return 1
	assert_contains "$case_dir/stdout" "artefato: https://github.com/luis-ota/sheeps/releases/latest/download/$fixture_asset_name" || return 1
	assert_contains "$case_dir/stdout" 'dry-run: nada foi baixado nem instalado' || return 1
	assert_not_exists "$mock_curl_log" || return 1
	assert_not_exists "$test_install_dir" || return 1
}

test_dry_run_darwin_aarch64() {
	new_case dry_darwin
	mock_os='Darwin'
	mock_arch='arm64'
	make_fixtures Darwin aarch64 0.1.0 || return 1
	run_capture --dry-run
	assert_status 0 || return 1
	assert_contains "$case_dir/stdout" 'sistema: darwin' || return 1
	assert_contains "$case_dir/stdout" 'alvo: aarch64-apple-darwin' || return 1
	assert_contains "$case_dir/stdout" 'sheeps-aarch64-apple-darwin.tar.gz' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_install_linux_x86_64() {
	new_case install_linux
	make_fixtures Linux x86_64 0.1.0 || return 1
	run_capture
	assert_status 0 || return 1
	assert_executable "$test_install_dir/sheeps" || return 1
	assert_same_file "$case_dir/payload/sheeps" "$test_install_dir/sheeps" || return 1
	assert_contains "$case_dir/stdout" 'verificando sha256' || return 1
	assert_contains "$case_dir/stdout" 'instalado sheeps 0.1.0' || return 1
	assert_all_urls_https || return 1
	assert_line_count "$mock_curl_log" 2 || return 1
	assert_contains "$mock_curl_log" '/latest/download/sheeps-manifest.txt' || return 1
	assert_contains "$mock_curl_log" "/latest/download/$fixture_asset_name" || return 1
	assert_no_stage_dir || return 1
	assert_no_sudo || return 1
	assert_not_exists "$mock_exec_marker" || return 1
}

test_install_darwin_aarch64() {
	new_case install_darwin
	mock_os='Darwin'
	mock_arch='arm64'
	make_fixtures Darwin aarch64 0.1.0 || return 1
	run_capture
	assert_status 0 || return 1
	assert_executable "$test_install_dir/sheeps" || return 1
	assert_same_file "$case_dir/payload/sheeps" "$test_install_dir/sheeps" || return 1
	assert_contains "$mock_curl_log" "/latest/download/$fixture_asset_name" || return 1
	assert_not_exists "$mock_exec_marker" || return 1
}

test_default_install_dir() {
	new_case default_install
	make_fixtures Linux x86_64 0.1.0 || return 1
	test_install_dir=''
	run_capture
	assert_status 0 || return 1
	assert_executable "$case_dir/home/.local/bin/sheeps" || return 1
	assert_contains "$case_dir/stdout" "destino: $case_dir/home/.local/bin/sheeps" || return 1
}

test_home_unset() {
	new_case home_unset
	test_home=''
	test_install_dir=''
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'HOME não definido' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_tilde_without_home() {
	new_case tilde_without_home
	test_home=''
	# shellcheck disable=SC2088 # testa o valor literal vindo do ambiente.
	test_install_dir='~/bin'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'não é possível expandir ~' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_tilde_install_dir() {
	new_case tilde_install
	make_fixtures Linux x86_64 0.1.0 || return 1
	# shellcheck disable=SC2088 # testa o valor literal vindo do ambiente.
	test_install_dir='~/bin'
	run_capture
	assert_status 0 || return 1
	assert_executable "$case_dir/home/bin/sheeps" || return 1
}

test_unsupported_os() {
	new_case unsupported_os
	mock_os='FreeBSD'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'sistema operacional não suportado: FreeBSD' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_unsupported_arch() {
	new_case unsupported_arch
	mock_arch='riscv64'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'arquitetura não suportada: riscv64' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_checksum_mismatch() {
	new_case checksum
	make_fixtures Linux x86_64 0.1.0 1 || return 1
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'checksum sha256 não confere' || return 1
	assert_contains "$case_dir/stderr" 'nada foi instalado' || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
	assert_not_exists "$mock_exec_marker" || return 1
	assert_no_stage_dir || return 1
}

test_network_failure() {
	new_case network
	make_fixtures Linux x86_64 0.1.0 || return 1
	mock_curl_fail='1'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'falha de rede ao baixar manifesto' || return 1
	assert_contains "$case_dir/stderr" 'curl 22' || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
	assert_not_exists "$mock_exec_marker" || return 1
}

test_manifest_missing_target() {
	new_case missing_target
	make_fixtures Linux x86_64 0.1.0 || return 1
	{
		printf '# sheeps release manifest v1\n'
		printf '# version: 0.1.0\n'
		printf '%064d  sheeps-outro.tar.gz\n' 0
	} >"$case_dir/fixtures/sheeps-manifest.txt"
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" "manifesto não contém checksum para $fixture_asset_name" || return 1
	assert_line_count "$mock_curl_log" 1 || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
}

test_version_pin() {
	new_case version_pin
	make_fixtures Linux x86_64 0.1.0 || return 1
	requested_version='0.1.0'
	run_capture
	assert_status 0 || return 1
	assert_contains "$mock_curl_log" '/releases/download/v0.1.0/sheeps-manifest.txt' || return 1
	assert_contains "$case_dir/stdout" 'release: v0.1.0' || return 1
	assert_executable "$test_install_dir/sheeps" || return 1
}

test_version_mismatch() {
	new_case version_mismatch
	make_fixtures Linux x86_64 0.2.0 || return 1
	requested_version='0.1.0'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'manifesto declara versão 0.2.0' || return 1
	assert_line_count "$mock_curl_log" 1 || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
}

test_invalid_version() {
	new_case invalid_version
	requested_version='../evil'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'SHEEPS_VERSION inválida' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_atomic_replace() {
	new_case atomic_replace
	make_fixtures Linux x86_64 0.1.0 || return 1
	mkdir -p "$test_install_dir"
	printf 'binário antigo\n' >"$test_install_dir/sheeps"
	run_capture
	assert_status 0 || return 1
	assert_same_file "$case_dir/payload/sheeps" "$test_install_dir/sheeps" || return 1
	assert_no_stage_dir || return 1
}

test_tar_failure() {
	new_case tar_failure
	make_fixtures Linux x86_64 0.1.0 || return 1
	mock_tar_fail='1'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'falha ao extrair' || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
	assert_no_stage_dir || return 1
}

test_symlink_payload() {
	new_case symlink_payload
	make_fixtures Linux x86_64 0.1.0 || return 1
	mock_tar_symlink='1'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'não contém o binário sheeps como arquivo regular' || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
}

test_bad_layout() {
	new_case bad_layout
	make_fixtures Linux x86_64 0.1.0 || return 1
	mock_tar_bad_layout='1'
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'não contém o binário sheeps' || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
}

test_install_dir_not_directory() {
	new_case not_directory
	make_fixtures Linux x86_64 0.1.0 || return 1
	test_install_dir="$case_dir/arquivo"
	printf 'não sou diretório\n' >"$test_install_dir"
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'destino não é um diretório' || return 1
	assert_not_exists "$mock_curl_log" || return 1
}

test_malformed_hash() {
	new_case malformed_hash
	make_fixtures Linux x86_64 0.1.0 || return 1
	{
		printf '# sheeps release manifest v1\n'
		printf '# version: 0.1.0\n'
		printf 'nao-e-hex  %s\n' "$fixture_asset_name"
	} >"$case_dir/fixtures/sheeps-manifest.txt"
	run_capture
	assert_status 1 || return 1
	assert_contains "$case_dir/stderr" 'checksum não é hexadecimal' || return 1
	assert_not_exists "$test_install_dir/sheeps" || return 1
}

run_test() {
	test_name=$1
	total=$((total + 1))
	case_dir=''
	if "$test_name"; then
		passed=$((passed + 1))
		printf 'ok: %s\n' "$test_name"
	else
		failed=$((failed + 1))
		printf 'não ok: %s\n' "$test_name" >&2
		if [ -n "$case_dir" ] && [ -d "$case_dir" ]; then
			if [ -f "$case_dir/stdout" ]; then
				printf '%s\n' '--- stdout' >&2
				sed -n '1,30p' "$case_dir/stdout" >&2
			fi
			if [ -f "$case_dir/stderr" ]; then
				printf '%s\n' '--- stderr' >&2
				sed -n '1,30p' "$case_dir/stderr" >&2
			fi
		fi
	fi
}

for test_name in \
	test_help \
	test_version \
	test_unknown_option \
	test_dry_run_linux_x86_64 \
	test_dry_run_darwin_aarch64 \
	test_install_linux_x86_64 \
	test_install_darwin_aarch64 \
	test_default_install_dir \
	test_home_unset \
	test_tilde_without_home \
	test_tilde_install_dir \
	test_unsupported_os \
	test_unsupported_arch \
	test_checksum_mismatch \
	test_network_failure \
	test_manifest_missing_target \
	test_version_pin \
	test_version_mismatch \
	test_invalid_version \
	test_atomic_replace \
	test_tar_failure \
	test_symlink_payload \
	test_bad_layout \
	test_install_dir_not_directory \
	test_malformed_hash
do
	run_test "$test_name"
done

printf '\n%s testes, %s ok, %s falharam\n' "$total" "$passed" "$failed"
[ "$failed" -eq 0 ]
