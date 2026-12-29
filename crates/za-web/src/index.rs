//! Small, opt-in index of **read** public pages. No queries, credentials or
//! tool arguments. A match is a discovery hint, never a current citation.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::rank::{index_keys, specialist_matches, term_scores};
use crate::{SearchHit, WebGateway};
use rusqlite::{Connection, Result, params};

const BYTES: usize = 16 * 1024;
const MAX_DOCS: i64 = 256;
const MAX_KEYS: usize = 512;

pub(super) fn excerpt(content: &str) -> String {
    let (meta, body) = content.split_once("\n\n").unwrap_or(("", content));
    let title = meta
        .lines()
        .find_map(|s| s.strip_prefix("title: "))
        .unwrap_or("");
    format!("{title}\n{}", &body[..body.floor_char_boundary(BYTES)])
}

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_millis(250))?;
    db.execute_batch("PRAGMA foreign_keys=ON;
        PRAGMA trusted_schema=OFF;
        CREATE TABLE IF NOT EXISTS pages (
            id INTEGER PRIMARY KEY, url TEXT UNIQUE NOT NULL, read_at INTEGER NOT NULL, content TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS postings (
            term TEXT NOT NULL, page INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
            PRIMARY KEY(term,page)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS posting_page ON postings(page);")?;
    Ok(db)
}

fn update(db: &mut Connection, url: &str, page: Option<&str>) -> Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute(
        "DELETE FROM pages WHERE url=?1 OR read_at < unixepoch()-2592000",
        [url],
    )?;
    if let Some(text) = page {
        tx.execute(
            "INSERT INTO pages(url,read_at,content) VALUES (?1,unixepoch(),?2)",
            params![url, text],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut add = tx.prepare("INSERT INTO postings(term,page) VALUES(?1,?2)")?;
            for term in index_keys(text).take(MAX_KEYS) {
                add.execute(params![term, id])?;
            }
        }
        tx.execute("DELETE FROM pages WHERE id IN (SELECT id FROM pages ORDER BY read_at DESC,id DESC LIMIT -1 OFFSET ?1)",[MAX_DOCS])?;
    }
    tx.commit()
}

pub(super) async fn record(path: PathBuf, url: String, page: Option<String>) {
    let result = tokio::task::spawn_blocking(move || {
        if page.is_none() && !path.exists() {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|_| rusqlite::Error::InvalidPath(path.clone()))?;
        }
        update(&mut open(&path)?, &url, page.as_deref())
    })
    .await;
    if !matches!(result, Ok(Ok(()))) {
        tracing::warn!("web index write failed");
    }
}

