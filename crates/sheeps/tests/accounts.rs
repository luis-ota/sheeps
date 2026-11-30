//! End-to-end CLI coverage with a test-only Codex app-server protocol fixture.
//!
//! Production code always spawns the real binary from PATH. The fixture exists
//! only in this test process and never enters the shipped application.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_sheeps");
const SEEDED_TOKEN: &str = "codex-fixture-access-token-never-persist";

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    config: PathBuf,
    bin: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // Under $HOME, not /tmp or the build tree: the pinned-executable check
        // refuses a group-writable ancestor, and the fixture must be trusted.
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
        let root = base.join(format!(
            "sheeps-accounts-{name}-{}-{nanos}",
            std::process::id()
        ));
        let home = root.join("home");
        let data = root.join("data");
        let config = root.join("config");
        let bin = root.join("bin");
        let workspace = root.join("workspace");
        for directory in [&root, &home, &data, &config, &bin, &workspace] {
            fs::create_dir_all(directory).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for directory in [&root, &home, &data, &config, &bin, &workspace] {
                fs::set_permissions(directory, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let fixture = Self {
            root,
            home,
            data,
            config,
            bin,
            workspace,
        };
        fixture.install_codex_fixture();
        fixture
    }

    fn install_codex_fixture(&self) {
        let bun = find_bun();
        let body = r#"import { createInterface } from "node:readline";
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { setTimeout } from "node:timers/promises";
import { basename, join } from "node:path";

const home = process.env.CODEX_HOME;
const accountId = basename(home || ".");
const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
const input = createInterface({ input: process.stdin, crlfDelay: Infinity });

if (process.argv.includes("--version")) {
  process.stdout.write("codex 0.test.1\n", () => process.exit(0));
} else {
  input.on("line", async (line) => {
  const message = JSON.parse(line);
  const { id, method, params = {} } = message;
  if (method === "initialized") return;
  if (method === "initialize") {
    send({ id, result: { userAgent: "codex-test", platformFamily: "unix", platformOs: "linux" } });
    return;
  }
  if (method === "account/login/start") {
    const loginId = `login-${accountId}`;
    send({ id, result: {
      type: params.type,
      loginId,
      verificationUrl: "https://auth.openai.test/device",
      userCode: `CODE-${accountId}`,
      authUrl: `https://auth.openai.test/login/${accountId}`
    }});
    writeFileSync(join(home, "auth.json"), JSON.stringify({ access_token: "codex-fixture-access-token-never-persist" }), { mode: 0o600 });
    send({ method: "account/login/completed", params: { loginId, success: true, error: null } });
    return;
  }
  if (method === "account/read") {
    const authenticated = existsSync(join(home, "auth.json"));
    send({ id, result: {
      account: authenticated ? { type: "chatgpt", email: `${accountId}@example.test`, planType: "plus" } : null,
      requiresOpenaiAuth: true
    }});
    return;
  }
  if (method === "model/list") {
    send({ id, result: { data: [
      { id: "gpt-test", displayName: "gpt test", hidden: false },
      { id: "gpt-other", displayName: "gpt other", hidden: false }
    ], nextCursor: null } });
    return;
  }
  if (method === "account/rateLimits/read") {
    appendFileSync(join(home, "probe-count"), "probe\n");
    const delayPath = join(home, "fixture-probe-delay-ms");
    if (existsSync(delayPath)) await setTimeout(Number(readFileSync(delayPath, "utf8")));
    let primary = { usedPercent: 10, windowDurationMins: 15, resetsAt: Math.floor(Date.now() / 1000) + 3600 };
    const fixturePath = join(home, "fixture-quota.json");
    if (existsSync(fixturePath)) primary = JSON.parse(readFileSync(fixturePath, "utf8"));
    send({ id, result: { rateLimits: { limitId: "codex", primary, secondary: null, rateLimitReachedType: null } } });
    return;
  }
  send({ id, error: { code: -32601, message: "method not supported" } });
  });
}
"#;
        let script = format!("#!{}\n{}", bun.display(), body);
        let path = self.bin.join("codex");
        fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            let mut probe = None;
            for attempt in 0..5 {
                match Command::new(&path)
                    .arg("--version")
                    .env("HOME", &self.home)
                    .output()
                {
                    Ok(output) => {
                        probe = Some(output);
                        break;
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                            && attempt < 4 =>
                    {
                        // A just-written script can briefly be ETXTBSY when several
                        // fixtures launch the shared interpreter in parallel.
                        sleep(Duration::from_millis(50));
                    }
                    Err(error) => panic!("codex fixture starts: {error}"),
                }
            }
            let probe = probe.expect("codex fixture version probe completed");
            assert!(
                probe.status.success(),
                "codex fixture version failed: {}",
                String::from_utf8_lossy(&probe.stderr)
            );
            assert!(String::from_utf8_lossy(&probe.stdout).contains("codex 0.test.1"));
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .current_dir(&self.workspace)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/local/bin:/usr/bin:/bin", self.bin.display()),
            )
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("SHEEPS_CONFIG_DIR", &self.config)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    fn state_path(&self) -> PathBuf {
        self.data.join("sheeps").join("state.sqlite3")
    }

    fn set_quota(&self, account: &Value, used_percent: u64, reset_seconds: i64) {
        let binding = &account["binding"];
        let home = PathBuf::from(binding["engine_home"].as_str().unwrap());
        let quota = serde_json::json!({
            "usedPercent": used_percent,
            "windowDurationMins": 15,
            "resetsAt": reset_seconds
        });
        fs::write(home.join("fixture-quota.json"), quota.to_string()).unwrap();
    }

    fn set_probe_delay(&self, account: &Value, delay_ms: u64) {
        let home = PathBuf::from(account["binding"]["engine_home"].as_str().unwrap());
        fs::write(home.join("fixture-probe-delay-ms"), delay_ms.to_string()).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn find_bun() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is available for the test fixture");
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join("bun");
        if candidate.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if candidate
                    .metadata()
                    .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
                {
                    return candidate.canonicalize().unwrap_or(candidate);
                }
            }
            #[cfg(not(unix))]
            return candidate;
        }
    }
    let fallback = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".bun/bin/bun"));
    if let Some(fallback) = fallback.filter(|path| path.is_file()) {
        return fallback;
    }
    panic!("bun is required for the Codex protocol test fixture");
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json(output: &Output) -> Value {
    let text = stdout(output);
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_else(|| panic!("no stdout; stderr: {}", stderr(output)));
    serde_json::from_str(line).unwrap_or_else(|error| panic!("invalid json: {error}; line={line}"))
}

