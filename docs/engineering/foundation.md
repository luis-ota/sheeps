# Fundacao de engenharia do Sheeps

**Status:** recomendacao de pesquisa, nao aprovada.  
**Data:** 24/11/2026  
**Escopo:** stack, arquitetura de processo, persistencia, distribuicao, qualidade e estrutura do repositorio. Nenhum codigo foi criado.

## 1. Recomendacao executiva

**Stack recomendada:** Rust para CLI e coordenador; `herdr-core`/`hc` como runtime externo; SQLite local para estado; plugins executaveis fora do processo; Bun/TypeScript apenas para plugins e tooling auxiliar.

- **Nao forkizar nem embutir `herdr-core`.** Construir um wrapper especializado, com uma camada `HerdrPort` isolada.
- **Rust + Clap + Tokio + rusqlite**, em um Cargo workspace pequeno.
- **Transporte hibrido:** JSON-RPC local para controle e eventos; CLI `hc` para attach interativo, diagnosticos e operacoes interativas de maquina.
- **Um coordenador single-writer por rebanho**, com SQLite WAL, outbox e reconciliacao.
- **Configuracao TOML**, estrita e versionada.
- **Segredos por referencia**, resolvidos no keyring do sistema; nunca no SQLite, repositorio ou logs.
- **Extensibilidade por subprocessos**, com protocolo JSONL versionado.
- **Distribuicao com cargo-dist**, mais um manifesto de atualizacao **assinado**; nao depender apenas de SHA-256.

Rust e a melhor escolha se o objetivo e um produto nativo, duravel e multiplataforma. **Go e a segunda opcao mais forte**, especialmente se a equipe for Go-first. TypeScript/Bun e excelente para velocidade de desenvolvimento e plugins, mas menos convincente como runtime principal deste produto.

## 2. O que a documentacao publica do Herdr permite

Adota-se a premissa de que “herdr.dev como core” significa **`herdr-core` (`hc`)**, nao o TUI `herdr`. Sao produtos relacionados, mas com APIs diferentes:

| Camada | Evidencia publica | Consequencia para o Sheeps |
|---|---|---|
| `herdr-core` / `hc` | Runtime aberto Apache-2.0; terminais persistentes; API OpenRPC; SSH; eventos; documentos | Base natural para um gerenciador headless |
| TUI `herdr` | Cliente rico, com workspaces, tabs, panes, agentes e plugins | Usar apenas se o requisito for integrar layouts/UI do Herdr |
| Fork do core | Possivel legalmente, mas exige manter PTY, holders, updates e compatibilidade | Nao recomendado |

Na data desta analise, o servico de releases do core publica **`hc 0.1.22`, geracao de protocolo 1**. O schema atual possui 36 metodos e esta explicitamente marcado como **preview, versao 0.x**. [1][2][4]

Fatos importantes:

- `hc schema` gera OpenRPC/JSON Schema a partir do binario instalado.
- O protocolo tem JSON-RPC 2.0 em modo linha e um modo framed para streams de terminal.
- Eventos possuem sequencia, heartbeat e recuperacao por snapshot quando ha `missed`.
- `doc.get`/`doc.set` oferece JSON persistente com versionamento otimista, limite de 1 MiB e conflitos detectaveis.
- Maquinas remotas usam SSH; o core local agrega terminais e eventos.
- Status semantico vem do programa via **OSC 7501**; o core nao adivinha estado lendo a tela.
- Atualizacoes do core preservam os holders, mas o manifest de release e verificado por SHA-256, **sem assinatura independente**. [3]

### Implicacoes diretas

1. Nao usar o schema do TUI como se fosse o do core.
2. Nao fazer scraping de tela para determinar sucesso.
3. Nao usar o estado interno do `hc` como banco de dados do Sheeps.
4. Nao prometer sandbox: quem acessa a API do core tem o acesso do usuario que executa o core.
5. Negociar capacidades em runtime, porque a API e preview e evolui rapidamente.
6. Preferir `argv` estruturado a `sh -c`: templates do `hc` usam shell e, no Windows, exigem `sh` no PATH. [5]

