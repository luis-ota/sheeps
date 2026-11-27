# Documentacao do Sheeps

Este diretorio guarda a **estrutura, a pesquisa e as propostas** do projeto. Cada documento declara o proprio status: proposta, parcialmente implementado ou implementado. O que roda de fato esta no binario `sheeps` e nos crates em `crates/`; o status de ligacao ao binario esta na tabela no fim deste arquivo.

## Indice

- [Sintese da pesquisa](research/summary.md) — concluida.
- [Pesquisa de concorrentes](research/competitors.md) — concluida.
- [Business model](research/business-model.md) — unvalidated desk research: monetization, pricing hypotheses, go-to-market, risks and next steps; nothing implemented.
- [Agent platform patterns](research/agent-platform-patterns.md) — pesquisa: Anomaly e Nous Research, padroes repetidos, lacunas e recomendacoes P0–P3.
- [Estudo do herdr-core](research/herdr-core.md) — concluido.
- [Interacao tecnica da TUI](research/tui-interaction.md) — mouse, teclado, resize e restore concluidos.
- [Padroes de UX da TUI](research/tui-ux-patterns.md) — OpenCode e Herdr TUI concluidos.
- [Arquitetura alvo](architecture/target.md) — proposta consolidada, aguardando validacao.
- [Memory architecture](architecture/memory.md) - proposal: SQLite WAL + FTS5 as source of truth, Markdown projection, per-run episodes and scoped retrieval.
- [Account routing architecture](architecture/account-routing.md) — proposal; registry, admission and durable-wait slice implemented (see [implementation note](architecture/account-routing-implementation.md)).
- [Account routing product](product/account-routing.md) — proposal: user guarantees, account-management UX, milestones and acceptance criteria for same-CLI rotation and recovery.
- [Produto e MVP](product/mvp.md) — proposta consolidada, aguardando validacao.
- [Direcao de TUI](product/tui-direction.md) — requisito definido; pesquisa consolidada, design detalhado pendente.
- [Bot chat](product/bot-chat.md) — proposal: interaction grammar, guarantees and the chat surface.
- [Onboarding e capataz](product/onboarding-capataz.md) — proposta: primeira execucao, `bento`, permissoes e fases F0–F3.
- [Arquitetura do capataz](architecture/capataz.md) — proposta: grants, intent, planos, auditoria, isolamento e testes.
- [Browser architecture](architecture/browser.md) — proposal: Browse as the single browser backend for every sheep, mediated by `ToolGateway`, with `browser.*` tools, profiles, headful/Xvfb, egress, security, `a0`–`a3` classes, pinned versions, and tests.
- [Web crawl architecture](architecture/web-crawl.md) — proposal: Firecrawl Local as a phase 2 `web.*` reading/crawl family, complementary to Browse, in an isolated cell with cloud fallback off; security, privacy, AGPL posture, and spike-to-MVP criteria.
- [Web research architecture](architecture/web-research.md) — proposal: Exa for semantic discovery (`search.*`), Firecrawl Local for public reading and crawl (`web.*`), Browse for authenticated navigation (`browser.*`); routing policy, cost, cache, privacy, fallback, approvals, and tests.
- [Fundacao de engenharia](engineering/foundation.md) — recomendacao consolidada, aguardando validacao.
- [Bot chat plan](engineering/bot-chat-plan.md) — implementation M0–M3 merged with reservations; M4 blockers pending, M4–M6 still planned.
- [Desempenho da TUI](engineering/tui-performance.md) — metas de p99 e medicao de 25/11/2026.
- [Questoes em aberto](open-questions.md) — decisoes necessarias.
- [Decisoes arquiteturais](decisions/) — processo e ADRs propostos.

## Convencoes

- Toda afirmacao externa atual deve ter fonte e data de consulta.
- Separar explicitamente **fato observado**, **inferencia**, **recomendacao** e **decisao**.
- Nenhum documento de pesquisa trata uma escolha proposta como aprovada.
- Decisoes estruturais duradouras entram como ADR, com contexto, alternativas e consequencias.
- Documentos devem descrever o estado real do projeto; placeholders nao sao funcionalidades.
- Todo texto visivel do produto e todo nome de exibicao de usuario, bot, canal ou pasto e minusculo; identificadores internos e valores opacos nao sao normalizados.

## Status do projeto

| Area | Estado |
|---|---|
| Nome e conceito | Proposto pelo usuario |
| Direcao terminal-first | Definida para esta fase |
| Uso do herdr-core | Real HerdrClient adapter; protocol 0.1.22, generation 1 |
| Pesquisa de concorrentes | Concluida |
| Pesquisa de TUI | Concluida; design detalhado pendente |
| Arquitetura e produto | Recomendacoes consolidadas; capataz com proposta propria |
| Stack | Rust workspace implemented and validated |
| Capataz | Proposta de produto e arquitetura; fases F0–F3 |
| Texto e nomes na UI | Minusculos; `bento` como nome padrao |
| License | Apache-2.0 |
| Codigo executavel | TUI, onboarding, durable memory, chat M0-M3 and the account registry/scheduler are implemented in the `sheeps` binary |
| Ligacao ao binario | **Browser (`sheeps-browser`), WebTools (`sheeps-web-tools`) e Server (`sheeps-server`) NAO estao ligados ao binario `sheeps`.** Sao crates de biblioteca, testados isoladamente; o binario nao depende deles e nenhum comando expoe `browser.*`, `web.*`, `search.*` ou o edge HTTP |
