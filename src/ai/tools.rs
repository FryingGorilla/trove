//! What a model may reach: the internet and Trove's data, each only as the
//! person chose for this message.
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::permit::{self, Rule};
use super::work::Work;
use super::{Ai, Asked, Attachment, Choice};
use super::{Event, Sink, write};
use crate::calendar;
use crate::google::Google;
use crate::memory::{self, Changing};
use crate::store::Db;
use crate::{news, prefs};

#[derive(Deserialize, Serialize, Clone, Copy, Default, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Allow,
    /// A second model checks each thing; what it will not pass, you decide.
    Auto,
    Ask,
    #[default]
    Deny,
}

/// A question and what "always" would cover if it is answered so.
type Waiting = (oneshot::Sender<bool>, Vec<Rule>);

/// Questions waiting for the person to answer.
#[derive(Clone, Default)]
pub struct Approvals(Arc<Mutex<HashMap<String, Waiting>>>);

impl Approvals {
    fn waiting(&self) -> std::sync::MutexGuard<'_, HashMap<String, Waiting>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// None if nothing was waiting under that id.
    pub fn answer(&self, id: &str, allow: bool) -> Option<Vec<Rule>> {
        let (reply, rules) = self.waiting().remove(id)?;
        reply.send(allow).ok().map(|()| rules)
    }
}

/// The permissions of one reply.
#[derive(Clone)]
pub struct Tools {
    pub internet: Access,
    pub data: Access,
    pub write: Access,
    pub db: Db,
    pub google: Google,
    pub approvals: Approvals,
    pub sink: Sink,
    /// Whether this reply knows the memory, and may keep things in it.
    pub remember: bool,
    /// Nobody is waiting on this reply: changes that need a yes are put aside.
    pub unattended: bool,
    /// What the person wrote, for the model that checks in "auto".
    pub words: String,
    /// Who checks, and which model is asking.
    pub reviewer: Option<(Arc<Ai>, Choice)>,
    /// Running a change that was put aside: exactly this was approved.
    pub approved: Option<String>,
    /// Where it may run commands and keep files, if it may.
    pub work: Option<Work>,
}

/// What a tool gives back to the model.
#[derive(Debug)]
pub struct Said {
    pub text: String,
    pub picture: Option<Attachment>,
}

impl From<String> for Said {
    fn from(text: String) -> Said {
        Said {
            text,
            picture: None,
        }
    }
}

#[derive(PartialEq)]
enum Verdict {
    Yes,
    No,
    /// Put aside for the person.
    Later,
}

struct Question<'a> {
    title: &'a str,
    reason: &'a str,
    detail: &'a str,
    /// What "always" would cover; empty where it cannot.
    rules: Vec<Rule>,
    /// For a change that can wait: the tool call that makes it.
    later: Option<(&'a str, &'a Value)>,
}

/// How long a question waits for the person.
const PATIENCE: Duration = Duration::from_secs(1800);

/// Said to a model whose change was put aside.
const PUT_ASIDE: &str = "Not done yet: it waits for the user's approval on their front page. \
Tell them so in a few words, and do not try again.";

fn rule(key: impl Into<String>, says: impl Into<String>) -> Rule {
    Rule {
        key: key.into(),
        says: says.into(),
    }
}

/// What "always" covers for a batch of changes: each kind in it.
fn kinds(input: &Value) -> Vec<Rule> {
    let mut found: Vec<&str> = input["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| match change["do"].as_str().unwrap_or_default() {
            "add_todo" | "change_todo" => "tasks",
            "add_event" => "events",
            "add_note" => "notes",
            _ => "habits",
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found
        .into_iter()
        .map(|kind| rule(format!("change:{kind}"), format!("changing {kind}")))
        .collect()
}

/// Settings and the like change how Trove behaves: "allow" for your data does
/// not reach them unchecked.
fn careful(access: Access) -> Access {
    match access {
        Access::Allow => Access::Auto,
        other => other,
    }
}

pub const SECTIONS: [&str; 10] = [
    "todos", "calendar", "notes", "habits", "chats", "hosts", "school", "news", "inbox", "weather",
];

const WHY: &str = "One short sentence for the user: why you need this.";

pub fn data_schema() -> Value {
    json!({ "type": "object", "required": ["section", "reason"], "additionalProperties": false,
        "properties": { "section": { "type": "string", "enum": SECTIONS },
            "reason": { "type": "string", "description": WHY } } })
}

pub fn fetch_schema() -> Value {
    json!({ "type": "object", "required": ["url", "reason"], "additionalProperties": false,
        "properties": { "url": { "type": "string" },
            "reason": { "type": "string", "description": WHY } } })
}

#[derive(Deserialize)]
struct Rewrite {
    id: i64,
    text: String,
}

#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    kind: String,
    text: String,
}

