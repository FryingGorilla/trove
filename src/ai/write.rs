//! Changes a model proposes to your data. They are checked first, so that a
//! plan with two things at once goes back to the model, then shown to you, and
//! only then applied.
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::google::Found;
use crate::store::Db;
use crate::{calendar, habits, notes, todos};

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    AddTodo {
        title: String,
        #[serde(default)]
        due: String,
        #[serde(default)]
        start: String,
        #[serde(default)]
        minutes: u32,
        #[serde(default)]
        priority: u8,
        #[serde(default)]
        repeat: String,
        #[serde(default)]
        list: String,
        #[serde(default)]
        notes: String,
    },
    #[serde(rename = "change_todo")]
    UpdateTodo {
        id: i64,
        title: Option<String>,
        due: Option<String>,
        start: Option<String>,
        minutes: Option<u32>,
        done: Option<bool>,
        priority: Option<u8>,
        repeat: Option<String>,
        list: Option<String>,
        notes: Option<String>,
    },
    AddEvent {
        title: String,
        day: String,
        #[serde(default)]
        start: String,
        #[serde(default)]
        end: String,
    },
    AddNote {
        #[serde(default)]
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        checklist: Vec<String>,
    },
    ScheduleHabit {
        id: i64,
        day: String,
        start: String,
        #[serde(default)]
        minutes: u32,
    },
    MarkHabit {
        id: i64,
        day: String,
        #[serde(deserialize_with = "Option::deserialize")]
        value: Option<i64>,
    },
}

pub fn schema() -> Value {
    json!({ "type": "object", "required": ["reason", "changes"], "additionalProperties": false,
        "properties": {
            "reason": { "type": "string",
                "description": "One short sentence for the user: why you are doing this." },
            "changes": { "type": "array", "maxItems": 50, "items": { "type": "object",
                "required": ["do"], "properties": {
                    "do": { "type": "string", "enum":
                        ["add_todo", "change_todo", "add_event", "add_note", "mark_habit",
                        "schedule_habit"] },
                    "id": { "type": "integer" }, "title": { "type": "string" },
                    "due": { "type": "string", "description": "YYYY-MM-DD" },
                    "day": { "type": "string", "description": "YYYY-MM-DD" },
                    "start": { "type": "string", "description": "HH:MM, 24 hour" },
                    "end": { "type": "string", "description": "HH:MM, 24 hour" },
                    "minutes": { "type": "integer" }, "done": { "type": "boolean" },
                    "priority": { "type": "integer", "description":
                        "Task: 0 none, 1 low, 2 medium, 3 high" },
                    "repeat": { "type": "string", "enum": todos::REPEATS },
                    "list": { "type": "string", "description": "Task: the list it belongs to" },
                    "notes": { "type": "string", "description": "Task: details" },
                    "body": { "type": "string" },
                    "checklist": { "type": "array", "items": { "type": "string" } },
                    "value": { "type": ["integer", "null"], "description":
                        "Required for mark_habit. Use 1 for done, -1 for skipped, null to clear, or the measured amount x 1000." }
                } } } } })
}

/// A stretch of a day, in minutes from midnight.
struct Busy {
    day: String,
    from: u32,
    to: u32,
    what: String,
    todo: Option<i64>,
}

fn minute(time: &str) -> Option<u32> {
    let (h, m) = time.split_once(':')?;
    Some(h.parse::<u32>().ok()? * 60 + m.parse::<u32>().ok()?)
}

fn block(day: &str, start: &str, minutes: u32, what: &str, todo: Option<i64>) -> Option<Busy> {
    let from = minute(start)?;
    (!day.is_empty()).then(|| Busy {
        day: day.into(),
        from,
        to: from + if minutes == 0 { 30 } else { minutes },
        what: what.into(),
        todo,
    })
}

