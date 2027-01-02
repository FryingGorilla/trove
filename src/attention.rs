//! What waits for you, by the page where you deal with it. The menu puts a dot
//! on those pages. Only what needs you to do something counts: not news, not
//! what is merely unread.
use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::Connection;
use serde_json::{Map, Value, json};

use crate::error::Result;
use crate::prefs::secret;
use crate::store::Db;
use crate::{ai, inbox, monitor, pair, school, vault};

fn count(n: usize, one: &str, many: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{n} {many}")),
    }
}

/// Why each page needs you, for the pages that do.
fn found(conn: &Connection, dir: &Path) -> Result<Map<String, Value>> {
    let approvals: i64 = conn.query_row("SELECT count(*) FROM ai_pending", [], |r| r.get(0))?;
    let mut home: Vec<String> = count(
        approvals as usize,
        "change waits for your approval",
        "changes wait for your approval",
    )
    .into_iter()
    .collect();
    for computer in pair::waiting(conn)? {
        home.push(format!(
            "{} asks to be paired",
            computer["name"].as_str().unwrap_or("A computer")
        ));
    }

    // Something important that you have read no longer asks for you.
    let chats = inbox::needs_you(conn)?
        .iter()
        .filter(|t| t["label"] == "reply" || t["unseen"].as_i64() > Some(0))
        .count();
    let mut messages: Vec<String> =
        count(chats, "conversation needs you", "conversations need you")
            .into_iter()
            .collect();
    let lapsed = secret(conn, "bridges.problem");
    if !lapsed.is_empty() {
        messages.push(lapsed);
    }

    let school: Vec<String> = school::needs_you(conn).into_iter().collect();

    let waiting = |unseen: u8| {
        let sql = "SELECT count(*) FROM chats WHERE unseen = ?1";
        conn.query_row(sql, [unseen], |r| r.get::<_, i64>(0))
    };
    let asks = count(
        waiting(ai::ASKS)? as usize,
        "chat needs your yes or no",
        "chats need your yes or no",
    );
    let ready = count(
        waiting(ai::READY)? as usize,
        "answer is ready",
        "answers are ready",
    );
    let chat: Vec<String> = asks.into_iter().chain(ready).collect();

    let mut settings = Vec::new();
    let backup: Value = serde_json::from_str(&secret(conn, "backup.status")).unwrap_or_default();
    if backup["state"] == "failed" {
        settings.push("The offsite backup failed".to_string());
    }
    if backup["nearly_full"] == true {
        settings.push("The backup storage is nearly full".to_string());
    }
    settings.extend(monitor::backup_warning(dir).map(String::from));
    settings.extend(vault::needs_you(conn, dir).map(String::from));
    if !secret(conn, "google.problem").is_empty() {
        settings.push("Google Calendar keeps failing to sync".to_string());
    }

    let mut pages = Map::new();
    for (page, why) in [
        ("home", home),
        ("inbox", messages),
        ("school", school),
        ("chat", chat),
        ("settings", settings),
    ] {
        if !why.is_empty() {
            pages.insert(page.into(), json!(why));
        }
    }
    Ok(pages)
}

async fn show(dir: PathBuf, db: Db) -> Result<Json<Value>> {
    Ok(Json(Value::Object(found(&db.lock(), &dir)?)))
}

pub fn routes(dir: &Path) -> Router<Db> {
    let dir = dir.to_owned();
    Router::new().route(
        "/api/attention",
        get(move |State(db): State<Db>| show(dir.clone(), db)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::keep_secret;

    #[test]
    fn a_dot_only_where_something_waits() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let conn = db.lock();
        assert!(found(&conn, dir.path()).unwrap().contains_key("settings"));
        let backups = dir.path().join("backups");
        let today = chrono::Local::now().date_naive();
        let path =
            |days| backups.join(format!("daily-{}.db", today - chrono::Duration::days(days)));
        std::fs::File::create(path(0)).unwrap();
        std::fs::write(backups.join("before-restore.db"), "saved").unwrap();
        std::fs::write(backups.join("daily-incomplete.db"), "writing").unwrap();
        std::fs::write(path(0).with_extension("tmp"), "writing").unwrap();
        std::fs::create_dir(path(1)).unwrap();
        std::os::unix::fs::symlink(backups.join("before-restore.db"), path(2)).unwrap();
        assert!(found(&conn, dir.path()).unwrap().contains_key("settings"));
        drop(conn);
        crate::backup::daily(&db, &backups).unwrap();
        let conn = db.lock();
        assert!(found(&conn, dir.path()).unwrap().is_empty());
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(49 * 3600);
        std::fs::File::open(path(0))
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(
            found(&conn, dir.path()).unwrap()["settings"],
            json!(["No daily database snapshot in the last two days. Check Settings → Server."])
        );
        let status = json!({ "state": "failed" }).to_string();
        keep_secret(&conn, "backup.status", &status).unwrap();
        conn.execute(
            "INSERT INTO pair_requests (at, name, url, token, mac)
             VALUES (unixepoch(), 'pc', 'http://100.64.0.1', 't', '')",
            [],
        )
        .unwrap();
        let pages = found(&conn, dir.path()).unwrap();
        assert_eq!(pages.keys().collect::<Vec<_>>(), ["home", "settings"]);
        assert_eq!(pages["home"][0], "pc asks to be paired");
    }
}