fn line(s: &str, limit: usize) -> String {
    s.split_whitespace()
        .take(limit)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

fn find(db: &Connection, query: &str, count: u32) -> Result<Vec<SearchHit>> {
    let keys: Vec<_> = index_keys(query).collect();
    if keys.is_empty() {
        return Ok(vec![]);
    }
    // Placeholders only. Never interpret a search string as SQL or FTS syntax.
    let marks = std::iter::repeat_n("?", keys.len())
        .collect::<Vec<_>>()
        .join(",");
    let mut statement = db.prepare(&format!(
        "SELECT p.url,p.read_at,p.content FROM pages p JOIN
        (SELECT page,COUNT(*) AS n FROM postings WHERE term IN ({marks}) GROUP BY page)
        ON p.id=page WHERE p.read_at BETWEEN unixepoch()-2592000 AND unixepoch()
        ORDER BY n DESC,p.read_at DESC,p.id DESC LIMIT 32"
    ))?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(keys.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>>>()?;
    let scores = term_scores(query, rows.iter().map(|(_, _, s)| s.as_str()));
    let accepts = specialist_matches(query);
    let mut items = rows
        .into_iter()
        .zip(scores)
        .filter(|((url, _, text), score)| {
            crate::parse_url(url).is_ok_and(|u| u.scheme() == "https" && u.query().is_none())
                && accepts(text, *score)
        })
        .collect::<Vec<_>>();
    items.sort_by_key(|(_, s)| std::cmp::Reverse(*s));
    Ok(items
        .into_iter()
        .take(count as usize)
        .map(|((url, read, text), _)| {
            let (title, body) = text.split_once('\n').unwrap_or(("", &text));
            let date =
                httpdate::fmt_http_date(SystemTime::UNIX_EPOCH + Duration::from_secs(read as u64));
            let title = if title.is_empty() { &url } else { title };
            let lines: Vec<_> = body.lines().filter(|s| !s.trim().is_empty()).collect();
            let best = term_scores(query, lines.iter().copied())
                .into_iter()
                .enumerate()
                .max_by_key(|(i, s)| (*s, std::cmp::Reverse(*i)))
                .map_or(body, |(i, _)| lines[i]);
            SearchHit {
                url: url.clone(),
                title: format!("{} (read {date})", line(title, 140)),
                snippet: line(best, 350),
            }
        })
        .collect())
}

pub(super) async fn lookup(
    gw: &WebGateway,
    query: &str,
    count: u32,
) -> std::result::Result<Vec<SearchHit>, String> {
    let path = gw.project_index.clone().ok_or("project index disabled")?;
    let q = query.to_owned();
    tokio::task::spawn_blocking(move || {
        if !path.exists() {
            return Ok(vec![]);
        }
        find(&open(&path)?, &q, count)
    })
    .await
    .map_err(|_| "project index unavailable")?
    .map_err(|_| "project index unavailable".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn postings_are_scoped_by_database_updated_and_expired() {
        let mut a = open(Path::new(":memory:")).unwrap();
        let other = open(Path::new(":memory:")).unwrap();
        let url = "https://docs.example/example";
        update(
            &mut a,
            url,
            Some("Руководство\nПустая строка\nНастройки серверов PostgreSQL 17.1"),
        )
        .unwrap();
        let q = "настройка сервера PostgreSQL 17.1";
        let hits = find(&a, q, 3).unwrap();
        assert_eq!(hits[0].url, url);
        assert!(hits[0].snippet.contains("17.1") && hits[0].title.contains("(read "));
        assert!(find(&other, q, 3).unwrap().is_empty());
        assert!(find(&a, "серверы PostgreSQL 17.10", 3).unwrap().is_empty());
        update(&mut a, url, Some("Новые сведения\nзадачи и очереди")).unwrap();
        assert!(find(&a, q, 3).unwrap().is_empty());
        assert_eq!(find(&a, "задача", 3).unwrap().len(), 1);
        a.execute("UPDATE pages SET read_at=1", []).unwrap();
        assert!(find(&a, "задача", 3).unwrap().is_empty());
        update(&mut a, url, None).unwrap();
        assert_eq!(
            a.query_row("SELECT COUNT(*) FROM postings", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn term_budget_preserves_first_occurrences_and_expires_on_write() {
        let mut db = open(Path::new(":memory:")).unwrap();
        let body = format!(
            "Заголовок\n{} {}",
            "яблоко ".repeat(600),
            (0..MAX_KEYS)
                .map(|i| format!("abc{i}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        update(&mut db, "https://example.org/a", Some(&body)).unwrap();
        assert_eq!(find(&db, "яблоко", 3).unwrap().len(), 1);
        assert_eq!(find(&db, "abc10", 3).unwrap().len(), 1);
        db.execute("UPDATE pages SET read_at=1", []).unwrap();
        update(&mut db, "https://example.org/b", Some("Hello\nworld")).unwrap();
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM pages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn limit_and_safe_sql() {
        let mut db = open(Path::new(":memory:")).unwrap();
        for n in 0..=MAX_DOCS {
            update(
                &mut db,
                &format!("https://example.org/{n}"),
                Some("Headline\ntext about Rust"),
            )
            .unwrap();
        }
        let hits = find(&db, "rust') OR 1=1; --", 3).unwrap();
        assert_eq!(hits.len(), 3);
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM pages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            MAX_DOCS
        );
        assert!(
            !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pages WHERE url='https://example.org/0')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
        let shown = excerpt(&format!(
            "url: https://example.org/\nstatus: 200\ntitle: Read\n\n{}",
            "ёж".repeat(BYTES)
        ));
        assert!(shown.starts_with("Read\nёж") && shown.len() <= BYTES + 5);
    }
}
