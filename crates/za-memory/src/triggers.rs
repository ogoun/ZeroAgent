//! MEM-040, MEM-041. Индекс живёт только в порту подтверждённого запуска.
//! Заголовки — данные памяти. Не исполняем шаблоны, не открываем пути,
//! не передаём серверу команды или имена файлов для сопоставления.
use std::collections::BTreeSet;
use std::path::{Component, Path};

use globset::{GlobBuilder, GlobMatcher};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::Value;

use crate::fit::{approx_tokens, refs_in};

#[derive(Debug, Default)]
pub(super) struct Index(Vec<Rule>);

#[derive(Debug, Deserialize)]
struct Record {
    entry_id: String,
    title: String,
    #[serde(rename = "type")]
    kind: String,
    pattern: String,
    tools: Option<Vec<String>>,
    space: Option<String>,
}

#[derive(Debug)]
struct Rule {
    id: String,
    title: String,
    tools: Option<Vec<String>>,
    test: Test,
}

#[derive(Debug)]
enum Test {
    File {
        path: String,
        stale: bool,
        hash: Option<String>,
    },
    Path(GlobMatcher),
    Command(Regex),
    Error(Regex),
    Word(String),
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace('ё', "е")
}

fn keyword(text: &str, key: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let left = key.starts_with(word);
    let right = key.ends_with(word);
    text.char_indices().any(|(i, _)| {
        text[i..].strip_prefix(key).is_some_and(|tail| {
            (!left || !text[..i].ends_with(word)) && (!right || !tail.starts_with(word))
        })
    })
}

