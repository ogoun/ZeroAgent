use super::*;
use crate::config::llama_url_models;

fn cfg() -> AgentConfig {
    let mut m = llama_url_models("http://127.0.0.1:8080");
    m.endpoints[0].id = EndpointId("helper".into());
    let mut main = m.endpoints[0].clone();
    main.id = EndpointId("main".into());
    main.base_url = Some("https://example.test/v1".into());
    main.pool = Some(PoolKind::Cloud);
    m.endpoints.push(main);
    AgentConfig {
        models: Some(m),
        ..Default::default()
    }
}

#[test]
fn requires_distinct_cloud_and_keyless_on_device_llama() {
    let mut config = cfg();
    let c = Choice::new(&config, "helper").unwrap();
    assert!(c.applies(&config, "main"));
    assert!(!c.applies(&config, "helper"));
    assert!(!c.applies(&config, "unknown"));
    assert!(Choice::new(&config, "main").is_none());
    config.models.as_mut().unwrap().endpoints[1].base_url = Some("http://localhost:8080/v1".into());
    assert!(!c.applies(&config, "main"));
    for address in [
        "https://example.test/v1",
        "http://192.0.2.1:8080",
        "http://localhost:8080",
        "http://127.0.0.1:8080/other",
    ] {
        let e = &mut config.models.as_mut().unwrap().endpoints[0];
        e.base_url = Some(address.to_string());
        e.pool = Some(PoolKind::Local);
        assert!(Choice::new(&config, "helper").is_none());
    }
}

#[test]
fn changed_destination_model_or_secret_invalidates_the_selection() {
    let mut cfg = cfg();
    let c = Choice::new(&cfg, "helper").unwrap();
    cfg.models.as_mut().unwrap().endpoints[0].base_url = Some("http://127.0.0.1:8081".into());
    assert!(!c.applies(&cfg, "main"));
    let e = &mut cfg.models.as_mut().unwrap().endpoints[0];
    e.base_url = Some("http://127.0.0.1:8080".into());
    e.model = Some("other".into());
    assert!(!c.applies(&cfg, "main"));
    let e = &mut cfg.models.as_mut().unwrap().endpoints[0];
    e.model = None;
    e.key_ref = Some("example".into());
    assert!(Choice::new(&cfg, "helper").is_none());
    assert!(!c.applies(&cfg, "main"));
}
