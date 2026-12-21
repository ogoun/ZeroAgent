//! QLT-010. Трекер разрешает продолжать свою правку без нового чтения.
//! Для приёмки нужно независимое подтверждение чтения конечной версии.
use std::path::Path;
use za_protocol::{Actor, EffectClass, EventKind, RunId, SCHEMA_V, Seq};
use za_store::{EffectRow, ProjectStore, StoreError};

// read_stamp хеширует байты канонического пути. На Windows join("a/b")
// сохраняет прямую косую черту даже при равенстве двух Path.
pub(super) fn target(project: &Path, relative: &str) -> std::path::PathBuf {
    let mut path = project.to_owned();
    path.extend(relative.split('/'));
    path
}

fn verified(row: &EffectRow, after: Seq, finished: Seq, target: &str, basis: &str) -> Option<Seq> {
    let receipt = row.receipt_seq?;
    let result = row.result.as_ref()?;
    let stamp = &result["value"]["read_stamp"];
    (row.name == "read"
        && row.class == EffectClass::ReadOnly
        && after < row.intent_seq
        && row.intent_seq < finished
        && finished < receipt
        && result["outcome"] == "ok"
        && result["value"]["is_error"] == false
        && stamp["target"] == target
        && stamp["basis"] == basis)
        .then_some(receipt)
}

pub(super) async fn final_read(
    store: &ProjectStore,
    child: RunId,
    item: Seq,
    path: &Path,
    hash: &str,
) -> Result<Option<Seq>, StoreError> {
    let target = za_core::read_target(path);
    let basis = za_core::read_basis(child, path, hash);
    let mut after = item;
    if let Some(change) = store.latest_event(child, EventKind::FileChanged).await? {
        if change.actor != Actor::Tool
            || change.schema_v != SCHEMA_V
            || change.tainted
            || change.payload["path"] != path.to_string_lossy().as_ref()
            || change.payload["blake3"] != hash
            || change.seq <= item
        {
            return Ok(None);
        }
        after = change.seq;
    }
    // Учитываем и другие вызовы между проверкой и finish.
    for event in store
        .recent_by_kind(child, EventKind::ToolFinished, 64)
        .await?
    {
        if event.seq <= after {
            break;
        }
        if let Some(row) = crate::tools::verified_read(store, child, &event).await?
            && let Some(receipt) = verified(&row, after, event.seq, target.as_str(), &basis)
        {
            return Ok(Some(receipt));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use za_protocol::EffectKey;

    #[test]
    fn nested_work_path_uses_native_separators_in_the_stamp() {
        let project = Path::new("root");
        let resolved = project.join("src").join("api.py");
        assert_eq!(
            target(project, "src/api.py").as_os_str(),
            resolved.as_os_str()
        );
    }

    #[test]
    fn proof_requires_a_complete_read_after_the_change_for_this_file_and_version() {
        let mut row = EffectRow {
            key: EffectKey("r".into()),
            class: EffectClass::ReadOnly,
            name: "read".into(),
            args: json!({}),
            intent_seq: Seq(2),
            receipt_seq: Some(Seq(4)),
            result: Some(json!({"outcome":"ok","value":{"is_error":false,
                "read_stamp":{"target":"file","basis":"version"}}})),
        };
        let check = |r: &EffectRow| verified(r, Seq(1), Seq(3), "file", "version");
        assert_eq!(check(&row), Some(Seq(4)));
        assert_eq!(verified(&row, Seq(2), Seq(3), "file", "version"), None);
        assert_eq!(verified(&row, Seq(1), Seq(4), "file", "version"), None);
        assert_eq!(verified(&row, Seq(1), Seq(3), "other", "version"), None);
        assert_eq!(verified(&row, Seq(1), Seq(3), "file", "previous"), None);
        row.class = EffectClass::Idempotent;
        assert_eq!(check(&row), None);
        row.class = EffectClass::ReadOnly;
        row.result.as_mut().unwrap()["value"]["is_error"] = json!(true);
        assert_eq!(check(&row), None);
        row.result = None;
        assert_eq!(check(&row), None);
    }
}
