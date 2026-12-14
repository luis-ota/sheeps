//! M4 artifacts: git diff, write scope & conflict detection, log capture,
//! checks, artifact lookup, secret-redacted atomic export, and attachments.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sheeps_core::chat::{ArtifactRef, Part, SessionId, TurnId};
use sheeps_core::secret::{REDACTED_MARKER, SecretValue, redact_json, redact_str};
use sheeps_store::chat_model::{ChatArtifactKind, ChatArtifactRecord, NewChatArtifact};
use ulid::Ulid;

use super::ChatCoordinator;

/// Maximum bytes retained for a captured turn log artifact.
pub const MAX_LOG_BYTES: usize = 128 * 1024;
/// Maximum file size for a composer attachment (1 MiB).
pub const MAX_ATTACHMENT_BYTES: u64 = 1024 * 1024;

/// Git diff scope for `/diff`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffScope {
    Turn,
    Working,
    Branch,
}

impl DiffScope {
    pub fn artifact_kind(self) -> ChatArtifactKind {
        match self {
            Self::Turn => ChatArtifactKind::DiffTurn,
            Self::Working => ChatArtifactKind::DiffWorking,
            Self::Branch => ChatArtifactKind::DiffBranch,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Working => "working",
            Self::Branch => "branch",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "working" | "work" => Some(Self::Working),
            "turn" => Some(Self::Turn),
            "branch" => Some(Self::Branch),
            _ => None,
        }
    }
}

/// One changed file in a git diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFileEntry {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub binary: bool,
}

/// Computed git diff report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitDiffReport {
    pub scope: String,
    pub base_ref: Option<String>,
    pub files: Vec<DiffFileEntry>,
    pub diff_text: String,
}

/// Export format for `/export`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Json,
    Both,
}

impl ExportFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "both" | "all" => Some(Self::Both),
            "md" | "markdown" => Some(Self::Markdown),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Result of an atomic `/export`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub markdown_path: Option<PathBuf>,
    pub json_path: Option<PathBuf>,
    pub artifact_id: String,
}

/// Pending composer attachment serialized into `attachments_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerAttachment {
    pub path: String,
    pub media_type: String,
    pub size_bytes: u64,
    pub sha256: String,
}

impl ComposerAttachment {
    pub fn to_part(&self) -> Part {
        Part::Artifact(ArtifactRef {
            kind: "attachment".to_owned(),
            label: format!("attach:{} ({}B)", self.path, self.size_bytes),
            path: Some(self.path.clone()),
        })
    }
}

/// Tracks per-session declared write scopes and observed touched paths.
#[derive(Debug, Default)]
pub(crate) struct WriteScopeTracker {
    pub declared: BTreeMap<SessionId, BTreeSet<String>>,
    pub observed: BTreeMap<SessionId, BTreeSet<String>>,
}

/// Redacts both explicit `SecretValue`s and common secret patterns in text.
pub fn redact_sensitive(input: &str, extra_secrets: &[SecretValue]) -> String {
    let refs: Vec<&SecretValue> = extra_secrets.iter().collect();
    let mut out = if refs.is_empty() {
        input.to_owned()
    } else {
        redact_str(input, &refs)
    };
    out = redact_common_patterns(&out);
    out
}

fn redact_common_patterns(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    for line in input.split_inclusive('\n') {
        result.push_str(&redact_line_patterns(line));
    }
    if input.is_empty() {
        return String::new();
    }
    result
}

