//! Artifact staging, sealing, and upload binding.

use super::*;

#[test]
fn upload_without_a_stored_artifact_is_refused() {
    let mut fixture = fixture();
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Upload(UploadRequest {
                handle: fixture.handle.clone(),
                reference: "input".into(),
                artifact_id: "missing".into(),
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::ArtifactDenied("missing"))
    );
}

#[test]
fn upload_is_bound_to_the_sealed_bytes() {
    let mut fixture = fixture();
    commit_artifact(&fixture, "doc", b"original", DataClass::Public);
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, upload_request(&fixture, "doc"))
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    // The human sees the hash and size, not just an artifact id.
    assert!(
        approval
            .summary
            .details
            .iter()
            .any(|(label, _)| label == "sha256")
    );
    assert!(
        approval
            .summary
            .details
            .iter()
            .any(|(label, _)| label == "size_bytes")
    );
    let proof = approve(&mut fixture, &approval, false);
    // Swap the stored bytes after the human approved: the retry must fail.
    let stored = stored_content(&fixture, "doc");
    fs::remove_file(&stored).unwrap();
    fs::write(&stored, b"tampered").unwrap();
    // The persisted hash no longer matches the bytes, so the seal refuses the
    // upload even though the approval itself is still valid.
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            with_proof(upload_request(&fixture, "doc"), proof)
        ),
        Err(BrowserError::ArtifactDenied("hash"))
    );
}

#[test]
fn upload_delivers_the_sealed_copy_after_approval() {
    let mut fixture = fixture();
    commit_artifact(&fixture, "doc", b"original", DataClass::Public);
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, upload_request(&fixture, "doc"))
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, false);
    let outcome = fixture
        .gateway
        .invoke(
            &fixture.principal,
            with_proof(upload_request(&fixture, "doc"), proof),
        )
        .unwrap();
    assert!(matches!(outcome, ToolOutcome::Action(_)));
    let paths = fixture.browse.upload_paths();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].starts_with(fixture.root.join("sealed")));
}

#[test]
fn an_upload_destination_must_be_declared_for_the_origin_and_class() {
    let mut fixture = fixture();
    fixture.principal.grant.upload_destinations.clear();
    commit_artifact(&fixture, "doc", b"original", DataClass::Public);
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, upload_request(&fixture, "doc"))
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, false);
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            with_proof(upload_request(&fixture, "doc"), proof)
        ),
        Err(BrowserError::DataClearance)
    );
    assert!(fixture.browse.upload_paths().is_empty());
}

#[test]
fn an_artifact_above_the_upload_clearance_never_reaches_the_page() {
    let mut fixture = fixture();
    commit_artifact(&fixture, "secret", b"x", DataClass::Confidential);
    assert_eq!(
        fixture
            .gateway
            .invoke(&fixture.principal, upload_request(&fixture, "secret")),
        Err(BrowserError::DataClearance)
    );
}

#[test]
fn a_screenshot_at_another_path_is_refused() {
    let mut fixture = fixture();
    // A compromised adapter reports a path the gateway never chose.
    fixture
        .browse
        .set_screenshot_path(Some(fixture.root.join("elsewhere.png")));
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Screenshot(ScreenshotRequest {
                handle: fixture.handle.clone(),
                artifact_id: "shot-x".into(),
                format: ScreenshotFormat::Png,
                full_page: false,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::ArtifactDenied("path"))
    );
}

#[test]
fn a_rejected_screenshot_discards_only_its_staging_file() {
    let mut fixture = fixture();
    commit_artifact(&fixture, "keep", b"keep", DataClass::Public);
    fixture
        .browse
        .set_screenshot_path(Some(fixture.root.join("elsewhere.png")));
    assert_eq!(
        fixture.gateway.invoke(
            &fixture.principal,
            BrowserRequest::Screenshot(ScreenshotRequest {
                handle: fixture.handle.clone(),
                artifact_id: "shot-x".into(),
                format: ScreenshotFormat::Png,
                full_page: false,
                meta: RequestMeta::new(),
            })
        ),
        Err(BrowserError::ArtifactDenied("path"))
    );
    // The earlier artifact of the same run survives; only this staging file
    // is removed.
    assert!(stored_content(&fixture, "keep").exists());
    let staging = fixture
        .root
        .join("staging")
        .join(fixture.principal.run_id.to_string())
        .join("shot-x.png");
    assert!(!staging.exists());
}

#[test]
fn a_recording_carries_before_and_after_digests() {
    let mut fixture = fixture();
    let handle = fixture.handle.clone();
    let request = || {
        BrowserRequest::Record(RecordRequest {
            handle: handle.clone(),
            artifact_id: "rec".into(),
            duration_ms: 10,
            meta: RequestMeta::new(),
        })
    };
    let gate = fixture
        .gateway
        .invoke(&fixture.principal, request())
        .unwrap();
    let ToolOutcome::NeedsApproval(approval) = gate else {
        panic!("expected approval");
    };
    let proof = approve(&mut fixture, &approval, false);
    let outcome = fixture
        .gateway
        .invoke(&fixture.principal, with_proof(request(), proof))
        .unwrap();
    let ToolOutcome::Recording(receipt) = outcome else {
        panic!("expected recording");
    };
    assert!(receipt.page_digest_before.is_some());
    assert_eq!(receipt.page_digest, receipt.page_digest_before);
    // A recording can contain an authenticated session and is always stored
    // as the most restricted class.
    assert_eq!(receipt.classification, DataClass::Restricted);
}
