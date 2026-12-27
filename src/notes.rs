//! Plain-text notes. The first line serves as the title.
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

pub const MODULE: Module = Module {
    name: "notes",
    migrations: &["CREATE TABLE notes (
        id INTEGER PRIMARY KEY,
        body TEXT NOT NULL,
        updated_at TEXT NOT NULL DEFAULT (datetime('now')))"],
    tables: &["notes"],
    routes,
};

#[derive(Serialize)]
struct Note {
    id: i64,
    body: String,
    updated: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    body: String,
}

impl Text {
    fn check(self) -> Result<String> {
        if self.body.trim().is_empty() {
            return Err(Error::Bad("empty note".into()));
        }
        Ok(self.body)
    }
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/notes", get(list).post(add))
        .route("/api/notes/{id}", put(replace).delete(remove))
}

async fn list(State(db): State<Db>) -> Result<Json<Vec<Note>>> {
    let conn = db.lock();
    let mut query =
        conn.prepare("SELECT id, body, updated_at FROM notes ORDER BY updated_at DESC, id DESC")?;
    let notes = query
        .query_map([], |r| {
            Ok(Note {
                id: r.get(0)?,
                body: r.get(1)?,
                updated: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(notes))
}

async fn add(State(db): State<Db>, Json(text): Json<Text>) -> Result<impl IntoResponse> {
    let body = text.check()?;
    let conn = db.lock();
    conn.execute("INSERT INTO notes (body) VALUES (?1)", [body])?;
    Ok(created(conn.last_insert_rowid()))
}

async fn replace(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(text): Json<Text>,
) -> Result<StatusCode> {
    let body = text.check()?;
    changed(db.lock().execute(
        "UPDATE notes SET body = ?1, updated_at = datetime('now') WHERE id = ?2",
        (body, id),
    )?)
}

async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(db.lock().execute("DELETE FROM notes WHERE id = ?1", [id])?)
}
