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

# Build otimizado. O perfil debug custa ~10x por frame na TUI e trava com
# movimento de mouse; use este binário para medir/usar a interface.
build-release:
    cargo build --release -p sheeps
    mkdir -p dist
    cp target/release/sheeps dist/sheeps-release

# Roda a TUI com o binário otimizado: `just run-release tui`.
run-release *args:
    cargo run --release -p sheeps -- {{args}}

