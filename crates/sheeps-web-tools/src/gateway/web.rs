//! Web validation, quotas, opaque jobs, and Firecrawl Local dispatch.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;

use sheeps_core::accounting::{QuotaScope, WEB_CRAWL_JOBS, WEB_MINUTE_REQUESTS, WEB_PAGES};

use super::{
    AuditDraft, Authorization, WebToolsGateway, WebToolsLimits, minute_window, new_operation_id,
    quota_dimension,
};
use crate::audit::Provider;
use crate::authorization::{ContentTaint, Principal, RequestMeta, WebGrant};
use crate::class::{ApprovalClass, WebTool};
use crate::error::{ToolError, ToolResult};
use crate::protocol::{
    CrawlCancelOutcome, CrawlErrorCount, CrawlStartOutcome, CrawlStatusOutcome, Provenance,
    ToolOutcome, ToolRequest, WebBatchOutcome, WebCrawlHandleArgs, WebCrawlStartArgs, WebLink,
    WebLinksOutcome, WebReadOutcome,
};
use crate::search::dlp::screen_egress;
use crate::web::adapter::JobStatus;
use crate::web::sanitize::{sanitize_text, truncate_utf8};
use crate::web::url::{PublicUrl, origin_port, validate_final_url, validate_link, validate_public};

#[derive(Debug, Clone)]
enum WebKind {
    Read {
        url: PublicUrl,
        idempotency_key: String,
    },
    Links {
        url: PublicUrl,
        limit: u16,
        idempotency_key: String,
    },
    Batch {
        urls: Vec<PublicUrl>,
        input_digest: ContentHash,
    },
    CrawlStart {
        url: PublicUrl,
        limit: u16,
        max_depth: u8,
        include_paths: Vec<String>,
        exclude_paths: Vec<String>,
    },
    CrawlStatus {
        handle: String,
    },
    CrawlCancel {
        handle: String,
    },
}

#[derive(Debug, Clone)]
struct PreparedWeb {
    typed: ToolRequest,
    kind: WebKind,
    class: ApprovalClass,
    pages_requested: u32,
    input_digest: Option<ContentHash>,
}

impl WebKind {
    /// Every URL this dispatch will connect to, already validated and pinned.
    fn urls(&self) -> Vec<&PublicUrl> {
        match self {
            Self::Read { url, .. } | Self::Links { url, .. } | Self::CrawlStart { url, .. } => {
                vec![url]
            }
            Self::Batch { urls, .. } => urls.iter().collect(),
            Self::CrawlStatus { .. } | Self::CrawlCancel { .. } => Vec::new(),
        }
    }

    fn idempotency_key(&self) -> Option<&str> {
        match self {
            Self::Read {
                idempotency_key, ..
            }
            | Self::Links {
                idempotency_key, ..
            } => Some(idempotency_key.as_str()),
            _ => None,
        }
    }
}

/// Screen every string this dispatch sends to Firecrawl Local with the same
/// DLP as search egress. URLs are screened whole, so credentials or personal
/// data in a query string or a path are refused. Crawl include and exclude
/// patterns are screened too.
fn screen_web_egress(kind: &WebKind) -> ToolResult<()> {
    for url in kind.urls() {
        screen_egress(&url.text)?;
    }
    if let WebKind::CrawlStart {
        include_paths,
        exclude_paths,
        ..
    } = kind
    {
        for pattern in include_paths.iter().chain(exclude_paths) {
            screen_egress(pattern)?;
        }
    }
    Ok(())
}

