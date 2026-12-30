//! Which build is running, and when each one arrived.
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::prefs::{keep_secret, secret};
use crate::store::Db;

/// "1a2b3c4 2026-12-30", as `deploy/deploy.sh` sets it: the last commit that
/// changed the program, and its day. A "+" marks changes not committed.
const VERSION: &str = match option_env!("TROVE_VERSION") {
    Some(version) => version,
    None => "unreleased",
};

#[derive(Serialize, Deserialize)]
struct Install {
    version: String,
    /// When it first ran here, in seconds since 1970.
    at: i64,
}

fn history(conn: &Connection) -> Vec<Install> {
    serde_json::from_str(&secret(conn, "version.history")).unwrap_or_default()
}

/// Adds `version` to the history, unless it is the one that ran last.
fn record(conn: &Connection, version: &str, at: i64) -> Result<()> {
    let mut installs = history(conn);
    if installs.first().is_some_and(|i| i.version == version) {
        return Ok(());
    }
    installs.insert(
        0,
        Install {
            version: version.into(),
            at,
        },
    );
    installs.truncate(10);
    let text = serde_json::to_string(&installs).map_err(|e| Error::Internal(e.to_string()))?;
    keep_secret(conn, "version.history", &text)
}

/// Notes at start-up that this build is here.
pub fn note(db: &Db) {
    if let Err(Error::Internal(why) | Error::Bad(why)) =
        record(&db.lock(), VERSION, chrono::Utc::now().timestamp())
    {
        crate::log::error("version", &why);
    }
}

async fn show(State(db): State<Db>) -> Json<Value> {
    Json(json!({ "version": VERSION, "installs": history(&db.lock()) }))
}

pub fn routes() -> Router<Db> {
    Router::new().route("/api/version", get(show))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_new_build_is_noted_once() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let conn = db.lock();
        record(&conn, "a", 1).unwrap();
        record(&conn, "a", 2).unwrap();
        record(&conn, "b", 3).unwrap();
        let seen: Vec<_> = history(&conn)
            .into_iter()
            .map(|i| (i.version, i.at))
            .collect();
        assert_eq!(seen, [("b".to_string(), 3), ("a".to_string(), 1)]);
    }
}
