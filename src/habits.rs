//! Habits as in Loop Habit Tracker: yes/no or measured, with a frequency, and
//! one value per day. Scores and streaks are worked out in the interface.
use std::collections::BTreeMap;
use std::path::Path;

use axum::extract::{DefaultBodyLimit, Path as Url, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::day;
use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

/// What a yes/no day can hold. Measured habits store the amount times 1000.
pub const DONE: i64 = 1;
pub const SKIP: i64 = -1;
// Amounts cross the browser boundary as whole thousandths.
const MAX_MARK: i64 = (1 << 53) - 1;
// Above 2^43 adjacent thousandths can round to the same REAL goal.
const MAX_TARGET: f64 = (1_u64 << 43) as f64;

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
        "ALTER TABLE habits ADD COLUMN request_id TEXT;
         CREATE UNIQUE INDEX habit_requests ON habits(request_id) WHERE request_id IS NOT NULL",
    ],
    tables: &["habits", "habit_days", "habit_slots"],
    routes,
};

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Habit {
    #[serde(skip_deserializing)]
    pub id: i64,
    /// One per creation attempt, reused if its reply was lost.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub history_revision: String,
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
    // Keep the numeric days API. Only old amounts outside the browser's
    // integer range also need their original digits.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub exact: BTreeMap<String, String>,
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
    pub(crate) fn check(&self) -> Result<()> {
        let ok = !self.name.trim().is_empty()
            && (1..=365).contains(&self.period)
            && (1..=self.period).contains(&self.times)
            && self.color < 20
            && self.target >= 0.0
            && self.minutes <= 24 * 60;
        ok.then_some(())
            .ok_or_else(|| Error::Bad("need a name and a sensible frequency".into()))
    }

    fn check_target(&self, conn: &Connection, existing: Option<i64>) -> Result<()> {
        if !self.measured || (self.target > 0.0 && self.target <= MAX_TARGET) {
            return Ok(());
        }
        // Keep imported and older goals editable and archivable.
        if let Some(id) = existing
            && conn
                .query_row(
                    "SELECT measured AND target = ?2 FROM habits WHERE id = ?1",
                    (id, self.target),
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
                .ok_or(Error::NotFound)?
        {
            return Ok(());
        }
        Err(Error::Bad(format!(
            "set a goal above zero and at most {MAX_TARGET}"
        )))
    }

    // Compare the fields a full edit replaces while holding the same database
    // lock as the write. Marks and scheduled times are independent.
    fn matches(&self, conn: &Connection, id: i64) -> Result<bool> {
        conn.query_row(
            "SELECT name = ?2 AND question = ?3 AND color = ?4 AND measured = ?5
                AND unit = ?6 AND target = ?7 AND times = ?8 AND period = ?9
                AND archived = ?10 AND minutes = ?11 AND plan = ?12 AND request_id IS ?13
             FROM habits WHERE id = ?1",
            (
                id,
                self.name.trim(),
                &self.question,
                self.color,
                self.measured,
                &self.unit,
                self.target,
                self.times,
                self.period,
                self.archived,
                self.minutes,
                self.plan,
                &self.request_id,
            ),
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound)
    }
}

#[derive(Serialize)]
pub struct DailyHabit {
    id: i64,
    pub name: String,
    color: u8,
    measured: bool,
    pub start: Option<String>,
    // Older widgets toggle the explicit mark using done. New widgets can
    // count done || auto as satisfied without clearing a covered blank day.
    done: bool,
    skipped: bool,
    auto: bool,
}

impl DailyHabit {
    pub fn unfinished(&self) -> bool {
        !self.done && !self.auto && !self.skipped
    }
}

// Keep the float comparison for ordinary goals, including imported f32 values.
// For larger goals compare the decimal shown to the user in whole thousandths.
fn target_threshold(target: f64) -> Option<i64> {
    if target <= MAX_TARGET {
        let mut min = (target * 1000.0).ceil() as i64;
        if min > 0 && (min - 1) as f64 / 1000.0 >= target {
            min -= 1;
        } else if (min as f64) / 1000.0 < target {
            min += 1;
        }
        return Some(min);
    }
    let decimal = target.to_string();
    let (whole, fraction) = decimal.split_once('.').unwrap_or((&decimal, ""));
    let fraction = format!("{fraction:0<3}");
    whole
        .parse::<i64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(fraction.parse().ok()?)
}

/// A reminder is unnecessary once enough distinct days met the goal in the
/// rolling period. Partial amounts never add up to a successful day here.
pub fn for_day(conn: &Connection, date: &str) -> rusqlite::Result<Vec<DailyHabit>> {
    let mut previous = conn.prepare(
        "SELECT count(*) FROM habit_days WHERE habit_id = ?1
         AND day >= date(?2, '-' || (?3 - 1) || ' days') AND day < ?2
         AND CASE WHEN ?4 THEN value >= ?5 ELSE value = ?5 END",
    )?;
    conn.prepare(
        "SELECT h.id, h.name, h.color, h.measured, h.target, s.start, d.value, h.times, h.period
         FROM habits h
         LEFT JOIN habit_days d ON d.habit_id = h.id AND d.day = ?1
         LEFT JOIN habit_slots s ON s.habit_id = h.id AND s.day = ?1
         WHERE NOT h.archived ORDER BY h.id",
    )?
    .query_map([date], |r| {
        let id: i64 = r.get(0)?;
        let measured = r.get(3)?;
        let value: Option<i64> = r.get(6)?;
        let times: u32 = r.get(7)?;
        let period: u32 = r.get(8)?;
        let threshold = if measured {
            target_threshold(r.get(4)?)
        } else {
            Some(DONE)
        };
        let success = threshold
            .is_some_and(|min| value.is_some_and(|v| if measured { v >= min } else { v == min }));
        let skipped = value == Some(SKIP);
        let auto = if !success
            && !skipped
            && times < period
            && (measured || value.is_none())
            && let Some(min) = threshold
        {
            previous.query_row((id, date, period, measured, min), |row| {
                row.get::<_, u32>(0)
            })? >= times
        } else {
            false
        };
        Ok(DailyHabit {
            id: r.get(0)?,
            name: r.get(1)?,
            color: r.get(2)?,
            measured,
            start: r.get(5)?,
            done: success,
            skipped,
            auto,
        })
    })?
    .collect()
}

pub fn unfinished_names(conn: &Connection, date: &str) -> rusqlite::Result<Vec<String>> {
    Ok(for_day(conn, date)?
        .into_iter()
        .filter(DailyHabit::unfinished)
        .map(|h| h.name)
        .collect())
}

pub fn list_all(conn: &Connection) -> rusqlite::Result<Vec<Habit>> {
    let mut query = conn.prepare(
        "SELECT id, name, question, color, measured, unit, target, times, period, archived,
             minutes, plan, request_id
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
                request_id: r.get(12)?,
                history_revision: String::new(),
                days: BTreeMap::new(),
                exact: BTreeMap::new(),
                slots: BTreeMap::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut slots =
        conn.prepare("SELECT day, start, minutes FROM habit_slots WHERE habit_id = ?1")?;
    for habit in &mut habits {
        (habit.days, habit.slots) = history(habit.id, &mut days, &mut slots)?;
        habit.history_revision = history_revision(&habit.days, &habit.slots);
        habit.exact = habit
            .days
            .iter()
            .filter(|&(_, value)| *value > MAX_MARK)
            .map(|(day, value)| (day.clone(), value.to_string()))
            .collect();
    }
    Ok(habits)
}

type History = (BTreeMap<String, i64>, BTreeMap<String, Slot>);

fn history(
    id: i64,
    days: &mut rusqlite::Statement<'_>,
    slots: &mut rusqlite::Statement<'_>,
) -> rusqlite::Result<History> {
    let days = days
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let slots = slots
        .query_map([id], |r| {
            Ok((
                r.get(0)?,
                Slot {
                    start: r.get(1)?,
                    minutes: r.get(2)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((days, slots))
}

// Derive the revision from the current content, including exact values and
// times. This keeps backup exports independent of when history was restored.
fn history_revision(days: &BTreeMap<String, i64>, slots: &BTreeMap<String, Slot>) -> String {
    let mut digest = Sha256::new();
    serde_json::to_writer(&mut digest, &(days, slots)).expect("serializable habit history");
    format!("{:x}", digest.finalize())
}

pub fn insert(conn: &Connection, h: &Habit) -> Result<i64> {
    h.check()?;
    conn.execute(
        "INSERT INTO habits (name, question, color, measured, unit, target, times, period, archived,
             minutes, plan, request_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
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
            &h.request_id,
        ),
    )?;
    Ok(conn.last_insert_rowid())
}

/// Check a proposed mark without writing it, including when previewing a batch.
pub fn check_mark(conn: &Connection, id: i64, on: &str, value: Option<i64>) -> Result<()> {
    if day(on).is_none() {
        return Err(Error::Bad("bad date".into()));
    }
    let measured: bool = conn
        .query_row("SELECT measured FROM habits WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(Error::NotFound)?;
    if let Some(v) = value
        && v != SKIP
        && (!(0..=MAX_MARK).contains(&v) || (!measured && v != DONE))
    {
        return Err(Error::Bad("invalid habit mark".into()));
    }
    Ok(())
}

/// Only an explicit null clears a day. Zero is a recorded measurement.
pub fn mark(conn: &Connection, id: i64, on: &str, value: Option<i64>) -> Result<()> {
    check_mark(conn, id, on, value)?;
    store_mark(conn, id, on, value)
}

fn store_mark(conn: &Connection, id: i64, on: &str, value: Option<i64>) -> Result<()> {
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
    let conn = db.lock();
    habit.check_target(&conn, None)?;
    if let Some(key) = &habit.request_id {
        if key.is_empty() || key.len() > 64 {
            return Err(Error::Bad("invalid creation request".into()));
        }
        if let Some(id) = conn
            .query_row("SELECT id FROM habits WHERE request_id = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?
        {
            if !habit.matches(&conn, id)? {
                return Err(Error::Bad(
                    "This creation request already saved different habit details.".into(),
                ));
            }
            return Ok(created(id));
        }
    }
    Ok(created(insert(&conn, &habit)?))
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Patch {
    Archive {
        archived: bool,
    },
    Edit {
        habit: Habit,
        expected: Box<Habit>,
        #[serde(default)]
        require_empty_history: bool,
    },
    // Older clients send the full habit without a snapshot.
    Legacy(Habit),
}

async fn change(
    State(db): State<Db>,
    Url(id): Url<i64>,
    Json(patch): Json<Patch>,
) -> Result<StatusCode> {
    let conn = db.lock();
    let h = match patch {
        Patch::Archive { archived } => {
            return changed(conn.execute(
                "UPDATE habits SET archived = ?1 WHERE id = ?2",
                (archived, id),
            )?);
        }
        Patch::Edit {
            habit,
            expected,
            require_empty_history,
        } => {
            if !expected.matches(&conn, id)? {
                return Err(Error::Bad(
                    "This habit changed. Cancel and reopen it to see the latest details.".into(),
                ));
            }
            if require_empty_history
                && conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM habit_days WHERE habit_id = ?1)",
                    [id],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(Error::Bad(
                    "A mark was added. Save again to review how this edit affects history.".into(),
                ));
            }
            habit
        }
        Patch::Legacy(habit) => habit,
    };
    h.check()?;
    h.check_target(&conn, Some(id))?;
    changed(conn.execute(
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

// Older clients send an empty DELETE. The web editor sends the confirmed
// metadata and history revision so a stale confirmation cannot remove changes.
async fn remove(
    State(db): State<Db>,
    Url(id): Url<i64>,
    expected: Option<Json<Option<Habit>>>,
) -> Result<StatusCode> {
    let conn = db.lock();
    if let Some(Json(Some(expected))) = expected {
        let (days, slots) = history(
            id,
            &mut conn.prepare("SELECT day, value FROM habit_days WHERE habit_id = ?1")?,
            &mut conn.prepare("SELECT day, start, minutes FROM habit_slots WHERE habit_id = ?1")?,
        )?;
        if !expected.matches(&conn, id)?
            || history_revision(&days, &slots) != expected.history_revision
        {
            return Err(Error::Bad(
                "This habit or its history changed. Review it before confirming deletion again."
                    .into(),
            ));
        }
    }
    changed(conn.execute("DELETE FROM habits WHERE id = ?1", [id])?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    // A missing field would otherwise deserialize as None, deleting the mark.
    #[serde(deserialize_with = "Option::deserialize")]
    value: Option<i64>,
    expected: Option<ExpectedMark>,
}

/// Older clients send only the new value. The editor can also protect the
/// entry and goal it opened, even if another client wrote without a refresh.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedMark {
    #[serde(deserialize_with = "Option::deserialize")]
    value: Option<String>,
    measured: bool,
    unit: String,
    target: f64,
    times: u32,
    period: u32,
}

async fn tick(
    State(db): State<Db>,
    Url((id, on)): Url<(i64, String)>,
    Json(m): Json<Mark>,
) -> Result<StatusCode> {
    let conn = db.lock();
    if let Some(old) = m.expected {
        let unchanged: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM habits h
             LEFT JOIN habit_days d ON d.habit_id = h.id AND d.day = ?2
             WHERE h.id = ?1 AND CAST(d.value AS TEXT) IS ?3 AND h.measured = ?4
             AND h.unit = ?5 AND h.target = ?6 AND h.times = ?7 AND h.period = ?8)",
            (
                id,
                &on,
                old.value,
                old.measured,
                old.unit,
                old.target,
                old.times,
                old.period,
            ),
            |r| r.get(0),
        )?;
        if !unchanged {
            return Err(Error::Bad(
                "The entry or goal changed. Refresh habits and reopen the day.".into(),
            ));
        }
    }
    mark(&conn, id, &on, m.value)?;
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
            // These are already validated historical values. Keep their full
            // precision even if a new entry of this size cannot be typed.
            store_mark(&tx, id, &date.date_naive().to_string(), Some(value))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(habit: &Habit) -> Value {
        let mut body = serde_json::to_value(habit).unwrap();
        let fields = body.as_object_mut().unwrap();
        for key in ["id", "days", "slots", "exact"] {
            fields.remove(key);
        }
        body
    }

    #[tokio::test]
    async fn imported_targets_round_trip_in_mark_and_edit_requests() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loop.db");
        Connection::open(&path).unwrap().execute_batch(
            "CREATE TABLE Habits AS SELECT 1 Id, 'Walk' name, '' question, 1 color, 1 type,
                'km' unit, 3.9000000953674316 target_value, 1 freq_num, 7 freq_den, 0 archived, 1 position;
             CREATE TABLE Repetitions AS SELECT 1 habit, 0 timestamp, 4000 value;",
        ).unwrap();
        import_loop(&mut db.lock(), &path).unwrap();
        let original = list_all(&db.lock()).unwrap().remove(0);
        let expected = metadata(&original);
        let mark = format!(
            r#"{{"value":4000,"expected":{{"value":null,"measured":true,"target":{},"unit":"km","times":1,"period":7}}}}"#,
            original.target
        );
        tick(
            State(db.clone()),
            Url((1, "2026-03-01".into())),
            Json(serde_json::from_str(&mark).unwrap()),
        )
        .await
        .unwrap();
        let mut edited = original;
        edited.name = "Morning walk".into();
        let body = format!(r#"{{"habit":{},"expected":{expected}}}"#, metadata(&edited));
        change(
            State(db.clone()),
            Url(1),
            Json(serde_json::from_str(&body).unwrap()),
        )
        .await
        .unwrap();
        let saved = list_all(&db.lock()).unwrap().remove(0);
        assert_eq!(saved.name, "Morning walk");
        assert_eq!(saved.target, edited.target);
    }

    #[tokio::test]
    async fn new_history_requires_confirmation_and_stale_deletion_is_rejected() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        db.lock()
            .execute("INSERT INTO habits (name) VALUES ('Walk')", [])
            .unwrap();
        let snapshot = || list_all(&db.lock()).unwrap().remove(0);
        let original = snapshot();
        let on = "2026-03-01";
        mark(&db.lock(), 1, on, Some(DONE)).unwrap();
        let edit = |requires_empty| Patch::Edit {
            habit: Habit {
                name: "Walk".into(),
                measured: true,
                unit: "km".into(),
                target: 5.0,
                times: 1,
                period: 1,
                ..Habit::default()
            },
            expected: Box::new(serde_json::from_value(metadata(&original)).unwrap()),
            require_empty_history: requires_empty,
        };
        assert!(
            change(State(db.clone()), Url(1), Json(edit(true)))
                .await
                .is_err()
        );
        assert!(!snapshot().measured);
        let stale = |expected| remove(State(db.clone()), Url(1), Some(Json(Some(expected))));
        assert!(
            stale(serde_json::from_value(metadata(&original)).unwrap())
                .await
                .is_err()
        );
        change(State(db.clone()), Url(1), Json(edit(false)))
            .await
            .unwrap();
        let before_slot = snapshot();
        schedule(
            &db.lock(),
            1,
            on,
            &Slot {
                start: "09:15".into(),
                minutes: 30,
            },
        )
        .unwrap();
        assert!(stale(before_slot).await.is_err());
        let before_rename = snapshot();
        db.lock()
            .execute("UPDATE habits SET name = 'Walk before lunch'", [])
            .unwrap();
        assert!(stale(before_rename).await.is_err());
        let saved = snapshot();
        assert_eq!(saved.days[on], DONE);
        assert_eq!(saved.slots[on].minutes, 30);
        stale(saved).await.unwrap();
        assert!(list_all(&db.lock()).unwrap().is_empty());
    }

    #[test]
    fn large_legacy_goals_compare_exact_thousandths() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let conn = db.lock();
        conn.execute("INSERT INTO habits (name, measured, target, period) VALUES ('Count', 1, 10000000000000.0, 7)", []).unwrap();
        let date = "2026-03-01";
        for delta in [-1, 0, 1] {
            store_mark(&conn, 1, date, Some(10_000_000_000_000_000 + delta)).unwrap();
            assert_eq!(for_day(&conn, date).unwrap()[0].done, delta >= 0);
            assert_eq!(for_day(&conn, "2026-03-02").unwrap()[0].auto, delta >= 0);
        }
    }

    #[tokio::test]
    async fn a_retried_creation_is_one_habit_but_identical_names_are_allowed() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        for key in [Some("first"), Some("first"), Some("second"), None, None] {
            let habit = Habit {
                name: "Practice".into(),
                request_id: key.map(str::to_string),
                ..Habit::default()
            };
            add(State(db.clone()), Json(habit)).await.unwrap();
        }
        let changed = Habit {
            name: "Practice".into(),
            request_id: Some("first".into()),
            measured: true,
            target: 10.0,
            ..Habit::default()
        };
        assert!(add(State(db.clone()), Json(changed)).await.is_err());
        assert_eq!(list_all(&db.lock()).unwrap().len(), 4);
        assert!(!list_all(&db.lock()).unwrap()[0].measured);
    }

    #[tokio::test]
    async fn stale_renames_and_archiving_cannot_overwrite_another_clients_goal() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let patch = |body| {
            change(
                State(db.clone()),
                Url(1),
                Json(serde_json::from_value(body).unwrap()),
            )
        };
        let old = json!({"name":"Distance", "unit":"km", "target":5, "measured":true,
                         "color":8, "times":1, "period":7});
        let mut current = old.clone();
        current["target"] = json!(5000);
        current["unit"] = json!("m");
        let mut renamed = old.clone();
        renamed["name"] = json!("Walk");
        insert(&db.lock(), &serde_json::from_value(old.clone()).unwrap()).unwrap();
        patch(current.clone()).await.unwrap(); // Legacy full edit.
        let date = "2026-03-01";
        mark(&db.lock(), 1, date, Some(2_000_000)).unwrap();
        assert!(
            patch(json!({"habit":renamed, "expected":old}))
                .await
                .is_err()
        );
        patch(json!({"archived":true})).await.unwrap();
        let saved = list_all(&db.lock()).unwrap().remove(0);
        assert!(saved.archived);
        assert_eq!(saved.name, "Distance");
        assert_eq!(saved.target, 5000.0);
        assert_eq!(saved.unit, "m");
        assert_eq!(saved.days[date], 2_000_000);
        patch(json!({"archived":false})).await.unwrap();
        let mut edited = current.clone();
        edited["name"] = json!("Walk");
        patch(json!({"habit":edited, "expected":current}))
            .await
            .unwrap();
        assert_eq!(list_all(&db.lock()).unwrap()[0].name, "Walk");
        assert!(
            patch(json!({"habit":current, "expected":current}))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_stale_editor_cannot_replace_a_new_amount_or_reinterpret_a_goal() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        db.lock()
            .execute_batch(
                "INSERT INTO habits (name, measured, unit, target) VALUES ('Walk', 1, 'km', 5)",
            )
            .unwrap();
        let date = "2026-03-01";
        let save = |value, old: Option<&str>| {
            let body = json!({"value":value, "expected":{
                "value":old, "measured":true, "unit":"km", "target":5, "times":1, "period":1
            }});
            tick(
                State(db.clone()),
                Url((1, date.into())),
                Json(serde_json::from_value(body).unwrap()),
            )
        };
        save(Some(2375), None).await.unwrap();
        mark(&db.lock(), 1, date, Some(7500)).unwrap();
        assert!(save(Some(2375), Some("2375")).await.is_err());
        db.lock()
            .execute("UPDATE habits SET unit = 'm'", [])
            .unwrap();
        assert!(save(None, Some("7500")).await.is_err());
        assert_eq!(list_all(&db.lock()).unwrap()[0].days[date], 7500);
    }

    #[tokio::test]
    async fn new_measurements_fit_the_editor_and_larger_imports_stay_exact() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let goal = |target| Habit {
            name: "Distance".into(),
            measured: true,
            times: 1,
            period: 1,
            target,
            ..Habit::default()
        };
        let large = 10_000_000_000_000.0;
        assert!(add(State(db.clone()), Json(goal(large))).await.is_err());
        add(State(db.clone()), Json(goal(MAX_TARGET)))
            .await
            .unwrap();
        assert!(
            change(State(db.clone()), Url(1), Json(Patch::Legacy(goal(large))))
                .await
                .is_err()
        );
        let date = "2026-03-01";
        assert!(
            add(State(db.clone()), Json(goal(9_007_199_254_740.979)))
                .await
                .is_err()
        );
        let limit = MAX_TARGET as i64 * 1000;
        mark(&db.lock(), 1, date, Some(limit - 1)).unwrap();
        assert!(for_day(&db.lock(), date).unwrap()[0].unfinished());
        mark(&db.lock(), 1, date, Some(limit)).unwrap();
        assert!(for_day(&db.lock(), date).unwrap()[0].done);
        mark(&db.lock(), 1, date, Some(MAX_MARK)).unwrap();
        assert!(for_day(&db.lock(), date).unwrap()[0].done);
        assert!(mark(&db.lock(), 1, date, Some(MAX_MARK + 1)).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        Connection::open(&path).unwrap().execute_batch(
            "CREATE TABLE Habits AS SELECT 1 Id, 'Walk' name, '' question, 1 color, 1 type,
                'm' unit, 10000000000000.0 target_value, 1 freq_num, 1 freq_den, 0 archived, 1 position;
             CREATE TABLE Repetitions AS SELECT 1 habit, 0 timestamp, 9007199254740993 value;",
        ).unwrap();
        import_loop(&mut db.lock(), &path).unwrap();
        change(State(db.clone()), Url(2), Json(Patch::Legacy(goal(large))))
            .await
            .unwrap();
        let saved = list_all(&db.lock()).unwrap();
        assert_eq!(saved[0].days[date], MAX_MARK);
        assert_eq!(saved[1].days["1970-01-01"], MAX_MARK + 2);
        assert_eq!(saved[1].exact["1970-01-01"], "9007199254740993");
    }

    #[test]
    fn measured_frequency_counts_successful_days_even_with_a_partial_entry_today() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let conn = db.lock();
        conn.execute_batch(
            "INSERT INTO habits (name, measured, target, period) VALUES ('Walk', 1, 5, 7);
             INSERT INTO habit_days VALUES (1, '2026-03-01', 5000), (1, '2026-03-02', 2000);",
        )
        .unwrap();
        let today = || for_day(&conn, "2026-03-02").unwrap().remove(0);
        assert!(today().auto && !today().done && !today().unfinished());
        assert!(unfinished_names(&conn, "2026-03-02").unwrap().is_empty());
        assert!(for_day(&conn, "2026-03-07").unwrap()[0].auto);
        assert!(for_day(&conn, "2026-03-08").unwrap()[0].unfinished());
        mark(&conn, 1, "2026-03-02", Some(SKIP)).unwrap();
        assert!(today().skipped && !today().auto && !today().done);
        conn.execute("UPDATE habits SET times = 2", []).unwrap();
        mark(&conn, 1, "2026-03-02", Some(2000)).unwrap();
        assert!(today().unfinished());
        mark(&conn, 1, "2026-02-28", Some(5000)).unwrap();
        assert!(today().auto);
    }

    #[test]
    fn measurements_require_an_explicit_value_and_only_null_clears() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let conn = db.lock();
        conn.execute_batch(
            "INSERT INTO habits (name, measured, target) VALUES ('Distance', 1, 2.375), ('Read', 0, 0)",
        )
        .unwrap();
        let date = "2026-03-01";
        let put = |body| {
            let m: Mark = serde_json::from_str(body).map_err(|_| Error::Bad("mark".into()))?;
            mark(&conn, 1, date, m.value)
        };
        let value = || list_all(&conn).unwrap()[0].days.get(date).copied();
        put(r#"{"value":2375}"#).unwrap();
        check_mark(&conn, 1, date, None).unwrap();
        check_mark(&conn, 1, date, Some(0)).unwrap();
        assert!(check_mark(&conn, 2, date, Some(0)).is_err());
        assert_eq!(value(), Some(2375));
        for bad in [
            "{}",
            r#"{"value":"9 km"}"#,
            r#"{"value":1.5}"#,
            r#"{"value":-2}"#,
        ] {
            assert!(put(bad).is_err());
            assert_eq!(value(), Some(2375));
        }
        assert!(for_day(&conn, date).unwrap()[0].done);
        put(r#"{"value":0}"#).unwrap();
        assert_eq!(value(), Some(0));
        assert!(for_day(&conn, date).unwrap()[0].unfinished());
        put(r#"{"value":-1}"#).unwrap();
        assert!(for_day(&conn, date).unwrap()[0].skipped);
        put(r#"{"value":null}"#).unwrap();
        assert_eq!(value(), None);
        assert!(mark(&conn, 2, date, Some(0)).is_err());
        assert!(mark(&conn, 2, date, Some(2375)).is_err());
    }

    #[test]
    fn briefing_includes_partial_measurements_and_omits_satisfied_weeks() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let conn = db.lock();
        conn.execute_batch(
            "INSERT INTO habits (name, period, measured, target) VALUES
                ('Stretch', 7, 0, 0), ('Pages', 1, 1, 10);
             INSERT INTO habit_days VALUES (1, '2026-03-01', 1), (2, '2026-03-02', 6000);",
        )
        .unwrap();
        assert_eq!(unfinished_names(&conn, "2026-03-02").unwrap(), ["Pages"]);
    }

    #[tokio::test]
    async fn an_edit_cannot_introduce_a_zero_target() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        for measured in [false, true] {
            let mut goal = Habit {
                name: "Distance".into(),
                measured,
                target: if measured { 10.0 } else { 0.0 },
                times: 1,
                period: 7,
                ..Habit::default()
            };
            let id = insert(&db.lock(), &goal).unwrap();
            goal.measured = true;
            goal.target = 0.0;
            assert!(matches!(
                change(State(db.clone()), Url(id), Json(Patch::Legacy(goal))).await,
                Err(Error::Bad(_))
            ));
        }
        let saved = list_all(&db.lock()).unwrap();
        assert!(!saved[0].measured);
        assert_eq!(saved[1].target, 10.0);
    }

    #[tokio::test]
    async fn archive_and_restore_keep_older_goals_marks_and_times() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let goal = || Habit {
            name: "Distance".into(),
            measured: true,
            times: 1,
            period: 7,
            minutes: 30,
            plan: true,
            ..Habit::default()
        };
        // A new measured goal needs a target. Older ones can still record zero.
        assert!(add(State(db.clone()), Json(goal())).await.is_err());
        let id = insert(&db.lock(), &goal()).unwrap();
        let date = "2026-03-04";
        mark(&db.lock(), id, date, Some(0)).unwrap();
        let slot = Slot {
            start: "14:00".into(),
            minutes: 45,
        };
        schedule(&db.lock(), id, date, &slot).unwrap();
        for archived in [true, false] {
            let habit = Habit { archived, ..goal() };
            change(State(db.clone()), Url(id), Json(Patch::Legacy(habit)))
                .await
                .unwrap();
            assert_eq!(for_day(&db.lock(), date).unwrap().is_empty(), archived);
        }
        let saved = list_all(&db.lock()).unwrap().remove(0);
        assert!(saved.plan && saved.minutes == 30);
        assert_eq!(saved.slots[date].minutes, 45);
        assert_eq!(saved.days[date], 0);
        assert!(for_day(&db.lock(), date).unwrap()[0].done);
    }

    #[test]
    fn only_distinct_successes_in_the_period_cover_a_blank_day() {
        let db = crate::store::open(Path::new(":memory:"), &[MODULE]).unwrap();
        let conn = db.lock();
        conn.execute_batch(
            "INSERT INTO habits (name, times, period) VALUES ('Draw', 3, 7);
             INSERT INTO habit_slots VALUES (1, '2026-03-04', '14:00', 30);",
        )
        .unwrap();
        let date = "2026-03-04";
        let today = || for_day(&conn, date).unwrap().remove(0);
        for d in ["2026-02-26", "2026-03-01", "2026-03-01", "2026-03-05"] {
            mark(&conn, 1, d, Some(DONE)).unwrap();
        }
        assert!(today().unfinished());
        mark(&conn, 1, "2026-03-02", Some(DONE)).unwrap();
        let covered = today();
        assert!(covered.auto && !covered.done && !covered.unfinished());
        assert_eq!(covered.start.as_deref(), Some("14:00"));
        // An older widget sends 1 when done is false, and null to undo.
        let widget = json!(covered);
        assert_eq!(widget["done"], false);
        assert_eq!(widget["auto"], true);
        mark(&conn, 1, date, Some(DONE)).unwrap();
        assert!(today().done && !today().auto);
        mark(&conn, 1, date, None).unwrap();
        assert!(!today().done && today().auto);
        mark(&conn, 1, date, Some(SKIP)).unwrap();
        let skipped = today();
        assert!(skipped.skipped && !skipped.done && !skipped.auto && !skipped.unfinished());
        mark(&conn, 1, date, None).unwrap();
        assert!(today().auto);
        mark(&conn, 1, "2026-03-05", None).unwrap();
        assert!(for_day(&conn, "2026-03-05").unwrap()[0].unfinished());
    }
}
