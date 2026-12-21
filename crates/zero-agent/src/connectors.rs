//! Запрос каталога по stdio и независимая компиляция tools/list из stdin.

pub(crate) mod runtime;
mod serve;
mod stdio;
pub use runtime::Binding;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};

use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};
use za_protocol::canonical_json;

const LIMIT: u64 = 2 * 1024 * 1024;
const PYTHON: &str = include_str!("mcp_adapter.py");

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    Json,
    Python,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// MCP по stdio. Только список проверок доверенного проекта и явно выбранные файлы.
    Serve {
        #[arg(long)]
        project: std::path::PathBuf,
        /// Открыть неизменённый текстовый файл до 64 КиБ. Относительный путь, можно повторять.
        #[arg(long = "file")]
        files: Vec<String>,
    },
    /// Отпечаток программы. Для запроса каталога разрешите конкретную версию.
    Inspect {
        /// Абсолютный путь к локальному исполняемому файлу без аргументов.
        #[arg(long)]
        program: std::path::PathBuf,
        /// Разрешить запуск программы с этим хэшем. Изоляции ОС нет.
        #[arg(long)]
        approve_blake3: Option<String>,
        /// Требовать совпадения полного каталога с сохранённым отпечатком.
        #[arg(long, requires = "approve_blake3")]
        expect_catalog: Option<String>,
        /// Включить недоверенные описания и схемы для передачи в mcp adapt.
        #[arg(long, requires = "approve_blake3")]
        catalog: bool,
    },
    /// Создать описание или модуль для существующей сессии MCP. Выбрать имена явно.
    Adapt {
        /// Локальное имя доверенного подключения.
        #[arg(long)]
        service: String,
        /// Экспортировать имя или локальное_имя=имя_на_сервере. Можно повторять.
        #[arg(long = "tool", required = true)]
        tools: Vec<String>,
        #[arg(long, value_enum, default_value_t = Format::Json)]
        format: Format,
    },
}

impl Command {
    pub async fn run(self) -> Result<(), &'static str> {
        let output = match self {
            Self::Serve { project, files } => return serve::run(&project, files).await,
            Self::Inspect {
                program,
                approve_blake3,
                expect_catalog,
                catalog,
            } => {
                let info = stdio::inspect(
                    &program,
                    approve_blake3.as_deref(),
                    expect_catalog.as_deref(),
                    catalog,
                )
                .await?;
                canonical_json(&info)
            }
            Self::Adapt {
                service,
                tools,
                format,
            } => adapt(&service, &tools, format)?,
        };
        writeln!(std::io::stdout().lock(), "{output}").map_err(|_| "ошибка вывода коннектора")
    }
}

fn adapt(service: &str, tools: &[String], format: Format) -> Result<String, &'static str> {
    let mut bytes = vec![];
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "не удалось прочитать каталог")?;
    if bytes.len() as u64 > LIMIT {
        return Err("каталог больше 2 МиБ");
    }
    let input = serde_json::from_slice(&bytes).map_err(|_| "ожидался JSON tools/list")?;
    let spec = compile(service, tools, &input)?;
    let output = match format {
        Format::Json => canonical_json(&spec),
        Format::Python => {
            // Только данные. Даже кавычки, переводы строк и управляющие знаки
            // в описании инструмента не могут превратиться в исходный код.
            let hex =
                canonical_json(&spec)
                    .as_bytes()
                    .iter()
                    .fold(String::new(), |mut acc, byte| {
                        use std::fmt::Write;
                        write!(acc, "{byte:02x}").expect("String");
                        acc
                    });
            PYTHON.replace("__MANIFEST_HEX__", &hex)
        }
    };
    Ok(output)
}

fn name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn compile(service: &str, exports: &[String], input: &Value) -> Result<Value, &'static str> {
    if !name(service) || exports.is_empty() || input.get("error").is_some() {
        return Err("проверьте имя подключения, список операций и ответ сервера");
    }
    let result = input.get("result").unwrap_or(input);
    if !result["nextCursor"].is_null() {
        return Err("нужен полный каталог tools/list, объедините страницы");
    }
    let tools = result["tools"].as_array().ok_or("в ответе нет tools")?;
    let mut catalog = BTreeMap::new();
    for tool in tools {
        let id = tool["name"].as_str().ok_or("инструмент без имени")?;
        if catalog.insert(id, tool).is_some() {
            return Err("имя инструмента неоднозначно");
        }
    }
    let mut selected = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for pair in exports {
        let (alias, remote) = pair.split_once('=').unwrap_or((pair, pair));
        if !name(alias) || !name(remote) || !seen.insert(remote) || selected.contains_key(alias) {
            return Err("повтор или недопустимое имя операции");
        }
        let tool = catalog
            .get(remote)
            .ok_or("выбранной операции нет в каталоге")?;
        if tool["inputSchema"]["type"] != "object" {
            return Err("для аргументов нужна inputSchema с type=object");
        }
        if let Some(output) = tool.get("outputSchema")
            && output["type"] != "object"
        {
            return Err("для структурированного ответа нужна outputSchema с type=object");
        }
        selected.insert(alias, tool);
    }
    let manifest = json!({"version":1,"service":service,"tools":selected});
    let hash = blake3::hash(canonical_json(&manifest).as_bytes())
        .to_hex()
        .to_string();
    Ok(json!({"manifest":manifest,"blake3":hash}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(n: &str) -> Value {
        json!({"name": n, "inputSchema":{"type":"object"}})
    }

    #[test]
    fn pins_selected_contract_independent_of_order() {
        let spec = |v| compile("kb", &["find=search".to_owned()], &v).unwrap();
        let a = spec(json!({"result":{"tools":[tool("search"), tool("remove")]}}));
        assert_eq!(a, spec(json!({"tools":[tool("search")]})));
        assert_eq!(a["manifest"]["tools"]["find"]["name"], "search");
        assert_eq!(a["manifest"]["tools"].as_object().unwrap().len(), 1);
        let mut changed = tool("search");
        changed["description"] = json!("changed");
        assert_ne!(a["blake3"], spec(json!({"tools":[changed]}))["blake3"]);
    }

    #[test]
    fn rejects_partial_ambiguous_and_missing_entries() {
        let ok = json!({"tools":[tool("x"), tool("y")]});
        for bad in [
            json!({"tools":[tool("x")],"nextCursor":"more"}),
            json!({"tools":[tool("x"),tool("x")]}),
            json!({"tools":[{"name":"x"}]}),
            json!({"tools":[{"name":"x","inputSchema":{"type":"object"},"outputSchema":false}]}),
            json!({"error":{},"result":ok}),
        ] {
            assert!(compile("s", &["x".into()], &bad).is_err());
        }
        for bad in [
            vec!["none"],
            vec!["a=x", "a=y"],
            vec!["x", "a=x"],
            vec!["a=x=y"],
        ] {
            assert!(
                compile(
                    "s",
                    &bad.into_iter().map(String::from).collect::<Vec<_>>(),
                    &ok
                )
                .is_err()
            );
        }
    }
}
