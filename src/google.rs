//! Google Calendar, read and written through a small script the user puts in
//! their own Google account (`google_script.js`): nothing to register, and no
//! sign-in that runs out. Tasks that have a time go into a calendar of their own.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as Url, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::calendar::{self, Event};
use crate::error::{Error, Result};
use crate::store::{Db, Module};

const SCRIPT: &str = include_str!("google_script.js");

pub const MODULE: Module = Module {
    name: "google",
    // Which event stands for which task, and what it said when last written.
    migrations: &["CREATE TABLE google_mirror (
        todo_id INTEGER PRIMARY KEY,
        event_id TEXT NOT NULL,
        signature TEXT NOT NULL)"],
    tables: &["google_mirror"],
    routes: Router::new,
};

/// `google.json`: the script's address and the key it expects.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Account {
    key: String,
    url: String,
}

#[derive(Clone)]
pub struct Google {
    dir: Arc<PathBuf>,
    /// One copying of tasks at a time, so none is created twice.
    syncing: Arc<Mutex<()>>,
}

fn say(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn is_script(url: &str) -> bool {
    url.starts_with("https://script.google.com/") && url.ends_with("/exec")
}

async fn ask(url: &str, request: &Value) -> std::result::Result<Value, String> {
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(40))
        .build()
        .map_err(say)?
        .post(url)
        .json(request)
        .send()
        .await
        .map_err(say)?;
    let status = response.status();
    let text = response.text().await.map_err(say)?;
    // A sign-in page instead of an answer means the script is not open to "Anyone".
    let value: Value = serde_json::from_str(&text).map_err(|_| {
        format!("Google says {status}. Is the script deployed with access for \"Anyone\"?")
    })?;
    match value["error"].as_str() {
        Some(why) => Err(format!("The script says: {why}")),
        None => Ok(value),
    }
}