## 3. Comparativo de stacks

| Opcao | Pontos fortes | Custos e riscos | Veredito |
|---|---|---|---|
| **Rust** | Binario pequeno; bom desempenho; erros tipados; IPC Unix/named pipe maduro; ecossistema CLI forte; mesma linguagem do core | Compilacao mais lenta; curva de aprendizado; SQLite bundled exige build C; distribuicao Apple/Windows requer assinatura | **Recomendado** |
| **Go** | Cross-compilacao simples; binario estatico; concorrencia; Cobra/Viper maduros | SQLite exige `modernc.org/sqlite` ou CGO; binarios maiores; menos expressividade para maquinas de estado complexas | Melhor alternativa |
| **TypeScript + Bun** | Iteracao rapida; JSON natural; `Bun.sqlite`; executavel standalone; ecossistema de plugins | Binario maior; dependencia do modelo Bun; APIs especificas; mais atencao a named pipes, sinais e update | Bom para plugins; nao principal |
| **Fork/embed do core** | Controle total; elimina dependencia externa | Mantem PTY, holders, SSH, updater, compatibilidade e seguranca do Herdr | Nao recomendado |

Bun documenta compilacao standalone para Linux, macOS e Windows, inclusive cross-compilacao. [8] Isso torna a opcao viavel, mas nao elimina a necessidade de testes nativos nem resolve assinatura, permissoes e integracao com terminal.

Go tambem e tecnicamente solido: `GOOS`/`GOARCH` permitem cross-compilacao e Cobra oferece arvore de comandos, validacao e completions. [9] A escolha entre Rust e Go deve depender mais da equipe que de uma vantagem decisiva de performance.

### Stack Rust concreta

Baseline observado em 24/11/2026:

- `clap 4.6.9` + `clap_complete 4.6.12`
- `tokio 1.54.1`
- `rusqlite 0.43.0` com `bundled`
- `rusqlite_migration 2.9.0`
- `directories 6.0.0`
- `schemars 1.2.3`
- `secrecy 0.10.3`
- `keyring 4.2.0`, usando `keyring-core` e backends especificos

Essas versoes devem ser fixadas apos um spike; nao trate “latest” como contrato. [7][10][12]

### TUI stack concreta

Para a superficie interativa definida pelo usuario:

- `ratatui = "=0.30.2"` com feature `crossterm`;
- `crossterm = "=0.29.0"` com feature `events`;
- captura de mouse explicita com guard RAII;
- hit areas recalculadas a cada draw;
- normalizador de gestos separado do dominio;
- clique duplo implementado pela aplicacao, pois Crossterm nao fornece evento nativo;
- fallback truecolor -> 256 -> ANSI -> `NO_COLOR`.

Detalhes, armadilhas e fontes: [estudo tecnico de interacao](../research/tui-interaction.md).

Evitar OpenSSL como dependencia de runtime. O cliente HTTPS do updater deve usar **rustls**.

## 4. Arquitetura de processo recomendada

```text
sheeps CLI
   │
   ├── leitura de estado ───────────────► SQLite local
   │
   └── comandos/eventos ──► API local do coordenador
                                  │
                                  ├── Reconciler
                                  ├── Scheduler
                                  ├── Outbox
                                  ├── Policy/approvals
                                  ├── Plugin host
                                  │
                                  └── HerdrPort
                                         │
                                         ├── JSON-RPC local do hc
                                         └── hc attach / machine login
```

### Responsabilidades

**CLI**

- parsing, help, completions, JSON e renderizacao humana;
- nunca contem regra de reconciliacao;
- comandos de leitura podem abrir SQLite read-only;
- mutacoes passam pelo coordenador para preservar o modelo single-writer.

**Coordenador (`sheeps serve`)**

