//! Accounts and sign-in. One account is made at setup with `trove passwd`.
//! Apps that are not a browser (the phone app, file sync over WebDAV) each get a
//! token of their own, which can be taken back.
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result, changed};
use crate::store::{Db, Module};

const COOKIE: &str = "trove_session";
const DAYS: i64 = 90;
pub const MIN_PASSWORD: usize = 8;

/// No tables to export: a data export must not carry password hashes.
pub const MODULE: Module = Module {
    name: "auth",
    migrations: &[
        "CREATE TABLE users (
            id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, password TEXT NOT NULL)",
        "CREATE TABLE sessions (
            token TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
            expires INTEGER NOT NULL)",
        "CREATE TABLE devices (
            id INTEGER PRIMARY KEY, name TEXT NOT NULL, token TEXT NOT NULL UNIQUE,
            created TEXT NOT NULL DEFAULT (datetime('now')),
            seen TEXT NOT NULL DEFAULT '')",
        // The one path a token opens; empty for all of them.
        "ALTER TABLE devices ADD COLUMN scope TEXT NOT NULL DEFAULT ''",
    ],
    tables: &[],
    routes,
};

pub fn random_hex() -> std::result::Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(password: &str) -> std::result::Result<String, String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    let salt = SaltString::encode_b64(&salt).map_err(|e| e.to_string())?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// Creates the account `name`, or changes its password and signs it out.
pub fn set_password(db: &Db, name: &str, password: &str) -> std::result::Result<(), String> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!(
            "the password needs {MIN_PASSWORD} characters or more"
        ));
    }
    let hashed = hash(password)?;
    let conn = db.lock();
    let fail = |e: rusqlite::Error| e.to_string();
    conn.execute(
        "INSERT INTO users (name, password) VALUES (?1, ?2)
         ON CONFLICT (name) DO UPDATE SET password = excluded.password",
        (name, hashed),
    )
    .map_err(fail)?;
    conn.execute(
        "DELETE FROM sessions WHERE user_id = (SELECT id FROM users WHERE name = ?1)",
        [name],
    )
    .map_err(fail)?;
    conn.execute("DELETE FROM devices", []).map_err(fail)?;
    Ok(())
}

pub fn has_users(db: &Db) -> bool {
    db.lock()
        .query_row("SELECT count(*) > 0 FROM users", [], |r| r.get(0))
        .unwrap_or(false)
}

fn token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE).then_some(value))
}

fn digest(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn signed_in(db: &Db, headers: &HeaderMap) -> bool {
    token(headers).is_some_and(|t| {
        db.lock()
            .query_row(
                "SELECT count(*) > 0 FROM sessions WHERE token = ?1 AND expires > unixepoch()",
                [digest(t)],
                |r| r.get(0),
            )
            .unwrap_or(false)
    })
}

/// The token an app sends: `Bearer`, or the password of `Basic`, which is all
/// that file managers and sync apps know.
fn app_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = value.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        return Some(rest.trim().to_string());
    }
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let plain = base64::engine::general_purpose::STANDARD
        .decode(rest.trim())
        .ok()?;
    let plain = String::from_utf8(plain).ok()?;
    plain.split_once(':').map(|(_, password)| password.into())
}

fn known_device(db: &Db, headers: &HeaderMap, path: &str) -> bool {
    let Some(token) = app_token(headers) else {
        return false;
    };
    let conn = db.lock();
    let digest = digest(&token);
    let known = conn
        .query_row(
            "SELECT count(*) > 0 FROM devices WHERE token = ?1 AND scope IN ('', ?2)",
            [&digest, path],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if known {
        // Once an hour is enough to say when it was last used.
        let _ = conn.execute(
            "UPDATE devices SET seen = datetime('now')
             WHERE token = ?1 AND seen < datetime('now', '-1 hour')",
            [&digest],
        );
    }
    known
}

/// Everything under /api and /dav needs a session or an app's token, except
/// signing in. The interface itself is public: it holds no data.
pub async fn require(State(db): State<Db>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let headers = request.headers();
    let dav = path == "/dav" || path.starts_with("/dav/");
    if dav {
        // Only tokens: a browser must not reach the files with its cookie.
        if !known_device(&db, headers, path) {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Basic realm=\"Trove\"")],
                "use a device token as the password",
            )
                .into_response();
        }
    } else if path.starts_with("/api/")
        && path != "/api/login"
        // A computer asking to be paired: it only leaves a note for you.
        && !(path == "/api/pair" && request.method() == Method::POST)
        && !signed_in(&db, headers)
        && !known_device(&db, headers, path)
    {
        return (StatusCode::UNAUTHORIZED, "sign in first").into_response();
    }
    next.run(request).await
}

/// Managing tokens takes the password's session: a token cannot make more.
pub fn only_browser(db: &Db, headers: &HeaderMap) -> Result<()> {
    signed_in(db, headers)
        .then_some(())
        .ok_or_else(|| Error::Bad("sign in with your password to do this".into()))
}

