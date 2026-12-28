//! Errors, kept in the database so they can be read in the interface.
use std::sync::OnceLock;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::store::{Db, Module};

const KEEP: i64 = 300;

pub const MODULE: Module = Module {
    name: "log",
    migrations: &["CREATE TABLE errors (
        id INTEGER PRIMARY KEY,
        at TEXT NOT NULL DEFAULT (datetime('now')),
        source TEXT NOT NULL,
        message TEXT NOT NULL)"],
    tables: &[],
    routes,
};

static DB: OnceLock<Db> = OnceLock::new();

pub fn keep_in(db: Db) {
    let _ = DB.set(db);
}

/// Prints the error and keeps it. Never call this while holding the database.
pub fn error(source: &str, message: &str) {
    eprintln!("{source}: {message}");
    if let Some(db) = DB.get() {
        store(db, source, message);
    }
}

fn store(db: &Db, source: &str, message: &str) {
    let message: String = message.chars().take(2000).collect();
    let conn = db.lock();
    let _ = conn.execute(
        "INSERT INTO errors (source, message) VALUES (?1, ?2)",
        (source, message),
    );
    let _ = conn.execute(
        "DELETE FROM errors WHERE id <= (SELECT max(id) FROM errors) - ?1",
        [KEEP],
    );
}

#[derive(Serialize)]
struct Entry {
    id: i64,
    at: String,
    source: String,
    message: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    message: String,
}

async fn list(State(db): State<Db>) -> Result<Json<Vec<Entry>>> {
    let conn = db.lock();
    let mut query =
        conn.prepare("SELECT id, at, source, message FROM errors ORDER BY id DESC LIMIT 100")?;
    let entries = query
        .query_map([], |r| {
            Ok(Entry {
                id: r.get(0)?,
                at: r.get(1)?,
                source: r.get(2)?,
                message: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(entries))
}

/// Errors in the interface itself.
async fn report(State(db): State<Db>, Json(report): Json<Report>) -> StatusCode {
    store(&db, "browser", &report.message);
    StatusCode::NO_CONTENT
}

async fn clear(State(db): State<Db>) -> Result<StatusCode> {
    db.lock().execute("DELETE FROM errors", [])?;
    Ok(StatusCode::NO_CONTENT)
}

fn routes() -> Router<Db> {
    Router::new().route("/api/errors", get(list).post(report).delete(clear))
}
