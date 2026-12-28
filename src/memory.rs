//! What the planner and the other models remember about you: short lines that
//! you can read, edit and delete, and switch off.
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

/// More than this would crowd out the conversation.
const MOST: usize = 100;
const LONGEST: usize = 500;
/// How you like to live and be talked to comes first; goals and facts too.
pub const KINDS: [&str; 5] = ["routine", "preference", "chat", "goal", "fact"];

pub const MODULE: Module = Module {
    name: "memory",
    migrations: &[
        "CREATE TABLE memory (id INTEGER PRIMARY KEY, text TEXT NOT NULL);
        CREATE TABLE memory_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            enabled INTEGER NOT NULL,
            change TEXT NOT NULL)",
        "ALTER TABLE memory ADD COLUMN kind TEXT NOT NULL DEFAULT 'fact';
         ALTER TABLE memory ADD COLUMN updated TEXT NOT NULL DEFAULT ''",
    ],
    tables: &["memory", "memory_settings"],
    routes,
};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Changing {
    /// Models may change it without asking.
    Allow,
    Ask,
    Deny,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub change: Changing,
}

#[derive(Serialize)]
pub struct Entry {
    pub id: i64,
    pub text: String,
    pub kind: String,
    /// The day it was last written.
    pub updated: String,
}

pub fn settings(conn: &Connection) -> rusqlite::Result<Settings> {
    let found = conn
        .query_row(
            "SELECT enabled, change FROM memory_settings WHERE id = 1",
            [],
            |r| {
                let change = match r.get::<_, String>(1)?.as_str() {
                    "allow" => Changing::Allow,
                    "deny" => Changing::Deny,
                    _ => Changing::Ask,
                };
                Ok(Settings {
                    enabled: r.get(0)?,
                    change,
                })
            },
        )
        .optional()?;
    Ok(found.unwrap_or(Settings {
        enabled: true,
        change: Changing::Ask,
    }))
}

pub fn entries(conn: &Connection) -> rusqlite::Result<Vec<Entry>> {
    conn.prepare("SELECT id, text, kind, updated FROM memory ORDER BY kind, id")?
        .query_map([], |r| {
            Ok(Entry {
                id: r.get(0)?,
                text: r.get(1)?,
                kind: r.get(2)?,
                updated: r.get(3)?,
            })
        })?
        .collect()
}

fn clean(text: &str) -> Result<String> {
    // One line each: it goes into the models' instructions as a list.
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || line.chars().count() > LONGEST {
        return Err(Error::Bad(format!("need 1 to {LONGEST} characters")));
    }
    Ok(line)
}

pub fn add(conn: &Connection, kind: &str, text: &str) -> Result<i64> {
    let line = clean(text)?;
    let kind = if KINDS.contains(&kind) { kind } else { "fact" };
    if entries(conn)?.len() >= MOST {
        return Err(Error::Bad("the memory is full".into()));
    }
    conn.execute(
        "INSERT INTO memory (text, kind, updated) VALUES (?1, ?2, date('now'))",
        (line, kind),
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn rewrite(conn: &Connection, id: i64, text: &str) -> Result<StatusCode> {
    changed(conn.execute(
        "UPDATE memory SET text = ?1, updated = date('now') WHERE id = ?2",
        (clean(text)?, id),
    )?)
}

pub fn forget(conn: &Connection, id: i64) -> Result<StatusCode> {
    changed(conn.execute("DELETE FROM memory WHERE id = ?1", [id])?)
}

#[derive(Serialize)]
struct All {
    #[serde(flatten)]
    settings: Settings,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    text: String,
    #[serde(default)]
    kind: String,
}

async fn all(State(db): State<Db>) -> Result<Json<All>> {
    let conn = db.lock();
    Ok(Json(All {
        settings: settings(&conn)?,
        entries: entries(&conn)?,
    }))
}

async fn configure(State(db): State<Db>, Json(s): Json<Settings>) -> Result<StatusCode> {
    save(&db.lock(), &s)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn save(conn: &Connection, s: &Settings) -> Result<()> {
    let change = match s.change {
        Changing::Allow => "allow",
        Changing::Ask => "ask",
        Changing::Deny => "deny",
    };
    conn.execute(
        "INSERT OR REPLACE INTO memory_settings VALUES (1, ?1, ?2)",
        (s.enabled, change),
    )?;
    Ok(())
}

async fn new(State(db): State<Db>, Json(line): Json<Line>) -> Result<impl IntoResponse> {
    Ok(created(add(&db.lock(), &line.kind, &line.text)?))
}

async fn edit(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(line): Json<Line>,
) -> Result<StatusCode> {
    rewrite(&db.lock(), id, &line.text)
}

async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    forget(&db.lock(), id)
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/memory", get(all).put(configure))
        .route("/api/memory/entries", post(new))
        .route("/api/memory/entries/{id}", put(edit).delete(remove))
}
