//! CAP-040. Only a local, complete effect can authorize verification metadata.
//! The proof has no deserializer and is not exposed as a tool argument.
use super::{NODES, WriteCx, WriteGateway, WriteOp, WriteOutcome, ZamError, enc, enc_path, gate};
use serde_json::{Value, json};
use za_core::checks::{self, Check, ProjectStamp};
use za_protocol::{Actor, EffectClass, EffectKey, Event, EventKind, RunId, SCHEMA_V, Seq};
use za_store::{ProjectStore, StoreError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedCheck {
    check: Check,
    stamp: ProjectStamp,
    run: RunId,
    seq: Seq,
    date: jiff::civil::Date,
}

impl VerifiedCheck {
    pub fn check(&self) -> Check {
        self.check
    }
    pub fn stamp(&self) -> &ProjectStamp {
        &self.stamp
    }
    pub fn run(&self) -> RunId {
        self.run
    }
    pub fn seq(&self) -> Seq {
        self.seq
    }
    pub fn date(&self) -> jiff::civil::Date {
        self.date
    }

    /// The latest attempt wins, including an unfinished, failed or tainted attempt.
    pub async fn recent(store: &ProjectStore) -> Result<Vec<Self>, StoreError> {
        let start = store
            .recent_project_events(EventKind::ToolStarted, 100)
            .await?;
        let finish = store
            .recent_project_events(EventKind::ToolFinished, 100)
            .await?;
        let mut seen = Vec::new();
        let mut hits = Vec::new();
        for e in start {
            if e.payload["name"] != "bash" {
                continue;
            }
            let Some(check) = checks::from_args(&e.payload["arguments"]) else {
                continue;
            };
            if seen.contains(&check) {
                continue;
            }
            seen.push(check);
            let Some(key) = e.payload["effect_key"].as_str() else {
                continue;
            };
            let Some(f) = finish
                .iter()
                .find(|f| f.run_id == e.run_id && f.payload["effect_key"] == key)
            else {
                continue;
            };
            if e.actor != Actor::Runtime
                || e.schema_v != SCHEMA_V
                || e.tainted
                || e.seq >= f.seq
                || !e.payload["call_id"].is_string()
                || e.payload["call_id"] != f.payload["call_id"]
            {
                continue;
            }
            let key = EffectKey(key.to_owned());
            let Some(row) = store.verified_effect(e.run_id, &key, "bash", f.seq).await? else {
                continue;
            };
            if row.intent_seq >= e.seq
                || row.class != EffectClass::NonIdempotent
                || row.args != e.payload["arguments"]
            {
                continue;
            }
            if let Some(receipt) = row.result
                && let Some(proof) = Self::parse(check, f, &receipt)
            {
                hits.push(proof);
            }
        }
        Ok(hits)
    }

    fn parse(check: Check, event: &Event, receipt: &Value) -> Option<Self> {
        let p = &event.payload;
        let v = &receipt["value"];
        if event.kind != EventKind::ToolFinished
            || event.actor != Actor::Tool
            || event.tainted
            || event.schema_v != SCHEMA_V
            || p["name"] != "bash"
            || p["is_error"] != false
            || p["tainted"] != false
            || p["command_ok"] != true
            || p["exit_code"] != 0
            || receipt["outcome"] != "ok"
            || v["command_ok"] != true
            || v["is_error"] != false
            || !v["nonzero_exit"].is_null()
            || !v["origins"].is_null()
            || !v["taint"].is_null()
            || v["private"] == true
            || v["external"] == true
        {
            return None;
        }
        let stamp: ProjectStamp = serde_json::from_value(v["project_check"].clone()).ok()?;
        if stamp.manifest_hash.len() != 64
            || !stamp.manifest_hash.bytes().all(|c| c.is_ascii_hexdigit())
            || stamp
                .commit
                .as_deref()
                .is_some_and(|s| !checks::valid_commit(s))
        {
            return None;
        }
        Some(Self {
            check,
            stamp,
            run: event.run_id,
            seq: event.seq,
            date: event.ts.to_zoned(jiff::tz::TimeZone::UTC).date(),
        })
    }

    fn note(&self) -> (String, String) {
        let path = format!("Команды/{}-{}", self.run, self.seq.0);
        let Check {
            command,
            manifest,
            purpose,
        } = self.check;
        let text = format!(
            "---\nrefs: [{manifest}]\n---\n# {purpose}\n\n`{command}`\n\nЗапуск в корне проекта завершился с кодом 0. Сеанс {}, событие {}.\n",
            self.run, self.seq.0
        );
        (path, text)
    }

    pub(super) fn annotate(&self, text: &str) -> String {
        let mut lines = vec![format!("verified_at: {}", self.date)];
        if let Some(commit) = &self.stamp.commit {
            lines.push(format!("verified_at_commit: {commit}"));
        }
        gate::with_frontmatter(text, &lines)
    }
}

impl WriteGateway {
    /// Explicit operator action. Read back the current revision, including on replay.
    pub async fn save_check(&self, proof: &VerifiedCheck) -> Result<WriteOutcome, ZamError> {
        let Some(space) = self
            .binding
            .solution
            .as_ref()
            .filter(|s| crate::scope::is_guid(s))
        else {
            return Ok(WriteOutcome::Refused("solution required".into()));
        };
        let cx = WriteCx {
            run: proof.run,
            session: crate::session::session_id(&self.binding.project_id, proof.run),
            key: EffectKey::derive(proof.run, u64::MAX, proof.seq.0),
            untrusted: false,
            origins: vec![],
            area: None,
            deadline: None,
            scope_global: false,
        };
        let (path, text) = proof.note();
        let op = WriteOp::Note {
            path: path.clone(),
            body: json!({"content":text,"space":space,"certainty":"hypothesis"}),
        };
        let _turn = self.lock_lane().await;
        // The unkeyed path takes this same lock internally. Require the nodes feature
        // here so a lost response is always safe to retry.
        if !self.link.has(super::FEATURE_IDEMPOTENT_NODES) {
            return Ok(WriteOutcome::Refused("idempotent_nodes required".into()));
        }
        let result = self.write_inner(op.clone(), &cx, Some(proof)).await?;
        let reference = match &result {
            WriteOutcome::Written { reference, .. } | WriteOutcome::Unchanged { reference, .. } => {
                reference
            }
            _ => return Ok(result),
        };
        let uri = format!(
            "{NODES}/by-path?space={}&path={}&format=json",
            enc(space),
            enc_path(&path)
        );
        let v = self.get(&uri, &cx, self.deadline(&op, &cx)).await?;
        let expected = proof.annotate(&gate::with_frontmatter(
            &text,
            &["certainty: hypothesis".into()],
        ));
        if v["content"] != expected
            || v["node"]["id"]
                .as_str()
                .is_none_or(|id| format!("n:{id}") != *reference)
        {
            return Ok(WriteOutcome::Refused("note readback mismatch".into()));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verification_needs_both_local_records() {
        let check = checks::CHECKS[0];
        let mut event = Event {
            run_id: RunId::new(),
            seq: Seq(18),
            kind: EventKind::ToolFinished,
            payload: json!({"name":"bash","command_ok":true,"exit_code":0,"is_error":false,"tainted":false}),
            actor: Actor::Tool,
            tainted: false,
            ts: jiff::Timestamp::now(),
            schema_v: SCHEMA_V,
            id: za_protocol::EventId::new(),
            parent_seq: None,
            blob_ref: None,
        };
        let receipt = json!({"outcome":"ok","value":{"command_ok":true,"is_error":false,
            "project_check":{"manifest_hash":"a".repeat(64),"commit":null}}});
        let proof = VerifiedCheck::parse(check, &event, &receipt).unwrap();
        let (_, body) = proof.note();
        let content = proof.annotate(&body);
        assert!(content.contains("verified_at: "));
        assert!(!content.contains("verified_at_commit"));
        for (field, bad) in [
            ("command_ok", json!(false)),
            ("is_error", json!(true)),
            ("nonzero_exit", json!(1)),
            ("project_check", Value::Null),
            ("origins", json!(["network"])),
            ("private", json!(true)),
        ] {
            let mut changed = receipt.clone();
            changed["value"][field] = bad;
            assert!(VerifiedCheck::parse(check, &event, &changed).is_none());
        }
        event.tainted = true;
        assert!(VerifiedCheck::parse(check, &event, &receipt).is_none());
        event.tainted = false;
        event.payload["exit_code"] = json!(1);
        assert!(VerifiedCheck::parse(check, &event, &receipt).is_none());
    }
}