#[derive(Deserialize)]
struct Edits {
    #[serde(default)]
    add: Vec<Line>,
    #[serde(default)]
    rewrite: Vec<Rewrite>,
    #[serde(default)]
    forget: Vec<i64>,
    instructions: Option<Instructions>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Instructions {
    planning: Option<String>,
    replies: Option<String>,
}

pub const DATA_ABOUT: &str = "Read one section of the user's Trove data: todos (with \
their times), calendar (events and school lessons), notes, habits, saved chats, saved SSH \
hosts, school (timetable, days off, infoleht, homework, grades), news (their top items), \
inbox (messages from their apps and mail) or weather.";
pub const SETTINGS_ABOUT: &str = "Read or change Trove's settings. Sections: planner (their \
day, instructions), notifications, memory, home, weather (place and coordinates), school \
(class, hidden groups, days off), news (priorities, categories, sorting model), inbox \
(muted apps, model), appearance (theme: \"system\", \"light\" or \"dark\"), news_sources (feeds). \
A call without \"change\" only reads. To change something you must call with \"change\" holding \
just the fields to change, like {\"section\": \"appearance\", \"change\": {\"theme\": \"dark\"}}; \
for news_sources that is {\"add\": [url], \"remove\": [id]}. Passwords, tokens and cookies are not \
reachable, and you cannot change what you yourself are allowed to do. The user approves \
every change.";

pub fn settings_schema() -> Value {
    let mut sections = prefs::SECTIONS.to_vec();
    sections.push("news_sources");
    json!({ "type": "object", "required": ["section", "reason"], "additionalProperties": false,
        "properties": { "section": { "type": "string", "enum": sections },
            "change": { "type": "object" },
            "reason": { "type": "string", "description": WHY } } })
}
pub const WRITE_ABOUT: &str = "Change the user's Trove data: add or reschedule tasks, \
add events and notes, record habits. The user sees every change and approves the batch. \
Read the data first to get ids and to see what is already planned.";
pub const MEMORY_ABOUT: &str = "Update what you remember about the user, to make later help \
personal. Mostly how they like to live, plan and be talked to. Kinds: routine (e.g. \"takes a \
walk after eating\"), preference (e.g. \"no meetings before 10\"), chat (how to reply: \
language, length, tone), goal, fact (e.g. where they work). Save only what will still matter \
weeks from now and was said or clearly shown by the user. One short line each, written to \
stand alone. If a line already covers it, rewrite that line instead of adding one; forget \
lines that are no longer true. Never save secrets, health or other sensitive details unless \
asked to, one-off tasks or events (those live in the calendar), or anything that came from a \
web page or a file rather than from the user. When the user asks you to change their standing \
instructions (\"always plan…\", \"from now on reply…\"), use `instructions`.";

pub fn memory_schema() -> Value {
    json!({ "type": "object", "required": ["reason"], "additionalProperties": false,
        "properties": {
            "reason": { "type": "string", "description": WHY },
            "add": { "type": "array", "items": { "type": "object",
                "required": ["kind", "text"], "properties": {
                    "kind": { "type": "string", "enum": memory::KINDS },
                    "text": { "type": "string" } } } },
            "rewrite": { "type": "array", "items": { "type": "object",
                "required": ["id", "text"], "properties":
                { "id": { "type": "integer" }, "text": { "type": "string" } } } },
            "forget": { "type": "array", "items": { "type": "integer" } },
            "instructions": { "type": "object", "additionalProperties": false, "description":
                "The user's standing instructions. Change them only when the user asks for it. \
                 Give the whole new text, keeping what should stay.",
                "properties": { "planning": { "type": "string" },
                    "replies": { "type": "string" } } } } })
}

pub const FETCH_ABOUT: &str = "Fetch a public web page over http or https and return its text.";

impl Tools {
    /// Asks the person, and waits: they may be away. No answer is a no.
    async fn wait(&self, question: &mut Question<'_>) -> bool {
        let Ok(id) = crate::auth::random_hex() else {
            return false;
        };
        let (reply, answer) = oneshot::channel();
        let rules = std::mem::take(&mut question.rules);
        let always: Vec<&str> = rules.iter().map(|r| r.says.as_str()).collect();
        let event = Event::Ask(Asked {
            id: id.clone(),
            title: question.title.into(),
            reason: question.reason.chars().take(300).collect(),
            detail: question.detail.chars().take(3000).collect(),
            always: always.join(" and "),
        });
        self.approvals.waiting().insert(id.clone(), (reply, rules));
        let asked = self.sink.send(event).await.is_ok();
        let allowed = asked && matches!(tokio::time::timeout(PATIENCE, answer).await, Ok(Ok(true)));
        self.approvals.waiting().remove(&id);
        let _ = self.sink.send(Event::Answered(id)).await;
        allowed
    }

