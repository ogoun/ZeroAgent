//! Миграции схемы: SQL встроен в бинарник, версия хранится в `PRAGMA user_version`,
//! каждая миграция применяется в своей транзакции.

use rusqlite::{Connection, TransactionBehavior};

use crate::StoreError;

/// Миграции по возрастанию версии.
const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_usage.sql")),
    (3, include_str!("../migrations/0003_audit.sql")),
    (4, include_str!("../migrations/0004_memory_outbox.sql")),
    (5, include_str!("../migrations/0005_bus.sql")),
];

/// Последняя известная версия схемы.
pub(crate) fn latest() -> u32 {
    MIGRATIONS.last().map_or(0, |m| m.0)
}

pub(crate) fn pending(current: u32) -> Vec<u32> {
    MIGRATIONS
        .iter()
        .map(|m| m.0)
        .filter(|v| *v > current)
        .collect()
}

/// OPS-015. Для соседней схемы разрешены только отчёты. Проверка структуры
/// и запрос отчёта должны видеть один и тот же снимок SQLite. Не используем
/// этот допуск для доверия, выдачи разрешений или продолжения запуска.
pub(crate) fn next_reports(
    tx: &rusqlite::Transaction<'_>,
    version: u32,
) -> Result<bool, StoreError> {
    if version != latest() + 1 {
        return Ok(false);
    }
    // Все столбцы, которые читают progress и usage::totals. Новые поля
    // допустимы, если они не подменяют rowid в сортировке дерева.
    const TABLES: &[(&str, &[(&str, &str)])] = &[
        (
            "runs",
            &[
                ("id", "BLOB"),
                ("parent_id", "BLOB"),
                ("root_id", "BLOB"),
                ("role", "TEXT"),
                ("status", "TEXT"),
                ("generation", "INTEGER"),
            ],
        ),
        (
            "events",
            &[
                ("seq", "INTEGER"),
                ("run_id", "BLOB"),
                ("actor", "TEXT"),
                ("tainted", "INTEGER"),
                ("ts", "TEXT"),
                ("kind", "TEXT"),
                ("payload", "TEXT"),
                ("schema_v", "INTEGER"),
                ("blob_ref", "TEXT"),
            ],
        ),
        (
            "usage",
            &[
                ("run_id", "BLOB"),
                ("input", "INTEGER"),
                ("cached", "INTEGER"),
                ("output", "INTEGER"),
                ("reasoning", "INTEGER"),
                ("gpu_ms", "INTEGER"),
                ("cost_eq", "REAL"),
            ],
        ),
        (
            "bus_delivery",
            &[("recipient", "BLOB"), ("ack_seq", "INTEGER")],
        ),
        (
            "work_items",
            &[
                ("owner", "BLOB"),
                ("state", "TEXT"),
                ("lease_expires", "INTEGER"),
            ],
        ),
    ];
    let mut tables = tx.prepare(
        "SELECT 1 FROM pragma_table_list WHERE schema='main' AND name=?1
         AND type='table' AND strict=1 AND wr=0",
    )?;
    let mut cols = tx.prepare("SELECT name,type,hidden,pk FROM pragma_table_xinfo(?1,'main')")?;
    for &(table, required) in TABLES {
        if !tables.exists([table])? {
            return Ok(false);
        }
        let mut matched = 0;
        let mut rows = cols.query([table])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            if table == "runs" && name.eq_ignore_ascii_case("rowid") {
                return Ok(false);
            }
            if let Some((_, ty)) = required.iter().find(|(col, _)| *col == name) {
                if row.get::<_, String>(1)? != *ty
                    || row.get::<_, u32>(2)? != 0
                    || (matches!((table, name.as_str()), ("runs", "id") | ("events", "seq"))
                        && row.get::<_, u32>(3)? != 1)
                {
                    return Ok(false);
                }
                matched += 1;
            }
        }
        if matched != required.len() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Для явного исправления проверяем всю объявленную схему по встроенным
/// миграциям. Одного user_version недостаточно, в том числе из-за IF NOT EXISTS.
pub(crate) fn check_layout(conn: &Connection, current: u32) -> Result<(), StoreError> {
    fn layout(c: &Connection) -> Result<Vec<String>, StoreError> {
        let mut stmt = c.prepare(
            "SELECT sql FROM sqlite_schema
             WHERE sql IS NOT NULL AND name NOT GLOB 'sqlite_*' ORDER BY type,name",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows
            .map(|r| r.map(|s| s.replace("\r\n", "\n")))
            .collect::<Result<_, _>>()?)
    }
    let reference = Connection::open_in_memory()?;
    for (_, sql) in MIGRATIONS.iter().filter(|m| m.0 <= current) {
        reference.execute_batch(sql)?;
    }
    if layout(conn)? != layout(&reference)? {
        return Err(StoreError::Corrupt(
            "схема не соответствует версии журнала".into(),
        ));
    }
    Ok(())
}

/// В doctor все шаги входят в одну транзакцию после публикации копии.
pub(crate) fn apply_pending(
    tx: &rusqlite::Transaction<'_>,
    current: u32,
) -> Result<(), StoreError> {
    for (version, sql) in MIGRATIONS.iter().filter(|m| m.0 > current) {
        apply(tx, *version, sql)?;
    }
    check_layout(tx, latest())
}

fn apply(tx: &rusqlite::Transaction<'_>, version: u32, sql: &str) -> Result<(), StoreError> {
    tx.execute_batch(sql)?;
    tx.pragma_update(None, "user_version", version)?;
    Ok(())
}

/// Доводит схему до последней версии.
#[cfg(test)]
pub(crate) fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    migrate_with(conn, None)
}

