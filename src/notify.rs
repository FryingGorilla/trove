//! Reminders on your phone or computer: before tasks and events, when a habit
//! has its time, a summary in the morning and unfinished habits in the evening.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::google::Google;
use crate::push::{self, Browser};
use crate::store::{Db, Module};
use crate::{calendar, habits};

pub const MODULE: Module = Module {
    name: "notify",
    migrations: &[
        "CREATE TABLE notify_settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
         CREATE TABLE notify_browsers (
            endpoint TEXT PRIMARY KEY, p256dh TEXT NOT NULL, auth TEXT NOT NULL);
         CREATE TABLE notify_sent (key TEXT PRIMARY KEY, day TEXT NOT NULL)",
    ],
    // Browsers belong to this server's key, so they are not exported.
    tables: &["notify_settings"],
    routes: Router::new,
};

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub tasks: bool,
    pub events: bool,
    pub habits: bool,
    /// Replies in chat that were ready while you were elsewhere.
    pub chats: bool,
    /// Lessons that differ from the timetable.
    pub lessons: bool,
    /// Minutes of warning before a task or an event.
    pub lead: u32,
    /// When to sum up the day, or empty for never.
    pub morning: String,
    /// When to name the habits not yet done, or empty for never.
    pub evening: String,
    /// Say nothing outside your waking hours.
    pub quiet: bool,
    /// Name things, or only say that something is due.
    pub titles: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tasks: true,
            events: true,
            habits: true,
            chats: true,
            lessons: true,
            lead: 10,
            morning: String::new(),
            evening: String::new(),
            quiet: true,
            titles: true,
        }
    }
}

