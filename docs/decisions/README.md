# Decisoes arquiteturais

Este diretorio guarda ADRs — Architecture Decision Records. Nesta fase, as decisoes abaixo sao **propostas**, exceto os requisitos explicitos do usuario de 25/11/2026 (texto visivel em minusculas e nome padrao `bento`), que ja contam como direcao definida.

## Processo

Cada ADR deve conter:

1. titulo e ID estavel;
2. status: `Proposed`, `Accepted`, `Superseded` ou `Rejected`;
3. data e autores responsaveis;
4. contexto e restricoes;
5. alternativas consideradas;
6. decisao e justificativa;
7. consequencias positivas, negativas e riscos;
8. condicao de revisao;
9. referencias e experimentos que sustentam a escolha.

Uma recomendacao vira `Accepted` somente depois de validacao e aprovacao explicita do responsavel pelo projeto.

## Indice proposto

| ADR | Tema | Status | Documento de origem |
|---|---|---|---|
| 001 | Integrar com `herdr-core`/`hc` | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 002 | Rust para CLI e coordenador | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 003 | RPC no caminho quente; CLI para attach | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 004 | SQLite WAL como estado proprio | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 005 | Um coordenador single-writer por rebanho | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 006 | TOML estrito + JSON Schema | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 007 | Plugins por subprocesso JSONL | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 008 | Segredos por referencia no keyring | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 009 | Release assinado; core como dependencia separada | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 010 | Compatibilidade por geracao e matriz testada | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 011 | CI normal em `instabox-medium` | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 012 | Excecao nativa para assinatura/smoke macOS/Windows | Proposed — requer aprovacao | [Fundacao de engenharia](../engineering/foundation.md#15-pipelines-e-comandos) |
| 013 | Ratatui + Crossterm para a TUI interativa | Proposed | [Fundacao de engenharia](../engineering/foundation.md#14-adrs-iniciais-propostos) |
| 014 | Papel `steward`, privilegio por capabilities escopadas | Proposed | [Arquitetura do capataz](../architecture/capataz.md#15-adrs-propostos) |
| 015 | `ToolGateway` fora do sandbox; modelo sem `HerdrClient` | Proposed | [Arquitetura do capataz](../architecture/capataz.md#15-adrs-propostos) |
| 016 | Intent ticket + plano congelado por hash | Proposed | [Arquitetura do capataz](../architecture/capataz.md#15-adrs-propostos) |
| 017 | Auditoria append-only encadeada, atomica com outbox | Proposed | [Arquitetura do capataz](../architecture/capataz.md#15-adrs-propostos) |
| 018 | Classes `a0`–`a3`, `a3` com step-up local, nunca por canal | Proposed | [Arquitetura do capataz](../architecture/capataz.md#15-adrs-propostos) |
| 019 | Capataz em sandbox/Core dedicado | Proposed | [Arquitetura do capataz](../architecture/capataz.md#15-adrs-propostos) |
| 020 | `operations` idempotentes com estado `unknown` e reconciliacao | Proposed | [Arquitetura do capataz](../architecture/capataz.md#15-adrs-propostos) |
| 021 | Capataz como ovelha de template oficial, nao entidade nova | Proposed | [Onboarding e capataz](../product/onboarding-capataz.md#2-o-que-o-capataz-e-e-o-que-nao-e) |
| 022 | Texto visivel e nomes de exibicao em minusculas; `bento` como padrao | Accepted — requisito do usuario | [Onboarding e capataz](../product/onboarding-capataz.md#11-regra-de-minusculas) |
| 023 | Liberacao do capataz em fases F0–F3; mutacoes amplas so apos seguranca/testes | Proposed | [Arquitetura do capataz](../architecture/capataz.md#13-fases-f0-f3-e-liberacao) |

## Decisoes de produto ainda nao transformadas em ADR

- nome do binario: `sheep` ou `sheeps`;
- TUI primaria: definida pelo usuario; falta detalhar padroes e viabilidade;
- escopo de providers no MVP;
- plataformas suportadas no primeiro release;
- perfil padrao de isolamento;
- licenca do projeto;
- `workspace` como entidade separada (recomendacao: nao; usar `pasto`);
- canal no MVP, com o recorte local de 5 canais;
- quarentena de 7 dias no `purge`;
- capataz em aba propria versus drawer;
- segundo humano no `a3` em instalacao solo.

Veja [questoes em aberto](../open-questions.md).
