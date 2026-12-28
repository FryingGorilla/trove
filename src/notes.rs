//! Notes: a title and Markdown text, a colour, pinned or archived, with
//! drawings, pictures and recordings. Deleted ones wait a month in a trash, and
//! earlier texts are kept.
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

/// Only kinds a browser shows or plays; never anything it would run.
const KINDS: [&str; 7] = [
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "audio/webm",
    "audio/ogg",
    "audio/mp4",
];

pub const MODULE: Module = Module {
    name: "notes",
    migrations: &[
        "CREATE TABLE notes (
            id INTEGER PRIMARY KEY,
            body TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT (datetime('now')))",
        "ALTER TABLE notes ADD COLUMN title TEXT NOT NULL DEFAULT '';
         ALTER TABLE notes ADD COLUMN items TEXT NOT NULL DEFAULT '[]';
         ALTER TABLE notes ADD COLUMN color INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE notes ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
         CREATE TABLE note_files (
            id INTEGER PRIMARY KEY,
            note_id INTEGER NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
            mime TEXT NOT NULL,
            data TEXT NOT NULL)",
        // Checklists become lines of the text.
        "UPDATE notes SET items = '[]', body = trim((SELECT group_concat(
             '- [' || CASE WHEN json_extract(value, '$.done') THEN 'x' ELSE ' ' END || '] '
             || json_extract(value, '$.text'), char(10)) FROM json_each(notes.items))
             || char(10) || body, char(10)) WHERE items != '[]';
         ALTER TABLE notes ADD COLUMN deleted TEXT NOT NULL DEFAULT '';
         CREATE TABLE note_versions (
            id INTEGER PRIMARY KEY,
            note_id INTEGER NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            saved TEXT NOT NULL DEFAULT (datetime('now')))",
    ],
    tables: &["notes", "note_files", "note_versions"],
    routes,
};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Text {
    pub title: String,
    pub body: String,
    pub color: u8,
    pub pinned: bool,
    pub archived: bool,
}

#[derive(Serialize)]
struct File {
    id: i64,
    mime: String,
}

#[derive(Serialize)]
struct Note {
    id: i64,
    title: String,
    body: String,
    color: u8,
    pinned: bool,
    archived: bool,
    updated: String,
    deleted: bool,
    files: Vec<File>,
}

pub fn insert(conn: &Connection, t: &Text) -> Result<i64> {
    conn.execute(
        "INSERT INTO notes (title, body, color, pinned, archived) VALUES (?1, ?2, ?3, ?4, ?5)",
        (&t.title, &t.body, t.color, t.pinned, t.archived),
    )?;
    Ok(conn.last_insert_rowid())
}

/// Keeps the text a note has now, if it is about to be lost. With `always`
/// false, at most one in ten minutes, so that typing does not fill the history.
fn remember(conn: &Connection, id: i64, title: &str, body: &str, always: bool) -> Result<()> {
    conn.execute(
        "INSERT INTO note_versions (note_id, title, body)
         SELECT id, title, body FROM notes
         WHERE id = ?1 AND (title != ?2 OR body != ?3) AND (title != '' OR body != '')
           AND (?4 OR NOT EXISTS (SELECT 1 FROM note_versions
               WHERE note_id = ?1 AND saved > datetime('now', '-10 minutes')))",
        (id, title, body, always),
    )?;
    conn.execute(
        "DELETE FROM note_versions WHERE note_id = ?1 AND id NOT IN
             (SELECT id FROM note_versions WHERE note_id = ?1 ORDER BY id DESC LIMIT 30)",
        [id],
    )?;
    Ok(())
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/notes", get(list).post(add))
        .route("/api/notes/{id}", put(replace).delete(remove))
        .route("/api/notes/{id}/restore", post(restore))
        .route("/api/notes/{id}/versions", get(versions))
        .route("/api/notes/{id}/versions/{version}", post(revert))
        .route(
            "/api/notes/{id}/files",
            post(attach).layer(DefaultBodyLimit::max(16 << 20)),
        )
        .route("/api/note-files/{id}", get(file).delete(detach))
}