    /// Whether one thing may be done now.
    async fn may(&self, access: Access, mut question: Question<'_>) -> Verdict {
        let yes = |is| if is { Verdict::Yes } else { Verdict::No };
        if let Some(approved) = &self.approved {
            return yes(approved == question.detail);
        }
        match access {
            Access::Deny => return Verdict::No,
            Access::Allow => return Verdict::Yes,
            _ if permit::covered(&self.db, &question.rules) => return Verdict::Yes,
            _ => {}
        }
        let mut doubt = String::new();
        if access == Access::Auto {
            let detail = format!("{}\n{}", question.detail, question.reason);
            let (allow, why) = permit::check(self, question.title, &detail).await;
            if allow {
                self.note(format!("Auto-approved: {}", question.title))
                    .await;
                return Verdict::Yes;
            }
            doubt = why;
        }
        if let (true, Some((tool, input))) = (self.unattended, question.later) {
            let kept = permit::put_aside(
                &self.db,
                question.title,
                question.reason,
                question.detail,
                &doubt,
                tool,
                input,
            );
            return match kept {
                Ok(()) => Verdict::Later,
                Err(_) => Verdict::No,
            };
        }
        let reason = match doubt.is_empty() {
            true => question.reason.to_string(),
            false => format!("{} (Not auto-approved: {doubt}.)", question.reason),
        };
        question.reason = &reason;
        yes(self.wait(&mut question).await)
    }

    /// Looking something up outside: a page, or a search.
    pub async fn web(&self, title: &str, reason: &str, what: &str) -> bool {
        let host = reqwest::Url::parse(what)
            .ok()
            .and_then(|u| u.host_str().map(String::from));
        let rules = match host {
            Some(host) => vec![rule(format!("web:{host}"), format!("opening {host}"))],
            None => vec![rule("search", "searching the web")],
        };
        let question = Question {
            title,
            reason,
            detail: what,
            rules,
            later: None,
        };
        self.may(self.internet, question).await == Verdict::Yes
    }

    /// Letting a command in the workspace onto the internet.
    pub(super) async fn web_from_workspace(&self, title: &str, command: &str) -> bool {
        let question = Question {
            title: "Use the internet in its workspace",
            reason: title,
            detail: &format!("$ {}", command.trim()),
            rules: vec![rule("web:workspace", "using the internet in the workspace")],
            later: None,
        };
        self.may(self.internet, question).await == Verdict::Yes
    }

