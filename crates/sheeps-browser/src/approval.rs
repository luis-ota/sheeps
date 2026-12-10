//! Approval key and issued-approval ledger.
//!
//! The gateway authenticates the operation hash with an HMAC key a bot never
//! sees, remembers every request it issued, keeps the first expiry instead of
//! minting a fresh deadline on each retry, and consumes a decision exactly
//! once. A proof that names an unknown hash, another bot or run, a consumed
//! request, or a different expiry is refused.
//!
//! Gap (see `GAPS.md`): the core `Approval` aggregate persists a payload hash
//! for typed `ActionPayload` variants and has no browser variant yet. Until it
//! does, this in-memory ledger is the source of truth for browser approvals.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;
use sheeps_store::{SetSetting, Store};
use ulid::Ulid;

use crate::authorization::{ApprovalProof, ApprovalRequest};
use crate::error::{BrowserError, BrowserResult};
use crate::gateway::StepUpVerifier;

/// How long a spent or expired request stays inspectable.
const RETENTION_MS: u64 = 60 * 60 * 1000;

/// Most requests the in-memory ledger tracks per run. A full ledger refuses
/// new requests instead of growing without bound; retries of a live request
/// still return the original decision.
const MAX_TRACKED_APPROVALS_PER_RUN: usize = 1_024;

type LedgerKey = (BotId, RunId, ContentHash);

/// Secret that authenticates operation hashes.
#[derive(Clone, PartialEq, Eq)]
pub struct ApprovalKey([u8; 32]);

impl ApprovalKey {
    /// Wrap 32 bytes from a CSPRNG or the coordinator's key store.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Process-local key for development and tests.
    ///
    /// Production must inject a key from the coordinator; this one is derived
    /// from two fresh ULIDs and is not a substitute for a key store.
    pub fn ephemeral() -> Self {
        let mut bytes = [0_u8; 32];
        bytes[..16].copy_from_slice(&Ulid::new().to_bytes());
        bytes[16..].copy_from_slice(&Ulid::new().to_bytes());
        Self(bytes)
    }

    /// HMAC-SHA256 of `message`, as a `ContentHash`.
    pub fn mac(&self, message: &[u8]) -> ContentHash {
        let mut inner_pad = [0x36_u8; 64];
        let mut outer_pad = [0x5c_u8; 64];
        for (index, byte) in self.0.iter().enumerate() {
            inner_pad[index] ^= byte;
            outer_pad[index] ^= byte;
        }
        let mut inner = Sha256::new();
        inner.update(inner_pad);
        inner.update(message);
        let inner = inner.finalize();
        let mut outer = Sha256::new();
        outer.update(outer_pad);
        outer.update(inner);
        ContentHash::from_bytes(outer.finalize().into())
    }

    /// Load a persistent 32-byte approval key from `store`, or generate and
    /// persist one if absent.
    pub fn load_or_create(store: &Arc<Mutex<Store>>) -> BrowserResult<Self> {
        const KEY: &str = "browser.approval_key";
        let mut guard = store
            .lock()
            .map_err(|_| BrowserError::Unavailable("approval_key_store"))?;
        if let Some(record) = guard
            .get_setting(KEY)
            .map_err(|_| BrowserError::Unavailable("approval_key_store"))?
        {
            let hex = record
                .value
                .as_str()
                .ok_or(BrowserError::Unavailable("approval_key_store"))?;
            let parsed = ContentHash::from_hex(hex)
                .map_err(|_| BrowserError::Unavailable("approval_key_store"))?;
            return Ok(Self(*parsed.as_bytes()));
        }
        let generated = Self::ephemeral();
        let hex = ContentHash::from_bytes(generated.0).to_string();
        guard
            .set_setting(SetSetting {
                key: KEY.to_owned(),
                value: serde_json::Value::String(hex),
                updated_at_ms: 0,
            })
            .map_err(|_| BrowserError::Unavailable("approval_key_store"))?;
        Ok(generated)
    }
}

