# Fixture of the `hc 0.1.22` contract

- `hc.openrpc.json` and `released.openrpc.json`: OpenRPC published at tag `v0.1.22` of `herdr-core`.
  - Source: <https://raw.githubusercontent.com/herdrdev/herdr-core/v0.1.22/schema/hc.openrpc.json>
  - SHA-256: `e4f018b6b7b11f9b18a1a6bc8d6fb48c89d57e67c930f11bca8da6a068abeeb4`
  - At the tag itself, `hc.openrpc.json` and `released.openrpc.json` are identical.
- `contract.jsonl`: synthetic sequence of responses and notifications used in the offline contract test. It follows the shape of the plain-mode messages and never uses IDs/names as durable identity.

The `integration_hc.rs` test is opt-in and compares the real `hc` with this fixture after `hello`, using disposable `HOME`/`XDG_*` and an exclusive session.
