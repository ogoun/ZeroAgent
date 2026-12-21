//! Exact comparisons against local source snapshots. No model or network access.
use super::copy;
use super::files;
use crate::secret::StoreSecrets;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::sync::mpsc::sync_channel;
use za_core::paths::{self, Roots};
use za_core::text::hidden_char;
use za_protocol::RunId;

fn usage() -> &'static str {
    copy(
        "/study [--until N] FILE.jsonl | field [= value] | another field (1–8 distinct fields, N from 1 to 500)",
        "/study [--until N] ФАЙЛ.jsonl | поле [= значение] | ещё поле (1–8 уникальных полей, N от 1 до 500)",
    )
}
fn invalid() -> &'static str {
    copy(
        "Use 1–500 JSONL records with unique source values and a text field. Check the format and size, and remove any secrets.",
        "Нужно 1–500 записей JSONL с уникальным source и полем text. Проверьте формат, размеры и отсутствие секретов.",
    )
}
fn failed() -> &'static str {
    copy(
        "The study could not finish. Check access to the working directory.",
        "Исследование не завершено. Проверьте доступ к рабочему каталогу.",
    )
}
fn limit() -> &'static str {
    copy(
        "Too many matches or the value is too long. Each source allows up to 8 values of 256 bytes per field.",
        "Слишком много совпадений или слишком длинное значение. Допускается до 8 значений по 256 байт на поле в источнике.",
    )
}
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    source: String,
    text: String,
}

struct Question<'a> {
    field: &'a str,
    expected: Option<&'a str>,
}

struct Plan<'a> {
    path: &'a str,
    until: usize,
    questions: Vec<Question<'a>>,
}

fn valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.chars().any(hidden_char)
        && !value.contains("://")
        && !value.to_ascii_lowercase().contains("www.")
}

fn parse(arg: &str) -> Result<Plan<'_>> {
    let (path, rest) = arg.split_once('|').ok_or(usage())?;
    let (until, path) = match path.trim().strip_prefix("--until ") {
        Some(args) => {
            let (n, file) = args.split_once(' ').ok_or(usage())?;
            (
                n.parse::<usize>()
                    .ok()
                    .filter(|n| (1..=500).contains(n))
                    .ok_or(usage())?,
                file.trim(),
            )
        }
        None => (usize::MAX, path.trim()),
    };
    if !path.ends_with(".jsonl")
        || path.starts_with("--")
        || path.len() > 512
        || path.contains(['*', '?', '~', ':', '\\'])
        || path.chars().any(hidden_char)
        || path.split('/').any(|p| p.trim() != p || p.ends_with('.'))
    {
        return Err(usage());
    }
    let mut fields = BTreeSet::new();
    let mut questions = Vec::new();
    for spec in rest.split('|') {
        let (field, expected) = match spec.split_once('=') {
            Some((field, value)) => (field.trim(), Some(value.trim())),
            None => (spec.trim(), None),
        };
        if !valid(field)
            || field.contains(':')
            || expected.is_some_and(|s| !valid(s))
            || questions.len() == 8
            || !fields.insert(field)
        {
            return Err(usage());
        }
        questions.push(Question { field, expected });
    }
    Ok(Plan {
        path,
        until,
        questions,
    })
}

fn sources(input: &str, secrets: &StoreSecrets) -> Result<Vec<Source>> {
    let mask = secrets.masker();
    let filter = secrets.checkpoint_filter();
    let mut ids = BTreeSet::new();
    let mut rows = Vec::new();
    for line in input.lines() {
        let row: Source = serde_json::from_str(line).map_err(|_| invalid())?;
        if rows.len() == 500
            || row.source.is_empty()
            || row.source.len() > 64
            || !row
                .source
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !ids.insert(row.source.clone())
            || row.text.trim().is_empty()
            || row.text.lines().any(|l| l.chars().any(hidden_char))
            || [&row.source, &row.text]
                .iter()
                .any(|v| filter.matches(v.as_bytes()) || mask.mask(v) != v.as_str())
        {
            return Err(invalid());
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(invalid());
    }
    Ok(rows)
}

#[derive(Serialize)]
struct Finding<'a> {
    line: usize,
    value: &'a str,
    quote: &'a str,
}

