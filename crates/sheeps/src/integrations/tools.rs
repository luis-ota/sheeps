//! The five first integrations. Each is a vendor's official CLI.
//!
//! The auth probes ask read-only questions whose answers carry no credential:
//! an exit code, a boolean, a count or a fixed phrase. Output that could hold a
//! secret is discarded without being stored. Logins are the vendor's own
//! interactive commands, started only after the owner confirms.

use super::parse;
use super::process::{self, AUTH_TIMEOUT, PROBE_LIMIT, ProbeFailure, Trusted};
use super::{Auth, Integration, count_phrase};

pub struct Instabox;
pub struct Stripe;
pub struct Github;
pub struct Rclone;
pub struct Gcloud;

fn failed(failure: ProbeFailure) -> Auth {
    Auth::Unknown {
        reason: failure.reason(),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

impl Integration for Instabox {
    fn id(&self) -> &'static str {
        "instabox"
    }
    fn name(&self) -> &'static str {
        "instabox"
    }
    fn binary(&self) -> &'static str {
        "instabox"
    }
    fn docs(&self) -> &'static str {
        "https://instabox.sh/docs/quickstart"
    }
    fn auth(&self, binary: &Trusted) -> Auth {
        if let Some(auth_path) = instabox_auth_path()
            && let Ok(bytes) = std::fs::read(&auth_path)
            && parse::instabox_auth_expired(&bytes, now_secs())
        {
            return Auth::Missing {
                reason: "instabox session expired",
            };
        }
        match process::probe(binary, &["ls", "--json"], PROBE_LIMIT, AUTH_TIMEOUT) {
            Ok(output) if output.code == Some(0) => match parse::instabox_count(&output.stdout) {
                Ok(count) => Auth::Signed {
                    detail: count_phrase(count, "box", "boxes")
                        + ", free plan shares one box with other projects",
                },
                Err(reason) => Auth::Unknown { reason },
            },
            Ok(_) => Auth::Missing {
                reason: "not signed in, expired, or the instabox api is unreachable",
            },
            Err(failure) => failed(failure),
        }
    }
    fn login_args(&self) -> &'static [&'static str] {
        &["login"]
    }
}

impl Integration for Stripe {
    fn id(&self) -> &'static str {
        "stripe"
    }
    fn name(&self) -> &'static str {
        "stripe"
    }
    fn binary(&self) -> &'static str {
        "stripe"
    }
    fn docs(&self) -> &'static str {
        "https://docs.stripe.com/stripe-cli"
    }
    fn auth(&self, binary: &Trusted) -> Auth {
        // `whoami` is offline and reports only the auth state. `config --list`
        // is never run because it prints keys.
        match process::probe(binary, &["whoami", "--json"], PROBE_LIMIT, AUTH_TIMEOUT) {
            Ok(output) => match parse::stripe_status(&output.stdout, now_secs()) {
                Ok(status) if !status.authenticated => Auth::Missing {
                    reason: "not logged in",
                },
                Ok(status) if status.expired => Auth::Missing {
                    reason: "a stripe key expired; run stripe login again",
                },
                Ok(_) if output.code == Some(0) => Auth::Signed {
                    detail: "profile ready".to_owned(),
                },
                _ => Auth::Unknown {
                    reason: "stripe whoami gave no usable answer; update the stripe cli",
                },
            },
            Err(failure) => failed(failure),
        }
    }
    fn login_args(&self) -> &'static [&'static str] {
        &["login"]
    }
}

