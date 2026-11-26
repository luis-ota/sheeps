//! An engine binding may reference only the managed credential of its own account.

use super::*;

fn new_account(account_id: &str, credential_ref: &str) -> NewAccount {
    NewAccount {
        account_id: account_id.to_owned(),
        engine: ENGINE_CODEX.to_owned(),
        provider: PROVIDER_OPENAI.to_owned(),
        label: format!("label-{account_id}"),
        priority: 0,
        workspace_scopes: vec!["/workspace".to_owned()],
        quota_scopes: vec![format!("account:{account_id}")],
        credential_ref: credential_ref.to_owned(),
        engine_home: format!("/nonexistent/sheeps-test/{account_id}"),
        endpoint_scope: sheeps_core::accounts::DEFAULT_ENDPOINT_SCOPE.to_owned(),
        created_at_ms: 1_000,
    }
}

#[test]
fn literal_token_or_foreign_reference_is_rejected() {
    let fixture = Fixture::new("ref-rejected");
    let mut store = fixture.open();
    for rejected in [
        "sk-literal-token-value",
        "codex-managed://a",
        "file:///home/user/.codex/auth.json",
        "codex-managed://",
        "codex-managed://b/../a",
    ] {
        assert!(
            matches!(
                store.create_account(new_account("b", rejected)),
                Err(StoreError::InvalidValue(_))
            ),
            "credential_ref {rejected:?} must be rejected"
        );
    }
    assert!(
        store.account("b").is_err(),
        "a rejected enrollment must not persist an account"
    );
}

#[test]
fn managed_reference_for_the_same_account_is_accepted() {
    let fixture = Fixture::new("ref-accepted");
    let mut store = fixture.open();
    store
        .create_account(new_account("b", "codex-managed://b"))
        .unwrap();
    assert_eq!(
        store
            .account("b")
            .unwrap()
            .binding
            .as_ref()
            .unwrap()
            .credential_ref,
        "codex-managed://b"
    );
}
