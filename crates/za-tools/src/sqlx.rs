//! SEC-039. Локальный предпросмотр. Сценарии никогда не отправляются
//! в SQLite, ни один путь проекта не передаётся её файловому интерфейсу.
use ring::digest::{SHA384, digest};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use za_core::{
    Access,
    paths::{self, ResolvedPath, Roots},
};

mod schema;
mod sqlite;

const LIMIT: usize = 512;
const SCRIPTS: u64 = 8 * 1024 * 1024;
const DB: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Error {
    Path,
    Sidecar,
    Scripts,
    Database,
    Changed,
    Missing,
    Checksum,
    Dirty,
}

impl Error {
    fn message(self) -> &'static str {
        match self {
            Self::Path => {
                "Укажите существующий файл .db, .sqlite или .sqlite3 внутри проекта, до 32 МиБ. Пример /migrations data/app.db"
            }
            Self::Sidecar => {
                "Рядом с базой есть служебный файл SQLite. Укажите согласованную автономную копию без WAL."
            }
            Self::Scripts => {
                "Проверьте migrations/ и номера файлов SQLx. Поддержано до 512 записей и 8 МиБ SQL в UTF-8."
            }
            Self::Database => {
                "Нужна корректная автономная база SQLite без WAL с обычной таблицей SQLx или без истории миграций."
            }
            Self::Changed => "Данные изменились во время проверки. Повторите предпросмотр.",
            Self::Missing => "В каталоге нет файла уже применённой миграции.",
            Self::Checksum => "Содержимое применённой миграции изменилось.",
            Self::Dirty => "В истории есть незавершённая миграция.",
        }
    }
}

struct Preview {
    applied: usize,
    pending: Vec<i64>,
    indexes: usize,
    pending_bytes: u64,
    fingerprint: String,
    scripts: String,
}

pub struct Report(Result<Preview, Error>);

impl Report {
    pub fn success(&self) -> bool {
        self.0.is_ok()
    }

    pub fn render(&self, json: bool) -> String {
        match &self.0 {
            Ok(p) if json => serde_json::json!({"state":"ok","applied":p.applied,
                "pending":p.pending,"pending_bytes":p.pending_bytes})
            .to_string(),
            Err(e) if json => serde_json::json!({"state":e}).to_string(),
            Err(e) => format!("Не удалось проверить миграции. {}", e.message()),
            Ok(p) => {
                let versions = if p.pending.is_empty() {
                    "нет".into()
                } else {
                    p.pending
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                format!(
                    "SQLx · SQLite · применено {}\nОжидают применения ({}) — {versions}\nОбъём ожидающих сценариев {} Б. SQL не выполнялся.",
                    p.applied,
                    p.pending.len(),
                    p.pending_bytes
                )
            }
        }
    }
}

pub fn preview(roots: Option<&Roots>, name: &str) -> Report {
    Report(
        roots
            .ok_or(Error::Path)
            .and_then(|roots| inspect(roots, name, false)),
    )
}

/// При применении используем только обычные прямые миграции. Не пытаемся
/// воспроизводить выбор каталога, переменных .env или форматов URL в CLI.
pub(crate) fn for_approval(roots: &Roots, name: &str) -> Option<serde_json::Value> {
    let p = inspect(roots, name, true).ok()?;
    if p.pending.is_empty() || p.pending.len() > 32 {
        return None;
    }
    Some(
        serde_json::json!({"kind":"sqlx", "applied":p.applied, "pending":p.pending,
        "tables":p.pending.len()-p.indexes, "indexes":p.indexes,
        "bytes":p.pending_bytes, "fingerprint":p.fingerprint, "scripts":p.scripts}),
    )
}

/// Нулевого кода CLI недостаточно. Сверяем запись всех версий,
/// их контрольные суммы и состав каталога с одобренным набором.
pub(crate) fn confirmed(roots: &Roots, name: &str, expected: &serde_json::Value) -> bool {
    let Ok(result) = inspect(roots, name, true) else {
        return false;
    };
    result.pending.is_empty()
        && expected["scripts"] == result.scripts
        && expected["pending"].as_array().is_some_and(|pending| {
            result
                .applied
                .checked_sub(pending.len())
                .is_some_and(|n| expected["applied"] == n)
        })
}

fn checked(roots: &Roots, arg: &str) -> Result<ResolvedPath, Error> {
    if arg.contains([':', '*', '?', '[', ']'])
        || arg.chars().any(char::is_control)
        || arg
            .split(['/', '\\'])
            .any(|s| s.is_empty() || s.starts_with('.') || crate::secret_name(s))
    {
        return Err(Error::Path);
    }
    let lex = paths::classify(&roots.project, arg).map_err(|_| Error::Path)?;
    let path = paths::resolve(roots, &lex, Access::Read).map_err(|_| Error::Path)?;
    if !path.inside
        || path.protected
        || path.path != lex.as_path()
        || paths::sealed_place(roots, &path.path)
    {
        return Err(Error::Path);
    }
    Ok(path)
}

fn read(path: &ResolvedPath, max: u64, apply: bool) -> Result<Vec<u8>, Error> {
    let file = paths::open_checked(path, false).map_err(|_| Error::Path)?;
    let len = file.metadata().map_err(|_| Error::Path)?.len();
    if len > max || (apply && !paths::single_link(&file).unwrap_or(false)) {
        return Err(Error::Path);
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Path)?;
    if bytes.len() as u64 != len {
        return Err(Error::Changed);
    }
    Ok(bytes)
}

fn no_sidecars(db: &ResolvedPath) -> Result<(), Error> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut path = db.path.as_os_str().to_os_string();
        path.push(suffix);
        if !matches!(std::fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Err(Error::Sidecar);
        }
    }
    Ok(())
}

