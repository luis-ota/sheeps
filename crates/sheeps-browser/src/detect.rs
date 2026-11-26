//! Browse detection, version gate, and health snapshot.
//!
//! The browser cell pins Browse. Detection is read-only: `--version` and
//! `status --json`. It never reads the relay token, a profile, or the MCP
//! catalog, and it never installs or updates anything.

use std::path::{Path, PathBuf};

use semver::Version;

use crate::adapter::cli::{CommandRunner, SystemCommandRunner};
use crate::error::{BrowserError, BrowserResult};

/// Version pinned by the browser cell.
pub const PINNED_VERSION: &str = "0.1.5";
/// Oldest supported version.
pub const MINIMUM_VERSION: &str = "0.1.5";
/// Highest version in the tested series.
pub const TESTED_SERIES: &str = "0.1";

/// Compatibility verdict for a detected Browse version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionVerdict {
    /// Exact pinned version.
    Pinned,
    /// Newer patch in the tested series.
    NewerInSeries,
    /// A newer minor or major; contract tests are required.
    Untested,
}

/// Result of a read-only probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedBrowse {
    /// Version string reported by Browse.
    pub version: String,
    /// Compatibility verdict.
    pub verdict: VersionVerdict,
    /// Whether a browser/extension is connected.
    pub connected: bool,
}

impl DetectedBrowse {
    /// Whether the gateway may serve traffic without an update review.
    pub fn is_supported(&self) -> bool {
        self.verdict != VersionVerdict::Untested
    }

    /// Whether a run can use the browser now.
    pub fn is_ready(&self) -> bool {
        self.connected && self.is_supported()
    }
}

/// Probe `browse --version` and `browse status --json`.
pub struct BrowseDetector<R: CommandRunner> {
    program: PathBuf,
    runner: R,
}

impl<R: CommandRunner> BrowseDetector<R> {
    /// Build a detector for a specific binary.
    pub fn new(program: impl Into<PathBuf>, runner: R) -> Self {
        Self {
            program: program.into(),
            runner,
        }
    }

    /// Run the probe.
    pub fn detect(&self) -> BrowserResult<DetectedBrowse> {
        let version_output = self.runner.run(&self.program, &["--version".to_owned()])?;
        if version_output.code != Some(0) {
            return Err(BrowserError::BrowserOffline);
        }
        let version = parse_version_output(&version_output.stdout).ok_or_else(|| {
            BrowserError::UnsupportedVersion {
                found: "unknown".to_owned(),
                minimum: MINIMUM_VERSION.to_owned(),
            }
        })?;
        let verdict = check_version(&version)?;
        let connected = self
            .runner
            .run(&self.program, &["status".to_owned(), "--json".to_owned()])
            .ok()
            .filter(|output| output.code == Some(0))
            .and_then(|output| serde_json::from_str::<serde_json::Value>(&output.stdout).ok())
            .and_then(|value| value.get("connected").and_then(serde_json::Value::as_bool))
            .unwrap_or(false);
        Ok(DetectedBrowse {
            version,
            verdict,
            connected,
        })
    }
}

/// Detector using the real process runner.
pub fn system_detector(program: impl Into<PathBuf>) -> BrowseDetector<SystemCommandRunner> {
    BrowseDetector::new(program, SystemCommandRunner)
}

/// Extract a semantic version from `--version` output.
pub fn parse_version_output(raw: &str) -> Option<String> {
    raw.split_whitespace()
        .map(|token| token.trim_start_matches('v'))
        .find(|token| Version::parse(token).is_ok())
        .map(str::to_owned)
}

/// Apply the pinned-version policy.
pub fn check_version(raw: &str) -> BrowserResult<VersionVerdict> {
    let normalized = raw.trim().trim_start_matches('v');
    let version = Version::parse(normalized).map_err(|_| BrowserError::UnsupportedVersion {
        found: raw.to_owned(),
        minimum: MINIMUM_VERSION.to_owned(),
    })?;
    let minimum =
        Version::parse(MINIMUM_VERSION).map_err(|_| BrowserError::Internal("pinned_version"))?;
    let pinned =
        Version::parse(PINNED_VERSION).map_err(|_| BrowserError::Internal("pinned_version"))?;
    if version < minimum {
        return Err(BrowserError::UnsupportedVersion {
            found: version.to_string(),
            minimum: MINIMUM_VERSION.to_owned(),
        });
    }
    if version == pinned {
        return Ok(VersionVerdict::Pinned);
    }
    if version.major == 0 && version.minor == 1 {
        return Ok(VersionVerdict::NewerInSeries);
    }
    // A minor or major outside the tested series has no contract coverage; the
    // gateway refuses it instead of trusting an unknown wire contract.
    Err(BrowserError::UnsupportedVersion {
        found: version.to_string(),
        minimum: MINIMUM_VERSION.to_owned(),
    })
}

