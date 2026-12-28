//! Vaultwarden beside Trove: whether it runs, where it is, and the token for
//! its own settings page. `deploy/vaultwarden.sh` installs it and leaves
//! `vaultwarden.json` in the data directory; Trove has no rights over the
//! system and changes nothing itself.
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth;
use crate::error::Error;
use crate::store::Db;

/// Where Vaultwarden listens, as the setup script configures it.
const LOCAL: &str = "http://127.0.0.1:8222";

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
    }))
}

pub fn routes(dir: &Path) -> Router<Db> {
    let (read, reveal) = (dir.to_owned(), dir.to_owned());
    Router::new()
        .route("/api/vault", get(move || status(read.clone())))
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