/// HMAC-backed single-use `StepUpVerifier` for `a3` approvals.
///
/// Verifies assertions of the form `<nonce>:<mac_hex>` signed by the
/// injected [`ApprovalKey`] and bound to `(human, bot, run, op_hash, nonce)`.
pub struct SignedStepUpVerifier {
    key: ApprovalKey,
    consumed_ops: BTreeSet<ContentHash>,
    consumed_assertions: BTreeSet<String>,
}

impl SignedStepUpVerifier {
    /// Construct a verifier using the coordinator's persistent [`ApprovalKey`].
    pub fn new(key: ApprovalKey) -> Self {
        Self {
            key,
            consumed_ops: BTreeSet::new(),
            consumed_assertions: BTreeSet::new(),
        }
    }

    /// Mint a signed single-use assertion for a human step-up confirmation.
    pub fn issue_assertion(
        key: &ApprovalKey,
        human: &str,
        bot: BotId,
        run: RunId,
        op_hash: ContentHash,
        nonce: &str,
    ) -> String {
        let payload = Self::payload(human, bot, run, op_hash, nonce);
        let mac = key.mac(&payload);
        format!("{nonce}:{mac}")
    }

    fn payload(human: &str, bot: BotId, run: RunId, op_hash: ContentHash, nonce: &str) -> Vec<u8> {
        let mut material = Vec::new();
        material.extend_from_slice(b"sheeps-step-up-v1");
        for part in [
            human.as_bytes(),
            bot.as_ulid().to_string().as_bytes(),
            run.as_ulid().to_string().as_bytes(),
            op_hash.as_bytes(),
            nonce.as_bytes(),
        ] {
            material.extend_from_slice(&(part.len() as u64).to_le_bytes());
            material.extend_from_slice(part);
        }
        material
    }
}

impl StepUpVerifier for SignedStepUpVerifier {
    fn verify(
        &mut self,
        human: &str,
        bot: BotId,
        run: RunId,
        op_hash: ContentHash,
        assertion: &str,
        _now: Timestamp,
    ) -> BrowserResult<()> {
        let Some((nonce, mac_hex)) = assertion.split_once(':') else {
            return Err(BrowserError::ApprovalMismatch);
        };
        if nonce.is_empty()
            || self.consumed_ops.contains(&op_hash)
            || self.consumed_assertions.contains(assertion)
        {
            return Err(BrowserError::ApprovalMismatch);
        }
        let expected_mac = self
            .key
            .mac(&Self::payload(human, bot, run, op_hash, nonce));
        let provided_mac =
            ContentHash::from_hex(mac_hex).map_err(|_| BrowserError::ApprovalMismatch)?;
        if expected_mac != provided_mac {
            return Err(BrowserError::ApprovalMismatch);
        }
        self.consumed_ops.insert(op_hash);
        self.consumed_assertions.insert(assertion.to_owned());
        Ok(())
    }
}

impl fmt::Debug for ApprovalKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApprovalKey(<redacted>)")
    }
}

#[derive(Debug)]
struct Issued {
    request: ApprovalRequest,
    bot_id: BotId,
    run_id: RunId,
    consumed: bool,
    decision: Option<bool>,
}

/// Requests the gateway issued, keyed by `(bot, run, operation hash)`.
///
/// The run is part of the key so one run can never replace, inspect, or spend
/// another run's request even when the operation hash is identical.
#[derive(Debug, Default)]
pub struct ApprovalLedger {
    issued: BTreeMap<LedgerKey, Issued>,
}