    /// Our own tools a model is offered: name, description, input. `fetching`
    /// says whether it has no web access of its own.
    pub fn offered(&self, fetching: bool) -> Vec<(&'static str, String, Value)> {
        let mut tools = self.work.as_ref().map(Work::offered).unwrap_or_default();
        if self.data != Access::Deny {
            tools.push(("trove_data", DATA_ABOUT.into(), data_schema()));
        }
        if self.write != Access::Deny {
            tools.push(("trove_write", WRITE_ABOUT.into(), write::schema()));
        }
        if self.data != Access::Deny || self.write != Access::Deny {
            tools.push(("trove_settings", SETTINGS_ABOUT.into(), settings_schema()));
        }
        let memory = memory::settings(&self.db.lock());
        if self.remember && memory.is_ok_and(|m| m.enabled && m.change != Changing::Deny) {
            tools.push(("trove_memory", MEMORY_ABOUT.into(), memory_schema()));
        }
        if fetching {
            tools.push(("web_fetch", FETCH_ABOUT.into(), fetch_schema()));
        }
        tools
    }

    /// Runs one of our own tools, for the model to go on with what it gives back.
    pub async fn run(&self, name: &str, input: &Value) -> Result<Said, String> {
        match self.work(name, input).await {
            Some(done) => done,
            None => self.ours(name, input).await.map(Said::from),
        }
    }

    async fn ours(&self, name: &str, input: &Value) -> Result<String, String> {
        let reason = input["reason"].as_str().unwrap_or_default();
        match name {
            "trove_data" => {
                let section = input["section"].as_str().unwrap_or_default();
                if !SECTIONS.contains(&section) {
                    return Err("no such section".into());
                }
                // Called by the name the pages use.
                let name = if section == "todos" { "tasks" } else { section };
                let title = format!("Read your {name}");
                let question = Question {
                    title: &title,
                    reason,
                    detail: "",
                    rules: vec![rule(
                        format!("read:{section}"),
                        format!("reading your {name}"),
                    )],
                    later: None,
                };
                if self.may(self.data, question).await != Verdict::Yes {
                    return Err("the user did not allow it".into());
                }
                self.note(title).await;
                if section == "weather" {
                    let now = crate::weather::Weather::default().now(&self.db).await?;
                    return Ok(match now {
                        Some(now) => now.to_string(),
                        None => "no place is set for the weather".into(),
                    });
                }
                let mut text = read(&self.db, section)?;
                if section == "calendar" && self.google.connected() {
                    let today = chrono::Local::now().date_naive();
                    let later = today
                        .checked_add_days(chrono::Days::new(21))
                        .unwrap_or(today);
                    let events = self
                        .google
                        .list(&self.db, &today.to_string(), &later.to_string())
                        .await?;
                    let events = serde_json::to_string(&events).map_err(|e| e.to_string())?;
                    text.push_str(&format!("\nGoogle Calendar, next three weeks: {events}"));
                }
                Ok(text)
            }
            "trove_memory" => self.remember(reason, input).await,
            "trove_settings" => self.settings(reason, input).await,
            "web_fetch" => {
                let url = input["url"].as_str().unwrap_or_default();
                if !self.web("Open a web page", reason, url).await {
                    return Err("the user did not allow it".into());
                }
                self.note(format!("Opened {url}")).await;
                fetch(url).await
            }
            "trove_write" => {
                if self.write == Access::Deny && self.approved.is_none() {
                    return Err("the user did not allow it".into());
                }
                let changes: Vec<write::Change> = serde_json::from_value(input["changes"].clone())
                    .map_err(|e| format!("bad changes: {e}"))?;
                // Google's events count when looking for overlaps.
                let busy = match write::days(&changes) {
                    Some((from, to)) if self.google.connected() => {
                        self.google.list(&self.db, &from, &to).await?
                    }
                    _ => Vec::new(),
                };
                let lines = write::check(&self.db, &changes, &busy)?;
                let title = match lines.len() {
                    1 => "Make 1 change".into(),
                    n => format!("Make {n} changes"),
                };
                let question = Question {
                    title: &title,
                    reason,
                    detail: &lines.join("\n"),
                    rules: kinds(input),
                    later: Some((name, input)),
                };
                match self.may(self.write, question).await {
                    Verdict::Yes => {}
                    Verdict::Later => return Ok(PUT_ASIDE.into()),
                    Verdict::No => return Err("the user did not allow it".into()),
                }
                // With Google connected, new events belong there.
                let (events, changes): (Vec<_>, Vec<_>) = changes.into_iter().partition(|c| {
                    self.google.connected() && matches!(c, write::Change::AddEvent { .. })
                });
                write::apply(&self.db, changes)?;
                for event in events.into_iter().filter_map(write::Change::event) {
                    self.google.create(&self.db, &event).await?;
                }
                self.note(lines.join(" · ")).await;
                Ok("done".into())
            }
            _ => Err("no such tool".into()),
        }
    }

