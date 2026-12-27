//! Trove is a personal server: todos, notes, habits and waking the PC.
//!
//! It listens on localhost only and has no login of its own: publish it with
//! `tailscale serve`, so that only your own devices can reach it.
mod backup;
mod error;
mod habits;
mod notes;
mod store;
mod todos;
mod wake;
mod web;

#[cfg(test)]
mod tests;

use std::net::SocketAddr;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use axum::Router;
use chrono::NaiveDate;
use tokio::signal::unix::{SignalKind, signal};

/// Parses a calendar date written exactly YYYY-MM-DD, so that dates also sort
/// as strings.
fn day(text: &str) -> Option<NaiveDate> {
    let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    (date.to_string() == text).then_some(date)
}

/// Sets up the database in `dir` with every module, and the routes on top.
fn app(dir: &Path) -> Result<(Router, store::Db), String> {
    let backups = dir.join("backups");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&backups)
        .map_err(|e| format!("{}: {e}", backups.display()))?;
    let modules = [todos::MODULE, notes::MODULE, habits::MODULE, wake::MODULE];
    let db = store::open(&dir.join("trove.db"), &modules)?;
    let router = modules
        .iter()
        .fold(backup::routes(&backups, &modules), |r, m| {
            r.merge((m.routes)())
        })
        .with_state(db.clone());
    Ok((web::wrap(router), db))
}

struct Args {
    addr: SocketAddr,
    data: PathBuf,
}

fn args() -> Result<Args, String> {
    let mut args = Args {
        addr: ([127, 0, 0, 1], 8080).into(),
        data: "data".into(),
    };
    let mut rest = std::env::args().skip(1);
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or(format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--addr" => args.addr = value.parse().map_err(|e| format!("--addr: {e}"))?,
            "--data" => args.data = value.into(),
            _ => return Err(format!("unknown flag {flag} (--addr, --data)")),
        }
    }
    Ok(args)
}

async fn serve() -> Result<(), String> {
    let args = args()?;
    let (router, db) = app(&args.data)?;
    tokio::spawn(backup::run(db, args.data.join("backups")));
    let listener = tokio::net::TcpListener::bind(args.addr)
        .await
        .map_err(|e| format!("{}: {e}", args.addr))?;
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut int = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
    eprintln!("listening on {}", args.addr);
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
        })
        .await
        .map_err(|e| e.to_string())
}

// One thread is plenty for one person, and keeps memory low.
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    match serve().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            std::process::ExitCode::FAILURE
        }
    }
}
