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

# Instalador POSIX com curl/tar/uname mockados (sem rede, sem compilar Rust).
install-test:
    sh tests/install/run.sh

# Roda o binário: `just run doctor` ou `just run --help`.
run *args:
    cargo run -p sheeps -- {{args}}
