use sheeps_chat_proof::{ActionCommand, ActionKind, ChatApprovalId, CommandEvidence};

fn main() {
    let approval = ChatApprovalId::from_ulid(ulid::Ulid::new());
    let command = ActionCommand::new(
        ActionKind::Exec,
        vec!["/usr/bin/cat".into()],
        "/repo",
        Vec::new(),
    )
    .unwrap();

    let _ = CommandEvidence::shown(approval, command.clone());
    let _ = CommandEvidence::shown_by_view(approval, command.clone());
    let _ = CommandEvidence::for_test(approval, command.clone());
    let _ = CommandEvidence::from_capability(approval, command);
}
