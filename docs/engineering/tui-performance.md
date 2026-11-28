# sheeps TUI performance

**Status:** measured and within targets (p99).  
**Measurement date:** 25/11/2026.  
**Measured commit:** `797f540` (commit subject, original in Portuguese, kept verbatim: `perf(tui): remover subprocesso do startup e enxugar caminho quente`; English translation, not the original: "perf(tui): remove subprocess from startup and trim the hot path").  
**Command:** `sheeps bench --samples 1200`.

This document records the TUI latency targets, the benchmark result and the
conditions under which it was obtained. The numbers come from a deterministic
test backend, not a real terminal — read the limitations section before citing
the values.

## 1. Targets

| Metric | Target (p99) | Rationale |
|---|---|---|
| `render/frame` | <= 16 ms | A frame fits the 60 fps budget, leaving room for the terminal compositor |
| `input-to-render` | <= 50 ms | A key press is processed and drawn before the threshold of perceived response |
| `startup/first frame` | <= 150 ms | TUI opening is perceived as immediate |

The targets live in `crates/sheeps/src/tui/bench.rs` (`FRAME_P99_TARGET_MS`,
`INPUT_P99_TARGET_MS`, `STARTUP_P99_TARGET_MS`). The benchmark prints `ok` or
`over` per line (`over` is the literal output string, meaning above the p99
target) and ends with the aggregate verdict (`result: ...`).

## 2. Result — 1200 samples per metric and per size

Synthetic fixture with 12 bots. Times in milliseconds.

| Size | Metric | p50 | p95 | p99 | max | p99 target | Verdict |
|---|---|---|---|---|---|---|---|
| 80x24 | `render/frame` | 0.075 | 0.079 | 0.082 | 0.118 | <= 16 | ok |
| 80x24 | `input-to-render` | 0.079 | 0.083 | 0.087 | 0.114 | <= 50 | ok |
| 80x24 | `startup/first frame` | 0.140 | 0.145 | 0.149 | 0.172 | <= 150 | ok |
| 120x40 | `render/frame` | 0.123 | 0.128 | 0.131 | 0.156 | <= 16 | ok |
| 120x40 | `input-to-render` | 0.128 | 0.133 | 0.136 | 0.165 | <= 50 | ok |
| 120x40 | `startup/first frame` | 0.295 | 0.321 | 0.334 | 0.379 | <= 150 | ok |
| 200x60 | `render/frame` | 0.214 | 0.222 | 0.229 | 0.238 | <= 16 | ok |
| 200x60 | `input-to-render` | 0.219 | 0.226 | 0.232 | 0.273 | <= 50 | ok |
| 200x60 | `startup/first frame` | 0.675 | 0.718 | 0.787 | 1.066 | <= 150 | ok |

**Result:** all p99 targets met at all three sizes.

Quick reading:

- The worst absolute p99 is `startup/first frame` at 200x60: **0.787 ms**, about
  190x below the 150 ms target.
- Cost grows roughly linearly with area: 80x24 -> 200x60 multiplies the area by
  ~6.25 and the render p99 by ~2.8.
- Dispersion is low: `max` sits a few tenths above the p99 in every row.

## 3. What each metric measures

Everything runs against Ratatui's `TestBackend`, with no TTY, no PTY and no I/O
syscalls.

| Metric | Timed section |
|---|---|
| `render/frame` | full `Terminal::draw` + `ui::draw`, after 25 warm-up frames |
| `input-to-render` | `App::handle_event` + `Terminal::draw`; alternates `Down`/`Up` to exercise navigation |
| `startup/first frame` | `App::new` (including local-time resolution and snapshot assembly) + `Terminal::new` + first `draw` |

Percentiles are computed by **nearest-rank** over the sorted samples; `max` is
the last sample. The runtime is a synthetic fixture (`BenchRuntime`) used only
by the subcommand: it generates the snapshot and screen without touching
`sheeps-herdr`.

## 4. Environment

| Item | Value |
|---|---|
| Machine | instabox (Linux x86_64 VM), ephemeral CI box |
| System | Linux x86_64 |
| Toolchain | Rust stable 1.100.0 |
| Build | `release` profile (`target/release/sheeps`) |
| Date/time | 2026-11-25T03:33:09-03:00 |
| Backend | `ratatui::backend::TestBackend` (deterministic) |
| Fixture | 12 synthetic bots |
| Color | `ColorLevel::NoColor` |
| Animations | off (`animation: false`) |

How to reproduce:

```sh
# inside the workspace, optimized binary
just run-release bench --samples 1200

# or, with the binary already installed/built
sheeps bench --samples 1200
```

Relevant options: `--samples <n>` (default 1000, limited to 2..=100000),
`--bots <n>` (default 12, limited to 1..=500) and `--plain` (text mode, no
Unicode decoration).

Always use the `release` profile: the debug profile costs about 10x per frame
and distorts the measurement (see the comment in `justfile`).

## 5. Limitations

These numbers show that the TUI rendering is cheap, not that a real terminal is
instantaneous. Outside the measured scope:

- **Terminal I/O.** Writing the buffer to the PTY, flushing it and waiting for
  the emulator to render is not on the clock. On real terminals this is usually
  the largest part of a frame.
- **Colors.** The bench runs with `NoColor`; a colored theme emits more bytes
  per cell.
- **Animations.** Off in the fixture. The interactive TUI animates and redraws
  more often.
- **Real runtime.** `sheeps-herdr` latency, event reading and snapshot updates
  with real data are not exercised.
- **System events.** Resize, mouse and real key bursts are not part of the
  sampling.

To measure the full path, the next step is a test with a real PTY (or `vt100`
applying the output), comparing the same set of targets.

## 6. History

| Date | Commit | Samples | Result |
|---|---|---|---|
| 25/11/2026 | `797f540` | 1200 | all p99 targets met; worst p99 0.787 ms (startup at 200x60) |

Update this table when the targets, fixture or environment change in a relevant
way, and record the reason for the change in the same commit.
