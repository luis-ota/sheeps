# Integrations

**Status:** detection, background checks, confirmed install and login, and the
activation record are implemented. Use of an integration by a sheep is not wired
yet and stays behind the existing action mediation.

## 1. what an integration is

An integration is one vendor's **official CLI** that the owner may allow sheeps
to use. The first five are:

| id | official CLI | docs |
|---|---|---|
| `instabox` | `instabox` | https://instabox.sh/docs/quickstart |
| `stripe` | `stripe` | https://docs.stripe.com/stripe-cli |
| `github` | `gh` | https://cli.github.com/manual/gh_auth_status |
| `rclone` | `rclone` | https://rclone.org/install/ |
| `gcloud` | `gcloud` (Google Cloud) | https://cloud.google.com/sdk/docs/install |

sheeps never reads, copies or writes a token, key or password. Each CLI keeps
its own credential store. sheeps asks read-only questions whose answers carry no
credential, and records a non-sensitive grant of its own.

## 2. states

| state | meaning | buttons |
|---|---|---|
| `checking...` | a background check is running | none; the row cannot be used yet |
| `not installed` | no trusted executable on PATH | `install`, `refresh` |
| `needs auth` | installed, but no usable login (or an expired one) | `reauthenticate`, `refresh` (+ `deactivate` when granted) |
| `inactive` | installed and logged in; not activated by the owner | `activate`, `refresh` |
| `active` | installed, logged in and activated by the owner | `deactivate`, `refresh` |
| `error` | the check failed; the summary says why, without secrets | `refresh` |

Every state carries its text badge. States that need the owner are bold, so
`NO_COLOR` keeps the emphasis.

## 3. the model

`crate::integrations` holds the model:

- `Integration` is a trait with `id`, `name`, `binary`, `docs`, `auth`,
  `login_args`, `version_args` and a default `install` that uses the recipe of
  the detected package manager.
- `registry()` lists the integrations in presentation order. A new integration is
  one implementation plus one line in the registry; the TUI and the CLI render it
  without changes.
- `probe_one(id, grants)` builds the `Report` for one integration: state,
  summary, detail lines, the actions allowed for that state, the exact install
  and login commands and the official docs. `probe_all` runs them in parallel for
  the CLI.

## 4. trusted executables

Every program sheeps runs is a `Trusted` executable, validated by
`pin_executable` (the account pinning, reused):

- the PATH is sanitized first: only absolute, non-empty entries, in order;
- a symlink is followed, and its **canonical target** is validated: every
  ancestor directory and the file must be owned by this user (or root) and not
  writable by group or others. Homebrew and the Google Cloud SDK install through
  symlinks, and the target is what is checked. The path that a privileged recipe
  hands to `sudo` is the canonical path the pin walk itself validated, component
  by component; the name is never resolved a second time, so a symlink swapped
  afterwards cannot redirect it;
- the executable is pinned by descriptor and run as `/proc/self/fd/N`, so the
  inode that was validated is the one that runs, even if the path is replaced
  afterwards. A test replaces the file after validation and checks the pinned
  inode ran;
- a missing or untrusted executable is never run. The report says `cli refused`
  with a fixed reason.
- **Descriptor inheritance (known limit).** The pinned descriptor is **not**
  close-on-exec. A script such as `gcloud` runs through `/proc/self/fd/<n>`, and
  its interpreter reads the script by that name, so the descriptor must survive
  `exec`. The descriptor stays open while its `Trusted` handle lives and closes
  when the handle is dropped. A child started by sheeps can see it, which is why
  every program sheeps runs, including `sudo`, is itself a trusted executable and
  is run with a cleared environment.

Pinning is Linux only. Elsewhere the report says that automatic checks and
installs need Linux, and nothing is run.

## 5. probes

Probes run in their own process group, with:

- an **allowlist** environment: `HOME`, `DBUS_SESSION_BUS_ADDRESS`,
  `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `GH_CONFIG_DIR`, `CLOUDSDK_CONFIG`,
  `RCLONE_CONFIG` and the proxy variables, plus a sanitized `PATH`, `NO_COLOR`
  and `TERM=dumb`. No token variable is passed, so `GH_TOKEN`,
  `STRIPE_API_KEY` and similar never reach a child;
- no stdin, a deadline (4 s for auth, 2 s for version), and a byte cap (1 MiB for
  auth, 4 KiB for version);
- a kill of the **whole process group** on timeout or overflow, so no background
  child survives.

Stderr is discarded. Output is data: it is parsed into a count, a boolean or a
fixed phrase, and the text is not shown. The version line is shown only after
sanitizing it, and a line with a word of 24 or more token characters is replaced
by `unknown`.

| CLI | version | auth probe | what is read | what is discarded |
|---|---|---|---|---|
| instabox | `--version` | `ls --json` | exit code; number of sandboxes | names and fields |
| stripe | `--version` | `whoami --json` | `authenticated`; `expires_at` of available keys | profile and device fields; `config --list` is never run because it prints keys |
| gh | `--version` | `auth status --active --hostname github.com --no-refresh` | exit code only: 0 healthy, 1 not logged in or expired | the whole output, which masks the token |
| rclone | `--version` | `listremotes` | number of valid remote names | remote names are validated and not shown |
| gcloud | `--version` | `auth list --format=json` | number of entries with `status` `ACTIVE` | account names, never shown |

Rules that matter for the owner:

- `gh`: `--active` checks only the active account, so another account's problem
  is not reported as this one's; `--no-refresh` means the probe never renews a
  token, so a check cannot change credentials.
- `stripe`: `expires_at` is read as unix seconds. A key that is available and
  expired reads as `needs auth`. Any other format is refused as `error` rather
  than guessed, because a wrong guess would say "signed in" for an expired key.
- An unparseable answer, a non-zero exit where zero is required, a timeout or an
  oversized answer is an `error`, never a success. An old stripe CLI without
  `whoami` is `error` ("update the stripe cli"), not signed out.

Known limits of offline checks: rclone token validity is not verified, so an
expired remote reads as configured; instabox treats an unreachable API as not
signed in.

## 6. background checks and the event loop

Closing the overlay drops every report, pending confirmation and running command,
so the pinned handles they hold are released; results still in flight are dropped
when they arrive. Opening the overlay starts one check per integration on its own thread. The
results travel through a channel that the event loop drains on every tick. Rows
show `checking...` until their result lands. A check still running after 15 s is
reported as `error` ("the check did not finish in time"), so nothing waits
forever. Refresh checks only the selected integration, and `r` ignores a row that is
already checking. Activate and deactivate
never probe: the row changes locally.

## 7. install and login

**Install** is shown as the exact command and runs only after confirmation.

- Recipes are fixed argument lists, with no shell, no pipe and no downloaded
  script. They exist for the package managers the vendor documents (pacman,
  apt-get, dnf, brew). The command is built only from trusted executables:
  privileged recipes run `sudo <manager>`, and both must be trusted. Without
  them, the report says "no trusted install command here; follow the official
  guide" and nothing runs.
- A privileged recipe is built only when the package manager **and every ancestor
  of its path, and `sudo` too,** belong to root (uid 0) and are not writable by
  group or others. `sudo` runs the manager by that same validated path. A manager
  under the owner's home, such as `~/.local/bin/pacman`, is refused and gets no
  install command. sudo's own checks still apply. The password is typed in the terminal; sheeps never supplies it and
  never uses non-interactive sudo.
- instabox's documented installer is `npx instabox@latest`. It also signs in and
  installs agent skills into several home directories, so sheeps shows the guide
  instead of running it.

**Reauthenticate** runs the vendor's own interactive login in the foreground
terminal: `instabox login`, `stripe login`, `gh auth login`, `rclone config`
(for a missing remote) and `gcloud auth login`. sheeps does not type credentials.

**Confirmation.** A confirmation shows the exact command. Its focus starts on
`cancel`, so `enter` cancels. Running needs `y` or a click on `run`. It cannot be
accepted for 300 ms after it appears, so a key already in flight cannot answer it.
Queued keys are discarded when a list or a confirmation appears. The `run` row
sits on the last rows of the body, away from the buttons of the screen under it.

**Terminal handover.** The alternate screen, raw mode and mouse capture are
released; the command's output is shown with a line that says what runs; sheeps
returns when the owner presses enter. The exit code is shown, and the integration
that ran is checked again.

**Ctrl+C during a command.** Before the first confirmed command, SIGINT and
SIGQUIT keep their default behavior. When a command runs, sheeps registers tokio
listeners for both signals, so Ctrl+C reaches the command (it shares the terminal's
process group) and sheeps catches the signal instead of ending. Dropping the
listeners at the end of the command does **not** restore the default handler: tokio
keeps its process-wide handler installed. So after the first confirmed command, the
rest of that sheeps process catches SIGINT and SIGQUIT and discards them. The TUI
reads Ctrl+C as a key while it is in raw mode, so the owner does not notice this.
Non-interactive uses that rely on Ctrl+C ending sheeps are affected by this
limit. This is a known limit, not a restored state.

**Hand-over environment.** A foreground command receives the allowlist plus
`DISPLAY`, `WAYLAND_DISPLAY` and `BROWSER`, so a vendor login can open its page
in the owner's browser. Without a display, the login falls back to printing a URL,
which the owner can open elsewhere. `GH_TOKEN`, `GITHUB_TOKEN`, `STRIPE_API_KEY`
and other token variables are never passed to a probe or a command, so a token in
the owner's environment cannot change what sheeps checks.

## 8. activation

Activation records the owner's permission. It does **not** run anything.

- It writes `[integrations.grants.<id>]` with `active = true`, the flock's
  `workspace` id, `activated_at` (unix milliseconds) and `activated_by = "owner"`
  (one owner per installation).
- It is refused unless the CLI is installed and signed in, and unless onboarding
  has finished. A grant never creates a config.
- Grant changes are read-modify-write under an exclusive lock on
  `config.toml.lock` (created `0600`, never followed as a symlink). This serializes
  grant writers with each other. **It does not lock against the onboarding
  writer:** onboarding writes the config on its own, without this lock. In practice
  onboarding finishes before any grant can be recorded, so the two do not overlap.
  An onboarding rerun that replaces the config while a grant is being written can
  still lose that grant.
- A grant is **not** an execution path. Each use by a sheep still passes through
  the existing action mediation: default deny, the human gate and the turn-aware
  grant. Nothing in this delivery calls an integration from a sheep.

The config is written with the onboarding writer: a fresh `0600` temporary file
in a private directory, synced and renamed over `config.toml`. A config that does
not parse, is a symlink or is not owned by this user is never overwritten. The
schema is versioned (`[integrations] version = 1`). Unknown integrations, unknown
fields (including any credential-like field) and oversized references are
rejected.

## 9. how to use it

TUI:

- `F10` → `integrations`, the palette (`ctrl+k`, then `integrations`) or the
  leader (`ctrl+space`, then `i`).
- `↑` and `↓` move; `enter` opens an integration or runs an action. Mouse: a click
  on a row opens it, a click on an action runs it. A double click never repeats a
  row.
- Confirmation: `y` runs, `enter` runs only when `run` is focused, `esc` or `n`
  cancels. Mouse: the `run` and `cancel` rows.
- `r` checks the integration in view again (in the list: every idle one), and
ignores a row that is still checking. `esc` returns to the list; from the list it
  closes the overlay.

CLI:

```sh
sheeps integrations list [--json]
sheeps integrations show <id> [--json]
sheeps integrations configure <id> --activate | --deactivate [--json]
```

`list` and `show` run the real CLIs in parallel. `show` prints the install and
login commands but never runs them. `configure --activate` refuses with exit code
6 unless the CLI is installed and signed in. Exit codes: 2 usage, 3 config or
store, 6 refused. JSON output passes every string through the same sanitizer as
the screen.

## 10. tests

Tests use fixture executables, never a real CLI, and never read the owner's
config. Fixtures must pass the same pinning checks as real CLIs, which means a
private ancestry. `/tmp` is writable by everyone, so fixtures live under
`$XDG_RUNTIME_DIR` (`/run/user/<uid>`, private to the user, with root-owned
ancestors) when it exists, and under `$HOME` otherwise. Each fixture directory is
`0755` and is removed when its `Scratch` is dropped. Privileged recipes are tested
with user-owned fixtures, which must be refused; the accepting path is covered by
the brew recipe, which needs no `sudo`. Config stores use the temporary directory, which only the
write path inspects. The tests cover: each state, the exact gh flags, expired
logins for gh, stripe and gcloud, stripe key expiry formats, the version and
auth leaks, timeout, oversize, the environment allowlist, closed stdin, the
kill of the process group, executables replaced after validation, quoting in
`display`, the refusal of untrusted sudo or manager, the confirmation focus, the
grace period, input draining and the 80x24 frame.

## 11. not done yet

- Running install and login in a herdr pane instead of the foreground terminal.
- Expiry detection for rclone and instabox without a network call.
- Per-sheep scope. The grant is scoped to the workspace only.
- Wiring a granted integration to sheep actions through the mediation gates.
- GitHub, Exa, Firecrawl and Codex accounts are not in this screen. Codex
  accounts keep their own `sheeps accounts` commands.
- Install recipes cover the package managers listed in section 7. Other systems
  get the manual guide.
