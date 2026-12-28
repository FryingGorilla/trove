//! School: the class timetable and the infoleht from the Hugo Treffner
//! Gymnasium's public pages, and homework, grades and messages from Stuudium.
//!
//! Stuudium has no API for personal use, so its pages are read as your browser
//! would, with the cookies you paste in. They are sent only to *.ope.ee. Signing
//! in with a password is behind a bot check, so Trove never does that: it renews
//! its session the way the browser does, with "log me in automatically".
use std::collections::BTreeMap;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::TimeZone as _;
use chrono::{Datelike, Days, NaiveDate};
use rusqlite::Connection;
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ai::download;
use crate::error::{Error, Result};
use crate::prefs::{Section, get_section, keep_secret, secret};
use crate::store::{Db, Module};
use crate::{calendar, day, inbox};

const SITE: &str = "https://www.htg.tartu.ee";
/// The school's Stuudium, when no other is given.
const STUUDIUM: &str = "htg.ope.ee";
/// The cookie that lasts one sign-in.
const SESSION: &str = "_stdmss";
const SIGNED_OUT: &str = "Stuudium signed Trove out. Paste the cookies again, having ticked \
    “Logi mind tulevikus automaatselt sisse” when you signed in";

pub const MODULE: Module = Module {
    name: "school",
    // What was fetched can be fetched again: not exported.
    migrations: &["CREATE TABLE school_cache (
        key TEXT PRIMARY KEY, value TEXT NOT NULL, fetched INTEGER NOT NULL)"],
    tables: &[],
    routes,
};

/// Days without lessons.
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Off {
    pub from: String,
    pub to: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Like "10a"; empty leaves school out.
    pub class: String,
    /// Parallel groups you are not in, as "subject|teacher".
    pub hidden: Vec<String>,
    pub off: Vec<Off>,
    /// Show lessons in the calendar and count them when planning.
    pub in_calendar: bool,
    /// Your school's Stuudium, like "htg.ope.ee".
    pub stuudium: String,
}

impl Default for Settings {
    fn default() -> Self {
        let off = |from: &str, to: &str, name: &str| Off {
            from: from.into(),
            to: to.into(),
            name: name.into(),
        };
        Self {
            class: String::new(),
            hidden: Vec::new(),
            // The ministry's holidays for 2026/27.
            off: vec![
                off("2026-10-26", "2026-11-01", "Autumn break"),
                off("2026-12-19", "2027-01-03", "Christmas break"),
                off("2027-02-22", "2027-02-28", "Winter break"),
                off("2027-03-26", "2027-03-26", "Good Friday"),
                off("2027-04-12", "2027-04-18", "Spring break"),
                off("2027-06-09", "2027-08-31", "Summer"),
            ],
            in_calendar: true,
            stuudium: String::new(),
        }
    }
}

impl Section for Settings {
    const KEY: &'static str = "school";

