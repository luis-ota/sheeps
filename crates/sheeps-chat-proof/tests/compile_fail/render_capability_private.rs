use sheeps_chat_proof::{ActionCommand, ActionKind, ChatApprovalId, RenderCapability};

fn main() {
    let approval_id = ChatApprovalId::from_ulid(ulid::Ulid::new());
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["/usr/bin/cat".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();

    // Forging a render token from outside the crate must not compile: the
    // fields are crate-private and the type has no public constructor.
    let _ = RenderCapability {
        approval_id,
        command,
        nonce: "forged".into(),
    };
}