impl WebToolsGateway {
    pub(super) async fn invoke_web(
        &mut self,
        principal: &Principal,
        request: ToolRequest,
        meta: RequestMeta,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<(ToolOutcome, ApprovalClass, bool)> {
        // Provenance is assigned by the coordinator, never by the model. A URL
        // derived from an authenticated browser read must never become public
        // egress, even when it points at an otherwise granted origin.
        if principal.web_taint == ContentTaint::Authenticated && web_request_has_url(&request) {
            return Err(ToolError::WebTaintedUrl);
        }
        // Verify the live cell before URL validation so no DNS lookup or
        // provider call can happen in an unproven namespace.
        let verifier = Arc::clone(&self.egress);
        let proof = self.egress_proof.clone();
        verifier.verify(&proof).await?;
        draft.egress_proof_digest = Some(proof.digest());
        let caller_key = meta.idempotency_key.clone();
        let notification_key = meta.notification_key.clone();
        // The proof is consumed by `authorize`; keep it long enough to bind its
        // digest into the durable pending record.
        let approval_proof = meta.approval.clone();
        let prepared = prepare_web(
            &request,
            principal,
            caller_key.as_deref(),
            draft,
            now,
            self.resolver.as_ref(),
            &self.limits,
        )
        .await?;
        // Screen before any approval, pending intent, or dispatch: a credential
        // or personal datum in a URL is egress exactly like a search query.
        screen_web_egress(&prepared.kind)?;
        if !prepared.class.fits(principal.web.max_class) {
            return Err(ToolError::Scope);
        }
        draft.pages_requested = prepared.pages_requested;
        let mut details = vec![("pages".into(), prepared.pages_requested.to_string())];
        if let Some(digest) = prepared.input_digest {
            details.push(("input_digest".into(), digest.to_string()));
        }
        for origin in &draft.origins {
            details.push(("origin".into(), origin.clone()));
        }
        let approved = match self.authorize(
            principal,
            &prepared.typed,
            prepared.class,
            principal.web.version,
            details,
            meta,
            now,
        )? {
            Authorization::Proceed(approved) => approved,
            Authorization::NeedsApproval(approval) => {
                return Ok((ToolOutcome::NeedsApproval(approval), prepared.class, false));
            }
        };
        // Announced classes notify before any provider dispatch. `a3` binds
        // the consumed human proof and the exact input into the pending event.
        let announcement_key = if matches!(prepared.class, ApprovalClass::A1 | ApprovalClass::A3) {
            let key = notification_key
                .filter(|key| !key.is_empty() && key.len() <= 128)
                .ok_or(ToolError::InvalidRequest("notification_key"))?;
            draft.notification_key = Some(key.clone());
            draft.input_digest = prepared.input_digest;
            if prepared.class == ApprovalClass::A3 {
                draft.approval_proof_digest = Some(
                    approval_proof
                        .as_ref()
                        .ok_or(ToolError::Internal("a3_proof"))?
                        .digest(),
                );
            }
            Some(key)
        } else {
            None
        };
        // Every class with an effect records a durable pending intent first;
        // `settle` reconciles it with the final event.
        self.begin_pending(principal, draft, prepared.class).await?;
        if let Some(key) = announcement_key {
            self.notifier
                .notify(&key, prepared.typed.name())
                .await
                .map_err(|_| ToolError::Notification)?;
        }
        // Re-resolve at connect time and require the exact pinned public set.
        // A DNS change between validation and dispatch is a rebinding attempt.
        for url in prepared.kind.urls() {
            let observed = self
                .resolver
                .resolve(&url.host, origin_port(&url.origin))
                .await?;
            self.egress
                .verify_connect(&url.addresses, &observed)
                .await?;
        }
        if let Some(idempotency_key) = prepared.kind.idempotency_key() {
            if let Some(outcome) = self.idempotent_get(idempotency_key, now) {
                return Ok((outcome, prepared.class, approved));
            }
        }
        self.debit_quota(
            principal,
            &new_operation_id(),
            now,
            vec![quota_dimension(
                WEB_MINUTE_REQUESTS,
                QuotaScope::Bot,
                minute_window(now),
                1,
                u64::from(principal.web.max_requests_per_minute),
            )],
        )?;
        let outcome = match prepared.kind {
            WebKind::Read {
                url,
                idempotency_key,
            } => {
                self.debit_quota(
                    principal,
                    &new_operation_id(),
                    now,
                    vec![quota_dimension(
                        WEB_PAGES,
                        QuotaScope::Run,
                        0,
                        1,
                        u64::from(principal.web.max_pages_per_run),
                    )],
                )?;
                let outcome = self.web_read(principal, url, draft, now).await?;
                self.idempotent_put(idempotency_key, outcome.clone(), now);
                outcome
            }
            WebKind::Links {
                url,
                limit,
                idempotency_key,
            } => {
                self.debit_quota(
                    principal,
                    &new_operation_id(),
                    now,
                    vec![quota_dimension(
                        WEB_PAGES,
                        QuotaScope::Run,
                        0,
                        1,
                        u64::from(principal.web.max_pages_per_run),
                    )],
                )?;
                let outcome = self.web_links(principal, url, limit, draft, now).await?;
                self.idempotent_put(idempotency_key, outcome.clone(), now);
                outcome
            }
            WebKind::Batch { urls, input_digest } => {
                self.debit_quota(
                    principal,
                    &new_operation_id(),
                    now,
                    vec![quota_dimension(
                        WEB_PAGES,
                        QuotaScope::Run,
                        0,
                        urls.len() as u64,
                        u64::from(principal.web.max_pages_per_run),
                    )],
                )?;
                self.web_batch(principal, urls, input_digest, draft, now)
                    .await?
            }
            WebKind::CrawlStart {
                url,
                limit,
                max_depth,
                include_paths,
                exclude_paths,
            } => {
                self.debit_quota(
                    principal,
                    &new_operation_id(),
                    now,
                    vec![
                        quota_dimension(
                            WEB_PAGES,
                            QuotaScope::Run,
                            0,
                            limit as u64,
                            u64::from(principal.web.max_pages_per_run),
                        ),
                        quota_dimension(WEB_CRAWL_JOBS, QuotaScope::Run, 0, 1, 1),
                    ],
                )?;
                self.web_crawl_start(
                    principal,
                    url,
                    limit,
                    max_depth,
                    include_paths,
                    exclude_paths,
                    draft,
                    now,
                )
                .await?
            }
            WebKind::CrawlStatus { handle } => {
                self.web_crawl_status(principal, &handle, draft, now)
                    .await?
            }
            WebKind::CrawlCancel { handle } => {
                self.web_crawl_cancel(principal, &handle, draft, now)
                    .await?
            }
        };
        Ok((outcome, prepared.class, approved))
    }

    #[allow(clippy::collapsible_if)]
    async fn web_read(
        &mut self,
        principal: &Principal,
        url: PublicUrl,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<ToolOutcome> {
        let response = self.firecrawl.scrape(&url.text).await?;
        // A provider-reported redirect is validated against the grant and the
        // pinned addresses before any of its content is used or stored.
        let final_url = match response.source_url.as_deref() {
            Some(source) => {
                validate_final_url(
                    source,
                    &principal.web,
                    self.resolver.as_ref(),
                    &url.addresses,
                )
                .await?
            }
            None => url.clone(),
        };
        let markdown = sanitize_text(&response.markdown);
        let inline_cap = principal
            .web
            .max_inline_bytes
            .min(self.limits.max_inline_bytes);
        let artifact_cap = principal
            .web
            .max_artifact_bytes
            .min(self.limits.max_artifact_bytes);
        let truncated = markdown.len() > inline_cap;
        let artifact = if truncated {
            if markdown.len() > artifact_cap {
                return Err(ToolError::Artifact("too_large"));
            }
            Some(
                self.artifacts
                    .put(
                        &principal.workspace_id,
                        &principal.run_id.to_string(),
                        "text/markdown; charset=utf-8",
                        markdown.clone().into_bytes(),
                        30,
                    )
                    .await?,
            )
        } else {
            None
        };
        if let Some(receipt) = &artifact {
            draft.artifact_id = Some(receipt.id.clone());
        }
        draft.pages_done = 1;
        let links = normalize_links(
            response.links,
            None,
            &principal.web,
            self.resolver.as_ref(),
            self.limits.max_links,
        )
        .await;
        Ok(ToolOutcome::WebRead(WebReadOutcome {
            url: url.text,
            origin: final_url.origin,
            status_code: response.status_code,
            markdown: truncate_utf8(&markdown, inline_cap).to_owned(),
            links,
            truncated,
            artifact,
            provenance: Provenance {
                retrieved_at: now,
                input_digest: url.digest,
                trust: "untrusted",
            },
        }))
    }

    async fn web_links(
        &mut self,
        principal: &Principal,
        url: PublicUrl,
        limit: u16,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<ToolOutcome> {
        let response = self.firecrawl.map(&url.text, limit).await?;
        draft.pages_done = 1;
        let links = normalize_links(
            response.links,
            Some(&url.origin),
            &principal.web,
            self.resolver.as_ref(),
            limit.min(self.limits.max_links),
        )
        .await;
        Ok(ToolOutcome::WebLinks(WebLinksOutcome {
            url: url.text,
            origin: url.origin,
            links,
            provenance: Provenance {
                retrieved_at: now,
                input_digest: url.digest,
                trust: "untrusted",
            },
        }))
    }

    async fn web_batch(
        &mut self,
        principal: &Principal,
        urls: Vec<PublicUrl>,
        input_digest: ContentHash,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<ToolOutcome> {
        let raw_urls = urls.iter().map(|url| url.text.clone()).collect::<Vec<_>>();
        let start = self.firecrawl.batch_start(&raw_urls).await?;
        let handle = format!("wh_{}", ulid::Ulid::new());
        draft.job_handle = Some(handle.clone());
        let started = Instant::now();
        let mut status = None;
        for _ in 0..self.limits.batch_poll_attempts {
            status = Some(self.firecrawl.batch_status(&start.id).await?);
            if status
                .as_ref()
                .is_some_and(|value| terminal_status(&value.status))
            {
                break;
            }
            if started.elapsed().as_millis() as u64 >= self.limits.batch_timeout_ms {
                return Err(ToolError::WebUnavailable);
            }
            tokio::time::sleep(Duration::from_millis(self.limits.batch_poll_delay_ms)).await;
        }
        let status = status.ok_or(ToolError::WebUnavailable)?;
        if !terminal_status(&status.status) {
            return Err(ToolError::WebUnavailable);
        }
        if status.status == "failed" {
            return Err(ToolError::WebUnavailable);
        }
        let pages = batch_pages(&status, &raw_urls, &principal.web, self.resolver.as_ref()).await;
        let bytes = serde_json::to_vec(&json!({"pages": pages}))
            .map_err(|_| ToolError::Internal("batch_json"))?;
        let artifact_cap = principal
            .web
            .max_artifact_bytes
            .min(self.limits.max_artifact_bytes);
        if bytes.len() > artifact_cap {
            return Err(ToolError::Artifact("too_large"));
        }
        let artifact = self
            .artifacts
            .put(
                &principal.workspace_id,
                &principal.run_id.to_string(),
                "application/json",
                bytes,
                30,
            )
            .await?;
        draft.artifact_id = Some(artifact.id.clone());
        draft.pages_done = status.completed as u32;
        Ok(ToolOutcome::WebBatch(WebBatchOutcome {
            handle,
            pages_requested: urls.len(),
            pages_done: status.completed as usize,
            artifact,
            provenance: Provenance {
                retrieved_at: now,
                input_digest,
                trust: "untrusted",
            },
        }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn web_crawl_start(
        &mut self,
        principal: &Principal,
        url: PublicUrl,
        limit: u16,
        max_depth: u8,
        include_paths: Vec<String>,
        exclude_paths: Vec<String>,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<ToolOutcome> {
        let start = self
            .firecrawl
            .crawl_start(&url.text, limit, max_depth, &include_paths, &exclude_paths)
            .await?;
        let expires_at =
            Timestamp::from_millis(now.as_millis().saturating_add(self.limits.job_ttl_ms));
        let handle = self.jobs.insert(
            start.id,
            principal.workspace_id.clone(),
            principal.bot_id,
            principal.run_id,
            limit,
            now,
            expires_at,
            start.status.clone(),
        );
        draft.job_handle = Some(handle.clone());
        Ok(ToolOutcome::CrawlStarted(CrawlStartOutcome {
            handle,
            status: start.status,
            expires_at,
        }))
    }

    #[allow(clippy::collapsible_if)]
    async fn web_crawl_status(
        &mut self,
        principal: &Principal,
        handle: &str,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<ToolOutcome> {
        let job = {
            let job = self.jobs.get(
                handle,
                &principal.workspace_id,
                principal.bot_id,
                principal.run_id,
                now,
            )?;
            job.clone()
        };
        draft.job_handle = Some(handle.to_owned());
        let status = self.firecrawl.crawl_status(job.raw_id()).await?;
        let artifact = if terminal_status(&status.status) && job.artifact.is_none() {
            let pages = batch_pages(&status, &[], &principal.web, self.resolver.as_ref()).await;
            let bytes = serde_json::to_vec(&json!({"pages": pages}))
                .map_err(|_| ToolError::Internal("crawl_json"))?;
            let artifact_cap = principal
                .web
                .max_artifact_bytes
                .min(self.limits.max_artifact_bytes);
            if bytes.len() > artifact_cap {
                return Err(ToolError::Artifact("too_large"));
            }
            Some(
                self.artifacts
                    .put(
                        &principal.workspace_id,
                        &principal.run_id.to_string(),
                        "application/json",
                        bytes,
                        30,
                    )
                    .await?,
            )
        } else {
            job.artifact.clone()
        };
        {
            let current = self.jobs.get(
                handle,
                &principal.workspace_id,
                principal.bot_id,
                principal.run_id,
                now,
            )?;
            current.status = status.status.clone();
            current.pages_done = status.completed;
            current.artifact = artifact.clone();
        }
        draft.pages_done = status.completed as u32;
        draft.artifact_id = artifact.as_ref().map(|receipt| receipt.id.clone());
        let errors = crawl_errors(&status);
        Ok(ToolOutcome::CrawlStatus(CrawlStatusOutcome {
            handle: handle.to_owned(),
            status: status.status,
            pages_requested: job.pages_requested,
            pages_done: status.completed,
            errors,
            artifact,
            expires_at: job.expires_at,
        }))
    }

    async fn web_crawl_cancel(
        &mut self,
        principal: &Principal,
        handle: &str,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<ToolOutcome> {
        let job = {
            let job = self.jobs.get(
                handle,
                &principal.workspace_id,
                principal.bot_id,
                principal.run_id,
                now,
            )?;
            job.clone()
        };
        draft.job_handle = Some(handle.to_owned());
        let status = if terminal_status(&job.status) {
            job.status.clone()
        } else {
            self.firecrawl.crawl_cancel(job.raw_id()).await?;
            "cancelled".to_owned()
        };
        {
            let current = self.jobs.get(
                handle,
                &principal.workspace_id,
                principal.bot_id,
                principal.run_id,
                now,
            )?;
            current.status = status.clone();
        }
        draft.pages_done = job.pages_done as u32;
        Ok(ToolOutcome::CrawlCancelled(CrawlCancelOutcome {
            handle: handle.to_owned(),
            status,
        }))
    }
}

fn web_request_has_url(request: &ToolRequest) -> bool {
    matches!(
        request,
        ToolRequest::WebRead(_)
            | ToolRequest::WebFindLinks(_)
            | ToolRequest::WebBatch(_)
            | ToolRequest::WebCrawlStart(_)
    )
}

async fn prepare_web(
    request: &ToolRequest,
    principal: &Principal,
    caller_key: Option<&str>,
    draft: &mut AuditDraft,
    _now: Timestamp,
    resolver: &dyn crate::web::url::AddressResolver,
    limits: &WebToolsLimits,
) -> ToolResult<PreparedWeb> {
    draft.provider = Some(Provider::FirecrawlLocal);
    let (kind, class, pages_requested, input_digest) = match request {
        ToolRequest::WebRead(args) => {
            let url = validate_public(&args.url, &principal.web, resolver).await?;
            record_url(draft, &url);
            let key = ContentHash::compute_json(&(
                &principal.workspace_id,
                principal.bot_id,
                principal.run_id,
                WebTool::Read.as_str(),
                url.digest,
                caller_key,
            ))
            .map_err(|_| ToolError::Internal("idempotency_key"))?
            .to_string();
            (
                WebKind::Read {
                    url: url.clone(),
                    idempotency_key: key,
                },
                ApprovalClass::A0,
                1,
                Some(url.digest),
            )
        }
        ToolRequest::WebFindLinks(args) => {
            if args.limit == 0 || args.limit > limits.max_links {
                return Err(ToolError::InvalidRequest("link_limit"));
            }
            let url = validate_public(&args.url, &principal.web, resolver).await?;
            record_url(draft, &url);
            let key = ContentHash::compute_json(&(
                &principal.workspace_id,
                principal.bot_id,
                principal.run_id,
                WebTool::FindLinks.as_str(),
                url.digest,
                args.limit,
                caller_key,
            ))
            .map_err(|_| ToolError::Internal("idempotency_key"))?
            .to_string();
            (
                WebKind::Links {
                    url: url.clone(),
                    limit: args.limit,
                    idempotency_key: key,
                },
                ApprovalClass::A0,
                1,
                Some(url.digest),
            )
        }
        ToolRequest::WebBatch(args) => {
            if args.urls.is_empty() || args.urls.len() > limits.max_batch_urls as usize {
                return Err(ToolError::InvalidRequest("batch_urls"));
            }
            let class = if args.urls.len() > principal.web.max_batch_urls as usize {
                ApprovalClass::A3
            } else {
                ApprovalClass::A1
            };
            let mut urls = Vec::new();
            for raw in &args.urls {
                let url = validate_public(raw, &principal.web, resolver).await?;
                record_url(draft, &url);
                urls.push(url);
            }
            let input_digest =
                ContentHash::compute_json(&urls.iter().map(|url| &url.text).collect::<Vec<_>>())
                    .map_err(|_| ToolError::Internal("batch_digest"))?;
            (
                WebKind::Batch { urls, input_digest },
                class,
                args.urls.len() as u32,
                Some(input_digest),
            )
        }
        ToolRequest::WebCrawlStart(args) => {
            validate_crawl_args(args, limits)?;
            let class = if args.limit > principal.web.max_crawl_pages
                || args.max_depth > principal.web.max_crawl_depth
            {
                ApprovalClass::A3
            } else {
                ApprovalClass::A1
            };
            let url = validate_public(&args.url, &principal.web, resolver).await?;
            record_url(draft, &url);
            let input_digest = ContentHash::compute_json(&(
                &url.text,
                args.limit,
                args.max_depth,
                &args.include_paths,
                &args.exclude_paths,
            ))
            .map_err(|_| ToolError::Internal("crawl_digest"))?;
            (
                WebKind::CrawlStart {
                    url,
                    limit: args.limit,
                    max_depth: args.max_depth,
                    include_paths: args.include_paths.clone(),
                    exclude_paths: args.exclude_paths.clone(),
                },
                class,
                args.limit as u32,
                Some(input_digest),
            )
        }
        ToolRequest::WebCrawlStatus(WebCrawlHandleArgs { handle }) => (
            WebKind::CrawlStatus {
                handle: validate_handle(handle)?,
            },
            ApprovalClass::A0,
            0,
            None,
        ),
        ToolRequest::WebCrawlCancel(WebCrawlHandleArgs { handle }) => (
            WebKind::CrawlCancel {
                handle: validate_handle(handle)?,
            },
            ApprovalClass::A0,
            0,
            None,
        ),
        _ => return Err(ToolError::UnknownTool),
    };
    Ok(PreparedWeb {
        typed: request.clone(),
        kind,
        class,
        pages_requested,
        input_digest,
    })
}

fn record_url(draft: &mut AuditDraft, url: &PublicUrl) {
    if !draft.url_digests.contains(&url.digest) {
        draft.url_digests.push(url.digest);
    }
    if !draft.origins.contains(&url.origin) {
        draft.origins.push(url.origin.clone());
    }
}

fn validate_handle(handle: &str) -> ToolResult<String> {
    if handle.is_empty() || handle.len() > 64 || !handle.starts_with("wh_") {
        return Err(ToolError::WebUnknown);
    }
    Ok(handle.to_owned())
}

fn validate_crawl_args(args: &WebCrawlStartArgs, limits: &WebToolsLimits) -> ToolResult<()> {
    if args.limit == 0
        || args.limit > limits.max_crawl_pages
        || args.max_depth == 0
        || args.max_depth > limits.max_crawl_depth
    {
        return Err(ToolError::InvalidRequest("crawl_limits"));
    }
    validate_paths(&args.include_paths)?;
    validate_paths(&args.exclude_paths)?;
    Ok(())
}

fn validate_paths(paths: &[String]) -> ToolResult<()> {
    if paths.len() > 20 {
        return Err(ToolError::InvalidRequest("path_filters"));
    }
    for path in paths {
        if path.is_empty()
            || path.len() > 512
            || !path.starts_with('/')
            || path.contains("..")
            || path.chars().any(char::is_control)
        {
            return Err(ToolError::InvalidRequest("path_filters"));
        }
    }
    Ok(())
}

async fn normalize_links(
    links: Vec<WebLink>,
    same_origin: Option<&str>,
    grant: &WebGrant,
    resolver: &dyn crate::web::url::AddressResolver,
    limit: u16,
) -> Vec<WebLink> {
    let mut seen = BTreeSet::new();
    let mut output = Vec::new();
    for link in links {
        if output.len() >= limit as usize {
            break;
        }
        // Discovered URLs are untrusted. Re-run grant, syntax, and DNS checks
        // before returning them to the caller.
        let Ok(url) = validate_link(&link.url, grant, resolver, same_origin).await else {
            continue;
        };
        if seen.insert(url.text.clone()) {
            output.push(WebLink {
                url: url.text,
                title: link
                    .title
                    .as_deref()
                    .map(|title| sanitize_text(truncate_utf8(title, 256))),
            });
        }
    }
    output
}

fn terminal_status(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled" | "canceled")
}

async fn batch_pages(
    status: &JobStatus,
    fallback_urls: &[String],
    grant: &WebGrant,
    resolver: &dyn crate::web::url::AddressResolver,
) -> Vec<Value> {
    let mut pages = Vec::new();
    for (index, page) in status.pages.iter().enumerate() {
        let url = page
            .source_url
            .clone()
            .or_else(|| fallback_urls.get(index).cloned())
            .unwrap_or_default();
        // Provider-reported page URLs are untrusted input: validate the origin
        // and DNS before including the page in an artifact.
        if validate_link(&url, grant, resolver, None).await.is_err() {
            continue;
        }
        pages.push(json!({
            "url": url,
            "status_code": page.status_code,
            "markdown": sanitize_text(&page.markdown),
            "links": normalize_links(page.links.clone(), None, grant, resolver, 500).await,
            "trust": "untrusted"
        }));
    }
    pages
}

fn crawl_errors(status: &JobStatus) -> Vec<CrawlErrorCount> {
    let mut counts = BTreeMap::new();
    for page in &status.pages {
        if let Some(code) = page.status_code {
            let kind = match code {
                400..=499 => "http_4xx",
                500..=599 => "http_5xx",
                _ => continue,
            };
            *counts.entry(kind).or_insert(0_u64) += 1;
        }
    }
    counts
        .into_iter()
        .map(|(kind, count)| CrawlErrorCount {
            kind: kind.into(),
            count,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_filters_and_handles_are_bounded() {
        assert!(validate_paths(&["/docs/../private".into()]).is_err());
        assert!(validate_paths(&["/docs/*".into()]).is_ok());
        assert!(validate_handle("raw-provider-id").is_err());
        assert!(validate_handle("wh_01J").is_ok());
    }
}
