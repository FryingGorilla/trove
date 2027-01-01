//! Vaultwarden beside Trove: whether it runs, where it is, and the token for
//! its own settings page. `deploy/vaultwarden.sh` installs it and leaves
//! `vaultwarden.json` in the data directory; Trove has no rights over the
//! system and changes nothing itself. To move in an existing vault, Trove only
//! keeps the upload: the same script puts it in place.
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio_stream::StreamExt;

use crate::error::Error;
use crate::store::Db;
use crate::{auth, offsite};

/// Where Vaultwarden listens, as the setup script configures it.
const LOCAL: &str = "http://127.0.0.1:8222";

/// The uploaded vault, waiting for the setup script.
const UPLOAD: &str = "vaultwarden-import";

/// Where `deploy/vaultwarden.sh` leaves the newest nightly copy, in a folder
/// named by its day, for Trove to send away with the rest.
pub const COPIES: &str = "/var/backups/vaultwarden";

/// Copies are made and sent every night. One of them may fail.
const PATIENCE: i64 = 2 * 86_400;

/// Whether these first bytes are of something the script can unpack.
fn check(head: &[u8]) -> Result<(), Error> {
    if head.starts_with(b"\x1f\x8b")
        || head.starts_with(b"PK\x03\x04")
        || head.starts_with(b"SQLite format 3\0")
        || head.get(257..262) == Some(b"ustar")
    {
        return Ok(());
    }
    Err(Error::Bad(
        if head.trim_ascii_start().starts_with(b"{") || head.starts_with(b"folder,") {
            "That is a password export: import it in the vault itself, under Tools > Import data."
        } else {
            "That is not a Vaultwarden data folder (.tar.gz, .tar or .zip) or its db.sqlite3."
        }
        .into(),
    ))
}

async fn receive(dir: &Path, body: Body) -> Result<(), Error> {
    let part = dir.join(format!("{UPLOAD}.part"));
    let written = async {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o600);
        let mut file = options.open(&part).await?;
        let mut head = Vec::new();
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(std::io::Error::other)?;
            if head.len() < 262 {
                head.extend(chunk.iter().take(262 - head.len()));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        check(&head)?;
        tokio::fs::rename(&part, dir.join(UPLOAD)).await?;
        Ok(())
    };
    let written = written.await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    written
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Setup {
    url: String,
    token: String,
}

fn setup(dir: &Path) -> Option<Setup> {
    serde_json::from_slice(&std::fs::read(dir.join("vaultwarden.json")).ok()?).ok()
}

fn made(file: &Path) -> Option<i64> {
    Some(file.metadata().ok()?.mtime())
}

/// The newest copy on this device: its folder's name and when it was made. A
/// folder without the database is no copy.
pub fn newest_copy(copies: &Path) -> Option<(String, i64)> {
    std::fs::read_dir(copies)
        .ok()?
        .flatten()
        .filter_map(|folder| {
            let at = made(&folder.path().join("db.sqlite3"))?;
            Some((folder.file_name().into_string().ok()?, at))
        })
        .max_by_key(|(_, at)| *at)
}

/// What is wrong with the copies: the newest one `here`, and the one known to be
/// `away` from this device. They are made since `set_up`.
fn overdue(set_up: i64, here: Option<i64>, away: Option<i64>, now: i64) -> Option<&'static str> {
    let old = |at: i64| now - at > PATIENCE;
    match here {
        None => old(set_up).then_some("Trove finds no copy of the password vault"),
        Some(at) if old(at) => Some("The newest copy of the password vault is over two days old"),
        _ => away
            .is_some_and(old)
            .then_some("The newest copy of the password vault off the device is over two days old"),
    }
}

/// Why the vault's copies need you, if they do.
pub fn needs_you(conn: &Connection, dir: &Path) -> Option<&'static str> {
    // Only watched if it is installed.
    if !Path::new("/etc/init.d/vaultwarden").exists() {
        return None;
    }
    let copies = Path::new(COPIES);
    // Set up only now, it has had no night yet. Once a copy was made, and with it
    // the folder above, there is no excuse for none.
    let set_up = match copies.parent().is_some_and(Path::exists) {
        true => 0,
        false => made(&dir.join("vaultwarden.json")).unwrap_or_default(),
    };
    overdue(
        set_up,
        newest_copy(copies).map(|(_, at)| at),
        offsite::vault_sent(conn),
        chrono::Utc::now().timestamp(),
    )
}

