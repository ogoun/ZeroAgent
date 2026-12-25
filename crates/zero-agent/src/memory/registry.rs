//! S8: a portable, closed set of string transformations in Knowledge.
//! Stored source is evidence only. Reconstruct the local program from a
//! strictly validated recipe and compare it byte-for-byte before use.
mod runtime;
mod versions;

use super::{MemoryMode, sync};
use crate::{
    interactive::confirm,
    run::{self, RunError},
};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path, time::Duration};
use za_memory::{Ctx, Method, ZamClient};
use za_protocol::RunMode;
use za_store::{AuditNew, ProjectStore};

type Result<T> = std::result::Result<T, RunError>;
const ENTRIES: &str = "/api/v1/spaces/knowledge/entries";
const LIMIT: Duration = Duration::from_secs(8);
const HELP: &str = r#"Утилиты строк · Python 3.12–3.14 и uv, без сети при исполнении
/utility search [слово] — найти проверенные утилиты в Knowledge
/utility publish ИМЯ trim,nonempty,unique,sort — создать, проверить и опубликовать
/utility replace ИМЯ@1.0.0 trim,sort — проверить и заменить выбранную версию
/utility run ИМЯ [" b ","a","a"] — запустить локально
Операции слева направо: trim, nonempty, unique, sort, reverse."#;
const BAD: RunError =
    RunError::Recall("проверка контракта, источника или примеров утилиты не прошла");
const INPUT: RunError = RunError::Recall("нужен JSON-массив до 1024 строк и 64 КиБ");
const ACCESS: RunError =
    RunError::Recall("не удалось проверить общий реестр Knowledge в ZeroAIMemory");
const CHANGED: RunError = RunError::Recall("изменилось доверие или подключение. Повторите команду");
const LOCK: &str = "version = 1\nrevision = 3\nrequires-python = \">=3.12, <3.15\"\n\n[options]\nexclude-newer = \"2026-11-06T00:00:00Z\"\n";
const EXAMPLE: &str = r#"[" beta ","","  ","alpha","beta","Москва","alpha"]"#;

