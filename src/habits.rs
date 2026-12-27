//! Which days each habit was done.
use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::day;
use crate::error::{Error, Result, changed, created};
use crate::store::{Db, Module};

pub const MODULE: Module = Module {
    name: "habits",
    migrations: &[
        "CREATE TABLE habits (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        "CREATE TABLE habit_days (
            habit_id INTEGER NOT NULL REFERENCES habits (id) ON DELETE CASCADE,
            day TEXT NOT NULL,
            PRIMARY KEY (habit_id, day))",
    ],
    tables: &["habits", "habit_days"],
    routes,
};

#[derive(Serialize)]
struct Habit {
    id: i64,
    name: String,
    /// The last seven days, oldest first, ending today.
    week: [bool; 7],
    streak: u32,
}

/// The week and the streak. A streak survives a today that is not ticked yet.
fn summarise(done: &HashSet<NaiveDate>, today: NaiveDate) -> ([bool; 7], u32) {
    let on = |ago: u64| {
        today
            .checked_sub_days(Days::new(ago))
            .is_some_and(|d| done.contains(&d))
    };
    let week = std::array::from_fn(|i| on(6 - i as u64));
    let first = if on(0) { 0 } else { 1 };
    let streak = (first..).take_while(|&ago| on(ago)).count() as u32;
    (week, streak)
}

#[derive(Deserialize)]
struct Today {
    today: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tick {
    done: bool,
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/habits", get(list).post(add))
        .route("/api/habits/{id}", delete(remove))
        .route("/api/habits/{id}/days/{day}", put(tick))
}

/// The client says what "today" is: it knows the user's time zone.
async fn list(State(db): State<Db>, Query(q): Query<Today>) -> Result<Json<Vec<Habit>>> {
    let today = day(&q.today).ok_or_else(|| Error::Bad("need today=YYYY-MM-DD".into()))?;
    let conn = db.lock();
    let mut names = conn.prepare("SELECT id, name FROM habits ORDER BY id")?;
    let mut days = conn.prepare("SELECT day FROM habit_days WHERE habit_id = ?1")?;
    let mut habits = Vec::new();
    let mut rows = names.query([])?;
    while let Some(row) = rows.next()? {
        let (id, name): (i64, String) = (row.get(0)?, row.get(1)?);
        let done = days
            .query_map([id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .iter()
            .filter_map(|d| day(d))
            .collect();
        let (week, streak) = summarise(&done, today);
        habits.push(Habit {
            id,
            name,
            week,
            streak,
        });
    }
    Ok(Json(habits))
}

async fn add(State(db): State<Db>, Json(new): Json<New>) -> Result<impl IntoResponse> {
    let name = new.name.trim();
    if name.is_empty() {
        return Err(Error::Bad("need a name".into()));
    }
    let conn = db.lock();
    conn.execute("INSERT INTO habits (name) VALUES (?1)", [name])?;
    Ok(created(conn.last_insert_rowid()))
}

async fn remove(State(db): State<Db>, Path(id): Path<i64>) -> Result<StatusCode> {
    changed(
        db.lock()
            .execute("DELETE FROM habits WHERE id = ?1", [id])?,
    )
}

async fn tick(
    State(db): State<Db>,
    Path((id, on)): Path<(i64, String)>,
    Json(tick): Json<Tick>,
) -> Result<StatusCode> {
    if day(&on).is_none() {
        return Err(Error::Bad("bad date".into()));
    }
    let conn = db.lock();
    let exists: bool = conn.query_row("SELECT count(*) FROM habits WHERE id = ?1", [id], |r| {
        r.get(0)
    })?;
    if !exists {
        return Err(Error::NotFound);
    }
    let query = if tick.done {
        "INSERT OR IGNORE INTO habit_days (habit_id, day) VALUES (?1, ?2)"
    } else {
        "DELETE FROM habit_days WHERE habit_id = ?1 AND day = ?2"
    };
    conn.execute(query, (id, on))?;
    Ok(StatusCode::NO_CONTENT)
}