fn redact_line_patterns(line: &str) -> String {
    let mut out = line.to_owned();
    // Redact `Bearer <token>`
    for prefix in ["Bearer ", "bearer "] {
        while let Some(pos) = out.find(prefix) {
            let start = pos + prefix.len();
            let rest = &out[start..];
            let token_len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}'))
                .unwrap_or(rest.len());
            if token_len == 0 || rest.starts_with(REDACTED_MARKER) {
                break;
            }
            out.replace_range(start..start + token_len, REDACTED_MARKER);
        }
    }
    // Redact known token prefixes (`sk-`, `ghp_`, `gho_`, `github_pat_`, `AKIA`)
    for prefix in ["sk-", "ghp_", "gho_", "github_pat_", "AKIA"] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(prefix) {
            let pos = search_from + rel;
            let rest = &out[pos..];
            let token_len = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
                .unwrap_or(rest.len());
            if token_len >= prefix.len() + 6 {
                out.replace_range(pos..pos + token_len, REDACTED_MARKER);
                search_from = pos + REDACTED_MARKER.len();
            } else {
                search_from = pos + prefix.len();
            }
        }
    }
    // Redact `ENV_KEY=value` for sensitive variable names
    for sensitive_key in [
        "API_KEY=",
        "SECRET_KEY=",
        "ACCESS_TOKEN=",
        "AUTH_TOKEN=",
        "PASSWORD=",
        "SECRET=",
    ] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(sensitive_key) {
            let val_start = search_from + rel + sensitive_key.len();
            let rest = &out[val_start..];
            let val_len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
                .unwrap_or(rest.len());
            if val_len > 0 && !rest.starts_with(REDACTED_MARKER) {
                out.replace_range(val_start..val_start + val_len, REDACTED_MARKER);
                search_from = val_start + REDACTED_MARKER.len();
            } else {
                search_from = val_start;
            }
        }
    }
    out
}

