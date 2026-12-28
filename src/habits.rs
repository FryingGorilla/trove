//! Habits as in Loop Habit Tracker: yes/no or measured, with a frequency, and
//! one value per day. Scores and streaks are worked out in the interface.
use std::collections::BTreeMap;
use std::path::Path;

use axum::extract::{DefaultBodyLimit, Path as Url, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::day;
use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

/// What a yes/no day can hold. Measured habits store the amount times 1000.
pub const DONE: i64 = 1;
pub const SKIP: i64 = -1;

pub const MODULE: Module = Module {
    name: "habits",
    migrations: &[
        "CREATE TABLE habits (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        "CREATE TABLE habit_days (
            habit_id INTEGER NOT NULL REFERENCES habits (id) ON DELETE CASCADE,
            day TEXT NOT NULL,
            PRIMARY KEY (habit_id, day))",
        "ALTER TABLE habits ADD COLUMN question TEXT NOT NULL DEFAULT '';
         ALTER TABLE habits ADD COLUMN color INTEGER NOT NULL DEFAULT 8;
         ALTER TABLE habits ADD COLUMN measured INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE habits ADD COLUMN unit TEXT NOT NULL DEFAULT '';
         ALTER TABLE habits ADD COLUMN target REAL NOT NULL DEFAULT 0;
         ALTER TABLE habits ADD COLUMN times INTEGER NOT NULL DEFAULT 1;
         ALTER TABLE habits ADD COLUMN period INTEGER NOT NULL DEFAULT 1;
         ALTER TABLE habits ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE habit_days ADD COLUMN value INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE habits ADD COLUMN minutes INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE habits ADD COLUMN plan INTEGER NOT NULL DEFAULT 0;
         CREATE TABLE habit_slots (
            habit_id INTEGER NOT NULL REFERENCES habits (id) ON DELETE CASCADE,
            day TEXT NOT NULL,
            start TEXT NOT NULL,
            minutes INTEGER NOT NULL,
            PRIMARY KEY (habit_id, day))",
    ],
    tables: &["habits", "habit_days", "habit_slots"],
    routes,
};

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Habit {
    #[serde(skip_deserializing)]
    pub id: i64,
    pub name: String,
    pub question: String,
    /// An index into the interface's palette.
    pub color: u8,
    pub measured: bool,
    pub unit: String,
    pub target: f64,
    /// Wanted `times` times every `period` days.
    pub times: u32,
    pub period: u32,
    pub archived: bool,
    /// How long it takes; 0 if not said.
    pub minutes: u32,
    /// Whether the planner may give it a time.
    pub plan: bool,
    #[serde(skip_deserializing)]
    pub days: BTreeMap<String, i64>,
    /// The time set aside for it on a day.
    #[serde(skip_deserializing)]
    pub slots: BTreeMap<String, Slot>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub start: String,
    pub minutes: u32,
}

impl Habit {
    fn check(&self) -> Result<()> {
        let ok = !self.name.trim().is_empty()
            && (1..=365).contains(&self.period)
            && (1..=self.period).contains(&self.times)
            && self.color < 20
            && self.target >= 0.0
            && self.minutes <= 24 * 60;
        ok.then_some(())
            .ok_or_else(|| Error::Bad("need a name and a sensible frequency".into()))
    }
}

pub fn list_all(conn: &Connection) -> rusqlite::Result<Vec<Habit>> {
    let mut query = conn.prepare(
        "SELECT id, name, question, color, measured, unit, target, times, period, archived,
             minutes, plan
         FROM habits ORDER BY archived, id",
    )?;
    let mut days = conn.prepare("SELECT day, value FROM habit_days WHERE habit_id = ?1")?;
    let mut habits = query
        .query_map([], |r| {
            Ok(Habit {
                id: r.get(0)?,
                name: r.get(1)?,
                question: r.get(2)?,
                color: r.get(3)?,
                measured: r.get(4)?,
                unit: r.get(5)?,
                target: r.get(6)?,
                times: r.get(7)?,
                period: r.get(8)?,
                archived: r.get(9)?,
                minutes: r.get(10)?,
                plan: r.get(11)?,
                days: BTreeMap::new(),
                slots: BTreeMap::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut slots =
        conn.prepare("SELECT day, start, minutes FROM habit_slots WHERE habit_id = ?1")?;
    for habit in &mut habits {
        habit.slots = slots
            .query_map([habit.id], |r| {
                let slot = Slot {
                    start: r.get(1)?,
                    minutes: r.get(2)?,
                };
                Ok((r.get(0)?, slot))
            })?
            .collect::<rusqlite::Result<_>>()?;
        habit.days = days
            .query_map([habit.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(habits)
}

pub fn insert(conn: &Connection, h: &Habit) -> Result<i64> {
    h.check()?;
    conn.execute(
        "INSERT INTO habits (name, question, color, measured, unit, target, times, period, archived,
             minutes, plan)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        (
            h.name.trim(),
            &h.question,
            h.color,
            h.measured,
            &h.unit,
            h.target,
            h.times,
            h.period,
            h.archived,
            h.minutes,
            h.plan,
        ),
    )?;
    Ok(conn.last_insert_rowid())
}

/// Sets a day's value; nothing clears it.
pub fn mark(conn: &Connection, id: i64, on: &str, value: Option<i64>) -> Result<()> {
    if day(on).is_none() {
        return Err(Error::Bad("bad date".into()));
    }
    let exists: bool = conn.query_row("SELECT count(*) FROM habits WHERE id = ?1", [id], |r| {
        r.get(0)
    })?;
    if !exists {
        return Err(Error::NotFound);
    }
    match value {
        Some(value) => conn.execute(
            "INSERT INTO habit_days (habit_id, day, value) VALUES (?1, ?2, ?3)
             ON CONFLICT (habit_id, day) DO UPDATE SET value = excluded.value",
            (id, on, value),
        )?,
        None => conn.execute(
            "DELETE FROM habit_days WHERE habit_id = ?1 AND day = ?2",
            (id, on),
        )?,
    };
    Ok(())
}

/// Sets aside a time for a habit on a day; an empty start clears it.
pub fn schedule(conn: &Connection, id: i64, on: &str, slot: &Slot) -> Result<()> {
    let ok = day(on).is_some() && crate::todos::time(&slot.start) && slot.minutes <= 24 * 60;
    if !ok {
        return Err(Error::Bad("bad date or time".into()));
    }
    if slot.start.is_empty() {
        conn.execute(
            "DELETE FROM habit_slots WHERE habit_id = ?1 AND day = ?2",
            (id, on),
        )?;
        return Ok(());
    }
    let found = conn.execute(
        "INSERT OR REPLACE INTO habit_slots SELECT id, ?2, ?3, ?4 FROM habits WHERE id = ?1",
        (id, on, &slot.start, slot.minutes),
    )?;
    if found == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

async fn slot(
    State(db): State<Db>,
    Url((id, on)): Url<(i64, String)>,
    Json(slot): Json<Slot>,
) -> Result<StatusCode> {
    schedule(&db.lock(), id, &on, &slot)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(State(db): State<Db>) -> Result<Json<Vec<Habit>>> {
    Ok(Json(list_all(&db.lock())?))
}

async fn add(State(db): State<Db>, Json(mut habit): Json<Habit>) -> Result<impl IntoResponse> {
    habit.times = habit.times.max(1);
    habit.period = habit.period.max(1);
    Ok(created(insert(&db.lock(), &habit)?))
}

async fn change(
    State(db): State<Db>,
    Url(id): Url<i64>,
    Json(h): Json<Habit>,
) -> Result<StatusCode> {
    h.check()?;
    changed(db.lock().execute(
        "UPDATE habits SET name = ?1, question = ?2, color = ?3, measured = ?4, unit = ?5,
             target = ?6, times = ?7, period = ?8, archived = ?9, minutes = ?10, plan = ?11
         WHERE id = ?12",
        (
            h.name.trim(),
            &h.question,
            h.color,
            h.measured,
            &h.unit,
            h.target,
            h.times,
            h.period,
            h.archived,
            h.minutes,
            h.plan,
            id,
        ),
    )?)
}

async fn remove(State(db): State<Db>, Url(id): Url<i64>) -> Result<StatusCode> {
    changed(
        db.lock()
            .execute("DELETE FROM habits WHERE id = ?1", [id])?,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    value: Option<i64>,
}

async fn tick(
    State(db): State<Db>,
    Url((id, on)): Url<(i64, String)>,
    Json(m): Json<Mark>,
) -> Result<StatusCode> {
    mark(&db.lock(), id, &on, m.value)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Reads a full backup made by Loop Habit Tracker (a SQLite database) and adds
/// its habits. Returns how many.
pub(crate) fn import_loop(target: &mut Connection, path: &Path) -> Result<usize> {
    let bad = |e: rusqlite::Error| Error::Bad(format!("not a Loop backup: {e}"));
    let source =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(bad)?;
    let mut habits = source
        .prepare(
            "SELECT Id, name, question, color, type, unit, target_value, freq_num, freq_den, archived
             FROM Habits ORDER BY position",
        )
        .map_err(bad)?;
    let mut entries = source
        .prepare("SELECT timestamp, value FROM Repetitions WHERE habit = ?1")
        .map_err(bad)?;
    let tx = target.transaction()?;
    let mut count = 0;
    let mut rows = habits.query([]).map_err(bad)?;
    while let Some(r) = rows.next().map_err(bad)? {
        let old: i64 = r.get(0).map_err(bad)?;
        let text = |i| r.get::<_, Option<String>>(i).map(Option::unwrap_or_default);
        let number = |i| r.get::<_, Option<i64>>(i).map(Option::unwrap_or_default);
        let measured = number(4).map_err(bad)? == 1;
        let period = number(8).map_err(bad)?.clamp(1, 365) as u32;
        let habit = Habit {
            name: text(1).map_err(bad)?,
            question: text(2).map_err(bad)?,
            color: number(3).map_err(bad)?.clamp(0, 19) as u8,
            measured,
            unit: text(5).map_err(bad)?,
            target: r
                .get::<_, Option<f64>>(6)
                .map_err(bad)?
                .unwrap_or_default()
                .max(0.0),
            times: (number(7).map_err(bad)?.clamp(1, 365) as u32).min(period),
            period,
            archived: number(9).map_err(bad)? != 0,
            ..Habit::default()
        };
        let id = insert(&tx, &habit)?;
        let mut days = entries.query([old]).map_err(bad)?;
        while let Some(e) = days.next().map_err(bad)? {
            let (ms, value): (i64, i64) = (e.get(0).map_err(bad)?, e.get(1).map_err(bad)?);
            let Some(date) = chrono::DateTime::from_timestamp_millis(ms) else {
                continue;
            };
            // Loop: 2 is done by hand, 3 skipped; 1 is filled in by itself.
            let value = match value {
                _ if measured && value > 0 => value,
                2 if !measured => DONE,
                3 => SKIP,
                _ => continue,
            };
            mark(&tx, id, &date.date_naive().to_string(), Some(value))?;
        }
        count += 1;
    }
    tx.commit()?;
    Ok(count)
}

async fn import(State(db): State<Db>, file: axum::body::Bytes) -> Result<Json<Value>> {
    let path = std::env::temp_dir().join(format!(
        "trove-loop-{}",
        crate::auth::random_hex().map_err(Error::Internal)?
    ));
    std::fs::write(&path, &file)?;
    let count = import_loop(&mut db.lock(), &path);
    let _ = std::fs::remove_file(&path);
    Ok(Json(json!({ "habits": count? })))
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/habits", get(list).post(add))
        .route("/api/habits/{id}", patch(change).delete(remove))
        .route("/api/habits/{id}/days/{day}", put(tick))
        .route("/api/habits/{id}/slots/{day}", put(slot))
        .route(
            "/api/import/loop",
            post(import).layer(DefaultBodyLimit::max(32 << 20)),
        )
}