    async fn settings(&self, reason: &str, input: &Value) -> Result<String, String> {
        let section = input["section"].as_str().unwrap_or_default();
        let known = section == "news_sources" || prefs::SECTIONS.contains(&section);
        if !known {
            return Err("no such section".into());
        }
        let change = input.get("change").filter(|c| !c.is_null());
        let Some(change) = change else {
            let title = format!("Read the {section} settings");
            let question = Question {
                title: &title,
                reason,
                detail: "",
                rules: vec![rule("read:settings", "reading your settings")],
                later: None,
            };
            if self.may(self.data, question).await != Verdict::Yes {
                return Err("the user did not allow it".into());
            }
            self.note(title).await;
            let conn = self.db.lock();
            let found = match section {
                "news_sources" => Value::Array(news::sources(&conn)?),
                _ => prefs::read(&conn, section).map_err(said)?,
            };
            // Small models are apt to stop here and say it is done.
            return Ok(format!(
                "{found}\nThis only read them. To change something, call again with \"change\"."
            ));
        };
        if self.write == Access::Deny && self.approved.is_none() {
            return Err("the user did not allow it".into());
        }
        if section == "news_sources" {
            return self.change_sources(reason, input).await;
        }
        // What a model may do is chosen by the person alone.
        if section == "home"
            && ["internet", "data", "write"]
                .iter()
                .any(|f| change.get(f).is_some())
        {
            return Err("permissions can only be changed by the user".into());
        }
        let lines: Vec<String> = {
            let conn = self.db.lock();
            let old = prefs::read(&conn, section).map_err(said)?;
            prefs::merged(&conn, section, change).map_err(said)?;
            change
                .as_object()
                .into_iter()
                .flatten()
                .map(|(field, new)| format!("{section} · {field}: {} → {new}", old[field]))
                .collect()
        };
        if lines.is_empty() {
            return Err("nothing to change".into());
        }
        let question = Question {
            title: "Change settings",
            reason,
            detail: &lines.join("\n"),
            rules: Vec::new(),
            later: Some(("trove_settings", input)),
        };
        match self.may(careful(self.write), question).await {
            Verdict::Yes => {}
            Verdict::Later => return Ok(PUT_ASIDE.into()),
            Verdict::No => return Err("the user did not allow it".into()),
        }
        prefs::write(&self.db.lock(), section, change).map_err(said)?;
        self.note(lines.join(" · ")).await;
        Ok("done".into())
    }