fn redact_json_value(value: &mut serde_json::Value, extra_secrets: &[SecretValue]) {
    let refs: Vec<&SecretValue> = extra_secrets.iter().collect();
    if !refs.is_empty() {
        redact_json(value, &refs);
    }
    match value {
        serde_json::Value::String(text) => {
            *text = redact_common_patterns(text);
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_json_value(item, extra_secrets);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values_mut() {
                redact_json_value(item, extra_secrets);
            }
        }
        _ => {}
    }
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {} failed: {}", args.join(" "), stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_head_commit(cwd: &Path) -> Option<String> {
    run_git(cwd, &["rev-parse", "--verify", "HEAD"])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn git_branch_merge_base(cwd: &Path) -> Option<String> {
    for candidate in ["main", "master", "origin/main", "origin/master"] {
        if let Ok(base) = run_git(cwd, &["merge-base", candidate, "HEAD"]) {
            let trimmed = base.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    run_git(cwd, &["rev-parse", "--verify", "HEAD~1"])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn parse_name_status(raw: &str, diff_text: &str) -> Vec<DiffFileEntry> {
    let mut entries = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() >= 3 && cols[0].starts_with('R') {
            let old_path = cols[1].to_owned();
            let new_path = cols[2].to_owned();
            let binary =
                is_binary_in_diff(diff_text, &new_path) || is_binary_in_diff(diff_text, &old_path);
            entries.push(DiffFileEntry {
                path: new_path,
                old_path: Some(old_path),
                status: "renamed".to_owned(),
                binary,
            });
        } else if cols.len() >= 2 {
            let path = cols[1].to_owned();
            let status = match cols[0].chars().next() {
                Some('A') => "added",
                Some('M') => "modified",
                Some('D') => "deleted",
                Some('C') => "copied",
                _ => "changed",
            }
            .to_owned();
            let binary = is_binary_in_diff(diff_text, &path);
            entries.push(DiffFileEntry {
                path,
                old_path: None,
                status,
                binary,
            });
        }
    }
    entries
}

fn is_binary_in_diff(diff_text: &str, path: &str) -> bool {
    let mut in_file = false;
    for line in diff_text.lines() {
        if line.starts_with("diff --git ") {
            in_file = line.contains(path);
        } else if in_file
            && (line.starts_with("Binary files ") || line.starts_with("GIT binary patch"))
        {
            return true;
        }
    }
    false
}

/// Computes a git diff for `cwd` supporting renames and binary files.
pub fn compute_git_diff(
    cwd: &Path,
    scope: DiffScope,
    turn_base_ref: Option<&str>,
) -> Result<GitDiffReport, String> {
    let inside = run_git(cwd, &["rev-parse", "--is-inside-work-tree"])?;
    if inside.trim() != "true" {
        return Err("working directory is not a git repository".to_owned());
    }

    let (base_ref, name_status, mut diff_text) = match scope {
        DiffScope::Working => {
            let ns = run_git(cwd, &["diff", "--find-renames", "--name-status", "HEAD"])
                .or_else(|_| run_git(cwd, &["diff", "--find-renames", "--name-status"]))?;
            let diff = run_git(cwd, &["diff", "--find-renames", "HEAD"])
                .or_else(|_| run_git(cwd, &["diff", "--find-renames"]))?;
            (None, ns, diff)
        }
        DiffScope::Turn => {
            let head = git_head_commit(cwd);
            match (turn_base_ref, head.as_deref()) {
                (Some(base), Some(cur)) if base != cur => {
                    let range = format!("{base}..{cur}");
                    let ns = run_git(cwd, &["diff", "--find-renames", "--name-status", &range])?;
                    let diff = run_git(cwd, &["diff", "--find-renames", &range])?;
                    (Some(base.to_owned()), ns, diff)
                }
                _ => {
                    let ns = run_git(cwd, &["diff", "--find-renames", "--name-status", "HEAD"])
                        .or_else(|_| run_git(cwd, &["diff", "--find-renames", "--name-status"]))?;
                    let diff = run_git(cwd, &["diff", "--find-renames", "HEAD"])
                        .or_else(|_| run_git(cwd, &["diff", "--find-renames"]))?;
                    (turn_base_ref.map(str::to_owned), ns, diff)
                }
            }
        }
        DiffScope::Branch => {
            if let Some(base) = git_branch_merge_base(cwd) {
                let range = format!("{base}..HEAD");
                let ns = run_git(cwd, &["diff", "--find-renames", "--name-status", &range])?;
                let diff = run_git(cwd, &["diff", "--find-renames", &range])?;
                (Some(base), ns, diff)
            } else {
                let ns = run_git(cwd, &["diff", "--find-renames", "--name-status"])?;
                let diff = run_git(cwd, &["diff", "--find-renames"])?;
                (None, ns, diff)
            }
        }
    };

    let mut files = parse_name_status(&name_status, &diff_text);
    if matches!(scope, DiffScope::Working | DiffScope::Turn)
        && let Ok(porcelain) = run_git(cwd, &["status", "--porcelain"])
    {
        for line in porcelain.lines() {
            if let Some(untracked) = line.strip_prefix("?? ") {
                let path = untracked.trim().to_owned();
                if !path.is_empty() && !files.iter().any(|entry| entry.path == path) {
                    files.push(DiffFileEntry {
                        path: path.clone(),
                        old_path: None,
                        status: "untracked".to_owned(),
                        binary: false,
                    });
                    diff_text.push_str(&format!("\n# untracked: {path}\n"));
                }
            }
        }
    }

    Ok(GitDiffReport {
        scope: scope.word().to_owned(),
        base_ref,
        files,
        diff_text,
    })
}

fn write_atomic_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "export path has no parent directory".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| format!("create export dir: {error}"))?;
    let tmp = parent.join(format!(".sheeps-export-{}.tmp", Ulid::new()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .map_err(|error| format!("create temp export: {error}"))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write temp export: {error}"));
    }
    drop(file);
    fs::rename(&tmp, path).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("rename export: {error}")
    })
}

fn cap_log_tail(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let head_budget = max_bytes / 4;
    let tail_budget = max_bytes.saturating_sub(head_budget);
    let mut head_end = head_budget.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len().saturating_sub(tail_budget).max(head_end);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    format!(
        "{}\n[log truncated to {max_bytes} bytes]\n{}",
        &text[..head_end],
        &text[tail_start..]
    )
}

