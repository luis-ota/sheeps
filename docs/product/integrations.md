# Integrations

**Status:** first delivery. Detection, probes, confirmed install and login, and
the activation record are implemented. Use of an integration by a sheep is not
wired yet and stays behind the existing action mediation.

## 1. what an integration is

An integration is one vendor's **official CLI** that the owner may allow sheeps
to use. The first five are:

| id | official CLI | official docs |
|---|---|---|
| `instabox` | `instabox` | https://instabox.sh/docs/quickstart |
| `stripe` | `stripe` | https://docs.stripe.com/stripe-cli |
| `github` | `gh` | https://cli.github.com/manual |
| `rclone` | `rclone` | https://rclone.org/install/ |
| `gcloud` | `gcloud` (Google Cloud) | https://cloud.google.com/sdk/docs/install |

sheeps never reads, copies or writes a token, key or password. Each CLI keeps
its own credential store. sheeps only asks read-only questions whose answers
carry no credential, and records a non-sensitive grant of its own.

## 2. states

| state | meaning | buttons |
|---|---|---|
| `not installed` | the CLI is not on PATH through a trusted path | `install`, `refresh` |
| `needs auth` | installed, but the CLI reports no usable login | `reauthenticate`, `refresh` (+ `deactivate` when granted) |
| `inactive` | installed and logged in; the owner has not activated it | `activate`, `refresh` |
| `active` | installed, logged in and activated by the owner | `deactivate`, `refresh` |
| `error` | the check failed; the summary says why, without secrets | `refresh` |

Every state carries its text badge. Color is never the only signal, and the
states that need the owner are bold so `NO_COLOR` keeps the emphasis.

## 3. the model

`crate::integrations` holds the model:

- `Integration` is a trait with `id`, `name`, `binary`, `docs`, `auth`, `login`
  and a default `install` that reads the recipe for the detected package manager.
- `registry()` lists the integrations in presentation order. A new integration is
  one implementation plus one line in the registry; the TUI and the CLI render it
  without changes.
- `probe_all` builds a `Report` per integration: state, summary, detail lines,
  the actions allowed for that state, the exact install and login commands and
  the official docs.

## 4. trusted executables

Detection reuses the account pinning from `accounts` (`pin_executable`). For each
PATH entry that is absolute:

- a symlink named like the CLI is refused;
- every ancestor directory and the file itself must be owned by this user (or
  root) and not writable by group or others;
- the executable is pinned by descriptor and run through `/proc/self/fd`, so the
  validated inode is the one that runs.

A refused executable is never run. The report says `cli refused` with a fixed
reason.

## 5. probes

Probes run with a cleared environment (`PATH` and `HOME` only), `NO_COLOR`,
no stdin, a deadline (5 s for auth, 3 s for version) and a byte cap (1 MiB for
auth, 4 KiB for version). Stderr is discarded. Output is data: it is parsed into
a count, a boolean or a fixed phrase, and the text is never shown.

| CLI | version | auth probe | what is read | what is discarded |
|---|---|---|---|---|
| instabox | `--version` | `ls --json` | exit code; number of sandboxes | sandbox names and fields |
| stripe | `--version` | `whoami --json` | `authenticated` boolean | profile and device fields; `config --list` is never run because it prints keys |
| gh | `--version` | `auth status` | exit code only (0 signed in, 1 not) | the whole output, which masks the token |
| rclone | `--version` | `listremotes` | number of valid remote names | remote names are validated and not shown |
| gcloud | `--version` | `auth list --format=json` | number of entries with `status` `ACTIVE` | account names, never shown |

An unparseable answer, a non-zero exit where a zero is required, a timeout or an
oversized answer is an `error`, never a success. An old stripe CLI without
`whoami` reads as `error` with "update the stripe cli", not as signed out.

Known limits of offline checks: rclone validity is not verified, so an expired
remote reads as signed in; instabox treats an unreachable API as not signed in.

## 6. install and login

**Install** is shown as the exact command and runs only after confirmation.

- Recipes are fixed argv arrays. There is no shell, no pipe and no downloaded
  script. A recipe exists per package manager (`pacman`, `apt-get`, `dnf`,
  `brew`) when the vendor documents one; otherwise the report says
  "no automatic command here; follow the official guide" and nothing runs.
- Privileged commands start with `sudo`. The command runs in the foreground
  terminal, so the owner types the password. sheeps never supplies it and never
  uses non-interactive sudo.
- instabox's documented installer is `npx instabox@latest`. It also signs in and
  installs agent skills into several home directories, so sheeps does not run it.
  It shows the official guide instead.

**Reauthenticate** runs the vendor's own interactive login in the same foreground
terminal: `instabox login`, `stripe login`, `gh auth login`, `rclone config`
(for a missing remote) and `gcloud auth login`. sheeps does not type credentials.

Foreground runs take the terminal the way an attached shell does: the alternate
screen, raw mode and mouse capture are released, the command's output is shown
with a line that says what runs, and sheeps returns after the owner presses enter.
The exit code is shown and the integrations are probed again.

## 7. activation

Activation records the owner's permission. It does **not** run anything.

- It writes `[integrations.grants.<id>]` with `active = true`, the flock's
  `workspace` id, `activated_at` (unix milliseconds) and `activated_by = "owner"`
  (one owner per installation).
- It is refused unless the CLI is installed and signed in, and unless onboarding
  has finished. A missing config is never created by a grant.
- Deactivation removes the grant.
- A grant is **not** an execution path. Each use by a sheep still passes through
  the existing action mediation: default deny, the human gate and the turn-aware
  grant. Nothing in this delivery calls an integration from a sheep.

The config is written with the onboarding writer: a fresh `0600` temporary file
in a private directory, synced and renamed over `config.toml`. A config that does
not parse, is a symlink or is not owned by this user is never overwritten. The
schema is versioned (`[integrations] version = 1`), and unknown integrations,
unknown fields (including any credential-like field) and oversized references are
rejected.

## 8. how to use it

TUI:

- `F10` → `integrations`, the palette (`ctrl+k`, then `integrations`) or the
  leader (`ctrl+space`, then `i`).
- `↑`/`↓` or `j`/`k` move, `enter` opens an integration or runs an action. Mouse:
  a click on a row opens it, a click on an action runs it. A double click never
  repeats a row.
- Confirmation: `enter` or `y` runs, `esc` or `n` cancels. Mouse: the `run` and
  `cancel` rows.
- `r` probes again. `esc` returns to the list; from the list it closes the overlay.

CLI:

```sh
sheeps integrations list [--json]
sheeps integrations show <id> [--json]
sheeps integrations configure <id> --activate | --deactivate [--json]
```

`list` and `show` probe the real CLIs. `show` prints the install and login
commands but never runs them. `configure --activate` refuses with exit code 6
unless the CLI is installed and signed in. Exit codes: 2 usage, 3 config or
store, 6 refused.

## 9. not done yet

- Running install and login in a herdr pane instead of the foreground terminal.
  The foreground path reuses no herdr infrastructure.
- Expiry detection for rclone and instabox. Offline checks cannot see an expired
  token without a network call.
- Per-sheep scope. The grant is scoped to the workspace only.
- Wiring a granted integration to sheep actions through the mediation gates.
- GitHub, Exa, Firecrawl and Codex accounts are not in this screen. Codex
  accounts keep their own `sheeps accounts` commands.
- The probes run synchronously when the overlay opens (up to about 5 s for each
  CLI). A background probe is the next step.
- Install recipes cover the package managers listed in section 6. Other systems
  get the manual guide.
