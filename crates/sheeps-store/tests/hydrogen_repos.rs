use sheeps_core::chat::{SessionId, SessionState};
use sheeps_core::ids::{BotId, MemoryId, RunId};
use sheeps_core::memory::{
    Confidence, MemoryActor, MemoryKind, MemoryOrigin, MemoryQuery, MemoryReadScope,
    MemoryRevision, MemoryScope, MemoryStatus, MemoryWriteContext, NewMemory, Trust, Verification,
    WorkspaceId,
};
use sheeps_core::model::HumanId;
use sheeps_core::secret::SecretRef;
use sheeps_core::time::Timestamp;
use sheeps_store::{
    BrowserApprovalClass, BrowserAuditDecision, BrowserDataClass, BrowserProfileAuthRecord,
    CapatazApprovalClass, CapatazChannelKind, CapatazPhase, ChannelRecord, ChatArtifactKind,
    FrozenPlanRecord, FrozenPlanState, IntentTicketRecord, IntentTicketState, MissedPolicy, NewBot,
    NewBrowserAuditEntry, NewBrowserGrant, NewChatArtifact, NewChatSession, NewPluginInstall,
    NewSchedule, NewSecretRef, PastureRecord, ScheduleState, Sha256Hash, SheepShareRecord,
    SheepShareState, StewardBindingKind, StewardBindingRecord, Store, StoreError, TeamRecord,
    WorkspaceRecord,
};
use tempfile::tempdir;
use ulid::Ulid;

fn open_temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state.sqlite3");
    let store = Store::open(&path).unwrap();
    (dir, store)
}

fn zero_hash() -> Sha256Hash {
    Sha256Hash::parse(&"0".repeat(64)).unwrap()
}

fn alt_hash() -> Sha256Hash {
    Sha256Hash::parse(&"a".repeat(64)).unwrap()
}

#[test]
fn plugins_crud_enable_disable_and_digest() {
    let (_dir, mut store) = open_temp_store();
    let p1 = store
        .install_plugin(NewPluginInstall {
            name: "audit-hook".to_owned(),
            version: "0.1.0".to_owned(),
            protocol_version: 1,
            digest: zero_hash(),
            executable_path: "/usr/local/bin/audit-hook".to_owned(),
            enabled: true,
            created_at_ms: 1_000,
        })
        .unwrap();
    assert!(p1.enabled);
    assert!(
        store
            .verify_plugin_digest("audit-hook", "0.1.0", &zero_hash())
            .unwrap()
    );
    assert!(
        !store
            .verify_plugin_digest("audit-hook", "0.1.0", &alt_hash())
            .unwrap()
    );

    let p2 = store
        .install_plugin(NewPluginInstall {
            name: "audit-hook".to_owned(),
            version: "0.2.0".to_owned(),
            protocol_version: 1,
            digest: alt_hash(),
            executable_path: "/usr/local/bin/audit-hook-v2".to_owned(),
            enabled: true,
            created_at_ms: 2_000,
        })
        .unwrap();
    assert!(p2.enabled);
    assert!(!store.get_plugin("audit-hook", "0.1.0").unwrap().enabled);
    assert_eq!(
        store
            .get_enabled_plugin("audit-hook")
            .unwrap()
            .unwrap()
            .version,
        "0.2.0"
    );

    store
        .set_plugin_enabled("audit-hook", "0.2.0", false, 3_000)
        .unwrap();
    assert!(store.get_enabled_plugin("audit-hook").unwrap().is_none());
    assert_eq!(store.list_plugins(Some("audit-hook")).unwrap().len(), 2);
}