fn existing(conn: &Connection) -> rusqlite::Result<Vec<Busy>> {
    let mut found = Vec::new();
    let mut events = conn.prepare("SELECT title, day, start, end FROM events WHERE start != ''")?;
    let mut rows = events.query([])?;
    while let Some(r) = rows.next()? {
        let (title, day, start, end): (String, String, String, String) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
        if let (Some(from), Some(to)) = (minute(&start), minute(&end))
            && !calendar::passing(from, to)
        {
            found.push(Busy {
                day,
                from,
                to,
                what: title,
                todo: None,
            });
        }
    }
    let mut todos = conn.prepare(
        "SELECT id, title, due, start, minutes FROM todos WHERE start != '' AND done_at = ''",
    )?;
    let mut rows = todos.query([])?;
    while let Some(r) = rows.next()? {
        let (id, title, due, start, minutes): (i64, String, String, String, u32) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
        found.extend(block(&due, &start, minutes, &title, Some(id)));
    }
    let mut slots = conn.prepare(
        "SELECT h.name, s.day, s.start, s.minutes, h.id
         FROM habit_slots s JOIN habits h ON h.id = s.habit_id",
    )?;
    let mut rows = slots.query([])?;
    while let Some(r) = rows.next()? {
        let (name, day, start, minutes, id): (String, String, String, u32, i64) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
        // A habit's key is negative, so that moving it frees its old time.
        found.extend(block(&day, &start, minutes, &name, Some(-id)));
    }
    Ok(found)
}

/// Says what each change does in words, or why the lot cannot be done.
impl Change {
    pub fn event(self) -> Option<calendar::Event> {
        match self {
            Change::AddEvent {
                title,
                day,
                start,
                end,
            } => Some(calendar::Event {
                id: 0,
                title,
                day,
                start,
                end,
            }),
            _ => None,
        }
    }
}

/// The first and last day the changes put anything on.
pub fn days(changes: &[Change]) -> Option<(String, String)> {
    let days: Vec<&String> = changes
        .iter()
        .filter_map(|c| match c {
            Change::AddTodo { due, .. } => Some(due),
            Change::UpdateTodo { due, .. } => due.as_ref(),
            Change::AddEvent { day, .. } | Change::ScheduleHabit { day, .. } => Some(day),
            _ => None,
        })
        .filter(|d| crate::day(d).is_some())
        .collect();
    Some(((*days.iter().min()?).clone(), (*days.iter().max()?).clone()))
}