/// Каталог обычных таблиц из отдельно подготовленной копии для MCP.
/// Путь, запросы и набор возвращаемых полей фиксированы. Пустое имя означает
/// список таблиц. При ошибке или превышении лимита частичный ответ не выдаётся.
pub fn catalog(roots: &Roots, table: &str) -> Option<serde_json::Value> {
    let file = checked(roots, "catalog.sqlite").ok()?;
    no_sidecars(&file).ok()?;
    let bytes = read(&file, DB, true).ok()?;
    no_sidecars(&file).ok()?;
    if read(&file, DB, true).ok()? != bytes {
        return None;
    }
    no_sidecars(&file).ok()?;
    let conn = sqlite::snapshot(&bytes).ok()?;
    let mut list = conn
        .prepare(
            "SELECT name FROM pragma_table_list WHERE schema='main' AND type='table'
                  AND name NOT GLOB 'sqlite_*' ORDER BY name LIMIT 129",
        )
        .ok()?;
    let mut tables = Vec::new();
    let valid =
        |name: &str| !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control);
    for row in list.query_map([], |r| r.get::<_, String>(0)).ok()? {
        let name = row.ok()?;
        if tables.len() == 128 || !valid(&name) {
            return None;
        }
        tables.push(name);
    }
    if table.is_empty() {
        return Some(serde_json::json!({"tables":tables}));
    }
    if !tables.iter().any(|name| name == table) {
        return None;
    }
    let mut fields = conn
        .prepare(
            "SELECT name,pk FROM pragma_table_xinfo(?1,'main')
                  WHERE hidden=0 ORDER BY cid LIMIT 129",
        )
        .ok()?;
    let mut columns = Vec::new();
    let mut rows = fields.query([table]).ok()?;
    while let Some(row) = rows.next().ok()? {
        let name = row.get::<_, String>(0).ok()?;
        if columns.len() == 128 || !valid(&name) {
            return None;
        }
        let key = row.get::<_, i64>(1).ok()?;
        let ordinal = columns.len() + 1;
        columns.push(serde_json::json!({"name":name,"ordinal":ordinal,"primary_key_position":key}));
    }
    Some(serde_json::json!({"table":table,"columns":columns}))
}