pub fn settings(conn: &Connection) -> Result<Settings> {
    let found: Option<String> = conn
        .query_row("SELECT json FROM notify_settings", [], |r| r.get(0))
        .optional()?;
    Ok(found
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

/// One thing to say, and the moment for it.
#[derive(Debug, PartialEq)]
struct Due {
    /// Said once: the same key is not sent again.
    key: String,
    at: NaiveDateTime,
    title: String,
    body: String,
    url: String,
}

struct Timed {
    title: String,
    start: String,
}

fn at(day: NaiveDate, time: &str) -> Option<NaiveDateTime> {
    NaiveTime::parse_from_str(time, "%H:%M")
        .ok()
        .map(|t| day.and_time(t))
}

fn names(conn: &Connection, sql: &str, day: &str) -> Result<Vec<Timed>> {
    let found = conn
        .prepare(sql)?
        .query_map([day], |r| {
            Ok(Timed {
                title: r.get(0)?,
                start: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// Everything there is to say about a day. `google` holds that day's events
/// from there, as title and start.
fn day_of(conn: &Connection, day: NaiveDate, google: &[(String, String)]) -> Result<Vec<Due>> {
    let s = settings(conn)?;
    let date = day.to_string();
    let lead = TimeDelta::minutes(s.lead.into());
    let tasks = names(
        conn,
        "SELECT title, start FROM todos WHERE due = ?1 AND done_at = ''
         ORDER BY start, priority DESC",
        &date,
    )?;
    let mut events = names(
        conn,
        "SELECT title, start FROM events WHERE day = ?1 ORDER BY start",
        &date,
    )?;
    events.extend(google.iter().map(|(title, start)| Timed {
        title: title.clone(),
        start: start.clone(),
    }));
    let habits: Vec<Timed> = habits::for_day(conn, &date)?
        .into_iter()
        .filter(habits::DailyHabit::unfinished)
        .map(|h| Timed {
            title: h.name,
            start: h.start.unwrap_or_default(),
        })
        .collect();

    let mut due = Vec::new();
    let named = |title: &str, otherwise: &str| {
        if s.titles {
            title.to_string()
        } else {
            otherwise.to_string()
        }
    };
    let each = [
        (s.tasks, &tasks, "task", "A task", lead, "/#todos"),
        (s.events, &events, "event", "An event", lead, "/#calendar"),
        (
            s.habits,
            &habits,
            "habit",
            "A habit",
            TimeDelta::zero(),
            "/#habits",
        ),
    ];
    for (on, list, kind, otherwise, lead, url) in each {
        for item in list.iter().filter(|_| on) {
            let Some(start) = at(day, &item.start) else {
                continue;
            };
            due.push(Due {
                key: format!("{kind} {date} {} {}", item.start, item.title),
                at: start - lead,
                title: named(&item.title, otherwise),
                body: format!("at {}", item.start),
                url: url.into(),
            });
        }
    }
    let list = |items: &[Timed]| {
        let all: Vec<&str> = items.iter().take(8).map(|i| i.title.as_str()).collect();
        all.join(", ")
    };
    let habit_count = if habits.len() == 1 {
        "1 habit".into()
    } else {
        format!("{} habits", habits.len())
    };
    if let Some(morning) = at(day, &s.morning) {
        let count = format!(
            "{} tasks, {} events, {habit_count}",
            tasks.len(),
            events.len()
        );
        let body = if s.titles && !tasks.is_empty() {
            format!("{count}. {}", list(&tasks))
        } else {
            count
        };
        due.push(Due {
            key: format!("morning {date}"),
            at: morning,
            title: "Your day".into(),
            body,
            url: "/#calendar".into(),
        });
    }
    if let Some(evening) = at(day, &s.evening)
        && !habits.is_empty()
    {
        due.push(Due {
            key: format!("evening {date}"),
            at: evening,
            title: format!("{habit_count} left today"),
            body: named(&list(&habits), ""),
            url: "/#habits".into(),
        });
    }
    Ok(due)
}

/// What waits for you in chats. Whoever still looks at the page has seen it after
/// these twenty seconds.
fn chats(conn: &Connection, now: NaiveDateTime) -> Result<Vec<Due>> {
    let s = settings(conn)?;
    let mut query = conn.prepare(
        "SELECT id, title, unseen, updated_at FROM chats WHERE unseen > 0 AND updated_at
         BETWEEN datetime('now', '-10 minutes') AND datetime('now', '-20 seconds')",
    )?;
    let due = query
        .query_map([], |r| {
            let (id, unseen): (i64, u8) = (r.get(0)?, r.get(2)?);
            let (title, when): (String, String) = (r.get(1)?, r.get(3)?);
            Ok(Due {
                key: format!("chat {id} {when}"),
                at: now,
                title: match unseen {
                    crate::ai::ASKS => "A chat needs your yes or no".into(),
                    _ => "Your answer is ready".into(),
                },
                body: if s.titles { title } else { String::new() },
                url: format!("/#chat/{id}"),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(if s.chats { due } else { Vec::new() })
}

/// Lessons that will not be as usual. What was sent is remembered for three days,
/// so this looks no further ahead.
fn lessons(conn: &Connection, now: NaiveDateTime) -> Result<Vec<Due>> {
    let s = settings(conn)?;
    if !s.lessons {
        return Ok(Vec::new());
    }
    let today = now.date();
    let named = |body: String| if s.titles { body } else { String::new() };
    let mut due = Vec::new();
    for (day, said) in crate::school::changed_days(conn, today, today + TimeDelta::days(3)) {
        let said = said.join(". ");
        let when = match (day - today).num_days() {
            0 => "today".into(),
            1 => "tomorrow".into(),
            _ => day.format("on %A").to_string(),
        };
        due.push(Due {
            key: format!("lessons {day} {said}"),
            at: now,
            title: format!("Lessons are different {when}"),
            body: named(said.chars().take(300).collect()),
            url: "/#school".into(),
        });
    }
    if let Some((at, count)) = crate::school::new_timetable(conn)
        && chrono::Utc::now().timestamp() - at < 2 * 86_400
    {
        due.push(Due {
            key: format!("timetable {at}"),
            at: now,
            title: "The timetable has changed".into(),
            body: named(format!("{count} of your lessons are different")),
            url: "/#school".into(),
        });
    }
    Ok(due)
}

/// Whether a moment is one to speak at: it has just come, and you are awake or
/// do not mind.
fn now_for(due: &Due, now: NaiveDateTime, awake: (&str, &str), quiet: bool) -> bool {
    let late = now - due.at;
    if late < TimeDelta::zero() || late >= TimeDelta::minutes(10) {
        return false;
    }
    let time = now.format("%H:%M").to_string();
    let (wake, sleep) = awake;
    // Bedtime after midnight wraps around.
    let up = if wake <= sleep {
        time.as_str() >= wake && time.as_str() < sleep
    } else {
        time.as_str() >= wake || time.as_str() < sleep
    };
    !quiet || up
}

/// Google's events of a day as title and start, and when they were fetched.
type Seen = HashMap<NaiveDate, (Instant, Vec<(String, String)>)>;

#[derive(Clone)]
pub struct Notify {
    dir: Arc<PathBuf>,
    google: Google,
}

impl Notify {
    pub fn new(dir: &Path, google: Google) -> Self {
        Self {
            dir: Arc::new(dir.into()),
            google,
        }
    }

    /// Sends to every browser that asked, forgetting those that are gone.
    async fn tell(&self, db: &Db, message: &Value) -> std::result::Result<usize, String> {
        let browsers: Vec<Browser> = db
            .lock()
            .prepare("SELECT endpoint, p256dh, auth FROM notify_browsers")
            .and_then(|mut q| {
                q.query_map([], |r| {
                    Ok(Browser {
                        endpoint: r.get(0)?,
                        p256dh: r.get(1)?,
                        auth: r.get(2)?,
                    })
                })?
                .collect()
            })
            .map_err(|e| e.to_string())?;
        let key = push::server_key(&self.dir)?;
        let text = message.to_string();
        let mut sent = 0;
        let mut failed = None;
        for browser in &browsers {
            match push::send(&key, browser, &text).await {
                Ok(true) => sent += 1,
                Ok(false) => {
                    db.lock()
                        .execute(
                            "DELETE FROM notify_browsers WHERE endpoint = ?1",
                            [&browser.endpoint],
                        )
                        .map_err(|e| e.to_string())?;
                }
                Err(why) => failed = Some(why),
            }
        }
        match failed {
            Some(why) if sent == 0 => Err(why),
            _ => Ok(sent),
        }
    }

    async fn tick(&self, db: &Db, google: &mut Seen) -> std::result::Result<(), String> {
        let say = |e: Error| match e {
            Error::Bad(why) => why,
            _ => "cannot read".into(),
        };
        let (now, plan, quiet, anyone) = {
            let conn = db.lock();
            let anyone: i64 = conn
                .query_row("SELECT count(*) FROM notify_browsers", [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            (
                calendar::now(&conn),
                calendar::settings(&conn).map_err(|e| e.to_string())?,
                settings(&conn).map_err(say)?.quiet,
                anyone > 0,
            )
        };
        if !anyone {
            return Ok(());
        }
        // A reminder just after midnight is sent the evening before.
        let mut due = Vec::new();
        for day in [now.date(), (now + TimeDelta::days(1)).date()] {
            let fresh = google
                .get(&day)
                .is_some_and(|g| g.0.elapsed() < Duration::from_secs(600));
            if !fresh && self.google.connected() {
                // Without Google the rest is still said.
                let text = day.to_string();
                if let Ok(found) = self.google.list(db, &text, &text).await {
                    let found = found.into_iter().map(|e| (e.title, e.start)).collect();
                    google.insert(day, (Instant::now(), found));
                }
            }
            let theirs = google.get(&day).map(|g| g.1.as_slice()).unwrap_or_default();
            due.extend(day_of(&db.lock(), day, theirs).map_err(say)?);
        }
        google.retain(|day, _| *day >= now.date());
        due.extend(chats(&db.lock(), now).map_err(say)?);
        due.extend(lessons(&db.lock(), now).map_err(say)?);
        for d in due {
            if !now_for(&d, now, (&plan.wake, &plan.sleep), quiet) {
                continue;
            }
            let first = db
                .lock()
                .execute(
                    "INSERT OR IGNORE INTO notify_sent VALUES (?1, ?2)",
                    (&d.key, now.date().to_string()),
                )
                .map_err(|e| e.to_string())?;
            if first == 1 {
                self.tell(
                    db,
                    &json!({ "title": d.title, "body": d.body, "tag": d.key, "url": d.url }),
                )
                .await?;
            }
        }
        db.lock()
            .execute(
                "DELETE FROM notify_sent WHERE day < ?1",
                [(now - TimeDelta::days(3)).date().to_string()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn run(self, db: Db) {
        let mut google = HashMap::new();
        let mut last = String::new();
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let now = self.tick(&db, &mut google).await.err().unwrap_or_default();
            if !now.is_empty() && now != last {
                crate::log::error("notify", &now);
            }
            last = now;
        }
    }
}

async fn read(notify: Notify, State(db): State<Db>) -> Result<Json<Value>> {
    let key = push::server_key(&notify.dir).map_err(Error::Internal)?;
    let conn = db.lock();
    let browsers: i64 = conn.query_row("SELECT count(*) FROM notify_browsers", [], |r| r.get(0))?;
    Ok(Json(json!({ "settings": settings(&conn)?,
        "key": push::public(&key), "browsers": browsers })))
}

async fn write(State(db): State<Db>, Json(s): Json<Settings>) -> Result<StatusCode> {
    save(&db.lock(), &s)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn save(conn: &Connection, s: &Settings) -> Result<()> {
    let time = |t: &str| crate::todos::time(t);
    if s.lead > 24 * 60 || !time(&s.morning) || !time(&s.evening) {
        return Err(Error::Bad("bad time".into()));
    }
    let text = serde_json::to_string(s).map_err(|e| Error::Internal(e.to_string()))?;
    conn.execute(
        "INSERT OR REPLACE INTO notify_settings VALUES (1, ?1)",
        [text],
    )?;
    Ok(())
}

/// What the browser's `PushSubscription` turns into.
#[derive(Deserialize)]
struct Subscription {
    endpoint: String,
    keys: Keys,
}

#[derive(Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

async fn subscribe(State(db): State<Db>, Json(s): Json<Subscription>) -> Result<StatusCode> {
    if !push::known_service(&s.endpoint) {
        return Err(Error::Bad(
            "this browser's push service is not known".into(),
        ));
    }
    db.lock().execute(
        "INSERT OR REPLACE INTO notify_browsers VALUES (?1, ?2, ?3)",
        (s.endpoint, s.keys.p256dh, s.keys.auth),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Endpoint {
    endpoint: String,
}

async fn unsubscribe(State(db): State<Db>, Json(e): Json<Endpoint>) -> Result<StatusCode> {
    db.lock().execute(
        "DELETE FROM notify_browsers WHERE endpoint = ?1",
        [e.endpoint],
    )?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes(notify: &Notify) -> Router<Db> {
    let (a, b) = (notify.clone(), notify.clone());
    Router::new()
        .route(
            "/api/notify",
            get(move |db: State<Db>| read(a, db)).put(write),
        )
        .route("/api/notify/browser", post(subscribe).delete(unsubscribe))
        .route(
            "/api/notify/test",
            post(async move |State(db): State<Db>| {
                let message = json!({ "title": "Trove", "body": "Notifications work.",
                    "tag": "test", "url": "/#settings" });
                let sent = b.tell(&db, &message).await.map_err(Error::Bad)?;
                Result::Ok(Json(json!({ "sent": sent })))
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn habit_reminders_and_summaries_only_include_unfinished_goals() {
        let db = crate::store::open(
            Path::new(":memory:"),
            &[
                crate::todos::MODULE,
                habits::MODULE,
                crate::calendar::MODULE,
                MODULE,
            ],
        )
        .unwrap();
        let conn = db.lock();
        save(
            &conn,
            &Settings {
                morning: "08:00".into(),
                evening: "20:00".into(),
                ..Settings::default()
            },
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO habits (name, measured, target, period, archived) VALUES
                ('Pages', 1, 10, 7, 0), ('Stretch', 0, 0, 7, 0), ('Walk', 0, 0, 1, 0),
                ('Steps', 1, 10, 1, 0), ('Rest', 0, 0, 1, 1), ('Distance', 1, 5, 7, 0);
             INSERT INTO habit_days VALUES
                (1, '2026-03-01', 4000), (1, '2026-03-02', 6000), (2, '2026-03-01', 1),
                (3, '2026-03-02', -1), (4, '2026-03-02', 10000),
                (6, '2026-03-01', 5000), (6, '2026-03-02', 2000);
             INSERT INTO habit_slots SELECT id, '2026-03-02', '17:00', 30 FROM habits;",
        )
        .unwrap();
        let day = crate::day("2026-03-02").unwrap();
        let due = day_of(&conn, day, &[]).unwrap();
        assert_eq!(due.len(), 3);
        assert_eq!(due[0].title, "Pages");
        assert_eq!(due[1].body, "0 tasks, 0 events, 1 habit");
        assert_eq!(due[2].title, "1 habit left today");
        assert_eq!(due[2].body, "Pages");
    }

    #[test]
    fn says_things_at_their_time_and_only_awake() {
        let db = crate::store::open(
            Path::new(":memory:"),
            &[
                crate::todos::MODULE,
                crate::habits::MODULE,
                crate::calendar::MODULE,
                crate::ai::MODULE,
                MODULE,
            ],
        )
        .unwrap();
        let conn = db.lock();
        conn.execute_batch(
            "INSERT INTO todos (title, due, start) VALUES ('report', '2026-12-28', '09:00');
             INSERT INTO events (title, day, start, end)
                 VALUES ('dentist', '2026-12-28', '10:00', '11:00');",
        )
        .unwrap();
        let day = crate::day("2026-12-28").unwrap();
        let due = day_of(&conn, day, &[]).ok().unwrap();
        let said: Vec<String> = due
            .iter()
            .map(|d| format!("{} {}", d.at.format("%H:%M"), d.title))
            .collect();
        assert_eq!(said, ["08:50 report", "09:50 dentist"]);
        let time = |t| at(day, t).unwrap();
        let awake = ("07:00", "23:00");
        assert!(now_for(&due[0], time("08:51"), awake, true));
        assert!(!now_for(&due[0], time("08:49"), awake, true));
        assert!(!now_for(&due[0], time("09:05"), awake, true));
        assert!(!now_for(&due[0], time("08:51"), ("09:00", "23:00"), true));
        // Of chats: what you have not seen, and not at once.
        conn.execute_batch(
            "INSERT INTO chats (title, model, messages, unseen, updated_at) VALUES
                 ('a chart', '', '[]', 1, datetime('now', '-1 minutes')),
                 ('a file', '', '[]', 2, datetime('now', '-2 minutes')),
                 ('seen', '', '[]', 0, datetime('now', '-1 minutes')),
                 ('just now', '', '[]', 1, datetime('now')),
                 ('long ago', '', '[]', 1, datetime('now', '-1 days'));",
        )
        .unwrap();
        let said = |conn: &Connection| -> Vec<String> {
            let due = chats(conn, time("08:51")).ok().unwrap();
            due.iter()
                .map(|d| format!("{}: {}", d.title, d.body))
                .collect()
        };
        assert_eq!(
            said(&conn),
            [
                "Your answer is ready: a chart",
                "A chat needs your yes or no: a file"
            ]
        );
        let quiet = Settings {
            chats: false,
            ..Settings::default()
        };
        save(&conn, &quiet).ok().unwrap();
        assert!(said(&conn).is_empty());
    }
}
