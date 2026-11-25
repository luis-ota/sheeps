//! Session, profile, origin, and approval checks for the browser gateway.
//!
//! These methods run outside the bot sandbox and never trust page text,
//! model-provided ids, or an approval that does not match the exact operation.

use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;

use crate::adapter::{AdapterCapture, AdapterOpen, AdapterPage};
use crate::authorization::{ApprovalProof, ApprovalRequest};
use crate::class::{ApprovalClass, BrowserTool};
use crate::error::{BrowserError, BrowserResult};
use crate::gateway::BrowserGateway;
use crate::origin::{Origin, PageUrl};
use crate::profile::{ProfileBinding, ProfileId};
use crate::protocol::{CaptureOutcome, OpenRequest, OpenResult, RequestMeta, ToolOutcome};
use crate::session::{BrowserSession, SessionDraft, SessionState, TabHandle};

impl BrowserGateway {
    pub(crate) fn open(
        &mut self,
        principal: &crate::authorization::Principal,
        request: &OpenRequest,
        meta: &RequestMeta,
        now: Timestamp,
    ) -> BrowserResult<ToolOutcome> {
        let profile = self.resolve_profile(principal, request.profile_id.as_ref())?;
        let tool = BrowserTool::Open;
        let mut class = tool.class_for(profile.class);
        let page = PageUrl::parse(&request.url)?;
        let origin = page.origin()?;
        self.origin_policy.validate(&origin)?;
        if !principal.grant.allows_origin(&origin) {
            if !principal.grant.allow_new_origins {
                return Err(BrowserError::DeniedOrigin(origin.to_string()));
            }
            if class < ApprovalClass::A2 {
                class = ApprovalClass::A2;
            }
        }
        let class = self.class_with_ceiling(principal, class)?;
        if let Some(gate) = self.gate(
            principal,
            tool,
            class,
            &profile,
            None,
            None,
            None,
            &format!(
                "open:{}:{}:{}",
                request.url,
                request.read_only,
                request.group.as_deref().unwrap_or_default()
            ),
            meta.approval.as_ref(),
            now,
        )? {
            return Ok(ToolOutcome::NeedsApproval(gate));
        }
        let open = self.sessions.count_for_bot(principal.bot_id);
        self.quotas.check_tabs(open, self.limits.max_tabs_per_bot)?;
        self.quotas.charge_navigation(
            principal.bot_id,
            now,
            self.limits.max_navigations_per_minute,
        )?;
        let group = request.group.clone().unwrap_or_else(|| {
            format!("run-{}", principal.run_id.to_string().to_ascii_lowercase())
        });
        let adapter_open = AdapterOpen {
            url: page.as_str().to_owned(),
            read_only: request.read_only,
            group: group.clone(),
            allowed_origins: vec![origin.to_string()],
            profile_id: profile.id.to_string(),
        };
        let opened = self.adapter.open(&adapter_open)?;
        let opened_page = match adapter_page_url(&opened, &origin) {
            Ok(page) => page,
            Err(error) => {
                let _ = self.adapter.close_tab(opened.tab);
                return Err(error);
            }
        };
        if opened_page.origin()? != origin {
            let _ = self.adapter.close_tab(opened.tab);
            return Err(BrowserError::DeniedOrigin(opened.url));
        }
        let handle = self.handles.next_handle()?;
        let draft = SessionDraft {
            handle: handle.clone(),
            browse_tab: opened.tab,
            profile_id: profile.id.clone(),
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            workspace_id: principal.workspace_id.clone(),
            group,
            read_only: request.read_only,
            allowed_origins: [origin].into_iter().collect(),
        };
        let mut session = match BrowserSession::from_draft(draft, now) {
            Ok(session) => session,
            Err(error) => {
                let _ = self.adapter.close_tab(opened.tab);
                return Err(error);
            }
        };
        session.set_page(opened_page, opened.page_digest, now);
        if opened.challenge.is_some() {
            session.set_state(SessionState::BlockedHuman, now);
        }
        if let Err(error) = self.sessions.insert(session) {
            let _ = self.adapter.close_tab(opened.tab);
            return Err(error);
        }
        Ok(ToolOutcome::Opened(OpenResult {
            handle,
            url: opened.url,
            title: opened.title,
            profile_id: profile.id,
            read_only: request.read_only,
            page_digest: opened.page_digest,
            challenge: opened.challenge,
        }))
    }

