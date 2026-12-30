//! Vaultwarden beside Trove: whether it runs, where it is, and the token for
//! its own settings page. `deploy/vaultwarden.sh` installs it and leaves
//! `vaultwarden.json` in the data directory; Trove has no rights over the
//! system and changes nothing itself. To move in an existing vault, Trove only
//! keeps the upload: the same script puts it in place.
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio_stream::StreamExt;

use crate::auth;
use crate::error::Error;
use crate::store::Db;

/// Where Vaultwarden listens, as the setup script configures it.
const LOCAL: &str = "http://127.0.0.1:8222";

/// The uploaded vault, waiting for the setup script.
const UPLOAD: &str = "vaultwarden-import";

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

async fn status(dir: PathBuf) -> Json<Value> {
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
    Json(json!({
        "set_up": found.is_some(),
        "running": running,
        "version": version,
        "url": found.as_ref().map(|s| s.url.clone()).filter(|u| u.starts_with("https://")),
        "import": dir.join(UPLOAD).is_file(),
    }))
}

pub fn routes(dir: &Path) -> Router<Db> {
    let (read, reveal) = (dir.to_owned(), dir.to_owned());
    let (upload, discard) = (dir.to_owned(), dir.to_owned());
    Router::new()
        .route("/api/vault", get(move || status(read.clone())))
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
