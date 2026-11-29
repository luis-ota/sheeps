# Engine `agy` (Google Antigravity CLI)

Status: **implemented, partial.** The `agy` engine id is known to onboarding and
to `sheeps chat --adapter agy`. It is an engine for a sheep, not an integration
like `gh` or `rclone`: it runs the agy terminal app inside a chat terminal, and
sheeps does not drive its API.

## Supported

- **Detection, read-only.** `sheeps init` and the onboarding screen find `agy`
  on `PATH` in a trusted directory. It is listed as installed with its login
  **not checked**. It is never reported as signed in, and never as signed out.
- **Explicit choice only.** `agy` is never recommended and never chosen
  automatically. Select it with `sheeps init --engine agy`, with
  `SHEEPS_ENGINE=agy`, or on the onboarding screen after the other verified
  engines. A config that names it records `login_unchecked = true`.
- **No execution during detection.** `agy` is not run during detection: no
  `--version` probe, no `models`, `conversations` or `auth` call, and no network
  request from sheeps.
- **Chat.** `sheeps chat --adapter agy` with no command after `--` launches
  `agy` (the binary name only) in the chat terminal. The sheep runs through the
  same clean-environment prefix as every other sheep.

## Not supported

- sheeps does not sign in, sign out, store, copy or read agy credentials,
  settings or conversation history.
- No account pool, quota routing or failover for agy. `sheeps accounts` and
  `sheeps pools` are Codex/OpenAI only.
- No model catalog: agy has no local model list in sheeps, so onboarding runs
  in its degraded-models mode and agy cannot be a fallback engine.
- No stream or token parsing. The chat adapter is opaque: the turn ends when
  the status says so, as for other CLIs.
- sheeps adds no permission or mode flag. It never passes
  `--dangerously-skip-permissions`, `--mode auto`, `--sandbox`, `--print` or
  `acp`. agy starts in its own default mode, and its permission prompts appear
  in the chat terminal.
- `gemini` is a different engine (the Gemini CLI). `agy` is not an alias of it.

## Use it

1. Install the official agy CLI and sign in with it (not through sheeps):

   ```sh
   curl -fsSL https://antigravity.google/cli/install.sh | bash
   agy   # finish the sign-in in its own terminal
   ```

   Sign-in options are in the official guide:
   <https://antigravity.google/docs/install>. Over SSH, agy prints a URL to open
   on another device. To sign out, run `/logout` inside agy.

2. Choose the engine explicitly. sheeps cannot check the login, so you confirm it:

   ```sh
   sheeps init --engine agy --json
   ```

3. Chat with an agy sheep. This needs the herdr client (`hc`), as chat does today:

   ```sh
   sheeps bots add mimosa
   sheeps chat --bot mimosa --adapter agy
   ```

   Without a command after `--`, `--adapter agy` starts `agy`. An explicit
   command after `--` always wins.

## Known limitations

- The chat sandbox runs every sheep with `env -i` and re-injects only the
  allowlisted variables (`DEFAULT_ENV_ALLOWLIST` in
  `crates/sheeps-herdr/src/chat.rs`). `HOME` and `XDG_*` pass. These do **not**
  pass: `GEMINI_API_KEY`, `GOOGLE_API_KEY`, every `GOOGLE_*` variable (including
  `GOOGLE_GENAI_USE_VERTEXAI` and `GOOGLE_CLOUD_PROJECT`), `AGY_ADC_AUTH`, and the
  D-Bus session address that the keyring needs.
- Consequently, inside `sheeps chat` these agy modes are **not supported**:
  the Gemini API key mode (`GEMINI_API_KEY`, with `modelProvider` set to
  `gemini`), the Application Default Credentials mode (`AGY_ADC_AUTH`, with
  `gcloud` credentials), and the Gemini Enterprise / Google Cloud variables. The
  keyring sign-in is also not supported there, because the D-Bus address is
  missing. Run agy in a terminal outside sheeps for those modes, or use the
  account sign-in that works without them. Whether that account sign-in works
  inside the chat was not tested against a live agy session.
- sheeps does not widen the allowlist for an engine. Doing so would forward
  credentials to every sheep and is a separate security decision.
- The login may expire or be removed outside sheeps. sheeps does not notice.
  Check it with `agy` itself.

## Provenance

- Binary: `~/.local/bin/agy`, an ELF executable, installed by the official
  installer. The Google Antigravity getting-started guide names that installer
  and that default path: <https://antigravity.google/docs/getting-started>
  (checked 2026-11-29).
- The local `agy --help` lists the same kind of agent CLI as the docs (print mode,
  conversations, models, ACP, plugins, MCP). sheeps did not run `agy --version`
  or any login, model or network call to confirm this. No published checksum
  was checked.
- The engine id is `agy`, the binary name, following the other engines
  (`opencode`, `codex`, `claude`, `gemini`, `aider`). No alias is registered.
