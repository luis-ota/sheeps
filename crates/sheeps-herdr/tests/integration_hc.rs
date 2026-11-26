//! Teste de contrato com `hc` real, isolado e opt-in.
//!
//! Execute com `HERDR_CONTRACT_HC=/caminho/hc cargo test -p sheeps-herdr
//! --test integration_hc -- --ignored`. Nunca usa o estado XDG do usuário.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use sheeps_herdr::{HerdrClient, HerdrConfig, HerdrPort, SUPPORTED_CORE_VERSION, ValidationMode};

#[tokio::test]
#[ignore = "exige hc 0.1.22 real via HERDR_CONTRACT_HC"]
async fn contrato_com_hc_real_isolado() {
    let hc = std::env::var_os("HERDR_CONTRACT_HC").expect("HERDR_CONTRACT_HC define o hc fixado");
    let hc = PathBuf::from(hc);
    let scratch = std::env::temp_dir().join(format!("sheeps-hc-contract-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("criar scratch");

    let mut environment = BTreeMap::new();
    environment.insert(
        "XDG_CONFIG_HOME".into(),
        scratch.join("config").to_string_lossy().into_owned(),
    );
    environment.insert(
        "XDG_STATE_HOME".into(),
        scratch.join("state").to_string_lossy().into_owned(),
    );
    environment.insert(
        "XDG_RUNTIME_DIR".into(),
        scratch.join("runtime").to_string_lossy().into_owned(),
    );

    let config = HerdrConfig {
        hc_program: hc,
        session: Some(format!("sheeps-contract-{}", std::process::id())),
        environment,
        request_timeout: Duration::from_secs(5),
        validation_mode: ValidationMode::Compatible,
        ..HerdrConfig::default()
    };
    let client = HerdrClient::new(config);
    let capabilities = HerdrPort::connect(&client)
        .await
        .expect("hello com hc real");
    assert_eq!(capabilities.protocol_generation, 1);
    let minimum = semver::Version::parse(SUPPORTED_CORE_VERSION).unwrap();
    let found = semver::Version::parse(&capabilities.core_version).unwrap();
    assert!(found >= minimum, "hc real está abaixo da versão fixada");
    for method in [
        "hello",
        "terminal.run",
        "terminal.get",
        "terminal.list",
        "terminal.send",
        "terminal.read",
        "terminal.wait",
        "terminal.interrupt",
        "terminal.kill",
        "terminal.label",
        "events.subscribe",
    ] {
        assert!(capabilities.supports_method(method), "{method} ausente");
    }
    client.close().await;
    let _ = std::fs::remove_dir_all(&scratch);
}