- dono unico do estado mutavel;
- assina eventos do Herdr, mantem cache observado e reconcilia o desejado;
- executa schedules, retries, limites e aprovacoes;
- grava outbox transacional;
- obtem lock exclusivo do diretorio de estado; uma segunda instancia falha claramente.

**HerdrPort**

- esconde JSON-RPC, sockets, nomes de maquinas e diferencas de versao;
- expoe operacoes de dominio: `spawn`, `send`, `read`, `wait`, `stop`, `subscribe`;
- mantem fallback CLI para compatibilidade e debugging.

**SQLite**

- fonte da verdade para desejos, especificacoes, runs, historico, artefatos e auditoria.

**Herdr**

- fonte da verdade para processos e terminais vivos.

### Por que um coordenador separado

O `hc` gerencia bem terminais, mas nao e um banco de filas, scheduler de bots ou motor de politicas. O Sheeps precisa de:

- estado desejado versus observado;
- retries idempotentes;
- limites de concorrencia;
- aprovacoes;
- historico de execucoes;
- atualizacao concorrente de configuracao.

Um coordenador pequeno e mais simples que transformar documentos do `hc` em um banco de dados.

Para v1, o ciclo de vida pode ser:

- `sheeps serve --foreground` manualmente ou dentro de um terminal `hc`;
- `sheeps up` inicia o coordenador quando necessario;
- servico nativo launchd/systemd/Windows Service so depois de testes de plataforma.

Se o coordenador cair, os bots continuam no `hc`; a autonomia pausa e e reconciliada quando ele volta.

## 5. CLI: contrato recomendado

> Este contrato usa `sheeps` como binario. A proposta de produto usa `sheep` no singular. A escolha ainda esta aberta; veja [questoes em aberto](../open-questions.md).

### Comandos principais

```bash
sheeps init
sheeps doctor --json

sheeps template list
sheeps spawn reviewer --name api-review --task "Revisar o diff atual"
sheeps run worker --task "Gerar relatorio" --wait

sheeps list --json
sheeps inspect api-review --json
sheeps logs api-review --follow
sheeps attach api-review
sheeps tell api-review "Considere tambem os testes"
sheeps stop api-review

sheeps events --follow --json
sheeps watch

sheeps config validate
sheeps config show --origin
sheeps secret set OPENAI_API_KEY

sheeps serve --foreground
sheeps completion bash|zsh|fish|powershell|elvish
sheeps update check
sheeps update apply
```

### Mapeamento para o Herdr

| Comando Sheeps | Operacao principal |
|---|---|
| `spawn` | `terminal.run` com `argv`, labels e `run_id` |
| `tell` | `terminal.send` |
| `logs` | `terminal.read` |
| `attach` | `hc attach`, herdando stdio |
| `stop` | interrupcao seguida de kill escalonado |
| `events` | `events.subscribe` |
| `inspect` | `terminal.get` + estado persistido |

### Regras de interface

- TTY: tabela humana. Pipe: JSON.
- `--json` sempre forca JSON.
- Erros com `code`, `message`, `hint`, `retryable` e `request_id`.
- Codigos sugeridos: `0` sucesso, `2` uso, `3` dependencia/incompatibilidade, `4` nao encontrado, `5` politica negada, `6` conflito, `130` interrompido.
- Sem prompt quando nao houver TTY.
- `--yes` obrigatorio para destrutivos em automacao.
- Respeitar `NO_COLOR`.
- Nao imprimir conteudo de terminal por padrao em `list`/`status`.
- `done` ou `idle` **nao significam sucesso**. Sucesso exige exit code, artefato validado ou politica explicita.

## 6. Persistencia e autonomia

### Modelo de dados inicial

```text
bots
runs
run_events
tasks
outbox
leases
artifacts
secret_refs
plugin_installs
settings
```

Campos importantes em `runs`:

- `run_id` ULID;
- `bot_id`;
- hash da especificacao;
- `core_id`, `machine_id`, endereco do terminal;
- estado desejado e observado;
- tentativa, timestamps, exit code e erro;
- chave de idempotencia.

### SQLite

- WAL, `foreign_keys=ON`, `busy_timeout`.
- `synchronous=FULL` para simplificar durabilidade da outbox.
- Migrations atomicas com `user_version`.
- Um writer por rebanho.
- Backup pela API de backup do SQLite; nunca copiar apenas o arquivo principal separado do WAL.
- WAL nao funciona em filesystem de rede. [11]

A documentacao atual do SQLite registra um bug de WAL-reset corrigido na versao **3.51.3**. Exija SQLite bundled igual ou superior e verifique a versao em CI. [11]

### Fonte da verdade

| Dado | Autoridade |
|---|---|
| Processo/terminal vivo | `hc` |
| Especificacao desejada | Arquivos TOML + SQLite |
| Historico e politicas | SQLite |
| Segredos | Keyring do SO |
| Coordenacao pequena entre agentes | `hc doc.*`, opcional |

### Reconciliacao

1. Assinar eventos antes de ler snapshot.
2. Reconhecer `core_id` e resetar cursor quando o core reiniciar.
3. Em `missed`, descartar cache e reconciliar com snapshot.
4. Nunca repetir automaticamente uma acao apos timeout sem inspecionar o terminal.
5. Usar labels `sheeps.herd`, `sheeps.bot`, `sheeps.run`; nao inferir propriedade por nome.
6. Persistir IDs permanentes do core e da maquina, nao apenas aliases locais.
7. Outbox oferece **at-least-once**; efeitos externos precisam de idempotencia.

`hc run --keep` recupera um programa perdido com um shell novo e **nunca repete o comando original**. Nao use isso como mecanismo de retry. [5]

### Multimaquina

- v1: um coordenador por rebanho; `hc` agrega maquinas via SSH.
- Nao distribuir SQLite WAL entre hosts.
- Se o coordenador estiver no notebook, autonomia remota para quando ele dorme.
- Para operacao 24/7, executar o coordenador em um host sempre ligado.
- Multiplos coordenadores para o mesmo rebanho exigem leases e fencing; evitar inicialmente.

## 7. Multiplataforma

A matriz inicial deve acompanhar o core:

- Linux x86_64 e aarch64;
- macOS x86_64 e aarch64;
- Windows x86_64.

Nao anunciar Windows ARM64 nativo enquanto o `hc` nao publicar esse alvo.

Decisoes:

- Unix domain socket no Unix; named pipe no Windows.
- `directories` para caminhos nativos.
- Nunca assumir `/tmp`, sinais POSIX ou `sh`.
- Passar comandos como `argv`.
- Delegar attach a `hc attach`.
- Testar caminhos com espacos, Unicode, CRLF, PowerShell e terminal sem TTY.
- Linux: preferir musl para o binario principal; oferecer glibc se houver demanda.
- macOS: assinatura Developer ID e notarizacao.
- Windows: Authenticode.

## 8. Configuracao

### Layout

- Global: `$XDG_CONFIG_HOME/sheeps/config.toml` no Linux; caminhos nativos via `directories` no macOS/Windows.
- Estado: `$XDG_STATE_HOME/sheeps/<herd>/state.sqlite3`.
- Runtime: socket/pipe privado por rebanho.
- Projeto: `sheeps.toml`, `bots/*.toml`, `prompts/*.md`.

### Precedencia

```text
CLI > ambiente > projeto > configuracao global > defaults
```

Regras:

- `schema_version` obrigatorio.
- `deny_unknown_fields`.
- Validacao sem efeitos colaterais.
- JSON Schema gerado dos tipos Rust.
- `config show --origin` mostra a origem de cada valor, sem segredos.
- Sem includes remotos no v1.
- Segredos nunca ficam em TOML; apenas referencias.

Exemplo conceitual:

```toml
schema_version = 1

[herdr]
session = "default"
minimum_core_version = "0.1.22"

[coordinator]
max_concurrent_bots = 8
restart_backoff_seconds = [5, 15, 60]

[secrets]
provider = "system-keyring"

[updates]
channel = "stable"
```

## 9. Extensibilidade

### Alternativas

1. **Adaptadores compilados no Rust:** seguros e rapidos, mas exigem release.
2. **Bibliotecas dinamicas:** flexiveis, porem ABI fragil e codigo inseguro no processo.
3. **Subprocessos com protocolo versionado:** isolamento de crash, linguagem livre e atualizacao independente.

**Recomendacao: subprocessos.** O proprio Herdr TUI ja adota plugins executaveis fora do processo e declara que a linguagem de implementacao pertence ao plugin. [6]

### Protocolo inicial

- manifesto `sheeps-plugin.toml`;
- JSONL em stdin/stdout, uma requisicao por invocacao;
- operacoes `describe` e `handle_event`;
- timeout, limite de saida e codigos de erro estaveis;
- plugins desabilitados por padrao;
- instalacao com allowlist e digest;
- Bun/TypeScript para SDK e exemplos.

Templates do `hc` podem ser importados, mas sao comandos de shell e instrucoes; **nao sao isolamento nem sistema de permissoes**. [5]

Capacidades declarativas sao guardrails, nao sandbox. Um plugin malicioso ainda executa com o usuario do Sheeps.

## 10. Segredos e seguranca

O documento de seguranca do `hc` e explicito: o core executa comandos com a conta do usuario, nao e sandbox nem permission broker; sessoes `HC_SESSION` nao sao fronteiras de seguranca; o estado nao e criptografado e pode conter segredos em telas e historicos. [3]

### Politica do Sheeps

- referencias como `secret://OPENAI_API_KEY`;
- `keyring-core` com Keychain, Credential Manager e Secret Service;
- sem fallback silencioso para arquivo texto;
- headless: variavel de ambiente apenas como opt-in explicito;
- `SecretString`/`secrecy` e zeroizacao;
- redacao em logs, erros, eventos e artefatos;
- diretorios `0700` e arquivos `0600` no Unix; ACL restrita ao usuario no Windows;
- historico de terminal desabilitado por padrao;
- nenhuma telemetria por padrao;
- nenhum segredo em argv;
- comandos shell apenas com opt-in e aviso.

### Limite inevitavel

Depois que um segredo e injetado no ambiente de um bot, o bot pode le-lo. Para bots nao confiaveis:

- usuario OS separado;
- container ou VM;
- core/sessao dedicados;
- credenciais minimas por host.

`HC_SESSION` isolado nao substitui essas barreiras.

## 11. Atualizacao e distribuicao

### Dependencia do core

Recomenda-se **nao embutir `hc` inicialmente**:

- `sheeps doctor` verifica versao, geracao, metodos e features;
- suporte inicial explicito para `0.1.22` e para a versao mais recente testada no release;
- geracao de protocolo diferente e erro;
- metodos opcionos sao detectados em runtime;
- atualizacao do core continua sendo `hc update`, sob controle do usuario.

Um bundle offline assinado pelo Sheeps pode ser oferecido depois. Nesse caso, o hash do `hc` incluido passa a ser coberto pela assinatura do Sheeps, mas e preciso preservar licencas e assinaturas nativas.

### Atualizacao do Sheeps

`cargo-dist` gera artefatos, installers, checksums, SBOM e attestations, mas o updater padrao e experimental e a documentacao nao estabelece assinatura independente como requisito. [13]

Recomendacao:

1. manifesto canonico com versao, alvo, URL, SHA-256, requisitos de core e timestamp;
2. assinatura **minisign/Ed25519**, com chave publica embutida;
3. verificacao antes de baixar e depois do download;
4. anti-rollback por versao e timestamp;
5. troca atomica, backup do binario anterior e rollback;
6. downgrade apenas explicito;
7. instalacoes via Homebrew/Scoop/etc. desativam self-update.