#[derive(PartialEq)]
struct Script {
    name: String,
    size: u64,
    checksum: Vec<u8>,
    definition: Option<schema::Definition>,
}

fn scripts(roots: &Roots, apply: bool) -> Result<BTreeMap<i64, Script>, Error> {
    let dir = checked(roots, "migrations")?;
    let names = paths::directory_snapshot(&dir, LIMIT).map_err(|_| Error::Scripts)?;
    let mut left = SCRIPTS;
    let mut up = BTreeMap::new();
    let mut down = BTreeSet::new();
    for file in names {
        let name = file.into_string().map_err(|_| Error::Scripts)?;
        if apply
            && !name.strip_suffix(".sql").is_some_and(|stem| {
                stem.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
        {
            return Err(Error::Scripts);
        }
        let Some(stem) = name.strip_suffix(".sql") else {
            continue;
        };
        if name.contains('\\') {
            return Err(Error::Scripts);
        }
        let (version, desc) = stem.split_once('_').ok_or(Error::Scripts)?;
        let version = version.parse::<i64>().map_err(|_| Error::Scripts)?;
        if version < 0 || desc.is_empty() {
            return Err(Error::Scripts);
        }
        let path = checked(roots, &format!("migrations/{name}"))?;
        let bytes = read(&path, left, apply)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| Error::Scripts)?;
        let definition = if apply {
            Some(schema::Definition::parse(text).ok_or(Error::Scripts)?)
        } else {
            None
        };
        let size = bytes.len() as u64;
        left -= size;
        if let Some(base) = stem.strip_suffix(".down") {
            down.insert((version, format!("{base}.up.sql")));
        } else {
            let item = Script {
                name,
                size,
                definition,
                checksum: digest(&SHA384, &bytes).as_ref().to_vec(),
            };
            if up.insert(version, item).is_some() {
                return Err(Error::Scripts);
            }
        }
    }
    for (version, name) in down {
        if up.get(&version).is_none_or(|s| s.name != name) {
            return Err(Error::Scripts);
        }
    }
    Ok(up)
}

fn inspect(roots: &Roots, name: &str, apply: bool) -> Result<Preview, Error> {
    if ![".sqlite", ".db", ".sqlite3"]
        .iter()
        .any(|ext| name.ends_with(ext))
    {
        return Err(Error::Path);
    }
    let db = checked(roots, name)?;
    if apply {
        let target = paths::resolve(
            roots,
            &paths::classify(&roots.project, name).map_err(|_| Error::Path)?,
            Access::Write,
        )
        .map_err(|_| Error::Path)?;
        if target.path != db.path || !target.inside || target.protected {
            return Err(Error::Path);
        }
    }
    no_sidecars(&db)?;
    let bytes = read(&db, DB, apply)?;
    no_sidecars(&db)?;
    let mut files = scripts(roots, apply).map_err(|_| Error::Scripts)?;
    let installed = sqlite::history(&bytes, apply.then_some(&files))?;
    let applied = installed.len();
    if files != scripts(roots, apply).map_err(|_| Error::Changed)? || bytes != read(&db, DB, apply)?
    {
        return Err(Error::Changed);
    }
    no_sidecars(&db)?;
    let mut hash = blake3::Hasher::new_derive_key("ZeroAgent local SQLx preview v1");
    hash.update(blake3::hash(name.as_bytes()).as_bytes());
    for (version, file) in &files {
        hash.update(&version.to_le_bytes());
        hash.update(blake3::hash(file.name.as_bytes()).as_bytes());
        hash.update(&file.checksum);
    }
    let scripts = hash.finalize().to_hex().to_string();
    hash.update(blake3::hash(&bytes).as_bytes());
    for (version, sum) in installed {
        let item = files.remove(&version).ok_or(Error::Missing)?;
        if item.checksum != sum {
            return Err(Error::Checksum);
        }
    }
    Ok(Preview {
        scripts,
        fingerprint: hash.finalize().to_hex().to_string(),
        applied,
        pending: files.keys().copied().collect(),
        indexes: files
            .values()
            .filter(|s| s.definition.as_ref().is_some_and(schema::Definition::index))
            .count(),
        pending_bytes: files.values().map(|s| s.size).sum(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const TABLE: &str = "create table notes(id INTEGER PRIMARY KEY, label TEXT NOT NULL);";
    const INDEX: &str = "CREATE INDEX by_label ON Notes (label, id);";

    fn project(files: &[&str]) -> (Roots, rusqlite::Connection) {
        let project = crate::unique_dir::unique_dir_in(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/za-tools-unit"),
            "sqlx-check",
        );
        std::fs::create_dir(project.join("migrations")).unwrap();
        for (i, sql) in files.iter().enumerate() {
            std::fs::write(project.join(format!("migrations/{}_local.sql", i + 1)), sql).unwrap();
        }
        let conn = rusqlite::Connection::open(project.join("app.db")).unwrap();
        conn.execute_batch("CREATE TABLE unrelated(id);").unwrap();
        (Roots::boundary(&project).unwrap(), conn)
    }

    #[test]
    fn catalog_exposes_only_ordinary_tables_and_columns_from_one_snapshot() {
        let (roots, db) = project(&[]);
        db.execute_batch(
            "CREATE TABLE книги(id INTEGER, lang TEXT, flag INT DEFAULT 76543,
              computed TEXT AS (lang || id), PRIMARY KEY(lang,id));
             INSERT INTO книги(id,lang) VALUES (10,'not_for_export');
             CREATE VIEW v AS SELECT * FROM книги;",
        )
        .unwrap();
        drop(db);
        assert!(catalog(&roots, "").is_none());
        let path = roots.project.join("catalog.sqlite");
        std::fs::copy(roots.project.join("app.db"), &path).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(
            catalog(&roots, "").unwrap(),
            serde_json::json!({"tables":["unrelated","книги"]})
        );
        assert_eq!(
            catalog(&roots, "книги").unwrap(),
            serde_json::json!({"table":"книги","columns":[
                {"name":"id","ordinal":1,"primary_key_position":2},
                {"name":"lang","ordinal":2,"primary_key_position":1},
                {"name":"flag","ordinal":3,"primary_key_position":0}
            ]})
        );
        for invalid in ["v", "sqlite_schema", "книги; SELECT 1", "other"] {
            assert!(catalog(&roots, invalid).is_none());
        }
        assert_eq!(before, std::fs::read(&path).unwrap());
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = roots.project.join(format!("catalog.sqlite{suffix}"));
            std::fs::write(&sidecar, []).unwrap();
            assert!(catalog(&roots, "").is_none());
            std::fs::remove_file(sidecar).unwrap();
        }
        std::fs::hard_link(&path, roots.project.join("another.sqlite")).unwrap();
        assert!(catalog(&roots, "").is_none());
    }

    #[test]
    fn catalog_never_silently_truncates() {
        let (roots, db) = project(&[]);
        let tx = db.unchecked_transaction().unwrap();
        for i in 0..128 {
            tx.execute_batch(&format!("CREATE TABLE t{i}(v)")).unwrap();
        }
        tx.commit().unwrap();
        drop(db);
        std::fs::copy(
            roots.project.join("app.db"),
            roots.project.join("catalog.sqlite"),
        )
        .unwrap();
        assert!(catalog(&roots, "").is_none());
    }

    #[test]
    fn table_and_index_are_verified_against_installed_schema() {
        let (roots, db) = project(&[TABLE, INDEX]);
        let expected = for_approval(&roots, "app.db").expect("simple table and index");
        assert_eq!(expected["tables"], 1);
        assert_eq!(expected["indexes"], 1);
        assert!(!expected.to_string().contains("by_label"));
        db.execute_batch("CREATE TABLE _sqlx_migrations(version INTEGER PRIMARY KEY, description TEXT, installed_on TEXT, success INTEGER, checksum BLOB, execution_time INTEGER);").unwrap();
        let record = |version: i64, script: &str| {
            db.execute(
                "INSERT INTO _sqlx_migrations(version,success,checksum) VALUES(?1,1,?2)",
                rusqlite::params![version, digest(&SHA384, script.as_bytes()).as_ref()],
            )
            .unwrap();
        };
        record(1, TABLE);
        assert!(for_approval(&roots, "app.db").is_none());
        db.execute_batch(TABLE).unwrap();
        let next = for_approval(&roots, "app.db").unwrap();
        assert_eq!(next["tables"], 0);
        assert_eq!(next["indexes"], 1);
        record(2, INDEX);
        assert!(!confirmed(&roots, "app.db", &next));
        db.execute_batch("CREATE INDEX by_label ON notes(id)")
            .unwrap();
        assert!(!confirmed(&roots, "app.db", &next));
        db.execute_batch("DROP INDEX by_label").unwrap();
        db.execute_batch(INDEX).unwrap();
        assert!(confirmed(&roots, "app.db", &next));
        assert!(confirmed(&roots, "app.db", &expected));
        db.execute_batch("ALTER TABLE notes ADD COLUMN missing TEXT")
            .unwrap();
        assert!(!confirmed(&roots, "app.db", &expected));
    }

    #[test]
    fn ambiguous_or_out_of_scope_schema_does_not_open_an_approval() {
        for second in [
            "CREATE INDEX bad ON unrelated(id)",
            "CREATE INDEX bad ON notes(missing)",
            "CREATE INDEX bad ON notes(id, ID)",
            "CREATE INDEX bad ON notes(lower(label))",
            "CREATE UNIQUE INDEX bad ON notes(label)",
            "CREATE INDEX bad ON notes(id) WHERE id>0",
            "CREATE INDEX bad ON notes(id); DROP TABLE unrelated;",
            "CREATE INDEX bad ON _sqlx_migrations(version)",
            "CREATE INDEX notes ON notes(id)",
            "CREATE TABLE NoTes(other)",
            "CREATE TABLE unrelated(x)",
            "CREATE TABLE sqlite_hidden(x)",
        ] {
            let (roots, _db) = project(&[TABLE, second]);
            assert!(for_approval(&roots, "app.db").is_none(), "{second}");
            assert!(preview(Some(&roots), "app.db").success());
        }
        let (roots, _db) = project(&[INDEX, TABLE]);
        assert!(for_approval(&roots, "app.db").is_none());
    }

    #[test]
    fn only_a_single_plain_create_table() {
        for sample in [
            "create table a(id)",
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, label text NOT NULL);\n",
        ] {
            assert!(schema::Definition::parse(sample).is_some(), "{sample}");
        }
        for sample in [
            "DROP TABLE data;",
            "CREATE TABLE foo (x); ATTACH 'other' AS db;",
            "CREATE TABLE bad(id); CREATE TABLE more(id);",
            "CREATE TABLE db.name (x)",
            "CREATE TABLE t(x AS (func()))",
            "CREATE TABLE t(x); -- comment",
            "CREATE TABLE t()",
            "CREATE VIRTUAL TABLE t USING a(b)",
            "CREATE TABLE t(x) AS SELECT 1",
            "CREATE TABLE _sqlx_migrations(id)",
            "CREATE TABLE t(x);\0",
        ] {
            assert!(schema::Definition::parse(sample).is_none(), "{sample}");
        }
    }
}
