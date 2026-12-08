# Sheeps — development commands.
# Base: docs/engineering/foundation.md §15.

default:
    @just --list

# fmt + clippy + feature matrix — local equivalent of the CI quality job.
check:
    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo check --locked -p sheeps-chat-proof --no-default-features

# Workspace tests (including sheeps-chat-proof feature matrix).
test:
    cargo test --locked --workspace
    cargo test --locked -p sheeps-chat-proof --features render

# Run the binary: `just run doctor` or `just run --help`.
run *args:
    cargo run -p sheeps -- {{args}}

# Optimized build. The debug profile costs ~10x per frame in the TUI and
# stutters on mouse movement; use this binary to measure/use the UI.
build-release:
    cargo build --locked --release -p sheeps
    mkdir -p dist
    cp target/release/sheeps dist/sheeps-release

# Run the TUI with the optimized binary: `just run-release tui`.
run-release *args:
    cargo run --release -p sheeps -- {{args}}

# Build and package the Linux x86_64 release tarball into dist/.
package:
    #!/bin/sh
    set -eu
    version=$(awk '/^\[workspace.package\]/{p=1; next} /^\[/{p=0} p && /^version = /{gsub(/"/, "", $3); print $3}' Cargo.toml)
    test -n "$version"
    scripts/package-linux.sh "v$version" dist