pub(super) fn relative(project: &Path, path: &str) -> Option<String> {
    let slash = path.replace('\\', "/");
    let path = Path::new(&slash);
    let path = if path.is_absolute() {
        path.strip_prefix(project).ok()?
    } else {
        path
    };
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(s) => parts.push(s.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl Rule {
    fn parse(record: Record) -> Option<Self> {
        let Record {
            entry_id,
            title,
            kind,
            pattern,
            tools,
            space,
        } = record;
        let id = format!("i:{entry_id}");
        if refs_in(&id).first().copied() != Some(id.as_str())
            || pattern.trim().is_empty()
            || pattern.len() > 1024
            || title.trim().is_empty()
        {
            return None;
        }
        let regex = || {
            RegexBuilder::new(&pattern)
                .size_limit(1 << 20)
                .dfa_size_limit(1 << 16)
                .build()
                .ok()
        };
        let test = match kind.as_str() {
            "file_glob" => Test::Path(
                GlobBuilder::new(&pattern)
                    .case_insensitive(cfg!(windows))
                    .build()
                    .ok()?
                    .compile_matcher(),
            ),
            "command_regex" => Test::Command(regex()?),
            "error_regex" => Test::Error(regex()?),
            "keyword" => Test::Word(normalize(&pattern)),
            _ => return None,
        };
        let prefix = if space.as_deref() == Some("team") {
            "[team] "
        } else {
            ""
        };
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(Self {
            id,
            title: format!("{prefix}{title}"),
            tools,
            test,
        })
    }

    fn accepts(&self, tool: &str) -> bool {
        self.tools.as_ref().is_none_or(|names| {
            names.iter().any(|name| {
                name.eq_ignore_ascii_case(tool)
                    || (tool == "multi_edit" && name.eq_ignore_ascii_case("MultiEdit"))
            })
        })
    }
}

impl Index {
    pub fn clear_files(&mut self) {
        self.0
            .retain(|rule| !matches!(rule.test, Test::File { .. }));
    }

    fn stale_ids(&self) -> BTreeSet<&str> {
        self.0
            .iter()
            .filter(|r| matches!(r.test, Test::File { stale: true, .. }))
            .map(|r| r.id.as_str())
            .collect()
    }

    /// До 0.0.42 заголовок в истории мог раскрывать устаревший ответ
    /// раньше подсказки перед чтением файла. Не вставляем данные из индекса.
    pub fn guard_recall(&self, text: &mut String) {
        let stale = self.stale_ids();
        // Server recall hints put the reference after the title (unlike
        // handoff lines). Only replace this exact single-record format.
        let mut offset = 0;
        let mut hints = Vec::new();
        for line in text.split_inclusive('\n') {
            let raw = line.trim_end();
            if raw.starts_with("ZeroAIMemory: ")
                && let Some((head, id)) = raw.rsplit_once("] ")
                && let Some((_, tags)) = head.rsplit_once(" [")
                && (stale.contains(id) || tags.split('·').any(|t| t == "возможно устарело"))
                && refs_in(id).first().copied() == Some(id)
            {
                hints.push((
                    offset..offset + raw.len(),
                    format!("ZeroAIMemory: [stale file reference] {id}"),
                ));
            }
            offset += line.len();
        }
        for (span, warning) in hints.into_iter().rev() {
            text.replace_range(span, &warning);
        }
        if stale.is_empty() {
            return;
        }
        let edits = za_core::memory::stale_title_ranges(text, |id| stale.contains(id));
        for range in edits.into_iter().rev() {
            text.replace_range(range, " [stale file reference]");
        }
    }

    /// Совпадение с файлом точное, без интерпретации метасимволов в пути.
    /// Ссылки на отчёты и Vault не участвуют. Старый индекс снимается
    /// и при пустом ответе. Символьные ссылки сохраняют приоритет сервера.
    pub fn replace_files(&mut self, response: &Value) {
        self.clear_files();
        let Some(rows) = response["refs"].as_array() else {
            return;
        };
        let mut files = Vec::new();
        'rows: for row in rows.iter().take(4096) {
            let Some(path) = row["path"].as_str().filter(|s| crate::snapshot::safe(s)) else {
                continue;
            };
            let Some(items) = row["items"].as_array() else {
                continue;
            };
            for item in items.iter().take(5) {
                if files.len() == 4096 {
                    break 'rows;
                }
                let Some(id) = item["id"].as_str() else {
                    continue;
                };
                if id.starts_with(['r', 'v']) || refs_in(id).first().copied() != Some(id) {
                    continue;
                }
                let Some(title) = item["title"].as_str().filter(|t| !t.trim().is_empty()) else {
                    continue;
                };
                let tag = match item["state"].as_str() {
                    Some("ok") => "[file]",
                    Some("stale") => "[stale file reference]",
                    _ => continue,
                };
                let symbol = item["symbol"]
                    .as_str()
                    .map(|s| format!(" {s}"))
                    .unwrap_or_default();
                let title = format!("{tag} {path}{symbol} — {title}")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                files.push(Rule {
                    id: id.to_owned(),
                    title,
                    tools: None,
                    test: Test::File {
                        path: path.to_owned(),
                        stale: item["state"] == "stale",
                        // Хэш пути общий. Сверяем только однозначную ссылку.
                        hash: row["hash"]
                            .as_str()
                            .filter(|s| {
                                items.len() == 1
                                    && s.len() == 64
                                    && s.bytes()
                                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                                    && item["symbol"].is_null()
                            })
                            .map(str::to_owned),
                    },
                });
            }
        }
        // Подменяем до маскирования и обрезки путей. Общий заголовок
        // записи теряет силу, даже если изменился только один источник.
        let stale: BTreeSet<_> = files
            .iter()
            .filter(|rule| matches!(rule.test, Test::File { stale: true, .. }))
            .map(|rule| rule.id.clone())
            .collect();
        for rule in &mut files {
            if stale.contains(&rule.id)
                && let Test::File { path, stale, .. } = &mut rule.test
            {
                *stale = true;
                rule.title = format!("[stale file reference] {path}");
            }
        }
        files.append(&mut self.0);
        self.0 = files;
    }

    /// Перед любым сокращением строки: иначе конец секрета мог бы исчезнуть
    /// до очистки квитанции. Сама квитанция маскируется повторно.
    pub fn mask_titles(&mut self, masker: &za_secrets::SecretMasker) {
        use za_core::text::{Clean, clean_invisible};
        for rule in &mut self.0 {
            let clean = clean_invisible(&rule.title, Clean::Untrusted).0;
            rule.title = masker.mask(&clean).into_owned();
        }
    }

    pub fn from_response(value: &Value) -> Self {
        let Some(rows) = value["triggers"].as_array() else {
            return Self::default();
        };
        Self(
            rows.iter()
                .take(512)
                .filter_map(|row| Record::deserialize(row).ok().and_then(Rule::parse))
                .collect(),
        )
    }

    /// Отметка только за целую строку, которая вошла в бюджет.
    fn lines(
        &self,
        shown: &BTreeSet<String>,
        budget: u32,
        matches: impl Fn(&Rule) -> bool,
    ) -> String {
        let mut ids = BTreeSet::new();
        let mut lines = String::new();
        // Запись может зависеть от нескольких файлов и иметь собственные
        // триггеры. Достаточно одного утратившего силу источника.
        let stale = self.stale_ids();
        for r in &self.0 {
            if shown.contains(&r.id) || ids.contains(&r.id) || !matches(r) {
                continue;
            }
            let mut line = format!("{}{} ", if lines.is_empty() { "" } else { "\n" }, r.id);
            let room = (budget as usize * 4).saturating_sub(lines.len() + line.len());
            if room < 12 {
                break;
            }
            let mut title = if !matches!(r.test, Test::File { .. }) && stale.contains(r.id.as_str())
            {
                "[stale file reference]"
            } else {
                r.title.as_str()
            };
            if title.len() > room {
                let mut end = room - 3;
                while !title.is_char_boundary(end) {
                    end -= 1;
                }
                title = &title[..end];
                line.push_str(title);
                line.push_str("...");
            } else {
                line.push_str(title);
            }
            lines.push_str(&line);
            ids.insert(&r.id);
            if ids.len() == 3 {
                break;
            }
        }
        debug_assert!(approx_tokens(&lines) <= budget);
        lines
    }

    pub fn read_checks(
        &self,
        run: za_protocol::RunId,
        project: &Path,
        calls: &[(&str, &str)],
        shown: &BTreeSet<String>,
    ) -> Vec<za_core::memory::ReadCheck> {
        let mut checks = Vec::new();
        let mut seen = BTreeSet::new();
        for &(name, arg) in calls.iter().take(32) {
            if name != "read" {
                continue;
            }
            let Some(relative) = relative(project, arg) else {
                continue;
            };
            for rule in &self.0 {
                let Test::File {
                    path,
                    stale: false,
                    hash: Some(hash),
                } = &rule.test
                else {
                    continue;
                };
                if *path != relative || !shown.contains(&rule.id) || !seen.insert(path) {
                    continue;
                }
                let mut target = project.to_owned();
                target.extend(path.split('/'));
                checks.push(za_core::memory::ReadCheck {
                    reference: rule.id.clone(),
                    target: za_core::read_target(&target),
                    basis: za_core::read_basis(run, &target, hash),
                });
                if checks.len() == 4 {
                    return checks;
                }
            }
        }
        checks
    }

    pub fn before(
        &self,
        project: &Path,
        calls: &[(&str, &str)],
        shown: &BTreeSet<String>,
        budget: u32,
    ) -> String {
        let subjects: Vec<_> = calls
            .iter()
            .filter_map(|&(tool, arg)| {
                let text = match tool {
                    "bash" => {
                        let mut n = arg.len().min(64 * 1024);
                        while !arg.is_char_boundary(n) {
                            n -= 1;
                        }
                        arg[..n].to_owned()
                    }
                    "read" | "edit" | "multi_edit" => relative(project, arg)?,
                    _ => return None,
                };
                Some((tool, text))
            })
            .collect();
        self.lines(shown, budget, |r| {
            subjects.iter().any(|(tool, text)| {
                r.accepts(tool)
                    && match (&r.test, *tool) {
                        (Test::File { path: file, .. }, "read" | "edit" | "multi_edit") => {
                            if cfg!(windows) {
                                file.eq_ignore_ascii_case(text)
                            } else {
                                file == text
                            }
                        }
                        (Test::Path(mask), "read" | "edit" | "multi_edit") => mask.is_match(text),
                        (Test::Command(re), "bash") => re.is_match(text),
                        _ => false,
                    }
            })
        })
    }

    pub fn supplement(&self, body: &Value, shown: &BTreeSet<String>, budget: u32) -> String {
        let prompt = body["prompt"].as_str().map(normalize);
        let error = body["error"].as_str();
        let tool = body["tool"].as_str().unwrap_or("prompt");
        self.lines(shown, budget, |r| {
            r.accepts(tool)
                && match &r.test {
                    Test::Word(key) => prompt.as_ref().is_some_and(|t| keyword(t, key)),
                    Test::Error(re) => error.is_some_and(|e| re.is_match(e)),
                    _ => false,
                }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "01MA2FN2G7EEYTT67VQ2MEXCFQ";
    fn row(kind: &str, pattern: &str) -> Value {
        json!({"entry_id": ID, "type":kind, "pattern":pattern, "title":"Проверить сборку"})
    }

    #[test]
    fn stale_history_only_replaces_the_matching_legacy_title() {
        let id = format!("i:{ID}");
        let mut index = Index::default();
        let update = |state: &str| {
            json!({"refs":[{"path":"private.txt","items":[
                {"id":id,"title":"PRIVATE","state":state}
            ]}]})
        };
        let source = format!("записано: {id} «B-55» · k:{ID} «keep» · {id} «B-56»");
        let mut text = source.clone();
        index.replace_files(&update("ok"));
        index.guard_recall(&mut text);
        assert_eq!(text, source);
        index.replace_files(&update("stale"));
        index.guard_recall(&mut text);
        let expected = format!(
            "записано: {id} [stale file reference] · k:{ID} «keep» · {id} [stale file reference]"
        );
        assert_eq!(text, expected);
        index.guard_recall(&mut text);
        assert_eq!(text, expected);
        let mut other =
            format!("{id} [источник изменился, перепроверьте]\n{id}A «keep»\n{id} «part\nother»");
        let original = other.clone();
        index.guard_recall(&mut other);
        assert_eq!(other, original);
    }

    #[test]
    fn recall_drops_obsolete_hint_titles_and_preserves_neighbouring_entries() {
        let id = format!("i:{ID}");
        let mut index = Index::default();
        let other = format!("ZeroAIMemory: Live [discovery] c:{ID}");
        let partial = format!("ZeroAIMemory: Keep [discovery] {id}B");
        let primary = format!("ZeroAIMemory: Old [discovery] {id}");
        let tagged = format!("ZeroAIMemory: файл a.txt: Outdated [insight·возможно устарело] {id}");
        let expected = format!("ZeroAIMemory: [stale file reference] {id}");
        let mut text = format!("{primary}\r\n{tagged}\n{other}\n{partial}");
        index.guard_recall(&mut text);
        assert_eq!(text, format!("{primary}\r\n{expected}\n{other}\n{partial}"));
        index.replace_files(&json!({"refs":[{"path":"b.txt","items":[
            {"id":id,"title":"Hidden title","state":"stale"}
        ]}]}));
        index.guard_recall(&mut text);
        index.guard_recall(&mut text);
        assert_eq!(
            text,
            format!("{expected}\r\n{expected}\n{other}\n{partial}")
        );
    }

    #[test]
    fn file_version_requires_a_shown_unambiguous_file_reference() {
        let mut idx = Index::default();
        let id = format!("i:{ID}");
        let item = json!({"title":"value","state":"ok","id":id});
        let hash = "b".repeat(64);
        let project = Path::new("workspace");
        let run = za_protocol::RunId::new();
        let shown = BTreeSet::from([id.clone()]);
        let calls = [
            ("read", "src/data"),
            ("read", "src/data"),
            ("read", "../src/data"),
        ];
        idx.replace_files(&json!({"refs":[{"path":"src/data","hash":hash,"items":[item]}]}));
        let checks = idx.read_checks(run, project, &calls, &shown);
        assert_eq!(checks.len(), 1);
        let target = project.join("src").join("data");
        assert_eq!(checks[0].target, za_core::read_target(&target));
        assert_eq!(checks[0].basis, za_core::read_basis(run, &target, &hash));
        assert_eq!(checks[0].reference, id);
        assert!(
            idx.read_checks(run, project, &calls, &BTreeSet::new())
                .is_empty()
        );
        assert!(
            idx.read_checks(
                run,
                project,
                &[("edit", "src/data"), ("read", "../src/data")],
                &shown
            )
            .is_empty()
        );
        for row in [
            json!({"path":"src/data","hash":hash,"items":[item,item]}),
            json!({"path":"src/data","items":[item]}),
            json!({"path":"src/data","hash":"invalid","items":[item]}),
            json!({"path":"src/data","hash":hash,"items":[{"title":"t","id":id,"state":"stale"}]}),
            json!({"path":"src/data","hash":hash,"items":[{"title":"t","id":id,"state":"ok","symbol":"f"}]}),
        ] {
            idx.replace_files(&json!({"refs":[row]}));
            assert!(idx.read_checks(run, project, &calls, &shown).is_empty());
        }
    }

    #[test]
    fn exact_file_paths_and_stale_symbols() {
        let id = format!("i:{ID}");
        let mut index = Index::default();
        let item = json!({"title":"Read\nthis","state":"stale","symbol":"Entry::new","id":id});
        index.replace_files(&json!({"refs":[
            {"path":"../outside","items":[item]},
            {"path":"src/a[1].rs","items":[item, item]}
        ]}));
        assert_eq!(index.0.len(), 2);
        let test = |tool, arg| index.before(Path::new("."), &[(tool, arg)], &BTreeSet::new(), 200);
        assert_eq!(
            test("edit", "src/a[1].rs"),
            format!("{id} [stale file reference] src/a[1].rs")
        );
        assert_eq!(
            test("multi_edit", "SRC/a[1].rs").contains(ID),
            cfg!(windows)
        );
        assert_eq!(test("read", "src/a[1].rs"), test("edit", "src/a[1].rs"));
        assert!(test("read", "../src/a[1].rs").is_empty());
        assert!(test("edit", "src/a1.rs").is_empty());
        assert!(test("edit", "../outside").is_empty());
        assert!(
            index
                .before(
                    Path::new("."),
                    &[("edit", "src/a[1].rs")],
                    &BTreeSet::from([id]),
                    200
                )
                .is_empty()
        );
    }

    #[test]
    fn stale_owner_cannot_reappear_through_another_file_or_keyword() {
        let mut index = Index::from_response(&json!({"triggers":[row("keyword", "setup")]}));
        let id = format!("i:{ID}");
        let refs = json!({"refs":[
            {"path":"lib.rs","items":[{"id":id,"title":"OLD","state":"ok"}]},
            {"path":"doc.txt","items":[{"id":id,"title":"OLD","state":"stale"}]}
        ]});
        index.replace_files(&refs);
        let empty = BTreeSet::new();
        let prompt = json!({"prompt":"setup"});
        assert_eq!(
            index.before(Path::new("."), &[("read", "lib.rs")], &empty, 200),
            format!("{id} [stale file reference] lib.rs")
        );
        assert_eq!(
            index.supplement(&prompt, &empty, 200),
            format!("{id} [stale file reference]")
        );
        index.clear_files();
        assert_eq!(
            index.supplement(&prompt, &empty, 200),
            format!("{id} Проверить сборку")
        );
    }

    #[test]
    fn read_glob_respects_scope_and_deduplicates_before_later_edits() {
        let mut r = row("file_glob", "src/**/*.rs");
        r["tools"] = json!(["Read"]);
        let index = Index::from_response(&json!({"triggers":[r]}));
        let query = |tool, arg, shown: &BTreeSet<String>| {
            index.before(Path::new("."), &[(tool, arg)], shown, 100)
        };
        let empty = BTreeSet::new();
        assert!(query("read", "src/lib.rs", &empty).contains(ID));
        assert!(query("read", "src/../other.rs", &empty).is_empty());
        assert!(query("edit", "src/lib.rs", &empty).is_empty());
        assert!(query("read", "src/lib.rs", &BTreeSet::from([format!("i:{ID}")])).is_empty());
    }

    #[test]
    fn file_index_has_priority_and_can_be_invalidated_separately() {
        let mut index = Index::from_response(&json!({"triggers":[row("file_glob", "*.rs")]}));
        let item =
            |prefix, state| json!({"title":"entry","id":format!("{prefix}:{ID}"),"state":state});
        index.replace_files(
            &json!({"refs":[{"path":"lib.rs","items":[item("r","ok"),item("v","ok"),
            item("k","other"), item("bad","ok"), item("i","ok")]}]}),
        );
        let edit =
            |i: &Index| i.before(Path::new("."), &[("edit", "lib.rs")], &BTreeSet::new(), 200);
        assert_eq!(edit(&index), format!("i:{ID} [file] lib.rs — entry"));
        index.replace_files(&Value::Null);
        assert_eq!(edit(&index), format!("i:{ID} Проверить сборку"));
    }

    #[test]
    fn scoped_paths_and_tools() {
        let mut r = row("file_glob", "src/**/*.rs");
        r["tools"] = json!(["MultiEdit"]);
        let index = Index::from_response(&json!({"triggers":[r]}));
        let root = std::env::current_dir().unwrap();
        let matches = |tool, file: &str| {
            !index
                .before(&root, &[(tool, file)], &BTreeSet::new(), 100)
                .is_empty()
        };
        assert!(matches("multi_edit", r".\src\a\..\b.rs"));
        assert!(matches(
            "multi_edit",
            root.join("src/a.rs").to_str().unwrap()
        ));
        assert!(!matches("edit", "src/b.rs"));
        assert!(!matches("multi_edit", "../src/b.rs"));
        assert!(!matches("multi_edit", "src/../../src/b.rs"));
        assert!(!matches("bash", "src/b.rs"));
        assert_eq!(matches("multi_edit", "SRC/B.RS"), cfg!(windows));
    }

    #[test]
    fn invalid_rows_do_not_disable_siblings_or_widen_scope() {
        let mut r = row("command_regex", "cargo");
        r["tools"] = json!([]);
        let index = Index::from_response(&json!({"triggers":[r, "bad", row("error_regex","("),
            row("keyword","  "),row("command_regex",r"cargo\s+test"),row("file_glob","[")]}));
        let root = Path::new(".");
        let run = |cmd: &str| index.before(root, &[("bash", cmd)], &BTreeSet::new(), 100);
        assert!(run("cargo build").is_empty());
        assert!(run("cargo   test").contains(ID));
        assert!(run(&format!("{}cargo test", "я".repeat(33_000))).is_empty());
    }

    #[test]
    fn no_partial_word_or_cross_event_match() {
        let index = Index::from_response(
            &json!({"triggers":[row("keyword","Ёж синий"),row("error_regex","broken")] }),
        );
        let hint = |body| index.supplement(&body, &BTreeSet::new(), 100);
        assert!(hint(json!({"prompt":"«еж  \n СИНИЙ»"})).contains(ID));
        for text in ["еж синий_2", "ёж синийка", "чертёж синий", "broken"]
        {
            assert!(hint(json!({"prompt":text})).is_empty());
        }
        assert!(hint(json!({"error":"ёж синий"})).is_empty());
        assert!(hint(json!({"error":"broken"})).contains(ID));
    }

    #[test]
    fn once_per_entry_budget_and_new_epoch() {
        let r = row("command_regex", "make");
        let index = Index::from_response(&json!({"triggers":[r,r]}));
        let mut seen = BTreeSet::new();
        let hint = |shown: &BTreeSet<String>, budget| {
            index.before(Path::new("."), &[("bash", "make")], shown, budget)
        };
        assert!(hint(&seen, 8).is_empty());
        let text = hint(&seen, 12);
        assert!(text.len() <= 48 && text.ends_with("..."));
        assert_eq!(text.matches(ID).count(), 1);
        seen.insert(format!("i:{ID}"));
        assert!(hint(&seen, 100).is_empty());
        seen.clear();
        assert!(hint(&seen, 100).contains("Проверить сборку"));
    }
}
