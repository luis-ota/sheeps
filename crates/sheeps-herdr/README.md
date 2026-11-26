# sheeps-herdr

Adaptador do `herdr-core` (`hc`) para o Sheeps.

Este é o único crate que conhece JSON-RPC, `hc connect`, sockets, aliases de
máquina e versões do Core. Ele entrega **fatos** do runtime (registros,
eventos, resultados de operações) e não decide sucesso de run, aprovação,
fila nem política: `idle`, `done` e exit code `0` não são sucesso.

## Contrato

- Base de pesquisa: `hc 0.1.22` (OpenRPC oficial fixado em
  `tests/fixtures/herdr/0.1.22/`), geração de protocolo `1`.
- Transporte: `hc connect --json` + JSON Lines, JSON-RPC 2.0, IDs
  monotônicos, reader e writer independentes, linha padrão limitada a 8 MiB.
- A lista `methods` do `hello` é a autoridade de capacidades; a versão
  sozinha não autoriza chamadas opcionais.
- `ValidationMode::Compatible` aceita versões mais novas na mesma geração com
  aviso; `ValidationMode::Strict` recusa qualquer versão diferente da testada.

## Porta

`HerdrPort` cobre `connect`, `spawn`, `get`, `list`, `send`, `read`, `wait`,
`set_labels`, `set_keep`, `interrupt`, `kill`, `cancel_tree`, `subscribe` e
`attach_plan`. O único adapter público é `HerdrClient`, que fala com o
`herdr-core` real via `hc connect`.

Doubles de teste não fazem parte da API: `FakeTransport` só existe em
`#[cfg(test)]` e o transporte roteirizado do teste de contrato vive em
`tests/contract.rs`. Fixtures ficam em `tests/fixtures/herdr/<versão>/`, fora
do build da biblioteca.

Labels canônicas: `sheeps=true`, `sheeps.herd`, `sheeps.bot_id`,
`sheeps.run_id`, `sheeps.attempt`, `sheeps.spawn_id`. Elas são validadas
localmente (ULIDs, `attempt` positivo) e não podem ser removidas nem
sobrescritas por um patch de labels de outro run/spawn.

`TerminalRef` guarda `core_id`, `machine_id` permanente e `terminal_id`; o
alias da máquina é volátil e sempre resolvido por `machine.list`.

## Invariantes de segurança

- **Timeout é resultado ambíguo.** O Core pode ter executado a operação. A
  conexão entra em estado ambíguo e não aceita novas chamadas não idempotentes
  até uma leitura autoritativa.
- **Sem retry cego** de `terminal.run`, `terminal.send`, `terminal.label`,
  `terminal.keep`, `terminal.interrupt`, `terminal.kill` e `terminal.wait`.
- `spawn` usa `argv` explícito (nunca `sh -c` por padrão), `no_parent=true`
  quando não há pai, tamanho `120x40` e reconciliação por `sheeps.spawn_id`.
  Um spawn pendente retorna `SpawnPending` e não é repetido.
- `cancel_tree` valida ownership antes de cada mutação, interrompe folhas
  primeiro, escala para kill com passes limitados e devolve
  `CancelOutcome { complete, remaining, errors, detached_processes_may_survive }`.
  `complete = false` significa que a limpeza não foi provada.
- Eventos usam conexão dedicada (`hc connect` plain), snapshot inicial
  atômico, heartbeat, `missed` e detecção de gap; a fila do consumidor é
  limitada e enche-la produz `Lagged`/`ReconcileRequired` em vez de silêncio.
- Erros nunca incluem saída de terminal; `stderr` do `hc` é apenas contado.

## Limitações conhecidas

1. **Somente modo plain.** O cliente faz `hello` com `framed=false` e não
   implementa canais/framing; se o Core responder framed, a subscrição falha
   com `NeedsFramed`.
2. **Attach não é reimplementado.** `attach_plan` devolve um `AttachPlan` para
   a CLI executar `hc attach` (com `--observe`, `--history`, `HC_SESSION`,
   stdio herdado e exigência de TTY).
3. **Reconciliação automática só existe para `spawn`.** Depois de um timeout
   em outras operações o chamador precisa chamar `close()`, abrir uma conexão
   nova e obter uma leitura autoritativa (`get`/`list`) antes de repetir a
   operação; o crate não adivinha o resultado nem repete chamadas não
   idempotentes.
4. **Cancelamento é best-effort.** Processos destacados podem sobreviver
   (`detached_processes_may_survive` em Unix), e uma interrupção pode retornar
   `InterruptEffect::StillWorking`; o cliente nunca transforma isso em sucesso.
5. **`terminal.read` pode ser parcial.** `complete=false` e `how=screen`
   indicam que só a tela foi lida; o texto não é transcrição autoritativa.
6. **`terminal.wait` com timeout é check-in.** `WaitOutcome::is_check_in()`
   cobre `timeout`, `message` e `not_started`.
7. **Sem log persistente de eventos.** Um gap ou fila cheia exige snapshot
   novo (`ReconcileRequired`); não há replay garantido.
8. **Alias de máquina é volátil.** Alias desconhecido falha fechado com
   `MachineUnknown`; nada é inventado a partir do nome.
9. **Identidade do Core é permanente.** Se `core.id` mudar (estado apagado),
   `TerminalRef` antigos são recusados com `Conflict` em vez de migrados.
10. **Composition root pendente.** `crates/sheeps` ainda usa a interface
    síncrona antiga (incluindo `use sheeps_herdr::StubHerdr;`) e não foi
    alterado por este trabalho; ele não compila e a validação deste crate é
    `cargo test -p sheeps-herdr`.

## Testes

- Offline: `cargo test -p sheeps-herdr` cobre handshake, capacidades,
  correlação de IDs, decoder JSONL, timeout sem retry, erros JSON-RPC,
  labels/ownership, reducer de eventos, árvore de cancelamento e attach,
  usando a fixture `tests/fixtures/herdr/0.1.22/contract.jsonl`.
- Contrato real (opt-in): `HERDR_CONTRACT_HC=/caminho/hc cargo test
  -p sheeps-herdr --test integration_hc -- --ignored`. O teste usa `HOME`/
  `XDG_*` descartáveis e sessão exclusiva; nunca toca o estado do usuário.

## Manutenção

Ao subir a versão do Core: atualizar `SUPPORTED_CORE_VERSION`, substituir as
fixtures (`hc.openrpc.json`, `released.openrpc.json`, `contract.jsonl`),
rever `map_rpc_error`, `REQUIRED_METHODS`/`OPTIONAL_METHODS` e
rodar o teste opt-in com o `hc` real. O `README` das fixtures registra a
origem e o SHA-256 do OpenRPC fixado.