async fn devices(State(db): State<Db>, headers: HeaderMap) -> Result<Json<Vec<Value>>> {
    only_browser(&db, &headers)?;
    let conn = db.lock();
    let mut query = conn.prepare("SELECT id, name, created, seen FROM devices ORDER BY id")?;
    let found = query
        .query_map([], |r| {
            Ok(
                json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?,
                "created": r.get::<_, String>(2)?, "seen": r.get::<_, String>(3)? }),
            )
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(found))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    name: String,
}

async fn add_device(
    State(db): State<Db>,
    headers: HeaderMap,
    Json(device): Json<Device>,
) -> Result<(StatusCode, Json<Value>)> {
    only_browser(&db, &headers)?;
    let name: String = device.name.trim().chars().take(60).collect();
    if name.is_empty() {
        return Err(Error::Bad("name the device".into()));
    }
    let token = random_hex().map_err(Error::Internal)?;
    let conn = db.lock();
    conn.execute(
        "INSERT INTO devices (name, token) VALUES (?1, ?2)",
        (name, digest(&token)),
    )?;
    // Shown this once; only its hash is kept.
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": conn.last_insert_rowid(), "token": token })),
    ))
}

async fn remove_device(
    State(db): State<Db>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    only_browser(&db, &headers)?;
    changed(
        db.lock()
            .execute("DELETE FROM devices WHERE id = ?1", [id])?,
    )
}

/// A new token that opens only `path`. Those made for it and never used are
/// dropped: a browser asks for an add-on's file more than once.
pub fn limited_token(db: &Db, name: &str, path: &str) -> Result<String> {
    let token = random_hex().map_err(Error::Internal)?;
    let conn = db.lock();
    conn.execute("DELETE FROM devices WHERE scope = ?1 AND seen = ''", [path])?;
    conn.execute(
        "INSERT INTO devices (name, token, scope) VALUES (?1, ?2, ?3)",
        (name, digest(&token), path),
    )?;
    Ok(token)
}

/// When a token that opens only `path` was last used, if one ever was.
pub fn last_seen(conn: &Connection, path: &str) -> Option<String> {
    conn.query_row(
        "SELECT max(seen) FROM devices WHERE scope = ?1 AND seen != ''",
        [path],
        |r| r.get(0),
    )
    .unwrap_or_default()
}

/// Takes back the tokens that open only `path`.
pub fn drop_limited(conn: &Connection, path: &str) -> Result<()> {
    conn.execute("DELETE FROM devices WHERE scope = ?1", [path])?;
    Ok(())
}

/// Starts a session and returns its token. Only the token's hash is stored.
pub fn start_session(db: &Db, user: i64) -> Result<String> {
    let token = random_hex().map_err(Error::Internal)?;
    let conn = db.lock();
    conn.execute("DELETE FROM sessions WHERE expires <= unixepoch()", [])?;
    conn.execute(
        "INSERT INTO sessions VALUES (?1, ?2, unixepoch() + ?3)",
        (digest(&token), user, DAYS * 86400),
    )?;
    Ok(token)
}

fn cookie(value: &str, age: i64) -> [(header::HeaderName, String); 1] {
    [(
        header::SET_COOKIE,
        format!("{COOKIE}={value}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={age}"),
    )]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    password: String,
}

// One password check at a time, and a pause after a wrong one: guessing is slow.
static ATTEMPTS: LazyLock<Arc<tokio::sync::Mutex<()>>> = LazyLock::new(Default::default);

async fn login(State(db): State<Db>, Json(login): Json<Login>) -> Result<Response> {
    let turn = ATTEMPTS.clone().lock_owned().await;
    let users: Vec<(i64, String)> = {
        let conn = db.lock();
        let mut query = conn.prepare("SELECT id, password FROM users ORDER BY id")?;
        query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    if users.is_empty() {
        return Err(Error::Bad("no account yet: run setup on the server".into()));
    }
    // Hashing takes a while on a phone: keep the server answering.
    let found = tokio::task::spawn_blocking(move || {
        users.into_iter().find_map(|(id, stored)| {
            let stored = PasswordHash::new(&stored).ok()?;
            Argon2::default()
                .verify_password(login.password.as_bytes(), &stored)
                .is_ok()
                .then_some(id)
        })
    })
    .await
    .map_err(|e| Error::Internal(e.to_string()))?;
    let Some(user) = found else {
        tokio::time::sleep(Duration::from_secs(1)).await;
        return Ok((StatusCode::FORBIDDEN, "wrong password").into_response());
    };
    drop(turn);
    let token = start_session(&db, user)?;
    Ok((cookie(&token, DAYS * 86400), StatusCode::NO_CONTENT).into_response())
}

async fn logout(State(db): State<Db>, headers: HeaderMap) -> Result<Response> {
    if let Some(t) = token(&headers) {
        db.lock()
            .execute("DELETE FROM sessions WHERE token = ?1", [digest(t)])?;
    }
    Ok((cookie("", 0), StatusCode::NO_CONTENT).into_response())
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(async || Json(json!({ "signed_in": true }))))
        .route("/api/devices", get(devices).post(add_device))
        .route("/api/devices/{id}", delete(remove_device))
}
