mod common;

use std::fs;

use common::database_path;
use sheeps_core::ids::{MemoryId, RunId};
use sheeps_core::memory::{
    Confidence, CreateMemoryOutcome, EpisodeFilter, EpisodeId, EpisodeOutcome, EpisodeSeal,
    MemoryAction, MemoryActor, MemoryKind, MemoryOrigin, MemoryQuery, MemoryReadScope,
    MemoryRevision, MemoryScope, MemoryStatus, MemoryWriteContext, NewEpisode, NewMemory, Trust,
    Verification,
};
use sheeps_core::model::HumanId;
use sheeps_core::time::Timestamp;
use sheeps_store::{ReaderStore, Store, StoreError};
use ulid::Ulid;

fn open(directory: &tempfile::TempDir) -> Store {
    Store::open(database_path(directory)).expect("open store")
}

fn workspace() -> sheeps_core::memory::WorkspaceId {
    sheeps_core::memory::WorkspaceId::new("ws-1").unwrap()
}

fn human() -> MemoryActor {
    MemoryActor::Human(HumanId::new("user-1").unwrap())
}

fn sheep() -> MemoryActor {
    MemoryActor::Sheep(sheeps_core::memory::SheepId::new("sheep-1").unwrap())
}

fn context() -> MemoryWriteContext {
    MemoryWriteContext::new(human(), "v1", None).unwrap()
}

fn workspace_scope() -> MemoryScope {
    MemoryScope::Workspace {
        workspace: workspace(),
    }
}

fn new_memory(subject: &str, body: &str, status: MemoryStatus) -> NewMemory {
    NewMemory {
        id: MemoryId::from_ulid(Ulid::new()),
        scope: workspace_scope(),
        kind: MemoryKind::Fact,
        subject: subject.to_owned(),
        body: body.to_owned(),
        tags: vec!["ops".to_owned()],
        status,
        trust: Trust::Trusted,
        confidence: Confidence::new(70).unwrap(),
        verification: Verification::Unverified,
        origin: MemoryOrigin::Human(HumanId::new("user-1").unwrap()),
        run_id: None,
        episode_id: None,
        observed_at: Timestamp::from_millis(100),
        stale_after: None,
        expires_at: None,
        supersedes_id: None,
        pinned: false,
        locked: false,
        now: Timestamp::from_millis(100),
    }
}

fn create(
    store: &mut Store,
    subject: &str,
    body: &str,
    status: MemoryStatus,
) -> CreateMemoryOutcome {
    store
        .create_memory(new_memory(subject, body, status), context())
        .expect("create memory")
}

fn search_text(store: &Store, scope: MemoryReadScope, text: &str) -> Vec<MemoryId> {
    store
        .search_memory(MemoryQuery::new(scope).with_text(text))
        .expect("search memory")
        .hits
        .into_iter()
        .map(|hit| hit.record.id)
        .collect()
}

#[test]
fn create_search_revise_and_events_are_transactional() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let created = create(
        &mut store,
        "Deploy target",
        "Deploy runs on the edge.",
        MemoryStatus::Active,
    );
    assert!(created.created);
    assert_eq!(created.record.version, 1);

    let hits = search_text(&store, MemoryReadScope::workspace(workspace()), "edge");
    assert_eq!(hits, vec![created.record.id]);

    let revised = store
        .revise_memory(
            created.record.id,
            MemoryRevision {
                body: Some("Deploy runs on the core.".to_owned()),
                ..MemoryRevision::default()
            },
            context(),
            Some("move the deploy target"),
            Timestamp::from_millis(200),
        )
        .expect("revise memory");
    assert_eq!(revised.version, 2);
    assert!(search_text(&store, MemoryReadScope::workspace(workspace()), "edge").is_empty());
    assert_eq!(
        search_text(&store, MemoryReadScope::workspace(workspace()), "core"),
        vec![created.record.id]
    );

    let events = store.memory_events(created.record.id).expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].action, MemoryAction::Created);
    assert_eq!(events[1].action, MemoryAction::Revised);
    assert_eq!(events[1].before_hash, Some(created.record.content_hash));
    assert_eq!(events[1].after_hash, Some(revised.content_hash));
}

