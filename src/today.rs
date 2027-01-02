//! Everything a glance needs, in one answer: what the phone's widgets show, so
//! that a refresh is one request.
use std::time::Duration;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::calendar::now;
use crate::error::Result;
use crate::google::Google;
use crate::habits;
use crate::prefs::get_section;
use crate::store::Db;
use crate::weather::Weather;
use crate::{inbox, news, school};

async fn today(weather: Weather, google: Google, db: Db) -> Result<Json<Value>> {
    let moment = now(&db.lock());
    let date = moment.date();
    let day = date.to_string();
    // Neither the forecast nor Google may hold the rest up for long.
    let patience = Duration::from_secs(8);
    let forecast = tokio::time::timeout(patience, weather.now(&db))
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten();
    let outside = match google.connected() {
        true => tokio::time::timeout(patience, google.list(&db, &day, &day))
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default(),
        false => Vec::new(),
    };

    let conn = db.lock();
    // Timed things of the day; an empty start means all day.
    let mut agenda: Vec<Value> = Vec::new();
    let mut events = conn.prepare("SELECT id, title, start, end FROM events WHERE day = ?1")?;
    for event in events.query_map([&day], |r| {
        Ok(
            json!({ "kind": "event", "id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?,
            "start": r.get::<_, String>(2)?, "end": r.get::<_, String>(3)? }),
        )
    })? {
        agenda.push(event?);
    }
    agenda.extend(
        outside
            .iter()
            .filter(|e| e.day == day)
            .map(|e| json!({ "kind": "google", "title": e.title, "start": e.start, "end": e.end })),
    );
    agenda.extend(
        school::happenings(&conn, &day, &day)
            .into_iter()
            .map(|h| json!({ "kind": "lesson", "title": h.title, "start": h.start, "end": h.end })),
    );
    let lessons: school::Settings = get_section(&conn);
    if lessons.in_calendar {
        for (_, schedule) in school::school_days(&conn, date, date) {
            if school::exams::missing(&schedule) {
                agenda.push(
                    json!({"kind":"lesson","title":school::exams::MISSING,"start":"","end":""}),
                );
            }
            for c in schedule.lessons.into_iter().filter(|c| !c.cancelled) {
                let l = c.lesson;
                if l.exam {
                    agenda.retain(|e| {
                        e["exam"] == true
                            || !school::exams::same(
                                &l.name,
                                &l.start,
                                e["title"].as_str().unwrap_or_default(),
                                e["start"].as_str().unwrap_or_default(),
                            )
                    });
                }
                agenda.push(json!({ "kind": "lesson", "exam": l.exam, "title": l.label(), "start": l.start, "end": l.end,
                    "room": l.room, "teacher": l.teacher }));
            }
        }
    }

    // Open tasks that are due, the overdue first.
    let mut query = conn.prepare(
        "SELECT id, title, due, start, priority, minutes FROM todos
         WHERE done_at = '' AND due != '' AND due <= ?1
         ORDER BY due, start = '', start, priority DESC, id LIMIT 30",
    )?;
    let tasks = query
        .query_map([&day], |r| {
            let due: String = r.get(2)?;
            Ok(
                json!({ "id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?,
                "overdue": due < day, "due": due, "start": r.get::<_, String>(3)?,
                "priority": r.get::<_, i64>(4)?, "minutes": r.get::<_, i64>(5)? }),
            )
        })?
        .collect::<rusqlite::Result<Vec<Value>>>()?;

    let habits: Vec<Value> = habits::list_all(&conn)?
        .into_iter()
        .filter(|h| !h.archived)
        .map(|h| {
            let value = h.days.get(&day).copied();
            let done = match h.measured {
                true => value.is_some_and(|v| v >= 0 && v as f64 / 1000.0 >= h.target),
                false => value == Some(1),
            };
            json!({ "id": h.id, "name": h.name, "color": h.color, "measured": h.measured,
                "done": done, "skipped": value == Some(-1),
                "start": h.slots.get(&day).map(|s| s.start.clone()) })
        })
        .collect();

    let headlines = news::top(&conn, 5)?;
    let unseen = inbox::recent(&conn, 1000, true)?.len();
    Ok(Json(json!({
        "day": day,
        "time": moment.format("%H:%M").to_string(),
        "weather": forecast,
        "agenda": agenda,
        "tasks": tasks,
        "habits": habits,
        "news": headlines,
        "unseen": unseen,
    })))
}

pub fn routes(weather: &Weather, google: &Google) -> Router<Db> {
    let (weather, google) = (weather.clone(), google.clone());
    Router::new().route(
        "/api/today",
        get(move |State(db): State<Db>| today(weather.clone(), google.clone(), db)),
    )
}
