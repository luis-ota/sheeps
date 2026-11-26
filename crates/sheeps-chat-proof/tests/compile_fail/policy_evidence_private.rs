use sheeps_chat_proof::PolicyEvidence;

fn main() {
    let _forged = PolicyEvidence {
        fingerprint: "policy-hash".to_owned(),
        nonce: "display-nonce".to_owned(),
    };
}
