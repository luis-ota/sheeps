# Fixture do contrato `hc 0.1.22`

- `hc.openrpc.json` e `released.openrpc.json`: OpenRPC publicado na tag `v0.1.22`
  do `herdr-core`.
  - Fonte: <https://raw.githubusercontent.com/herdrdev/herdr-core/v0.1.22/schema/hc.openrpc.json>
  - SHA-256: `e4f018b6b7b11f9b18a1a6bc8d6fb48c89d57e67c930f11bca8da6a068abeeb4`
  - Na própria tag, `hc.openrpc.json` e `released.openrpc.json` são idênticos.
- `contract.jsonl`: sequência sintética de respostas e notificações usada no
  teste de contrato offline. Ela segue a forma das mensagens do modo plain e
  nunca usa IDs/nomes como identidade durável.

O teste `integration_hc.rs` é opt-in e compara o `hc` real com esta fixture
após `hello`, usando `HOME`/`XDG_*` descartáveis e sessão exclusiva.
