# Instalação e artefatos de release

**Estado:** rascunho. O instalador e o workflow de release existem, mas nenhuma
release foi publicada. Até a primeira publicação, o comando `curl ... | sh`
retorna 404 no download do manifesto.

Este documento fixa o contrato entre três partes:

1. o workflow de release, que publica os artefatos;
2. o `install.sh`, que baixa, confere e instala;
3. o usuário, que executa um comando ou define variáveis de ambiente.

## Uso

```bash
curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh | sh
```

O instalador não usa `sudo`, não altera arquivos de shell e não executa o
binário baixado. Ele apenas grava `sheeps` em `${SHEEPS_INSTALL_DIR:-$HOME/.local/bin}`.

### Opções

| Opção | Efeito |
|---|---|
| `-h`, `--help` | mostra a ajuda e sai com 0 |
| `-v`, `--version` | mostra a versão do instalador e sai com 0 |
| `--dry-run` | mostra sistema, alvo, URLs e destino sem rede nem escrita |

`--version` mostra a versão do **instalador**, não a versão do Sheeps. Para
escolher a versão do binário, use `SHEEPS_VERSION`.

### Variáveis

| Variável | Padrão | Efeito |
|---|---|---|
| `SHEEPS_INSTALL_DIR` | `$HOME/.local/bin` | diretório do binário; é criado se não existir |
| `SHEEPS_VERSION` | última release | fixa uma release; aceita `0.1.0` ou `v0.1.0` |
| `SHEEPS_RELEASE_BASE_URL` | GitHub oficial | base alternativa (espelho); precisa ser `https://` |

Exemplos:

```bash
# instalar uma versão específica em outro diretório
curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh |
  SHEEPS_VERSION=0.1.0 SHEEPS_INSTALL_DIR="$HOME/bin" sh

# ver o plano sem tocar na rede
sh install.sh --dry-run
```

O valor de `SHEEPS_VERSION` é validado antes de montar a URL. Barras, `..` e
outros caracteres fora de `A-Z a-z 0-9 . _ + -` são rejeitados.

## Plataformas

| `uname -s` | `uname -m` | alvo | arquivo |
|---|---|---|---|
| `Linux` | `x86_64` ou `amd64` | `x86_64-unknown-linux-musl` | `sheeps-x86_64-unknown-linux-musl.tar.gz` |
| `Linux` | `aarch64` ou `arm64` | `aarch64-unknown-linux-musl` | `sheeps-aarch64-unknown-linux-musl.tar.gz` |
| `Darwin` | `x86_64` ou `amd64` | `x86_64-apple-darwin` | `sheeps-x86_64-apple-darwin.tar.gz` |
| `Darwin` | `aarch64` ou `arm64` | `aarch64-apple-darwin` | `sheeps-aarch64-apple-darwin.tar.gz` |

Qualquer outro sistema ou arquitetura falha com mensagem explícita antes de
qualquer download.

## Estrutura esperada da release

Uma release `v0.1.0` deve ter estes assets:

```text
v0.1.0
├── sheeps-manifest.txt
├── sheeps-x86_64-unknown-linux-musl.tar.gz
├── sheeps-aarch64-unknown-linux-musl.tar.gz
├── sheeps-x86_64-apple-darwin.tar.gz
└── sheeps-aarch64-apple-darwin.tar.gz
```

Cada `.tar.gz` deve conter o binário `sheeps` na raiz:

```text
sheeps
```

Outros arquivos no arquivo compactado são ignorados pelo instalador e nunca
executados. O instalador exige que `sheeps` seja um arquivo regular; symlink,
diretório ou ausência do binário falham.

Nesta fase o workflow publica apenas os dois alvos Linux. Os nomes dos assets
macOS já estão definidos para que a aprovação de um runner nativo (ADR 012)
não exija mudança no instalador.

### Manifesto

`sheeps-manifest.txt` usa o formato de `sha256sum`, com um comentário de versão:

