//! A terminal on the server or on machines you save. Each is an SSH login with a
//! key that only Trove holds, so a machine lets it in only once you add that key.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as Url, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep, timeout};

use crate::ai::Local;
use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};
use crate::wake;

pub const MODULE: Module = Module {
    name: "terminal",
    migrations: &["CREATE TABLE hosts (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        user TEXT NOT NULL,
        address TEXT NOT NULL,
        wake INTEGER NOT NULL)"],
    tables: &["hosts"],
    routes: host_routes,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Host {
    #[serde(default)]
    id: i64,
    name: String,
    user: String,
    address: String,
    /// The paired PC: wake it before connecting.
    wake: bool,
}

impl Host {
    /// The server itself, which needs no saving.
    fn this() -> Host {
        Host {
            id: 0,
            name: "This server".into(),
            user: std::env::var("TROVE_SHELL_USER").unwrap_or_else(|_| "trove".into()),
            address: "127.0.0.1".into(),
            wake: false,
        }
    }

    /// Both become part of an argument to ssh: nothing that reads as an option.
    fn valid(&self) -> bool {
        let plain = |text: &str, also: &str| {
            !text.is_empty()
                && !text.starts_with('-')
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || also.contains(c))
        };
        !self.name.trim().is_empty() && plain(&self.user, "-._") && plain(&self.address, "-.:")
    }
}

fn saved(db: &Db) -> rusqlite::Result<Vec<Host>> {
    let conn = db.lock();
    let mut query = conn.prepare("SELECT id, name, user, address, wake FROM hosts ORDER BY id")?;
    query
        .query_map([], |r| {
            Ok(Host {
                id: r.get(0)?,
                name: r.get(1)?,
                user: r.get(2)?,
                address: r.get(3)?,
                wake: r.get(4)?,
            })
        })?
        .collect()
}

/// What the browser sends: keystrokes, or a new window size.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Input {
    Keys(String),
    Size(u16, u16),
}

/// Whether the page asking is ours. A WebSocket starts as a GET, so the check on
/// writes does not cover it, and browsers let any site open one.
pub(crate) fn ours(headers: &HeaderMap) -> bool {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    match text(header::ORIGIN) {
        None => true,
        Some(origin) => origin.split_once("://").map(|(_, host)| host) == text(header::HOST),
    }
}

async fn say(socket: &mut WebSocket, line: &str) {
    let line = format!("{line}\r\n").into_bytes();
    let _ = socket.send(Message::binary(line)).await;
}

/// Whether SSH on `address` takes a connection.
async fn answers(address: &str) -> bool {
    let connect = TcpStream::connect((address, 22));
    matches!(timeout(Duration::from_secs(2), connect).await, Ok(Ok(_)))
}

/// Wakes the paired PC unless it is up. What counts is SSH answering: a terminal
/// needs nothing else, and must not depend on the model server.
async fn wake_up(
    socket: &mut WebSocket,
    dir: &Path,
    address: &str,
) -> std::result::Result<(), String> {
    if answers(address).await {
        return Ok(());
    }
    let local = Local::new(dir);
    let pc = local
        .paired()
        .ok_or("no PC to wake: add one under Settings, Planner & AI")?;
    let mac = wake::parse_mac(&pc.mac).ok_or("the PC's MAC address is not valid")?;
    let _ = socket.send(Message::binary("Waking it")).await;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(90) {
        wake::send(mac).map_err(|_| "could not send the wake signal")?;
        sleep(Duration::from_secs(3)).await;
        // A dot per try, so it does not look stuck.
        let _ = socket.send(Message::binary(".")).await;
        if answers(address).await {
            say(socket, "").await;
            // So that its agent may put it back to sleep later. The shell does
            // not wait for that.
            tokio::spawn(async move { local.woke(&pc).await });
            return Ok(());
        }
    }
    say(socket, "").await;
    Err(format!("No answer from SSH on {address}."))
}

async fn session(mut socket: WebSocket, dir: Arc<Path>, host: Host) {
    let mut result = Ok(());
    if host.wake {
        say(&mut socket, "Checking the PC...").await;
        result = wake_up(&mut socket, &dir, &host.address).await;
    }
    if result.is_ok() {
        result = shell(&mut socket, &dir, &host).await;
    }
    if let Err(why) = result {
        say(&mut socket, &why).await;
    }
    // So that the page can tell an ending from a broken connection. Hanging up
    // before it has answered would look like one.
    if socket.send(Message::Close(None)).await.is_ok() {
        let answer = async { while let Some(Ok(_)) = socket.recv().await {} };
        let _ = timeout(Duration::from_secs(5), answer).await;
    }
}