GitHub Artifact Attestations/Sigstore complementam com proveniencia e transparency log, mas nao garantem que o artefato seja seguro. [14]

### Canais

Fase inicial:

- GitHub Releases;
- installer shell e PowerShell;
- binarios Linux musl;
- macOS assinado/notarizado;
- Windows assinado;
- checksums, assinatura, SBOM e attestations.

Depois: Homebrew, Scoop/winget, Nix/AUR conforme demanda.

## 12. Qualidade, testes e observabilidade

### Testes obrigatorios

- unitarios para maquina de estados, politicas e reconciliacao;
- property tests para idempotencia e convergencia;
- contrato com `hc 0.1.22` real em diretorios XDG temporarios;
- fixtures JSON-RPC para respostas futuras e campos desconhecidos;
- simulacao de `missed`, reinicio do core, reconexao SSH e queda do coordenador;
- crash tests em cada fase da outbox;
- testes de disco cheio, permissoes e corrupcao de SQLite;
- fuzzing do parser JSONL e da configuracao;
- testes de que segredos nao aparecem em logs;
- snapshot tests de help, erros e JSON;
- smoke nativo em Linux, macOS e Windows.

Ferramentas:

- `cargo nextest`;
- `clippy -D warnings`;
- `cargo deny`;
- `cargo audit`;
- `cargo fuzz`;
- `trycmd`/`snapbox`;
- `cargo mutants` opcional para o reconciler. [15]

### Metas iniciais, nao fatos

- `sheeps list --json` com p95 abaixo de 150 ms, excluindo cold start do core.
- Reconciliacao de 100 bots em menos de 1 segundo.
- Nenhuma perda silenciosa de evento.
- Nenhum retry cego apos timeout.
- Nenhum segredo em persistencia propria.

### Observabilidade

- `tracing` estruturado.
- Logs locais com rotacao.
- Eventos de dominio persistidos.
- `doctor --json` com versoes, paths, permissoes e capacidades.
- Metricas somente se houver modo servico; sem envio externo por padrao.

## 13. Arvore de diretorios proposta

```text
sheeps/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── deny.toml
├── justfile
├── dist-workspace.toml
├── README.md
├── LICENSE-APACHE-2.0
├── NOTICE
├── crates/
│   ├── sheeps/
│   │   └── src/
│   │       ├── main.rs
│   │       ├── cli/
│   │       ├── commands/
│   │       ├── render/
│   │       └── service.rs
│   ├── sheeps-core/
│   │   └── src/
│   │       ├── model/
│   │       ├── reconcile/
│   │       ├── scheduler/
│   │       ├── policy/
│   │       ├── events/
│   │       ├── plugin/
│   │       └── error.rs
│   ├── sheeps-herdr/
│   │   └── src/
│   │       ├── client.rs
│   │       ├── transport/
│   │       ├── rpc/
│   │       ├── schema/
│   │       └── capabilities.rs
│   └── sheeps-store/
│       └── src/
│           ├── lib.rs
│           ├── migrations/
│           ├── repositories/
│           └── backup.rs
├── schemas/
│   ├── config.schema.json
│   ├── bot.schema.json
│   └── plugin.schema.json
├── templates/
│   ├── worker.md
│   └── reviewer.md
├── extensions/
│   └── hello-world/
├── tests/
│   ├── contract/
│   ├── e2e/
│   └── fixtures/herdr/0.1.22/
├── docs/
│   ├── adr/
│   ├── architecture.md
│   ├── cli.md
│   ├── security.md
│   └── compatibility.md
├── scripts/
└── .github/
    └── workflows/
        ├── ci.yml
        ├── compatibility.yml
        ├── security.yml
        └── release.yml
```

`sheeps-core` nao deve depender de `sheeps-herdr` nem de `sheeps-store`; o composition root fica no binario.

## 14. ADRs iniciais propostos

