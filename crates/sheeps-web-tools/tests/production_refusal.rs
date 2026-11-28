//! Production composition refusal.
//!
//! Integration tests link the library without `cfg(test)`, so the production
//! guard in `WebToolsComposition::new` is the one that runs here. Unit tests
//! cannot exercise it, because they compile the library with `cfg(test)` on.
//!
//! The egress proof is bound to the builder's grant and principal on purpose.
//! Without that binding, the digest comparison in `WebToolsComposition::new`
//! would also fail with `EgressCellUnverified`, and this test would pass even
//! if the production guard were removed. With the binding, the only source of
//! that error is the guard at the top of `new`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_store::Store;
use sheeps_store::accounting::StoreAccounting;
use sheeps_web_tools::authorization::{Principal, SearchRegion, WebGrant};
use sheeps_web_tools::egress::OriginAllowlist;
use sheeps_web_tools::error::{ToolError, ToolResult};
use sheeps_web_tools::ports::{EgressProof, NotificationSink};
use sheeps_web_tools::search::SqliteSearchCacheStore;
use sheeps_web_tools::{
    CompositionBuilder, DurableAudit, LocalArtifactStore, SystemClock, SystemResolver,
    WebToolsComposition, WebToolsSecrets, execution_binding_digest,
};
use ulid::Ulid;

#[derive(Default)]
struct Notifier;

#[async_trait]
impl NotificationSink for Notifier {
    async fn notify(&self, _key: &str, _message: &str) -> ToolResult<()> {
        Ok(())
    }
}

fn secrets() -> WebToolsSecrets {
    WebToolsSecrets::load(
        |name| match name {
            "FIRECRAWL_CLOUD" => Some("off".to_owned()),
            _ => Some("test-secret".to_owned()),
        },
        None,
        None,
    )
    .unwrap()
}

#[test]
fn complete_production_builder_is_refused_without_egress_proof() {
    let directory = tempfile::tempdir().unwrap();
    let grant = WebGrant::empty().allow_origin("https://example.com");
    let principal = Principal::new(
        BotId::from_ulid(Ulid::from(1_u128)),
        RunId::from_ulid(Ulid::from(2_u128)),
        "workspace",
    )
    .unwrap()
    .with_web_grant(grant.clone());
    let store = Store::open(directory.path().join("herd.sqlite3")).unwrap();
    let accounting = StoreAccounting::new(Arc::new(Mutex::new(store))).unwrap();
    let cell = ContentHash::compute_bytes(b"production-refusal-cell");
    // Bound exactly as `new` expects, so only the production guard can refuse.
    let allowlist = OriginAllowlist::from_grant(&grant).unwrap();
    let proof = EgressProof::new("web-cell", "http://127.0.0.1:3128", cell)
        .unwrap()
        .with_binding(allowlist.digest(), execution_binding_digest(&principal));
    let builder = CompositionBuilder::new()
        .clock(Arc::new(SystemClock))
        .secrets(secrets())
        .ledger(DurableAudit::open(directory.path().join("audit.sqlite3")).unwrap())
        .cache(SqliteSearchCacheStore::open(directory.path().join("cache.sqlite3")).unwrap())
        .artifacts(Arc::new(LocalArtifactStore::new(
            directory.path().join("artifacts"),
        )))
        .resolver(Arc::new(SystemResolver))
        .notifier(Arc::new(Notifier))
        .egress_proof(proof)
        .grant(grant)
        .principal(principal)
        .cell_digest(cell)
        .exa_region(SearchRegion::Us)
        .firecrawl_endpoint("http://127.0.0.1:3002")
        .accounting(Arc::new(accounting));
    assert_eq!(
        WebToolsComposition::new(builder).unwrap_err(),
        ToolError::EgressCellUnverified
    );
}
