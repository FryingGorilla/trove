//! The todo list. A due day places an item in the plan; a start time and a
//! length place it in that day's calendar. One that repeats comes back, on its
//! next day, when it is finished.
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, patch};
use axum::{Json, Router};
use chrono::{Datelike, Days, Months, NaiveDate};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::calendar;
use crate::day;
use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

pub const MODULE: Module = Module {
    name: "todos",
    migrations: &[
        "CREATE TABLE todos (
            id INTEGER PRIMARY KEY,
            title TEXT NOT NULL,
            due TEXT NOT NULL DEFAULT '',
            done_at TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL DEFAULT (datetime('now')))",
        "ALTER TABLE todos ADD COLUMN start TEXT NOT NULL DEFAULT '';
         ALTER TABLE todos ADD COLUMN minutes INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE todos ADD COLUMN plan INTEGER NOT NULL DEFAULT 1",
        "ALTER TABLE todos ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE todos ADD COLUMN repeat TEXT NOT NULL DEFAULT '';
         ALTER TABLE todos ADD COLUMN list TEXT NOT NULL DEFAULT '';
         ALTER TABLE todos ADD COLUMN notes TEXT NOT NULL DEFAULT '';
         ALTER TABLE todos ADD COLUMN steps TEXT NOT NULL DEFAULT '[]'",
        // The copy made when a repeating one was finished, so unticking can
        // take it back.
        "ALTER TABLE todos ADD COLUMN next_id INTEGER NOT NULL DEFAULT 0",
        // Which repeating task an occurrence belongs to: the first one's id.
        // Then, of the doubles that unticking several used to leave, the
        // earliest stays and repeats.
        "ALTER TABLE todos ADD COLUMN series INTEGER NOT NULL DEFAULT 0;
         WITH RECURSIVE chain(root, id) AS (
             SELECT id, id FROM todos WHERE next_id != 0
                 AND id NOT IN (SELECT next_id FROM todos)
             UNION ALL
             SELECT chain.root, t.next_id FROM chain JOIN todos t ON t.id = chain.id
                 WHERE t.next_id != 0)
         UPDATE todos SET series = (SELECT root FROM chain WHERE chain.id = todos.id)
             WHERE id IN (SELECT id FROM chain);
         UPDATE todos SET next_id = 0, repeat = (
                 SELECT max(o.repeat) FROM todos o
                 WHERE o.series = todos.series AND o.done_at = '')
             WHERE id IN (SELECT min(id) FROM todos WHERE series != 0 AND done_at = ''
                 GROUP BY series HAVING count(*) > 1);
         DELETE FROM todos WHERE series != 0 AND done_at = '' AND EXISTS (
             SELECT 1 FROM todos k WHERE k.series = todos.series AND k.done_at = ''
                 AND k.id < todos.id AND k.title = todos.title)",
    ],
    tables: &["todos"],
    routes,
};

pub const REPEATS: [&str; 6] = ["", "daily", "weekdays", "weekly", "monthly", "yearly"];

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub text: String,
    pub done: bool,
}

