//! Export and restore of every module's data as JSON, and daily snapshots of the
//! database.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Local;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, params_from_iter};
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

/// Takes today's snapshot if it is missing and drops the oldest ones.
fn daily(db: &Db, dir: &Path) -> Result<()> {
    let path = dir.join(format!("daily-{}.db", Local::now().date_naive()));
    if !path.exists() {
        snapshot(&db.lock(), &path)?;
    }
    let mut old: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            name.starts_with("daily-") && name.ends_with(".db")
        })
        .collect();
    old.sort();
    for path in old.iter().take(old.len().saturating_sub(KEEP)) {
        std::fs::remove_file(path)?;
    }
    Ok(())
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
