<p align="center">
  <img src="docs/assets/sheeps-banner.svg" width="100%" alt="Sheeps — terminal control plane for autonomous agent flocks">
</p>

<p align="center">
  <strong>Um plano de controle, no terminal, para times de agentes autônomos.</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/status-research-8BDDB5?style=for-the-badge" alt="Status: research">
  <img src="https://img.shields.io/badge/core-herdr--core-FFF6D6?style=for-the-badge" alt="Core: herdr-core">
  <img src="https://img.shields.io/badge/stack-Rust%20proposed-BEAAEB?style=for-the-badge" alt="Stack: Rust proposed">
  <img src="https://img.shields.io/badge/license-TBD-92A491?style=for-the-badge" alt="License: TBD">
</p>

> **Fase atual:** pesquisa e estrutura documental concluídas; esqueleto do workspace Rust criado, sem produto funcional. Decisões estruturais seguem pendentes. O capataz tem proposta de produto e arquitetura, com liberação recomendada em fases F0–F3.

---

## 🐑 O que é o Sheeps?

Sheeps é um projeto **terminal-first, local-first e policy-first** para conduzir pequenos rebanhos de agentes autônomos.

O [herdr-core](https://herdr.dev/core/) mantém os terminais e processos vivos. O Sheeps adiciona a camada de controle:

- identidade e papel de cada ovelha;
- pastos e cercas de permissão;
- missões reproduzíveis;
- aprovações humanas;
- memória versionável;
- custo, auditoria e prova do trabalho.

Na metáfora do projeto, os bots são **ovelhas** e quem conduz o trabalho é o **pastor**.

## ✨ Diferencial

| Dimensão | Sheeps |
|---|---|
| Interface | TUI profissional e interativa; CLI/JSON para automação |
| Execução | Local e SSH via `herdr-core` |
| Modelos | Agnóstico; usa CLIs, ACP e ferramentas escolhidas pelo usuário |
| Controle | Política explícita, aprovações auditáveis e isolamento real |
| Resultado | Contrato de saída com resumo, diff, logs e checks |
| Memória | Arquivos versionáveis e portáteis |
| Custo | Observável por bot, missão e execução |
| Nuvem | Opcional; não requisito para o MVP |

## 🧱 Arquitetura em uma imagem

```text
TUI / CLI / JSON
        │
        ▼
Control plane do Sheeps
bots · runs · filas · políticas · aprovações · memória · custo
        │
        ▼
HerdrPort
JSON-RPC · eventos · reconciliação · capacidades
        │
        ▼
herdr-core → holder → PTY → agente + processos filhos
        │
        ▼
Sandbox / VM / usuário dedicado / host remoto
```

> **Herdr executa. Sheeps decide, aprova e registra.**

## 🎯 MVP proposto

- [ ] TUI interativa com mouse e teclado
- [ ] Ovelhinhas coloridas com identidade e estado
- [ ] Um adapter de provider validado
- [ ] Um terminal Herdr por execução
- [ ] SQLite WAL com fila e outbox duráveis
- [ ] Política allow/deny e aprovação humana
- [ ] Artefatos, checks e trilha de auditoria
- [ ] Memória básica e templates de ovelhas
- [ ] Rotinas locais sem sobreposição
- [ ] Saída JSON para CI e automação

Nenhum item está aprovado como escopo final.

### Primeiro incremento depois do MVP: `capataz`

O `capataz` não é um tipo novo de entidade. É uma ovelha normal, criada pelo template oficial `capataz`, com slot fixo na TUI, ferramentas de administração e conversa própria. Ele executa ações de baixo risco e **propõe** o resto: nunca aprova portão, nunca amplia a própria cerca e nunca apaga dados sozinho. O nome padrão é `bento` e todo texto visível do sistema e nome de usuário, bot ou canal é minúsculo.

A entrega recomendada é incremental: **F0** sombra (só leitura e planos), **F1** ciclo de vida, **F2** configuração e canais, **F3** grants e confirmação dupla. Mutações amplas (`purge`, remover pasto, conceder grant, criar ovelha com cerca `act`) só são liberadas depois do gate de segurança e testes.

- [Onboarding e capataz](docs/product/onboarding-capataz.md)
- [Arquitetura do capataz](docs/architecture/capataz.md)

## 🗺️ Direção de pesquisa

| Etapa | Foco |
|---|---|
| **1. Runtime** | Provar `hc`, status, eventos, reconciliação e recuperação |
| **2. Produto** | Fechar personas, jornadas, comandos e escopo do MVP |
| **3. TUI** | Refinar sidebar, composer, detalhes, mouse e animação |
| **4. Segurança** | Validar isolamento, approvals e segredos |
| **5. Engenharia** | Confirmar stack, repositório, releases e compatibilidade |

## 📚 Documentação

| Documento | Conteúdo | Estado |
|---|---|---|
| [Síntese da pesquisa](docs/research/summary.md) | Conclusões e próximos passos | Consolidado |
| [Concorrentes](docs/research/competitors.md) | Mercado, lacunas e posicionamento | Consolidado |
| [herdr-core](docs/research/herdr-core.md) | Capacidades e limites do runtime | Consolidado |
| [Interação da TUI](docs/research/tui-interaction.md) | Mouse, teclado, resize e restore | Consolidado |
| [Padrões de UX](docs/research/tui-ux-patterns.md) | OpenCode e Herdr TUI | Consolidado |
| [Arquitetura alvo](docs/architecture/target.md) | Control plane, domínio e segurança | Proposta |
| [Produto e MVP](docs/product/mvp.md) | Jornadas, comandos e critérios | Proposta |
| [Direção da TUI](docs/product/tui-direction.md) | Visual, ovelhas, cores e animação | Requisito + estudo |
| [Onboarding e capataz](docs/product/onboarding-capataz.md) | Primeira execução, `bento`, permissões e fases | Proposta |
| [Arquitetura do capataz](docs/architecture/capataz.md) | Grants, intent, planos, auditoria e isolamento | Proposta |
| [Fundação de engenharia](docs/engineering/foundation.md) | Stack, repositório e qualidade | Proposta |
| [Instalação e releases](docs/engineering/install.md) | Instalador POSIX, manifesto e artefatos | Rascunho |
| [Questões em aberto](docs/open-questions.md) | Decisões que ainda dependem de validação | Em aberto |
| [ADRs](docs/decisions/README.md) | Processo e decisões propostas | Proposta |

## 🔐 Princípios

1. **Local-first:** estado e execução próximos do usuário.
2. **Agnóstico de modelo:** não prender o usuário a um provedor.
3. **Permissão antes de autonomia:** negar por padrão.
4. **Missão reproduzível:** entradas, passos, checkpoints e artefatos.
5. **Custo observável:** tokens, ferramentas, duração e resultado.
6. **Responsabilidade humana:** decisões críticas continuam com pessoas.
7. **Superfície em minúsculas:** todo texto visível e todo nome de usuário, bot ou canal é minúsculo; identificadores internos e valores opacos não mudam.

## 🚧 Fora de escopo nesta fase

- implementação do runtime, CLI, TUI ou servidor;
- treinamento ou hospedagem de modelos;
- clone de workspace de chat;
- marketplace genérico de bots;
- interface gráfica ou aplicativo mobile;
- promessa de sandbox completo ou segurança absoluta.

## 📦 Instalar (previsto)

> Ainda não há release publicada. O instalador e o workflow de release estão em
> rascunho; até a primeira publicação, o comando abaixo retorna 404. Veja o
> [contrato de instalação e artefatos](docs/engineering/install.md).

```bash
curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh | sh
```

O instalador detecta linux/darwin e x86_64/aarch64, confere o SHA-256 contra o
manifesto da release, instala atomicamente em `${SHEEPS_INSTALL_DIR:-$HOME/.local/bin}`
e não usa `sudo`. Para simular sem rede nem escrita:

```bash
curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh | sh -s -- --dry-run
```

Variáveis: `SHEEPS_INSTALL_DIR`, `SHEEPS_VERSION` e `SHEEPS_RELEASE_BASE_URL`.
Flags: `--help`, `--version` (do instalador) e `--dry-run`.

Testes do instalador, sem rede e sem compilar Rust:

```bash
sh tests/install/run.sh
```

## 📥 Clonar

```bash
gh repo clone luis-ota/sheeps
cd sheeps
```

## 🔎 Evidência e incertezas

A pesquisa usa páginas oficiais, documentação e repositórios públicos consultados em **24/11/2026**. Afirmações sobre concorrentes são auto-relatos de seus fabricantes, salvo indicação contrária. Inferências e recomendações estão identificadas. Preços, recursos beta e limites de uso precisam ser revalidados antes de decisões comerciais ou de segurança.