/// Доводит схему до последней версии; `abort_at` — тестовая точка сбоя: процесс
/// аварийно завершается после SQL миграции этой версии, до COMMIT.
pub(crate) fn migrate_with(conn: &mut Connection, abort_at: Option<u32>) -> Result<(), StoreError> {
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > latest() {
        return Err(StoreError::SchemaTooNew {
            found: current,
            supported: latest(),
        });
    }
    for (version, sql) in MIGRATIONS.iter().filter(|m| m.0 > current) {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        apply(&tx, *version, sql)?;
        if abort_at == Some(*version) {
            tracing::error!(version, "тестовый сбой посреди миграции");
            std::process::abort();
        }
        tx.commit()?;
        tracing::info!(version, "миграция журнала применена");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(c: &Connection) -> u32 {
        c.pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn next_version_can_extend_but_not_redefine_report_tables() {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        let next = latest() + 1;
        c.pragma_update(None, "user_version", next).unwrap();
        for sql in [
            "ALTER TABLE events RENAME COLUMN payload TO body",
            "ALTER TABLE runs RENAME TO old_runs; CREATE TABLE runs(
                id BLOB PRIMARY KEY, parent_id BLOB, root_id BLOB, role TEXT, status TEXT, rowid INTEGER) STRICT",
            "ALTER TABLE usage RENAME TO old_usage; CREATE VIEW usage AS SELECT * FROM old_usage",
            "ALTER TABLE usage RENAME COLUMN cached TO other; ALTER TABLE usage ADD COLUMN cached TEXT",
            "ALTER TABLE usage RENAME COLUMN cached TO other; ALTER TABLE usage ADD COLUMN cached INTEGER AS (0)",
            "DROP TABLE bus_delivery",
            "ALTER TABLE work_items RENAME COLUMN lease_expires TO deadline",
        ] {
            let tx = c.transaction().unwrap();
            assert!(next_reports(&tx, next).unwrap());
            tx.execute_batch(sql).unwrap();
            assert!(!next_reports(&tx, next).unwrap(), "{sql}");
        }
    }

    #[test]
    fn migrate_is_idempotent() {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        assert_eq!(version(&c), latest());
        migrate(&mut c).unwrap();
        assert_eq!(version(&c), latest());
        for t in [
            "runs",
            "events",
            "effects",
            "interrupts",
            "snapshots",
            "blobs",
            "usage",
            "audit",
            "memory_outbox",
        ] {
            let n: i64 = c
                .query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                    [t],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "нет таблицы {t}");
        }
    }

    /// Миграция 3 повторно применима (`IF NOT EXISTS`): журнал, где таблица уже есть,
    /// а `user_version` не поднят, доводится без ошибки и без потери записей.
    #[test]
    fn migration_3_is_reapplicable() {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        c.execute(
            "INSERT INTO audit (seq, prev_hash, hash) VALUES (1, 'a', 'b')",
            [],
        )
        .unwrap();
        c.pragma_update(None, "user_version", 2).unwrap();
        migrate(&mut c).unwrap();
        assert_eq!(version(&c), latest());
        let n: i64 = c
            .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn newer_schema_is_rejected() {
        let mut c = Connection::open_in_memory().unwrap();
        c.pragma_update(None, "user_version", latest() + 1).unwrap();
        assert_eq!(
            migrate(&mut c),
            Err(StoreError::SchemaTooNew {
                found: latest() + 1,
                supported: latest()
            })
        );
    }

    #[test]
    fn failed_migration_leaves_no_trace() {
        let mut c = Connection::open_in_memory().unwrap();
        // Занятое имя таблицы ломает миграцию посередине.
        c.execute_batch("CREATE TABLE events (x)").unwrap();
        assert!(migrate(&mut c).is_err());
        assert_eq!(version(&c), 0);
        let n: i64 = c
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name = 'runs'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }
}
