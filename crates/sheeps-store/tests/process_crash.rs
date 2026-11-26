mod common;

use std::process::{Child, Command, Stdio};

use common::*;
use sheeps_core::ids::RunId;
use sheeps_store::model::ClaimOutbox;
use sheeps_store::{ReaderStore, Store};
use ulid::Ulid;

const CHILD_ENV: &str = "SHEEPS_STORE_CRASH_CHILD";
const READY_ENV: &str = "SHEEPS_STORE_CRASH_READY";

#[test]
fn crash_child_holds_lock_and_commits() {
    let (Some(path), Some(ready_path)) = (std::env::var_os(CHILD_ENV), std::env::var_os(READY_ENV))
    else {
        return;
    };
    let path = std::path::PathBuf::from(path);
    let mut store = Store::open(&path).unwrap();
    let bot_id = create_bot(&mut store, 0);
    let draft = outbox(RunId::from_ulid(Ulid::new()), "crash-effect", 0);
    let outbox_id = draft.outbox_id;
    let mut command = run_command(bot_id, 0, None, Some(draft));
    let run_id = command.run.run_id;
    command.outbox.as_mut().unwrap().aggregate_id = run_id.to_string();
    command.event.run_id = Some(run_id);
    store.create_run(command).unwrap();
    let claimed = store
        .claim_outbox(ClaimOutbox {
            consumer: "herdr".to_owned(),
            owner: "crashed-worker".to_owned(),
            now_ms: 0,
            lease_until_ms: 1,
        })
        .unwrap()
        .unwrap();
    assert_eq!(claimed.outbox_id, outbox_id);
    std::fs::write(ready_path, format!("READY {run_id} {bot_id} {outbox_id}")).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(120));
}

#[test]
fn kill_libera_lock_preserva_commit_e_recupera_claim_expirado() {
    let directory = tempfile::tempdir().unwrap();
    let path = database_path(&directory);
    let ready_path = directory.path().join("ready");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_child_holds_lock_and_commits",
            "--nocapture",
        ])
        .env(CHILD_ENV, &path)
        .env(READY_ENV, &ready_path)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    // Under parallel test load the child can take longer than five seconds to
    // start and commit; keep the handshake generous before declaring a crash.
    for _ in 0..200 {
        if ready_path.exists() {
            break;
        }
        if child.try_wait().unwrap().is_some() {
            panic!("filho encerrou antes de sinalizar prontidão");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let line = std::fs::read_to_string(&ready_path)
        .expect("filho não sinalizou prontidão dentro do timeout");
    assert!(line.starts_with("READY"), "handshake inválido: {line}");
    let fields: Vec<&str> = line.split_whitespace().collect();
    let run_id = sheeps_core::ids::RunId::parse(fields[1]).unwrap();
    let bot_id = sheeps_core::ids::BotId::parse(fields[2]).unwrap();
    let outbox_id = ulid::Ulid::from_string(fields[3]).unwrap();

    // A existência do arquivo não é lock: a segunda abertura deve falhar.
    assert!(matches!(
        Store::open(&path),
        Err(sheeps_store::StoreError::WriterAlreadyRunning { .. })
    ));
    kill(&mut child);

    let reader = ReaderStore::open(&path).unwrap();
    assert_eq!(reader.get_bot(bot_id).unwrap().bot_id, bot_id);
    assert_eq!(reader.get_run(run_id).unwrap().run_id, run_id);
    drop(reader);

    let mut store = Store::open(&path).unwrap();
    let recovered = store
        .claim_outbox(ClaimOutbox {
            consumer: "herdr".to_owned(),
            owner: "reconciler".to_owned(),
            now_ms: 1_000,
            lease_until_ms: 2_000,
        })
        .unwrap()
        .unwrap();
    assert_eq!(recovered.outbox_id, outbox_id);
    assert_eq!(recovered.attempts, 2);
}

fn kill(child: &mut Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}