```text
# sheeps release manifest v1
# version: 0.1.0
4f7d…  sheeps-x86_64-unknown-linux-musl.tar.gz
9a2c…  sheeps-aarch64-unknown-linux-musl.tar.gz
1b8e…  sheeps-x86_64-apple-darwin.tar.gz
c03f…  sheeps-aarch64-apple-darwin.tar.gz
```

Regras do formato:

- `# version:` é obrigatório e usa a versão sem o prefixo `v`;
- cada linha de checksum tem 64 caracteres hexadecimais, dois espaços e o nome
  exato do asset;
- o instalador procura a linha do alvo detectado e exige exatamente esse nome;
- linhas `#` e vazias são ignoradas;
- o manifesto é baixado primeiro e o asset depois.

O manifesto também pode ser conferido manualmente:

```bash
sha256sum -c sheeps-manifest.txt
```

## URLs de download

Sem `SHEEPS_VERSION`, o instalador usa o alias `latest` do GitHub:

```text
https://github.com/luis-ota/sheeps/releases/latest/download/sheeps-manifest.txt
https://github.com/luis-ota/sheeps/releases/latest/download/sheeps-<alvo>.tar.gz
```

Com `SHEEPS_VERSION=0.1.0`:

```text
https://github.com/luis-ota/sheeps/releases/download/v0.1.0/sheeps-manifest.txt
https://github.com/luis-ota/sheeps/releases/download/v0.1.0/sheeps-<alvo>.tar.gz
```

Todas as requisições usam `curl -fsSL --proto '=https' --tlsv1.2`. Falha de
rede, 404, TLS ou resposta vazia abortam a instalação.

## Ordem de execução

1. interpreta as flags;
2. exige `uname`, detecta sistema e arquitetura;
3. resolve destino, versão e URLs;
4. em `--dry-run`, imprime o plano e para;
5. exige `curl`, `tar` e `mktemp`;
6. cria ou valida `${SHEEPS_INSTALL_DIR}` e confere escrita;
7. baixa o manifesto para um diretório temporário;
8. valida versão, existência do alvo e formato do checksum;
9. baixa o `.tar.gz`;
10. calcula o SHA-256 com `sha256sum`, `shasum -a 256` ou `openssl`;
11. compara com o manifesto e aborta antes de extrair se divergir;
12. extrai em diretório temporário e troca para o destino.

A troca final acontece em duas etapas:

```text
$SHEEPS_INSTALL_DIR/.sheeps-install.XXXXXX/sheeps  ->  mv  ->  $SHEEPS_INSTALL_DIR/sheeps
```

A área de preparação fica no mesmo sistema de arquivos do destino, então o
`mv` é um `rename` atômico. Se a extração, o checksum ou a cópia falharem, o
binário anterior permanece intacto. Armadilhas de `EXIT`, `HUP`, `INT` e `TERM`
removem as áreas temporárias.

## Falhas esperadas

| Situação | Mensagem inicial | Saída |
|---|---|---|
| sistema não suportado | `erro: sistema operacional não suportado` | 1 |
| arquitetura não suportada | `erro: arquitetura não suportada` | 1 |
| `HOME` ausente sem destino | `erro: HOME não definido` | 1 |
| versão malformada | `erro: SHEEPS_VERSION inválida` | 1 |
| base sem HTTPS | `erro: SHEEPS_RELEASE_BASE_URL precisa começar com https://` | 1 |
| rede, TLS ou 404 | `erro: falha de rede ao baixar ...` | 1 |
| manifesto sem a versão | `erro: manifesto inválido: versão ausente` | 1 |
| manifesto sem o alvo | `erro: manifesto não contém checksum para ...` | 1 |
| hash malformado | `erro: manifesto inválido: checksum não é hexadecimal` | 1 |
| hash divergente | `erro: checksum sha256 não confere` | 1 |
| tar inválido | `erro: falha ao extrair ...` | 1 |
| binário ausente ou symlink | `erro: ... não contém o binário sheeps como arquivo regular` | 1 |
| destino sem escrita | `erro: sem permissão de escrita em ...` | 1 |
| flag desconhecida | `erro: opção desconhecida` | 2 |

