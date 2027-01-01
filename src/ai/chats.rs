//! Saved conversations.
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Ai, Message};
use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};
use crate::workspace::{Workspace, is_folder};

pub const MODULE: Module = Module {
    name: "chats",
    migrations: &[
        "CREATE TABLE chats (
        id INTEGER PRIMARY KEY,
        title TEXT NOT NULL,
        model TEXT NOT NULL,
        messages TEXT NOT NULL,
        updated_at TEXT NOT NULL DEFAULT (datetime('now')))",
        // What a model may do unasked, and changes that wait for you.
        "CREATE TABLE ai_rules (rule TEXT PRIMARY KEY, says TEXT NOT NULL);
     CREATE TABLE ai_pending (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        at TEXT NOT NULL DEFAULT (datetime('now')),
        title TEXT NOT NULL, reason TEXT NOT NULL, detail TEXT NOT NULL,
        why TEXT NOT NULL, tool TEXT NOT NULL, input TEXT NOT NULL)",
        // Its folder in the workspace.
        "ALTER TABLE chats ADD COLUMN workspace TEXT NOT NULL DEFAULT ''",
        // What you have not seen of it yet.
        "ALTER TABLE chats ADD COLUMN unseen INTEGER NOT NULL DEFAULT 0",
    ],
    tables: &["chats"],
    routes: Router::new,
};

/// What is unseen in a chat.
pub const SEEN: u8 = 0;
pub const READY: u8 = 1;
pub const ASKS: u8 = 2;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Save {
    pub model: String,
    pub messages: Vec<Message>,
    /// Its folder in the workspace, if it has one.
    #[serde(default)]
    pub workspace: String,
}

impl Save {
    /// The first line, or the name of a file sent without a word.
    pub fn title(&self) -> Result<String> {
        let first = self.messages.first();
        let line = first.and_then(|m| {
            let file = m.files.first().map(|f| f.name.as_str());
            m.content.trim().lines().next().or(file)
        });
        match line {
            Some(line) => Ok(line.chars().take(80).collect()),
            None => Err(Error::Bad("empty chat".into())),
        }
    }

    fn json(&self) -> Result<String> {
        if !(self.workspace.is_empty() || is_folder(&self.workspace)) {
            return Err(Error::Bad("bad folder".into()));
        }
        text(&self.messages)
    }

    fn insert(&self, db: &Db) -> Result<i64> {
        let (title, messages) = (self.title()?, self.json()?);
        let conn = db.lock();
        conn.execute(
            "INSERT INTO chats (title, model, messages, workspace) VALUES (?1, ?2, ?3, ?4)",
            (title, &self.model, messages, &self.workspace),
        )?;
        Ok(conn.last_insert_rowid())
    }

    fn update(&self, db: &Db, id: i64) -> Result<usize> {
        let (title, messages) = (self.title()?, self.json()?);
        Ok(db.lock().execute(
            "UPDATE chats SET title = ?1, model = ?2, messages = ?3, workspace = ?4,
             unseen = 0, updated_at = datetime('now') WHERE id = ?5",
            (title, &self.model, messages, &self.workspace, id),
        )?)
    }

    /// Keeps it where it was, or as a new one; says which.
    pub fn keep(&self, db: &Db, id: Option<i64>) -> Result<i64> {
        match id {
            Some(id) if self.update(db, id)? > 0 => Ok(id),
            _ => self.insert(db),
        }
    }
}

fn text(what: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(what).map_err(|e| Error::Internal(e.to_string()))
}

/// Adds a reply to its chat, unless that is gone or has gone on meanwhile.
pub(super) fn answered(db: &Db, id: i64, reply: &Message) -> Result<bool> {
    let added = db.lock().execute(
        "UPDATE chats SET messages = json_insert(messages, '$[#]', json(?2)),
             unseen = ?3, updated_at = datetime('now')
         WHERE id = ?1 AND json_extract(messages, '$[#-1].role') = 'user'",
        (id, text(reply)?, READY),
    )?;
    Ok(added > 0)
}

pub(super) fn mark(db: &Db, id: i64, unseen: u8) -> Result<()> {
    db.lock().execute(
        "UPDATE chats SET unseen = ?2, updated_at = iif(?2 = 0, updated_at, datetime('now'))
         WHERE id = ?1",
        (id, unseen),
    )?;
    Ok(())
}