    pub(crate) fn resolve_profile(
        &self,
        principal: &crate::authorization::Principal,
        hint: Option<&ProfileId>,
    ) -> BrowserResult<ProfileBinding> {
        let profile = match hint {
            Some(profile) => profile.clone(),
            None => {
                if principal.grant.profiles.len() != 1 {
                    return Err(BrowserError::ProfileDenied);
                }
                principal
                    .grant
                    .profiles
                    .iter()
                    .next()
                    .cloned()
                    .ok_or(BrowserError::ProfileDenied)?
            }
        };
        if !principal.grant.allows_profile(&profile) {
            return Err(BrowserError::ProfileDenied);
        }
        self.profiles
            .bind(&profile, principal.bot_id, &principal.workspace_id)
    }

    pub(crate) fn session_scope(
        &mut self,
        principal: &crate::authorization::Principal,
        handle: &TabHandle,
        now: Timestamp,
    ) -> BrowserResult<(BrowserSession, ProfileBinding)> {
        let session = self
            .sessions
            .resolve(handle, principal.bot_id, principal.run_id, now)?;
        if !principal.grant.allows_profile(&session.profile_id) {
            return Err(BrowserError::ProfileDenied);
        }
        let binding = self.profiles.bind(
            &session.profile_id,
            principal.bot_id,
            &principal.workspace_id,
        )?;
        if binding.id != session.profile_id {
            return Err(BrowserError::ProfileDenied);
        }
        Ok((session, binding))
    }

    pub(crate) fn class_for(
        &self,
        principal: &crate::authorization::Principal,
        tool: BrowserTool,
        binding: &ProfileBinding,
    ) -> BrowserResult<ApprovalClass> {
        self.class_with_ceiling(principal, tool.class_for(binding.class))
    }

    pub(crate) fn class_with_ceiling(
        &self,
        principal: &crate::authorization::Principal,
        class: ApprovalClass,
    ) -> BrowserResult<ApprovalClass> {
        if class.fits(principal.grant.max_class) {
            Ok(class)
        } else {
            Err(BrowserError::Scope)
        }
    }

    pub(crate) fn require_clearance(
        &self,
        principal: &crate::authorization::Principal,
        binding: &ProfileBinding,
        tool: BrowserTool,
    ) -> BrowserResult<()> {
        let content_tool = matches!(
            tool,
            BrowserTool::Read
                | BrowserTool::Find
                | BrowserTool::Screenshot
                | BrowserTool::CaptureNetwork
                | BrowserTool::CaptureConsole
                | BrowserTool::Record
        );
        if content_tool && binding.class > principal.grant.provider_clearance {
            return Err(BrowserError::DataClearance);
        }
        Ok(())
    }

