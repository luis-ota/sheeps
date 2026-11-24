# Pontes provisórias e integração pendente — `crates/sheeps`

Este crate foi implementado contra o scaffold atual de `sheeps-core`, `sheeps-store` e
`sheeps-herdr`. Nenhum arquivo fora de `crates/sheeps` foi alterado. Os pontos abaixo
são ajustes obrigatórios quando os crates paralelos fecharem as APIs reais.

## 1. `sheeps-core`

- `RunState` atual não tem `WaitingInput`, `Verifying`, `Ready`, `Accepted` nem
  `TimedOut`, e `Succeeded` não é aceite humano.
- `crates/sheeps/src/model.rs` mantém `RunStatus` canônico provisório.
- `lifecycle::from_core(RunState::Succeeded)` retorna `NeedsReview`, nunca sucesso.
- **Ajuste necessário:** mover a enum canônica para `sheeps-core`, remover o shim e
  persistir `policy_version`, `attempt`, `request_id` e correlação nas transições graves.

## 2. `sheeps-store`

- O store atual é `Store { path }` sem conexão, migrations ou repositórios.
- `crates/sheeps/src/state.rs` define `StateStore` e um adaptador provisório
  `FileStateStore` com snapshot JSON atômico em
  `<state_dir>/coordinator-state.json`.
- `state.sqlite3` é resolvido nos caminhos, mas não é criado nem escrito aqui.
- O coordenador carrega o snapshot no bootstrap e o writer actor persiste após cada
  transição; leituras CLI usam o mesmo snapshot sem capacidade de escrita.
- **Ajuste necessário:** substituir `StateStore` por handles separados `Reader`/`Writer`
  de `sheeps-store`, migrations atômicas após lock, transações curtas, WAL/foreign keys/
  busy timeout/synchronous FULL, repositórios tipados e constraints de idempotência,
  um run ativo por bot e leases. Remover `FileStateStore` e `MemoryStateStore`.

## 3. `sheeps-herdr`

- A porta atual é síncrona e expõe apenas `spawn/send/read/wait/stop`. O tipo de erro é
  privado; `HerdrCapabilities` e `PROTOCOL_GENERATION` vivem no módulo `capabilities`.
- `runtime.rs` define um `RuntimePort` mais completo e `HerdrRuntimeAdapter` genérico
  sobre `HerdrPort + Send + Sync`.
- Como não é possível distinguir "erro antes do envio" de "timeout após envio":
  - `send` é mapeado para `Ambiguous`, nunca retry cego;
  - `spawn` é mapeado para `Retryable` porque ainda não houve efeito confirmado;
  - `stop` é mapeado para `Retryable` por ser idempotente;
  - qualquer `wait` desconhecido ou erro vira `unknown`.
- `spawn` remoto (`machine != local`) é bloqueado porque a porta atual não expõe máquinas.
- Labels estruturados são gravados no binding Sheeps, mas não podem ser enviados ao core.
- **Ajustes necessários:**
  - reexportar `HerdrError` ou transformar em enum público estável;
  - expor capacidades, subscribe/snapshot, IDs permanentes de core/máquina/terminal,
    labels no spawn, argv estruturado com rastreabilidade, inspect/binding para
    desambiguação, máquina SSH, attach delegado e observação sem input;
  - tornar a porta assíncrona ou documentar callers com `spawn_blocking`;
  - validar geração de protocolo e versão mínima do `hc` contra o core real.

## 4. IPC

- Implementado apenas Unix domain socket no runtime dir, `0700`, socket `0600`, sem TCP.
- Nome do binário é `sheep`; pacote permanece `sheeps`.
- **Ajuste necessário:** named pipe no Windows ou confirmar explicitamente que Windows
  segue fora do MVP. A validação atual bloqueia o `serve` fora de Unix.

## 5. Ciclo de vida, fila e outbox

- `new/send` criam run e task durável; scheduler ativa humano antes de rotina, mantém um
  run ativo por bot e lock por pasto.
- Outbox é at-least-once: `SpawnTerminal -> SendTask -> observação -> VerifyRun ->
  Ready -> accept`. Timeout após possível envio vira `Ambiguous`.
- `stop` é cancelamento idempotente e não agenda retry da tarefa original.
- Aprovações são payload-exatas, com expiração, replay, consumo e auditoria local
  (`uid + pid + CLI`). Não há autenticação multiusuário prometida.
- **Pendências:** assinatura de eventos do core e reconciliador por `core_id`, cursor,
  `missed`, snapshot autoritativo; dispatcher real de ações externas aprovadas; parser
  cron/timezone e execuções recorrentes; scheduler de rotinas sem sobreposição.

## 6. Comandos

- Toda mutação vai por IPC; nenhuma mutação tem fallback de escrita direta.
- Leituras locais (`ls`, `show`, `result`, `approvals`, catálogos e `bell status`) leem
  snapshot persistido. `logs/events/wait/watch` podem usar o coordenador para leitura viva.
- TUI mínima usa o mesmo `CoordinatorClient`; não tem acesso ao writer.
- `update check/apply` retorna `not_implemented`.
