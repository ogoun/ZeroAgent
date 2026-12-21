//! Отдельный запрос продолжения через MemoryPort. Сервер не получает исходный текст run.

#[path = "../../../test-support/fake_zam.rs"]
mod fake_zam;
mod support;

use std::sync::Arc;

use fake_zam::FakeZam;
use serde_json::{Value, json};
use support::{AREA, PROJECT, SOLUTION, binding};
use za_core::memory::{ContextShadow, MemoryPort};
use za_memory::discovery::from_health;
use za_memory::{MemoryConfig, Token, TokioClock, ZamClient, ZamMemory, ZamParts, session_id};
use za_protocol::RunId;

fn client(fake: &FakeZam, enabled: bool) -> ZamMemory {
    let value = ["synthetic", "memory", "probe"].join("-");
    fake.require_token(&value);
    let cfg = MemoryConfig::new(&fake.url());
    let client = ZamClient::new(&cfg, Some(Token::new(value))).unwrap();
    let mut features = vec!["m6"];
    if enabled {
        features.push("context_blocks_v2");
    }
    ZamMemory::new(ZamParts {
        client: Arc::new(client),
        binding: binding(),
        discovery: from_health(&json!({"version":"test", "features":features})),
        clock: Arc::new(TokioClock),
        store: None,
        masker: Arc::default(),
    })
}

fn fixture(fake: &FakeZam, run: RunId) -> (String, Value) {
    let id = session_id(PROJECT, run);
    let path = format!("/api/v1/sessions/{id}");
    fake.reply(
        &path,
        json!({"id":id, "solution":SOLUTION, "agent":"zero-agent", "area":AREA}),
    );
    let packet = json!({
        "version":2, "epoch":0, "receipt":"c".repeat(64), "elapsed_ms":12,
        "blocks":[{"text":"private", "required":true}],
        "coverage":{"latest":3, "included":[[2,3]], "gaps":[[1,1]]},
        "cost":{"estimated":true, "required":7, "optional":0, "wrapper":3, "cap":1024,
                "total":10, "required_overflow":false},
        "missing":["private"]
    });
    fake.reply(&format!("{path}/context"), packet.clone());
    fake.reply(&format!("{path}/context/receipts"), json!({"latest":null}));
    (path, packet)
}

#[tokio::test]
async fn history_rewrite_rejects_a_packet_from_the_previous_epoch() {
    let mut fake = FakeZam::start().await;
    let run = RunId::new();
    let mem = client(&fake, true);
    let (path, mut packet) = fixture(&fake, run);
    assert_eq!(
        mem.context_shadow_at(run, 1024, 2).await,
        ContextShadow::InvalidResponse
    );
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].body["epoch"], 2);
    packet["epoch"] = json!(2);
    fake.reply(&format!("{path}/context"), packet);
    assert!(matches!(
        mem.context_shadow_at(run, 1024, 2).await,
        ContextShadow::Observed { .. }
    ));
}

#[tokio::test]
async fn read_only_probe_uses_own_session_and_reports_only_counts() {
    let mut fake = FakeZam::start().await;
    let run = RunId::new();
    let mem = client(&fake, true);
    let (path, _) = fixture(&fake, run);
    let report = mem.context_shadow(run, 1024).await;
    assert_eq!(
        report,
        ContextShadow::Observed {
            blocks: 1,
            required: 1,
            latest_step: 3,
            gap_ranges: 1,
            missing: 1,
            estimated_bytes: 10,
            budget_bytes: 1024,
            required_overflow: false,
            server_ms: 12,
            session_receipts: Some(0),
        }
    );
    let requests = fake.seen();
    assert_eq!(requests.len(), 3);
    for r in &requests {
        assert!(r.authorized);
        assert_eq!(
            r.header_str("x-zam-session"),
            Some(session_id(PROJECT, run))
        );
        assert_eq!(r.header_str("x-zam-solution").as_deref(), Some(SOLUTION));
    }
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].route(), path);
    assert_eq!(requests[1].method, "POST");
    assert_eq!(requests[1].route(), format!("{path}/context"));
    assert_eq!(
        requests[1].body,
        json!({
            "version":2, "agent":"zero-agent", "turn":"shadow", "epoch":0, "budget_tokens":1024,
            "query":"Продолжай", "timeout_ms":1500,
        })
    );
    assert_eq!(requests[2].method, "GET");
    assert_eq!(requests[2].route(), format!("{path}/context/receipts"));
}

#[tokio::test]
async fn feature_and_identity_required_no_registration_or_content_on_mismatch() {
    let mut fake = FakeZam::start().await;
    let run = RunId::new();
    let old = client(&fake, false);
    assert_eq!(
        old.context_shadow(run, 1024).await,
        ContextShadow::Unsupported
    );
    assert!(fake.seen().is_empty());
    let mem = client(&fake, true);
    let (path, _) = fixture(&fake, run);
    for field in ["agent", "solution", "area", "id", "parent_id", "agent_type"] {
        let mut session = json!({"id":session_id(PROJECT,run),"solution":SOLUTION,"area":AREA,"agent":"zero-agent"});
        session[field] = json!("foreign");
        fake.reply(&path, session);
        assert_eq!(mem.context_shadow(run, 1024).await, ContextShadow::Denied);
        let requests = fake.seen();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
    }
}

#[tokio::test]
async fn malformed_packet_never_counts_as_observed() {
    let mut fake = FakeZam::start().await;
    let run = RunId::new();
    let mem = client(&fake, true);
    let (path, packet) = fixture(&fake, run);
    for (field, value) in [
        ("/version", json!(1)),
        ("/epoch", json!(1)),
        ("/receipt", json!("bad")),
        ("/blocks/0/text", Value::Null),
        ("/cost/estimated", json!(false)),
        ("/cost/total", json!(0)),
        ("/cost/cap", json!(1025)),
        ("/cost/required", json!(u64::MAX)),
        ("/coverage/included/0", json!([4, 3])),
        ("/coverage/gaps/0", json!([3, 5])),
        ("/cost/required_overflow", json!(true)),
    ] {
        let mut bad = packet.clone();
        *bad.pointer_mut(field).unwrap() = value;
        fake.reply(&format!("{path}/context"), bad);
        assert_eq!(
            mem.context_shadow(run, 1024).await,
            ContextShadow::InvalidResponse,
            "{field}"
        );
        assert_eq!(fake.seen().len(), 2);
    }
}

#[tokio::test]
async fn receipt_outage_is_distinct_from_zero_and_revocation_discards_summary() {
    let mut fake = FakeZam::start().await;
    let run = RunId::new();
    let mem = client(&fake, true);
    let (path, _) = fixture(&fake, run);
    let receipts = format!("{path}/context/receipts");
    fake.fail(&receipts, 503, "about:blank", None);
    assert!(matches!(
        mem.context_shadow(run, 1024).await,
        ContextShadow::Observed {
            session_receipts: None,
            ..
        }
    ));
    assert_eq!(fake.seen().len(), 3);
    fake.fail(&receipts, 403, "about:blank", None);
    assert_eq!(mem.context_shadow(run, 1024).await, ContextShadow::Denied);
    assert_eq!(fake.seen().len(), 3);
}
