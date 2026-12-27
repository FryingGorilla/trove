//! The todo list; a due date places an item in the day/week plan.
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, patch};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::day;
use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

pub const MODULE: Module = Module {
    name: "todos",
    migrations: &["CREATE TABLE todos (
        id INTEGER PRIMARY KEY,
        title TEXT NOT NULL,
        due TEXT NOT NULL DEFAULT '',
        done_at TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL DEFAULT (datetime('now')))"],
    tables: &["todos"],
    routes,
};

#[derive(Serialize)]
struct Todo {
    id: i64,
    title: String,
    due: String,
    done: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
    title: String,
    #[serde(default)]
    due: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    title: Option<String>,
    due: Option<String>,
    done: Option<bool>,
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/todos", get(list).post(add))
        .route("/api/todos/{id}", patch(change).delete(remove))
}

/// Open items, plus what was finished in the last day so it can be undone.
async fn list(State(db): State<Db>) -> Result<Json<Vec<Todo>>> {
    let conn = db.lock();
    let mut query = conn.prepare(
        "SELECT id, title, due, done_at != '' FROM todos
         WHERE done_at = '' OR done_at > datetime('now', '-1 day')
         ORDER BY done_at != '', due = '', due, id",
    )?;
    let todos = query
        .query_map([], |r| {
            Ok(Todo {
                id: r.get(0)?,
                title: r.get(1)?,
                due: r.get(2)?,
                done: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(todos))
}

async fn add(State(db): State<Db>, Json(new): Json<New>) -> Result<impl IntoResponse> {
    let title = new.title.trim();
    if title.is_empty() || !(new.due.is_empty() || day(&new.due).is_some()) {
        return Err(Error::Bad(
            "need a title, and due as YYYY-MM-DD or empty".into(),
        ));
    }
    let conn = db.lock();
    conn.execute(
        "INSERT INTO todos (title, due) VALUES (?1, ?2)",
        (title, &new.due),
    )?;
    Ok(created(conn.last_insert_rowid()))
}

async fn change(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(c): Json<Change>,
) -> Result<StatusCode> {
    let empty_title = c.title.as_ref().is_some_and(|t| t.trim().is_empty());
    let bad_date = c
        .due
        .as_ref()
        .is_some_and(|d| !d.is_empty() && day(d).is_none());
    if empty_title || bad_date {
        return Err(Error::Bad("empty title or bad date".into()));
    }
    changed(db.lock().execute(
        "UPDATE todos SET
             title = coalesce(?1, title),
             due = coalesce(?2, due),
             done_at = CASE ?3 WHEN 1 THEN datetime('now') WHEN 0 THEN '' ELSE done_at END
         WHERE id = ?4",
        (c.title, c.due, c.done, id),
    )?)
}

async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(db.lock().execute("DELETE FROM todos WHERE id = ?1", [id])?)
}
