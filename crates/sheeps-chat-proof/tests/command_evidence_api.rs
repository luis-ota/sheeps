#[test]
fn command_evidence_has_no_public_constructor_with_all_features() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/command_evidence_private.rs");
}

#[test]
fn render_capability_has_no_public_constructor() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/render_capability_private.rs");
}

#[test]
fn policy_evidence_has_no_public_constructor() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/policy_evidence_private.rs");
}