#[derive(Serialize)]
pub struct Todo {
    pub id: i64,
    pub title: String,
    pub due: String,
    pub start: String,
    pub minutes: u32,
    pub done: bool,
    /// Whether the planner may give it a time.
    pub plan: bool,
    /// 0 none, 1 low, 2 medium, 3 high.
    pub priority: u8,
    pub repeat: String,
    pub list: String,
    pub notes: String,
    pub steps: Vec<Step>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct New {
    pub title: String,
    pub due: String,
    pub start: String,
    pub minutes: u32,
    pub plan: Option<bool>,
    pub priority: u8,
    pub repeat: String,
    pub list: String,
    pub notes: String,
    pub steps: Vec<Step>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Change {
    pub title: Option<String>,
    pub due: Option<String>,
    pub start: Option<String>,
    pub minutes: Option<u32>,
    pub done: Option<bool>,
    pub plan: Option<bool>,
    pub priority: Option<u8>,
    pub repeat: Option<String>,
    pub list: Option<String>,
    pub notes: Option<String>,
    pub steps: Option<Vec<Step>>,
}

/// A time of day written HH:MM, or nothing.
pub fn time(text: &str) -> bool {
    text.is_empty()
        || chrono::NaiveTime::parse_from_str(text, "%H:%M")
            .is_ok_and(|t| t.format("%H:%M").to_string() == text)
}

fn date(text: &str) -> bool {
    text.is_empty() || day(text).is_some()
}

fn repeats(text: &str) -> bool {
    REPEATS.contains(&text)
}

fn json(steps: &[Step]) -> Result<String> {
    serde_json::to_string(steps).map_err(|e| Error::Internal(e.to_string()))
}

pub fn insert(db: &Db, new: &New) -> Result<i64> {
    let title = new.title.trim();
    if title.is_empty()
        || !date(&new.due)
        || !time(&new.start)
        || new.minutes > 24 * 60
        || new.priority > 3
        || !repeats(&new.repeat)
    {
        return Err(Error::Bad(
            "need a title, due as YYYY-MM-DD and start as HH:MM, or empty; priority 0 to 3".into(),
        ));
    }
    let conn = db.lock();
    conn.execute(
        "INSERT INTO todos (title, due, start, minutes, plan, priority, repeat, list, notes, steps)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        rusqlite::params![
            title,
            new.due,
            new.start,
            new.minutes,
            new.plan.unwrap_or(true),
            new.priority,
            new.repeat,
            new.list.trim(),
            new.notes,
            json(&new.steps)?,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// The day a repeating task comes back: the next one after `due` that is not
/// already past.
fn next(repeat: &str, due: NaiveDate, today: NaiveDate) -> Option<NaiveDate> {
    let mut times = 0;
    let mut at = due;
    loop {
        times += 1;
        // Months are counted from the first day, so the 31st does not drift.
        at = match repeat {
            "daily" => at.succ_opt(),
            "weekdays" => at.succ_opt(),
            "weekly" => at.checked_add_days(Days::new(7)),
            "monthly" => due.checked_add_months(Months::new(times)),
            "yearly" => due.checked_add_months(Months::new(times.checked_mul(12)?)),
            _ => None,
        }?;
        let weekend = repeat == "weekdays" && at.weekday().number_from_monday() > 5;
        if at >= today && !weekend {
            return Some(at);
        }
    }
}

/// Puts the next one of a repeating task on the list, before it is finished.
fn come_back(conn: &Connection, id: i64) -> Result<()> {
    // `last`: the latest day any of them has had, so none is given twice.
    let found: Option<(String, String, String, i64, String)> = conn
        .query_row(
            "SELECT repeat, due, steps, CASE series WHEN 0 THEN id ELSE series END,
                 coalesce((SELECT max(due) FROM todos o
                     WHERE o.series = t.series AND t.series != 0), '')
             FROM todos t WHERE id = ?1 AND done_at = '' AND repeat != ''",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((repeat, due, steps, series, last)) = found else {
        return Ok(());
    };
    let today = calendar::now(conn).date();
    let from = day(&due).max(day(&last)).unwrap_or(today);
    let Some(day) = next(&repeat, from, today) else {
        return Ok(());
    };
    let mut steps: Vec<Step> = serde_json::from_str(&steps).unwrap_or_default();
    steps.iter_mut().for_each(|s| s.done = false);
    conn.execute(
        "INSERT INTO todos
             (title, due, start, minutes, plan, priority, repeat, list, notes, steps, series)
         SELECT title, ?2, start, minutes, plan, priority, repeat, list, notes, ?3, ?4
         FROM todos WHERE id = ?1",
        (id, day.to_string(), json(&steps)?, series),
    )?;
    // The finished one stays as a record, and does not repeat a second time.
    conn.execute(
        "UPDATE todos SET repeat = '', next_id = ?2, series = ?3 WHERE id = ?1",
        (id, conn.last_insert_rowid(), series),
    )?;
    Ok(())
}

/// Unticking one occurrence of a repeating task leaves one open, never more.
/// If a later one is waiting, the task goes back to this one. If an earlier one
/// is, that stands for this one too, and this record goes. One that was renamed
/// is its own task and is left alone.
fn take_back(conn: &Connection, id: i64) -> Result<()> {
    let found: Option<(i64, String, bool)> = conn
        .query_row(
            "SELECT n.id, n.repeat, (n.due, n.id) > (t.due, t.id)
             FROM todos t JOIN todos n ON n.series = t.series AND n.id != t.id
             WHERE t.id = ?1 AND t.series != 0 AND t.done_at != '' AND n.done_at = ''
                 AND n.repeat != '' AND n.title = t.title",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match found {
        Some((waiting, repeat, true)) => {
            conn.execute("DELETE FROM todos WHERE id = ?1", [waiting])?;
            conn.execute(
                "UPDATE todos SET repeat = ?2, next_id = 0 WHERE id = ?1",
                (id, repeat),
            )?;
        }
        Some(_) => {
            conn.execute("DELETE FROM todos WHERE id = ?1", [id])?;
        }
        None => {}
    }
    Ok(())
}

pub fn update(db: &Db, id: i64, c: Change) -> Result<StatusCode> {
    let bad = c.title.as_ref().is_some_and(|t| t.trim().is_empty())
        || c.due.as_ref().is_some_and(|d| !date(d))
        || c.start.as_ref().is_some_and(|s| !time(s))
        || c.minutes.is_some_and(|m| m > 24 * 60)
        || c.priority.is_some_and(|p| p > 3)
        || c.repeat.as_ref().is_some_and(|r| !repeats(r));
    if bad {
        return Err(Error::Bad("empty title, or a bad value".into()));
    }
    let steps = c.steps.as_deref().map(json).transpose()?;
    let conn = db.lock();
    let done = c.done;
    let code = changed(conn.execute(
        "UPDATE todos SET
             title = coalesce(?1, title),
             due = coalesce(?2, due),
             start = coalesce(?3, start),
             minutes = coalesce(?4, minutes),
             plan = coalesce(?5, plan),
             priority = coalesce(?6, priority),
             repeat = coalesce(?7, repeat),
             list = coalesce(?8, list),
             notes = coalesce(?9, notes),
             steps = coalesce(?10, steps)
         WHERE id = ?11",
        rusqlite::params![
            c.title, c.due, c.start, c.minutes, c.plan, c.priority, c.repeat, c.list, c.notes,
            steps, id
        ],
    )?)?;
    if let Some(done) = done {
        if done {
            come_back(&conn, id)?;
        } else {
            take_back(&conn, id)?;
        }
        conn.execute(
            "UPDATE todos SET done_at = CASE ?1 WHEN 1 THEN datetime('now') ELSE '' END
             WHERE id = ?2",
            (done, id),
        )?;
    }
    Ok(code)
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/todos", get(list).post(add))
        .route("/api/todos/{id}", patch(change).delete(remove))
}

/// Everything open and everything finished: the calendar shows past days too.
async fn list(State(db): State<Db>) -> Result<Json<Vec<Todo>>> {
    let conn = db.lock();
    let mut query = conn.prepare(
        "SELECT id, title, due, start, minutes, done_at != '',
                done_at != '' AND done_at <= datetime('now', '-1 day') AS old, plan,
                priority, repeat, list, notes, steps
         FROM todos
         WHERE NOT old OR done_at > datetime('now', '-90 days')
         ORDER BY done_at != '', due = '', due, priority DESC, start = '', start, id",
    )?;
    let todos = query
        .query_map([], |r| {
            Ok(Todo {
                id: r.get(0)?,
                title: r.get(1)?,
                due: r.get(2)?,
                start: r.get(3)?,
                minutes: r.get(4)?,
                done: r.get(5)?,
                plan: r.get(7)?,
                priority: r.get(8)?,
                repeat: r.get(9)?,
                list: r.get(10)?,
                notes: r.get(11)?,
                steps: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Json(todos))
}

async fn add(State(db): State<Db>, Json(new): Json<New>) -> Result<impl IntoResponse> {
    Ok(created(insert(&db, &new)?))
}

async fn change(
    State(db): State<Db>,
    Path(id): Path<i64>,
    Json(change): Json<Change>,
) -> Result<StatusCode> {
    update(&db, id, change)
}

async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(db.lock().execute("DELETE FROM todos WHERE id = ?1", [id])?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unticking_a_repeating_task_leaves_no_double() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let new = New {
            title: "Water the plants".into(),
            due: "2027-01-04".into(),
            repeat: "weekly".into(),
            ..Default::default()
        };
        let id = insert(&db, &new).unwrap();
        let tick = |id, done| {
            let change = Change {
                done: Some(done),
                ..Default::default()
            };
            assert!(update(&db, id, change).is_ok());
        };
        let all = || -> Vec<(i64, String, bool)> {
            let conn = db.lock();
            let mut query = conn
                .prepare("SELECT id, repeat, done_at != '' FROM todos ORDER BY id")
                .unwrap();
            let rows = query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        for _ in 0..3 {
            tick(id, true);
            assert_eq!(all().len(), 2);
            tick(id, false);
            assert_eq!(all(), [(id, "weekly".to_string(), false)]);
        }
    }

    #[test]
    fn unticking_several_occurrences_leaves_one_open() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let open = || -> Vec<(i64, String, String)> {
            let conn = db.lock();
            let mut query = conn
                .prepare("SELECT id, due, repeat FROM todos WHERE done_at = '' ORDER BY id")
                .unwrap();
            let rows = query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        let tick = |id, done| {
            let change = Change {
                done: Some(done),
                ..Default::default()
            };
            // A record that unticking removed is not there to change again.
            let _ = update(&db, id, change);
        };
        // Newest first, oldest first, and mixed.
        for order in [[2, 1, 0], [0, 1, 2], [1, 0, 2]] {
            db.lock().execute("DELETE FROM todos", []).unwrap();
            let new = New {
                title: "Stretch".into(),
                due: "2030-01-01".into(),
                repeat: "daily".into(),
                ..Default::default()
            };
            let mut done = vec![insert(&db, &new).unwrap()];
            for _ in 0..3 {
                tick(*done.last().unwrap(), true);
                done.push(open()[0].0);
            }
            for i in order {
                tick(done[i], false);
                assert_eq!(open().len(), 1, "{order:?}");
            }
            // Whatever the order, it is the earliest unticked one that waits.
            assert_eq!(
                open(),
                [(done[0], "2030-01-01".to_string(), "daily".to_string())],
                "{order:?}"
            );
        }
        // Finishing it again goes past the days that are already on record.
        db.lock().execute("DELETE FROM todos", []).unwrap();
        let first = insert(
            &db,
            &New {
                title: "Stretch".into(),
                due: "2030-01-01".into(),
                repeat: "daily".into(),
                ..Default::default()
            },
        )
        .unwrap();
        tick(first, true);
        tick(open()[0].0, true);
        tick(first, false);
        tick(first, true);
        assert_eq!(open()[0].1, "2030-01-03");
    }

    #[test]
    fn repeating_tasks_find_their_next_day() {
        let on = |d: &str| day(d).unwrap();
        let after = |repeat, due, today| next(repeat, on(due), on(today)).unwrap().to_string();
        assert_eq!(after("daily", "2026-12-28", "2026-12-28"), "2026-12-29");
        // Friday's comes back on Monday, and a late one does not land in the past.
        assert_eq!(after("weekdays", "2027-01-01", "2027-01-01"), "2027-01-04");
        assert_eq!(after("weekly", "2026-12-01", "2026-12-28"), "2026-12-29");
        assert_eq!(after("monthly", "2027-01-31", "2027-03-01"), "2027-03-31");
    }
}