pub fn check(db: &Db, changes: &[Change], google: &[Found]) -> Result<Vec<String>, String> {
    let conn = db.lock();
    let sql = |e: rusqlite::Error| e.to_string();
    let mut busy = existing(&conn).map_err(sql)?;
    busy.extend(google.iter().filter_map(|e| {
        let (from, to) = (minute(&e.start)?, minute(&e.end)?);
        (!calendar::passing(from, to)).then(|| Busy {
            day: e.day.clone(),
            from,
            to,
            what: e.title.clone(),
            todo: None,
        })
    }));
    let settings = calendar::settings(&conn).map_err(sql)?;
    let wake = minute(&settings.wake).unwrap_or(0);
    let mut sleep = minute(&settings.sleep).unwrap_or(24 * 60);
    if sleep <= wake {
        sleep += 24 * 60;
    }
    let mut lines = Vec::new();
    let mut add = |new: Option<Busy>| -> Result<(), String> {
        let Some(new) = new else { return Ok(()) };
        // Tasks and habits belong to waking hours; events are what they are.
        if new.todo.is_some() && (new.from < wake || new.to > sleep) {
            return Err(format!(
                "\"{}\" is outside waking hours ({}-{}).",
                new.what, settings.wake, settings.sleep
            ));
        }
        // A task being moved no longer takes its old place.
        busy.retain(|b| {
            matches!(new.todo, None | Some(0))
                || b.todo != new.todo
                || (new.todo < Some(0) && b.day != new.day)
        });
        if let Some(clash) = busy
            .iter()
            .find(|b| b.day == new.day && b.from < new.to && new.from < b.to)
        {
            return Err(format!(
                "\"{}\" on {} overlaps \"{}\" ({:02}:{:02}-{:02}:{:02}). Choose another time.",
                new.what,
                new.day,
                clash.what,
                clash.from / 60,
                clash.from % 60,
                clash.to / 60,
                clash.to % 60
            ));
        }
        busy.push(new);
        Ok(())
    };
    let when = |day: &str, start: &str| format!("{day} {start}").trim().to_string();
    for change in changes {
        lines.push(match change {
            Change::AddTodo {
                title,
                due,
                start,
                minutes,
                ..
            } => {
                add(block(due, start, *minutes, title, Some(0)))?;
                format!("New task: {title} {}", when(due, start))
            }
            Change::UpdateTodo {
                id,
                title,
                due,
                start,
                minutes,
                done,
                ..
            } => {
                let old: Option<(String, String, String, u32)> = conn
                    .query_row(
                        "SELECT title, due, start, minutes FROM todos WHERE id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()
                    .map_err(sql)?;
                let old = old.ok_or_else(|| format!("there is no task {id}"))?;
                let name = title.as_ref().unwrap_or(&old.0);
                let day = due.as_ref().unwrap_or(&old.1);
                let at = start.as_ref().unwrap_or(&old.2);
                if start.is_some() || due.is_some() || minutes.is_some() {
                    add(block(day, at, minutes.unwrap_or(old.3), name, Some(*id)))?;
                }
                match done {
                    Some(true) => format!("Tick off: {name}"),
                    Some(false) => format!("Reopen: {name}"),
                    None => format!("Move: {name} to {}", when(day, at)),
                }
            }
            Change::AddEvent {
                title,
                day,
                start,
                end,
            } => {
                if let (Some(from), Some(to)) = (minute(start), minute(end)) {
                    add(block(day, start, to.saturating_sub(from), title, None))?;
                }
                format!("New event: {title} {}", when(day, start))
            }
            Change::AddNote {
                title,
                body,
                checklist,
            } => {
                let first = [title.as_str(), body]
                    .into_iter()
                    .chain(checklist.first().map(String::as_str))
                    .find(|t| !t.is_empty())
                    .unwrap_or("empty");
                format!("New note: {}", first.chars().take(60).collect::<String>())
            }
            Change::ScheduleHabit {
                id,
                day,
                start,
                minutes,
            } => {
                let name: String = conn
                    .query_row("SELECT name FROM habits WHERE id = ?1", [id], |r| r.get(0))
                    .map_err(|_| format!("there is no habit {id}"))?;
                add(block(day, start, *minutes, &name, Some(-*id)))?;
                format!("Habit time: {name} {}", when(day, start))
            }
            Change::MarkHabit { id, day, value } => {
                habits::check_mark(&conn, *id, day, *value).map_err(said)?;
                let name: String = conn
                    .query_row("SELECT name FROM habits WHERE id = ?1", [id], |r| r.get(0))
                    .map_err(|_| format!("there is no habit {id}"))?;
                let how = match value {
                    None => "clear",
                    Some(habits::SKIP) => "skip",
                    Some(_) => "record",
                };
                format!("Habit: {how} {name} on {day}")
            }
        });
    }
    Ok(lines)
}

fn said(e: crate::error::Error) -> String {
    match e {
        crate::error::Error::Bad(why) => why,
        crate::error::Error::NotFound => "not found".into(),
        _ => "could not save".into(),
    }
}

pub fn apply(db: &Db, changes: Vec<Change>) -> Result<(), String> {
    // The habit may have changed kind since the preview.
    for change in &changes {
        if let Change::MarkHabit { id, day, value } = change {
            habits::check_mark(&db.lock(), *id, day, *value).map_err(said)?;
        }
    }
    for change in changes {
        match change {
            Change::AddTodo {
                title,
                due,
                start,
                minutes,
                priority,
                repeat,
                list,
                notes,
            } => {
                let new = todos::New {
                    title,
                    due,
                    start,
                    minutes,
                    plan: None,
                    priority,
                    repeat,
                    list,
                    notes,
                    steps: Vec::new(),
                };
                todos::insert(db, &new).map_err(said)?;
            }
            Change::UpdateTodo {
                id,
                title,
                due,
                start,
                minutes,
                done,
                priority,
                repeat,
                list,
                notes,
            } => {
                let change = todos::Change {
                    title,
                    due,
                    start,
                    minutes,
                    done,
                    plan: None,
                    priority,
                    repeat,
                    list,
                    notes,
                    steps: None,
                };
                todos::update(db, id, change).map_err(said)?;
            }
            Change::AddEvent {
                title,
                day,
                start,
                end,
            } => {
                let event = calendar::Event {
                    id: 0,
                    title,
                    day,
                    start,
                    end,
                };
                calendar::insert(&db.lock(), &event).map_err(said)?;
            }
            Change::AddNote {
                title,
                body,
                checklist,
            } => {
                let body = checklist
                    .iter()
                    .map(|line| format!("- [ ] {line}"))
                    .chain((!body.is_empty()).then_some(body))
                    .collect::<Vec<_>>()
                    .join("\n");
                let note = notes::Text {
                    title,
                    body,
                    ..Default::default()
                };
                notes::insert(&db.lock(), &note).map_err(said)?;
            }
            Change::ScheduleHabit {
                id,
                day,
                start,
                minutes,
            } => {
                let slot = habits::Slot { start, minutes };
                habits::schedule(&db.lock(), id, &day, &slot).map_err(said)?;
            }
            Change::MarkHabit { id, day, value } => {
                habits::mark(&db.lock(), id, &day, value).map_err(said)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_marks_reject_the_whole_proposal_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        db.lock()
            .execute_batch(
                "INSERT INTO habits (name) VALUES ('Stretch');
                 INSERT INTO habit_days VALUES (1, '2026-03-02', 1);",
            )
            .unwrap();
        let batch = |mark: Value| {
            serde_json::from_value::<Vec<Change>>(json!([
                { "do": "add_note", "body": "Practice" }, mark
            ]))
        };
        let mut mark = json!({ "do": "mark_habit", "id": 1, "day": "2026-03-02" });
        assert!(batch(mark.clone()).is_err());
        mark["value"] = json!(0);
        let changes = batch(mark.clone()).unwrap();
        assert!(check(&db, &changes, &[]).is_err());
        // A valid proposal can also become invalid during approval.
        db.lock()
            .execute("UPDATE habits SET measured = 1", [])
            .unwrap();
        assert!(check(&db, &changes, &[]).is_ok());
        db.lock()
            .execute("UPDATE habits SET measured = 0", [])
            .unwrap();
        assert!(apply(&db, changes).is_err());
        let counts: (i64, i64) = db
            .lock()
            .query_row(
                "SELECT (SELECT count(*) FROM notes), value FROM habit_days",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 1));
        mark["value"] = Value::Null;
        assert!(check(&db, &batch(mark).unwrap(), &[]).is_ok());
    }

    #[test]
    fn a_plan_may_not_put_two_things_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let read = |v: Value| serde_json::from_value::<Vec<Change>>(v).unwrap();
        let day = "2026-12-29";
        let first = read(json!([
            { "do": "add_event", "title": "dentist", "day": day, "start": "10:00", "end": "11:00" },
            { "do": "add_todo", "title": "write", "due": day, "start": "09:00", "minutes": 60 },
        ]));
        assert_eq!(check(&db, &first, &[]).unwrap().len(), 2);
        apply(&db, first).unwrap();
        let clash = read(json!([
            { "do": "add_todo", "title": "run", "due": day, "start": "10:30", "minutes": 30 }
        ]));
        assert!(check(&db, &clash, &[]).unwrap_err().contains("dentist"));
        // Moving a task frees its old time.
        let moved = read(json!([
            { "do": "change_todo", "id": 1, "start": "09:15", "minutes": 45 }
        ]));
        assert!(check(&db, &moved, &[]).is_ok());
    }
}
