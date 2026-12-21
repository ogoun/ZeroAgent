//! Локальная подборка S6. Пользователь выбирает один JSONL. Содержимое строк
//! никогда не становится путём, инструкцией модели или сообщением в шине.
use super::copy;
use super::files;
use crate::secret::StoreSecrets;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;
use za_core::paths::Roots;
use za_protocol::{Actor, EffectKey, EventKind, NewEvent, RunId, RunRole, RunStatus, Seq};
use za_secrets::SecretMasker;
use za_store::{
    NewRun, ProjectStore, StoreError,
    bus::{Mailbox, READ_BATCH, WorkState},
};

fn usage() -> &'static str {
    copy(
        "Enter /articles [--step] FILE.jsonl | PHRASE or /articles --next ID [--skip 105,120-130] FILE.jsonl | PHRASE.",
        "Введите /articles [--step] ФАЙЛ.jsonl | ФРАЗА или /articles --next ID [--skip 105,120-130] ФАЙЛ.jsonl | ФРАЗА.",
    )
}
fn invalid_skip() -> &'static str {
    copy(
        "List the remaining article numbers without duplicates, for example --skip 105,120-130.",
        "Укажите номера оставшихся статей без повторов, например --skip 105,120-130.",
    )
}
fn invalid() -> &'static str {
    copy(
        "Use a JSONL file with 1–200 articles. Each line must contain an object with a nonempty text field.",
        "Нужен файл JSONL с 1–200 статьями. В каждой строке объект с непустым текстовым полем text.",
    )
}
fn changed() -> &'static str {
    copy(
        "The collection or queue state has changed. Check the file and run ID.",
        "Состав подборки или состояние очереди изменились. Проверьте файл и номер запуска.",
    )
}
fn failed() -> &'static str {
    copy(
        "Could not process the article queue. Check /progress.",
        "Не удалось обработать очередь статей. Проверьте /progress.",
    )
}
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Article {
    text: String,
}

struct Source {
    key: String,
    texts: Vec<String>,
}

impl Source {
    fn parse(path: &str, text: &str) -> Result<Self> {
        let mut texts = vec![];
        for line in text.trim_start_matches('\u{feff}').lines() {
            if texts.len() == 200 {
                return Err(invalid());
            }
            let article: Article = serde_json::from_str(line).map_err(|_| invalid())?;
            if article.text.trim().is_empty() || article.text.contains('\0') {
                return Err(invalid());
            }
            texts.push(article.text.to_lowercase());
        }
        if texts.is_empty() {
            return Err(invalid());
        }
        let mut h = blake3::Hasher::new();
        h.update(path.as_bytes())
            .update(&[0])
            .update(text.as_bytes());
        Ok(Self {
            key: h.finalize().to_hex().to_string(),
            texts,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    articles_v1: String,
    query_hash: String,
    revision: u32,
    workers: Vec<RunId>,
    items: Vec<Seq>,
    // В порядке строк, без снятых заданий. Номера статей начинаются с единицы.
    scores: Vec<(u32, usize)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    skipped: BTreeSet<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_query: Option<String>,
}

fn skipped_rows(list: &str, total: usize) -> Result<BTreeSet<usize>> {
    let mut skipped = BTreeSet::new();
    let number = |s: &str| {
        if s.starts_with('0') || !s.bytes().all(|c| c.is_ascii_digit()) {
            return Err(invalid_skip());
        }
        s.parse::<usize>().map_err(|_| invalid_skip())
    };
    for token in list.split(',') {
        let (a, b) = token.split_once('-').unwrap_or((token, token));
        let (first, last) = (number(a)?, number(b)?);
        if first <= 100
            || first > last
            || last > total
            || !(first..=last).all(|n| skipped.insert(n))
        {
            return Err(invalid_skip());
        }
    }
    Ok(skipped)
}

impl Plan {
    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.items.len()).filter(|i| !self.skipped.contains(&(i + 1)))
    }
}

struct Board<'a> {
    db: &'a ProjectStore,
    project: String,
    mask: Arc<SecretMasker>,
}

