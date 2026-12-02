# How sheeps uses instabox

Operational reference, checked on 2026-11-29. The workflow files are the source
of truth for CI; the queue described below belongs to the owner's workstation.
This is the project's development setup, not a requirement for running sheeps.

## Two execution paths

| Path | Scheduled by | Environment | Purpose |
| --- | --- | --- | --- |
| GitHub Actions | GitHub and the instabox GitHub App | `runs-on: instabox-medium` | PR/main checks, packaging, release drafts and the project page |
| Agent validation | The workstation's shared queue | Disposable `agent-browser` box | Check a tracked snapshot before pushing, and build `dist/sheeps` |

We do not compile or run build/test suites on the owner's laptop. Local editing,
Git operations, log inspection and smoke-running an already built binary are
separate from compilation. Builds and test suites run inside instabox.

The current free-plan budget is **one machine slot shared across projects and
agent sessions**. A paused or stopped machine still occupies the slot. Several
agents can prepare changes in separate worktrees, but they cannot each claim a
box. There is no authorization to upgrade the plan or create paid resources.

## GitHub Actions

All jobs in these workflows use `instabox-medium`:

- [CI](../../.github/workflows/ci.yml): pushes to `main`, pull requests and manual
  runs. A feature-branch push without a PR does not trigger CI, avoiding duplicate
  push/PR runs on the shared slot. Only older PR runs are cancelled; main runs
  finish.
- [Release draft](../../.github/workflows/release.yml): stable-version tag pushes
  run the gates, package Linux x86_64 and create a draft. A manual dispatch from
  `main`, naming an existing tag, is build-only. Publication is separate.
- [Project page](../../.github/workflows/pages.yml): gated on public repository
  visibility. This workflow is intentionally skipped while the repo is private.

The App provisions a fresh runner for each job and removes it afterwards. Names
such as `gh-job-*` identify these runners; they are not evidence of a GitHub-hosted
`ubuntu-latest` job. Inspect the job's `labels` to confirm `instabox-medium`.
These runners are distinct from manually created `agent-browser` validation boxes.

The quality job currently runs:

1. Rust formatting and Clippy, with warnings denied.
2. Workspace tests using the lockfile.
3. The chat-proof configurations, without default features and with rendering.
4. The static-site checker with Bun.
5. Shellcheck and installer fixture tests.
6. Workflow lint with actionlint pinned to `v1.7.12`.