| ADR | Decisao proposta | Alternativa rejeitada |
|---|---|---|
| 001 | Integrar com `herdr-core`/`hc` | Fork do core ou acoplamento ao TUI |
| 002 | Rust para CLI e coordenador | Go ou TypeScript/Bun |
| 003 | RPC no caminho quente; CLI para attach e operacoes interativas | Somente CLI ou implementar terminal framed |
| 004 | SQLite WAL como estado proprio | Usar `hc` documents ou Postgres |
| 005 | Um coordenador single-writer por rebanho | Multiplos writers/distribuidos |
| 006 | TOML estrito + JSON Schema | YAML ou configuracao imperativa |
| 007 | Plugins subprocess JSONL | Shared libraries ou plugins compilados |
| 008 | Segredos por referencia no keyring | Arquivo `.env` persistente |
| 009 | Release assinado; core como dependencia separada | Auto-update baseado so em checksum |
| 010 | Compatibilidade por geracao, metodos e matriz testada | Confiar em semver 0.x |
| 011 | CI normal em `instabox-medium` | `ubuntu-latest` |
| 012 | Excecao nativa so para assinatura/smoke macOS/Windows | Fingir que runner Linux testa esses SOs |
| 013 | Ratatui 0.30.2 + Crossterm 0.29.0 para a TUI | Outro framework TUI ou captura de mouse ad hoc |

Cada ADR deve registrar contexto, decisao, alternativas, consequencias, data e condicao de revisao. Veja o [indice de decisoes](../decisions/README.md).

## 15. Pipelines e comandos

### CI normal

Todos os jobs devem usar `runs-on: instabox-medium`, conforme a regra pessoal e a documentacao do InstaBox. O plano free aceita apenas esse tamanho. [16]

Jobs:

1. **quality**
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo nextest run --workspace --all-features
   cargo test --doc --workspace
   ```

2. **supply-chain**
   ```bash
   cargo deny check advisories bans licenses sources
   cargo audit
   ```

3. **contract**
   - instalar fixture `hc 0.1.22`;
   - criar `HOME`, XDG e sessao scratch;
   - validar schema, eventos, reconciliacao e attach delegado.

4. **cross-check**
   - compilar/checar alvos adicionais quando os toolchains permitirem;
   - nao considerar `cargo check` equivalente a teste nativo.

5. **release-dry-run**
   - `cargo dist plan`;
   - gerar instaladores e artefatos sem publicar;
   - validar checksums, assinatura, SBOM e smoke Linux.

### Release

- tag `v*`;
- build e publicacao em rascunho;
- assinatura do manifesto e dos artefatos;
- GitHub attestations;
- smoke em ambiente limpo;
- aprovacao manual antes de promover.

### Limitacao importante do runner

`instabox-medium` e Ubuntu. Ele nao executa macOS ou Windows nativamente. Ha duas opcoes:

1. **Manter a regra estrita:** cross-compilar e testar macOS/Windows manualmente; nao declarar suporte estavel ate isso acontecer.
2. **Aprovar uma excecao pequena:** jobs `macos-latest`/`windows-latest` apenas para assinatura, notarizacao e smoke nativo.

Recomendacao: opcao 2 para releases, mantendo **todo CI de PR no InstaBox**. Como envolve a regra de custo zero, a excecao precisa de aprovacao explicita.

Para um CLI local, nao ha motivo de publicar imagem GHCR nem usar Coolify. O canal correto e GitHub Releases e pacotes.

### Comandos de desenvolvimento

```bash
just check
just test
just contract
just compat
just fuzz-smoke
just release-check

