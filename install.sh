#!/bin/sh
# instalador posix do sheeps.
#
# uso:
#   curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh | sh
#   sh install.sh --dry-run
#
# o instalador baixa um artefato publicado em github releases, confere o
# sha-256 contra o manifesto da release e troca o binário de forma atômica.
# ele nunca executa o binário nem scripts contidos no artefato.

set -eu

SHEEPS_INSTALLER_VERSION='1.0.0'
SHEEPS_REPO='luis-ota/sheeps'
SHEEPS_DEFAULT_BASE_URL="https://github.com/${SHEEPS_REPO}/releases"
SHEEPS_MANIFEST_NAME='sheeps-manifest.txt'
SHEEPS_BINARY_NAME='sheeps'

dry_run=0
tmp_dir=''
stage_dir=''
install_dir=''

usage() {
	cat <<'EOF'
sheeps installer 1.0.0

uso:
  curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh | sh
  sh install.sh [--dry-run]

opções:
  -h, --help       mostra esta ajuda e sai
  -v, --version    mostra a versão do instalador e sai
      --dry-run    mostra o plano sem baixar nem instalar nada

variáveis:
  SHEEPS_INSTALL_DIR        destino do binário (padrão: $HOME/.local/bin)
  SHEEPS_VERSION            versão a instalar (padrão: última release; ex.: 0.1.0)
  SHEEPS_RELEASE_BASE_URL   base das releases (padrão: repositório oficial)

o instalador detecta linux/darwin e x86_64/aarch64, confere o sha-256 do
artefato e instala sem sudo. detalhes em docs/engineering/install.md.
EOF
}

# mensagens de erro sempre em minúsculas, no stderr, com saída 1.
fail() {
	printf 'erro: %s\n' "$*" >&2
	exit 1
}

cleanup() {
	if [ -n "$stage_dir" ] && [ -d "$stage_dir" ]; then
		rm -rf "$stage_dir"
	fi
	if [ -n "$tmp_dir" ] && [ -d "$tmp_dir" ]; then
		rm -rf "$tmp_dir"
	fi
}

need_command() {
	command -v "$1" >/dev/null 2>&1 || fail "comando obrigatório não encontrado: $1"
}

# remove um eventual prefixo "v" de tags e versões.
normalize_version() {
	case $1 in
		v*) printf '%s' "${1#v}" ;;
		*) printf '%s' "$1" ;;
	esac
}

detect_platform() {
	uname_s=$(uname -s 2>/dev/null || true)
	case $uname_s in
		Linux) os='linux' ;;
		Darwin) os='darwin' ;;
		'') fail 'não foi possível detectar o sistema operacional (uname -s vazio)' ;;
		*) fail "sistema operacional não suportado: $uname_s (suportados: linux, darwin)" ;;
	esac

	uname_m=$(uname -m 2>/dev/null || true)
	case $uname_m in
		x86_64|amd64) arch='x86_64' ;;
		aarch64|arm64) arch='aarch64' ;;
		'') fail 'não foi possível detectar a arquitetura (uname -m vazio)' ;;
		*) fail "arquitetura não suportada: $uname_m (suportadas: x86_64, aarch64)" ;;
	esac

	case "$os-$arch" in
		linux-x86_64) target='x86_64-unknown-linux-musl' ;;
		linux-aarch64) target='aarch64-unknown-linux-musl' ;;
		darwin-x86_64) target='x86_64-apple-darwin' ;;
		darwin-aarch64) target='aarch64-apple-darwin' ;;
		*) fail "plataforma não suportada: $os-$arch" ;;
	esac

	asset="${SHEEPS_BINARY_NAME}-${target}.tar.gz"
}

# baixa com curl, sem seguir para http e exigindo tls >= 1.2.
fetch() {
	fetch_url=$1
	fetch_dest=$2
	fetch_label=$3

	printf 'baixando %s\n' "$fetch_label"
	if curl -fsSL --proto '=https' --tlsv1.2 "$fetch_url" -o "$fetch_dest" 2>"$tmp_dir/curl.err"; then
		:
	else
		fetch_status=$?
		fetch_detail=$(tr '\n' ' ' <"$tmp_dir/curl.err" 2>/dev/null | cut -c 1-300 || true)
		if [ -n "$fetch_detail" ]; then
			fail "falha de rede ao baixar $fetch_label (curl $fetch_status): $fetch_url - $fetch_detail"
		fi
		fail "falha de rede ao baixar $fetch_label (curl $fetch_status): $fetch_url"
	fi

	[ -s "$fetch_dest" ] || fail "download vazio para $fetch_label: $fetch_url"
}

