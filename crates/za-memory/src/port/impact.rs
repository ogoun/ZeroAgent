//! До правки неизвестно, какие из определений затронет модель.
//! Запрос только для чтения моделирует отсутствие определений целевого файла.
//! Показываем потенциальных потребителей по именам, не список «удалённых».
use super::{Ctx, Level, Method, Recall, ZamMemory};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

#[derive(Default, Debug)]
pub(super) struct Index {
    files: BTreeMap<String, String>,
    checked: BTreeSet<String>,
}

impl ZamMemory {
    /// Только из проверенного состояния zam после явного согласия на автообновление.
    pub fn enable_code_hints(&self, cache: &[u8]) {
        let Some(id) = self.parts.binding.solution.as_deref() else {
            return;
        };
        let Ok(value) = serde_json::from_slice::<Value>(cache) else {
            return;
        };
        if value["server"] != self.parts.client.base() || value["solution"] != id {
            return;
        }
        let Some(files) = value["files"].as_object() else {
            return;
        };
        let accepted = files
            .iter()
            .take(50_000)
            .filter_map(|(path, item)| {
                let hash = item["hash"].as_str()?;
                (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && valid(path))
                    .then(|| (path.clone(), hash.to_owned()))
            })
            .collect();
        self.state().impact.files = accepted;
    }
}

fn valid(path: &str) -> bool {
    path.len() <= 1000
        && crate::snapshot::safe(path)
        && !path.split('/').any(|p| p.starts_with('.'))
        && !path.contains(['<', '>', '"', '|'])
        && !path.chars().any(za_core::text::hidden_char)
}

impl Index {
    fn select(&mut self, project: &Path, calls: &[(&str, &str)]) -> Vec<String> {
        if self.files.is_empty() || self.checked.len() >= 16 {
            return Vec::new();
        }
        let count = (16 - self.checked.len()).min(4);
        calls
            .iter()
            .filter(|(tool, _)| matches!(*tool, "edit" | "multi_edit"))
            .filter_map(|(_, arg)| crate::triggers::relative(project, arg))
            .filter(|path| self.files.contains_key(path) && self.checked.insert(path.clone()))
            .take(count)
            .collect()
    }
}

pub(super) async fn before(
    m: &ZamMemory,
    project: &Path,
    calls: &[(&str, &str)],
    shown: &BTreeSet<String>,
    budget: u32,
) -> Recall {
    if m.current() == Level::L0 || budget == 0 {
        return Recall::Empty;
    }
    let limit = budget as usize * 4;
    let (mut text, lookup) = {
        let mut st = m.state();
        if !st.hooks_known || st.hooks_off.iter().any(|name| name == "pre_tool") {
            return Recall::Empty;
        }
        st.shown.extend(shown.iter().cloned());
        let Some(index) = &st.triggers else {
            return Recall::Empty;
        };
        let text = index.before(project, calls, &st.shown, budget);
        st.shown
            .extend(crate::fit::refs_in(&text).into_iter().map(str::to_owned));
        let lookup = if limit.saturating_sub(text.len()) >= 96
            && matches!(st.access, Some((_, true)))
            && st.files_unsent.is_empty()
            && st.automatic_impact()
        {
            st.guarded_session
                .clone()
                .map(|sid| (sid, st.impact.select(project, calls)))
        } else {
            None
        };
        (text, lookup)
    };
    if let Some((sid, files)) = lookup
        && !files.is_empty()
    {
        append(m, &sid, files, &mut text, limit).await;
    }
    if text.is_empty() {
        Recall::Empty
    } else {
        Recall::Hits(text)
    }
}

pub(super) async fn links(
    m: &ZamMemory,
    paths: &[String; 2],
    hashes: &[String; 2],
) -> Option<[bool; 2]> {
    if m.current() == Level::L0 {
        return None;
    }
    let sid = {
        let st = m.state();
        if !st.automatic_impact()
            || !matches!(st.access, Some((_, true)))
            || !st.files_unsent.is_empty()
            || paths
                .iter()
                .zip(hashes)
                .any(|(path, hash)| st.impact.files.get(path) != Some(hash))
        {
            return None;
        }
        st.guarded_session.clone()?
    };
    let sid = sid.as_str();
    let query = |index: usize| async move {
        let response = lookup(m, sid, vec![paths[index].clone()]).await?;
        let consumers = response["consumers"].as_array()?;
        if consumers.iter().any(|r| !r["path"].is_string()) {
            return None;
        }
        Some(consumers.iter().any(|r| r["path"] == paths[1 - index]))
    };
    let (a, b) = tokio::join!(query(0), query(1));
    Some([a?, b?])
}

async fn lookup(m: &ZamMemory, sid: &str, paths: Vec<String>) -> Option<Value> {
    let b = &m.parts.binding;
    let solution = b.solution.as_deref().filter(|s| crate::scope::is_guid(s))?;
    let files: Vec<_> = {
        let mask = m.parts.masker.current();
        paths
            .into_iter()
            .filter(|p| mask.mask(p) == *p)
            .map(|path| json!({"path":path,"symbols":[]}))
            .collect()
    };
    if files.is_empty() {
        return None;
    }
    let ctx = Ctx {
        session: Some(sid),
        solution: Some(solution),
        area: b.area.as_deref(),
    };
    let Ok((200, response)) = m
        .parts
        .client
        .send_json(
            Method::POST,
            "/api/v1/code/impact",
            &json!({"solution":solution,"files":files}),
            &ctx,
            None,
            None,
            Duration::from_millis(650),
        )
        .await
    else {
        return None;
    };
    Some(response)
}

async fn append(m: &ZamMemory, sid: &str, paths: Vec<String>, text: &mut String, limit: usize) {
    let Some(response) = lookup(m, sid, paths).await else {
        return;
    };
    let Some(consumers) = response["consumers"].as_array() else {
        return;
    };
    let mask = m.parts.masker.current();
    let mut list = Vec::new();
    let title = "[code map] Possible callers by name. Check locally before editing: ";
    let mut bytes = text.len() + usize::from(!text.is_empty()) + title.len();
    for row in consumers.iter().take(32) {
        let Some(p) = row["path"]
            .as_str()
            .filter(|p| valid(p) && mask.mask(p) == *p)
        else {
            continue;
        };
        if list.contains(&p) || bytes + p.len() > limit {
            continue;
        }
        bytes += p.len() + 2;
        list.push(p);
        if list.len() == 5 {
            break;
        }
    }
    if !list.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(title);
        text.push_str(&list.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_edits_once_per_file() {
        let mut index = Index {
            files: [("src/a.py".to_string(), "a".repeat(64))].into(),
            ..Index::default()
        };
        let calls = [
            ("bash", "src/a.py"),
            ("edit", "../src/a.py"),
            ("edit", "other.py"),
        ];
        let root = Path::new("workspace");
        assert!(index.select(root, &calls).is_empty());
        let edits = [("multi_edit", "./src/a.py"), ("edit", "src/a.py")];
        assert_eq!(index.select(root, &edits), ["src/a.py"]);
        assert!(index.select(root, &edits).is_empty());
        for path in [".git/config", "x/.env", "../file", "a\nREADME", "x/./a"] {
            assert!(!valid(path));
        }
    }
}