fn extract<'a>(row: &'a Source, field: &str) -> Result<Vec<Finding<'a>>> {
    let mut found = Vec::new();
    for (i, quote) in row.text.lines().enumerate() {
        let Some((key, value)) = quote.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if key.trim() != field || value.is_empty() {
            continue;
        }
        if value.contains("://") || value.to_ascii_lowercase().contains("www.") {
            return Err(copy(
                "This field contains a URL. Links require web source verification.",
                "Поле содержит адрес. Для ссылок нужна проверка веб-источников.",
            ));
        }
        if found.len() == 8 || !valid(value) || quote.len() > 1024 {
            return Err(limit());
        }
        found.push(Finding {
            line: i + 1,
            value,
            quote,
        });
    }
    Ok(found)
}

#[derive(Clone)]
struct Citation<'a> {
    source: &'a str,
    line: usize,
    quote: &'a str,
}

impl std::fmt::Display for Citation<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "[{}#{}]", self.source, self.line)
    }
}

type Evidence<'a> = BTreeMap<&'a str, Vec<Citation<'a>>>;

struct Review<'a> {
    used: usize,
    facts: Vec<Evidence<'a>>,
}

// A single coordinator commits notes in corpus order. Each reader can be only
// one queued record ahead. Dropping receivers stops every reader on early exit.
fn examine<'a>(
    plan: &Plan<'_>,
    rows: &'a [Source],
    mut notes: impl std::io::Write,
) -> Result<Review<'a>> {
    std::thread::scope(|scope| {
        let mut readers = Vec::new();
        for q in &plan.questions {
            let (tx, rx) = sync_channel(1);
            std::thread::Builder::new()
                .spawn_scoped(scope, move || {
                    for row in rows {
                        if tx.send(extract(row, q.field)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|_| failed())?;
            readers.push(rx);
        }
        let mut review = Review {
            used: 0,
            facts: vec![BTreeMap::new(); readers.len()],
        };
        let mut stale = 0;
        for (i, row) in rows.iter().enumerate() {
            let mut fresh = false;
            let mut answers = BTreeMap::new();
            for ((q, rx), facts) in plan.questions.iter().zip(&readers).zip(&mut review.facts) {
                let found = rx.recv().map_err(|_| failed())??;
                for hit in &found {
                    let references = facts.entry(hit.value).or_default();
                    fresh |= references.is_empty();
                    references.push(Citation {
                        source: &row.source,
                        line: hit.line,
                        quote: hit.quote,
                    });
                }
                answers.insert(q.field, found);
            }
            let note = serde_json::json!({"row":i+1, "source":row.source, "fields":answers});
            writeln!(notes, "{note}").map_err(|_| failed())?;
            review.used += 1;
            stale = if fresh { 0 } else { stale + 1 };
            if stale >= plan.until {
                break;
            }
        }
        Ok(review)
    })
}

fn render(plan: &Plan<'_>, review: &Review<'_>, total: usize, digest: &str) -> (String, String) {
    let mut summary = message!(
        "Sources checked: {} of {total}\n",
        "Проверено источников {} из {total}\n",
        review.used
    );
    if review.used < total {
        let _ = write_line!(
            summary,
            "Stopped after {} sources with no new values. Remaining sources were excluded.",
            "Остановка после {} источников без новых значений. Остальные не учтены.",
            plan.until
        );
    }
    let mut details = String::new();
    for (q, facts) in plan.questions.iter().zip(&review.facts) {
        summary.push_str(q.field);
        if let Some(value) = q.expected {
            let state = if facts.contains_key(value) {
                copy("match found", "есть совпадение")
            } else {
                copy("unconfirmed", "не подтверждено")
            };
            let _ = write!(summary, " = {value} — {state}");
        }
        match facts.len() {
            0 => summary.push_str(copy(" · no data\n", " · нет данных\n")),
            1 => {
                let (value, refs) = facts.first_key_value().unwrap();
                let _ = writeln!(summary, " · {value} {}", refs[0]);
            }
            n => {
                let _ = write_line!(
                    summary,
                    " · conflicting values ({n})",
                    " · конфликт значений ({n})"
                );
                for (value, refs) in facts.iter().take(3) {
                    let _ = writeln!(summary, "  {value} {}", refs[0]);
                }
                if n > 3 {
                    let _ = write_line!(
                        summary,
                        "  {} more in the report.",
                        "  Ещё {} в отчёте.",
                        n - 3
                    );
                }
            }
        }
        let _ = writeln!(details, "\n{}", q.field);
        if facts.is_empty() {
            details.push_str(copy("  No data.\n", "  Нет данных.\n"));
        }
        for (value, refs) in facts {
            // Lead with one exact example. The full list can span several pages.
            let _ = writeln!(details, "  «{}» {}", refs[0].quote, refs[0]);
            let _ = write!(details, "  {value}  ");
            for (i, citation) in refs.iter().enumerate() {
                if i > 0 && i % 5 == 0 {
                    details.push_str("\n    ");
                }
                let _ = write!(details, " {citation}");
            }
            details.push('\n');
        }
    }
    let full = message!(
        "{summary}\nThis is a verbatim comparison. Matching text alone does not establish accuracy.\nReferences use [source#line in text]. See notes.jsonl for exact quotes.\nBLAKE3 of the entire input file {digest}\n{details}",
        "{summary}\nСопоставление дословное. Совпадение строки не устанавливает истинность.\nСсылки [source#номер строки в text]. Точные выдержки в notes.jsonl.\nBLAKE3 всего входного файла {digest}\n{details}"
    );
    (summary, full)
}

fn markdown(report: &str) -> String {
    let mut text = String::from(copy("# Source comparison\n\n", "# Сверка источников\n\n"));
    for line in report.lines() {
        if line.is_empty() {
            text.push('\n');
        } else {
            let _ = writeln!(text, "    {line}");
        }
    }
    text
}

fn html(report: &str) -> String {
    let safe = report
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    message!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'"><title>Source comparison</title><h1>Source comparison</h1><pre>{safe}</pre></html>"#,
        r#"<!doctype html><html lang="ru"><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'"><title>Сверка источников</title><h1>Сверка источников</h1><pre>{safe}</pre></html>"#
    )
}

fn create(dir: &Path, file: &str) -> std::io::Result<File> {
    paths::create_new_checked(&paths::ResolvedPath {
        path: dir.join(file),
        inside: true,
        protected: true,
    })
}

fn save(dir: &Path, file: &str, data: &str) -> Result<()> {
    create(dir, file)
        .and_then(|mut f| f.write_all(data.as_bytes()))
        .map_err(|_| failed())
}

fn run(home: &Path, project: &Path, arg: &str, secrets: &StoreSecrets) -> Result<String> {
    let plan = parse(arg)?;
    if secrets.masker().mask(arg) != arg {
        return Err(invalid());
    }
    let roots = crate::home::with_user_home(Roots::canonical(project, home).map_err(|_| failed())?)
        .map_err(|_| failed())?;
    let input = files::read_text(&roots, plan.path, secrets, 8 * 1024 * 1024)?;
    let rows = sources(&input, secrets)?;
    let id = RunId::new();
    let dir = paths::work_dir(&roots.project, &format!("studies/{id}")).map_err(|_| failed())?;
    let notes = create(&dir, "notes.jsonl").map_err(|_| failed())?;
    let review = examine(&plan, &rows, notes)?;
    let (summary, full) = render(
        &plan,
        &review,
        rows.len(),
        &blake3::hash(input.as_bytes()).to_hex(),
    );
    save(&dir, "report.html", &html(&full))?;
    save(&dir, "report.md", &markdown(&full))?;
    Ok(format!(
        "{summary}.zero-agent/work/studies/{id}/\nreport.md · report.html · notes.jsonl"
    ))
}

pub(super) async fn execute(
    home: &Path,
    project: &Path,
    arg: &str,
    secrets: StoreSecrets,
) -> Result<String> {
    let (home, project, arg) = (home.to_owned(), project.to_owned(), arg.to_owned());
    super::localized_blocking(move || run(&home, &project, &arg, &secrets))
        .await
        .map_err(|_| failed())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(source: &str, text: &str) -> Source {
        Source {
            source: source.into(),
            text: text.into(),
        }
    }

    #[test]
    fn exact_field_and_value_even_for_disagreement_in_one_record() {
        let plan = parse("f.jsonl | Срок = 20 | Нагрузка | Пропуск = да").unwrap();
        let data = [
            source(
                "first",
                "Срок старый: 20\nСрок: 2028\nСрок: 2029\nНагрузка: 120",
            ),
            source("second", "срок: 20\nСрок: 2028"),
        ];
        let mut notes = Vec::new();
        let review = examine(&plan, &data, &mut notes).unwrap();
        let (short, long) = render(&plan, &review, 2, "hash");
        assert!(short.contains(copy(
            "Срок = 20 — unconfirmed · conflicting values (2)",
            "Срок = 20 — не подтверждено · конфликт значений (2)"
        )));
        assert!(long.contains("2028   [first#2] [second#2]"));
        assert_eq!(long.matches("«Срок: 2028»").count(), 1);
        assert!(long.contains("«Срок: 2028» [first#2]"));
        assert!(long.contains("«Срок: 2029» [first#3]"));
        assert!(!short.contains('«'));
        assert!(markdown(&long).contains("      «Срок: 2028» [first#2]"));
        assert!(html(&long).contains("«Срок: 2029» [first#3]"));
        assert!(short.contains(copy(
            "Пропуск = да — unconfirmed · no data",
            "Пропуск = да — не подтверждено · нет данных"
        )));
        assert!(long.contains(copy(
            "\nПропуск\n  No data.\n",
            "\nПропуск\n  Нет данных.\n"
        )));
        assert!(short.contains("120 [first#4]"));
        let first: serde_json::Value =
            serde_json::from_slice(notes.split(|b| *b == b'\n').next().unwrap()).unwrap();
        assert_eq!(first["fields"]["Срок"][1]["quote"], "Срок: 2029");
    }

    #[test]
    fn early_stop_tracks_new_values_across_columns_and_drops_readers() {
        let plan = parse("--until 2 f.jsonl | a | b").unwrap();
        let rows: Vec<_> = (0..500)
            .map(|i| {
                source(
                    &format!("s{i}"),
                    match i {
                        0 | 1 => "a: 1",
                        2 => "b: 2",
                        3 | 4 => "b: 2\na: 1",
                        _ => "a: skipped",
                    },
                )
            })
            .collect();
        let mut notes = Vec::new();
        let review = examine(&plan, &rows, &mut notes).unwrap();
        assert_eq!(review.used, 5);
        assert_eq!(notes.split(|b| *b == b'\n').count(), 6);
        let (short, long) = render(&plan, &review, 500, "hash");
        assert!(short.contains(copy("5 of 500", "5 из 500")));
        assert!(!long.contains("skipped"));
    }

    #[test]
    fn reject_invalid_specs_and_ambiguous_source_data() {
        for arg in [
            "f.jsonl",
            "f.jsonl |",
            "f.jsonl|a|a = b",
            "f.jsonl|a=",
            "--until 0 f.jsonl|a",
            "--until 501 f.jsonl|a",
            "f.jsonl|a|b|c|d|e|f|g|h|i",
            "../f.jsonl|a",
            "f.jsonl|a = https://example.invalid",
        ] {
            assert!(parse(arg).is_err(), "{arg}");
        }
        let secrets = StoreSecrets::patterns_only();
        let row = r#"{"source":"s","text":"ok"}"#;
        for data in [
            "",
            r#"{"source":"../s","text":"ok"}"#,
            r#"{"source":"s","text":"\u001b"}"#,
            r#"{"source":"s","text":"x","text":"y"}"#,
            &format!("{row}\n{row}"),
        ] {
            assert!(sources(data, &secrets).is_err());
        }
        let input = (0..501)
            .map(|i| format!(r#"{{"source":"s{i}","text":"ok"}}"#))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(sources(&input, &secrets).is_err());
        assert!(extract(&source("s", "a: https://example.invalid"), "a").is_err());
        assert!(extract(&source("s", &"a: v\n".repeat(9)), "a").is_err());
    }

    #[test]
    fn reports_escape_markup_and_never_clobber_files() {
        let report = "\n</pre><img src=x>&\n~~~\n# header";
        assert!(html(report).contains("&lt;/pre&gt;&lt;img src=x&gt;&amp;"));
        assert!(markdown(report).contains("\n    ~~~\n    # header"));
        let dir = std::env::temp_dir().join(RunId::new().to_string());
        std::fs::create_dir(&dir).unwrap();
        // Windows TEMP may use an 8.3 alias. Sessions pass a resolved project root.
        let dir = Roots::boundary(&dir).unwrap().project;
        save(&dir, "report.md", "old").unwrap();
        assert!(save(&dir, "report.md", "new").is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("report.md")).unwrap(),
            "old"
        );
        std::fs::remove_file(dir.join("report.md")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
