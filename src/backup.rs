//! Export and restore of every module's data as JSON, and daily snapshots of the
//! database.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Local;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::store::{Db, Module};

const VERSION: u32 = 1;
const KEEP: usize = 14;

#[derive(Serialize, Deserialize)]
pub(crate) struct Dump {
    version: u32,
    tables: BTreeMap<String, Vec<Map<String, Value>>>,
}

pub(crate) fn export(conn: &mut Connection, tables: &[&str]) -> Result<Dump> {
    // One transaction, so the tables agree with each other.
    let tx = conn.transaction()?;
    let mut dump = Dump {
        version: VERSION,
        tables: BTreeMap::new(),
    };
    for table in tables {
        let mut query = tx.prepare(&format!("SELECT * FROM {table}"))?;
        let columns: Vec<String> = query.column_names().map(|c| c.to_string()).collect();
        let mut rows = query.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mut record = Map::new();
            for (i, column) in columns.iter().enumerate() {
                let value = match row.get::<_, Sql>(i)? {
                    Sql::Null => Value::Null,
                    Sql::Integer(n) => n.into(),
                    Sql::Real(n) => n.into(),
                    Sql::Text(s) => s.into(),
                    Sql::Blob(_) => return Err(Error::Internal("cannot export a blob".into())),
                };
                record.insert(column.clone(), value);
            }
            out.push(record);
        }
        dump.tables.insert(table.to_string(), out);
    }
    Ok(dump)
}

fn sql_value(value: &Value) -> Option<Sql> {
    match value {
        Value::Null => Some(Sql::Null),
        Value::Number(n) => n
            .as_i64()
            .map(Sql::Integer)
            .or_else(|| n.as_f64().map(Sql::Real)),
        Value::String(s) => Some(Sql::Text(s.clone())),
        _ => None,
    }
}

