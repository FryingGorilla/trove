//! Trove is a personal server: todos, notes, habits, AI chat and waking the PC.
//!
//! It listens on localhost only: publish it with `tailscale serve`, so that only
//! your own devices can reach it. Signing in is required on top of that.
mod addon;
mod agent;
mod ai;
mod attention;
mod auth;
mod backup;
mod bridges;
mod brief;
mod calendar;
mod changes;
mod error;
mod files;
mod google;
mod habits;
mod inbox;
mod log;
mod memory;
mod monitor;
mod news;
mod notes;
mod notices;
mod notify;
mod offsite;
mod pair;
mod prefs;
mod push;
mod school;
mod store;
mod terminal;
mod today;
mod todos;
mod vault;
mod version;
mod wake;
mod weather;
mod web;
mod workspace;

#[cfg(test)]
mod tests;

use std::net::SocketAddr;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use axum::Router;
use axum::middleware::from_fn_with_state;
use chrono::NaiveDate;
use tokio::signal::unix::{SignalKind, signal};

/// Parses a calendar date written exactly YYYY-MM-DD, so that dates also sort
/// as strings.
fn day(text: &str) -> Option<NaiveDate> {
    let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    (date.to_string() == text).then_some(date)
}

/// Opens the database in `dir` with every module.
fn database(dir: &Path) -> Result<(store::Db, Vec<store::Module>), String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir.join("backups"))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let modules = vec![
        auth::MODULE,
        todos::MODULE,
        notes::MODULE,
        habits::MODULE,
        calendar::MODULE,
        memory::MODULE,
        google::MODULE,
        notify::MODULE,
        log::MODULE,
        monitor::MODULE,
        ai::MODULE,
        terminal::MODULE,
        prefs::MODULE,
        school::MODULE,
        pair::MODULE,
        news::MODULE,
        inbox::MODULE,
        bridges::MODULE,
        brief::MODULE,
    ];
    let db = store::open(&dir.join("trove.db"), &modules)?;
    inbox::thread_old_mail(&db).map_err(|e| format!("thread old mail: {e:?}"))?;
    Ok((db, modules))
}

/// What runs on its own beside the server.
struct Services {
    google: google::Google,
    news: news::News,
    inbox: inbox::Inbox,
    brief: brief::Brief,
    notices: notices::Notices,
    bridges: bridges::Bridges,
    offsite: offsite::Offsite,
    workspace: workspace::Workspace,
    ai: std::sync::Arc<ai::Ai>,
}

/// The database in `dir` and all routes on top.
fn app(dir: &Path) -> Result<(Router, store::Db, Services), String> {
    let (db, modules) = database(dir)?;
    let google = google::Google::new(dir);
    let workspace = workspace::Workspace::new(dir);
    let ai = ai::engine(dir, workspace.clone());
    let weather = weather::Weather::default();
    let services = Services {
        ai: ai.clone(),
        workspace: workspace.clone(),
        news: news::News::new(db.clone(), ai.clone(), google.clone()),
        inbox: inbox::Inbox::new(db.clone(), ai.clone(), google.clone()),
        offsite: offsite::Offsite::new(dir),
        bridges: bridges::Bridges::new(db.clone(), dir),
        brief: brief::Brief::new(db.clone(), ai.clone(), google.clone(), weather.clone()),
        notices: notices::Notices::new(db.clone(), ai.clone(), google.clone()),
        google: google.clone(),
    };
    let router = modules
        .iter()
        .fold(backup::routes(&dir.join("backups"), &modules), |r, m| {
            r.merge((m.routes)())
        })
        .merge(ai::routes(ai, google.clone()))
        .merge(google::routes(&google))
        .merge(notify::routes(&notify::Notify::new(dir, google.clone())))
        .merge(terminal::routes(dir))
        .merge(monitor::routes(dir))
        .merge(files::routes(dir))
        .merge(workspace::routes(&workspace, &files::Files::new(dir)))
        .merge(offsite::routes(&services.offsite))
        .merge(news::routes(&services.news))
        .merge(inbox::routes(&services.inbox))
        .merge(brief::routes(&services.brief))
        .merge(notices::routes(&services.notices))
        .merge(bridges::routes(&services.bridges))
        .merge(weather::routes(&weather))
        .merge(today::routes(&weather, &google))
        .merge(attention::routes(dir))
        .merge(addon::routes())
        .merge(pair::routes(dir))
        .merge(vault::routes(dir))
        .merge(version::routes())
        .layer(from_fn_with_state(db.clone(), auth::require))
        .with_state(db.clone());
    Ok((web::wrap(router), db, services))
}

