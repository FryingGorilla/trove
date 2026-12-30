//! Appointments, and calendars followed by their secret iCal address (such as
//! Google Calendar's), which are read only. The interface parses them.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{delete, get, patch};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};
use crate::todos::time;

pub const MODULE: Module = Module {
    name: "calendar",
    migrations: &[
        "CREATE TABLE events (
            id INTEGER PRIMARY KEY,
            title TEXT NOT NULL,
            day TEXT NOT NULL,
            start TEXT NOT NULL DEFAULT '',
            end TEXT NOT NULL DEFAULT '');
        CREATE TABLE feeds (id INTEGER PRIMARY KEY, name TEXT NOT NULL, url TEXT NOT NULL)",
        "CREATE TABLE planner (id INTEGER PRIMARY KEY CHECK (id = 1), settings TEXT NOT NULL)",
    ],
    tables: &["events", "feeds", "planner"],
    routes,
};

/// How you like your days; the planner keeps to it.
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    pub wake: String,
    pub sleep: String,
    /// Minutes to leave between two blocks.
    pub gap: u32,
    /// Minutes a task takes when nothing says.
    pub length: u32,
    /// When you think best.
    pub focus_from: String,
    pub focus_to: String,
    /// Your own instructions: for planning, and for how to reply.
    pub rules: String,
    pub chat_rules: String,
    /// Put timed tasks into Google Calendar.
    pub copy_tasks: bool,
    /// The IANA zone of the browser that last looked.
    pub zone: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wake: "07:00".into(),
            sleep: "23:00".into(),
            gap: 10,
            length: 30,
            focus_from: "09:00".into(),
            focus_to: "12:00".into(),
            rules: String::new(),
            chat_rules: String::new(),
            copy_tasks: true,
            zone: String::new(),
        }
    }
}

pub fn settings(conn: &Connection) -> rusqlite::Result<Settings> {
    let text: Option<String> = conn
        .query_row("SELECT settings FROM planner WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(text
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default())
}

/// Writes the instructions a model was allowed to change.
pub fn instruct(conn: &Connection, planning: Option<&str>, replies: Option<&str>) -> Result<()> {
    let mut s = settings(conn)?;
    for (kept, new) in [(&mut s.rules, planning), (&mut s.chat_rules, replies)] {
        if let Some(new) = new {
            if new.len() > 2000 {
                return Err(Error::Bad(
                    "instructions are at most 2000 characters".into(),
                ));
            }
            *kept = new.trim().to_string();
        }
    }
    let text = serde_json::to_string(&s).map_err(|e| Error::Internal(e.to_string()))?;
    conn.execute("INSERT OR REPLACE INTO planner VALUES (1, ?1)", [text])?;
    Ok(())
}

async fn planner(State(db): State<Db>) -> Result<Json<Settings>> {
    Ok(Json(settings(&db.lock())?))
}