#[test]
fn duplicate_content_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let first = create(
        &mut store,
        "Deploy target",
        "Deploy runs on the edge.",
        MemoryStatus::Active,
    );
    let mut duplicate = new_memory(
        "Deploy target",
        "Deploy runs on the edge.",
        MemoryStatus::Active,
    );
    duplicate.id = MemoryId::from_ulid(Ulid::new());
    let second = store
        .create_memory(duplicate, context())
        .expect("dedupe create");
    assert!(!second.created);
    assert_eq!(second.record.id, first.record.id);
    assert_eq!(
        store.memory_events(first.record.id).expect("events").len(),
        1
    );
}

#[test]
fn scope_and_status_filters_apply_before_ranking() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let channel = sheeps_core::memory::ChannelId::new("chan-1").unwrap();
    let sheep = sheeps_core::memory::SheepId::new("sheep-1").unwrap();
    let other_workspace = sheeps_core::memory::WorkspaceId::new("ws-2").unwrap();

    create(
        &mut store,
        "Workspace convention",
        "Shared workspace convention.",
        MemoryStatus::Active,
    );
    let mut channel_memory = new_memory(
        "Channel decision",
        "Channel incident decision.",
        MemoryStatus::Active,
    );
    channel_memory.scope = MemoryScope::Channel {
        workspace: workspace(),
        channel: channel.clone(),
    };
    store.create_memory(channel_memory, context()).unwrap();
    let mut sheep_memory = new_memory(
        "Sheep tooling lesson",
        "Sheep tooling lesson.",
        MemoryStatus::Active,
    );
    sheep_memory.scope = MemoryScope::Sheep {
        workspace: workspace(),
        sheep: sheep.clone(),
    };
    store.create_memory(sheep_memory, context()).unwrap();
    let mut foreign = new_memory(
        "Other workspace secret",
        "Other workspace secret.",
        MemoryStatus::Active,
    );
    foreign.scope = MemoryScope::Workspace {
        workspace: other_workspace.clone(),
    };
    store.create_memory(foreign, context()).unwrap();

    let workspace_only = store
        .search_memory(MemoryQuery::new(MemoryReadScope::workspace(workspace())))
        .unwrap();
    assert_eq!(workspace_only.hits.len(), 1);
    assert_eq!(
        workspace_only.hits[0].record.subject,
        "Workspace convention"
    );

    let run_scope = MemoryReadScope::for_run(workspace(), vec![channel.clone()], sheep.clone());
    let run_results = store
        .search_memory(MemoryQuery::new(run_scope.clone()))
        .unwrap();
    assert_eq!(run_results.hits.len(), 3);

    let foreign_results = store
        .search_memory(MemoryQuery::new(MemoryReadScope::workspace(
            other_workspace,
        )))
        .unwrap();
    assert_eq!(foreign_results.hits.len(), 1);

    let candidate = create(
        &mut store,
        "Candidate proposal",
        "Candidate proposal body.",
        MemoryStatus::Candidate,
    );
    assert!(
        search_text(&store, run_scope.clone(), "candidate").is_empty(),
        "candidates are not in the default run context"
    );
    let candidate_results = store
        .search_memory(
            MemoryQuery::new(run_scope.clone())
                .with_text("candidate")
                .with_status(MemoryStatus::Candidate),
        )
        .unwrap();
    assert_eq!(candidate_results.hits.len(), 1);
    assert_eq!(candidate_results.hits[0].record.id, candidate.record.id);

    let archived = create(
        &mut store,
        "Archive me",
        "Archived fact.",
        MemoryStatus::Active,
    );
    store
        .set_memory_status(
            archived.record.id,
            MemoryStatus::Archived,
            context(),
            Some("review complete"),
            Timestamp::from_millis(300),
        )
        .unwrap();
    assert!(search_text(&store, run_scope.clone(), "archived").is_empty());
    let archived_results = store
        .search_memory(
            MemoryQuery::new(run_scope.clone())
                .with_text("archived")
                .with_status(MemoryStatus::Archived),
        )
        .unwrap();
    assert_eq!(archived_results.hits.len(), 1);

    let tombstoned = create(
        &mut store,
        "Tombstone me",
        "Quarantined fact.",
        MemoryStatus::Active,
    );
    store
        .forget_memory(
            tombstoned.record.id,
            context(),
            Some("owner request"),
            Timestamp::from_millis(400),
        )
        .unwrap();
    assert!(search_text(&store, run_scope.clone(), "quarantined").is_empty());
    let invalid = MemoryQuery::new(run_scope)
        .with_text("quarantined")
        .with_status(MemoryStatus::Tombstoned)
        .validate();
    assert!(invalid.is_err());
}