fn guess_media_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("md") => "text/markdown",
        Some("json") => "application/json",
        Some("rs" | "ts" | "tsx" | "js" | "py" | "toml" | "yaml" | "yml" | "txt") => "text/plain",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => "application/octet-stream",
    }
}

impl ChatCoordinator {
    /// Captures the current `HEAD` commit as the turn baseline when a turn starts.
    pub(crate) fn snapshot_turn_base_ref(&mut self, session: SessionId) {
        if let Some(head) = git_head_commit(&self.cwd) {
            self.turn_base_refs.insert(session, head);
        }
    }

    /// Declares allowed write paths/prefixes for the active session.
    pub fn set_write_scope(&mut self, paths: Vec<String>) {
        let normalized: BTreeSet<String> = paths
            .into_iter()
            .map(|p| p.trim().trim_start_matches("./").to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        self.write_scopes.declared.insert(self.session, normalized);
    }

    /// Records touched paths for the active session and emits warnings for
    /// out-of-scope writes or cross-session conflicts in the same flock.
    pub fn record_session_writes(&mut self, paths: &[String]) -> Result<Vec<String>, String> {
        let mut warnings = Vec::new();
        let active_sessions: Vec<SessionId> = self
            .store
            .list_chat_sessions(&self.flock_id)
            .map_err(|error| format!("sessions: {error}"))?
            .into_iter()
            .filter(|s| s.archived_at.is_none() && s.id != self.session)
            .map(|s| s.id)
            .collect();

        let declared = self.write_scopes.declared.get(&self.session).cloned();

        for raw in paths {
            let path = raw.trim().trim_start_matches("./").to_owned();
            if path.is_empty() {
                continue;
            }
            self.write_scopes
                .observed
                .entry(self.session)
                .or_default()
                .insert(path.clone());
            if let Some(scope) = &declared
                && !scope.is_empty()
                && !scope
                    .iter()
                    .any(|allowed| path == *allowed || path.starts_with(&format!("{allowed}/")))
            {
                warnings.push(format!("out-of-scope write: {path}"));
            }
            for other in &active_sessions {
                let conflict = self
                    .write_scopes
                    .observed
                    .get(other)
                    .is_some_and(|set| set.contains(&path))
                    || self
                        .write_scopes
                        .declared
                        .get(other)
                        .is_some_and(|set| set.contains(&path));
                if conflict {
                    warnings.push(format!(
                        "cross-session write conflict on {path} with session {other}"
                    ));
                }
            }
        }
        if !warnings.is_empty() {
            let joined = warnings.join("; ");
            self.notice = Some(joined.clone());
            self.system_message(&format!("write scope warning: {joined}"), None)?;
        }
        Ok(warnings)
    }

    /// Computes and persists a git diff artifact (`/diff [turn|working|branch]`).
    pub fn capture_diff(&mut self, scope: DiffScope) -> Result<ChatArtifactRecord, String> {
        let base_ref = self.turn_base_refs.get(&self.session).map(String::as_str);
        let report = compute_git_diff(&self.cwd, scope, base_ref)?;
        let touched: Vec<String> = report.files.iter().map(|f| f.path.clone()).collect();
        let _ = self.record_session_writes(&touched);

        let redacted_diff = redact_sensitive(&report.diff_text, &[]);
        let now = self.now();
        let running_turn = self
            .store
            .running_chat_turn(self.session)
            .ok()
            .flatten()
            .map(|t| t.id);
        let id = format!("art_{}", Ulid::new());
        let metadata = serde_json::json!({
            "scope": report.scope,
            "base_ref": report.base_ref,
            "files": report.files,
        });
        let content = if redacted_diff.trim().is_empty() {
            format!("no {} changes", scope.word())
        } else {
            redacted_diff
        };
        let record = self
            .store
            .put_chat_artifact(NewChatArtifact {
                id,
                session_id: self.session,
                turn_id: running_turn,
                kind: scope.artifact_kind(),
                title: Some(format!("git diff ({})", scope.word())),
                media_type: "text/x-diff".to_owned(),
                content,
                metadata,
                created_at: now,
            })
            .map_err(|error| format!("store diff artifact: {error}"))?;
        Ok(record)
    }

    /// Captures and redacts the adapter terminal tail via `read_tail`, enforcing `MAX_LOG_BYTES`.
    pub fn capture_log(
        &mut self,
        lines: u64,
        extra_secrets: &[SecretValue],
    ) -> Result<ChatArtifactRecord, String> {
        let session = self
            .store
            .get_chat_session(self.session)
            .map_err(|error| format!("session: {error}"))?;
        let binding: sheeps_core::chat::TerminalBinding = session
            .terminal_binding
            .as_ref()
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .ok_or_else(|| "no terminal binding available for log capture".to_owned())?;
        let raw = self
            .adapter
            .read_tail(&binding, lines.max(1))
            .map_err(|error| format!("read_tail: {}", error.message))?;
        let redacted = redact_sensitive(&raw, extra_secrets);
        let capped = cap_log_tail(&redacted, MAX_LOG_BYTES);
        let running_turn = self
            .store
            .running_chat_turn(self.session)
            .ok()
            .flatten()
            .map(|t| t.id);
        let now = self.now();
        self.store
            .put_chat_artifact(NewChatArtifact {
                id: format!("art_{}", Ulid::new()),
                session_id: self.session,
                turn_id: running_turn,
                kind: ChatArtifactKind::Log,
                title: Some(format!("terminal tail ({lines} lines)")),
                media_type: "text/plain".to_owned(),
                content: capped,
                metadata: serde_json::json!({ "lines": lines }),
                created_at: now,
            })
            .map_err(|error| format!("store log artifact: {error}"))
    }

    /// Attaches a redacted checks (lint/test/typecheck) artifact to the session/turn.
    pub fn attach_checks(
        &mut self,
        title: &str,
        report: &str,
        passed: bool,
        turn_id: Option<TurnId>,
        extra_secrets: &[SecretValue],
    ) -> Result<ChatArtifactRecord, String> {
        let redacted = redact_sensitive(report, extra_secrets);
        let now = self.now();
        self.store
            .put_chat_artifact(NewChatArtifact {
                id: format!("art_{}", Ulid::new()),
                session_id: self.session,
                turn_id,
                kind: ChatArtifactKind::Checks,
                title: Some(title.to_owned()),
                media_type: "text/plain".to_owned(),
                content: redacted,
                metadata: serde_json::json!({ "passed": passed }),
                created_at: now,
            })
            .map_err(|error| format!("store checks artifact: {error}"))
    }

    /// Opens an artifact by id (`art_...`) or kind (`diff`, `log`, `checks`, `export`, `review`).
    pub fn open_artifact(&mut self, id_or_kind: &str) -> Result<ChatArtifactRecord, String> {
        let key = id_or_kind.trim();
        if key.starts_with("art_") {
            return self
                .store
                .get_chat_artifact(key)
                .map_err(|_| format!("artifact not found: {key}"));
        }
        let kind = match key.to_ascii_lowercase().as_str() {
            "diff" | "diff_working" | "working" => ChatArtifactKind::DiffWorking,
            "diff_turn" | "turn" => ChatArtifactKind::DiffTurn,
            "diff_branch" | "branch" => ChatArtifactKind::DiffBranch,
            "log" => ChatArtifactKind::Log,
            "checks" | "check" => ChatArtifactKind::Checks,
            "export" => ChatArtifactKind::Export,
            "review" => ChatArtifactKind::Review,
            _ => return Err(format!("unknown artifact selector: {key}")),
        };
        self.store
            .latest_chat_artifact(self.session, kind, None)
            .map_err(|error| format!("artifact lookup: {error}"))?
            .ok_or_else(|| format!("artifact absent ({}): none recorded yet", kind.word()))
    }

    /// Lists recent artifacts for the active session.
    pub fn list_artifacts(
        &self,
        kind: Option<ChatArtifactKind>,
        limit: u32,
    ) -> Result<Vec<ChatArtifactRecord>, String> {
        self.store
            .list_chat_artifacts(self.session, kind, None, limit)
            .map_err(|error| format!("list artifacts: {error}"))
    }

    /// Exports the active session as secret-redacted Markdown and/or JSON atomically.
    pub fn export_session(
        &mut self,
        format: ExportFormat,
        dest_dir: Option<&Path>,
        extra_secrets: &[SecretValue],
    ) -> Result<ExportOutcome, String> {
        let session = self
            .store
            .get_chat_session(self.session)
            .map_err(|error| format!("session: {error}"))?;
        let mut messages = Vec::new();
        let mut after_seq = 0;
        loop {
            let page = self
                .store
                .chat_timeline(self.session, after_seq, 500)
                .map_err(|error| format!("timeline: {error}"))?;
            after_seq = page.last_seq;
            let has_more = page.has_more;
            messages.extend(page.messages);
            if !has_more {
                break;
            }
        }
        let queue = self
            .store
            .chat_queue(self.session)
            .map_err(|error| format!("queue: {error}"))?;
        let artifacts = self
            .store
            .list_chat_artifacts(self.session, None, None, 100)
            .map_err(|error| format!("artifacts: {error}"))?;

        let out_dir = dest_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.cwd.join(".sheeps").join("exports"));

        let mut md_text = format!(
            "# Chat Export: {} ({})\n\n- Session: `{}`\n- Flock: `{}`\n- Adapter: `{}`\n- State: `{}`\n\n## Timeline\n\n",
            session.bot_id,
            session.title,
            session.id,
            session.flock_id,
            session.adapter_id,
            session.state.word()
        );
        let mut json_messages = Vec::with_capacity(messages.len());
        for msg in &messages {
            let author = match &msg.origin {
                sheeps_core::chat::Origin::Human => "you".to_owned(),
                sheeps_core::chat::Origin::Sheep => {
                    msg.author_id.clone().unwrap_or_else(|| "sheep".to_owned())
                }
                sheeps_core::chat::Origin::System => "system".to_owned(),
                sheeps_core::chat::Origin::SheepToSheep { from, to } => format!("{from} -> {to}"),
            };
            md_text.push_str(&format!("### [{}] {}\n\n", msg.seq, author));
            let mut parts_json = Vec::new();
            for p in &msg.parts {
                let serialized = serde_json::to_value(&p.part).unwrap_or(serde_json::Value::Null);
                parts_json.push(serialized);
                match &p.part {
                    Part::Text { text, .. } | Part::System { text } => {
                        md_text.push_str(text);
                        md_text.push_str("\n\n");
                    }
                    Part::Action(card) => {
                        md_text.push_str(&format!("- Action: `{}`\n", card.headline()));
                    }
                    Part::Artifact(art) => {
                        md_text.push_str(&format!("- Artifact: `[{}]`\n", art.label));
                    }
                    Part::Reasoning { text, .. } => {
                        md_text.push_str(&format!(
                            "<details><summary>reasoning</summary>\n\n{text}\n\n</details>\n\n"
                        ));
                    }
                }
            }
            json_messages.push(serde_json::json!({
                "seq": msg.seq,
                "author": author,
                "created_at_ms": msg.created_at.as_millis(),
                "parts": parts_json,
            }));
        }

        let redacted_md = redact_sensitive(&md_text, extra_secrets);
        let mut json_payload = serde_json::json!({
            "session_id": session.id.to_string(),
            "flock_id": session.flock_id,
            "bot_id": session.bot_id,
            "adapter_id": session.adapter_id,
            "state": session.state.word(),
            "messages": json_messages,
            "queue_count": queue.len(),
            "artifact_count": artifacts.len(),
        });
        redact_json_value(&mut json_payload, extra_secrets);
        let redacted_json = serde_json::to_string_pretty(&json_payload)
            .map_err(|error| format!("serialize export: {error}"))?;

        let markdown_path = if matches!(format, ExportFormat::Markdown | ExportFormat::Both) {
            let path = out_dir.join(format!("{}.md", session.id));
            write_atomic_private(&path, redacted_md.as_bytes())?;
            Some(path)
        } else {
            None
        };
        let json_path = if matches!(format, ExportFormat::Json | ExportFormat::Both) {
            let path = out_dir.join(format!("{}.json", session.id));
            write_atomic_private(&path, redacted_json.as_bytes())?;
            Some(path)
        } else {
            None
        };

        let now = self.now();
        let artifact_id = format!("art_{}", Ulid::new());
        self.store
            .put_chat_artifact(NewChatArtifact {
                id: artifact_id.clone(),
                session_id: self.session,
                turn_id: None,
                kind: ChatArtifactKind::Export,
                title: Some("session export".to_owned()),
                media_type: if json_path.is_some() && markdown_path.is_none() {
                    "application/json".to_owned()
                } else {
                    "text/markdown".to_owned()
                },
                content: redacted_md,
                metadata: serde_json::json!({
                    "markdown_path": markdown_path.as_ref().map(|p| p.display().to_string()),
                    "json_path": json_path.as_ref().map(|p| p.display().to_string()),
                }),
                created_at: now,
            })
            .map_err(|error| format!("store export artifact: {error}"))?;

        Ok(ExportOutcome {
            markdown_path,
            json_path,
            artifact_id,
        })
    }