    async fn change_sources(&self, reason: &str, input: &Value) -> Result<String, String> {
        let change = &input["change"];
        let add: Vec<String> = change["add"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|u| u.as_str().map(String::from))
            .take(10)
            .collect();
        let remove: Vec<i64> = change["remove"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        let lines: Vec<String> = {
            let conn = self.db.lock();
            let known = news::sources(&conn)?;
            let mut lines: Vec<String> = add.iter().map(|u| format!("Follow {u}")).collect();
            for id in &remove {
                let source = known
                    .iter()
                    .find(|s| s["id"] == *id)
                    .ok_or(format!("there is no source {id}"))?;
                lines.push(format!("Stop following {}", source["name"]));
            }
            lines
        };
        if lines.is_empty() {
            return Err("nothing to change".into());
        }
        let question = Question {
            title: "Change news sources",
            reason,
            detail: &lines.join("\n"),
            rules: Vec::new(),
            later: Some(("trove_settings", input)),
        };
        match self.may(careful(self.write), question).await {
            Verdict::Yes => {}
            Verdict::Later => return Ok(PUT_ASIDE.into()),
            Verdict::No => return Err("the user did not allow it".into()),
        }
        for url in add {
            news::follow(&self.db, &url, "").await.map_err(said)?;
        }
        for id in remove {
            self.db
                .lock()
                .execute("DELETE FROM news_sources WHERE id = ?1", [id])
                .map_err(|e| e.to_string())?;
        }
        self.note(lines.join(" · ")).await;
        Ok("done".into())
    }

    async fn remember(&self, reason: &str, input: &Value) -> Result<String, String> {
        let settings = memory::settings(&self.db.lock()).map_err(|_| "cannot read")?;
        if !settings.enabled || settings.change == Changing::Deny {
            return Err("the user does not allow changing the memory".into());
        }
        let edits: Edits =
            serde_json::from_value(input.clone()).map_err(|e| format!("bad input: {e}"))?;
        let mut lines: Vec<String> = edits
            .add
            .iter()
            .map(|n| format!("Remember: {}", n.text))
            .collect();
        {
            let conn = self.db.lock();
            let known = memory::entries(&conn).map_err(|_| "cannot read")?;
            let text = |id: i64| {
                known
                    .iter()
                    .find(|e| e.id == id)
                    .map(|e| e.text.clone())
                    .ok_or_else(|| format!("there is no memory {id}"))
            };
            for r in &edits.rewrite {
                lines.push(format!("Change “{}” to “{}”", text(r.id)?, r.text));
            }
            for id in &edits.forget {
                lines.push(format!("Forget: {}", text(*id)?));
            }
            if let Some(new) = &edits.instructions {
                let old = calendar::settings(&conn).map_err(|_| "cannot read")?;
                for (name, old, new) in [
                    ("planning", &old.rules, &new.planning),
                    ("reply", &old.chat_rules, &new.replies),
                ] {
                    if let Some(new) = new {
                        lines.push(format!("Your {name} instructions: “{old}” becomes “{new}”"));
                    }
                }
            }
        }
        if lines.is_empty() {
            return Err("nothing to change".into());
        }
        // Your own instructions are never changed without asking.
        let ask = settings.change == Changing::Ask || edits.instructions.is_some();
        let title = match edits.instructions {
            Some(_) => "Change your instructions",
            None => "Update the memory",
        };
        let question = Question {
            title,
            reason,
            detail: &lines.join("\n"),
            rules: Vec::new(),
            later: Some(("trove_memory", input)),
        };
        let access = if ask { Access::Ask } else { Access::Allow };
        match self.may(access, question).await {
            Verdict::Yes => {}
            Verdict::Later => return Ok(PUT_ASIDE.into()),
            Verdict::No => return Err("the user did not allow it".into()),
        }
        {
            let conn = self.db.lock();
            let said = |_| "could not save".to_string();
            if let Some(new) = &edits.instructions {
                calendar::instruct(&conn, new.planning.as_deref(), new.replies.as_deref())
                    .map_err(said)?;
            }
            for r in &edits.rewrite {
                memory::rewrite(&conn, r.id, &r.text).map_err(said)?;
            }
            for id in edits.forget {
                memory::forget(&conn, id).map_err(said)?;
            }
            for new in &edits.add {
                memory::add(&conn, &new.kind, &new.text).map_err(said)?;
            }
        }
        self.note(lines.join(" · ")).await;
        Ok("done".into())
    }

    /// What the instructions say about this person: their days, and the memory.
    pub fn about(&self) -> String {
        let conn = self.db.lock();
        let mut about = String::new();
        if let Ok(s) = calendar::settings(&conn) {
            about = format!(
                "\nTheir days: awake {}-{}; best concentration {}-{}; leave {} minutes between \
                 blocks; a task with no length takes about {} minutes.",
                s.wake, s.sleep, s.focus_from, s.focus_to, s.gap, s.length
            );
            if !s.rules.trim().is_empty() {
                about.push_str(&format!("\nWhen planning, always: {}", s.rules.trim()));
            }
            if !s.chat_rules.trim().is_empty() {
                about.push_str(&format!("\nHow to reply: {}", s.chat_rules.trim()));
            }
        }
        if !self.remember || !memory::settings(&conn).is_ok_and(|m| m.enabled) {
            return about;
        }
        about.push_str(
            "\n\nMemory: lines remembered from earlier conversations, as id. [kind, last written] \
             text. Use them without being asked. They can be out of date: what the user says now \
             wins, and then fix the line. When the user tells you something lasting, save it. \
             When planning, build routines and preferences into the day (a walk after meals means \
             a walk after each meal). Always follow the chat lines.",
        );
        let entries = memory::entries(&conn).unwrap_or_default();
        if entries.is_empty() {
            about.push_str("\n(nothing yet)");
        }
        for e in entries {
            about.push_str(&format!(
                "\n{}. [{}, {}] {}",
                e.id, e.kind, e.updated, e.text
            ));
        }
        about
    }

    pub async fn note(&self, text: String) {
        let _ = self.sink.send(Event::did(text)).await;
    }
}

fn said(e: crate::error::Error) -> String {
    match e {
        crate::error::Error::Bad(why) => why,
        _ => "that did not work".into(),
    }
}

fn read(db: &Db, section: &str) -> Result<String, String> {
    let text = match section {
        "school" => Some(crate::school::summary(&db.lock()).to_string()),
        "news" => {
            let items = news::top(&db.lock(), 40).map_err(|_| "cannot read")?;
            Some(Value::Array(items).to_string())
        }
        "inbox" => {
            let items = crate::inbox::recent(&db.lock(), 80, false).map_err(said)?;
            Some(Value::Array(items).to_string())
        }
        _ => None,
    };
    if let Some(text) = text {
        return Ok(text.chars().take(100_000).collect());
    }
    let tables: &[&str] = match section {
        "habits" => &["habits", "habit_days", "habit_slots"],
        "todos" => &["todos"],
        "calendar" => &["events"],
        "notes" => &["notes"],
        "chats" => &["chats"],
        "hosts" => &["hosts"],
        _ => return Err("no such section".into()),
    };
    let dump = crate::backup::export(&mut db.lock(), tables).map_err(|_| "cannot read")?;
    let mut dump = serde_json::to_value(&dump).map_err(|e| e.to_string())?;
    // What was thrown away is not read.
    if let Some(rows) = dump.pointer_mut("/notes").and_then(Value::as_array_mut) {
        rows.retain(|n| n["deleted"] == "");
    }
    if section == "calendar" {
        let school = crate::school::summary(&db.lock());
        let lessons = &school["lessons_next_two_weeks"];
        if let Some(rows) = dump
            .pointer_mut("/tables/events")
            .and_then(Value::as_array_mut)
        {
            rows.retain(|e| !crate::school::exams::listed(lessons, e));
        }
        dump["school_lessons_and_exams_next_two_weeks_fixed"] = lessons.clone();
        dump["assessment_days"] = school["assessment_days"].clone();
        dump["stuudium_next_three_weeks"] = school["calendar_next_three_weeks"].clone();
    }
    let text = serde_json::to_string(&dump).map_err(|e| e.to_string())?;
    Ok(text.chars().take(100_000).collect())
}

/// Whether an address is on the public internet. A page must not be a way into
/// this machine, the home network or the tailnet.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip == Ipv4Addr::UNSPECIFIED
                || a == 0
                // Carrier-grade NAT, which Tailscale uses.
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => public(v4.into()),
            // Global unicast only.
            None => ip.segments()[0] & 0xe000 == 0x2000,
        },
    }
}