/// Replaces the contents of every table, or changes nothing.
fn restore(conn: &mut Connection, tables: &[&str], dump: &Dump) -> Result<()> {
    let bad = |why: String| Error::Bad(format!("nothing changed: {why}"));
    if dump.version != VERSION {
        return Err(bad(format!("unsupported export version {}", dump.version)));
    }
    // Older exports predate one-day lesson edits.
    if let Some(missing) = tables
        .iter()
        .find(|t| **t != "school_edits" && !dump.tables.contains_key(**t))
    {
        return Err(bad(format!("not a full export: {missing} is missing")));
    }
    let tx = conn.transaction()?;
    for table in tables.iter().rev() {
        tx.execute(&format!("DELETE FROM {table}"), [])?;
    }
    for table in tables {
        let known: Vec<String> = tx
            .prepare(&format!("SELECT * FROM {table}"))?
            .column_names()
            .map(|c| c.to_string())
            .collect();
        for record in dump.tables.get(*table).into_iter().flatten() {
            let mut columns = Vec::new();
            let mut values = Vec::new();
            for (column, value) in record {
                // Column names go into the SQL text: accept only real ones.
                if !known.contains(column) {
                    return Err(bad(format!("{table} has no column {column:?}")));
                }
                columns.push(column.as_str());
                values.push(sql_value(value).ok_or_else(|| bad(format!("bad {table}.{column}")))?);
            }
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                columns.join(","),
                vec!["?"; columns.len()].join(",")
            );
            tx.execute(&sql, params_from_iter(values))
                .map_err(|e| bad(format!("{table}: {e}")))?;
        }
    }
    // Older exports kept the number of a task after deletion. SQLite can reuse it.
    if tables.contains(&"school_tasks") {
        tx.execute(
            "UPDATE school_tasks SET todo=0 WHERE todo NOT IN (SELECT id FROM todos)",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Writes a consistent copy of the database to `path`.
fn snapshot(conn: &Connection, path: &Path) -> Result<()> {
    let tmp = path.with_extension("tmp");
    if tmp.exists() {
        std::fs::remove_file(&tmp)?;
    }
    conn.execute("VACUUM INTO ?1", [tmp.to_string_lossy()])?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Check a standalone SQLite copy without opening it for writing.
pub(crate) fn check_snapshot(path: &Path) -> Result<()> {
    let intact = || -> Result<bool> {
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.len() < 512 {
            return Ok(false);
        }
        for suffix in ["-wal", "-journal"] {
            let mut sidecar = path.as_os_str().to_os_string();
            sidecar.push(suffix);
            match std::fs::symlink_metadata(sidecar) {
                Ok(meta) if !meta.is_file() || meta.len() != 0 => return Ok(false),
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let integrity: String = conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
        Ok(integrity == "ok"
            && conn.query_row("PRAGMA page_count", [], |r| r.get::<_, i64>(0))? > 0)
    };
    if intact().unwrap_or(false) {
        Ok(())
    } else {
        Err(Error::Internal(
            "The SQLite snapshot failed its integrity check.".into(),
        ))
    }
}

#[derive(PartialEq)]
pub(crate) struct Daily {
    pub name: String,
    day: chrono::NaiveDate,
    pub made: SystemTime,
    identity: String,
}

impl Daily {
    pub fn recent(&self) -> bool {
        Local::now().date_naive() - self.day <= chrono::Duration::days(2)
            && self
                .made
                .elapsed()
                .is_ok_and(|age| age <= Duration::from_secs(48 * 3600))
    }

    pub fn verified(&self, dir: &Path) -> bool {
        std::fs::read_to_string(dir.join(".daily-verified"))
            .is_ok_and(|identity| identity == self.identity)
    }
}

/// Daily snapshot candidates, oldest first. This only inspects metadata.
pub(crate) fn dailies(dir: &Path) -> std::io::Result<Vec<Daily>> {
    use std::os::unix::fs::MetadataExt;
    let mut copies = Vec::new();
    let today = Local::now().date_naive();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(day) = name
            .strip_prefix("daily-")
            .and_then(|n| n.strip_suffix(".db"))
            .and_then(crate::day)
        else {
            continue;
        };
        if day > today {
            continue;
        }
        // DirEntry::metadata doesn't follow symbolic links.
        let meta = entry.metadata()?;
        if meta.is_file() && meta.len() > 0 {
            copies.push(Daily {
                identity: format!(
                    "{name} {} {} {} {} {}",
                    meta.dev(),
                    meta.ino(),
                    meta.len(),
                    meta.ctime(),
                    meta.ctime_nsec()
                ),
                name,
                day,
                made: meta.modified()?,
            });
        }
    }
    copies.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(copies)
}

/// Takes today's snapshot if it is missing and drops the oldest ones.
pub(crate) fn daily(db: &Db, dir: &Path) -> Result<()> {
    let path = dir.join(format!("daily-{}.db", Local::now().date_naive()));
    let published = match path.symlink_metadata() {
        Ok(meta) if !meta.is_file() => {
            return Err(Error::Internal(
                "daily snapshot is not a regular file".into(),
            ));
        }
        Ok(meta) if meta.len() > 0 => false,
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {
            let staged = path.with_extension("unchecked");
            snapshot(&db.lock(), &staged)?;
            check_snapshot(&staged)?;
            std::fs::rename(staged, &path)?;
            true
        }
    };
    let old = dailies(dir)?;
    let Some(latest) = old.last().filter(|copy| copy.recent()) else {
        return Err(Error::Internal(
            "No recent daily snapshot. Keeping older copies.".into(),
        ));
    };
    if !latest.verified(dir) {
        if dir.join(&latest.name) != path || (!published && check_snapshot(&path).is_err()) {
            return Err(Error::Internal(
                "The daily snapshot failed its integrity check. Keeping it and older copies."
                    .into(),
            ));
        }
        let verified = dir.join(".daily-verified");
        let tmp = verified.with_extension("tmp");
        std::fs::write(&tmp, &latest.identity)?;
        std::fs::rename(tmp, verified)?;
    }
    for copy in old.iter().take(old.len().saturating_sub(KEEP)) {
        std::fs::remove_file(dir.join(&copy.name))?;
    }
    Ok(())
}

#[test]
fn an_interrupted_daily_snapshot_is_replaced_before_retention() {
    let root = tempfile::tempdir().unwrap();
    let (db, _) = crate::database(root.path()).unwrap();
    let dir = root.path().join("backups");
    let today = Local::now().date_naive();
    let copy = |days| dir.join(format!("daily-{}.db", today - chrono::Duration::days(days)));
    for day in 1..=KEEP {
        std::fs::write(copy(day as i64), "earlier").unwrap();
    }
    let empty = copy(KEEP as i64 + 1);
    std::fs::write(&empty, "").unwrap();
    std::fs::write(copy(0), "").unwrap();
    std::fs::write(copy(0).with_extension("tmp"), "interrupted").unwrap();
    daily(&db, &dir).unwrap();
    let copies = dailies(&dir).unwrap();
    assert_eq!(copies.len(), KEEP);
    assert!(copies.last().unwrap().recent());
    assert!(
        std::fs::read(copy(0))
            .unwrap()
            .starts_with(b"SQLite format 3")
    );
    assert!(empty.exists());
    assert!(copy(KEEP as i64 - 1).exists());
    assert!(copies.last().unwrap().verified(&dir));

    // Keep a nonempty broken snapshot and suspend retention.
    let today = copy(0);
    std::fs::File::options()
        .write(true)
        .open(&today)
        .unwrap()
        .set_len(512)
        .unwrap();
    let corrupt = std::fs::read(&today).unwrap();
    let past = copy(KEEP as i64);
    std::fs::write(&past, "older copy").unwrap();
    assert!(daily(&db, &dir).is_err());
    assert!(!dailies(&dir).unwrap().last().unwrap().verified(&dir));
    assert_eq!(std::fs::read(today).unwrap(), corrupt);
    assert!(past.exists());
}

/// Keeps the daily snapshots up to date. It never returns.
pub async fn run(db: Db, dir: PathBuf) {
    loop {
        if let Err(Error::Internal(why) | Error::Bad(why)) = daily(&db, &dir) {
            crate::log::error("backup", &why);
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

/// Export and restore for the tables of the given modules. Before a restore, the
/// current data is saved in `dir`.
pub fn routes(dir: &Path, modules: &[Module]) -> Router<Db> {
    let tables: Arc<[&str]> = modules
        .iter()
        .flat_map(|m| m.tables.iter().copied())
        .collect();
    let dir: Arc<Path> = dir.into();
    let export_tables = tables.clone();
    Router::new()
        .route(
            "/api/export",
            get(move |State(db): State<Db>| async move {
                let dump = export(&mut db.lock(), &export_tables)?;
                let name = format!(
                    "attachment; filename=\"trove-{}.json\"",
                    Local::now().date_naive()
                );
                Ok::<_, Error>(([(header::CONTENT_DISPOSITION, name)], Json(dump)).into_response())
            }),
        )
        .route(
            "/api/restore",
            post(
                move |State(db): State<Db>, Json(dump): Json<Dump>| async move {
                    let mut conn = db.lock();
                    snapshot(&conn, &dir.join("before-restore.db"))?;
                    restore(&mut conn, &tables, &dump)?;
                    Ok::<_, Error>(StatusCode::NO_CONTENT)
                },
            )
            .layer(DefaultBodyLimit::max(256 << 20)),
        )
}