fn sha(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in digest(&SHA256, bytes).as_ref() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Step {
    Trim,
    Nonempty,
    Unique,
    Sort,
    Reverse,
}

#[derive(Clone, Debug)]
struct Tool {
    name: String,
    steps: Vec<Step>,
    verified_at: String,
    major: u32,
    previous: Option<String>,
    origin: Option<versions::Origin>,
}

fn name_ok(name: &str) -> bool {
    (2..=40).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn parse_input(raw: &str) -> Result<Vec<String>> {
    if raw.len() > 65536 {
        return Err(INPUT);
    }
    let rows: Vec<String> = serde_json::from_str(raw).map_err(|_| INPUT)?;
    if rows.len() > 1024 {
        return Err(INPUT);
    }
    Ok(rows)
}

impl Tool {
    fn new(name: &str, steps: Vec<Step>, date: &str) -> Result<Self> {
        if !name_ok(name)
            || !(1..=12).contains(&steps.len())
            || date.len() != 10
            || date.parse::<jiff::civil::Date>().is_err()
        {
            return Err(BAD);
        }
        Ok(Self {
            name: name.into(),
            steps,
            verified_at: date.into(),
            major: 1,
            previous: None,
            origin: None,
        })
    }
    // The catalog can change while a user types. A pin detects a different
    // recipe at the same name. The usual permission checks are still required.
    fn pin(&self) -> String {
        sha(json!([
            self.name,
            self.version(),
            self.verified_at,
            self.steps,
            self.previous,
            self.origin.as_ref().map(|o| (&o.id, o.rev))
        ])
        .to_string()
        .as_bytes())
    }

    fn operations(&self) -> String {
        let ops: Vec<_> = self
            .steps
            .iter()
            .map(|s| match s {
                Step::Trim => "убрать пробелы и табуляцию по краям",
                Step::Nonempty => "удалить пустые строки",
                Step::Unique => "убрать повторы",
                Step::Sort => "сортировать по коду символов",
                Step::Reverse => "обратить порядок",
            })
            .collect();
        ops.join(", ")
    }

    fn describe(&self) -> String {
        format!(
            "{}@{} · {} · {} · Python 3.12–3.14 · Windows/Linux x64 · строки JSON → строки JSON · без записи и сети в коде утилиты",
            self.name,
            self.version(),
            self.operations(),
            json!(self.steps)
        )
    }
    fn source(&self) -> String {
        let template = include_str!("registry/strings.py.in").replace("\r\n", "\n");
        format!(
            "{}\n",
            template
                .trim_end()
                .replace("__STEPS__", &json!(self.steps).to_string())
        )
    }
    fn reference(&self, mut rows: Vec<String>) -> Vec<String> {
        for op in &self.steps {
            match op {
                Step::Trim => {
                    rows = rows
                        .into_iter()
                        .map(|s| s.trim_matches([' ', '\t']).to_owned())
                        .collect()
                }
                Step::Nonempty => rows.retain(|s| !s.is_empty()),
                Step::Unique => {
                    let mut seen = HashSet::new();
                    rows.retain(|s| seen.insert(s.clone()));
                }
                Step::Sort => rows.sort(),
                Step::Reverse => rows.reverse(),
            }
        }
        rows
    }
    fn entry(&self) -> Value {
        let source = self.source();
        let hash = sha(source.as_bytes());
        let schema = json!({"type":"array","maxItems":1024,"items":{"type":"string"}});
        let example = self.reference(parse_input(EXAMPLE).expect("static input"));
        let tool = json!({
            "name":self.name,"version":self.version(),"summary":self.describe(),
            "language":"python","language_version":">=3.12,<3.15","entrypoint":"main.py",
            "input_schema":schema,"output_schema":schema,"effects":[],"network":false,
            "deps_lock":format!("sha256:{}",sha(LOCK.as_bytes())),
            "platforms":["windows-x64","linux-x64"],"tests":"examples.json","sha256":hash,
            "verified_at":self.verified_at,"status":"active","supersedes":self.previous,
            "eol":{"language":null,"os":null,"protocols":[]}
        });
        let tests = json!([{"input":parse_input(EXAMPLE).expect("static input"),"output":example},{"input":[],"output":[]}]);
        let body = format!(
            "{}\n\nexamples.json\n{}\n\nmain.py\n{}\nmain.py.lock\n{}",
            self.describe(),
            tests,
            source,
            LOCK
        );
        json!({"kind":"insight","scope":"global","certainty":"theorem",
            "title":format!("Утилита {} — операции со списком строк",self.name),
            "body":body,"tags":["tool",format!("tool:{}",self.name)],
            "triggers":[{"type":"keyword","pattern":self.name}],
            "data":{"kind":"pattern","tool":tool,"recipe":self.steps,"examples":tests,
                "evidence":{"checked":format!("main.py SHA-256 {hash}"),"method":"uv run --offline --locked и независимая проверка на Rust","result":"Два примера прошли, выход совпал с эталоном"}}})
    }
    fn from_entry(row: &Value) -> Result<Self> {
        if row["status"] != "active" || !row["superseded_by_id"].is_null() {
            return Err(BAD);
        }
        Self::validated(row)
    }

    fn validated(row: &Value) -> Result<Self> {
        let data = &row["data"];
        let contract = &data["tool"];
        let mut tool = Self::new(
            contract["name"].as_str().ok_or(BAD)?,
            serde_json::from_value(data["recipe"].clone()).map_err(|_| BAD)?,
            contract["verified_at"].as_str().ok_or(BAD)?,
        )?;
        tool.load_version(row)?;
        let expected = tool.entry();
        if row["kind"] != "insight"
            || data["kind"] != "pattern"
            || expected["data"]["tool"] != *contract
            || expected["data"]["examples"] != data["examples"]
            || expected["data"]["evidence"] != data["evidence"]
            || row["body"].as_str().map(str::trim_end)
                != expected["body"].as_str().map(str::trim_end)
            || !row["tags"].as_array().is_some_and(|tags| {
                tags.contains(&json!("tool"))
                    && tags.contains(&json!(format!("tool:{}", tool.name)))
            })
        {
            return Err(BAD);
        }
        Ok(tool)
    }
}

async fn binding(home: &Path, project: &Path) -> Result<(String, String)> {
    let (b, set) = sync::writable(home, project).await?;
    Ok((b.solution.ok_or(ACCESS)?, set.hash()))
}

async fn client_for(home: &Path, id: &str, publish: bool) -> Result<ZamClient> {
    if publish {
        return sync::checked_client(home, id).await;
    }
    let client = super::setup::client(home)?;
    if !client.has_token() {
        return Err(ACCESS);
    }
    let status = za_memory::status(&client, Some(id)).await;
    if !matches!(status.token, za_memory::TokenState::Accepted)
        || !matches!(status.solution,za_memory::SolutionState::Bound{access,..} if matches!(access.as_str(),"rw"|"ro"))
    {
        return Err(ACCESS);
    }
    Ok(client)
}

async fn catalog(client: &ZamClient) -> Result<Vec<Tool>> {
    let base = format!("{ENTRIES}?kind=insight&data_kind=pattern&status=active&tag=tool&limit=100");
    let mut path = base.clone();
    let mut cursors = HashSet::new();
    let mut seen = HashSet::new();
    let mut tools = Vec::new();
    let deadline = tokio::time::Instant::now() + LIMIT;
    loop {
        let feed =
            tokio::time::timeout_at(deadline, client.get_json(&path, &Ctx::default(), LIMIT))
                .await
                .map_err(|_| ACCESS)?
                .map_err(|_| ACCESS)?;
        for row in feed["items"].as_array().ok_or(ACCESS)? {
            if row["data"].get("recipe").is_none() && row["data"].get("tool").is_none() {
                continue;
            }
            let tool = Tool::from_entry(row)?;
            if !seen.insert(tool.name.clone()) {
                return Err(BAD);
            }
            tools.push(tool);
        }
        let Some(next) = feed.get("next_cursor") else {
            return Err(ACCESS);
        };
        if next.is_null() {
            return Ok(tools);
        }
        let token = next.as_str().ok_or(ACCESS)?;
        if token.is_empty()
            || token.len() > 4096
            || cursors.len() >= 99
            || !cursors.insert(token.to_owned())
        {
            return Err(RunError::Recall(
                "не удалось прочитать весь каталог. Публикация остановлена",
            ));
        }
        let escaped: String = url::form_urlencoded::byte_serialize(token.as_bytes()).collect();
        path = format!("{base}&cursor={escaped}");
    }
}

/// Only descriptions rebuilt from recipes that passed the same checks as /utility search.
pub(crate) async fn descriptions(client: &ZamClient) -> Result<Vec<String>> {
    Ok(catalog(client).await?.iter().map(Tool::describe).collect())
}

pub(crate) async fn project_list(
    home: &Path,
    project: &Path,
    history: Option<&str>,
    reader: Option<&ProjectStore>,
) -> Result<Value> {
    let current = async || -> Result<(String, String)> {
        let (b, set) = sync::writable_with_reader(home, project, reader).await?;
        Ok((b.solution.ok_or(ACCESS)?, set.hash()))
    };
    let identity = current().await?;
    let client = client_for(home, &identity.0, false).await?;
    let tools = catalog(&client).await?;
    let data = if let Some(pin) = history {
        let active = tools.into_iter().find(|t| t.pin() == pin).ok_or(CHANGED)?;
        versions::history(&client, active).await?
    } else {
        let rows: Vec<_> = tools.iter().take(100).map(Tool::card).collect();
        json!({"rows":rows,"more":tools.len()>100})
    };
    if current().await? != identity {
        return Err(CHANGED);
    }
    Ok(data)
}

async fn record(store: &ProjectStore, action: &str, tool: &Tool, passed: bool) -> Result<()> {
    let payload = json!({
        "sha256":sha(tool.source().as_bytes()),"ok":passed,
        "script_network":false,"script_effects":[],
        "knowledge_write":action=="publish"
    });
    store
        .append_audit(AuditNew {
            action: format!("utility.{action}"),
            actor: "user".into(),
            target: format!("{}@{}", tool.name, tool.version()),
            payload,
        })
        .await?;
    Ok(())
}

pub(crate) async fn execute(
    home: &Path,
    project: &Path,
    args: &str,
    memory: MemoryMode,
    mode: RunMode,
) -> Result<String> {
    if args.is_empty() {
        return Ok(HELP.into());
    }
    let (verb, rest) = args.split_once(' ').unwrap_or((args, ""));
    let replace = verb == "replace";
    let publish = verb == "publish" || replace;
    if !matches!(verb, "search" | "publish" | "run" | "replace") {
        return Ok(HELP.into());
    }
    if !matches!(memory, MemoryMode::Read | MemoryMode::Full)
        || (publish && memory != MemoryMode::Full)
    {
        return Err(RunError::Recall(
            "для поиска и запуска включите /memory read, для публикации — /memory full",
        ));
    }
    if verb != "search" && matches!(mode, RunMode::ReadOnly | RunMode::Plan) {
        return Err(RunError::Recall(
            "создание и запуск утилит недоступны в режиме чтения или планирования",
        ));
    }
    let identity = binding(home, project).await?;
    let client = client_for(home, &identity.0, publish).await?;
    let tools = catalog(&client).await?;
    if verb == "search" {
        let q = rest.trim().to_lowercase();
        let found: Vec<_> = tools
            .iter()
            .map(Tool::describe)
            .filter(|s| s.to_lowercase().contains(&q))
            .collect();
        return Ok(if found.is_empty() {
            "Подходящих утилит в Knowledge нет.".into()
        } else {
            found.join("\n")
        });
    }
    let (name, raw) = rest.trim().split_once(' ').ok_or(RunError::Recall(HELP))?;
    let (name, pin) = match name.split_once('@') {
        Some((base, pin)) if !publish || replace => (base, Some(pin)),
        _ => (name, None),
    };
    if !name_ok(name) {
        return Err(RunError::Recall(
            "имя от 2 до 40 символов, латинская буква в начале, затем строчные латинские буквы, цифры и дефис",
        ));
    }
    let prior = if replace {
        Some(
            tools
                .iter()
                .find(|t| t.name == name && pin.is_some_and(|p| p == t.pin() || p == t.version()))
                .ok_or(RunError::Recall(
                    "проверьте текущую версию командой /utility search и укажите ИМЯ@ВЕРСИЯ",
                ))?,
        )
    } else {
        None
    };
    let (tool, input) = if publish {
        let steps = raw
            .split(',')
            .map(|s| serde_json::from_value(json!(s.trim())).map_err(|_| RunError::Recall(HELP)))
            .collect::<Result<Vec<Step>>>()?;
        let date = jiff::Timestamp::now()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .date()
            .to_string();
        let mut tool = Tool::new(name, steps, &date)?;
        if let Some(other) = tools
            .iter()
            .find(|t| (!replace && t.name == name) || t.steps == tool.steps)
        {
            return Ok(format!(
                "В Knowledge уже есть утилита. {}\nПубликации не было.",
                other.describe()
            ));
        }
        if let Some(old) = prior {
            tool.replace(old)?;
        }
        (tool, None)
    } else {
        let tool = tools
            .iter()
            .find(|t| t.name == name)
            .cloned()
            .ok_or(RunError::Recall("утилита не найдена в Knowledge"))?;
        if pin.is_some_and(|p| p != tool.pin()) {
            return Err(RunError::Recall(
                "описание утилиты изменилось. Откройте реестр заново",
            ));
        }
        (tool, Some(parse_input(raw)?))
    };
    let goal = if let Some(old) = prior {
        eprintln!("Предыдущая версия · {}", old.describe());
        "Проверить два примера и заменить действующую утилиту во всех проектах с этой общей памятью? Предыдущая версия останется в истории."
    } else if publish {
        "Проверить два примера и опубликовать сгенерированный код, контракт и примеры в общей памяти Knowledge?"
    } else {
        "Сохранить проверенную копию в .zero-agent/work/tools и запустить локально? Вход останется на компьютере."
    };
    eprintln!(
        "{}\nSHA-256 {}",
        tool.describe(),
        sha(tool.source().as_bytes())
    );
    if confirm(goal)? != Some(true) {
        return Ok("Отменено.".into());
    }
    if identity != binding(home, project).await? {
        return Err(CHANGED);
    }
    let current = client_for(home, &identity.0, publish).await?;
    if current.base() != client.base() {
        return Err(CHANGED);
    }
    let latest = catalog(&current).await?;
    let current_tool = latest.iter().find(|t| t.name == name);
    let unchanged = if publish {
        !latest.iter().any(|t| t.steps == tool.steps)
            && current_tool.map(Tool::pin) == prior.map(Tool::pin)
    } else {
        current_tool.is_some_and(|t| t.pin() == tool.pin())
    };
    if !unchanged {
        return Err(CHANGED);
    }
    // A read-only binding check takes a journal lock too. Keep this writer
    // only for local execution, never across confirmation or a second check.
    let store = run::open_existing(home, project).await?;
    record(&store, "approved", &tool, true).await?;
    let result = runtime::verify(home, project, &tool, input).await;
    record(&store, "verify", &tool, result.is_ok()).await?;
    drop(store);
    let output = result?;
    if publish {
        if identity != binding(home, project).await? {
            return Err(CHANGED);
        }
        let checked = client_for(home, &identity.0, true).await?;
        if checked.base() != current.base() {
            return Err(CHANGED);
        }
        let confirmed = versions::publish(&checked, &tool, prior).await?;
        let store = run::open_existing(home, project).await?;
        record(&store, "publish", &tool, confirmed).await?;
        if !confirmed {
            return Err(RunError::Recall(
                "публикация не подтверждена. Проверьте /utility search",
            ));
        }
        return Ok(format!(
            "Опубликовано в Knowledge · {}@{} · примеры 2/2",
            tool.name,
            tool.version()
        ));
    }
    Ok(format!(
        "Результат {}@{} · примеры 2/2\n{output}",
        tool.name,
        tool.version()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Tool {
        Tool::new(
            "tidy",
            vec![
                Step::Trim,
                Step::Nonempty,
                Step::Unique,
                Step::Sort,
                Step::Reverse,
            ],
            "2026-12-19",
        )
        .unwrap()
    }

    #[test]
    fn selection_is_bound_to_recipe_name_and_verification() {
        let tool = example();
        let pin = tool.pin();
        assert_eq!(example().pin(), pin);
        let mut changed = tool.clone();
        changed.steps.reverse();
        assert_ne!(changed.pin(), pin);
        let mut changed = tool.clone();
        changed.verified_at = "2026-12-20".into();
        assert_ne!(changed.pin(), pin);
        let mut renamed = tool;
        renamed.name = "other".into();
        assert_ne!(renamed.pin(), pin);
    }

    #[test]
    fn receipt_and_program_are_reconstructed() {
        let tool = example();
        let mut row = tool.entry();
        row["status"] = json!("active");
        row["id"] = json!("01MA0000000000000000000001");
        row["rev"] = json!(1);
        assert_eq!(Tool::from_entry(&row).unwrap().steps, tool.steps);
        for key in [
            "/body",
            "/status",
            "/tags",
            "/data/recipe",
            "/data/evidence/result",
            "/data/examples/0/output",
            "/data/tool/effects",
            "/data/tool/network",
            "/data/tool/name",
            "/data/tool/deps_lock",
            "/data/tool/sha256",
            "/data/tool/input_schema",
        ] {
            let mut changed = row.clone();
            *changed.pointer_mut(key).unwrap() = json!("changed");
            assert!(Tool::from_entry(&changed).is_err(), "{key}");
        }
    }
    #[test]
    fn recipes_cannot_supply_paths_code_or_extra_arguments() {
        for name in ["..", "..\\x", "a/xx", "a@script", "Foo", "a.b", "-v", "\n"] {
            assert!(!name_ok(name));
        }
        assert!(serde_json::from_str::<Step>(r#""import os""#).is_err());
        assert!(parse_input(r#"{"path":"file"}"#).is_err());
        assert!(parse_input(r#"["a",7]"#).is_err());
        assert!(parse_input(&json!(vec![""; 1025]).to_string()).is_err());
        assert!(parse_input(&" ".repeat(65537)).is_err());
    }
    #[test]
    fn reference_preserves_case_and_operation_order() {
        let tool = example();
        assert_eq!(
            tool.reference(parse_input(EXAMPLE).unwrap()),
            ["Москва", "beta", "alpha"]
        );
        assert_eq!(
            tool.reference(parse_input(r#"[" B\t"," ","a","b"," B"]"#).unwrap()),
            ["b", "a", "B"]
        );
    }
}
