//! The five first integrations. Each is a vendor's official CLI.
//!
//! The auth probes ask read-only questions whose answers carry no credential:
//! an exit code, a boolean, or a count. Output that could hold a secret is
//! discarded without being stored. Logins are the vendor's own interactive
//! commands, started only after the owner confirms.

use std::path::Path;

use crate::accounts::PinnedExecutable;

use super::parse;
use super::process::{self, ExternalCommand, PROBE_LIMIT, PROBE_TIMEOUT, ProbeFailure};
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
    fn auth(&self, binary: &PinnedExecutable) -> Auth {
        match process::probe(binary, &["ls", "--json"], PROBE_LIMIT, PROBE_TIMEOUT) {
            Ok(output) if output.code == Some(0) => match parse::instabox_count(&output.stdout) {
                Ok(count) => Auth::Signed {
                    detail: count_phrase(count, "box", "boxes")
                        + ", free plan shares one box with other projects",
                },
                Err(reason) => Auth::Unknown { reason },
            },
            Ok(_) => Auth::Missing {
                reason: "not signed in, or the instabox api is unreachable",
            },
            Err(failure) => failed(failure),
        }
    }
    fn login(&self, binary: &Path) -> ExternalCommand {
        ExternalCommand::at(binary, &["login"])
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
    fn auth(&self, binary: &PinnedExecutable) -> Auth {
        // `whoami` is offline and reports only the auth state; `config --list`
        // is never run because it prints keys.
        match process::probe(binary, &["whoami", "--json"], PROBE_LIMIT, PROBE_TIMEOUT) {
            Ok(output) => match parse::stripe_authenticated(&output.stdout) {
                Ok(false) => Auth::Missing {
                    reason: "not logged in",
                },
                Ok(true) if output.code == Some(0) => Auth::Signed {
                    detail: "profile ready".to_owned(),
                },
                _ => Auth::Unknown {
                    reason: "stripe whoami gave no usable answer; update the stripe cli",
                },
            },
            Err(failure) => failed(failure),
        }
    }
    fn login(&self, binary: &Path) -> ExternalCommand {
        ExternalCommand::at(binary, &["login"])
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
        "https://cli.github.com/manual"
    }
    fn auth(&self, binary: &PinnedExecutable) -> Auth {
        // Only the exit code is read. The output masks the token and is dropped.
        match process::probe(binary, &["auth", "status"], PROBE_LIMIT, PROBE_TIMEOUT) {
            Ok(output) => match output.code {
                Some(0) => Auth::Signed {
                    detail: "logged in".to_owned(),
                },
                Some(1) => Auth::Missing {
                    reason: "not logged in",
                },
                _ => Auth::Unknown {
                    reason: "gh auth status gave no usable answer",
                },
            },
            Err(failure) => failed(failure),
        }
    }
    fn login(&self, binary: &Path) -> ExternalCommand {
        ExternalCommand::at(binary, &["auth", "login"])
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
    fn auth(&self, binary: &PinnedExecutable) -> Auth {
        // A configured remote is the only signal available offline. Token
        // validity is not checked, so an expired remote reads as signed in.
        match process::probe(binary, &["listremotes"], PROBE_LIMIT, PROBE_TIMEOUT) {
            Ok(output) if output.code == Some(0) => match parse::rclone_remotes(&output.stdout) {
                Ok(0) => Auth::Missing {
                    reason: "no remote configured",
                },
                Ok(count) => Auth::Signed {
                    detail: count_phrase(count, "remote configured", "remotes configured")
                        + ", validity not checked offline",
                },
                Err(reason) => Auth::Unknown { reason },
            },
            Ok(_) => Auth::Unknown {
                reason: "rclone listremotes failed",
            },
            Err(failure) => failed(failure),
        }
    }
    fn login(&self, binary: &Path) -> ExternalCommand {
        ExternalCommand::at(binary, &["config"])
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
    fn auth(&self, binary: &PinnedExecutable) -> Auth {
        match process::probe(
            binary,
            &["auth", "list", "--format=json"],
            PROBE_LIMIT,
            PROBE_TIMEOUT,
        ) {
            Ok(output) if output.code == Some(0) => match parse::gcloud_active(&output.stdout) {
                Ok(0) => Auth::Missing {
                    reason: "no active account",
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
    fn login(&self, binary: &Path) -> ExternalCommand {
        ExternalCommand::at(binary, &["auth", "login"])
    }
}