O instalador nunca chama `sudo`. Quando o destino não é gravável, a saída
instrui a escolher outro `SHEEPS_INSTALL_DIR` ou criar o diretório.

## Limite de segurança

O SHA-256 garante que o arquivo baixado corresponde ao manifesto. Ele **não**
prova sozinho a origem do manifesto. O manifesto e o asset vêm do mesmo
servidor HTTPS, então um comprometimento da release ou do domínio pode trocar
os dois.

O desenho alvo do projeto (ADR 009 e fundação de engenharia §11) pede
assinatura Ed25519/minisign, verificação antes e depois do download,
anti-rollback e SBOM/attestations. Nada disso está implementado neste
rascunho. Antes do primeiro release público, a assinatura precisa ser
adicionada ao manifesto e verificada pelo instalador.

O instalador:

- não executa `sheeps`, scripts de post-install, hooks ou qualquer arquivo do
  `.tar.gz`;
- não lê `stdin` além do próprio script;
- não grava configuração, estado, telemetria ou arquivos de shell;
- não usa privilégios elevados.

## Testes

```bash
sh tests/install/run.sh
```

O harness não acessa a rede e não precisa de Rust. Ele cria um `PATH` isolado
com mocks de `uname`, `curl`, `tar` e `sudo`, além de fixtures locais para o
manifesto e os assets. O mock de `tar` copia um payload que grava um marcador
se for executado; o teste confirma que o marcador não aparece.

Cobertura atual (25 casos):

- ajuda, versão e flag desconhecida;
- `--dry-run` em Linux/x86_64 e Darwin/aarch64, sem rede nem escrita;
- instalação Linux/x86_64 e Darwin/aarch64;
- destino padrão `$HOME/.local/bin`, `HOME` ausente e expansão de `~/`;
- SO e arquitetura não suportados;
- checksum divergente, manifesto sem o alvo e hash malformado;
- falha de rede no manifesto;
- versão fixada, divergência de versão e versão inválida;
- substituição atômica de binário existente e ausência de sobras temporárias;
- falha de `tar`, binário como symlink e layout sem `sheeps`;
- destino que é arquivo, em vez de diretório;
- ausência de chamadas a `sudo` e de execução do binário.

Os testes verificam também que todas as URLs registradas pelo mock de `curl`
começam com `https://` e que o manifesto é baixado antes do asset.

## Workflow de release (rascunho)

O arquivo [`.github/workflows/release.yml`](../../.github/workflows/release.yml)
é um rascunho e não foi executado. Ele dispara em tag `v*` ou por
`workflow_dispatch` e usa `runs-on: instabox-medium` em todos os jobs.

Etapas:

1. **installer-tests** — roda `sh tests/install/run.sh`;
2. **build** — matriz Linux `x86_64` e `aarch64` com `cross build`, empacota
   `sheeps` na raiz do `.tar.gz` e sobe cada arquivo como artifact;
3. **publish** — baixa os artifacts, gera `sheeps-manifest.txt` com
   `sha256sum`, roda um smoke Linux, gera attestation e cria uma release
   **draft** com `gh release create --draft`.

Pontos pendentes antes de usar:

- fixar versões de `cross`, Rust e actions;
- validar o smoke e as attestations no runner InstaBox;
- aprovar a exceção nativa para macOS (ADR 012); sem ela, apenas Linux é
  publicado e o instalador em macOS falha no download do asset;
- adicionar assinatura do manifesto antes de promover a release;
- promover a release manualmente, nunca no mesmo job que publica o draft.

O workflow não publica imagem GHCR nem usa Coolify: para um CLI local, o canal
é GitHub Releases.