    fn check(&mut self) -> std::result::Result<(), String> {
        self.class = self.class.trim().to_lowercase().replace('.', "");
        let digits = self
            .class
            .trim_end_matches(|c: char| c.is_ascii_lowercase());
        if !self.class.is_empty()
            && (digits.is_empty()
                || digits.len() > 2
                || self.class.len() != digits.len() + 1
                || !digits.chars().all(|c| c.is_ascii_digit()))
        {
            return Err("a class is like 10a".into());
        }
        if self.hidden.len() > 200 || self.hidden.iter().any(|h| h.len() > 200) {
            return Err("too many hidden groups".into());
        }
        if self.off.len() > 100 {
            return Err("too many days off".into());
        }
        for off in &self.off {
            if day(&off.from).is_none() || day(&off.to).is_none() || off.from > off.to {
                return Err("days off need two dates, first then last".into());
            }
        }
        let host = self
            .stuudium
            .trim()
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let plain = |c: char| c.is_ascii_alphanumeric() || "-.".contains(c);
        if !host.is_empty() && !(host.ends_with(".ope.ee") && host.chars().all(plain)) {
            return Err("a Stuudium address ends in .ope.ee".into());
        }
        self.stuudium = host;
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Lesson {
    /// 0 is Monday.
    pub weekday: u8,
    pub period: u8,
    pub start: String,
    pub end: String,
    pub name: String,
    #[serde(default)]
    pub teacher: String,
    #[serde(default)]
    pub room: String,
}

impl Lesson {
    pub fn key(&self) -> String {
        format!("{}|{}", self.name, self.teacher)
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct Timetable {
    pub class: String,
    pub period: String,
    pub lessons: Vec<Lesson>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Sheet {
    pub title: String,
    pub url: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Homework {
    pub subject: String,
    pub due: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Grade {
    pub subject: String,
    pub day: String,
    pub grade: String,
    pub note: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Stuudium {
    pub homework: Vec<Homework>,
    pub grades: Vec<Grade>,
}

fn select(css: &str) -> Selector {
    // The selectors are constants written here.
    Selector::parse(css).unwrap_or_else(|_| Selector::parse("none").unwrap())
}

fn words(element: ElementRef) -> String {
    element
        .text()
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

fn part(element: ElementRef, css: &str) -> String {
    element
        .select(&select(css))
        .next()
        .map(words)
        .unwrap_or_default()
}

/// "8.00" as "08:00".
fn clock(text: &str) -> Option<String> {
    let (hours, minutes) = text.trim().split_once(['.', ':'])?;
    let time = chrono::NaiveTime::from_hms_opt(hours.parse().ok()?, minutes.parse().ok()?, 0)?;
    Some(time.format("%H:%M").to_string())
}

/// The lessons of the printable timetable: a row for each period, a column for
/// each day, several items in a cell for parallel groups.
fn lessons(page: &str) -> Vec<Lesson> {
    let page = Html::parse_document(page);
    let mut found = Vec::new();
    for row in page.select(&select("tbody tr")) {
        let period: u8 = part(row, "th")
            .trim_end_matches('.')
            .parse()
            .unwrap_or_default();
        for (weekday, cell) in row.select(&select("td")).enumerate().take(7) {
            for item in cell.select(&select("div.item")) {
                let time = part(item, ".time");
                let Some((start, end)) = time.split_once(['–', '-']) else {
                    continue;
                };
                let (Some(start), Some(end)) = (clock(start), clock(end)) else {
                    continue;
                };
                found.push(Lesson {
                    weekday: weekday as u8,
                    period,
                    start,
                    end,
                    name: part(item, ".name"),
                    teacher: part(item, ".teacher"),
                    room: part(item, ".room"),
                });
            }
        }
    }
    found
}

/// The current period's number and name from the timetable page.
fn period(page: &str) -> Option<(String, String)> {
    let page = Html::parse_document(page);
    let options = select("select[name=tpl] option");
    let chosen = page
        .select(&options)
        .find(|o| o.value().attr("selected").is_some())
        .or_else(|| page.select(&options).next())?;
    let value = chosen.value().attr("value")?;
    value
        .chars()
        .all(|c| c.is_ascii_digit())
        .then(|| (value.to_string(), words(chosen)))
}

/// The newest infolehed: title and address.
fn sheets(page: &str) -> Vec<(String, String)> {
    let page = Html::parse_document(page);
    let mut found: Vec<(String, String)> = Vec::new();
    for link in page.select(&select("a[href^='/infoleht/']")) {
        let (title, href) = (words(link), link.value().attr("href").unwrap_or_default());
        if !title.is_empty() && !found.iter().any(|f| f.1 == href) {
            found.push((title, href.to_string()));
        }
    }
    found
}

/// The text of one infoleht, a line for each paragraph.
fn article(page: &str) -> String {
    let page = Html::parse_document(page);
    let blocks = select(
        "article .field--name-body :is(p, h1, h2, h3, h4, li, tr), article .field--name-body > div",
    );
    let lines: Vec<String> = page
        .select(&blocks)
        .map(words)
        .filter(|l| !l.is_empty() && !l.starts_with("PDF-infoleht"))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        // A block inside another one says the same thing again.
        if out.last().is_none_or(|last| !last.contains(&line)) {
            out.push(line);
        }
    }
    out.join("\n").chars().take(20_000).collect()
}

fn cached<T: serde::de::DeserializeOwned + Default>(conn: &Connection, key: &str) -> (T, i64) {
    conn.query_row(
        "SELECT value, fetched FROM school_cache WHERE key = ?1",
        [key],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    )
    .ok()
    .and_then(|(v, at)| Some((serde_json::from_str(&v).ok()?, at)))
    .unwrap_or_default()
}

fn keep<T: Serialize>(db: &Db, key: &str, value: &T) -> std::result::Result<(), String> {
    let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
    db.lock()
        .execute(
            "INSERT OR REPLACE INTO school_cache VALUES (?1, ?2, unixepoch())",
            (key, text),
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

async fn page(url: &str) -> std::result::Result<String, String> {
    let (status, body) = download(url, 2_000_000).await?;
    if !status.is_success() {
        return Err(format!("{url}: {status}"));
    }
    Ok(body)
}

async fn timetable(db: &Db, class: &str) -> std::result::Result<(), String> {
    let (number, name) = period(&page(&format!("{SITE}/tunniplaan")).await?)
        .ok_or("no period on the timetable page")?;
    let found = lessons(
        &page(&format!(
            "{SITE}/tunniplaan/prindi?tpl={number}&klass={class}"
        ))
        .await?,
    );
    if found.is_empty() {
        return Err(format!("no lessons found for {class}"));
    }
    let table = Timetable {
        class: class.into(),
        period: name,
        lessons: found,
    };
    keep(db, "timetable", &table)
}

async fn infoleht(db: &Db) -> std::result::Result<(), String> {
    let list = sheets(&page(&format!("{SITE}/infolehed")).await?);
    if list.is_empty() {
        return Err("no infoleht on the school's page".into());
    }
    let (had, _): (Vec<Sheet>, _) = cached(&db.lock(), "infoleht");
    let mut sheets = Vec::new();
    for (title, href) in list.into_iter().take(3) {
        let url = format!("{SITE}{href}");
        // One already read does not change.
        let text = match had.iter().find(|s| s.url == url && !s.text.is_empty()) {
            Some(sheet) => sheet.text.clone(),
            None => article(&page(&url).await?),
        };
        sheets.push(Sheet { title, url, text });
    }
    keep(db, "infoleht", &sheets)
}

// Stuudium.

/// A browser's session: GET with the cookies, keeping the ones it renews.
struct Session {
    http: reqwest::Client,
    base: reqwest::Url,
    cookies: BTreeMap<String, String>,
}

/// Stuudium's cookies from whatever was pasted: a `Cookie:` header, or rows of
/// the browser's cookie table (name, value, domain, with tabs). All are kept: one
/// of them is what signs you back in, if you asked Stuudium for that.
pub fn cookies(text: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut add = |name: &str, value: &str| {
        let (name, value) = (name.trim(), value.trim().trim_matches('"'));
        let token = |c: char| c.is_ascii_graphic() && !"()<>@,;:\\\"/[]?={}".contains(c);
        // Visitor counters are nobody's business.
        if !name.is_empty()
            && name.chars().all(token)
            && !name.starts_with("_ga")
            && name != "_gid"
            && !value.is_empty()
            && value.len() <= 4000
            && value.chars().all(|c| c.is_ascii_graphic() && c != ';')
            && found.len() < 30
        {
            found.insert(name.to_string(), value.to_string());
        }
    };
    for line in text.lines().map(str::trim) {
        if line.contains('\t') {
            let mut cells = line.split('\t');
            let name = cells.next().unwrap_or_default();
            let value = cells.next().unwrap_or_default();
            // A domain column naming another site: not ours to keep.
            if cells
                .next()
                .is_none_or(|domain| domain.trim().ends_with("ope.ee"))
            {
                add(name, value);
            }
            continue;
        }
        let line = line
            .strip_prefix("Cookie:")
            .or_else(|| line.strip_prefix("cookie:"))
            .unwrap_or(line);
        for pair in line.split(';') {
            if let Some((name, value)) = pair.split_once('=') {
                add(name, value);
            }
        }
    }
    found
}

impl Session {
    fn new(base: &str, cookie: &str) -> std::result::Result<Session, String> {
        let http = reqwest::Client::builder()
            // Cookies must not follow a redirect to another site.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .user_agent("Mozilla/5.0 (X11; Linux) Trove")
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Session {
            http,
            base: reqwest::Url::parse(base).map_err(|e| e.to_string())?,
            cookies: cookies(cookie),
        })
    }

    fn header(&self) -> String {
        self.cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn take(&mut self, set_cookie: &str) {
        let pair = set_cookie.split(';').next().unwrap_or_default();
        let Some((name, value)) = pair.split_once('=') else {
            return;
        };
        let (name, value) = (name.trim(), value.trim());
        if value.is_empty() || value == "deleted" {
            self.cookies.remove(name);
        } else if self.cookies.len() < 40 {
            self.cookies.insert(name.into(), value.into());
        }
    }

    /// A page, or nothing if we ended up at the sign-in page.
    async fn fetch(
        &mut self,
        path: &str,
        xhr: bool,
    ) -> std::result::Result<Option<String>, String> {
        let mut url = self.base.join(path).map_err(|e| e.to_string())?;
        for _ in 0..8 {
            if url.origin() != self.base.origin() {
                return Err("Stuudium sent us elsewhere".into());
            }
            let mut request = self.http.get(url.clone()).header("cookie", self.header());
            if xhr {
                request = request
                    .header("x-requested-with", "XMLHttpRequest")
                    .header("accept", "application/json");
            }
            let response = request.send().await.map_err(|e| e.to_string())?;
            for value in response.headers().get_all("set-cookie") {
                self.take(value.to_str().unwrap_or_default());
            }
            if response.status().is_redirection() {
                let next = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or("redirect without a target")?;
                url = url.join(next).map_err(|e| e.to_string())?;
                continue;
            }
            if url.path().starts_with("/auth") || response.status() == StatusCode::UNAUTHORIZED {
                return Ok(None);
            }
            if !response.status().is_success() {
                return Err(format!("Stuudium said {}", response.status()));
            }
            return response.text().await.map(Some).map_err(|e| e.to_string());
        }
        Err("too many redirects".into())
    }

    /// A page, signing back in once if the session has run out.
    async fn get(&mut self, path: &str, xhr: bool) -> std::result::Result<String, String> {
        if let Some(page) = self.fetch(path, xhr).await? {
            return Ok(page);
        }
        // With the dead session out of the way, the sign-in page does what it
        // does for a browser that is to be signed in automatically.
        if self.cookies.remove(SESSION).is_some()
            && let Some(page) = self.fetch(path, xhr).await?
        {
            return Ok(page);
        }
        Err(SIGNED_OUT.into())
    }

    /// Whether it gets a new session without the old one, so that you know now,
    /// not when it runs out. Keeps what it had if not.
    async fn renews(&mut self) -> std::result::Result<bool, String> {
        let before = self.cookies.clone();
        if self.cookies.remove(SESSION).is_none() {
            return Ok(false);
        }
        let page = self.fetch("/", false).await?;
        let renewed = page.is_some_and(|p| student(&p).is_some());
        if !renewed {
            self.cookies = before;
        }
        Ok(renewed)
    }
}

/// The day a homework is due, written "14.9" on the lesson of `set`.
fn due(set: NaiveDate, text: &str) -> Option<NaiveDate> {
    let mut parts = text.trim().trim_end_matches('.').split('.');
    let (d, m) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let date = NaiveDate::from_ymd_opt(set.year(), m, d)?;
    if (set - date).num_days() > 180 {
        return NaiveDate::from_ymd_opt(set.year() + 1, m, d);
    }
    Some(date)
}

/// Homework and grades from the grades page: a row for each subject, a cell for
/// each lesson.
fn grades(page: &str) -> Stuudium {
    let page = Html::parse_document(page);
    let mut found = Stuudium::default();
    for row in page.select(&select("tr")) {
        // The rows of course grades name theirs without a link.
        let linked = part(row, "th a[href*='/subjects/student/']");
        let subject = match linked.is_empty() {
            true => part(row, "th"),
            false => linked,
        };
        if subject.is_empty() {
            continue;
        }
        for cell in row.select(&select("td")) {
            let lesson = cell
                .value()
                .classes()
                .find_map(|c| c.strip_prefix("lesson_"))
                .and_then(|d| NaiveDate::parse_from_str(d, "%Y%m%d").ok());
            // A course's overall grade belongs to no day.
            let overall = cell.value().classes().any(|c| c == "lesson_final");
            if lesson.is_none() && !overall {
                continue;
            }
            for task in cell.select(&select("span.lesson_homework")) {
                let Some(lesson) = lesson else { break };
                let by = part(task, "strong b");
                let label = part(task, "strong");
                let text = words(task);
                let text = text.strip_prefix(&label).unwrap_or(&text).trim();
                let Some(by) = due(lesson, &by) else { continue };
                let by = by.to_string();
                let again = found
                    .homework
                    .iter()
                    .any(|h| h.subject == subject && h.due == by && h.text == text);
                if !text.is_empty() && !again {
                    found.homework.push(Homework {
                        subject: subject.clone(),
                        due: by,
                        text: text.into(),
                    });
                }
            }
            for grade in cell.select(&select("span.grade")) {
                let value = part(grade, ".grade_active");
                if !value.is_empty() {
                    found.grades.push(Grade {
                        subject: subject.clone(),
                        day: lesson.map(|d| d.to_string()).unwrap_or_default(),
                        grade: value,
                        note: part(grade, ".grade_notes"),
                    });
                }
            }
        }
    }
    found.homework.sort_by(|a, b| a.due.cmp(&b.due));
    found.grades.sort_by(|a, b| b.day.cmp(&a.day));
    found.grades.truncate(60);
    found
}

fn student(page: &str) -> Option<String> {
    let page = Html::parse_document(page);
    page.select(&select("a[href^='/s/']")).find_map(|a| {
        let id: String = a.value().attr("href")?[3..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        (!id.is_empty()).then_some(id)
    })
}

/// One of Stuudium's posts or comments as a message. Each post is its own
/// conversation.
fn message(u: &Value, zone: chrono_tz::Tz) -> Option<inbox::New> {
    let text = |v: &Value| {
        let html = v.as_str().unwrap_or_default();
        words(Html::parse_fragment(html).root_element())
    };
    let id = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let post = id(&u["post_id"])?;
    let comment = id(&u["comment_id"]);
    let who = match comment {
        Some(_) => "comment_user_name",
        None => "user_name",
    };
    let name = |end: &str| text(&u[format!("{who}_{end}").as_str()]);
    let at = u["content_created_at"]
        .as_str()
        .or(u["created_at"].as_str())
        .and_then(|t| chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").ok())
        .and_then(|t| zone.from_local_datetime(&t).earliest());
    Some(inbox::New {
        app: "Stuudium".into(),
        sender: format!("{} {}", name("first"), name("last")).trim().into(),
        title: text(&u["title_formatted"]),
        text: text(&u["body_formatted"]),
        key: match &comment {
            Some(comment) => format!("stuudium:{post}:{comment}"),
            None => format!("stuudium:{post}"),
        },
        thread: format!("stuudium:{post}"),
        seen: u["post_is_read"] == true,
        at: at.map(|t| t.timestamp()),
    })
}

/// The unread and the latest messages. Listing them does not mark them read.
async fn messages(
    session: &mut Session,
    zone: chrono_tz::Tz,
) -> std::result::Result<Vec<inbox::New>, String> {
    let mut config = Value::Null;
    for attempt in 0..2 {
        let page = session.get("/suhtlus/", false).await?;
        config = Html::parse_document(&page)
            .select(&select("meta[name='suhtlus:config']"))
            .next()
            .and_then(|m| m.value().attr("content"))
            .and_then(|c| serde_json::from_str(c).ok())
            .ok_or("Stuudium's messages have changed")?;
        if config["authed"] == true {
            break;
        }
        if attempt == 0 {
            session.get("/suhtlus/api/auth", false).await?;
        }
    }
    let user = config["user"]["guid"]
        .as_str()
        .filter(|g| g.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .ok_or("not signed in to Stuudium's messages")?;
    let api = config["api_url"].as_str().unwrap_or("/suhtlus/api/");
    let mut found = Vec::new();
    // Unread first: that list has the new comments as well.
    for channel in ["a/unread", "a/inbox"] {
        let body = session
            .get(
                &format!("{api}channels/updates/{channel}?v=2020&uid={user}"),
                true,
            )
            .await?;
        let body: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let updates = body["updates"].as_array().into_iter().flatten().take(100);
        found.extend(updates.filter_map(|u| message(u, zone)));
    }
    Ok(found)
}

async fn stuudium(db: &Db, host: &str) -> std::result::Result<(), String> {
    let cookie = secret(&db.lock(), "stuudium.cookie");
    if cookie.is_empty() {
        return Ok(());
    }
    let mut session = Session::new(&format!("https://{host}"), &cookie)?;
    let result = async {
        let (known, _): (Option<bool>, _) = cached(&db.lock(), "renews");
        if known.is_none() {
            keep(db, "renews", &session.renews().await?)?;
        }
        let home = session.get("/", false).await?;
        let id = student(&home).ok_or("no student found: is the cookie still good?")?;
        let page = session.get(&format!("/grades/student/{id}"), false).await?;
        keep(db, "stuudium", &grades(&page))?;
        let zone = calendar::settings(&db.lock())
            .ok()
            .and_then(|s| s.zone.parse().ok())
            .unwrap_or(chrono_tz::Europe::Tallinn);
        let new = messages(&mut session, zone).await?;
        inbox::add(db, new).map_err(|_| "cannot keep the messages".to_string())?;
        Ok(())
    }
    .await;
    // The cookies are renewed as they are used. Signed out, the old ones stay:
    // it may have been Stuudium's moment of trouble, not the session's end.
    if !matches!(&result, Err(why) if why == SIGNED_OUT) {
        let _ = keep_secret(&db.lock(), "stuudium.cookie", &session.header());
    }
    result
}

/// Fetches what is configured and older than it may be.
async fn refresh(db: &Db, force: bool) {
    let settings: Settings = get_section(&db.lock());
    let cookie_set = !secret(&db.lock(), "stuudium.cookie").is_empty();
    if settings.class.is_empty() && !cookie_set {
        return;
    }
    let old = |key: &str, hours: i64| {
        let (_, at): (Value, i64) = cached(&db.lock(), key);
        force || chrono::Utc::now().timestamp() - at > hours * 3600
    };
    let mut errors: BTreeMap<&str, String> = BTreeMap::new();
    if !settings.class.is_empty() {
        let (table, _): (Timetable, _) = cached(&db.lock(), "timetable");
        if (old("timetable", 12) || table.class != settings.class)
            && let Err(why) = timetable(db, &settings.class).await
        {
            errors.insert("Timetable", why);
        }
        if old("infoleht", 6)
            && let Err(why) = infoleht(db).await
        {
            errors.insert("Infoleht", why);
        }
    }
    let host = match settings.stuudium.is_empty() {
        true => STUUDIUM,
        false => &settings.stuudium,
    };
    if cookie_set && let Err(why) = stuudium(db, host).await {
        errors.insert("Stuudium", why);
    }
    for (source, why) in &errors {
        crate::log::error("school", &format!("{source}: {why}"));
    }
    let _ = keep(db, "errors", &errors);
}

/// Keeps school fresh. It never returns.
pub async fn run(db: Db) {
    loop {
        refresh(&db, false).await;
        tokio::time::sleep(Duration::from_secs(1800)).await;
    }
}

/// The lessons of each school day from `from` to `to`, both included.
pub fn days(conn: &Connection, from: NaiveDate, to: NaiveDate) -> Vec<(NaiveDate, Lesson)> {
    let settings: Settings = get_section(conn);
    let (table, _): (Timetable, _) = cached(conn, "timetable");
    if settings.class.is_empty() || table.class != settings.class {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut date = from;
    while date <= to && out.len() < 2000 {
        let text = date.to_string();
        let free = settings.off.iter().any(|o| o.from <= text && text <= o.to);
        if !free {
            let weekday = date.weekday().num_days_from_monday() as u8;
            out.extend(
                table
                    .lessons
                    .iter()
                    .filter(|l| l.weekday == weekday && !settings.hidden.contains(&l.key()))
                    .map(|l| (date, l.clone())),
            );
        }
        let Some(next) = date.succ_opt() else { break };
        date = next;
    }
    out
}

/// What a model or the front page is told about school.
/// What went wrong the last time, by source.
pub fn errors(conn: &Connection) -> BTreeMap<String, String> {
    cached(conn, "errors").0
}

pub fn summary(conn: &Connection) -> Value {
    let settings: Settings = get_section(conn);
    let today = calendar::now(conn).date();
    let until = today.checked_add_days(Days::new(14)).unwrap_or(today);
    let lessons: Vec<Value> = days(conn, today, until)
        .into_iter()
        .map(|(d, l)| {
            json!({ "day": d.to_string(), "start": l.start, "end": l.end,
                "lesson": l.name, "teacher": l.teacher, "room": l.room })
        })
        .collect();
    let (sheets, _): (Vec<Sheet>, _) = cached(conn, "infoleht");
    let (stuudium, _): (Stuudium, _) = cached(conn, "stuudium");
    let homework: Vec<&Homework> = stuudium
        .homework
        .iter()
        .filter(|h| h.due >= today.to_string())
        .collect();
    let off = settings
        .off
        .iter()
        .find(|o| o.to >= today.to_string())
        .map(|o| json!(o));
    json!({ "class": settings.class, "lessons_next_two_weeks": lessons,
        "next_days_off": off, "latest_infoleht": sheets.first(),
        "homework": homework, "recent_grades": stuudium.grades.iter().take(10).collect::<Vec<_>>() })
}

fn show_all(conn: &Connection) -> Value {
    let settings: Settings = get_section(conn);
    let (table, at): (Timetable, _) = cached(conn, "timetable");
    let (sheets, _): (Vec<Sheet>, _) = cached(conn, "infoleht");
    let (stuudium, stuudium_at): (Stuudium, _) = cached(conn, "stuudium");
    let (errors, _): (BTreeMap<String, String>, _) = cached(conn, "errors");
    let current = table.class == settings.class;
    let today = calendar::now(conn).date().to_string();
    json!({
        "settings": settings,
        "timetable": if current { json!(table) } else { Value::Null },
        "fetched": at,
        "infoleht": sheets,
        "stuudium": { "fetched": stuudium_at, "grades": stuudium.grades,
            "homework": stuudium.homework.iter().filter(|h| h.due >= today).collect::<Vec<_>>() },
        "cookie_set": !secret(conn, "stuudium.cookie").is_empty(),
        "renews": cached::<Option<bool>>(conn, "renews").0,
        "errors": errors,
    })
}

async fn show(State(db): State<Db>) -> Json<Value> {
    Json(show_all(&db.lock()))
}

async fn now(State(db): State<Db>) -> Json<Value> {
    refresh(&db, true).await;
    Json(show_all(&db.lock()))
}

#[derive(Deserialize)]
struct Range {
    from: String,
    to: String,
}

async fn events(State(db): State<Db>, Query(range): Query<Range>) -> Result<Json<Vec<Value>>> {
    let (Some(from), Some(to)) = (day(&range.from), day(&range.to)) else {
        return Err(Error::Bad("from and to are days".into()));
    };
    if (to - from).num_days() > 62 {
        return Err(Error::Bad("at most two months at once".into()));
    }
    let conn = db.lock();
    let settings: Settings = get_section(&conn);
    if !settings.in_calendar {
        return Ok(Json(Vec::new()));
    }
    Ok(Json(
        days(&conn, from, to)
            .into_iter()
            .map(|(date, l)| {
                let title = match l.room.is_empty() {
                    true => l.name.clone(),
                    false => format!("{} · {}", l.name, l.room),
                };
                json!({ "id": format!("{date}-{}-{}", l.period, l.key()), "title": title,
                    "day": date.to_string(), "start": l.start, "end": l.end,
                    "teacher": l.teacher })
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cookie {
    cookie: String,
}

async fn sign_in(State(db): State<Db>, Json(c): Json<Cookie>) -> Result<StatusCode> {
    let found = cookies(&c.cookie);
    let signs_in = found.contains_key(SESSION) || found.contains_key("__stclid");
    if !c.cookie.trim().is_empty() && !signs_in {
        return Err(Error::Bad(
            "there is no _stdmss or __stclid cookie in that".into(),
        ));
    }
    let kept = found
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    let conn = db.lock();
    keep_secret(&conn, "stuudium.cookie", &kept)?;
    conn.execute(
        "DELETE FROM school_cache WHERE key IN ('stuudium', 'errors', 'renews')",
        [],
    )?;
    Ok(StatusCode::NO_CONTENT)
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/school", get(show))
        .route("/api/school/refresh", post(now))
        .route("/api/school/events", get(events))
        .route("/api/school/stuudium", put(sign_in))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timetable_cells() {
        let page = r#"<table><thead><tr><th></th><th>E</th></tr></thead><tbody><tr>
            <th scope="row">1.</th><td><div class="item"><span class="time">8.00–9.15</span>
            <span class="name">Math</span><span class="teacher">A. B</span><span class="room">220</span></div>
            <div class="item"><span class="time">8.15–9.30</span><span class="name">Music</span></div></td>
            <td></td></tr></tbody></table>"#;
        let found = lessons(page);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].start, "08:00");
        assert_eq!(found[0].key(), "Math|A. B");
        assert_eq!((found[1].weekday, found[1].room.as_str()), (0, ""));
    }

    #[test]
    fn homework_and_grades() {
        let page = r#"<table><tr><th><a href="/subjects/student/1">Keemia</a></th>
            <td class="x lesson_20261214"><span class="lesson_homework"><strong>Kodus <b>11.1.</b></strong> Ex 3</span>
            <span class="grade"><span class="grade_active">5</span></span></td>
            </tr><tr><th><span>Muusika</span></th>
            <td class="summary lesson_final"><span class="grade"><span class="grade_active">4</span></span></td></tr></table>"#;
        let found = grades(page);
        assert_eq!(found.homework[0].due, "2027-01-11");
        assert_eq!(found.homework[0].text, "Ex 3");
        assert_eq!(found.grades[0].grade, "5");
        // The course grade has no day and comes after the dated ones.
        assert_eq!(found.grades[1].grade, "4");
        assert!(found.grades[1].day.is_empty());
        assert_eq!(found.grades[1].subject, "Muusika");
    }

    #[test]
    fn a_post_and_a_comment_on_it() {
        let zone = chrono_tz::Europe::Tallinn;
        let mut post = serde_json::json!({ "post_id": "7", "comment_id": null,
            "title_formatted": "Trip", "body_formatted": "<p>Bring <b>boots</b></p>",
            "user_name_first": "Mari", "user_name_last": "Tamm", "post_is_read": true,
            "created_at": "2027-01-04 10:00:00", "content_created_at": "2027-01-04 10:00:00" });
        let m = message(&post, zone).unwrap();
        assert_eq!(
            (m.sender.as_str(), m.text.as_str()),
            ("Mari Tamm", "Bring boots")
        );
        assert_eq!((m.thread.as_str(), m.seen), ("stuudium:7", true));
        // Estonian winter time is two hours ahead.
        assert_eq!(m.at, Some(1_799_049_600));
        post["comment_id"] = 3.into();
        post["comment_user_name_first"] = "Jaan".into();
        post["post_is_read"] = false.into();
        let c = message(&post, zone).unwrap();
        assert_eq!(
            (c.sender.as_str(), c.key.as_str()),
            ("Jaan", "stuudium:7:3")
        );
        assert_eq!((c.thread.as_str(), c.seen), ("stuudium:7", false));
    }

    #[test]
    fn pasted_cookies() {
        let found = cookies("Cookie: a=1; _stdmss=abc; __stclid=d%3D; z=2");
        assert_eq!(found["_stdmss"], "abc");
        assert_eq!(found["__stclid"], "d%3D");
        // Every cookie is kept, counters aside.
        assert_eq!((found["a"].as_str(), found["z"].as_str()), ("1", "2"));
        assert!(cookies("Cookie: _ga=1.2; _gid=3").is_empty());
        let rows =
            "_stdmss\tqq\t.ope.ee\t/\nkeep\tme\thtg.ope.ee\t/auth/\nother\tno\t.example.com\t/";
        assert_eq!(
            cookies(rows).keys().collect::<Vec<_>>(),
            ["_stdmss", "keep"]
        );
        assert!(cookies("nothing here").is_empty());
    }

    /// A stand-in for Stuudium: the session "live" is signed in, and the sign-in
    /// page gives that session to whoever has the automatic sign-in cookie.
    async fn pretend() -> String {
        use axum::http::{HeaderMap, header};
        use axum::response::{IntoResponse, Response};

        fn has(headers: &HeaderMap, cookie: &str) -> bool {
            headers
                .get(header::COOKIE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|all| all.split("; ").any(|c| c == cookie))
        }
        let to = |place: &'static str| (StatusCode::FOUND, [(header::LOCATION, place)]);
        let home = move |headers: HeaderMap| async move {
            match has(&headers, "_stdmss=live") {
                true => r#"<a href="/s/42">me</a>"#.into_response(),
                false => to("/auth/").into_response(),
            }
        };
        let auth = move |headers: HeaderMap| async move {
            let session = headers
                .get(header::COOKIE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|all| all.contains("_stdmss="));
            let signed_in: Response = match !session && has(&headers, "auto=yes") {
                true => ([(header::SET_COOKIE, "_stdmss=live; path=/")], to("/")).into_response(),
                false => "sign in".into_response(),
            };
            signed_in
        };
        let app = Router::new()
            .route("/", get(home))
            .route("/auth/", get(auth));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        address
    }

    #[tokio::test]
    async fn signs_back_in_on_its_own() {
        let site = pretend().await;
        let mut session = Session::new(&site, "_stdmss=stale; auto=yes").unwrap();
        assert!(session.get("/", false).await.unwrap().contains("/s/42"));
        assert_eq!(session.cookies["_stdmss"], "live");
        assert!(session.renews().await.unwrap());

        // Without the automatic cookie there is nothing to sign in with.
        let mut session = Session::new(&site, "_stdmss=stale").unwrap();
        assert_eq!(session.get("/", false).await.unwrap_err(), SIGNED_OUT);
        let mut session = Session::new(&site, "_stdmss=live").unwrap();
        assert!(!session.renews().await.unwrap());
        assert_eq!(session.cookies["_stdmss"], "live");
    }
}
