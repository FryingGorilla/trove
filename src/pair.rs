//! A computer asks to be added as a model server (`deploy/pair.sh` sends the
//! asking). Nothing happens until you say yes in the interface, so it needs no
//! password on either side.
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as Url, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ai::{Host, Local};
use crate::auth::only_browser;
use crate::error::{Error, Result};
use crate::store::{Db, Module};

pub const MODULE: Module = Module {
    name: "pair",
    migrations: &["CREATE TABLE pair_requests (
        id INTEGER PRIMARY KEY, at INTEGER NOT NULL, name TEXT NOT NULL UNIQUE,
        url TEXT NOT NULL, token TEXT NOT NULL, mac TEXT NOT NULL)"],
    // Asking again is easy.
    tables: &[],
    routes: Router::new,
};

/// Unanswered askings that are kept, and for how long.
const MOST: i64 = 5;
const DAYS: i64 = 7;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asking {
    name: String,
    url: String,
    token: String,
    #[serde(default)]
    mac: String,
}

/// An address only your tailnet has: what is sent to a model server is yours.
fn on_tailnet(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            a == 100 && (64..128).contains(&b)
        }
        Ok(IpAddr::V6(ip)) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        Err(_) => host.ends_with(".ts.net"),
    }
}

impl Asking {
    fn check(&self) -> Result<Host> {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        if self.name.is_empty() || self.name.len() > 40 || !self.name.chars().all(plain) {
            return Err(Error::Bad("a name is a short word".into()));
        }
        if self.token.len() < 16
            || self.token.len() > 128
            || !self.token.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(Error::Bad("that is not an agent's token".into()));
        }
        if !on_tailnet(&self.url) {
            return Err(Error::Bad("only an address on your tailnet".into()));
        }
        let host = Host {
            name: self.name.clone(),
            url: self.url.clone(),
            token: self.token.clone(),
            mac: self.mac.clone(),
        };
        host.check().map_err(Error::Bad)?;
        Ok(host)
    }
}

fn same(a: &Host, b: &Host) -> bool {
    a.url == b.url && a.token == b.token && a.mac == b.mac
}

/// The one request that needs no sign-in: it only leaves a note for you.
async fn ask(
    dir: Arc<Path>,
    State(db): State<Db>,
    Json(asking): Json<Asking>,
) -> Result<Json<Value>> {
    let host = asking.check()?;
    if Local::new(&dir).hosts().iter().any(|h| same(h, &host)) {
        return Ok(Json(json!({ "paired": true })));
    }
    let now = chrono::Utc::now().timestamp();
    let conn = db.lock();
    conn.execute(
        "DELETE FROM pair_requests WHERE at < ?1",
        [now - DAYS * 86400],
    )?;
    let others: i64 = conn.query_row(
        "SELECT count(*) FROM pair_requests WHERE name != ?1",
        [&host.name],
        |r| r.get(0),
    )?;
    if others >= MOST {
        return Err(Error::Bad("too many computers are waiting already".into()));
    }
    conn.execute(
        "INSERT OR REPLACE INTO pair_requests (at, name, url, token, mac)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        (now, &host.name, &host.url, &host.token, &host.mac),
    )?;
    Ok(Json(json!({ "paired": false })))
}

/// Who is waiting for your yes. Their tokens stay here.
pub fn waiting(conn: &Connection) -> rusqlite::Result<Vec<Value>> {
    let oldest = chrono::Utc::now().timestamp() - DAYS * 86400;
    conn.prepare("SELECT id, name, url, mac, at FROM pair_requests WHERE at >= ?1 ORDER BY id")?
        .query_map([oldest], |r| {
            Ok(
                json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?,
                "url": r.get::<_, String>(2)?, "mac": r.get::<_, String>(3)?,
                "at": r.get::<_, i64>(4)? }),
            )
        })?
        .collect()
}

async fn list(dir: Arc<Path>, State(db): State<Db>) -> Result<Json<Vec<Value>>> {
    let paired = Local::new(&dir).hosts();
    let mut asking = waiting(&db.lock())?;
    for computer in &mut asking {
        // Saying yes would take that one's place: worth a second look.
        computer["replaces"] = json!(paired.iter().any(|h| computer["name"] == h.name.as_str()));
    }
    Ok(Json(asking))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    accept: bool,
}

async fn answer(
    dir: Arc<Path>,
    State(db): State<Db>,
    headers: HeaderMap,
    Url(id): Url<i64>,
    Json(answer): Json<Answer>,
) -> Result<StatusCode> {
    only_browser(&db, &headers)?;
    let conn = db.lock();
    let host = conn
        .query_row(
            "SELECT name, url, token, mac FROM pair_requests WHERE id = ?1",
            [id],
            |r| {
                Ok(Host {
                    name: r.get(0)?,
                    url: r.get(1)?,
                    token: r.get(2)?,
                    mac: r.get(3)?,
                })
            },
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    if answer.accept {
        let local = Local::new(&dir);
        let mut hosts = local.hosts();
        // The same computer asking again takes its old place.
        match hosts.iter_mut().find(|h| h.name == host.name) {
            Some(old) => *old = host,
            None => hosts.push(host),
        }
        local.save(&hosts).map_err(Error::Internal)?;
    }
    conn.execute("DELETE FROM pair_requests WHERE id = ?1", [id])?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes(dir: &Path) -> Router<Db> {
    let dir: Arc<Path> = dir.into();
    let (asked, listed) = (dir.clone(), dir.clone());
    Router::new()
        .route(
            "/api/pair",
            get(move |db| list(listed.clone(), db))
                .post(move |db, body| ask(asked.clone(), db, body)),
        )
        .route(
            "/api/pair/{id}",
            post(move |db, headers, id, body| answer(dir.clone(), db, headers, id, body)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tailnet_addresses_may_ask() {
        for ok in [
            "http://100.64.0.1:10533",
            "http://100.127.255.1:1",
            "https://pc.tail1234.ts.net",
            "http://[fd7a:115c:a1e0::1]:10533",
        ] {
            assert!(on_tailnet(ok), "{ok}");
        }
        for no in [
            "http://192.168.1.2:10533",
            "http://100.128.0.1",
            "http://127.0.0.1",
            "https://pc.ts.net.example.com",
            "not a url",
        ] {
            assert!(!on_tailnet(no), "{no}");
        }
    }
}
