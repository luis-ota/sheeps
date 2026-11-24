# Sheeps — comandos de desenvolvimento (fase scaffold).
# Base: docs/engineering/foundation.md §15.

default:
    @just --list

# fmt + clippy — equivalente local do job de qualidade do CI.
check:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings

# Testes do workspace.
test:
    cargo test --workspace

# Roda o binário: `just run doctor` ou `just run --help`.
run *args:
    cargo run -p sheeps -- {{args}}