    pub(crate) fn refuse_writes(
        &self,
        session: &BrowserSession,
        binding: &ProfileBinding,
    ) -> BrowserResult<()> {
        if session.read_only || binding.read_only {
            return Err(BrowserError::ReadOnly);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn gate(
        &self,
        principal: &crate::authorization::Principal,
        tool: BrowserTool,
        class: ApprovalClass,
        binding: &ProfileBinding,
        session: Option<&BrowserSession>,
        handle: Option<&TabHandle>,
        page_digest: Option<ContentHash>,
        material: &str,
        approval: Option<&ApprovalProof>,
        now: Timestamp,
    ) -> BrowserResult<Option<ApprovalRequest>> {
        if !class.needs_human() {
            return Ok(None);
        }
        let origin = match session {
            Some(session) => session_origin(session)?,
            None => None,
        };
        let op_hash = operation_hash(
            tool,
            class,
            &binding.id,
            handle,
            origin.as_ref(),
            page_digest,
            material,
            self.policy_version,
            principal.grant.version,
        );
        let expires_at = now
            .checked_add(self.limits.approval_ttl_ms)
            .ok_or(BrowserError::Internal("approval_ttl"))?;
        let request = ApprovalRequest {
            tool,
            class,
            op_hash,
            profile_id: binding.id.clone(),
            tab_handle: handle.cloned(),
            origin,
            page_digest,
            policy_version: self.policy_version,
            grant_version: principal.grant.version,
            expires_at,
        };
        match approval {
            Some(proof) => {
                request.verify(proof, now)?;
                Ok(None)
            }
            None => Ok(Some(request)),
        }
    }

    pub(crate) fn apply_page(
        &mut self,
        session: &BrowserSession,
        page: &AdapterPage,
        now: Timestamp,
    ) -> BrowserResult<AppliedPage> {
        if page.url.is_empty() {
            self.sessions
                .set_digest(session.handle(), page.page_digest, now)?;
            return Ok(AppliedPage {
                origin: session_origin(session)?.ok_or(BrowserError::Internal("session_origin"))?,
                url: session
                    .page()
                    .map(|page| page.as_str().to_owned())
                    .unwrap_or_default(),
                digest: page.page_digest,
            });
        }
        let page_url = PageUrl::parse(&page.url)?;
        let origin = page_url.origin()?;
        self.origin_policy.validate(&origin)?;
        if !session.allows_origin(&origin) {
            return Err(BrowserError::DeniedOrigin(origin.to_string()));
        }
        self.sessions
            .set_page(session.handle(), page_url, page.page_digest, now)?;
        Ok(AppliedPage {
            origin,
            url: page.url.clone(),
            digest: page.page_digest,
        })
    }
}

pub(crate) struct AppliedPage {
    pub(crate) origin: Origin,
    pub(crate) url: String,
    pub(crate) digest: ContentHash,
}

pub(crate) fn require_running(session: &BrowserSession) -> BrowserResult<()> {
    if session.state() == SessionState::BlockedHuman {
        return Err(BrowserError::Conflict);
    }
    Ok(())
}

pub(crate) fn adapter_page_url(page: &AdapterPage, fallback: &Origin) -> BrowserResult<PageUrl> {
    if page.url.is_empty() {
        return PageUrl::parse(&format!("{fallback}/"));
    }
    PageUrl::parse(&page.url)
}

pub(crate) fn session_origin(session: &BrowserSession) -> BrowserResult<Option<Origin>> {
    match session.page() {
        Some(page) => Ok(Some(page.origin()?)),
        None => Ok(None),
    }
}

pub(crate) fn capture_outcome(
    capture: AdapterCapture,
    origin: Option<Origin>,
    max_bytes: u64,
) -> CaptureOutcome {
    let clean = crate::text::sanitize_text(&capture.text, max_bytes as usize);
    CaptureOutcome {
        text: clean.text,
        bytes: clean.bytes,
        truncated: clean.truncated || capture.truncated,
        redactions: capture.redactions,
        origin,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn operation_hash(
    tool: BrowserTool,
    class: ApprovalClass,
    profile: &ProfileId,
    handle: Option<&TabHandle>,
    origin: Option<&Origin>,
    page_digest: Option<ContentHash>,
    material: &str,
    policy_version: u64,
    grant_version: u64,
) -> ContentHash {
    let value = serde_json::json!({
        "tool": tool.as_str(),
        "class": class.as_str(),
        "profile": profile.to_string(),
        "handle": handle.map(TabHandle::as_str).unwrap_or_default(),
        "origin": origin.map(Origin::to_string).unwrap_or_default(),
        "page_digest": page_digest.map(|digest| digest.to_string()).unwrap_or_default(),
        "material": material,
        "policy_version": policy_version,
        "grant_version": grant_version
    });
    ContentHash::compute_bytes(value.to_string().as_bytes())
}