impl ApprovalLedger {
    /// Record a request, or return the live original for the same operation.
    ///
    /// A retry before expiry gets the same `expires_at`; the deadline is never
    /// extended by asking again.
    pub fn issue(
        &mut self,
        bot: BotId,
        run: RunId,
        request: ApprovalRequest,
        now: Timestamp,
    ) -> BrowserResult<ApprovalRequest> {
        self.issued.retain(|_, issued| {
            issued
                .request
                .expires_at
                .checked_add(RETENTION_MS)
                .is_some_and(|keep_until| now <= keep_until)
        });
        let key = (bot, run, request.op_hash);
        if !self.issued.contains_key(&key)
            && self
                .issued
                .keys()
                .filter(|(entry_bot, entry_run, _)| *entry_bot == bot && *entry_run == run)
                .count()
                >= MAX_TRACKED_APPROVALS_PER_RUN
        {
            return Err(BrowserError::Quota("approvals"));
        }
        if let Some(existing) = self.issued.get(&key) {
            if !existing.consumed && now <= existing.request.expires_at {
                return Ok(existing.request.clone());
            }
            // A spent or expired request is replaced by a fresh one: the old
            // proof is still refused (its expiry and decision no longer match),
            // but a later identical call can ask a human again.
        }
        self.issued.insert(
            key,
            Issued {
                request: request.clone(),
                bot_id: bot,
                run_id: run,
                consumed: false,
                decision: None,
            },
        );
        Ok(request)
    }

    /// Verify a proof against the original request and spend it.
    pub fn consume(
        &mut self,
        bot: BotId,
        run: RunId,
        proof: &ApprovalProof,
        now: Timestamp,
    ) -> BrowserResult<()> {
        let issued = self
            .issued
            .get_mut(&(bot, run, proof.op_hash))
            .ok_or(BrowserError::ApprovalMismatch)?;
        if issued.bot_id != bot || issued.run_id != run || issued.consumed {
            return Err(BrowserError::ApprovalMismatch);
        }
        if now > issued.request.expires_at {
            return Err(BrowserError::ApprovalExpired);
        }
        let step_up = issued.decision.ok_or(BrowserError::ApprovalMismatch)?;
        if issued.request.class.needs_step_up() && !step_up {
            return Err(BrowserError::ApprovalMismatch);
        }
        issued.request.verify(proof, now)?;
        issued.consumed = true;
        Ok(())
    }

    /// Record a decision received through the trusted human coordinator.
    /// This method must never be exposed through a bot-facing tool.
    pub fn record_human_decision(
        &mut self,
        bot: BotId,
        run: RunId,
        op_hash: ContentHash,
        step_up: bool,
        now: Timestamp,
    ) -> BrowserResult<()> {
        let issued = self
            .issued
            .get_mut(&(bot, run, op_hash))
            .ok_or(BrowserError::ApprovalMismatch)?;
        if issued.bot_id != bot
            || issued.run_id != run
            || issued.consumed
            || issued.decision.is_some()
        {
            return Err(BrowserError::ApprovalMismatch);
        }
        if now > issued.request.expires_at {
            return Err(BrowserError::ApprovalExpired);
        }
        if issued.request.class.needs_step_up() && !step_up {
            return Err(BrowserError::ApprovalMismatch);
        }
        issued.decision = Some(step_up);
        Ok(())
    }

    /// Drop everything issued to a finished run.
    pub fn forget_run(&mut self, bot: BotId, run: RunId) {
        self.issued
            .retain(|_, issued| issued.run_id != run || issued.bot_id != bot);
    }

    /// Number of tracked requests.
    pub fn len(&self) -> usize {
        self.issued.len()
    }