impl Board<'_> {
    fn mailbox(&self, id: RunId) -> Mailbox {
        let mask = self.mask.clone();
        self.db
            .mailbox(id, move |text| mask.mask(text).into_owned())
    }
    async fn create(&self, parent: Option<RunId>) -> std::result::Result<RunId, StoreError> {
        let id = RunId::new();
        self.db
            .create_run(NewRun {
                id,
                parent_id: parent,
                role: if parent.is_some() {
                    RunRole::Worker
                } else {
                    RunRole::Orchestrator
                },
                model_profile: None,
                project_id: self.project.clone(),
            })
            .await?;
        self.db.set_status(id, RunStatus::Running, 0).await?;
        Ok(id)
    }
    async fn start(
        &self,
        path: &str,
        source: &Source,
        query_hash: String,
    ) -> std::result::Result<(RunId, Plan), StoreError> {
        let id = self.create(None).await?;
        let owner = self.mailbox(id);
        let mut plan = Plan {
            articles_v1: source.key.clone(),
            query_hash,
            revision: 1,
            items: vec![],
            workers: vec![],
            scores: vec![],
            skipped: BTreeSet::new(),
            previous_query: None,
        };
        // Up to 25 proposals per worker. The normal bus rate limit still applies.
        for _ in 0..source.texts.len().div_ceil(25) {
            plan.workers.push(self.create(Some(id)).await?);
        }
        for from in (0..source.texts.len()).step_by(READ_BATCH) {
            let proposals = (from..(from + READ_BATCH).min(source.texts.len()))
                .map(|i| {
                    let worker = plan.workers[i % plan.workers.len()];
                    (
                        self.mailbox(worker),
                        EffectKey::derive(worker, i as u64, 1),
                        format!("article {}", i + 1),
                    )
                })
                .collect();
            plan.items
                .extend(owner.approve_reads(proposals, path.to_owned()).await?);
        }
        Ok((id, plan))
    }
    async fn resume(
        &self,
        id: RunId,
        source: &Source,
        query_hash: String,
        skipped: BTreeSet<usize>,
    ) -> Result<Plan> {
        let root = self
            .db
            .get_run(id)
            .await
            .map_err(|_| failed())?
            .ok_or(changed())?;
        if root.role != RunRole::Orchestrator
            || root.root_id != id
            || root.status != RunStatus::Paused
        {
            return Err(changed());
        }
        let (_, state) = self
            .db
            .latest_snapshot(id)
            .await
            .map_err(|_| failed())?
            .ok_or(changed())?;
        let mut plan: Plan = serde_json::from_value(state).map_err(|_| changed())?;
        if plan.articles_v1 != source.key
            || plan.items.len() != source.texts.len()
            || plan.workers.len() != plan.items.len().div_ceil(25)
            || plan.scores.len() != 100
            || plan.scores.iter().any(|(version, _)| *version != 1)
            || !plan.skipped.is_empty()
            || plan.previous_query.is_some()
            || plan.items.len() <= 100
            || plan.revision != 1
            || !plan.items.windows(2).all(|p| p[0] < p[1])
        {
            return Err(changed());
        }
        let previous = blake3::Hash::from_hex(&plan.query_hash).map_err(|_| changed())?;
        let next = blake3::Hash::from_hex(&query_hash).map_err(|_| changed())?;
        let mut current = Vec::with_capacity(plan.items.len());
        let owner = self.mailbox(id);
        for (i, &item) in plan.items.iter().enumerate() {
            let expected = if i < plan.scores.len() {
                WorkState::Done
            } else {
                WorkState::Ready
            };
            let work = owner.work_item(item).await.map_err(|_| changed())?;
            if work.state != expected {
                return Err(changed());
            }
            current.push(work);
        }
        let mut workers = vec![];
        for &child in &plan.workers {
            let w = self
                .db
                .get_run(child)
                .await
                .map_err(|_| failed())?
                .ok_or(changed())?;
            if w.parent_id != Some(id)
                || w.role != RunRole::Worker
                || w.status != RunStatus::Paused
                || workers.iter().any(|&(other, _)| other == child)
            {
                return Err(changed());
            }
            workers.push((child, w.generation));
        }
        self.db
            .set_status(id, RunStatus::Running, root.generation)
            .await
            .map_err(|_| changed())?;
        if next != previous || !skipped.is_empty() {
            let removed = skipped.iter().map(|n| plan.items[n - 1]).collect();
            if owner
                .revise_read_plan(current, removed, previous, next, plan.revision)
                .await
                .is_err()
            {
                self.db
                    .set_status(id, RunStatus::Paused, root.generation + 1)
                    .await
                    .map_err(|_| failed())?;
                return Err(changed());
            }
            plan.skipped = skipped;
            plan.previous_query = Some(std::mem::replace(&mut plan.query_hash, query_hash));
            plan.revision += 1;
        }
        for (child, generation) in workers {
            self.db
                .set_status(child, RunStatus::Running, generation)
                .await
                .map_err(|_| failed())?;
        }
        Ok(plan)
    }
}