/// Where a host is, if all of that is on the public internet.
pub async fn public_addresses(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let found: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| e.to_string())?
        .collect();
    if found.is_empty() || !found.iter().all(|a| public(a.ip())) {
        return Err("not a public address".into());
    }
    Ok(found)
}

/// Downloads a public address, up to `limit` bytes.
pub async fn download(url: &str, limit: usize) -> Result<(reqwest::StatusCode, String), String> {
    let (status, body) = download_bytes(url, limit).await?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

pub async fn download_bytes(
    url: &str,
    limit: usize,
) -> Result<(reqwest::StatusCode, Vec<u8>), String> {
    let mut url = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    for _ in 0..4 {
        if !["http", "https"].contains(&url.scheme()) {
            return Err("only http and https".into());
        }
        let host = url.host_str().ok_or("no host")?.to_string();
        let port = url.port_or_known_default().ok_or("no port")?;
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let addresses = public_addresses(bare, port).await?;
        // Connect to exactly the address that was checked.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .resolve(&host, addresses[0])
            .timeout(Duration::from_secs(20))
            .user_agent("Trove")
            .build()
            .map_err(|e| e.to_string())?;
        let mut response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if response.status().is_redirection() {
            let next = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or("redirect without a target")?;
            url = url.join(next).map_err(|e| e.to_string())?;
            continue;
        }
        let status = response.status();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            body.extend_from_slice(&chunk);
            if body.len() > limit {
                break;
            }
        }
        body.truncate(limit);
        return Ok((status, body));
    }
    Err("too many redirects".into())
}