# lê "# version: x.y.z" e a linha "sha256  arquivo" do manifesto.
read_manifest() {
	read_manifest_path=$1
	read_manifest_asset=$2
	manifest_version=''
	manifest_hash=''

	while IFS= read -r manifest_line || [ -n "$manifest_line" ]; do
		case $manifest_line in
			'# version:'*)
				manifest_version=$(printf '%s' "${manifest_line#*version:}" | tr -d ' \t')
				;;
			'#'*|'')
				continue
				;;
			*)
				manifest_hash_candidate=${manifest_line%% *}
				manifest_file=${manifest_line#* }
				manifest_file=${manifest_file# }
				manifest_file=${manifest_file#\*}
				if [ "$manifest_file" = "$read_manifest_asset" ]; then
					manifest_hash=$manifest_hash_candidate
				fi
				;;
		esac
	done <"$read_manifest_path"

	[ -n "$manifest_version" ] || fail "manifesto inválido: versão ausente em $SHEEPS_MANIFEST_NAME"
	manifest_version=$(normalize_version "$manifest_version")
	case $manifest_version in
		*[!0-9A-Za-z._+-]*|*..*|'') fail "manifesto inválido: versão malformada em $SHEEPS_MANIFEST_NAME" ;;
	esac

	[ -n "$manifest_hash" ] || fail "manifesto não contém checksum para $read_manifest_asset"

	manifest_hash=$(printf '%s' "$manifest_hash" | tr '[:upper:]' '[:lower:]')
	case $manifest_hash in
		*[!0-9a-f]*|'') fail "manifesto inválido: checksum não é hexadecimal para $read_manifest_asset" ;;
	esac
	[ "${#manifest_hash}" -eq 64 ] || fail "manifesto inválido: checksum sha-256 com tamanho errado para $read_manifest_asset"
}

sha256_of() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha_output=$(sha256sum "$1") || fail "falha ao calcular sha-256 de $1"
		printf '%s' "${sha_output%% *}"
	elif command -v shasum >/dev/null 2>&1; then
		sha_output=$(shasum -a 256 "$1") || fail "falha ao calcular sha-256 de $1"
		printf '%s' "${sha_output%% *}"
	elif command -v openssl >/dev/null 2>&1; then
		sha_output=$(openssl dgst -sha256 "$1") || fail "falha ao calcular sha-256 de $1"
		printf '%s' "${sha_output##* }"
	else
		fail 'nenhum verificador sha-256 encontrado (sha256sum, shasum ou openssl)'
	fi
}

while [ $# -gt 0 ]; do
	case $1 in
		-h|--help)
			usage
			exit 0
			;;
		-v|--version)
			printf '%s %s\n' 'sheeps-installer' "$SHEEPS_INSTALLER_VERSION"
			exit 0
			;;
		--dry-run)
			dry_run=1
			;;
		*)
			printf 'erro: opção desconhecida: %s\n' "$1" >&2
			usage >&2
			exit 2
			;;
	esac
	shift
done

need_command uname

detect_platform

if [ -z "${HOME:-}" ] && [ -z "${SHEEPS_INSTALL_DIR:-}" ]; then
	fail 'HOME não definido; defina SHEEPS_INSTALL_DIR para escolher o destino'
fi

install_dir=${SHEEPS_INSTALL_DIR:-${HOME}/.local/bin}
# shellcheck disable=SC2088 # o valor vem literal de uma variável de ambiente.
case $install_dir in
	'~')
		[ -n "${HOME:-}" ] || fail 'HOME não definido; não é possível expandir ~'
		install_dir=$HOME
		;;
	'~/'*)
		[ -n "${HOME:-}" ] || fail 'HOME não definido; não é possível expandir ~'
		install_dir="${HOME}/${install_dir#\~/}"
		;;
esac
[ -n "$install_dir" ] || fail 'destino de instalação vazio'

release_base=${SHEEPS_RELEASE_BASE_URL:-$SHEEPS_DEFAULT_BASE_URL}
release_base=${release_base%/}
case $release_base in
	https://?*) ;;
	*) fail 'SHEEPS_RELEASE_BASE_URL precisa começar com https://' ;;
esac

requested_version=''
if [ -n "${SHEEPS_VERSION:-}" ]; then
	requested_version=$(normalize_version "$SHEEPS_VERSION")
	case $requested_version in
		*[!0-9A-Za-z._+-]*|*..*)
			fail "SHEEPS_VERSION inválida: $SHEEPS_VERSION"
			;;
	esac
	[ -n "$requested_version" ] || fail 'SHEEPS_VERSION vazia'
fi

if [ -n "$requested_version" ]; then
	release_url="${release_base}/download/v${requested_version}"
	release_label="v${requested_version}"
else
	release_url="${release_base}/latest/download"
	release_label='latest'
fi

manifest_url="${release_url}/${SHEEPS_MANIFEST_NAME}"
asset_url="${release_url}/${asset}"