#[test]
fn supersedes_marks_the_previous_record_stale() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let old = create(
        &mut store,
        "Deploy target",
        "Deploy runs on the edge.",
        MemoryStatus::Active,
    );
    let mut replacement = new_memory(
        "Deploy target",
        "Deploy runs on the core.",
        MemoryStatus::Active,
    );
    replacement.supersedes_id = Some(old.record.id);
    let new = store
        .create_memory(replacement, context())
        .expect("supersede");
    assert!(new.created);
    assert_eq!(new.record.supersedes_id, Some(old.record.id));

    let previous = store
        .get_memory(old.record.id)
        .expect("load previous")
        .expect("previous exists");
    assert_eq!(previous.status, MemoryStatus::Stale);
    let actions: Vec<_> = store
        .memory_events(old.record.id)
        .expect("events")
        .into_iter()
        .map(|event| event.action)
        .collect();
    assert_eq!(
        actions,
        vec![MemoryAction::Created, MemoryAction::Superseded]
    );

    let hits = store
        .search_memory(
            MemoryQuery::new(MemoryReadScope::workspace(workspace())).with_text("deploy"),
        )
        .unwrap();
    assert_eq!(hits.hits.len(), 2, "stale records stay searchable");
}

#[test]
fn verification_requires_a_human_and_rejected_is_not_default() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let record = create(
        &mut store,
        "Verified fact",
        "A fact that needs review.",
        MemoryStatus::Active,
    );

    let error = store
        .verify_memory(
            record.record.id,
            Verification::Verified,
            MemoryWriteContext::new(sheep(), "v1", None).unwrap(),
            Timestamp::from_millis(200),
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidValue(_)));

    let verified = store
        .verify_memory(
            record.record.id,
            Verification::Verified,
            context(),
            Timestamp::from_millis(200),
        )
        .unwrap();
    assert_eq!(verified.verification, Verification::Verified);
    assert!(verified.last_verified_at.is_some());

    store
        .verify_memory(
            record.record.id,
            Verification::Rejected,
            context(),
            Timestamp::from_millis(300),
        )
        .unwrap();
    assert!(search_text(&store, MemoryReadScope::workspace(workspace()), "review").is_empty());
    let rejected = store
        .search_memory(
            MemoryQuery::new(MemoryReadScope::workspace(workspace()))
                .with_text("review")
                .with_verification(Verification::Rejected),
        )
        .unwrap();
    assert_eq!(rejected.hits.len(), 1);
}