#[test]
fn secrets_metadata_refs_never_store_plaintext() {
    let (_dir, mut store) = open_temp_store();
    let reference = SecretRef::parse("secret://OPENAI_API_KEY").unwrap();
    let rec = store
        .upsert_secret_ref(NewSecretRef {
            reference: reference.clone(),
            scope: "global".to_owned(),
            provider: "os_keyring".to_owned(),
            keyring_key: "sheeps.openai.api_key".to_owned(),
            created_at_ms: 1_000,
        })
        .unwrap();
    assert_eq!(rec.reference, reference);
    assert_eq!(
        store.get_secret_ref(&reference).unwrap().keyring_key,
        "sheeps.openai.api_key"
    );
    assert_eq!(store.list_secret_refs(Some("global")).unwrap().len(), 1);

    let bad = store.upsert_secret_ref(NewSecretRef {
        reference: SecretRef::parse("secret://BAD_KEY").unwrap(),
        scope: "global".to_owned(),
        provider: "os_keyring".to_owned(),
        keyring_key: "has space".to_owned(),
        created_at_ms: 1_000,
    });
    assert!(matches!(bad, Err(StoreError::InvalidValue(_))));
}

#[test]
fn chat_artifacts_crud_across_all_kinds() {
    let (_dir, mut store) = open_temp_store();
    let session_id = SessionId::from_ulid(Ulid::new());
    store
        .create_chat_session(NewChatSession {
            id: session_id,
            flock_id: "flock-1".to_owned(),
            bot_id: "sheep-1".to_owned(),
            title: "Artifacts test".to_owned(),
            adapter_id: "herdr".to_owned(),
            created_at: Timestamp::from_millis(1_000),
        })
        .unwrap();

    let kinds = [
        ChatArtifactKind::DiffTurn,
        ChatArtifactKind::DiffWorking,
        ChatArtifactKind::DiffBranch,
        ChatArtifactKind::Log,
        ChatArtifactKind::Checks,
        ChatArtifactKind::Export,
        ChatArtifactKind::Review,
    ];
    for (idx, kind) in kinds.iter().enumerate() {
        let art = store
            .put_chat_artifact(NewChatArtifact {
                id: format!("art_{}", Ulid::new()),
                session_id,
                turn_id: None,
                kind: *kind,
                title: Some(format!("Artifact {idx}")),
                media_type: "text/plain".to_owned(),
                content: format!("content-{idx}"),
                metadata: serde_json::json!({ "idx": idx }),
                created_at: Timestamp::from_millis(2_000 + idx as u64),
            })
            .unwrap();
        assert_eq!(store.get_chat_artifact(&art.id).unwrap().kind, *kind);
        assert!(
            store
                .latest_chat_artifact(session_id, *kind, None)
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(
        store
            .list_chat_artifacts(session_id, None, None, 50)
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn chat_support_manifests_and_event_cursors() {
    let (_dir, mut store) = open_temp_store();
    let manifest = store
        .upsert_adapter_manifest(
            "herdr",
            "1.0.0",
            serde_json::json!({ "protocol": 1, "capabilities": ["resize"] }),
            Timestamp::from_millis(1_000),
        )
        .unwrap();
    assert_eq!(manifest.adapter_version, "1.0.0");
    assert_eq!(
        store
            .latest_adapter_manifest("herdr")
            .unwrap()
            .unwrap()
            .manifest_hash,
        manifest.manifest_hash
    );

    let s1 = SessionId::from_ulid(Ulid::new());
    let s2 = SessionId::from_ulid(Ulid::new());
    for (sid, core) in [(s1, "core-old"), (s2, "core-new")] {
        store
            .create_chat_session(NewChatSession {
                id: sid,
                flock_id: "flock-1".to_owned(),
                bot_id: "sheep-1".to_owned(),
                title: "Cursor test".to_owned(),
                adapter_id: "herdr".to_owned(),
                created_at: Timestamp::from_millis(1_000),
            })
            .unwrap();
        store.set_event_cursor(sid, core, 42).unwrap();
    }
    let invalidated = store
        .invalidate_event_cursors_for_other_core("core-new")
        .unwrap();
    assert_eq!(invalidated, 1);
    let c1 = store.get_event_cursor(s1).unwrap().unwrap();
    assert_eq!(c1.core_id, "core-new");
    assert_eq!(c1.last_core_seq, 0);
    assert_eq!(
        store.get_event_cursor(s2).unwrap().unwrap().last_core_seq,
        42
    );
}

#[test]
fn boot_reconcile_50_synthetic_sessions_freezes_i1_i10_violations_and_stale_core() {
    let (_dir, mut store) = open_temp_store();
    let mut violating_sessions = Vec::new();
    let mut healthy_sessions = Vec::new();
    let mut stale_core_sessions = Vec::new();

    for i in 0..50 {
        let sid = SessionId::from_ulid(Ulid::new());
        store
            .create_chat_session(NewChatSession {
                id: sid,
                flock_id: "flock-boot".to_owned(),
                bot_id: format!("sheep-{i}"),
                title: format!("Session {i}"),
                adapter_id: "herdr".to_owned(),
                created_at: Timestamp::from_millis(1_000 + i as u64),
            })
            .unwrap();
        store.set_event_cursor(sid, "core-current", 10).unwrap();

        if i < 10 {
            // I7 violation: state = 'working' with 0 open turns.
            store
                .connection()
                .execute(
                    "UPDATE chat_sessions SET state = 'working' WHERE id = ?1",
                    [sid.to_string()],
                )
                .unwrap();
            violating_sessions.push(sid);
        } else if i < 20 {
            // I8 violation: stale core_id in event_cursors.
            store.set_event_cursor(sid, "core-previous", 99).unwrap();
            stale_core_sessions.push(sid);
        } else if i < 25 {
            // I10 violation: disconnected across boot.
            store
                .connection()
                .execute(
                    "UPDATE chat_sessions SET connection = 'disconnected' WHERE id = ?1",
                    [sid.to_string()],
                )
                .unwrap();
            violating_sessions.push(sid);
        } else {
            // Healthy ready session.
            healthy_sessions.push(sid);
        }
    }

    let report = store
        .reconcile_chat_boot(Some("core-current"), Timestamp::from_millis(5_000))
        .unwrap();
    assert_eq!(report.cursors_invalidated, 10);
    assert!(report.violations_detected >= 10);
    assert!(report.sessions_frozen_unknown >= 20);

    for sid in violating_sessions.iter().chain(stale_core_sessions.iter()) {
        let rec = store.get_chat_session(*sid).unwrap();
        assert_eq!(rec.state, SessionState::Unknown);
    }
    for sid in stale_core_sessions {
        let cursor = store.get_event_cursor(sid).unwrap().unwrap();
        assert_eq!(cursor.core_id, "core-current");
        assert_eq!(cursor.last_core_seq, 0);
    }
    for sid in healthy_sessions {
        let rec = store.get_chat_session(sid).unwrap();
        assert_eq!(rec.state, SessionState::Ready);
    }
}

#[test]
fn capataz_crud_across_all_tables() {
    let (_dir, mut store) = open_temp_store();
    store
        .create_workspace(WorkspaceRecord {
            id: "ws-1".to_owned(),
            name: "Primary".to_owned(),
            root_path: "/tmp/ws-1".to_owned(),
            phase: CapatazPhase::F1,
            metadata: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        })
        .unwrap();
    store
        .create_workspace(WorkspaceRecord {
            id: "ws-2".to_owned(),
            name: "Secondary".to_owned(),
            root_path: "/tmp/ws-2".to_owned(),
            phase: CapatazPhase::F3,
            metadata: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        })
        .unwrap();
    store
        .update_workspace_phase("ws-1", CapatazPhase::F2, 2_000)
        .unwrap();
    assert_eq!(store.get_workspace("ws-1").unwrap().phase, CapatazPhase::F2);

    store
        .create_pasture(PastureRecord {
            id: "past-1".to_owned(),
            workspace_id: "ws-1".to_owned(),
            name: "backend".to_owned(),
            description: Some("Backend pasture".to_owned()),
            metadata: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .unwrap();
    store
        .create_team(TeamRecord {
            id: "team-1".to_owned(),
            workspace_id: "ws-1".to_owned(),
            pasture_id: Some("past-1".to_owned()),
            name: "core-team".to_owned(),
            lead_sheep_id: Some("sheep-lead".to_owned()),
            metadata: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .unwrap();
    store
        .create_channel(ChannelRecord {
            id: "chan-1".to_owned(),
            workspace_id: "ws-1".to_owned(),
            team_id: Some("team-1".to_owned()),
            name: "general".to_owned(),
            kind: CapatazChannelKind::Group,
            metadata: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .unwrap();
    store
        .create_steward_binding(StewardBindingRecord {
            id: "sb-1".to_owned(),
            workspace_id: "ws-1".to_owned(),
            steward_id: "steward-1".to_owned(),
            kind: StewardBindingKind::Team,
            target_id: "team-1".to_owned(),
            capabilities: serde_json::json!(["plan", "dispatch"]),
            active: true,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            revoked_at_ms: None,
        })
        .unwrap();
    store.revoke_steward_binding("sb-1", 3_000).unwrap();
    assert!(!store.get_steward_binding("sb-1").unwrap().active);

    store
        .create_sheep_share(SheepShareRecord {
            id: "share-1".to_owned(),
            source_workspace_id: "ws-1".to_owned(),
            target_workspace_id: "ws-2".to_owned(),
            sheep_id: "sheep-1".to_owned(),
            granted_by: "human".to_owned(),
            scope: serde_json::json!({ "memory": "read" }),
            approval_class: CapatazApprovalClass::A3,
            state: SheepShareState::Active,
            created_at_ms: 1_000,
            expires_at_ms: None,
            revoked_at_ms: None,
        })
        .unwrap();
    assert_eq!(
        store
            .list_sheep_shares_for_target("ws-2", Some("sheep-1"))
            .unwrap()
            .len(),
        1
    );

    store
        .create_intent_ticket(IntentTicketRecord {
            id: "ticket-1".to_owned(),
            workspace_id: "ws-1".to_owned(),
            requester: "human".to_owned(),
            intent: "Deploy service".to_owned(),
            confirmation_class: CapatazApprovalClass::A2,
            state: IntentTicketState::Open,
            payload: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            expires_at_ms: None,
        })
        .unwrap();
    let plan = store
        .create_frozen_plan(FrozenPlanRecord {
            id: "plan-1".to_owned(),
            ticket_id: "ticket-1".to_owned(),
            workspace_id: "ws-1".to_owned(),
            plan_hash: zero_hash(),
            steps: serde_json::json!([{ "step": 1 }]),
            confirmation_class: CapatazApprovalClass::A2,
            state: FrozenPlanState::Frozen,
            approved_by: None,
            approved_at_ms: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .unwrap();
    let approved = store.approve_frozen_plan(&plan.id, "human", 2_000).unwrap();
    assert_eq!(approved.state, FrozenPlanState::Approved);
}

#[test]
fn browser_state_crud_and_pending_intents() {
    let (_dir, mut store) = open_temp_store();
    let bot_id = BotId::from_ulid(Ulid::new());
    let run_id = RunId::from_ulid(Ulid::new());

    let auth = store
        .upsert_browser_profile_auth(BrowserProfileAuthRecord {
            profile_id: "prof-1".to_owned(),
            workspace_id: "ws-1".to_owned(),
            authenticated: true,
            data_class: BrowserDataClass::Confidential,
            auth_origin: Some("https://app.example.com".to_owned()),
            marked_by: Some("human".to_owned()),
            marked_at_ms: Some(1_000),
            expires_at_ms: None,
            updated_at_ms: 1_000,
        })
        .unwrap();
    assert!(auth.authenticated);
    assert_eq!(store.list_browser_profile_auth("ws-1").unwrap().len(), 1);

    let grant = store
        .create_browser_grant(NewBrowserGrant {
            grant_id: Ulid::new(),
            workspace_id: "ws-1".to_owned(),
            bot_id,
            run_id: Some(run_id),
            tools: vec!["browser.open".to_owned()],
            max_class: BrowserApprovalClass::A2,
            origins: vec!["https://app.example.com".to_owned()],
            profiles: vec!["prof-1".to_owned()],
            provider_clearance: BrowserDataClass::Confidential,
            allow_new_origins: false,
            upload_clearance: BrowserDataClass::Internal,
            upload_destinations: serde_json::json!({}),
            allow_authenticated_sessions: true,
            version: 1,
            issued_by: "human".to_owned(),
            issued_at_ms: 1_000,
            expires_at_ms: Some(10_000),
        })
        .unwrap();
    assert_eq!(
        store
            .list_active_browser_grants("ws-1", bot_id, 2_000)
            .unwrap()
            .len(),
        1
    );
    store.revoke_browser_grant(grant.grant_id, 3_000).unwrap();
    assert_eq!(
        store
            .list_active_browser_grants("ws-1", bot_id, 4_000)
            .unwrap()
            .len(),
        0
    );

    store
        .append_browser_audit(NewBrowserAuditEntry {
            call_id: "call-1".to_owned(),
            occurred_at_ms: 1_000,
            tool: "browser.open".to_owned(),
            approval_class: BrowserApprovalClass::A1,
            decision: BrowserAuditDecision::Pending,
            bot_id,
            run_id,
            workspace_id: "ws-1".to_owned(),
            profile_id: Some("prof-1".to_owned()),
            tab_handle: None,
            origin_digest: Some(zero_hash()),
            page_digest: None,
            op_hash: None,
            action: Some("open".to_owned()),
            error_code: None,
            bytes_out: 0,
        })
        .unwrap();
    assert_eq!(store.pending_browser_audit_intents().unwrap().len(), 1);

    store
        .append_browser_audit(NewBrowserAuditEntry {
            call_id: "call-1".to_owned(),
            occurred_at_ms: 1_100,
            tool: "browser.open".to_owned(),
            approval_class: BrowserApprovalClass::A1,
            decision: BrowserAuditDecision::Allowed,
            bot_id,
            run_id,
            workspace_id: "ws-1".to_owned(),
            profile_id: Some("prof-1".to_owned()),
            tab_handle: None,
            origin_digest: Some(zero_hash()),
            page_digest: None,
            op_hash: None,
            action: Some("open".to_owned()),
            error_code: None,
            bytes_out: 128,
        })
        .unwrap();
    assert_eq!(store.pending_browser_audit_intents().unwrap().len(), 0);
    assert_eq!(
        store.list_browser_audit_for_run(run_id, 10).unwrap().len(),
        2
    );
}

#[test]
fn memory_fts5_purge_queue_curator_and_f3_share() {
    let (_dir, mut store) = open_temp_store();
    let ws1 = WorkspaceId::new("ws-1").unwrap();
    let ws2 = WorkspaceId::new("ws-2").unwrap();
    store
        .create_workspace(WorkspaceRecord {
            id: ws1.as_str().to_owned(),
            name: "WS1".to_owned(),
            root_path: "/tmp/ws1".to_owned(),
            phase: CapatazPhase::F3,
            metadata: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        })
        .unwrap();
    store
        .create_workspace(WorkspaceRecord {
            id: ws2.as_str().to_owned(),
            name: "WS2".to_owned(),
            root_path: "/tmp/ws2".to_owned(),
            phase: CapatazPhase::F3,
            metadata: serde_json::json!({}),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        })
        .unwrap();
    store
        .create_sheep_share(SheepShareRecord {
            id: "share-mem".to_owned(),
            source_workspace_id: ws1.as_str().to_owned(),
            target_workspace_id: ws2.as_str().to_owned(),
            sheep_id: "sheep-1".to_owned(),
            granted_by: "human".to_owned(),
            scope: serde_json::json!({ "memory": "share" }),
            approval_class: CapatazApprovalClass::A3,
            state: SheepShareState::Active,
            created_at_ms: 1_000,
            expires_at_ms: None,
            revoked_at_ms: None,
        })
        .unwrap();

    let human = MemoryWriteContext {
        actor: MemoryActor::Human(HumanId::new("luis").unwrap()),
        run_id: None,
        policy_version: "v1".to_owned(),
    };

    // Create two duplicate memories and one stale memory.
    let m1 = store
        .create_memory(
            NewMemory {
                id: MemoryId::from_ulid(Ulid::new()),
                scope: MemoryScope::Workspace {
                    workspace: ws1.clone(),
                },
                kind: MemoryKind::Fact,
                subject: "Database".to_owned(),
                body: "Postgres is shared on core".to_owned(),
                tags: vec!["infra".to_owned()],
                status: MemoryStatus::Active,
                trust: Trust::Trusted,
                confidence: Confidence::new(90).unwrap(),
                verification: Verification::Unverified,
                origin: MemoryOrigin::Human(HumanId::new("luis").unwrap()),
                run_id: None,
                episode_id: None,
                observed_at: Timestamp::from_millis(1_000),
                stale_after: None,
                expires_at: None,
                supersedes_id: None,
                pinned: false,
                locked: false,
                now: Timestamp::from_millis(1_000),
            },
            human.clone(),
        )
        .unwrap()
        .record;

    let m2_dup = store
        .create_memory(
            NewMemory {
                id: MemoryId::from_ulid(Ulid::new()),
                scope: MemoryScope::Workspace {
                    workspace: ws1.clone(),
                },
                kind: MemoryKind::Fact,
                subject: "Database".to_owned(),
                body: "Postgres temporary note".to_owned(),
                tags: vec!["infra".to_owned()],
                status: MemoryStatus::Active,
                trust: Trust::Trusted,
                confidence: Confidence::new(50).unwrap(),
                verification: Verification::Unverified,
                origin: MemoryOrigin::Human(HumanId::new("luis").unwrap()),
                run_id: None,
                episode_id: None,
                observed_at: Timestamp::from_millis(1_100),
                stale_after: None,
                expires_at: None,
                supersedes_id: None,
                pinned: false,
                locked: false,
                now: Timestamp::from_millis(1_100),
            },
            human.clone(),
        )
        .unwrap()
        .record;
    let m2_dup = store
        .revise_memory(
            m2_dup.id,
            MemoryRevision {
                body: Some("Postgres is shared on core".to_owned()),
                ..MemoryRevision::default()
            },
            human.clone(),
            Some("converge duplicate content"),
            Timestamp::from_millis(1_150),
        )
        .unwrap();

    let m3_stale = store
        .create_memory(
            NewMemory {
                id: MemoryId::from_ulid(Ulid::new()),
                scope: MemoryScope::Workspace {
                    workspace: ws1.clone(),
                },
                kind: MemoryKind::Fact,
                subject: "Ephemeral".to_owned(),
                body: "Old cache note".to_owned(),
                tags: vec![],
                status: MemoryStatus::Active,
                trust: Trust::Trusted,
                confidence: Confidence::new(50).unwrap(),
                verification: Verification::Unverified,
                origin: MemoryOrigin::Human(HumanId::new("luis").unwrap()),
                run_id: None,
                episode_id: None,
                observed_at: Timestamp::from_millis(1_000),
                stale_after: Some(Timestamp::from_millis(1_500)),
                expires_at: None,
                supersedes_id: None,
                pinned: false,
                locked: false,
                now: Timestamp::from_millis(1_000),
            },
            human.clone(),
        )
        .unwrap()
        .record;

    // FTS5 search finds "Postgres".
    let hits = store
        .search_memory(
            MemoryQuery::new(MemoryReadScope::workspace(ws1.clone())).with_text("Postgres"),
        )
        .unwrap();
    assert_eq!(hits.hits.len(), 2);

    // Curator archives stale and dedupes m2_dup.
    let curator = store
        .run_memory_curator(&ws1, "v1", Timestamp::from_millis(2_000))
        .unwrap();
    assert_eq!(curator.archived_stale, 1);
    assert_eq!(curator.deduped, 1);
    assert_eq!(
        store.get_memory(m3_stale.id).unwrap().unwrap().status,
        MemoryStatus::Archived
    );
    assert_eq!(
        store.get_memory(m2_dup.id).unwrap().unwrap().status,
        MemoryStatus::Archived
    );
    assert_eq!(
        store.get_memory(m1.id).unwrap().unwrap().status,
        MemoryStatus::Active
    );

    // F3 cross-workspace share.
    let shared = store
        .share_memory_cross_workspace(
            m1.id,
            &ws2,
            "sheep-1",
            human.clone(),
            Timestamp::from_millis(2_100),
        )
        .unwrap();
    assert_eq!(shared.scope.workspace().as_str(), "ws-2");

    // purge_queue: forget -> cancel -> forget -> execute due purge.
    store
        .enqueue_memory_forget(
            m1.id,
            human.clone(),
            "test forget",
            Timestamp::from_millis(5_000),
            Timestamp::from_millis(2_200),
        )
        .unwrap();
    assert_eq!(
        store.get_memory(m1.id).unwrap().unwrap().status,
        MemoryStatus::Tombstoned
    );
    assert_eq!(store.list_purge_queue(false).unwrap().len(), 1);

    let cancelled = store
        .cancel_memory_forget(
            m1.id,
            human.clone(),
            "keep it",
            Timestamp::from_millis(2_300),
        )
        .unwrap();
    assert_eq!(cancelled.status, MemoryStatus::Archived);
    assert_eq!(store.list_purge_queue(false).unwrap().len(), 0);

    // Re-enqueue and execute due purge.
    store
        .enqueue_memory_forget(
            m1.id,
            human.clone(),
            "really forget",
            Timestamp::from_millis(3_000),
            Timestamp::from_millis(2_400),
        )
        .unwrap();
    let purged = store
        .execute_due_purges(human, Timestamp::from_millis(3_500))
        .unwrap();
    assert_eq!(purged, vec![m1.id]);
    assert_eq!(
        store.get_memory(m1.id).unwrap().unwrap().status,
        MemoryStatus::Purged
    );
}

#[test]
fn schedules_missed_policy_aligned_with_core() {
    let (_dir, mut store) = open_temp_store();
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .create_bot(NewBot {
            bot_id,
            name: "sched-bot".to_owned(),
            role: None,
            provider: None,
            workspace: None,
            policy_version: None,
            created_at_ms: 1_000,
        })
        .unwrap();

    for (idx, core_policy) in [
        sheeps_core::model::schedule::MissedPolicy::Skip,
        sheeps_core::model::schedule::MissedPolicy::FireOnce,
        sheeps_core::model::schedule::MissedPolicy::Backfill,
    ]
    .into_iter()
    .enumerate()
    {
        let store_policy: MissedPolicy = core_policy.into();
        let rec = store
            .create_schedule(NewSchedule {
                schedule_id: Ulid::new(),
                bot_id,
                name: format!("sched-{idx}"),
                cron: "* * * * *".to_owned(),
                timezone: "UTC".to_owned(),
                payload: serde_json::json!({}),
                state: ScheduleState::Enabled,
                next_fire_at_ms: Some(2_000),
                missed_policy: store_policy,
                created_at_ms: 1_000,
            })
            .unwrap();
        let back: sheeps_core::model::schedule::MissedPolicy = rec.missed_policy.into();
        assert_eq!(back, core_policy);
    }
    assert_eq!(store.list_schedules(Some(bot_id), 10).unwrap().len(), 3);
}
