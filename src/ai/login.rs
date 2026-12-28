//! Signing Claude Code and Codex in and out from the interface. Each program runs
//! its own sign-in: the page shows what it prints and passes on what you type,
//! and the credentials stay with the program.
use std::ffi::OsString;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::Path as Url;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use serde_json::{Value, json};
use tokio::process::Command;

use super::Ai;
use super::cli::{API_KEYS, installed};
use crate::error::{Error, Result};
use crate::store::Db;
use crate::terminal;

#[derive(Clone, Copy)]
struct Provider {
    status: &'static [&'static str],
    login: &'static [&'static str],
    logout: &'static [&'static str],
}

fn provider(ai: &Ai, name: &str) -> Option<(OsString, Provider)> {
    match name {
        "claude" => Some((
            ai.cli.claude.clone(),
            Provider {
                status: &["auth", "status"],
                login: &["auth", "login"],
                logout: &["auth", "logout"],
            },
        )),
        "codex" => Some((
            ai.cli.codex.clone(),
            Provider {
                status: &["login", "status"],
                login: &["login", "--device-auth"],
                logout: &["logout"],
            },
        )),
        _ => None,
    }
}

/// Whether a command ran and succeeded.
async fn succeeds(program: &OsString, args: &[&str]) -> bool {
    let mut command = Command::new(program);
    for key in API_KEYS {
        command.env_remove(key);
    }
    let run = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    let done = tokio::time::timeout(Duration::from_secs(20), run).await;
    matches!(done, Ok(Ok(status)) if status.success())
}

/// For each program: signed in or not, or null if it is not installed.
async fn accounts(ai: Arc<Ai>) -> Json<Value> {
    let state = async |name: &str| {
        let (program, p) = provider(&ai, name)?;
        if !installed(&program) {
            return None;
        }
        Some(succeeds(&program, p.status).await)
    };
    let (claude, codex) = tokio::join!(state("claude"), state("codex"));
    Json(json!({ "claude": claude, "codex": codex }))
}

async fn logout(ai: Arc<Ai>, name: String) -> Result<StatusCode> {
    let (program, p) = provider(&ai, &name).ok_or(Error::NotFound)?;
    if !succeeds(&program, p.logout).await {
        return Err(Error::Internal(format!("{name}: sign-out failed")));
    }
    ai.cli.forget_models();
    Ok(StatusCode::NO_CONTENT)
}

async fn login(ai: Arc<Ai>, mut socket: WebSocket, program: OsString, p: Provider) {
    let mut command = pty_process::Command::new(&program).args(p.login);
    for key in API_KEYS {
        command = command.env_remove(key);
    }
    // There is no browser here: print the link.
    command = command.env("BROWSER", "false").env("TERM", "dumb");
    // Very wide, so that links are not broken over lines.
    let relay = terminal::relay(&mut socket, command, pty_process::Size::new(50, 2000));
    let result = tokio::time::timeout(Duration::from_secs(15 * 60), relay).await;
    if let Ok(Err(why)) = result {
        let _ = socket.send(Message::binary(why.into_bytes())).await;
    }
    ai.cli.forget_models();
}

pub(super) fn routes(ai: &Arc<Ai>) -> Router<Db> {
    let (listing, leaving, joining) = (ai.clone(), ai.clone(), ai.clone());
    Router::new()
        .route("/api/ai/accounts", get(move || accounts(listing.clone())))
        .route(
            "/api/ai/logout/{provider}",
            post(move |Url(name): Url<String>| logout(leaving.clone(), name)),
        )
        .route(
            "/api/ai/login/{provider}",
            any(
                async move |Url(name): Url<String>,
                            headers: HeaderMap,
                            upgrade: WebSocketUpgrade|
                            -> Response {
                    if !terminal::ours(&headers) {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    let ai = joining.clone();
                    match provider(&ai, &name) {
                        Some((program, p)) => {
                            upgrade.on_upgrade(move |socket| login(ai, socket, program, p))
                        }
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            ),
        )
}