async fn configure(State(db): State<Db>, Json(s): Json<Settings>) -> Result<StatusCode> {
    save(&db.lock(), &s)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn save(conn: &Connection, s: &Settings) -> Result<()> {
    let times = [&s.wake, &s.sleep, &s.focus_from, &s.focus_to];
    let zone_ok = s
        .zone
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/_+-".contains(c));
    if times.iter().any(|t| t.is_empty() || !time(t))
        || s.gap > 120
        || !(5..=480).contains(&s.length)
        || s.rules.len() > 2000
        || s.chat_rules.len() > 2000
        || !zone_ok
    {
        return Err(Error::Bad("a setting is out of range".into()));
    }
    let text = serde_json::to_string(s).map_err(|e| Error::Internal(e.to_string()))?;
    conn.execute("INSERT OR REPLACE INTO planner VALUES (1, ?1)", [text])?;
    Ok(())
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct Event {
    #[serde(skip_deserializing)]
    pub id: i64,
    pub title: String,
    pub day: String,
    /// Empty for all day.
    pub start: String,
    pub end: String,
}

impl Event {
    pub fn check(&self) -> Result<()> {
        let ok = !self.title.trim().is_empty()
            && crate::day(&self.day).is_some()
            && time(&self.start)
            && time(&self.end)
            && self.start.is_empty() == self.end.is_empty()
            && (self.start.is_empty() || self.start < self.end);
        ok.then_some(())
            .ok_or_else(|| Error::Bad("need a title, a day, and an end after the start".into()))
    }
}

/// An event that spans most of a day, such as "Dad away 6:00-23:59", says
/// something about the day: it does not take your time.
pub fn passing(from: u32, to: u32) -> bool {
    to.saturating_sub(from) >= 12 * 60
}

/// The time on your wall clock: the zone of the browser that last looked.
pub fn now(conn: &Connection) -> chrono::NaiveDateTime {
    let zone = settings(conn)
        .ok()
        .and_then(|s| s.zone.parse::<chrono_tz::Tz>().ok());
    match zone {
        Some(zone) => chrono::Utc::now().with_timezone(&zone).naive_local(),
        None => chrono::Local::now().naive_local(),
    }
}

pub fn insert(conn: &Connection, e: &Event) -> Result<i64> {
    e.check()?;
    conn.execute(
        "INSERT INTO events (title, day, start, end) VALUES (?1, ?2, ?3, ?4)",
        (e.title.trim(), &e.day, &e.start, &e.end),
    )?;
    Ok(conn.last_insert_rowid())
}

async fn list(State(db): State<Db>) -> Result<Json<Vec<Event>>> {
    let conn = db.lock();
    let mut query =
        conn.prepare("SELECT id, title, day, start, end FROM events ORDER BY day, start, id")?;
    let events = query
        .query_map([], |r| {
            Ok(Event {
                id: r.get(0)?,
                title: r.get(1)?,
                day: r.get(2)?,
                start: r.get(3)?,
                end: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(events))
}

async fn add(State(db): State<Db>, Json(event): Json<Event>) -> Result<impl IntoResponse> {
    Ok(created(insert(&db.lock(), &event)?))
}

async fn change(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(e): Json<Event>,
) -> Result<StatusCode> {
    e.check()?;
    changed(db.lock().execute(
        "UPDATE events SET title = ?1, day = ?2, start = ?3, end = ?4 WHERE id = ?5",
        (e.title.trim(), e.day, e.start, e.end, id),
    )?)
}

async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(
        db.lock()
            .execute("DELETE FROM events WHERE id = ?1", [id])?,
    )
}

#[derive(Serialize)]
struct Feed {
    id: i64,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFeed {
    name: String,
    url: String,
}

/// The address is a secret that opens the calendar: it is never sent back.
async fn feeds(State(db): State<Db>) -> Result<Json<Vec<Feed>>> {
    let conn = db.lock();
    let mut query = conn.prepare("SELECT id, name FROM feeds ORDER BY id")?;
    let feeds = query
        .query_map([], |r| {
            Ok(Feed {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(feeds))
}

async fn follow(State(db): State<Db>, Json(new): Json<NewFeed>) -> Result<impl IntoResponse> {
    let url = new.url.trim().replacen("webcal://", "https://", 1);
    if new.name.trim().is_empty() || !url.starts_with("https://") {
        return Err(Error::Bad("need a name and an https address".into()));
    }
    let conn = db.lock();
    conn.execute(
        "INSERT INTO feeds (name, url) VALUES (?1, ?2)",
        (new.name.trim(), url),
    )?;
    Ok(created(conn.last_insert_rowid()))
}

async fn unfollow(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(db.lock().execute("DELETE FROM feeds WHERE id = ?1", [id])?)
}

/// Fetched calendars, so that opening the page does not fetch each time.
type Cache = Arc<Mutex<HashMap<String, (Instant, Arc<str>)>>>;

async fn ics(cache: Cache, db: Db, id: i64) -> Result<impl IntoResponse> {
    let url: Option<String> = db
        .lock()
        .query_row("SELECT url FROM feeds WHERE id = ?1", [id], |r| r.get(0))
        .optional()?;
    let url = url.ok_or(Error::NotFound)?;
    let lock = || cache.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = lock().get(&url).cloned();
    let text = match kept {
        Some((at, text)) if at.elapsed() < Duration::from_secs(600) => text,
        stale => match crate::ai::download(&url, 8_000_000).await {
            Ok((status, text)) if status.is_success() && text.contains("BEGIN:VCALENDAR") => {
                let text: Arc<str> = text.into();
                lock().insert(url, (Instant::now(), text.clone()));
                text
            }
            // Offline: yesterday's copy is better than nothing.
            other => match stale {
                Some((_, text)) => text,
                None => {
                    let why = match other {
                        Ok((status, _)) => format!("HTTP {status}, not a calendar"),
                        Err(why) => why,
                    };
                    return Err(Error::Bad(format!("cannot read the calendar: {why}")));
                }
            },
        },
    };
    Ok((
        [(header::CONTENT_TYPE, "text/calendar; charset=utf-8")],
        text.to_string(),
    ))
}

fn routes() -> Router<Db> {
    let cache = Cache::default();
    Router::new()
        .route("/api/planner", get(planner).put(configure))
        .route("/api/events", get(list).post(add))
        .route("/api/events/{id}", patch(change).delete(remove))
        .route("/api/feeds", get(feeds).post(follow))
        .route("/api/feeds/{id}", delete(unfollow))
        .route(
            "/api/feeds/{id}/ics",
            get(move |State(db): State<Db>, Path(id): Path<i64>| ics(cache.clone(), db, id)),
        )
}
