# Decisoes arquiteturais

Este diretorio guarda ADRs — Architecture Decision Records. Nesta fase, as decisoes abaixo sao **propostas**, nao registros aceitos.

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

## Decisoes de produto ainda nao transformadas em ADR

- nome do binario: `sheep` ou `sheeps`;
- TUI primaria: definida pelo usuario; falta detalhar padroes e viabilidade;
- escopo de providers no MVP;
- plataformas suportadas no primeiro release;
- perfil padrao de isolamento;
- licenca do projeto.

Veja [questoes em aberto](../open-questions.md).
