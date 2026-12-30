//! QLT-014: computed only on completion. Never feed this back into model context.
use serde_json::json;
use za_agent::FinishArgs;
use za_protocol::{RunId, RunStatus};
use za_secrets::SecretMasker;
use za_store::ProjectStore;

fn issues(finish: Option<&FinishArgs>, masker: &SecretMasker) -> (Vec<String>, usize) {
    let Some(finish) = finish else {
        return (vec![], 0);
    };
    let items = finish
        .open_issues
        .iter()
        .take(5)
        .map(|s| super::activity::field(masker, &json!(s), 320))
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>();
    let rest = finish.open_issues.len() - items.len();
    (items, rest)
}

pub(crate) async fn show(
    store: &ProjectStore,
    run: RunId,
    status: RunStatus,
    finish: Option<&FinishArgs>,
    masker: &SecretMasker,
    memory: Option<&za_memory::ZamMemory>,
) {
    let dir = store.journal_directory().to_owned();
    let facts = tokio::task::spawn_blocking(move || za_store::progress::important(&dir, run))
        .await
        .ok()
        .and_then(Result::ok)
        .flatten();
    let (issues, rest) = issues(finish, masker);
    let offline = facts.as_ref().and_then(|f| {
        (f.memory.level == Some("L0")).then(|| crate::inspect::l0_label(f.memory.reason))
    });
    let sources = memory.map(|m| m.context_sources(run)).unwrap_or_default();
    let row = json!({"run":run,"sources":sources,"solution":memory.and_then(|m|m.solution_guid()),"status":status,"facts":facts,"issues":issues,"rest":rest,"offline":offline});
    super::dialog::output("brief", format_args!("{row}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_before_trimming_structured_issues() {
        let value = ["fixture", "private", "example"].join("-");
        let mask = SecretMasker::new(vec![("sample".into(), value.clone())]);
        let finish = FinishArgs {
            status: "partial".into(),
            result: "answer".into(),
            evidence: Vec::new(),
            open_issues: vec![format!("{value}\r\n{}", "я".repeat(500)); 7],
        };
        let (shown, rest) = issues(Some(&finish), &mask);
        assert_eq!((shown.len(), rest), (5, 2));
        for item in shown {
            assert!(!item.contains(&value));
            assert!(!item.chars().any(char::is_control));
            assert_eq!(item.chars().count(), 321);
            assert!(item.ends_with('…'));
        }
    }
}