async fn list(ai: Arc<Ai>, db: Db) -> Result<Json<Vec<Value>>> {
    let conn = db.lock();
    let mut query = conn.prepare(
        "SELECT id, title, model, unixepoch(updated_at), unseen FROM chats
         ORDER BY updated_at DESC, id DESC",
    )?;
    let chats = query
        .query_map([], |r| {
            let id: i64 = r.get(0)?;
            Ok(
                json!({ "id": id, "title": r.get::<_, String>(1)?, "model": r.get::<_, String>(2)?,
                "at": r.get::<_, i64>(3)?, "unseen": r.get::<_, u8>(4)?,
                "writing": ai.replies.of(id).is_some() }),
            )
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(chats))
}

async fn read(ai: Arc<Ai>, db: Db, id: i64) -> Result<Json<Value>> {
    // Looked for first: one that ends just now is in the messages then.
    let reply = ai.replies.of(id).map(|r| r.id.clone());
    let found: Option<(String, String, String)> = db
        .lock()
        .query_row(
            "SELECT model, messages, workspace FROM chats WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (model, messages, workspace) = found.ok_or(Error::NotFound)?;
    let messages: Value =
        serde_json::from_str(&messages).map_err(|e| Error::Internal(e.to_string()))?;
    Ok(Json(
        json!({ "model": model, "messages": messages, "workspace": workspace, "reply": reply }),
    ))
}

async fn add(State(db): State<Db>, Json(chat): Json<Save>) -> Result<impl IntoResponse> {
    Ok(created(chat.insert(&db)?))
}

async fn replace(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(chat): Json<Save>,
) -> Result<StatusCode> {
    changed(chat.update(&db, id)?)
}

async fn seen(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    mark(&db, id, SEEN)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A chat goes with its files, and with a reply that was on its way.
async fn remove(ai: Arc<Ai>, db: Db, id: i64) -> Result<StatusCode> {
    if let Some(reply) = ai.replies.of(id) {
        reply.stop();
    }
    let folder: Option<String> = db
        .lock()
        .query_row(
            "DELETE FROM chats WHERE id = ?1 RETURNING workspace",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let folder = folder.ok_or(Error::NotFound)?;
    if !folder.is_empty() {
        tokio::spawn(async move {
            let _ = ai.workspace.remove(&folder, "").await;
        });
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Clears away folders that no chat has any more: of temporary ones, and of any
/// whose end the workspace missed.
pub(crate) async fn tidy(db: Db, workspace: Workspace) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
        let Ok(folders) = workspace.folders().await else {
            continue;
        };
        let day_ago = chrono::Utc::now().timestamp() - 86400;
        for folder in folders.into_iter().filter(|f| f.at < day_ago) {
            let sql = "SELECT EXISTS (SELECT 1 FROM chats WHERE workspace = ?1)";
            let kept = db.lock().query_row(sql, [&folder.name], |r| r.get(0));
            if let Ok(false) = kept {
                let _ = workspace.remove(&folder.name, "").await;
            }
        }
    }
}

pub(super) fn routes(ai: &Arc<Ai>) -> Router<Db> {
    let (listing, reading, removing) = (ai.clone(), ai.clone(), ai.clone());
    Router::new()
        .route(
            "/api/chats",
            get(move |State(db): State<Db>| list(listing.clone(), db)).post(add),
        )
        .route(
            "/api/chats/{id}",
            get(move |State(db): State<Db>, Path(id)| read(reading.clone(), db, id))
                .put(replace)
                .delete(move |State(db): State<Db>, Path(id)| remove(removing.clone(), db, id)),
        )
        .route("/api/chats/{id}/seen", post(seen))
        .layer(DefaultBodyLimit::max(24 << 20))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_goes_to_a_chat_that_waits_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let chat = Save {
            model: "claude:haiku".into(),
            messages: vec![Message::said("Tere, \"õhtu\"".into())],
            workspace: String::new(),
        };
        let id = chat.keep(&db, None).unwrap();
        assert_eq!(chat.keep(&db, Some(id)).unwrap(), id);
        let reply = Message {
            content: "Hi\n\u{1F642}".into(),
            ..Message::empty("assistant")
        };
        assert!(answered(&db, id, &reply).unwrap());
        // It has its answer: a second one is not for it.
        assert!(!answered(&db, id, &reply).unwrap());
        let (messages, unseen): (String, u8) = db
            .lock()
            .query_row("SELECT messages, unseen FROM chats", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        let messages: Vec<Message> = serde_json::from_str(&messages).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "Tere, \"õhtu\"");
        assert_eq!(messages[1].content, reply.content);
        assert_eq!(unseen, READY);
        // Deleted meanwhile: it is kept as a new one.
        db.lock().execute("DELETE FROM chats", []).unwrap();
        assert!(!answered(&db, id, &reply).unwrap());
        assert!(chat.keep(&db, Some(id + 5)).is_ok());
    }
}