fn new_episode(run_id: RunId) -> NewEpisode {
    NewEpisode {
        id: EpisodeId::from_ulid(Ulid::new()),
        run_id,
        attempt: 1,
        workspace: workspace(),
        channel: Some(sheeps_core::memory::ChannelId::new("chan-1").unwrap()),
        sheep: sheeps_core::memory::SheepId::new("sheep-1").unwrap(),
        goal: "ship the memory module".to_owned(),
        plan_hash: None,
        outcome: EpisodeOutcome::Succeeded,
        policy_version: "v1".to_owned(),
        model: Some("test-model".to_owned()),
        provider: Some("test".to_owned()),
        cost: serde_json::json!({"tokens": 42}),
        transcript_ref: Some("transcripts/run".to_owned()),
        transcript_hash: None,
        artifacts: serde_json::json!([]),
        checks: serde_json::json!([{"name": "tests", "ok": true}]),
        failures: Vec::new(),
        lessons: Vec::new(),
        open_threads: Vec::new(),
        started_at: Timestamp::from_millis(100),
        ended_at: Timestamp::from_millis(200),
        retention_class: "episode-1y".to_owned(),
    }
}

#[test]
fn episodes_are_unique_per_run_and_sealing_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let run_id = RunId::from_ulid(Ulid::new());
    let first = store.create_episode(new_episode(run_id)).unwrap();
    assert!(first.created);
    let second = store.create_episode(new_episode(run_id)).unwrap();
    assert!(!second.created);
    assert_eq!(second.episode.id, first.episode.id);

    assert_eq!(
        store
            .episode_for_run(run_id)
            .unwrap()
            .expect("episode by run")
            .id,
        first.episode.id
    );
    let sealed = store
        .seal_episode(
            first.episode.id,
            EpisodeSeal {
                lessons: vec!["run the store tests first".to_owned()],
                open_threads: vec!["publish projections".to_owned()],
                ..EpisodeSeal::default()
            },
            Timestamp::from_millis(300),
        )
        .unwrap();
    assert!(sealed.is_sealed());
    assert_eq!(sealed.lessons, vec!["run the store tests first"]);

    let again = store
        .seal_episode(
            first.episode.id,
            EpisodeSeal {
                lessons: vec!["different".to_owned()],
                ..EpisodeSeal::default()
            },
            Timestamp::from_millis(400),
        )
        .unwrap();
    assert_eq!(again.lessons, sealed.lessons);

    let listed = store
        .list_episodes(EpisodeFilter::new(workspace()))
        .unwrap();
    assert_eq!(listed.len(), 1);
}

#[test]
fn projection_is_generated_atomically_and_detects_drift() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let root = directory.path().join("memory");

    create(
        &mut store,
        "Projection active",
        "The active body.",
        MemoryStatus::Active,
    );
    create(
        &mut store,
        "Projection candidate",
        "The candidate body.",
        MemoryStatus::Candidate,
    );
    let tombstoned = create(
        &mut store,
        "Projection tombstone",
        "The forgotten body.",
        MemoryStatus::Active,
    );
    store
        .forget_memory(
            tombstoned.record.id,
            context(),
            Some("owner request"),
            Timestamp::from_millis(400),
        )
        .unwrap();

    let report = store
        .render_memory_projection(&root, &workspace_scope(), 2_000)
        .expect("render projection");
    assert_eq!(report.record_count, 2);
    assert!(report.active_tokens > 0);
    assert!(report.backup_path.is_none());
    let path = root.join("workspaces").join("ws-1").join("workspace.md");
    assert_eq!(report.path, path);
    let rendered = fs::read_to_string(&path).unwrap();
    assert!(rendered.contains("source: state.sqlite3"));
    assert!(rendered.contains("scope: workspace"));
    assert!(rendered.contains("The active body."));
    assert!(rendered.contains("Candidates for review"));
    assert!(rendered.contains("The candidate body."));
    assert!(!rendered.contains("The forgotten body."));

    let stable = store
        .render_memory_projection(&root, &workspace_scope(), 2_000)
        .expect("second render");
    assert!(stable.backup_path.is_none());

    fs::write(
        &path,
        format!("{rendered}\nmanual edit outside the store\n"),
    )
    .unwrap();
    let drifted = store
        .render_memory_projection(&root, &workspace_scope(), 2_000)
        .expect("render over manual edit");
    assert!(drifted.backup_path.is_some());
    let backup = drifted.backup_path.unwrap();
    assert!(fs::read_to_string(&backup).unwrap().contains("manual edit"));
    assert!(
        !fs::read_to_string(&path)
            .unwrap()
            .contains("manual edit outside the store")
    );
}