The package job depends on quality and uses
[`scripts/package-linux.sh`](../../scripts/package-linux.sh) to build, smoke-test
and checksum a Linux x86_64 archive. Ordinary CI does not publish a release.
The release workflow additionally verifies the tag, workspace version, changelog
section and first-parent membership in `main`, then rechecks the tag before
creating the draft. See [Contributing](../../CONTRIBUTING.md#releases) for the
publication procedure and GitHub protection limits.

### Cache and dependencies

CI uses `Swatinem/rust-cache`, pinned by commit SHA, to restore Rust caches across
ephemeral runners. This is **not** a warm-machine snapshot. Setup steps remain in
the workflows so a cold cache or changed dependency still works.

The Rust channel is `stable`, selected by
[`rust-toolchain.toml`](../../rust-toolchain.toml); it is not pinned to a compiler
release. Install `rustfmt` and `clippy` **inside the extracted repository**, so
rustup selects that toolchain. `--locked` fixes dependency resolution, not the
compiler version. Bun is pinned in CI; actionlint is version-pinned. Do not assume
shellcheck is present: the workflow installs it when needed. Tests run under
`dash` in some agent validations, but the current CI installer step invokes `sh`.

### Watching a run

Run these from the repository with the authenticated GitHub CLI:

```sh
gh run list --workflow ci.yml --limit 5
gh run watch <run-id> --exit-status
gh run view <run-id> --log-failed
instabox ci
```

To confirm the actual runner label:

```sh
gh api repos/luis-ota/sheeps/actions/runs/<run-id>/jobs \
  --jq '.jobs[] | {name, runner_name, labels, conclusion}'
```

Whoever triggers CI must follow it to a terminal result. A queued/running run is
not success. Diagnose failures, fix and rerun; if an external limit blocks the
run, report that explicitly rather than claiming green checks.

## Agent validation through the shared workstation queue

These files are **operator-local**, not installed or versioned by this repository:

| Location | Role |
| --- | --- |
| `~/.local/bin/instabox-fila.sh` | Queue interface and worker |
| `~/.local/state/instabox-fila/fila` | Pending labels and shell commands |
| `~/.local/state/instabox-fila/log` | Shared append-only operational log |
| `~/.local/state/instabox-fila/*.sh` | Per-job validation/build drivers |
| `instabox-fila.timer` / `.service` | User systemd worker, normally every two minutes |

Inspect pending work and the timer without starting another worker:

```sh
~/.local/bin/instabox-fila.sh list
systemctl --user status instabox-fila.timer --no-pager
tail -n 80 ~/.local/state/instabox-fila/log
instabox ls --json
```

Submit one driver under a **new unique label** for every attempt:

```sh
~/.local/bin/instabox-fila.sh add sheeps-validate-<commit>-<attempt> \
  'bash ~/.local/state/instabox-fila/validate-<commit>-<attempt>.sh'
```

The installed worker checks whether any box exists and normally waits if the
slot is occupied. Both CI and other projects compete for this same slot; the
local queue does not enqueue GitHub jobs or guarantee cross-system fairness.
Machine creation can still encounter a slot claimed after the check. Wait and
resubmit deliberately instead of retrying creation in a tight loop.

**Do not invoke `instabox-fila.sh` without arguments.** Its default is `run`, not
help, and it can start somebody else's queued job. Agents use only `add` and
`list`: never `limpar`, never truncate the queue/log, and never launch concurrent
workers. The worker has a legacy exception for releasing its own machine marked
`session=sheeps-persistent`; that is not permission for agents to remove another
session's machine. Do not use the old persistent-box helpers for new validation.

### Contents of a validation driver

Each driver owns its box, source archive, logs and cleanup. The standard sequence
is:

1. Record the exact commit to test. Use `git archive`, not a directory copy. This
   excludes `.git`, ignored build output and untracked local files, especially
   the owner's `1000` file. Review tracked files for secrets too: tracking is not
   a credential filter.
2. Create one `agent-browser` box, **from inside the queued driver**, with a
   unique name, session metadata and a `--delete-after` backstop. Do not request
   the `ci` template for this path: manual attempts have been refused with
   `template_job_only` on this account.
3. Upload/extract the archive, then `git init -q` in the extracted directory.
   An archive has no Git root; actionlint otherwise fails project discovery.
4. Install required components and tools inside that directory. Keep credentials
   out of the archive, setup scripts and logs. For credential-free validation,
   explicitly use `--no-vault --secrets none` when creating the box; do not copy
   local auth or assume a default selection is empty.
5. Run the appropriate gates below, preserving every nonzero exit status.
6. Retrieve complete logs/results before deleting the box. A trap must remove
   **only that driver's box**, including on failure. The server deletion deadline
   is a fallback, not a replacement for cleanup.

For example, prepare a tracked source snapshot locally:

```sh
commit=$(git rev-parse HEAD)
work=$(mktemp -d /tmp/opencode/sheeps-validation.XXXXXX)
git archive --format=tar.gz --output="$work/source.tgz" "$commit"
```

Inside the box, after extracting and changing into the repository:

```sh
set -euo pipefail
git init -q
rustup component add rustfmt clippy
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo check --locked --workspace --all-targets
cargo check --locked -p sheeps-chat-proof --no-default-features
cargo test --locked -p sheeps-chat-proof --features render
bun run scripts/check-site.ts
command -v shellcheck >/dev/null 2>&1 || {
  sudo apt-get update -qq
  sudo apt-get install -y -qq shellcheck
}
shellcheck -s sh install.sh tests/install.sh scripts/package-linux.sh
sh tests/install.sh
go run github.com/rhysd/actionlint/cmd/actionlint@v1.7.12 \
  -config-file .github/actionlint.yaml
```

Use Bun for JavaScript/TypeScript and `uv` for Python helpers. Never autoformat
the submitted snapshot before `fmt --check`: that tests a different tree. Apply
formatting corrections explicitly, produce a new snapshot and validate again.

Bound each remote execution/wait to at most 600 seconds under the project's
operational rule. Split longer suites into bounded steps rather than increasing
the limit. GitHub's `timeout-minutes` is a separate job-level limit (currently
60 for CI, 90 for release build and 15 for drafting). A background remote job
survives a client wait timeout: terminate your own timed-out job and clean up its
box rather than leaving it holding the shared slot.

