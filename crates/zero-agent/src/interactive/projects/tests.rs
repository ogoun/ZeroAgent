use super::*;

#[test]
fn failed_first_save_rolls_back_the_catalog_and_rows() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let tx = catalog_tx(&mut db)?;
    tx.execute("INSERT INTO projects(path) VALUES('sample')", [])?;
    assert!(
        tx.execute("INSERT INTO projects(path) VALUES('sample')", [])
            .is_err()
    );
    drop(tx);
    for table in ["projects", "project_names", "memory_disabled"] {
        assert!(!db.table_exists(None, table)?);
    }
    Ok(())
}

#[test]
fn partial_catalog_recovers_existing_projects_and_preserves_opt_out() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.execute_batch(
        "CREATE TABLE projects(id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT UNIQUE NOT NULL);
         INSERT INTO projects(id,path) VALUES(7,'existing');",
    )?;
    let tx = catalog_tx(&mut db)?;
    tx.execute("INSERT INTO project_names VALUES(7,'label')", [])?;
    tx.execute("INSERT INTO memory_disabled VALUES('existing')", [])?;
    tx.commit()?;
    let tx = catalog_tx(&mut db)?;
    assert_eq!(
        tx.execute("DELETE FROM projects WHERE id=7 AND path='existing'", [])?,
        1
    );
    tx.commit()?;
    let count = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0));
    assert_eq!(count("SELECT count(*) FROM project_names")?, 0);
    assert_eq!(count("SELECT count(*) FROM memory_disabled")?, 1);
    Ok(())
}
