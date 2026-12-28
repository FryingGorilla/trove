//! Settings, one row of JSON for each section, and secrets apart from them.
//! Everything here is checked the same way whether the interface or a model
//! changes it. Secrets are never exported, listed or shown to a model.
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::store::{Db, Module};
use crate::{brief, calendar, inbox, memory, news, notify, school, weather};

pub const MODULE: Module = Module {
    name: "prefs",
    migrations: &[
        "CREATE TABLE prefs (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        "CREATE TABLE secrets (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    ],
    tables: &["prefs"],
    routes,
};

/// A section of the settings.
pub trait Section: Default + Serialize + DeserializeOwned {
    const KEY: &'static str;
    /// Tidies the values, or says what is wrong.
    fn check(&mut self) -> std::result::Result<(), String>;
}

/// What a section holds; its defaults if nothing is stored or it cannot be read.
pub fn get_section<S: Section>(conn: &Connection) -> S {
    conn.query_row("SELECT value FROM prefs WHERE key = ?1", [S::KEY], |r| {
        r.get::<_, String>(0)
    })
    .optional()
    .ok()
    .flatten()
    .and_then(|v| serde_json::from_str(&v).ok())
    .unwrap_or_default()
}

fn store(conn: &Connection, key: &str, value: &Value) -> Result<()> {
    conn.execute(
        "INSERT INTO prefs VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
        (key, value.to_string()),
    )?;
    Ok(())
}

pub fn secret(conn: &Connection, key: &str) -> String {
    conn.query_row("SELECT value FROM secrets WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .unwrap_or_default()
}

/// Keeps a secret; an empty one is forgotten.
pub fn keep_secret(conn: &Connection, key: &str, value: &str) -> Result<()> {
    if value.is_empty() {
        conn.execute("DELETE FROM secrets WHERE key = ?1", [key])?;
    } else {
        conn.execute(
            "INSERT INTO secrets VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
            (key, value),
        )?;
    }
    Ok(())
}

/// Every section that can be read and changed.
pub const SECTIONS: [&str; 10] = [
    "planner",
    "notifications",
    "memory",
    "home",
    "weather",
    "school",
    "news",
    "inbox",
    "brief",
    "appearance",
];

fn typed<S: Section>(conn: &Connection) -> Result<Value> {
    serde_json::to_value(get_section::<S>(conn)).map_err(|e| Error::Internal(e.to_string()))
}

fn parsed<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|e| Error::Bad(e.to_string()))
}

fn put<S: Section>(conn: &Connection, value: Value) -> Result<()> {
    let mut section: S = parsed(value)?;
    section.check().map_err(Error::Bad)?;
    let value = serde_json::to_value(section).map_err(|e| Error::Internal(e.to_string()))?;
    store(conn, S::KEY, &value)
}

pub fn read(conn: &Connection, key: &str) -> Result<Value> {
    let plain = |v: std::result::Result<Value, serde_json::Error>| {
        v.map_err(|e| Error::Internal(e.to_string()))
    };
    match key {
        "planner" => plain(serde_json::to_value(calendar::settings(conn)?)),
        "notifications" => plain(serde_json::to_value(notify::settings(conn)?)),
        "memory" => plain(serde_json::to_value(memory::settings(conn)?)),
        "home" => typed::<Home>(conn),
        "weather" => typed::<weather::Settings>(conn),
        "school" => typed::<school::Settings>(conn),
        "news" => typed::<news::Settings>(conn),
        "inbox" => typed::<inbox::Settings>(conn),
        "brief" => typed::<brief::Settings>(conn),
        "appearance" => typed::<Appearance>(conn),
        _ => Err(Error::NotFound),
    }
}

/// The section with `changes` laid over it, field by field. Saves nothing.
pub fn merged(conn: &Connection, key: &str, changes: &Value) -> Result<Value> {
    let mut value = read(conn, key)?;
    let Some(changes) = changes.as_object() else {
        return Err(Error::Bad("give the fields to change".into()));
    };
    for (field, new) in changes {
        if value.get(field).is_none() {
            return Err(Error::Bad(format!("{key} has no setting {field:?}")));
        }
        value[field] = new.clone();
    }
    Ok(value)
}

/// Changes some fields of a section.
pub fn write(conn: &Connection, key: &str, changes: &Value) -> Result<()> {
    let value = merged(conn, key, changes)?;
    match key {
        "planner" => calendar::save(conn, &parsed(value)?),
        "notifications" => notify::save(conn, &parsed(value)?),
        "memory" => memory::save(conn, &parsed(value)?),
        "home" => put::<Home>(conn, value),
        "weather" => put::<weather::Settings>(conn, value),
        "school" => put::<school::Settings>(conn, value),
        "news" => put::<news::Settings>(conn, value),
        "inbox" => put::<inbox::Settings>(conn, value),
        "brief" => put::<brief::Settings>(conn, value),
        "appearance" => put::<Appearance>(conn, value),
        _ => Err(Error::NotFound),
    }
}

/// The front page: which model answers there and what it may do.
#[derive(Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Home {
    /// As the chat names them; empty takes the chat's last one.
    pub provider: String,
    pub model: String,
    pub effort: String,
    /// "allow", "auto", "ask" or "deny". Its changes wait to be approved
    /// where they would ask.
    pub internet: String,
    pub data: String,
    pub write: String,
}

impl Section for Home {
    const KEY: &'static str = "home";

    fn check(&mut self) -> std::result::Result<(), String> {
        for (access, default) in [
            (&mut self.internet, "auto"),
            (&mut self.data, "allow"),
            (&mut self.write, "ask"),
        ] {
            if access.is_empty() {
                *access = default.into();
            }
            if !["allow", "auto", "ask", "deny"].contains(&access.as_str()) {
                return Err("permissions are allow, auto, ask or deny".into());
            }
        }
        Ok(())
    }
}

#[derive(Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Appearance {
    /// "system", "light" or "dark"; empty leaves each device as it chose.
    pub theme: String,
}

impl Section for Appearance {
    const KEY: &'static str = "appearance";

    fn check(&mut self) -> std::result::Result<(), String> {
        if !["", "system", "light", "dark"].contains(&self.theme.as_str()) {
            return Err("the theme is system, light or dark".into());
        }
        Ok(())
    }
}

async fn show(State(db): State<Db>, Path(key): Path<String>) -> Result<Json<Value>> {
    Ok(Json(read(&db.lock(), &key)?))
}

async fn change(
    State(db): State<Db>,
    Path(key): Path<String>,
    Json(changes): Json<Value>,
) -> Result<StatusCode> {
    write(&db.lock(), &key, &changes)?;
    Ok(StatusCode::NO_CONTENT)
}

fn routes() -> Router<Db> {
    Router::new().route("/api/prefs/{key}", get(show).patch(change))
}