    /// Whether nothing is tracked.
    pub fn is_empty(&self) -> bool {
        self.issued.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authorization::ApprovalSummary;
    use crate::class::{ApprovalClass, BrowserTool};
    use crate::profile::ProfileId;
    use crate::session::TabHandle;

    fn ids() -> (BotId, RunId) {
        (BotId::from_ulid(Ulid::new()), RunId::from_ulid(Ulid::new()))
    }

    fn request(run: RunId, op: &[u8], now: Timestamp) -> ApprovalRequest {
        ApprovalRequest {
            tool: BrowserTool::Act,
            class: ApprovalClass::A2,
            op_hash: ContentHash::compute_bytes(op),
            profile_id: ProfileId::for_run(run),
            tab_handle: Some(TabHandle::from_u128(1)),
            origin: None,
            page_digest: None,
            policy_version: 1,
            grant_version: 1,
            expires_at: now.checked_add(1_000).unwrap(),
            summary: ApprovalSummary::new("click"),
        }
    }

    fn proof(request: &ApprovalRequest) -> ApprovalProof {
        ApprovalProof {
            op_hash: request.op_hash,
            tab_handle: TabHandle::from_u128(1),
            page_digest: request.page_digest,
            policy_version: 1,
            grant_version: 1,
            expires_at: request.expires_at,
            approved_by_human: true,
            step_up: false,
        }
    }

    #[test]
    fn mac_depends_on_the_key_and_the_message() {
        let first = ApprovalKey::from_bytes([1; 32]);
        let second = ApprovalKey::from_bytes([2; 32]);
        assert_eq!(first.mac(b"op"), first.mac(b"op"));
        assert_ne!(first.mac(b"op"), first.mac(b"other"));
        assert_ne!(first.mac(b"op"), second.mac(b"op"));
        assert_ne!(first.mac(b"op"), ContentHash::compute_bytes(b"op"));
        assert_eq!(format!("{first:?}"), "ApprovalKey(<redacted>)");
    }

    #[test]
    fn retry_returns_the_original_deadline() {
        let (bot, run) = ids();
        let mut ledger = ApprovalLedger::default();
        let t0 = Timestamp::from_millis(100);
        let first = ledger.issue(bot, run, request(run, b"a", t0), t0).unwrap();
        let t1 = Timestamp::from_millis(900);
        let again = ledger.issue(bot, run, request(run, b"a", t1), t1).unwrap();
        assert_eq!(first.expires_at, again.expires_at);
        assert_eq!(first.expires_at, Timestamp::from_millis(1_100));
    }

    #[test]
    fn a_decision_is_consumed_exactly_once() {
        let (bot, run) = ids();
        let mut ledger = ApprovalLedger::default();
        let now = Timestamp::from_millis(10);
        let issued = ledger
            .issue(bot, run, request(run, b"a", now), now)
            .unwrap();
        let proof = proof(&issued);
        assert_eq!(
            ledger.consume(bot, run, &proof, now),
            Err(BrowserError::ApprovalMismatch)
        );
        ledger
            .record_human_decision(bot, run, issued.op_hash, false, now)
            .unwrap();
        assert!(ledger.consume(bot, run, &proof, now).is_ok());
        assert_eq!(
            ledger.consume(bot, run, &proof, now),
            Err(BrowserError::ApprovalMismatch)
        );
    }

    #[test]
    fn a_spent_request_can_be_approved_again_with_a_new_deadline() {
        let (bot, run) = ids();
        let mut ledger = ApprovalLedger::default();
        let t0 = Timestamp::from_millis(100);
        let first = ledger.issue(bot, run, request(run, b"a", t0), t0).unwrap();
        let first_proof = proof(&first);
        ledger
            .record_human_decision(bot, run, first.op_hash, false, t0)
            .unwrap();
        assert!(ledger.consume(bot, run, &first_proof, t0).is_ok());
        let t1 = Timestamp::from_millis(500);
        let again = ledger.issue(bot, run, request(run, b"a", t1), t1).unwrap();
        assert_eq!(again.expires_at, Timestamp::from_millis(1_500));
        // The spent proof cannot follow the new request.
        assert_eq!(
            ledger.consume(bot, run, &first_proof, t1),
            Err(BrowserError::ApprovalMismatch)
        );
        ledger
            .record_human_decision(bot, run, again.op_hash, false, t1)
            .unwrap();
        assert!(ledger.consume(bot, run, &proof(&again), t1).is_ok());
    }

    #[test]
    fn unknown_hash_foreign_owner_and_late_proofs_are_refused() {
        let (bot, run) = ids();
        let (other_bot, other_run) = ids();
        let mut ledger = ApprovalLedger::default();
        let now = Timestamp::from_millis(10);
        let issued = ledger
            .issue(bot, run, request(run, b"a", now), now)
            .unwrap();
        let mut forged = proof(&issued);
        forged.op_hash = ContentHash::compute_bytes(b"not issued");
        assert_eq!(
            ledger.consume(bot, run, &forged, now),
            Err(BrowserError::ApprovalMismatch)
        );
        assert_eq!(
            ledger.consume(other_bot, other_run, &proof(&issued), now),
            Err(BrowserError::ApprovalMismatch)
        );
        assert_eq!(
            ledger.consume(bot, run, &proof(&issued), Timestamp::from_millis(5_000)),
            Err(BrowserError::ApprovalExpired)
        );
    }

    #[test]
    fn a_failed_verification_does_not_spend_the_decision() {
        let (bot, run) = ids();
        let mut ledger = ApprovalLedger::default();
        let now = Timestamp::from_millis(10);
        let issued = ledger
            .issue(bot, run, request(run, b"a", now), now)
            .unwrap();
        ledger
            .record_human_decision(bot, run, issued.op_hash, false, now)
            .unwrap();
        let mut bad = proof(&issued);
        bad.approved_by_human = false;
        assert!(ledger.consume(bot, run, &bad, now).is_err());
        assert!(ledger.consume(bot, run, &proof(&issued), now).is_ok());
    }

    #[test]
    fn forget_run_drops_its_requests() {
        let (bot, run) = ids();
        let mut ledger = ApprovalLedger::default();
        let now = Timestamp::from_millis(10);
        let _ = ledger.issue(bot, run, request(run, b"a", now), now);
        assert!(!ledger.is_empty());
        ledger.forget_run(bot, run);
        assert!(ledger.is_empty());
    }

    #[test]
    fn the_ledger_is_capped() {
        let (bot, run) = ids();
        let mut ledger = ApprovalLedger::default();
        let now = Timestamp::from_millis(10);
        for index in 0..MAX_TRACKED_APPROVALS_PER_RUN {
            let op = format!("op{index}");
            ledger
                .issue(bot, run, request(run, op.as_bytes(), now), now)
                .unwrap();
        }
        assert_eq!(
            ledger.issue(bot, run, request(run, b"overflow", now), now),
            Err(BrowserError::Quota("approvals"))
        );
        assert_eq!(ledger.len(), MAX_TRACKED_APPROVALS_PER_RUN);
    }

    #[test]
    fn another_run_cannot_replace_a_live_request() {
        let (bot, run) = ids();
        let other = RunId::from_ulid(Ulid::new());
        let mut ledger = ApprovalLedger::default();
        let now = Timestamp::from_millis(10);
        let first = ledger
            .issue(bot, run, request(run, b"a", now), now)
            .unwrap();
        let second = ledger
            .issue(bot, other, request(other, b"a", now), now)
            .unwrap();
        // Same bot, same bytes, different run: two independent requests.
        assert_eq!(first.op_hash, second.op_hash);
        assert_eq!(ledger.len(), 2);
        let first_proof = proof(&first);
        ledger
            .record_human_decision(bot, run, first.op_hash, false, now)
            .unwrap();
        assert!(ledger.consume(bot, run, &first_proof, now).is_ok());
        // Spending one run's request never spends the other's.
        assert!(ledger.consume(bot, other, &first_proof, now).is_err());
        ledger
            .record_human_decision(bot, other, second.op_hash, false, now)
            .unwrap();
        assert!(ledger.consume(bot, other, &proof(&second), now).is_ok());
    }
}