impl Board<'_> {
    async fn process(
        &self,
        id: RunId,
        plan: &mut Plan,
        texts: Vec<String>,
        needle: &str,
        step: bool,
    ) -> Result<()> {
        let start = plan.scores.len();
        let selected: Vec<_> = plan.indices().collect();
        let limit = if step {
            100.min(selected.len())
        } else {
            selected.len()
        };
        let mut texts: Vec<_> = texts.into_iter().map(Some).collect();
        let owner = self.mailbox(id);
        while plan.scores.len() < limit {
            let from = plan.scores.len();
            let mut active = tokio::task::JoinSet::new();
            let group = &selected[from..limit.min(from + READ_BATCH)];
            let requests = group
                .iter()
                .zip(&plan.workers)
                .map(|(&i, &worker)| (plan.items[i], worker))
                .collect();
            let leases = owner.claim_reads(requests).await.map_err(|_| changed())?;
            for ((&i, &worker), lease) in group.iter().zip(&plan.workers).zip(leases) {
                let text = texts[i].take().ok_or(changed())?;
                let pattern = needle.to_owned();
                active.spawn_blocking(move || (i, worker, lease, text.matches(&pattern).count()));
            }
            // Keep the report in source order regardless of the order readers finish.
            let mut results = vec![];
            let mut completed = vec![];
            while let Some(task) = active.join_next().await {
                let (i, worker, lease, count) = task.map_err(|_| failed())?;
                completed.push((self.mailbox(worker), lease));
                results.push((i, count));
            }
            owner.finish_reads(completed).await.map_err(|_| failed())?;
            results.sort_unstable();
            plan.scores
                .extend(results.into_iter().map(|(_, n)| (plan.revision, n)));
        }
        let status = if limit < selected.len() {
            RunStatus::Paused
        } else {
            RunStatus::Done
        };
        let seq=self.db.append(NewEvent{run_id:id,parent_seq:None,actor:Actor::Runtime,
            kind:EventKind::CheckpointCreated,tainted:false,payload:serde_json::json!({
                "kind":"articles","revision":plan.revision,"from":start,"done":limit,"total":texts.len(),
                "cancelled":plan.skipped
            })}).await.map_err(|_|failed())?;
        self.db
            .save_snapshot(id, seq, serde_json::to_value(&plan).map_err(|_| failed())?)
            .await
            .map_err(|_| failed())?;
        for &run in plan.workers.iter().chain(std::iter::once(&id)) {
            let generation = self
                .db
                .get_run(run)
                .await
                .map_err(|_| failed())?
                .ok_or(changed())?
                .generation;
            self.db
                .set_status(run, status, generation)
                .await
                .map_err(|_| failed())?;
        }
        Ok(())
    }
}

fn report(id: RunId, plan: &Plan) -> String {
    let n = plan.scores.len();
    let mut out = message!(
        "Collection {id}\nProcessed {n} of {} · workers {} · plan version {}\n",
        "Подборка {id}\nРазобрано {n} из {} · исполнителей {} · версия плана {}\n",
        plan.items.len(),
        plan.workers.len(),
        plan.revision
    );
    if let Some(previous) = &plan.previous_query {
        let query = if previous == &plan.query_hash {
            copy("unchanged", "прежняя")
        } else {
            copy("changed", "изменена")
        };
        let _ = write_line!(
            out,
            "Plan 1 → 2 · phrase {query} · kept 100 · pending {} · cancelled {}",
            "План 1 → 2 · фраза {query} · сохранено 100 · к выполнению {} · отменено {}",
            plan.items.len() - 100 - plan.skipped.len(),
            plan.skipped.len()
        );
        if !plan.skipped.is_empty() {
            let lines = plan
                .skipped
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write_line!(out, "Skipped lines {lines}", "Сняты строки {lines}");
        }
    }
    for rev in 1..=plan.revision {
        let mut rows: Vec<_> = plan
            .indices()
            .zip(&plan.scores)
            .filter(|(_, r)| r.0 == rev)
            .collect();
        let count = rows.len();
        let Some((first, _)) = rows.first() else {
            continue;
        };
        let first = first + 1;
        let last = rows[count - 1].0 + 1;
        let gaps = if last + 1 - first == count {
            ""
        } else {
            copy(" excluding skipped lines", " без снятых")
        };
        rows.retain(|(_, score)| score.1 > 0);
        let _ = write_line!(
            out,
            "Revision {rev} · lines {first}–{last}{gaps} · matches in {} of {count}",
            "Версия {rev} · строки {first}–{last}{gaps} · совпадения в {} из {count}",
            rows.len()
        );
        if !rows.is_empty() {
            rows.sort_by_key(|(i, score)| (std::cmp::Reverse(score.1), *i));
            out.push_str(copy(
                "Review by number of matches (line × count)\n",
                "Порядок проверки по числу совпадений (строка × число)\n",
            ));
            for (i, (_, score)) in rows {
                let _ = write!(out, "{}×{score} ", i + 1);
            }
            out.push('\n');
        }
    }
    if n + plan.skipped.len() < plan.items.len() {
        let _ = write_line!(
            out,
            "Paused. Enter the same path and the original or a new phrase for the remaining articles.\n/articles --next {id} FILE.jsonl | PHRASE\nTo skip articles, add --skip after the ID followed by comma-separated line numbers.",
            "Пауза. Для остальных статей повторите путь и укажите прежнюю или новую фразу.\n/articles --next {id} ФАЙЛ.jsonl | ФРАЗА\nЧтобы снять статьи, добавьте после ID параметр --skip с номерами строк через запятую."
        );
    }
    out
}