printf 'sheeps installer %s\n' "$SHEEPS_INSTALLER_VERSION"
printf 'sistema: %s\n' "$os"
printf 'arquitetura: %s\n' "$arch"
printf 'alvo: %s\n' "$target"
printf 'release: %s\n' "$release_label"
printf 'destino: %s\n' "$install_dir/$SHEEPS_BINARY_NAME"

if [ "$dry_run" -eq 1 ]; then
	printf 'manifesto: %s\n' "$manifest_url"
	printf 'artefato: %s\n' "$asset_url"
	printf 'dry-run: nada foi baixado nem instalado\n'
	exit 0
fi

need_command curl
need_command tar
need_command mktemp

if [ -e "$install_dir" ] && [ ! -d "$install_dir" ]; then
	fail "destino não é um diretório: $install_dir"
fi

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/sheeps-install.XXXXXX") || fail 'não foi possível criar diretório temporário'
trap cleanup 0
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

if ! mkdir -p "$install_dir" 2>"$tmp_dir/mkdir.err"; then
	mkdir_detail=$(tr '\n' ' ' <"$tmp_dir/mkdir.err" 2>/dev/null | cut -c 1-300 || true)
	fail "não foi possível criar $install_dir${mkdir_detail:+ - $mkdir_detail}"
fi
if [ ! -w "$install_dir" ]; then
	fail "sem permissão de escrita em $install_dir; defina SHEEPS_INSTALL_DIR ou crie o diretório você mesmo (o instalador não usa sudo)"
fi

manifest_path="$tmp_dir/$SHEEPS_MANIFEST_NAME"
archive_path="$tmp_dir/$asset"

fetch "$manifest_url" "$manifest_path" 'manifesto'
read_manifest "$manifest_path" "$asset"

if [ -n "$requested_version" ] && [ "$(normalize_version "$manifest_version")" != "$requested_version" ]; then
	fail "manifesto declara versão $manifest_version, mas foi solicitada $requested_version"
fi

fetch "$asset_url" "$archive_path" "$asset"

printf 'verificando sha256 de %s\n' "$asset"
actual_hash=$(sha256_of "$archive_path")
actual_hash=$(printf '%s' "$actual_hash" | tr '[:upper:]' '[:lower:]')
if [ "$actual_hash" != "$manifest_hash" ]; then
	printf 'erro: checksum sha256 não confere para %s\n' "$asset" >&2
	printf 'esperado: %s\n' "$manifest_hash" >&2
	printf 'obtido:   %s\n' "$actual_hash" >&2
	printf 'nada foi instalado\n' >&2
	exit 1
fi

extract_dir="$tmp_dir/extract"
mkdir "$extract_dir" || fail 'não foi possível criar diretório de extração'
if ! tar -xzf "$archive_path" -C "$extract_dir" "$SHEEPS_BINARY_NAME" 2>"$tmp_dir/tar.err"; then
	tar_detail=$(tr '\n' ' ' <"$tmp_dir/tar.err" 2>/dev/null | cut -c 1-300 || true)
	fail "falha ao extrair $asset${tar_detail:+ - $tar_detail}"
fi
if [ -L "$extract_dir/$SHEEPS_BINARY_NAME" ] || [ ! -f "$extract_dir/$SHEEPS_BINARY_NAME" ]; then
	fail "$asset não contém o binário $SHEEPS_BINARY_NAME como arquivo regular"
fi

# prepara no mesmo sistema de arquivos do destino para que mv seja atômico.
stage_dir=$(mktemp -d "$install_dir/.sheeps-install.XXXXXX") || fail "não foi possível criar área temporária em $install_dir"
if ! cp "$extract_dir/$SHEEPS_BINARY_NAME" "$stage_dir/$SHEEPS_BINARY_NAME"; then
	fail 'não foi possível copiar o binário para a área de instalação'
fi
chmod 755 "$stage_dir/$SHEEPS_BINARY_NAME" || fail 'não foi possível ajustar a permissão do binário'

printf 'instalando em %s\n' "$install_dir/$SHEEPS_BINARY_NAME"
if ! mv -f "$stage_dir/$SHEEPS_BINARY_NAME" "$install_dir/$SHEEPS_BINARY_NAME"; then
	fail "não foi possível mover o binário para $install_dir/$SHEEPS_BINARY_NAME"
fi
rmdir "$stage_dir" 2>/dev/null || true
stage_dir=''

printf 'instalado sheeps %s em %s\n' "$manifest_version" "$install_dir/$SHEEPS_BINARY_NAME"

case ":${PATH:-}:" in
	*":$install_dir:"*) ;;
	*)
		printf 'aviso: %s não está no path do shell\n' "$install_dir"
		printf "adicione com: export PATH=\"%s:\$PATH\"\n" "$install_dir"
		;;
esac
