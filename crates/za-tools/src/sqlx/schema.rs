//! Описание узкого подмножества SQL для сверки с sqlite_schema.
//! Не передаём сценарии SQLite и не возвращаем имена объектов в журнал.
use super::{Error, Script};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};

#[derive(PartialEq)]
pub(super) struct Definition {
    name: String,
    // Только у индекса есть целевая таблица.
    table: Option<String>,
    columns: Vec<String>,
}

fn identifier(word: &str) -> bool {
    word.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !word.starts_with("sqlite_")
}

impl Definition {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let sql = text.trim_ascii().to_ascii_lowercase();
        let sql = sql.strip_suffix(';').unwrap_or(&sql).trim_ascii_end();
        let (head, columns) = sql.strip_suffix(')')?.split_once('(')?;
        let mut words = head.split_ascii_whitespace();
        let (name, table) = match (words.next()?, words.next()?, words.next()?) {
            ("create", "table", name) => (name, None),
            ("create", "index", name) if words.next()? == "on" => {
                let target = words.next()?;
                if !identifier(target) {
                    return None;
                }
                (name, Some(target.to_owned()))
            }
            _ => return None,
        };
        if !identifier(name) || words.next().is_some() {
            return None;
        }
        let mut names = BTreeSet::new();
        let mut definitions = Vec::new();
        for column in columns.split(',') {
            let mut fields = column.split_ascii_whitespace();
            let field = fields.next()?;
            if !identifier(field) || !names.insert(field) || names.len() > 256 {
                return None;
            }
            // В индексе допустимы только имена столбцов в явном порядке.
            // Исключаем выражения, условия, сортировки и сравнения COLLATE.
            if !fields.all(|word| {
                table.is_none()
                    && matches!(
                        word,
                        "integer"
                            | "int"
                            | "text"
                            | "real"
                            | "blob"
                            | "numeric"
                            | "primary"
                            | "key"
                            | "autoincrement"
                            | "not"
                            | "null"
                            | "unique"
                    )
            }) {
                return None;
            }
            definitions.push(
                column
                    .split_ascii_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
        Some(Self {
            name: name.to_owned(),
            table,
            columns: definitions,
        })
    }

    pub(super) fn index(&self) -> bool {
        self.table.is_some()
    }
}

// Объекты должны соответствовать записям в истории, а имена ожидающих
// миграций должны быть свободны до применения первой из них.
pub(super) fn verify(
    conn: &Connection,
    files: &BTreeMap<i64, Script>,
    installed: &BTreeMap<i64, Vec<u8>>,
) -> Result<(), Error> {
    let mut objects = BTreeMap::<&str, &Definition>::new();
    let mut lookup = conn.prepare(
        "SELECT type, rootpage, sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
    )?;
    for (version, file) in files {
        let item = file.definition.as_ref().ok_or(Error::Scripts)?;
        if let Some(target) = &item.table {
            let parent = objects.get(target.as_str()).ok_or(Error::Scripts)?;
            if parent.index()
                || item.columns.iter().any(|field| {
                    !parent
                        .columns
                        .iter()
                        .any(|column| column.split_ascii_whitespace().next() == Some(field))
                })
            {
                return Err(Error::Scripts);
            }
        }
        if objects.insert(&item.name, item).is_some() {
            return Err(Error::Scripts);
        }
        let existing = lookup
            .query_row([&item.name], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .optional()?;
        match (existing, installed.contains_key(version)) {
            (None, false) => {}
            (Some((kind, root, sql)), true)
                if root > 0
                    && kind == (if item.index() { "index" } else { "table" })
                    && Definition::parse(&sql).as_ref() == Some(item) => {}
            _ => return Err(Error::Database),
        }
    }
    Ok(())
}