pub(super) async fn execute(
    db: &ProjectStore,
    home: &Path,
    project: &Path,
    arg: &str,
    secrets: StoreSecrets,
) -> Result<String> {
    let (path, query) = arg.split_once('|').ok_or(usage())?;
    let (resume, step, path) = if let Some(rest) = path.strip_prefix("--next ") {
        let (id, file) = rest.trim().split_once(' ').ok_or(usage())?;
        (
            Some(RunId(id.parse().map_err(|_| usage())?)),
            false,
            file.trim(),
        )
    } else if let Some(file) = path.strip_prefix("--step ") {
        (None, true, file.trim())
    } else {
        (None, false, path.trim())
    };
    let (skip, path) = match (resume, path.strip_prefix("--skip ")) {
        (Some(_), Some(rest)) => {
            let (list, file) = rest.split_once(' ').ok_or(invalid_skip())?;
            (Some(list), file.trim())
        }
        _ => (None, path),
    };
    let needle = query.trim().to_lowercase();
    let mask = Arc::new(secrets.masker());
    if !path.ends_with(".jsonl")
        || path.len() > 512
        || path.starts_with("--")
        || path.contains(['*', '?', '~', ':', '\\'])
        || path.chars().any(za_core::text::hidden_char)
        || path.split('/').any(|p| p.trim() != p || p.ends_with('.'))
        || mask.mask(path) != path
        || mask.mask(&path.to_lowercase()) != path.to_lowercase()
        || needle.is_empty()
        || needle.len() > 256
        || needle.chars().any(char::is_control)
        || mask.mask(&needle) != needle
    {
        return Err(usage());
    }
    let project_id = crate::home::project_id(project).map_err(|_| failed())?;
    let (root, home, file) = (project.to_owned(), home.to_owned(), path.to_owned());
    let source = super::localized_blocking(move || {
        let roots =
            crate::home::with_user_home(Roots::canonical(&root, &home).map_err(|_| failed())?)
                .map_err(|_| failed())?;
        let text = files::read_text(&roots, &file, &secrets, 8 * 1024 * 1024)?;
        Source::parse(&file, &text)
    })
    .await
    .map_err(|_| failed())??;
    let board = Board {
        db,
        project: project_id,
        mask,
    };
    let query_hash = blake3::hash(needle.as_bytes()).to_hex().to_string();
    let (id, mut plan) = match resume {
        Some(id) => {
            let skipped = skip
                .map(|s| skipped_rows(s, source.texts.len()))
                .transpose()?
                .unwrap_or_default();
            (id, board.resume(id, &source, query_hash, skipped).await?)
        }
        None => board
            .start(path, &source, query_hash)
            .await
            .map_err(|_| failed())?,
    };
    board
        .process(id, &mut plan, source.texts, &needle, step)
        .await?;
    Ok(report(id, &plan))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remove_only_unique_remaining_rows() {
        assert_eq!(
            skipped_rows("200,101-103", 200).unwrap(),
            BTreeSet::from([101, 102, 103, 200])
        );
        for bad in [
            "",
            "100",
            "99-102",
            "110-109",
            "105,105",
            "102-105,104",
            "-102",
            "0101",
            "101,",
            "201",
            "102-99999999999999999999",
            "101-102-103",
        ] {
            assert_eq!(skipped_rows(bad, 200), Err(invalid_skip()), "{bad}");
        }
    }

    #[test]
    fn bounded_jsonl_includes_text_only() {
        let line = "{\"text\":\"Ёж\",\"url\":\"../ignored\"}\n";
        let doc = Source::parse("a.jsonl", &line.repeat(200)).unwrap();
        assert_eq!(doc.texts.len(), 200);
        assert!(doc.texts.iter().all(|s| s == "ёж"));
        assert_ne!(
            doc.key,
            Source::parse("b.jsonl", &line.repeat(200)).unwrap().key
        );
        for bad in [
            "",
            "\n",
            "{}",
            "{\"text\":\" \"}",
            "{\"text\":1}",
            &line.repeat(201),
        ] {
            assert!(Source::parse("a.jsonl", bad).is_err());
        }
    }
}
