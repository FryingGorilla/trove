//! Sends Wake-on-LAN magic packets to saved machines.
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use if_addrs::IfAddr;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

pub const MODULE: Module = Module {
    name: "wake",
    migrations: &["CREATE TABLE machines (
        id INTEGER PRIMARY KEY, name TEXT NOT NULL, mac TEXT NOT NULL)"],
    tables: &["machines"],
    routes,
};

#[derive(Serialize)]
struct Machine {
    id: i64,
    name: String,
    mac: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
    name: String,
    mac: String,
}

/// Six hex pairs separated by `:` or `-`.
fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = text.split([':', '-']).collect();
    let mut mac = [0; 6];
    if parts.len() != mac.len() {
        return None;
    }
    for (byte, part) in mac.iter_mut().zip(parts) {
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    Some(mac)
}

fn format_mac(mac: [u8; 6]) -> String {
    mac.map(|b| format!("{b:02x}")).join(":")
}

/// Six 0xFF bytes followed by the MAC address sixteen times.
fn packet(mac: [u8; 6]) -> Vec<u8> {
    let mut p = vec![0xff; 6];
    p.extend(mac.repeat(16));
    p
}

/// The IPv4 broadcast address of every network this host is on. Tailscale and
/// other point-to-point links have none.
fn broadcasts() -> std::io::Result<Vec<Ipv4Addr>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .filter(|i| !matches!(i.ip(), IpAddr::V4(ip) if ip.is_loopback()))
        .filter_map(|i| match i.addr {
            IfAddr::V4(a) => a.broadcast,
            IfAddr::V6(_) => None,
        })
        .collect())
}

/// Succeeds if the packet left on at least one network.
fn send(mac: [u8; 6]) -> Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    let mut failure = None;
    let mut sent = false;
    for address in broadcasts()? {
        match socket.send_to(&packet(mac), (address, 9)) {
            Ok(_) => sent = true,
            Err(e) => failure = Some(e),
        }
    }
    match (sent, failure) {
        (true, _) => Ok(()),
        (false, Some(e)) => Err(e.into()),
        (false, None) => Err(Error::Internal("no network to send on".into())),
    }
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/machines", get(list).post(add))
        .route("/api/machines/{id}", delete(remove))
        .route("/api/machines/{id}/wake", post(wake))
}

async fn list(State(db): State<Db>) -> Result<Json<Vec<Machine>>> {
    let conn = db.lock();
    let mut query = conn.prepare("SELECT id, name, mac FROM machines ORDER BY id")?;
    let machines = query
        .query_map([], |r| {
            Ok(Machine {
                id: r.get(0)?,
                name: r.get(1)?,
                mac: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(machines))
}

async fn add(State(db): State<Db>, Json(new): Json<New>) -> Result<impl IntoResponse> {
    let name = new.name.trim();
    let Some(mac) = parse_mac(new.mac.trim()).filter(|_| !name.is_empty()) else {
        return Err(Error::Bad(
            "need a name and a MAC address like aa:bb:cc:dd:ee:ff".into(),
        ));
    };
    let conn = db.lock();
    conn.execute(
        "INSERT INTO machines (name, mac) VALUES (?1, ?2)",
        (name, format_mac(mac)),
    )?;
    Ok(created(conn.last_insert_rowid()))
}

async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(
        db.lock()
            .execute("DELETE FROM machines WHERE id = ?1", [id])?,
    )
}

async fn wake(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    let stored: Option<String> = db
        .lock()
        .query_row("SELECT mac FROM machines WHERE id = ?1", [id], |r| r.get(0))
        .optional()?;
    let stored = stored.ok_or(Error::NotFound)?;
    let mac = parse_mac(&stored).ok_or_else(|| Error::Internal("stored MAC is broken".into()))?;
    send(mac)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_packet() {
        let mac = parse_mac("AA-BB-CC-DD-EE-0f").unwrap();
        assert_eq!(format_mac(mac), "aa:bb:cc:dd:ee:0f");
        let p = packet(mac);
        assert_eq!(
            (p.len(), &p[..7], &p[96..]),
            (102, &[255, 255, 255, 255, 255, 255, 0xaa][..], &mac[..])
        );
        for bad in [
            "",
            "aa:bb:cc:dd:ee",
            "aa:bb:cc:dd:ee:gg",
            "a:bb:cc:dd:ee:ff",
            "+a:bb:cc:dd:ee:ff",
        ] {
            assert!(parse_mac(bad).is_none(), "{bad}");
        }
    }
}