impl Integration for Github {
    fn id(&self) -> &'static str {
        "github"
    }
    fn name(&self) -> &'static str {
        "github"
    }
    fn binary(&self) -> &'static str {
        "gh"
    }
    fn docs(&self) -> &'static str {
        "https://cli.github.com/manual/gh_auth_status"
    }
    fn auth(&self, binary: &Trusted) -> Auth {
        // Checks only the active account on github.com, without refreshing a
        // token (`--no-refresh`) and without the other accounts. Exit 0 means
        // healthy, 1 means not logged in or an expired token. Output is dropped.
        let args = [
            "auth",
            "status",
            "--active",
            "--hostname",
            "github.com",
            "--no-refresh",
        ];
        match process::probe(binary, &args, PROBE_LIMIT, AUTH_TIMEOUT) {
            Ok(output) => match output.code {
                Some(0) => Auth::Signed {
                    detail: "logged in".to_owned(),
                },
                Some(1) => Auth::Missing {
                    reason: "not logged in, or the token expired",
                },
                _ => Auth::Unknown {
                    reason: "gh auth status gave no usable answer",
                },
            },
            Err(failure) => failed(failure),
        }
    }
    fn login_args(&self) -> &'static [&'static str] {
        &["auth", "login"]
    }
}

impl Integration for Rclone {
    fn id(&self) -> &'static str {
        "rclone"
    }
    fn name(&self) -> &'static str {
        "rclone"
    }
    fn binary(&self) -> &'static str {
        "rclone"
    }
    fn docs(&self) -> &'static str {
        "https://rclone.org/install/"
    }
    fn auth(&self, binary: &Trusted) -> Auth {
        match process::probe(binary, &["listremotes"], PROBE_LIMIT, AUTH_TIMEOUT) {
            Ok(output) if output.code == Some(0) => match parse::rclone_remotes(&output.stdout) {
                Ok(0) => Auth::Missing {
                    reason: "no remote configured",
                },
                Ok(count) => {
                    if let Some(conf_path) = rclone_config_path()
                        && let Ok(text) = std::fs::read_to_string(&conf_path)
                        && parse::rclone_has_expired_token(&text, now_secs())
                    {
                        return Auth::Missing {
                            reason: "rclone token expired",
                        };
                    }
                    Auth::Signed {
                        detail: count_phrase(count, "remote configured", "remotes configured"),
                    }
                }
                Err(reason) => Auth::Unknown { reason },
            },
            Ok(_) => Auth::Unknown {
                reason: "rclone listremotes failed",
            },
            Err(failure) => failed(failure),
        }
    }
    fn login_args(&self) -> &'static [&'static str] {
        // With no remote, `config` opens the wizard. Reconnecting one remote
        // needs its name, which sheeps does not read here.
        &["config"]
    }
}

impl Integration for Gcloud {
    fn id(&self) -> &'static str {
        "gcloud"
    }
    fn name(&self) -> &'static str {
        "google cloud"
    }
    fn binary(&self) -> &'static str {
        "gcloud"
    }
    fn docs(&self) -> &'static str {
        "https://cloud.google.com/sdk/docs/install"
    }
    fn auth(&self, binary: &Trusted) -> Auth {
        match process::probe(
            binary,
            &["auth", "list", "--format=json"],
            PROBE_LIMIT,
            AUTH_TIMEOUT,
        ) {
            Ok(output) if output.code == Some(0) => match parse::gcloud_active(&output.stdout) {
                Ok(0) => Auth::Missing {
                    reason: "no active account, or the credentials expired",
                },
                Ok(_) => Auth::Signed {
                    detail: "active account".to_owned(),
                },
                Err(reason) => Auth::Unknown { reason },
            },
            Ok(_) => Auth::Unknown {
                reason: "gcloud auth list failed",
            },
            Err(failure) => failed(failure),
        }
    }
    fn login_args(&self) -> &'static [&'static str] {
        &["auth", "login"]
    }
}

fn rclone_config_path() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("RCLONE_CONFIG").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(path));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(xdg).join("rclone/rclone.conf"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| std::path::PathBuf::from(home).join(".config/rclone/rclone.conf"))
}

fn instabox_auth_path() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("INSTABOX_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(dir).join("auth.json"));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(xdg).join("instabox/auth.json"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| std::path::PathBuf::from(home).join(".config/instabox/auth.json"))
}