#[test]
fn failed_create_rolls_back_without_index_leaks() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mut request = new_memory(
        "Rollback candidate",
        "This rollback candidate must disappear.",
        MemoryStatus::Active,
    );
    request.supersedes_id = Some(MemoryId::from_ulid(Ulid::new()));
    let error = store.create_memory(request, context()).unwrap_err();
    assert!(matches!(error, StoreError::NotFound("memory")));
    assert!(search_text(&store, MemoryReadScope::workspace(workspace()), "rollback").is_empty());
}

#[test]
fn fts_removes_diacritics_from_terms() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    create(
        &mut store,
        "Naïve ação in the pasture",
        "Quick naïve action in the pasture.",
        MemoryStatus::Active,
    );
    assert_eq!(
        search_text(&store, MemoryReadScope::workspace(workspace()), "naive").len(),
        1
    );
    assert_eq!(
        search_text(&store, MemoryReadScope::workspace(workspace()), "acao").len(),
        1
    );
    assert_eq!(
        search_text(&store, MemoryReadScope::workspace(workspace()), "pasture").len(),
        1
    );
}

#[test]
fn secrets_are_rejected_before_the_transaction() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let request = new_memory(
        "Leaked credential",
        "api_key=super-secret",
        MemoryStatus::Active,
    );
    let error = store.create_memory(request, context()).unwrap_err();
    assert!(matches!(error, StoreError::InvalidValue(_)));
    assert!(
        search_text(
            &store,
            MemoryReadScope::workspace(workspace()),
            "credential"
        )
        .is_empty()
    );
}

#[test]
fn reader_exposes_memory_and_episodes_after_writer_drops() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let record_id;
    let run_id = RunId::from_ulid(Ulid::new());
    {
        let mut store = Store::open(&path).unwrap();
        record_id = create(
            &mut store,
            "Reader fact",
            "Readable through a short reader.",
            MemoryStatus::Active,
        )
        .record
        .id;
        store.create_episode(new_episode(run_id)).unwrap();
    }

    let reader = ReaderStore::open(&path).unwrap();
    assert_eq!(
        reader.get_memory(record_id).unwrap().expect("record").id,
        record_id
    );
    let page = reader
        .search_memory(
            MemoryQuery::new(MemoryReadScope::workspace(workspace())).with_text("short reader"),
        )
        .unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(
        reader
            .episode_for_run(run_id)
            .unwrap()
            .expect("episode")
            .run_id,
        run_id
    );
}

#[test]
fn forget_then_purge_removes_body_and_keeps_audit() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let created = create(
        &mut store,
        "Retired host",
        "The old host accepted root logins.",
        MemoryStatus::Active,
    );
    let id = created.record.id;

    let forgotten = store
        .forget_memory(
            id,
            context(),
            Some("retention"),
            Timestamp::from_millis(200),
        )
        .expect("forget memory");
    assert_eq!(forgotten.status, MemoryStatus::Tombstoned);
    assert!(
        search_text(&store, MemoryReadScope::workspace(workspace()), "root").is_empty(),
        "tombstoned memory must leave the default search"
    );

    let purged = store
        .purge_memory(
            id,
            context(),
            Some("approved purge"),
            Timestamp::from_millis(300),
        )
        .expect("purge memory");
    assert_eq!(purged.status, MemoryStatus::Purged);
    assert!(purged.subject.is_empty());
    assert!(purged.body.is_empty());

    let stored = store.get_memory(id).expect("load").expect("record kept");
    assert_eq!(stored.status, MemoryStatus::Purged);
    assert!(stored.body.is_empty());

    let events = store.memory_events(id).expect("events");
    assert_eq!(
        events.last().map(|event| event.action),
        Some(MemoryAction::Purged)
    );
    assert_eq!(events.len(), 3);
}