async fn status(dir: PathBuf, db: Db) -> Json<Value> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap_or_default();
    let ask = async |path: &str| -> Option<String> {
        let response = client.get(format!("{LOCAL}{path}")).send().await.ok()?;
        response
            .status()
            .is_success()
            .then_some(response.text().await.ok()?)
    };
    let running = ask("/alive").await.is_some();
    let version = ask("/api/version")
        .await
        .map(|v| v.trim().trim_matches('"').to_string())
        .filter(|v| v.len() < 40);
    let found = setup(&dir);
    let conn = db.lock();
    Json(json!({
        "set_up": found.is_some(),
        "running": running,
        "version": version,
        "url": found.as_ref().map(|s| s.url.clone()).filter(|u| u.starts_with("https://")),
        "import": dir.join(UPLOAD).is_file(),
        "copied": newest_copy(Path::new(COPIES)).map(|(_, at)| at),
        "sent": offsite::vault_sent(&conn),
        "overdue": needs_you(&conn, &dir),
    }))
}

pub fn routes(dir: &Path) -> Router<Db> {
    let (read, reveal) = (dir.to_owned(), dir.to_owned());
    let (upload, discard) = (dir.to_owned(), dir.to_owned());
    Router::new()
        .route(
            "/api/vault",
            get(move |State(db): State<Db>| status(read.clone(), db)),
        )
        .route(
            "/api/vault/import",
            put(
                move |State(db): State<Db>, headers: HeaderMap, body: Body| {
                    let dir = upload.clone();
                    async move {
                        auth::only_browser(&db, &headers)?;
                        receive(&dir, body).await?;
                        Ok::<_, Error>(StatusCode::NO_CONTENT)
                    }
                },
            )
            .delete(move |State(db): State<Db>, headers: HeaderMap| {
                let dir = discard.clone();
                async move {
                    auth::only_browser(&db, &headers)?;
                    let _ = tokio::fs::remove_file(dir.join(UPLOAD)).await;
                    Ok::<_, Error>(StatusCode::NO_CONTENT)
                }
            })
            .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/vault/token",
            post(move |State(db): State<Db>, headers: HeaderMap| {
                let dir = reveal.clone();
                async move {
                    auth::only_browser(&db, &headers)?;
                    let found = setup(&dir).ok_or(Error::NotFound)?;
                    Ok::<_, Error>(Json(json!({ "token": found.token })))
                }
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vault_without_a_fresh_copy_is_noticed() {
        let now = 1_800_000_000;
        let ago = |hours: i64| now - hours * 3600;
        // The night before the last one failed, or nothing did.
        assert_eq!(overdue(0, Some(ago(47)), Some(ago(47)), now), None);
        assert_eq!(overdue(0, Some(ago(20)), None, now), None);
        let why = |here, away| overdue(0, here, away, now).unwrap();
        assert!(why(None, Some(ago(20))).contains("finds no copy"));
        assert!(why(Some(ago(49)), Some(ago(20))).contains("vault is over two days"));
        assert!(why(Some(ago(20)), Some(ago(49))).contains("off the device"));
        // A new vault has until the night after the next.
        assert_eq!(overdue(ago(20), None, None, now), None);
    }

    #[test]
    fn a_copy_has_the_database_in_it() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(newest_copy(&dir.path().join("none")), None);
        let add = |day: &str| {
            std::fs::create_dir(dir.path().join(day)).unwrap();
            dir.path().join(day).join("db.sqlite3")
        };
        add("2027-01-03");
        assert_eq!(newest_copy(dir.path()), None);
        std::fs::write(add("2027-01-02"), "vault").unwrap();
        assert_eq!(newest_copy(dir.path()).unwrap().0, "2027-01-02");
    }

    #[tokio::test]
    async fn only_a_vault_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let waiting = dir.path().join(UPLOAD);
        let said = receive(dir.path(), Body::from(r#"{"items":[]}"#)).await;
        assert!(matches!(said, Err(Error::Bad(why)) if why.contains("password export")));
        assert!(!waiting.exists());
        let database = b"SQLite format 3\0rest".to_vec();
        receive(dir.path(), Body::from(database)).await.unwrap();
        assert!(waiting.exists());
    }
}