fn assert_success(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        stdout(output),
        stderr(output)
    );
}

fn add(fixture: &Fixture, label: &str) -> Value {
    let output = fixture.run(&[
        "accounts",
        "add",
        "--label",
        label,
        "--device-code",
        "--login-timeout-secs",
        "5",
        "--json",
    ]);
    assert_success(&output);
    assert!(stderr(&output).contains("device code:"));
    assert!(!stdout(&output).contains("auth.openai.test"));
    json(&output)["account"].clone()
}

fn unix_seconds_after(seconds: i64) -> i64 {
    (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64)
        .saturating_add(seconds)
}

#[test]
fn enrolls_two_isolated_accounts_without_persisting_tokens() {
    let fixture = Fixture::new("enroll");
    let first = add(&fixture, "primary");
    let second = add(&fixture, "secondary");
    assert_ne!(first["account_id"], second["account_id"]);
    assert_ne!(
        first["binding"]["engine_home"],
        second["binding"]["engine_home"]
    );
    assert_eq!(first["state"], "ready");
    assert_eq!(second["state"], "ready");
    assert_eq!(first["binding"]["continuity_mode"], "opaque_cli");

    for account in [&first, &second] {
        let home = PathBuf::from(account["binding"]["engine_home"].as_str().unwrap());
        assert!(home.join("auth.json").exists());
        let config = fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(config.contains("cli_auth_credentials_store = \"file\""));
        assert!(!config.contains(SEEDED_TOKEN));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&home).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(home.join("config.toml"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    let database = fs::read(fixture.state_path()).unwrap();
    assert!(!String::from_utf8_lossy(&database).contains(SEEDED_TOKEN));
    let list = fixture.run(&["accounts", "list", "--json"]);
    assert_success(&list);
    assert_eq!(json(&list)["accounts"].as_array().unwrap().len(), 2);
    assert!(!stdout(&list).contains("@example.test"));
}

#[test]
fn list_and_inspect_are_pure_reads() {
    let fixture = Fixture::new("reads");
    let account = add(&fixture, "primary");
    let home = PathBuf::from(account["binding"]["engine_home"].as_str().unwrap());
    let before = fs::read_to_string(home.join("probe-count")).unwrap();
    let inspect = fixture.run(&[
        "accounts",
        "inspect",
        account["account_id"].as_str().unwrap(),
        "--json",
    ]);
    assert_success(&inspect);
    let list = fixture.run(&["accounts", "list", "--json"]);
    assert_success(&list);
    assert_eq!(
        fs::read_to_string(home.join("probe-count")).unwrap(),
        before
    );
}

#[test]
fn forced_limit_rotates_to_the_other_account() {
    let fixture = Fixture::new("rotate");
    let first = add(&fixture, "primary");
    let second = add(&fixture, "secondary");
    fixture.set_quota(&first, 100, unix_seconds_after(3600));
    fixture.set_quota(&second, 10, unix_seconds_after(3600));
    let check = fixture.run(&["accounts", "check", "--all", "--json"]);
    assert_success(&check);

    let route = fixture.run(&[
        "accounts",
        "route",
        "--run-id",
        "run-rotate",
        "--model",
        "gpt-test",
        "--json",
    ]);
    assert_success(&route);
    let admission = &json(&route)["admission"];
    assert_eq!(admission["state"], "selected");
    assert_eq!(
        admission["account_id"],
        second["account_id"].as_str().unwrap()
    );
}

#[test]
fn exhausted_pool_waits_durably_and_coordinator_recovers_after_resume() {
    let fixture = Fixture::new("wait");
    let first = add(&fixture, "primary");
    let second = add(&fixture, "secondary");
    fixture.set_quota(&first, 100, unix_seconds_after(60));
    fixture.set_quota(&second, 100, unix_seconds_after(-1));
    let check = fixture.run(&["accounts", "check", "--all", "--json"]);
    assert_success(&check);
    let route = fixture.run(&[
        "accounts", "route", "--run-id", "run-wait", "--model", "gpt-test", "--json",
    ]);
    assert_success(&route);
    let admission = &json(&route)["admission"];
    assert_eq!(admission["state"], "waiting");
    assert_eq!(admission["reason"], "capacity");
    let ticket_id = admission["ticket_id"].as_str().unwrap();
    assert!(admission["wake_at_ms"].as_i64().unwrap() > 0);

    let pool = fixture.run(&["pools", "inspect", "--json"]);
    assert_success(&pool);
    assert_eq!(
        json(&pool)["pool"]["waiting_tickets"][0]["ticket_id"],
        ticket_id
    );

    let pause = fixture.run(&["accounts", "wait", "pause", ticket_id, "--json"]);
    assert_success(&pause);
    assert_eq!(json(&pause)["ticket"]["state"], "paused");
    fixture.set_quota(&first, 0, unix_seconds_after(3600));
    fixture.set_quota(&second, 0, unix_seconds_after(3600));
    let paused_tick = fixture.run(&["accounts", "coordinator", "--once", "--json"]);
    assert_success(&paused_tick);
    assert_eq!(json(&paused_tick)["processed"], 0);

    let resume = fixture.run(&["accounts", "wait", "resume", ticket_id, "--json"]);
    assert_success(&resume);
    // Auto-continue is disabled by default: coordinator holds the due ticket
    // until the user opts in once or enables global auto-continue.
    let held = fixture.run(&["accounts", "coordinator", "--once", "--json"]);
    assert_success(&held);
    assert_eq!(json(&held)["processed"], 0);
    let still_waiting = fixture.run(&["accounts", "wait", "inspect", ticket_id, "--json"]);
    assert_success(&still_waiting);
    assert_eq!(json(&still_waiting)["ticket"]["state"], "waiting");

    let opt_in = fixture.run(&[
        "accounts",
        "wait",
        "auto-continue",
        ticket_id,
        "--once",
        "--json",
    ]);
    assert_success(&opt_in);
    assert_eq!(json(&opt_in)["choice"], "once");
    assert_eq!(json(&opt_in)["config_auto_continue"], false);
    assert_eq!(json(&opt_in)["ticket"]["auto_continue_once"], true);

    let recovered = fixture.run(&["accounts", "coordinator", "--once", "--json"]);
    assert_success(&recovered);
    assert_eq!(json(&recovered)["processed"], 1);
    let inspect = fixture.run(&["accounts", "wait", "inspect", ticket_id, "--json"]);
    assert_success(&inspect);
    assert_eq!(json(&inspect)["ticket"]["state"], "admitted");
}

#[test]
fn expired_lease_requires_cli_reconcile_before_capacity_is_reused() {
    let fixture = Fixture::new("lease-reconcile");
    let account = add(&fixture, "primary");
    let account_id = account["account_id"].as_str().unwrap();

    let leased = fixture.run(&[
        "accounts",
        "route",
        "--run-id",
        "run-expired",
        "--model",
        "gpt-test",
        "--lease-ttl-secs",
        "1",
        "--json",
    ]);
    assert_success(&leased);
    let admission = &json(&leased)["admission"];
    assert_eq!(admission["state"], "selected");
    assert_eq!(admission["account_id"], account_id);
    let lease_id = admission["lease_id"].as_str().unwrap().to_owned();
    let fencing_token = admission["fencing_token"].as_u64().unwrap().to_string();

    sleep(Duration::from_millis(1_200));
    let before = fixture.run(&["accounts", "lease", "inspect", &lease_id, "--json"]);
    assert_success(&before);
    assert_eq!(json(&before)["lease"]["status"], "expired");

    // Expiry is not proof the executor stopped: neither heartbeat nor a new
    // reservation may silently reuse the still-open capacity.
    let heartbeat = fixture.run(&[
        "accounts",
        "lease",
        "heartbeat",
        &lease_id,
        "--fencing-token",
        &fencing_token,
        "--lease-ttl-secs",
        "60",
        "--json",
    ]);
    assert_eq!(heartbeat.status.code(), Some(6));

    let waiting = fixture.run(&[
        "accounts", "route", "--run-id", "run-wait", "--model", "gpt-test", "--json",
    ]);
    assert_success(&waiting);
    let admission = &json(&waiting)["admission"];
    assert_eq!(admission["state"], "waiting");
    assert_eq!(admission["reason"], "capacity");
    let ticket_id = admission["ticket_id"].as_str().unwrap().to_owned();

    let stale_token = fixture.run(&[
        "accounts",
        "lease",
        "reconcile",
        &lease_id,
        "--fencing-token",
        "999999",
        "--action",
        "abandon",
        "--reason",
        "executor lost",
        "--json",
    ]);
    assert_eq!(stale_token.status.code(), Some(6));

    let reconciled = fixture.run(&[
        "accounts",
        "lease",
        "reconcile",
        &lease_id,
        "--fencing-token",
        &fencing_token,
        "--action",
        "abandon",
        "--reason",
        "executor lost",
        "--json",
    ]);
    assert_success(&reconciled);
    assert_eq!(json(&reconciled)["lease"]["status"], "reconciled");
    assert_eq!(
        json(&reconciled)["lease"]["reconciliation_state"],
        "reconciled"
    );

    let enable = fixture.run(&["settings", "auto-continue", "on", "--json"]);
    assert_success(&enable);
    assert_eq!(json(&enable)["limits"]["auto_continue"], true);

    let tick = fixture.run(&["accounts", "coordinator", "--once", "--json"]);
    assert_success(&tick);
    assert_eq!(json(&tick)["processed"], 1);
    let admitted = fixture.run(&["accounts", "wait", "inspect", &ticket_id, "--json"]);
    assert_success(&admitted);
    assert_eq!(json(&admitted)["ticket"]["state"], "admitted");
    let reused = fixture.run(&["accounts", "inspect", account_id, "--json"]);
    assert_success(&reused);
    assert_eq!(json(&reused)["account"]["active_leases"], 1);

    let disable = fixture.run(&["settings", "auto-continue", "off", "--json"]);
    assert_success(&disable);
    assert_eq!(json(&disable)["limits"]["auto_continue"], false);
    let shown = fixture.run(&["settings", "show", "--json"]);
    assert_success(&shown);
    assert_eq!(json(&shown)["limits"]["auto_continue"], false);
}

#[test]
fn disable_and_remove_are_immediate_tombstones() {
    let fixture = Fixture::new("controls");
    let account = add(&fixture, "primary");
    let id = account["account_id"].as_str().unwrap();
    let disabled = fixture.run(&["accounts", "disable", id, "--json"]);
    assert_success(&disabled);
    assert_eq!(json(&disabled)["account"]["state"], "disabled");
    let enabled = fixture.run(&["accounts", "enable", id, "--json"]);
    assert_success(&enabled);
    assert_eq!(json(&enabled)["account"]["state"], "ready");
    let removed = fixture.run(&["accounts", "remove", id, "--json"]);
    assert_success(&removed);
    assert_eq!(json(&removed)["account"]["state"], "removed");
    assert_eq!(json(&removed)["upstream_revoked"], false);
    let list = fixture.run(&["accounts", "list", "--json"]);
    assert_success(&list);
    assert!(json(&list)["accounts"].as_array().unwrap().is_empty());
    let all = fixture.run(&["accounts", "list", "--include-removed", "--json"]);
    assert_success(&all);
    assert_eq!(json(&all)["accounts"].as_array().unwrap().len(), 1);
}

#[test]
fn disabled_account_cannot_be_logged_in_or_enabled_from_ready() {
    let fixture = Fixture::new("disabled-login");
    let account = add(&fixture, "primary");
    let id = account["account_id"].as_str().unwrap();
    let enabled_while_ready = fixture.run(&["accounts", "enable", id, "--json"]);
    assert_eq!(enabled_while_ready.status.code(), Some(6));
    assert!(stderr(&enabled_while_ready).contains("not allowed"));

    let disabled = fixture.run(&["accounts", "disable", id, "--json"]);
    assert_success(&disabled);
    let login = fixture.run(&[
        "accounts",
        "login",
        id,
        "--device-code",
        "--login-timeout-secs",
        "5",
        "--json",
    ]);
    assert_eq!(login.status.code(), Some(6));
    assert!(stderr(&login).contains("cannot log in"));
    let inspect = fixture.run(&["accounts", "inspect", id, "--json"]);
    assert_success(&inspect);
    assert_eq!(json(&inspect)["account"]["state"], "disabled");
}

#[test]
fn concurrent_probes_are_serialized_per_account() {
    let fixture = Fixture::new("concurrent-probe");
    let account = add(&fixture, "primary");
    fixture.set_probe_delay(&account, 2_000);
    let home = PathBuf::from(account["binding"]["engine_home"].as_str().unwrap());
    // Enrollment already performed one probe; count only the two checks below.
    fs::write(home.join("probe-count"), "").unwrap();
    let id = account["account_id"].as_str().unwrap();
    let first = fixture
        .command()
        .args(["accounts", "check", id, "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let second = fixture
        .command()
        .args(["accounts", "check", id, "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let first_output = first.wait_with_output().unwrap();
    let second_output = second.wait_with_output().unwrap();
    let mut statuses = [first_output.status.code(), second_output.status.code()];
    statuses.sort_unstable();
    assert_eq!(statuses, [Some(0), Some(6)]);
    let blocked = if first_output.status.success() {
        &second_output
    } else {
        &first_output
    };
    assert!(stderr(blocked).contains("already in progress"));
    assert_eq!(
        fs::read_to_string(home.join("probe-count"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[cfg(target_os = "linux")]
#[test]
fn device_code_login_is_visible_through_a_real_pty() {
    let fixture = Fixture::new("pty");
    let shell_command = format!(
        "{} accounts add --label pty --device-code --login-timeout-secs 5 --json",
        BIN
    );
    let output = Command::new("script")
        .args(["-q", "-e", "-c", &shell_command, "/dev/null"])
        .current_dir(&fixture.workspace)
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/local/bin:/usr/bin:/bin", fixture.bin.display()),
        )
        .env("HOME", &fixture.home)
        .env("XDG_DATA_HOME", &fixture.data)
        .env("XDG_CONFIG_HOME", &fixture.config)
        .env("SHEEPS_CONFIG_DIR", &fixture.config)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert_success(&output);
    let text = stdout(&output);
    assert!(text.contains("device code:"));
    assert!(text.contains("verification url:"));
    assert!(text.contains("\"state\":\"ready\""));
}