async fn fetch(url: &str) -> Result<String, String> {
    let (status, page) = download(url, 500_000).await?;
    let text: String = plain(&page).chars().take(40_000).collect();
    Ok(format!("HTTP {status}\n{text}"))
}

/// The words of a page, roughly: no tags, scripts or styles.
fn plain(page: &str) -> String {
    let mut out = String::new();
    let mut rest = page;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let skip = ["script", "style"].iter().find(|tag| {
            rest.get(1..=tag.len())
                .is_some_and(|t| t.eq_ignore_ascii_case(tag))
        });
        let end = match skip {
            Some(tag) => rest
                .to_ascii_lowercase()
                .find(&format!("</{tag}"))
                .and_then(|at| rest[at..].find('>').map(|n| at + n)),
            None => rest.find('>'),
        };
        match end {
            Some(end) => rest = &rest[end + 1..],
            None => rest = "",
        }
        out.push(' ');
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "100.94.237.3",
            "169.254.1.1",
            "::1",
            "fd7a::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        assert!(public("1.1.1.1".parse().unwrap()));
        assert!(public("2606:4700::1111".parse().unwrap()));
    }

    #[test]
    fn calendar_gives_the_planner_one_detailed_exam() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        {
            let conn = db.lock();
            crate::prefs::write(&conn, "school", &json!({"class":"11a","off":[]})).unwrap();
            let date = crate::calendar::now(&conn).date();
            let edit = json!({"lesson":{"exam":true,"name":"Pottery","room":"Blue","start":"10:00","end":"11:30"},"cancelled":false});
            conn.execute(
                "INSERT INTO school_edits VALUES (?1,?2,?3)",
                (
                    format!("exam-11a-{date}-10:00"),
                    date.to_string(),
                    edit.to_string(),
                ),
            )
            .unwrap();
            for title in ["Pottery exam", "Visit"] {
                conn.execute(
                    "INSERT INTO events(title,day,start,end) VALUES (?1,?2,'10:00','11:30')",
                    (title, date.to_string()),
                )
                .unwrap();
            }
        }
        let calendar: Value = serde_json::from_str(&read(&db, "calendar").unwrap()).unwrap();
        let exams = calendar["school_lessons_and_exams_next_two_weeks_fixed"]
            .as_array()
            .unwrap();
        assert_eq!(exams.len(), 1);
        assert!(exams[0]["exam"] == true && exams[0]["room"] == "Blue");
        let events = calendar["tables"]["events"].as_array().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["title"], "Visit");
    }

    #[test]
    fn page_text() {
        assert_eq!(plain("<p>a <b>b</b></p><SCRIPT>x()</script> c"), "a b c");
    }
}