/// Tasks that have a day and a time, as the events that stand for them.
fn timed_tasks(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<(i64, Event, u32)>> {
    conn.prepare(
        "SELECT id, CASE WHEN done_at != '' THEN '✓ ' ELSE '' END || title, due, start, minutes
         FROM todos WHERE start != '' AND due != ''",
    )?
    .query_map([], |r| {
        let event = Event {
            title: r.get(1)?,
            day: r.get(2)?,
            start: r.get(3)?,
            ..Event::default()
        };
        Ok((r.get(0)?, event, r.get(4)?))
    })?
    .collect()
}

/// Google's events as rows, one per day. The times arrive in the zone asked for.
fn rows(items: &Value) -> Vec<Found> {
    let mut found = Vec::new();
    for item in items.as_array().into_iter().flatten() {
        let id = item["id"].as_str().unwrap_or_default().to_string();
        let title = item["summary"].as_str().unwrap_or("(no title)").to_string();
        let mut row = |day: String, start: String, end: String| {
            found.push(Found {
                id: id.clone(),
                title: title.clone(),
                day,
                start,
                end,
            });
        };
        if let Some(first) = item["start"]["date"].as_str().and_then(crate::day) {
            let last = item["end"]["date"].as_str().and_then(crate::day);
            let days = first.iter_days().take(60);
            for day in days.take_while(|d| *d == first || last.is_some_and(|l| *d < l)) {
                row(day.to_string(), String::new(), String::new());
            }
        } else if let (Some(start), Some(end)) = (
            item["start"]["dateTime"].as_str(),
            item["end"]["dateTime"].as_str(),
        ) {
            let part = |t: &str, range: std::ops::Range<usize>| {
                t.get(range).unwrap_or_default().to_string()
            };
            let day = part(start, 0..10);
            let from = part(start, 11..16);
            let mut to = part(end, 11..16);
            // Past midnight: show it to the end of its first day.
            if part(end, 0..10) != day || to <= from {
                to = "23:59".into();
            }
            row(day, from, to);
        }
    }
    found
}

#[derive(Serialize, Clone)]
pub struct Found {
    pub id: String,
    pub title: String,
    pub day: String,
    pub start: String,
    pub end: String,
}

impl Google {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: Arc::new(dir.into()),
            syncing: Arc::default(),
        }
    }

    fn account(&self) -> Account {
        std::fs::read_to_string(self.dir.join("google.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn keep(&self, account: &Account) -> std::result::Result<(), String> {
        let text = serde_json::to_string(account).map_err(say)?;
        let mut options = std::fs::OpenOptions::new();
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut to = options
            .write(true)
            .create(true)
            .truncate(true)
            .open(self.dir.join("google.json"))
            .map_err(say)?;
        std::io::Write::write_all(&mut to, text.as_bytes()).map_err(say)
    }

    pub fn connected(&self) -> bool {
        is_script(&self.account().url)
    }

    async fn call(&self, mut request: Value) -> std::result::Result<Value, String> {
        let account = self.account();
        if !is_script(&account.url) {
            return Err("Google Calendar is not connected".into());
        }
        request["key"] = account.key.into();
        ask(&account.url, &request).await
    }

    /// Creates the event, or changes the one named. Returns its new name.
    async fn save(
        &self,
        db: &Db,
        id: Option<&str>,
        event: &Event,
        task: bool,
    ) -> std::result::Result<String, String> {
        let got = self
            .call(
                json!({ "action": "save", "id": id, "task": task, "zone": zone(db)?,
                "event": { "title": event.title, "day": event.day,
                    "start": event.start, "end": event.end } }),
            )
            .await?;
        Ok(got["id"].as_str().ok_or("no id")?.into())
    }

    async fn delete(&self, id: &str, task: bool) -> std::result::Result<(), String> {
        self.call(json!({ "action": "delete", "id": id, "task": task }))
            .await
            .map(drop)
    }

    /// Events of the main calendar from `from` up to the end of `to`.
    pub async fn list(
        &self,
        db: &Db,
        from: &str,
        to: &str,
    ) -> std::result::Result<Vec<Found>, String> {
        crate::day(from).ok_or("bad date")?;
        crate::day(to).ok_or("bad date")?;
        let got = self
            .call(json!({ "action": "list", "from": from, "to": to, "zone": zone(db)? }))
            .await?;
        let mut found = rows(&got["items"]);
        found.retain(|e| e.day.as_str() >= from && e.day.as_str() <= to);
        Ok(found)
    }

    pub async fn create(&self, db: &Db, event: &Event) -> std::result::Result<String, String> {
        self.save(db, None, event, false).await
    }

    /// Makes the calendar's copies of timed tasks match the tasks.
    pub async fn sync(&self, db: &Db) -> std::result::Result<(), String> {
        let settings = calendar::settings(&db.lock()).map_err(say)?;
        if !self.connected() || settings.zone.is_empty() {
            return Ok(());
        }
        let _one = self.syncing.lock().await;
        let (tasks, copies) = {
            let conn = db.lock();
            let tasks = if settings.copy_tasks {
                timed_tasks(&conn).map_err(say)?
            } else {
                Vec::new()
            };
            let copies: Vec<(i64, String, String)> = conn
                .prepare("SELECT todo_id, event_id, signature FROM google_mirror")
                .and_then(|mut q| {
                    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                        .collect()
                })
                .map_err(say)?;
            (tasks, copies)
        };
        for (id, mut event, minutes) in tasks.iter().map(|(i, e, m)| (*i, e.clone(), *m)) {
            event.end = later(&event.start, if minutes == 0 { 30 } else { minutes });
            let signature = format!(
                "{}|{}|{}|{}|{}",
                event.title, event.day, event.start, event.end, settings.zone
            );
            let old = copies.iter().find(|c| c.0 == id);
            if old.is_some_and(|c| c.2 == signature) {
                continue;
            }
            let old = old.map(|c| c.1.as_str());
            let event_id = self.save(db, old, &event, true).await?;
            db.lock()
                .execute(
                    "INSERT OR REPLACE INTO google_mirror VALUES (?1, ?2, ?3)",
                    (id, event_id, signature),
                )
                .map_err(say)?;
        }
        for (todo, event_id, _) in copies {
            if tasks.iter().any(|t| t.0 == todo) {
                continue;
            }
            self.delete(&event_id, true).await?;
            db.lock()
                .execute("DELETE FROM google_mirror WHERE todo_id = ?1", [todo])
                .map_err(say)?;
        }
        Ok(())
    }

    /// Copies tasks every minute, so that changes made by a model arrive too.
    pub async fn run(self, db: Db) {
        let mut last = String::new();
        let mut failures = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let now = self.sync(&db).await.err().unwrap_or_default();
            // The same failure is logged once, not every minute.
            if !now.is_empty() && now != last {
                crate::log::error("google", &now);
            }
            // A moment's trouble is not worth your attention.
            failures = if now.is_empty() { 0 } else { failures + 1 };
            let problem = if failures < 15 { "" } else { &now };
            let _ = crate::prefs::keep_secret(&db.lock(), "google.problem", problem);
            last = now;
        }
    }
}

/// `start` plus some minutes, held to the same day.
fn later(start: &str, minutes: u32) -> String {
    let mut parts = start.split(':').filter_map(|p| p.parse::<u32>().ok());
    let (h, m) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let at = (h * 60 + m + minutes).min(23 * 60 + 59);
    format!("{:02}:{:02}", at / 60, at % 60)
}

fn zone(db: &Db) -> std::result::Result<String, String> {
    let zone = calendar::settings(&db.lock()).map_err(say)?.zone;
    if zone.is_empty() {
        return Err("open the calendar once, so the time zone is known".into());
    }
    Ok(zone)
}

#[derive(Deserialize)]
struct Range {
    from: String,
    to: String,
}