/// The shell on `host`, over SSH.
async fn shell(socket: &mut WebSocket, dir: &Path, host: &Host) -> std::result::Result<(), String> {
    let mut known = std::ffi::OsString::from("UserKnownHostsFile=");
    known.push(dir.join("ssh/known_hosts"));
    let command = pty_process::Command::new("ssh")
        .args(["-F", "/dev/null", "-tt", "-i"])
        .arg(dir.join("ssh/id_ed25519"))
        .args(["-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes"])
        .args(["-o", "StrictHostKeyChecking=accept-new", "-o"])
        .arg(known)
        .args(["-o", "ConnectTimeout=10", "--"])
        .arg(format!("{}@{}", host.user, host.address))
        .env("TERM", "xterm-256color");
    relay(socket, command, pty_process::Size::new(24, 80)).await
}

/// Runs a program on a pseudoterminal joined to the socket, until it exits or
/// the page goes away, which ends it.
pub(crate) async fn relay(
    socket: &mut WebSocket,
    command: pty_process::Command,
    size: pty_process::Size,
) -> std::result::Result<(), String> {
    let (mut pty, pts) = pty_process::open().map_err(|e| e.to_string())?;
    pty.resize(size).map_err(|e| e.to_string())?;
    let mut child = command
        .kill_on_drop(true)
        .spawn(pts)
        .map_err(|e| format!("cannot start it: {e}"))?;
    let mut buffer = [0; 4096];
    loop {
        tokio::select! {
            read = pty.read(&mut buffer) => match read {
                // Linux reports an error once the program has gone.
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let out = Message::binary(buffer[..n].to_vec());
                    if socket.send(out).await.is_err() {
                        break;
                    }
                }
            },
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
                    Ok(Input::Keys(keys)) => {
                        pty.write_all(keys.as_bytes()).await.map_err(|e| e.to_string())?;
                    }
                    Ok(Input::Size(columns, rows)) => {
                        let _ = pty.resize(pty_process::Size::new(rows.max(1), columns.max(1)));
                    }
                    Err(_) => {}
                },
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
    Ok(())
}

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    host: i64,
}

async fn list(db: Db, dir: Arc<Path>) -> Result<Json<Value>> {
    let mut hosts = vec![Host::this()];
    hosts.extend(saved(&db)?);
    // What to add to a machine's authorized_keys.
    let key = std::fs::read_to_string(dir.join("ssh/id_ed25519.pub")).ok();
    Ok(Json(
        json!({ "hosts": hosts, "key": key.map(|k| k.trim().to_string()) }),
    ))
}

async fn add(State(db): State<Db>, Json(host): Json<Host>) -> Result<impl IntoResponse> {
    if !host.valid() {
        return Err(Error::Bad("need a name, a user and an address".into()));
    }
    let conn = db.lock();
    conn.execute(
        "INSERT INTO hosts (name, user, address, wake) VALUES (?1, ?2, ?3, ?4)",
        (host.name.trim(), &host.user, &host.address, host.wake),
    )?;
    Ok(created(conn.last_insert_rowid()))
}

async fn remove(State(db): State<Db>, Url(id): Url<i64>) -> Result<StatusCode> {
    changed(db.lock().execute("DELETE FROM hosts WHERE id = ?1", [id])?)
}

fn host_routes() -> Router<Db> {
    Router::new()
        .route("/api/hosts/{id}", delete(remove))
        .route("/api/hosts", axum::routing::post(add))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mode {
    mode: String,
}

/// The PC's normal and special modes, such as one for large models.
fn boot_routes(dir: &Path) -> Router<Db> {
    let (read, switch) = (Local::new(dir), Arc::new(Local::new(dir)));
    let read = Arc::new(read);
    Router::new().route(
        "/api/pc/boot",
        get(move || {
            let local = read.clone();
            async move { Json(local.boot_modes().await) }
        })
        .post(move |Json(to): Json<Mode>| {
            let local = switch.clone();
            async move {
                local.boot(&to.mode).await.map_err(Error::Bad)?;
                Result::Ok(StatusCode::NO_CONTENT)
            }
        }),
    )
}

pub fn routes(dir: &Path) -> Router<Db> {
    let boot = boot_routes(dir);
    let dir: Arc<Path> = dir.into();
    let keys = dir.clone();
    Router::new()
        .merge(boot)
        .route(
            "/api/terminal/hosts",
            get(move |State(db): State<Db>| list(db, keys.clone())),
        )
        .route(
            "/api/terminal",
            any(
                async move |State(db): State<Db>,
                            Query(which): Query<Which>,
                            headers: HeaderMap,
                            upgrade: WebSocketUpgrade|
                            -> Response {
                    if !ours(&headers) {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    let found = if which.host == 0 {
                        Some(Host::this())
                    } else {
                        let conn = db.lock();
                        conn.query_row(
                            "SELECT name, user, address, wake FROM hosts WHERE id = ?1",
                            [which.host],
                            |r| {
                                Ok(Host {
                                    id: which.host,
                                    name: r.get(0)?,
                                    user: r.get(1)?,
                                    address: r.get(2)?,
                                    wake: r.get(3)?,
                                })
                            },
                        )
                        .optional()
                        .ok()
                        .flatten()
                    };
                    // Checked again: a restored export may hold anything.
                    match found.filter(Host::valid) {
                        Some(host) => upgrade.on_upgrade(move |socket| session(socket, dir, host)),
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            ),
        )
}