const USAGE: &str = "usage:
  trove [--addr IP:PORT] [--data DIR]
  trove passwd [--data DIR] [--name NAME]     reads the password from stdin
  trove has-account [--data DIR]
  trove agent --upstream URL [--addr IP:PORT] [--token-file FILE]
  trove workspace --hub SOCKET [--data DIR]   inside deploy/workspace.sh only (reports readiness)";

struct Args {
    command: String,
    addr: Option<SocketAddr>,
    data: PathBuf,
    name: String,
    upstream: String,
    token_file: Option<PathBuf>,
    hub: PathBuf,
}

fn args() -> Result<Args, String> {
    let mut args = Args {
        command: String::new(),
        addr: None,
        data: "data".into(),
        name: "me".into(),
        upstream: String::new(),
        token_file: None,
        hub: PathBuf::new(),
    };
    let mut rest = std::env::args().skip(1).peekable();
    if let Some(command) = rest.next_if(|a| !a.starts_with('-')) {
        args.command = command;
    }
    while let Some(flag) = rest.next() {
        let value = rest
            .next()
            .ok_or(format!("{flag} needs a value\n{USAGE}"))?;
        match flag.as_str() {
            "--addr" => args.addr = Some(value.parse().map_err(|e| format!("--addr: {e}"))?),
            "--data" => args.data = value.into(),
            "--name" => args.name = value,
            "--upstream" => args.upstream = value,
            "--token-file" => args.token_file = Some(value.into()),
            "--hub" => args.hub = value.into(),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}")),
        }
    }
    Ok(args)
}

async fn serve(args: Args) -> Result<(), String> {
    let addr = args.addr.unwrap_or(([127, 0, 0, 1], 8080).into());
    let (router, db, services) = app(&args.data)?;
    log::keep_in(db.clone());
    if !auth::has_users(&db) {
        eprintln!(
            "no account yet: run `trove passwd --data {}`",
            args.data.display()
        );
    }
    version::note(&db);
    tokio::spawn(monitor::run(db.clone(), args.data.clone()));
    let google = services.google;
    tokio::spawn(notify::Notify::new(&args.data, google.clone()).run(db.clone()));
    tokio::spawn(google.run(db.clone()));
    tokio::spawn(school::run(db.clone()));
    tokio::spawn(services.news.run());
    tokio::spawn(services.inbox.run());
    tokio::spawn(services.brief.run());
    tokio::spawn(services.notices.run());
    tokio::spawn(services.bridges.run());
    tokio::spawn(services.offsite.run(db.clone()));
    tokio::spawn(ai::tidy(db.clone(), services.workspace.clone()));
    tokio::spawn(services.workspace.run());
    let files = files::Files::new(&args.data);
    tokio::spawn(async move {
        loop {
            files.empty_old_trash();
            tokio::time::sleep(std::time::Duration::from_secs(86400)).await;
        }
    });
    tokio::spawn(backup::run(db.clone(), args.data.join("backups")));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("{addr}: {e}"))?;
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut int = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
    eprintln!("listening on {addr}");
    let stop = async move {
        tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    };
    // Not a graceful shutdown: that would wait for a reply that is streaming.
    tokio::select! {
        served = axum::serve(listener, router) => served.map_err(|e| e.to_string()),
        () = stop => {
            ai::wrap_up(&services.ai, &db);
            Ok(())
        }
    }
}

async fn run() -> Result<(), String> {
    let args = args()?;
    match args.command.as_str() {
        "" => serve(args).await,
        "passwd" => {
            let mut password = String::new();
            std::io::stdin()
                .read_line(&mut password)
                .map_err(|e| e.to_string())?;
            let (db, _) = database(&args.data)?;
            auth::set_password(&db, &args.name, password.trim_end_matches(['\r', '\n']))
        }
        "has-account" => {
            let (db, _) = database(&args.data)?;
            auth::has_users(&db)
                .then_some(())
                .ok_or_else(|| "no account".into())
        }
        "agent" => {
            if args.upstream.is_empty() {
                return Err(format!("say where the model server is\n{USAGE}"));
            }
            let file = args
                .token_file
                .unwrap_or_else(|| args.data.join("agent-token"));
            let addr = args.addr.unwrap_or(([0, 0, 0, 0], 10533).into());
            agent::run(addr, args.upstream, file).await
        }
        "workspace" => workspace::inside::serve(args.hub, args.data).await,
        _ => Err(USAGE.into()),
    }
}

// One thread is plenty for one person, and keeps memory low.
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            std::process::ExitCode::FAILURE
        }
    }
}