### Results: the queue marker is not the test report

The queue writes `ok: <label>` when the **driver process exits zero**, not when it
has independently checked every remote gate. A previous agy validation driver
printed `actionlint: rc=1` but returned zero, yielding a false queue success.
The missing Git root was corrected and actionlint rerun successfully before push.

Use fail-fast shell settings or aggregate all remote return codes into a nonzero
driver exit. Preserve stdout **and** stderr, and inspect the per-step results.
Avoid pipelines that hide errors and do not rely on the last 150 log lines to
locate a test failure. `instabox jobs wait` returns the remote job's exit code;
capture it, collect logs even on failure, then return that code.

After `ok:` or `falhou:`, check the actual gate logs and the tested commit/tree.
Do not respond with a finished task while the label is merely queued. Push only
after the required validation is genuinely green; then watch GitHub CI too.

## Building the local `dist/sheeps`

The local development binary is built remotely from an exact tracked commit:

1. Enqueue a disposable release-build driver with a `git archive` of that commit.
2. Inside the box run `cargo build --release --locked -p sheeps` and smoke-check
   `target/release/sheeps --version` and `--help`.
3. Archive only the resulting binary and retrieve it with `instabox pull`.
4. Install it as `dist/sheeps.new`, then atomically rename to `dist/sheeps` and
   record `sha256sum dist/sheeps` alongside the source commit and queue label.

Pull binary artifacts as files, not through text-oriented `exec -- cat`. Preserve
other local `dist/` files. Do not change onboarding/config or start a real engine
as part of the smoke test. A development binary can report the same Cargo version
as an older published release; version output alone does not identify its source.
Updating `dist/sheeps` does not move a tag or replace published release assets.

## Warm-snapshot experiment: not in use

On 2026-11-28 we tested `sheeps-warm-20261128`, an `agent-browser` snapshot holding
the Rust toolchain, Cargo registry and warmed `target/`, against a fresh box at
commit `22f7295`. Both ran formatting, workspace Clippy and workspace tests:

| Mode | Observed duration | Compilation/downloads |
| --- | --- | --- |
| Fresh box | 206 s | 332 units compiled; 328 crates downloaded |
| Warm snapshot | 387 s | 51 units compiled; no downloads |

This was one comparison, not a statistically controlled benchmark. Some test
artifacts were invalidated, but the cause and the reason for the slower total
were not established. Lazy disk reads were a hypothesis, not a finding.

The snapshot was deleted with the owner's approval. No workflow uses a snapshot
label; normal validation uses fresh boxes. Operator-local `warm-sheeps.sh`,
`validate-sheeps-warm.sh` and `WARM-SNAPSHOT.md` remain as historical experiments,
not current instructions. Their default names can reference the deleted snapshot.

At the time of the trial, GitHub warm CI snapshots required a paid plan and a
snapshot prepared from the `ci` template; the free account could clone ordinary
snapshots for manual validation. These are different capabilities. Do not switch
to `instabox-medium-snapshot-<name>` or recreate the experiment without checking
current plan support, security, timings and owner approval. The documented CI
snapshot path has no fresh-runner fallback when its snapshot is unavailable.

## Troubleshooting checklist

| Symptom | Action |
| --- | --- |
| Waiting for the machine slot | Inspect `instabox ci`, `instabox ls` and the local queue; wait, never delete another project's machine |
| rustfmt/clippy unavailable | Install components after changing into the repository |
| actionlint says no project found | Initialize a Git root in the extracted archive; keep `.github/actionlint.yaml` |
| shellcheck missing | Install it explicitly in the disposable box |
| Private release fetch asks for a username | Keep checkout credentials disabled; the full release checkout already contains the tag, so do not add an unauthenticated fetch |
| Queue says `ok`, but a step failed | Fix driver exit-code propagation; inspect every gate result and rerun with a new label |
| Remote wait times out | Collect diagnostics, stop your own job/box and split the work into shorter steps |

## References

- [Contributing: CI and releases](../../CONTRIBUTING.md)
- [CI workflow](../../.github/workflows/ci.yml)
- [Release workflow](../../.github/workflows/release.yml)
- [instabox CI](https://instabox.sh/docs/use-cases/ci)
- [Warm CI setup](https://instabox.sh/docs/use-cases/ci/custom-setup.md)
- [Warm-snapshot announcement](https://instabox.sh/changelog/ci-warm-snapshots)