/// Read-only detector for tests and local diagnostics.
pub fn probe_path(program: &Path) -> DetectedBrowse {
    let detector = system_detector(program.to_path_buf());
    match detector.detect() {
        Ok(detected) => detected,
        Err(_) => DetectedBrowse {
            version: "unknown".to_owned(),
            verdict: VersionVerdict::Untested,
            connected: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::cli::CommandOutput;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct FakeRunner {
        version: (Option<i32>, String),
        status: (Option<i32>, String),
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl FakeRunner {
        fn new(version: &str, status: &str) -> Self {
            Self {
                version: (Some(0), version.to_owned()),
                status: (Some(0), status.to_owned()),
                calls: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, _program: &Path, args: &[String]) -> BrowserResult<CommandOutput> {
            self.calls
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .push(args.join(" "));
            let (code, stdout) = if args.first().is_some_and(|arg| arg.as_str() == "--version") {
                self.version.clone()
            } else {
                self.status.clone()
            };
            Ok(CommandOutput {
                code,
                stdout,
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn parses_the_version_from_common_outputs() {
        assert_eq!(
            parse_version_output("browse 0.1.5\n").as_deref(),
            Some("0.1.5")
        );
        assert_eq!(
            parse_version_output("Browse v0.1.5").as_deref(),
            Some("0.1.5")
        );
        assert_eq!(parse_version_output("no version"), None);
    }

    #[test]
    fn version_policy_pins_and_rejects_old_versions() {
        assert_eq!(check_version("0.1.5").unwrap(), VersionVerdict::Pinned);
        assert_eq!(
            check_version("0.1.6").unwrap(),
            VersionVerdict::NewerInSeries
        );
        // Outside the tested series: refused, never accepted as `Untested`.
        assert!(matches!(
            check_version("0.2.0"),
            Err(BrowserError::UnsupportedVersion { .. })
        ));
        assert!(matches!(
            check_version("1.0.0"),
            Err(BrowserError::UnsupportedVersion { .. })
        ));
        assert!(matches!(
            check_version("0.1.4"),
            Err(BrowserError::UnsupportedVersion { .. })
        ));
        assert!(check_version("not-a-version").is_err());
    }

    #[test]
    fn detector_reads_version_and_connection_state() {
        let runner = FakeRunner::new("browse 0.1.5", r#"{"connected":true}"#);
        let calls = runner.calls.clone();
        let detector = BrowseDetector::new("/usr/bin/browse", runner);
        let detected = detector.detect().unwrap();
        assert_eq!(detected.version, "0.1.5");
        assert_eq!(detected.verdict, VersionVerdict::Pinned);
        assert!(detected.is_ready());
        let calls = calls
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        assert_eq!(calls, vec!["--version", "status --json"]);
    }

    #[test]
    fn offline_status_does_not_hide_a_good_version() {
        let runner = FakeRunner {
            version: (Some(0), "browse 0.1.5".into()),
            status: (Some(1), String::new()),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let detected = BrowseDetector::new("/usr/bin/browse", runner)
            .detect()
            .unwrap();
        assert!(detected.is_supported());
        assert!(!detected.is_ready());
    }

    #[test]
    fn missing_binary_is_offline() {
        struct Offline;
        impl CommandRunner for Offline {
            fn run(&self, _program: &Path, _args: &[String]) -> BrowserResult<CommandOutput> {
                Err(BrowserError::BrowserOffline)
            }
        }
        assert_eq!(
            BrowseDetector::new("/missing", Offline)
                .detect()
                .unwrap_err(),
            BrowserError::BrowserOffline
        );
    }
}