    /// Validates and stages a workspace file as a composer attachment (`attachments_json`).
    pub fn attach_file(&mut self, raw_path: &str) -> Result<ComposerAttachment, String> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return Err("attachment path cannot be empty".to_owned());
        }
        let candidate = Path::new(trimmed);
        let joined = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.cwd.join(candidate)
        };
        let canonical = joined
            .canonicalize()
            .map_err(|error| format!("attachment '{trimmed}': {error}"))?;
        if !canonical.starts_with(&self.cwd) {
            return Err(format!("attachment '{trimmed}' escapes workspace cwd"));
        }
        let meta =
            fs::metadata(&canonical).map_err(|error| format!("attachment '{trimmed}': {error}"))?;
        if !meta.is_file() {
            return Err(format!("attachment '{trimmed}' is not a regular file"));
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            return Err(format!(
                "attachment '{trimmed}' exceeds {MAX_ATTACHMENT_BYTES} bytes"
            ));
        }
        let bytes = fs::read(&canonical)
            .map_err(|error| format!("read attachment '{trimmed}': {error}"))?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let sha256 = format!("{:x}", hasher.finalize());
        let rel = canonical
            .strip_prefix(&self.cwd)
            .unwrap_or(&canonical)
            .display()
            .to_string();
        let attachment = ComposerAttachment {
            path: rel,
            media_type: guess_media_type(&canonical).to_owned(),
            size_bytes: meta.len(),
            sha256,
        };
        self.pending_attachments.push(attachment.clone());
        Ok(attachment)
    }

    /// Serializes staged composer attachments as `attachments_json`, if any.
    pub fn pending_attachments_json(&self) -> Option<String> {
        if self.pending_attachments.is_empty() {
            None
        } else {
            serde_json::to_string(&self.pending_attachments).ok()
        }
    }

    /// Returns staged composer attachments.
    pub fn pending_attachments(&self) -> &[ComposerAttachment] {
        &self.pending_attachments
    }
}