async fn list(State(db): State<Db>) -> Result<Json<Vec<Note>>> {
    let conn = db.lock();
    conn.execute(
        "DELETE FROM notes WHERE deleted != '' AND deleted < datetime('now', '-30 days')",
        [],
    )?;
    let mut query = conn.prepare(
        "SELECT id, title, body, color, pinned, archived, updated_at, deleted != '' FROM notes
         ORDER BY pinned DESC, updated_at DESC, id DESC",
    )?;
    let mut files =
        conn.prepare("SELECT id, mime FROM note_files WHERE note_id = ?1 ORDER BY id")?;
    let mut notes = query
        .query_map([], |r| {
            Ok(Note {
                id: r.get(0)?,
                title: r.get(1)?,
                body: r.get(2)?,
                color: r.get(3)?,
                pinned: r.get(4)?,
                archived: r.get(5)?,
                updated: r.get(6)?,
                deleted: r.get(7)?,
                files: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for note in &mut notes {
        note.files = files
            .query_map([note.id], |r| {
                Ok(File {
                    id: r.get(0)?,
                    mime: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(Json(notes))
}

async fn add(State(db): State<Db>, Json(text): Json<Text>) -> Result<impl IntoResponse> {
    Ok(created(insert(&db.lock(), &text)?))
}

async fn replace(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(t): Json<Text>,
) -> Result<StatusCode> {
    let conn = db.lock();
    remember(&conn, id, &t.title, &t.body, false)?;
    changed(conn.execute(
        "UPDATE notes SET title = ?1, body = ?2, color = ?3, pinned = ?4, archived = ?5,
             updated_at = datetime('now') WHERE id = ?6",
        (t.title, t.body, t.color, t.pinned, t.archived, id),
    )?)
}

/// Into the trash; from the trash, for good.
async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    let conn = db.lock();
    let binned = conn.execute(
        "UPDATE notes SET deleted = datetime('now') WHERE id = ?1 AND deleted = ''",
        [id],
    )?;
    if binned > 0 {
        return Ok(StatusCode::NO_CONTENT);
    }
    changed(conn.execute("DELETE FROM notes WHERE id = ?1", [id])?)
}

async fn restore(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(
        db.lock()
            .execute("UPDATE notes SET deleted = '' WHERE id = ?1", [id])?,
    )
}

#[derive(Serialize)]
struct Version {
    id: i64,
    title: String,
    body: String,
    saved: String,
}

async fn versions(State(db): State<Db>, Path(id): Path<i64>) -> Result<Json<Vec<Version>>> {
    let conn = db.lock();
    let mut query = conn.prepare(
        "SELECT id, title, body, saved FROM note_versions WHERE note_id = ?1 ORDER BY id DESC",
    )?;
    let found = query
        .query_map([id], |r| {
            Ok(Version {
                id: r.get(0)?,
                title: r.get(1)?,
                body: r.get(2)?,
                saved: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(found))
}

/// Goes back to an earlier text; the present one joins the history.
async fn revert(State(db): State<Db>, Path((id, version)): Path<(i64, i64)>) -> Result<StatusCode> {
    let conn = db.lock();
    let (title, body): (String, String) = conn
        .query_row(
            "SELECT title, body FROM note_versions WHERE id = ?1 AND note_id = ?2",
            (version, id),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    remember(&conn, id, &title, &body, true)?;
    changed(conn.execute(
        "UPDATE notes SET title = ?1, body = ?2, updated_at = datetime('now') WHERE id = ?3",
        (title, body, id),
    )?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    mime: String,
    /// Base64, kept as text so that export can carry it.
    data: String,
}

async fn attach(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(up): Json<Upload>,
) -> Result<impl IntoResponse> {
    if !KINDS.contains(&up.mime.as_str()) || STANDARD.decode(&up.data).is_err() {
        return Err(Error::Bad("only pictures and recordings".into()));
    }
    let conn = db.lock();
    let found = conn.execute(
        "INSERT INTO note_files (note_id, mime, data)
         SELECT id, ?2, ?3 FROM notes WHERE id = ?1",
        (id, up.mime, up.data),
    )?;
    if found == 0 {
        return Err(Error::NotFound);
    }
    Ok(created(conn.last_insert_rowid()))
}

async fn file(State(db): State<Db>, Path(id): Path<i64>) -> Result<impl IntoResponse> {
    let found: Option<(String, String)> = db
        .lock()
        .query_row(
            "SELECT mime, data FROM note_files WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (mime, data) = found.ok_or(Error::NotFound)?;
    // A restored export may hold any type.
    if !KINDS.contains(&mime.as_str()) {
        return Err(Error::NotFound);
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|e| Error::Internal(e.to_string()))?;
    Ok(([(header::CONTENT_TYPE, mime)], bytes))
}

async fn detach(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(
        db.lock()
            .execute("DELETE FROM note_files WHERE id = ?1", [id])?,
    )
}