cargo run -p sheeps -- doctor --json
cargo run -p sheeps -- config validate
cargo run -p sheeps -- completion zsh
```

## 16. Riscos que devem virar gates

- **API preview do core:** se a geracao 2 aparecer, o adapter precisa de trabalho explicito.
- **Status ausente:** agentes sem OSC 7501 ficam `unknown`; nao trate silencio como sucesso.
- **Efeitos externos:** exactly-once e impossivel; toda acao relevante precisa de idempotencia.
- **Bots nao confiaveis:** sem sandbox externo, o keyring nao protege o segredo do bot.
- **Apple/Windows:** sem assinatura e smoke nativo, a distribuicao deve ser marcada como preview.
- **Dependencia do core:** se a instalacao do `hc` tornar o produto dificil de adotar, reavaliar um bundle assinado.

## 17. Fontes

Todas acessadas em **24/11/2026**, salvo indicacao:

1. Herdr Core, README e pagina do produto: <https://herdr.dev/core> — <https://github.com/herdrdev/herdr-core>
2. API do core e schema OpenRPC: <https://github.com/herdrdev/herdr-core/blob/master/schema/README.md> — <https://raw.githubusercontent.com/herdrdev/herdr-core/master/schema/hc.openrpc.json>
3. Seguranca do core: <https://github.com/herdrdev/herdr-core/blob/master/docs/security.md>
4. Changelog `0.1.22`, publicado em **22/11/2026**, e manifest atual: <https://raw.githubusercontent.com/herdrdev/herdr-core/master/CHANGELOG.md> — <https://releases.herdr.dev/core/latest.json>
5. Comandos, templates e maquinas: <https://raw.githubusercontent.com/herdrdev/herdr-core/master/docs/commands.md> — <https://raw.githubusercontent.com/herdrdev/herdr-core/master/docs/templates.md> — <https://raw.githubusercontent.com/herdrdev/herdr-core/master/docs/machines.md>
6. Herdr TUI `v0.9.5`, publicado em **14/10/2026**: <https://github.com/herdrdev/herdr/releases/tag/v0.9.5> — <https://herdr.dev/docs/socket-api> — <https://herdr.dev/docs/session-state>
7. Clap `4.6.9`, docs de **20/11/2026**: <https://docs.rs/clap/4.6.9/clap/>; Clap Complete `4.6.12`: <https://docs.rs/clap_complete/4.6.12/clap_complete/>
8. Bun, documentacao de executaveis na tag `v1.4.2`: <https://github.com/oven-sh/bun/blob/bun-v1.4.2/docs/bundler/executables.mdx>
9. Cobra e cross-compilacao Go: <https://cobra.dev/> — <https://go.dev/doc/install/source#environment>
10. Rusqlite `0.43.0`, docs de **15/11/2026**: <https://docs.rs/rusqlite/0.43.0/rusqlite/>; migrations `2.9.0`: <https://docs.rs/rusqlite_migration/2.9.0/rusqlite_migration/>
11. SQLite WAL, atualizado em **25/08/2026**: <https://www.sqlite.org/wal.html>
12. Diretorios, Tokio, keyring, secrecy e schemars: <https://docs.rs/directories/6.0.0/directories/> — <https://docs.rs/tokio/1.54.1/tokio/> — <https://docs.rs/keyring/4.2.0/keyring/> — <https://docs.rs/secrecy/0.10.3/secrecy/> — <https://docs.rs/schemars/1.2.3/schemars/>
13. cargo-dist `0.33.1`, release de **21/10/2026**, checksums, updater e attestations: <https://github.com/axodotdev/cargo-dist/releases/tag/v0.33.1> — <https://axodotdev.github.io/cargo-dist/book/artifacts/checksums.html> — <https://axodotdev.github.io/cargo-dist/book/installers/updater.html>
14. GitHub Artifact Attestations e modelo de seguranca Sigstore: <https://docs.github.com/en/actions/concepts/security/artifact-attestations> — <https://docs.sigstore.dev/about/security/>
15. cargo-deny e cargo-nextest: <https://embarkstudios.github.io/cargo-deny/> — <https://nexte.st>
16. InstaBox CI: <https://instabox.sh/docs/ci>; regra local correspondente: `~/.agents/INFRA.md`, estado de **15/11/2026**.