fn bad(why: String) -> Error {
    Error::Bad(why)
}

async fn list(google: Google, State(db): State<Db>, Query(r): Query<Range>) -> Result<Json<Value>> {
    if !google.connected() {
        return Ok(Json(json!({ "connected": false, "events": [] })));
    }
    let events = google.list(&db, &r.from, &r.to).await.map_err(bad)?;
    Ok(Json(json!({ "connected": true, "events": events })))
}

async fn add(
    google: Google,
    State(db): State<Db>,
    Json(event): Json<Event>,
) -> Result<impl IntoResponse> {
    event.check()?;
    let id = google.create(&db, &event).await.map_err(bad)?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

async fn change(
    google: Google,
    State(db): State<Db>,
    Url(id): Url<String>,
    Json(event): Json<Event>,
) -> Result<Json<Value>> {
    event.check()?;
    // Moving an event changes its name here: the page needs the new one.
    let id = google
        .save(&db, Some(&id), &event, false)
        .await
        .map_err(bad)?;
    Ok(Json(json!({ "id": id })))
}

async fn remove(google: Google, Url(id): Url<String>) -> Result<StatusCode> {
    google.delete(&id, false).await.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Whether it is connected, and the script to paste, holding this server's key.
async fn status(google: Google) -> Result<Json<Value>> {
    let mut account = google.account();
    if account.key.is_empty() {
        account.key = crate::auth::random_hex().map_err(Error::Internal)?;
        google.keep(&account).map_err(Error::Internal)?;
    }
    Ok(Json(json!({ "connected": is_script(&account.url),
        "script": SCRIPT.replace("__KEY__", &account.key) })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Address {
    url: String,
}

/// Connects to the script at an address, or with an empty one, disconnects.
async fn connect(
    google: Google,
    State(db): State<Db>,
    Json(a): Json<Address>,
) -> Result<Json<Value>> {
    let mut account = google.account();
    account.url = a.url.trim().to_string();
    let mut name = Value::Null;
    if !account.url.is_empty() {
        if !is_script(&account.url) {
            return Err(Error::Bad(
                "that is not the web app address: it starts with https://script.google.com/ and ends with /exec".into(),
            ));
        }
        let ping = json!({ "action": "ping", "key": account.key });
        name = ask(&account.url, &ping).await.map_err(bad)?["name"].take();
    }
    google.keep(&account).map_err(Error::Internal)?;
    // What was copied belonged to the earlier connection.
    db.lock().execute("DELETE FROM google_mirror", [])?;
    Ok(Json(json!({ "name": name })))
}

pub fn routes(google: &Google) -> Router<Db> {
    let (a, b, c, d, e, f, g) = (
        google.clone(),
        google.clone(),
        google.clone(),
        google.clone(),
        google.clone(),
        google.clone(),
        google.clone(),
    );
    Router::new()
        .route(
            "/api/google",
            get(move || status(f)).put(move |db: State<Db>, a: Json<Address>| connect(g, db, a)),
        )
        .route(
            "/api/google/events",
            get(move |db: State<Db>, q: Query<Range>| list(a, db, q))
                .post(move |db: State<Db>, event: Json<Event>| add(b, db, event)),
        )
        .route(
            "/api/google/events/{id}",
            patch(move |db: State<Db>, id: Url<String>, event: Json<Event>| {
                change(c, db, id, event)
            })
            .delete(move |id: Url<String>| remove(d, id)),
        )
        .route(
            "/api/google/sync",
            post(async move |State(db): State<Db>| {
                e.sync(&db).await.map_err(bad)?;
                Result::Ok(StatusCode::NO_CONTENT)
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_tasks_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO todos (title, due, start, done_at)
             VALUES ('a', '2026-12-30', '09:00', ''), ('b', '2026-12-30', '10:00', 'x')",
            [],
        )
        .unwrap();
        let titles: Vec<String> = timed_tasks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.1.title)
            .collect();
        assert_eq!(titles, ["a", "✓ b"]);
    }

    #[test]
    fn events_become_rows() {
        let items = json!([
            { "id": "a", "summary": "call", "start": { "dateTime": "2026-12-29T09:00:00+02:00" },
              "end": { "dateTime": "2026-12-29T09:30:00+02:00" } },
            { "id": "b", "start": { "date": "2026-12-31" }, "end": { "date": "2027-01-02" } },
        ]);
        let found: Vec<String> = rows(&items)
            .iter()
            .map(|e| format!("{} {} {} {}", e.day, e.start, e.end, e.title))
            .collect();
        assert_eq!(
            found,
            [
                "2026-12-29 09:00 09:30 call",
                "2026-12-31   (no title)",
                "2027-01-01   (no title)"
            ]
        );
        assert!(is_script("https://script.google.com/macros/s/abc/exec"));
        assert!(!is_script("https://example.com/exec"));
        assert_eq!(later("23:30", 60), "23:59");
    }
}
