//! School: the class timetable and the infoleht from the Hugo Treffner
//! Gymnasium's public pages, and homework and messages from Stuudium.
//!
//! Stuudium has no API for personal use, so its pages are read as your browser
//! would, with your browser's cookies: its add-on (`addon.rs`) hands them over, or
//! you paste them in. They are sent only to *.ope.ee. Every other way in wants you
//! there, for a PIN or a check for robots, so Trove never tries: it renews its
//! session the way the browser does, with "log me in automatically".
pub mod exams;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::TimeZone as _;
use chrono::{Datelike, Days, NaiveDate};
use rusqlite::{Connection, OptionalExtension};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::ai::{Choice, download};
use crate::changes::{self, Day};
use crate::error::{Error, Result};
use crate::prefs::{Section, get_section, keep_secret, secret};
use crate::store::{Db, Module};
use crate::{addon, auth, calendar, day, inbox};

const SITE: &str = "https://www.htg.tartu.ee";
/// The school's Stuudium, when no other is given.
const STUUDIUM: &str = "htg.ope.ee";
/// The cookie that lasts one sign-in.
const SESSION: &str = "_stdmss";
const SIGNED_OUT: &str = "Stuudium signed Trove out";
/// The browser that handed them over may not be yours alone.
const SOMEBODY_ELSE: &str = "Stuudium in your browser belongs to somebody else now";

// The previous parser could also flatten grade markup into a homework
// heading. Keep that page intact and local, and fetch homework afresh.
const KEEP_LEGACY_GRADES: &str = "UPDATE school_cache SET key='legacy_stuudium'
        WHERE key='stuudium' AND CASE WHEN json_valid(value)
            THEN json_type(value, '$.grades')='array' END";

pub const MODULE: Module = Module {
    name: "school",
    // What was fetched can be fetched again: not exported.
    migrations: &[
        "CREATE TABLE school_cache (
        key TEXT PRIMARY KEY, value TEXT NOT NULL, fetched INTEGER NOT NULL)",
        // Your own word on what concerns you: this one cannot be fetched again.
        "CREATE TABLE school_choices (mark TEXT PRIMARY KEY, shown INTEGER NOT NULL)",
        // Which task each homework became, so that one you delete stays gone.
        "CREATE TABLE school_tasks (
            subject TEXT NOT NULL, due TEXT NOT NULL, text TEXT NOT NULL,
            todo INTEGER NOT NULL, PRIMARY KEY (subject, due, text))",
        "CREATE TABLE school_edits (id TEXT PRIMARY KEY, day TEXT NOT NULL, change TEXT NOT NULL)",
        // SQLite can reuse a deleted task's number.
        "ALTER TABLE school_tasks ADD COLUMN assigned TEXT NOT NULL DEFAULT '';
         UPDATE school_tasks SET todo=0 WHERE todo NOT IN (SELECT id FROM todos);
         CREATE TRIGGER forget_school_task AFTER DELETE ON todos BEGIN
             UPDATE school_tasks SET todo=0 WHERE todo=old.id;
         END",
        KEEP_LEGACY_GRADES,
    ],
    tables: &["school_choices", "school_tasks", "school_edits"],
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
    /// Who picks what concerns you from the calendar and infoleht; empty shows
    /// the whole calendar and takes nothing from the infoleht.
    pub model: Choice,
    /// Choirs, teams, courses: what you are in beside your class.
    pub mine: String,
    /// New homework from Stuudium becomes a task.
    pub homework_tasks: bool,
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
            model: Choice::default(),
            mine: String::new(),
            homework_tasks: true,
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
        self.model.check()?;
        if self.mine.len() > 500 {
            return Err("say what you take part in more shortly".into());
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

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Lesson {
    /// 0 is Monday.
    pub weekday: u8,
    pub period: u8,
    pub start: String,
    pub end: String,
    pub name: String,
    pub exam: bool,
    pub teacher: String,
    pub room: String,
}

impl Lesson {
    pub fn key(&self) -> String {
        format!("{}|{}", self.name, self.teacher)
    }

    pub fn label(&self) -> String {
        if self.exam {
            format!("Exam · {}", self.name)
        } else {
            self.name.clone()
        }
    }

    /// The lesson and where it is.
    pub fn title(&self) -> String {
        match self.room.is_empty() {
            true => self.label(),
            false => format!("{} · {}", self.label(), self.room),
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Timetable {
    pub class: String,
    pub period: String,
    pub lessons: Vec<Lesson>,
    /// What it was before the school last changed it within a period, and when
    /// that was noticed.
    #[serde(default)]
    pub before: Vec<Lesson>,
    #[serde(default)]
    pub changed: i64,
}

/// For this long a change of the timetable itself is pointed out.
const NEWS: i64 = 7 * 86_400;

impl Timetable {
    /// This one, just fetched, knowing what it takes the place of.
    fn after(mut self, old: Timetable, now: i64) -> Timetable {
        if old.class != self.class || old.period != self.period || old.lessons.is_empty() {
            return self;
        }
        let recent = now - old.changed < NEWS;
        // Two changes within days are one: what counts is how it was at first.
        let was = match recent {
            true => old.before,
            false => Vec::new(),
        };
        if old.lessons == self.lessons {
            (self.before, self.changed) = (was, if recent { old.changed } else { 0 });
        } else if was != self.lessons {
            self.before = if was.is_empty() { old.lessons } else { was };
            self.changed = now;
        }
        self
    }

    /// The lessons that are not as they were: weekday, period, before and now.
    fn news(&self, hidden: &[String]) -> Vec<Value> {
        let at = |lessons: &[Lesson], slot: (u8, u8)| -> Vec<String> {
            let there = |l: &&Lesson| (l.weekday, l.period) == slot && !hidden.contains(&l.key());
            lessons
                .iter()
                .filter(there)
                .map(|l| {
                    let mut title = l.title();
                    if !l.teacher.is_empty() {
                        title.push_str(&format!(" · {}", l.teacher));
                    }
                    if !l.start.is_empty() {
                        title.push_str(&format!(" · {}–{}", l.start, l.end));
                    }
                    title
                })
                .collect()
        };
        if self.before.is_empty() {
            return Vec::new();
        }
        let slots: BTreeSet<(u8, u8)> = self
            .before
            .iter()
            .chain(&self.lessons)
            .map(|l| (l.weekday, l.period))
            .collect();
        slots
            .into_iter()
            .map(|slot| (slot, at(&self.before, slot), at(&self.lessons, slot)))
            .filter(|(_, was, now)| was != now)
            .map(|((weekday, period), was, now)| {
                json!({ "weekday": weekday, "period": period,
                    "was": was.join(" / "), "now": now.join(" / ") })
            })
            .collect()
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Sheet {
    pub title: String,
    pub url: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Homework {
    // Match old automatic tasks once, without caching or exposing the
    // contents of any grade spans nested in the original assignment.
    #[serde(skip)]
    previous: Option<(String, String)>,
    #[serde(default)]
    assigned: String,
    pub subject: String,
    pub due: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Stuudium {
    pub homework: Vec<Homework>,
}

pub(crate) fn select(css: &str) -> Selector {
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
pub(crate) fn clock(text: &str) -> Option<String> {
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
                    exam: false,
                    teacher: part(item, ".teacher"),
                    room: part(item, ".room"),
                });
            }
        }
    }
    found
}

/// The selected template first, then any others on the timetable page.
fn periods(page: &str) -> Vec<(String, String)> {
    let page = Html::parse_document(page);
    let options = select("select[name=tpl] option");
    let mut all = Vec::new();
    for option in page.select(&options) {
        let Some(id) = option.value().attr("value") else {
            continue;
        };
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
            let item = (id.to_string(), words(option));
            if option.value().attr("selected").is_some() {
                all.insert(0, item);
            } else {
                all.push(item);
            }
        }
    }
    all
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

/// Weeks of assessments replace ordinary lessons.
/// The last year's classes have a fourth period of their own.
fn assessments(page: &str, class: &str) -> Vec<Off> {
    let page = Html::parse_document(page);
    let text = page
        .select(&select("article .field--name-body"))
        .map(words)
        .collect::<String>();
    let digits = |t: &str| -> Vec<u32> {
        t.split(|c: char| !c.is_ascii_digit())
            .filter_map(|n| n.parse().ok())
            .collect()
    };
    // "2026/2027 õa."
    let Some(year) = text.find('/').and_then(|i| {
        let year: i32 = text.get(i.checked_sub(4)?..i)?.parse().ok()?;
        (2020..2100).contains(&year).then_some(year)
    }) else {
        return Vec::new();
    };
    let last = class.starts_with("12");
    let mut found = Vec::new();
    for (i, mark) in text.match_indices("Arvestused:") {
        // "15.–22.04." or "28.09.–02.10."
        let span: String = text[i + mark.len()..]
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit() || ".–- ".contains(*c))
            .collect();
        let (from, to) = match digits(&span)[..] {
            [from, to, month] => ((from, month), (to, month)),
            [from, first, to, second, ..] => ((from, first), (to, second)),
            _ => continue,
        };
        let date = |(day, month): (u32, u32)| {
            NaiveDate::from_ymd_opt(if month >= 8 { year } else { year + 1 }, month, day)
        };
        let (Some(from), Some(to)) = (date(from), date(to)) else {
            continue;
        };
        // For whom: what stands last before it.
        let before = &text[..i];
        let whom = |mark: &str| before.rfind(mark);
        let (lower, upper) = (whom("11. kl"), whom("12. kl"));
        let period = before.rfind("periood");
        let others = match last {
            true => {
                lower > upper && lower > period || before[period.unwrap_or(0)..].contains("(10.")
            }
            false => upper > lower && upper > period,
        };
        if !others && from <= to {
            found.push(Off {
                from: from.to_string(),
                to: to.to_string(),
                name: "Assessments".into(),
            });
        }
    }
    found
}

async fn infoleht(db: &Db) -> std::result::Result<(), String> {
    let list = sheets(&page(&format!("{SITE}/infolehed")).await?);
    if list.is_empty() {
        return Err("no infoleht on the school's page".into());
    }
    let mut sheets = Vec::new();
    let mut changed = Vec::new();
    let mut notices = exams::notices(&db.lock());
    // All are read again every time: the school adds to one during its week.
    for (title, href) in list.into_iter().take(3) {
        let url = format!("{SITE}{href}");
        let page = page(&url).await?;
        if let Some(written) = written_on(&href) {
            changed.push(changes::read(&page, written));
            notices.insert(written.to_string(), changes::exams::read(&page, written));
        }
        let text = article(&page);
        sheets.push(Sheet { title, url, text });
    }
    // A correction still applies after its issue leaves the front page.
    while notices.len() > 40 {
        notices.pop_first();
    }
    keep(db, "exam_notices", &notices)?;
    keep(db, "changes", &changed)?;
    keep(db, "infoleht", &sheets)
}

/// The date is embedded in the sheet's address.
fn written_on(href: &str) -> Option<NaiveDate> {
    href.split('-')
        .filter(|p| p.len() == 8)
        .find_map(|p| NaiveDate::parse_from_str(p, "%d%m%Y").ok())
}

async fn school_year(db: &Db, class: &str) -> std::result::Result<(), String> {
    let found = assessments(&page(&format!("{SITE}/aastajaotus")).await?, class);
    if found.is_empty() {
        return Err("no assessment weeks on the school's page".into());
    }
    keep(db, &format!("assessments:{class}"), &found)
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

// Keep grade markup out of subjects and homework, even if a grade span
// appears inside a heading or a homework block.
fn homework_words(element: ElementRef, ignored: &Selector) -> String {
    element
        .descendants()
        .filter_map(|node| {
            let text = node.value().as_text()?;
            let in_grade = node
                .ancestors()
                .filter_map(ElementRef::wrap)
                .take_while(|parent| *parent != element)
                .any(|parent| ignored.matches(&parent));
            (!in_grade).then_some(text)
        })
        .flat_map(|text| text.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Homework from the shared Stuudium page, with a row per subject
/// and a cell per lesson.
fn parse_homework(html: &str) -> Stuudium {
    let page = Html::parse_document(html);
    let mut found = Stuudium::default();
    let ignored = select(".grade, .grade_active, .grade_notes");
    let read = |element: ElementRef, css| {
        element
            .select(&select(css))
            .find(|child| {
                !std::iter::once(*child)
                    .chain(child.ancestors().filter_map(ElementRef::wrap))
                    .take_while(|parent| *parent != element)
                    .any(|parent| ignored.matches(&parent))
            })
            .map(|child| homework_words(child, &ignored))
            .unwrap_or_default()
    };
    for row in page.select(&select("tr")) {
        let linked = read(row, "th a[href*='/subjects/student/']");
        let subject = match linked.is_empty() {
            true => read(row, "th"),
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
            let Some(lesson) = lesson else { continue };
            for task in cell.select(&select("span.lesson_homework")) {
                let by = read(task, "strong b");
                let label = read(task, "strong");
                let text = homework_words(task, &ignored);
                let text = text.strip_prefix(&label).unwrap_or(&text).trim();
                let Some(by) = due(lesson, &by) else { continue };
                let by = by.to_string();
                let again = found.homework.iter().any(|h| {
                    subject_name(&h.subject) == subject_name(&subject)
                        && h.due == by
                        && wording(&h.text) == wording(text)
                });
                if real_work(text) && !again {
                    let previous = if task.select(&ignored).next().is_some()
                        || row
                            .select(&select("th"))
                            .any(|th| th.select(&ignored).next().is_some())
                    {
                        let linked = part(row, "th a[href*='/subjects/student/']");
                        let heading = if linked.is_empty() {
                            part(row, "th")
                        } else {
                            linked
                        };
                        let flat = words(task);
                        let old = flat
                            .strip_prefix(&part(task, "strong"))
                            .unwrap_or(&flat)
                            .trim();
                        (heading != subject || old != text).then(|| (heading, old.to_owned()))
                    } else {
                        None
                    };
                    found.homework.push(Homework {
                        previous,
                        assigned: lesson.to_string(),
                        subject: subject.clone(),
                        due: by,
                        text: text.into(),
                    });
                }
            }
        }
    }
    found.homework.sort_by(|a, b| a.due.cmp(&b.due));
    found
}

fn wording(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '!'])
        .to_lowercase()
}

fn real_work(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
        && !matches!(
            wording(text).as_str(),
            "puudub"
                | "pole"
                | "ei ole"
                | "kodutöö puudub"
                | "kodust tööd ei ole"
                | "none"
                | "no homework"
        )
}

fn subject_name(subject: &str) -> String {
    let lower = wording(subject);
    if lower.contains("rühm") || lower.contains("grupp") || lower.contains("group") {
        return lower
            .split(['(', '[', ','])
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
    }
    lower
}

impl Homework {
    fn title(&self) -> String {
        let title = format!("{}: {}", self.subject, self.text);
        if title.chars().count() <= 72 {
            return title;
        }
        let short: String = title.chars().take(71).collect();
        let short = short.rsplit_once(' ').map_or(&short[..], |(words, _)| {
            if words.chars().count() > 40 {
                words
            } else {
                &short
            }
        });
        format!("{short}…")
    }

    fn notes(&self) -> &str {
        if self.title().ends_with('…') {
            &self.text
        } else {
            ""
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.due == other.due
            && subject_name(&self.subject) == subject_name(&other.subject)
            && wording(&self.text) == wording(&other.text)
    }

    fn previous_page(&self) -> Option<Homework> {
        let (subject, text) = self.previous.as_ref()?;
        Some(Homework {
            subject: subject.clone(),
            text: text.clone(),
            due: self.due.clone(),
            assigned: self.assigned.clone(),
            previous: None,
        })
    }

    // Prefer the lesson on which the work was set. Older links only have a due day.
    fn follows(&self, old: &Self) -> bool {
        if subject_name(&self.subject) != subject_name(&old.subject) {
            return false;
        }
        if !self.assigned.is_empty() && !old.assigned.is_empty() {
            return self.assigned == old.assigned;
        }
        self.due == old.due
            || wording(&self.text) == wording(&old.text)
                && day(&self.due)
                    .zip(day(&old.due))
                    .is_some_and(|(a, b)| (a - b).num_days().abs() <= 21)
    }
}

#[cfg(test)]
fn homework_tasks(db: &Db, homework: &[Homework], today: &str) -> Result<()> {
    sync_work(db, homework, today, None, true)
}

fn sync_work(
    db: &Db,
    homework: &[Homework],
    today: &str,
    only: Option<&Homework>,
    auto: bool,
) -> Result<()> {
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    let mut links = tx
        .prepare("SELECT subject,due,text,assigned,todo FROM school_tasks")?
        .query_map([], |r| {
            Ok((
                Homework {
                    previous: None,
                    subject: r.get(0)?,
                    due: r.get(1)?,
                    text: r.get(2)?,
                    assigned: r.get(3)?,
                },
                r.get::<_, i64>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let earlier: Vec<_> = homework
        .iter()
        .filter_map(Homework::previous_page)
        .collect();
    let on_page = |old: &Homework| homework.iter().chain(&earlier).any(|h| h.same(old));
    let mut handled: Vec<&Homework> = Vec::new();
    for work in homework.iter().filter(|w| {
        w.due.as_str() >= today && real_work(&w.text) && only.is_none_or(|one| one.same(w))
    }) {
        if handled.iter().any(|w| w.same(work)) {
            continue;
        }
        handled.push(work);
        let exact = links.iter().position(|(old, _)| {
            old.subject == work.subject && old.due == work.due && old.text == work.text
        });
        let previous = work.previous_page().and_then(|from_page| {
            let matches = links.iter().enumerate().filter(|(_, (old, _))| {
                from_page.follows(old) && !homework.iter().any(|h| h.same(old))
            });
            if let Some((i, _)) = matches.clone().find(|(_, (old, _))| from_page.same(old)) {
                return Some(i);
            }
            // Deadlines can move for just one of several assignments in a lesson.
            // Reserve every unchanged link, including the old form of a sibling.
            let mut candidates = matches.filter(|(_, (old, _))| !on_page(old));
            let mut text = candidates
                .clone()
                .filter(|(_, (old, _))| wording(&from_page.text) == wording(&old.text));
            if let Some((i, _)) = text.next() {
                return text.next().is_none().then_some(i);
            }
            let (i, _) = candidates.next()?;
            candidates.next().is_none().then_some(i)
        });
        if !auto && (previous.is_none() || exact.is_some()) {
            continue;
        }
        let same = exact
            .or(previous)
            .or_else(|| links.iter().position(|(old, _)| work.same(old)));
        // Two separate exercises can share a deadline. Only move a unique match.
        let matched = same.or_else(|| {
            let mut candidates = links
                .iter()
                .enumerate()
                .filter(|(_, (old, _))| work.follows(old) && !on_page(old));
            let (i, _) = candidates.next()?;
            candidates.next().is_none().then_some(i)
        });
        let title = work.title();
        let todo = if let Some(i) = matched {
            let (old, id) = &links[i];
            if exact.is_some() && !old.assigned.is_empty() && old.assigned == work.assigned {
                continue;
            }
            let id = *id;
            let legacy: String = format!("{}: {}", old.subject, old.text)
                .chars()
                .take(200)
                .collect();
            // Leave edits by the pupil, completed tasks and deletions alone.
            tx.execute(
                "UPDATE todos SET
                title=CASE WHEN title IN (?1,?2) THEN ?3 ELSE title END,
                due=CASE WHEN due=?4 THEN ?5 ELSE due END,
                notes=CASE WHEN notes='' OR notes=?6 THEN ?7 ELSE notes END
                WHERE id=?8 AND done_at='' AND list='school'",
                (
                    &legacy,
                    old.title(),
                    &title,
                    &old.due,
                    &work.due,
                    &old.text,
                    work.notes(),
                    id,
                ),
            )?;
            tx.execute(
                "DELETE FROM school_tasks WHERE subject=?1 AND due=?2 AND text=?3",
                (&old.subject, &old.due, &old.text),
            )?;
            links.swap_remove(i);
            id
        } else {
            let by_hand = tx
                .query_row(
                    "SELECT id FROM todos WHERE title=?1 AND due=?2 AND notes=?3 LIMIT 1",
                    (&title, &work.due, work.notes()),
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = by_hand {
                id
            } else {
                tx.execute(
                    "INSERT INTO todos(title,due,list,notes) VALUES(?1,?2,'school',?3)",
                    (&title, &work.due, work.notes()),
                )?;
                tx.last_insert_rowid()
            }
        };
        tx.execute(
            "INSERT INTO school_tasks(subject,due,text,todo,assigned) VALUES(?1,?2,?3,?4,?5)",
            (&work.subject, &work.due, &work.text, todo, &work.assigned),
        )?;
    }
    tx.commit()?;
    Ok(())
}

async fn add_work(State(db): State<Db>, Json(work): Json<Homework>) -> Result<StatusCode> {
    let (marks, _): (Stuudium, _) = cached(&db.lock(), "stuudium");
    if !marks.homework.iter().any(|w| w.same(&work)) {
        return Err(Error::Bad("Refresh the homework first".into()));
    }
    sync_work(&db, &marks.homework, "", Some(&work), true)?;
    Ok(StatusCode::NO_CONTENT)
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
fn message(u: &Value, me: &Me, zone: chrono_tz::Tz) -> Option<inbox::New> {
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
        Some(_) => "comment_user",
        None => "user",
    };
    let name = |end: &str| text(&u[format!("{who}_name_{end}").as_str()]);
    // The school and a number there, as in "htg-123".
    let guid = id(&u[format!("{who}_id").as_str()])
        .zip(u[format!("{who}_client").as_str()].as_str())
        .map(|(number, school)| format!("{school}-{number}"));
    // A post's entry in the list carries the time of its latest activity as the
    // content's: the post itself goes by when it was made.
    let fields = match comment {
        Some(_) => ["content_created_at", "created_at"],
        None => ["created_at", "content_created_at"],
    };
    let at = fields
        .iter()
        .find_map(|field| u[*field].as_str())
        .and_then(|t| chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").ok())
        .and_then(|t| zone.from_local_datetime(&t).earliest());
    let sender = format!("{} {}", name("first"), name("last"))
        .trim()
        .to_string();
    Some(inbox::New {
        app: "Stuudium".into(),
        mine: guid.is_some_and(|g| g == me.guid) || (!sender.is_empty() && sender == me.name),
        sender,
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

fn words_of(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Your own name as Stuudium has it, so that a model does not take you for
/// somebody else. Empty if it is not known.
pub fn own_name(conn: &Connection) -> String {
    secret(conn, "stuudium.name")
}

/// Who you are on Stuudium, to tell what you wrote yourself.
struct Me {
    guid: String,
    name: String,
}

/// The HTML in an answer, which may come wrapped in JSON.
fn page_html(body: String) -> String {
    // Whatever the wrapping calls it, it is the text that has the replies.
    fn found(value: &Value) -> Option<&str> {
        match value {
            Value::String(text) => text.contains("data-comment-id").then_some(text),
            Value::Array(list) => list.iter().find_map(found),
            Value::Object(map) => map.values().find_map(found),
            _ => None,
        }
    }
    match serde_json::from_str::<Value>(&body) {
        Ok(wrapped) => found(&wrapped).unwrap_or_default().into(),
        Err(_) => body,
    }
}

/// When a reply was written: the first time given in full in any attribute, as
/// in `data-…="readableDateFromDatetime|2026-12-11 13:39:34"`.
fn written(reply: ElementRef, zone: chrono_tz::Tz) -> Option<i64> {
    let inside = reply.descendants().filter_map(ElementRef::wrap);
    let time = inside
        .flat_map(|e| e.value().attrs().map(|(_, value)| value))
        .find_map(|value| {
            let value = value.rsplit('|').next()?.get(..16)?.replace('T', " ");
            chrono::NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M").ok()
        })?;
    zone.from_local_datetime(&time)
        .earliest()
        .map(|t| t.timestamp())
}

/// The replies on a post's page, as its web view shows them. One whose time is
/// not written there takes the post's, so the order stays and nothing old
/// jumps to the top.
fn replies(page: &str, post: &inbox::New, me: &Me, zone: chrono_tz::Tz) -> Vec<inbox::New> {
    let page = Html::parse_document(page);
    let author = select("[data-suhtlus-user-card]");
    let mut found = Vec::new();
    for (n, reply) in page
        .select(&select(".post-comment[data-comment-id]"))
        .enumerate()
    {
        let id = reply.value().attr("data-comment-id").unwrap_or_default();
        // The body alone; around it are the name and the date.
        let mut text = part(reply, ".comment-body");
        if text.is_empty() {
            text = part(reply, ".post-comment-content");
        }
        if id.is_empty() || text.is_empty() {
            continue;
        }
        let by = reply.select(&author).next();
        let card = by.and_then(|a| a.value().attr("data-suhtlus-user-card"));
        let name = by.map(words).unwrap_or_default();
        let mine = card
            .is_some_and(|c| !me.guid.is_empty() && c.split(['/', '|']).any(|p| p == me.guid))
            || (!me.name.is_empty() && name == me.name);
        found.push(inbox::New {
            app: post.app.clone(),
            sender: if name.is_empty() {
                "Reply".into()
            } else {
                name
            },
            title: post.title.clone(),
            text,
            key: format!("{}:{id}", post.thread),
            thread: post.thread.clone(),
            seen: post.seen,
            mine,
            at: written(reply, zone).or(post.at.map(|at| at + n as i64 + 1)),
        });
    }
    found
}

/// What kind of answer this is, for the error log, with none of what it says.
fn shape(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(map)) => {
            let fields: Vec<&str> = map.keys().take(20).map(String::as_str).collect();
            format!("JSON with {}", fields.join(", "))
        }
        Ok(_) => "other JSON".into(),
        Err(_) => format!("{} bytes of HTML", body.len()),
    }
}

/// Bounds, for a window that reaches far back: pages of the list, posts opened.
const PAGES: usize = 20;
const OPENED: usize = 200;

/// The latest that happened to an entry of the list, as "2026-12-15 13:00:46".
fn activity(update: &Value) -> &str {
    ["last_activity_at", "last_comment_at", "created_at"]
        .iter()
        .filter_map(|field| update[*field].as_str())
        .max()
        .unwrap_or_default()
}

/// Whether the post of an entry has replies to read.
fn commented(update: &Value) -> bool {
    let count = &update["comment_count"];
    count.as_u64().or_else(|| count.as_str()?.parse().ok()) > Some(0)
        || !update["comment_id"].is_null()
}

/// How far the replies of each post have been read: its thread, and the time of
/// what last happened to it.
type Read = BTreeMap<String, String>;

/// The replies to these posts, each with what last happened to it. One nothing
/// has happened to since it was `read` stays closed. Opening them so does not
/// mark them read on Stuudium.
async fn all_replies(
    session: &mut Session,
    api: &str,
    posts: &[(inbox::New, String)],
    read: &mut Read,
    me: &Me,
    zone: chrono_tz::Tz,
) -> Vec<inbox::New> {
    let mut opened = BTreeSet::new();
    let mut found = Vec::new();
    for (post, last) in posts {
        let id = post.thread.trim_start_matches("stuudium:");
        if opened.len() == OPENED {
            break;
        }
        if read.get(&post.thread) == Some(last)
            || !id.chars().all(|c| c.is_ascii_alphanumeric())
            || !opened.insert(id)
        {
            continue;
        }
        let url = format!(
            "{api}posts/get/{id}?v=2020&output-format=html&comments=1&comments_metadata=1\
             &status_404_if_not_found=1"
        );
        // A post that will not open is no reason to lose the rest.
        let page = match session.get(&url, true).await {
            Ok(page) => page,
            Err(why) => {
                crate::log::error("school", &format!("Stuudium: a post would not open: {why}"));
                continue;
            }
        };
        let answered = shape(&page);
        let mut pages = vec![page_html(page)];
        // A long thread shows its latest and keeps the rest behind a link.
        let earlier: Option<String> = Html::parse_document(&pages[0])
            .select(&select(
                "[data-suhtlus-action='post-comments-truncated-load']",
            ))
            .find_map(|a| a.value().attr("data-url").map(String::from));
        if let Some(url) = earlier
            && let Ok(more) = session.get(&url, true).await
        {
            pages.insert(0, page_html(more));
        }
        let said: Vec<inbox::New> = pages
            .iter()
            .flat_map(|page| replies(page, post, me, zone))
            .collect();
        // Only posts with replies are opened: none found means read wrongly.
        if said.is_empty() {
            crate::log::error(
                "school",
                &format!("Stuudium: could not read a post's replies; it answered {answered}"),
            );
        }
        read.insert(post.thread.clone(), last.clone());
        found.extend(said);
    }
    found
}

/// The unread messages, and everything with something new since `since`, the
/// replies included. Listing them does not mark them read.
async fn messages(
    session: &mut Session,
    zone: chrono_tz::Tz,
    since: i64,
    read: &mut Read,
) -> std::result::Result<(Vec<inbox::New>, Me), String> {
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
    let name = |end: &str| {
        config["user"][format!("name_{end}")]
            .as_str()
            .unwrap_or_default()
    };
    let me = Me {
        guid: user.into(),
        name: words_of(&format!("{} {}", name("first"), name("last"))),
    };
    let api = config["api_url"].as_str().unwrap_or("/suhtlus/api/");
    let since = zone
        .timestamp_opt(since, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let mut found = Vec::new();
    // Posts whose replies are wanted.
    let mut talked = Vec::new();
    // Unread first: that list has the new comments as well. The inbox is read
    // back a page at a time, as its "older" link does.
    for (channel, pages) in [("a/unread", 1), ("a/inbox", PAGES)] {
        let mut older = String::new();
        let mut had = BTreeSet::new();
        for _ in 0..pages {
            let body = session
                .get(
                    &format!("{api}channels/updates/{channel}?v=2020&uid={user}{older}"),
                    true,
                )
                .await?;
            let body: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
            let Some(updates) = body["updates"].as_array() else {
                break;
            };
            let mut recent = false;
            let mut fresh = false;
            for update in updates {
                let Some(message) = message(update, &me, zone) else {
                    continue;
                };
                fresh |= had.insert(message.key.clone());
                let new = activity(update) >= since.as_str();
                recent |= new;
                if commented(update) && (new || channel == "a/unread") {
                    talked.push((message.clone(), activity(update).to_string()));
                }
                found.push(message);
            }
            // Nothing recent on a whole page, or the same page again: the end.
            let Some(last) = updates.last() else { break };
            if !recent || !fresh || body["has_older"] != true {
                break;
            }
            let before = activity(last).replace(' ', "%20").replace(':', "%3A");
            let post = last["post_id"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| last["post_id"].to_string());
            older = format!("&before_post_time={before}&last_seen_post_id={post}");
        }
    }
    let replies = all_replies(session, api, &talked, read, &me, zone).await;
    found.extend(replies);
    Ok((found, me))
}

/// A post too old to be kept, with replies that are not, stays as their start.
fn keep_opening_posts(messages: &mut [inbox::New], from: i64) {
    let answered: BTreeSet<String> = messages
        .iter()
        .filter(|m| m.key != m.thread && m.at >= Some(from))
        .map(|m| m.thread.clone())
        .collect();
    for post in messages {
        if post.key == post.thread && post.at < Some(from) && answered.contains(&post.thread) {
            // A minute in, so that it is not too old again by the time it is kept.
            post.at = Some(from + 60);
        }
    }
}

/// What is new among Stuudium's messages goes to the inbox.
async fn read_messages(db: &Db, session: &mut Session) -> std::result::Result<(), String> {
    let (zone, since, mut read) = {
        let conn = db.lock();
        let zone = calendar::settings(&conn)
            .ok()
            .and_then(|s| s.zone.parse().ok())
            .unwrap_or(chrono_tz::Europe::Tallinn);
        let (mut read, _): (Read, _) = cached(&conn, "read");
        // Of what is gone from the inbox, the replies are wanted again.
        let there = inbox::threads_of(&conn, "Stuudium").unwrap_or_default();
        read.retain(|thread, _| there.contains(thread));
        let since = chrono::Utc::now().timestamp() - inbox::window(&conn);
        (zone, since, read)
    };
    let (mut new, me) = messages(session, zone, since, &mut read).await?;
    let _ = keep_secret(&db.lock(), "stuudium.name", &me.name);
    keep_opening_posts(&mut new, inbox::kept_from(&db.lock()));
    inbox::add(db, new).map_err(|_| "cannot keep the messages".to_string())?;
    keep(db, "read", &read)
}

/// Stuudium is asked by one at a time: each answer may renew the cookies.
static ASKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Fetches all there is from Stuudium, or the messages alone.
async fn stuudium(db: &Db, site: &str, messages_only: bool) -> std::result::Result<(), String> {
    let _one = ASKING.lock().await;
    let cookie = secret(&db.lock(), "stuudium.cookie");
    if cookie.is_empty() {
        return Ok(());
    }
    let mut session = Session::new(site, &cookie)?;
    let result = async {
        if messages_only {
            return read_messages(db, &mut session).await;
        }
        // Your browser helps out when they run out: no need to try it now.
        let (known, _): (Option<bool>, _) = cached(&db.lock(), "renews");
        let helped = auth::last_seen(&db.lock(), addon::DOOR).is_some();
        if known.is_none() && !helped {
            keep(db, "renews", &session.renews().await?)?;
        }
        let home = session.get("/", false).await?;
        let id = student(&home).ok_or("no student found: is the cookie still good?")?;
        let (before, _): (String, _) = cached(&db.lock(), "student");
        if !before.is_empty() && before != id {
            return Err(SOMEBODY_ELSE.into());
        }
        keep(db, "student", &id)?;
        let page = session.get(&format!("/grades/student/{id}"), false).await?;
        let assignments = parse_homework(&page);
        let (settings, today): (Settings, String) = {
            let conn = db.lock();
            (get_section(&conn), calendar::now(&conn).date().to_string())
        };
        if settings.homework_tasks || assignments.homework.iter().any(|w| w.previous.is_some()) {
            sync_work(
                db,
                &assignments.homework,
                &today,
                None,
                settings.homework_tasks,
            )
            .map_err(|_| "cannot make tasks of the homework".to_string())?;
        }
        keep(db, "stuudium", &assignments)?;
        read_messages(db, &mut session).await?;
        // As the web calendar asks for it. Much over two months, it answers null.
        let today = calendar::now(&db.lock()).date();
        let from = today.checked_sub_days(Days::new(7)).unwrap_or(today);
        let to = today.checked_add_days(Days::new(63)).unwrap_or(today);
        let body = session
            .get(
                &format!(
                    "/suhtlus/api/calendars/events?v=2020&date-start={from}&date-end={to}\
                     &expand_dates=1"
                ),
                true,
            )
            .await?;
        let body: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        if !body["posts"].is_array() {
            return Err("Stuudium's calendar has changed".into());
        }
        keep(db, "calendar", &calendar_entries(&body))?;
        Ok(())
    }
    .await;
    // The cookies are renewed as they are used. Signed out, the old ones stay:
    // it may have been Stuudium's moment of trouble, not the session's end.
    let cookies = match &result {
        Err(why) if why == SIGNED_OUT => cookie.clone(),
        Err(why) if why == SOMEBODY_ELSE => String::new(),
        _ => session.header(),
    };
    let conn = db.lock();
    // Unless new ones came while this was fetching.
    if secret(&conn, "stuudium.cookie") == cookie {
        let _ = keep_secret(&conn, "stuudium.cookie", &cookies);
    }
    result
}

fn site(db: &Db) -> String {
    // The one that tests pretend has no certificate.
    let scheme = if cfg!(test) { "http" } else { "https" };
    format!("{scheme}://{}", host(&db.lock()))
}

pub fn has_stuudium(conn: &Connection) -> bool {
    !secret(conn, "stuudium.cookie").is_empty()
}

/// Stuudium's new messages, between the times that everything is fetched.
pub async fn new_messages(db: &Db) -> std::result::Result<(), String> {
    let result = stuudium(db, &site(db), true).await;
    // Signed out, or in again: the school page and the add-on go by that.
    let mut errors = errors(&db.lock());
    let out = result.as_ref().is_err_and(|why| why == SIGNED_OUT);
    let said = errors.get("Stuudium").is_some_and(|why| why == SIGNED_OUT);
    if out && !said {
        errors.insert("Stuudium".into(), SIGNED_OUT.into());
        keep(db, "errors", &errors)?;
    } else if result.is_ok() && said {
        errors.remove("Stuudium");
        keep(db, "errors", &errors)?;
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
        let class = &settings.class;
        if old(&format!("assessments:{class}"), 72)
            && let Err(why) = school_year(db, class).await
        {
            errors.insert("School year", why);
        }
        let (table, _): (Timetable, _) = cached(&db.lock(), "timetable");
        if (old(&format!("plans:{class}"), 3) || table.class != *class)
            && let Err(why) = exams::timetable(db, class).await
        {
            errors.insert("Timetable", why);
        }
        if (old("infoleht", 1) || old("changes", 1) || old("exam_notices", 1))
            && let Err(why) = infoleht(db).await
        {
            errors.insert("Infoleht", why);
        }
    }
    if cookie_set && let Err(why) = stuudium(db, &site(db), false).await {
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

#[derive(Serialize, Deserialize, Clone)]
pub struct Edit {
    pub lesson: Lesson,
    pub cancelled: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Correction {
    pub day: String,
    pub id: String,
    // Empty restores the current school version, including any later changes.
    pub change: Option<Edit>,
}

fn edits(conn: &Connection, from: NaiveDate, to: NaiveDate) -> Result<BTreeMap<String, Edit>> {
    let mut q = conn.prepare("SELECT id,change FROM school_edits WHERE day BETWEEN ?1 AND ?2")?;
    let rows = q.query_map((from.to_string(), to.to_string()), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut found = BTreeMap::new();
    for row in rows {
        let (id, json) = row?;
        if let Ok(edit) = serde_json::from_str(&json) {
            found.insert(id, edit);
        }
    }
    Ok(found)
}

impl Edit {
    pub fn valid(&self) -> bool {
        let l = &self.lesson;
        !l.name.trim().is_empty()
            && [&l.name, &l.teacher, &l.room]
                .iter()
                .all(|s| s.chars().count() <= 300)
            && !l.start.is_empty()
            && crate::todos::time(&l.start)
            && crate::todos::time(&l.end)
            && l.start < l.end
    }
}

fn correct(conn: &Connection, c: Correction) -> Result<()> {
    let date = day(&c.day).ok_or_else(|| Error::Bad("Choose a day".into()))?;
    let original = school_days(conn, date, date)
        .into_iter()
        .flat_map(|(_, d)| d.lessons)
        .find(|l| l.id == c.id)
        .ok_or_else(|| Error::Bad("This lesson has changed. Refresh first.".into()))?;
    if let Some(change) = c.change {
        if !change.valid()
            || change.lesson.exam != original.lesson.exam
            || change.lesson.weekday != original.lesson.weekday
            || change.lesson.period != original.lesson.period
        {
            return Err(Error::Bad(
                "Check the lesson and its start and end times".into(),
            ));
        }
        let mut id = c.id.clone();
        if id.starts_with("exam-") && change.lesson.start != original.lesson.start {
            id = format!(
                "exam-{}-{date}-{}",
                get_section::<Settings>(conn).class,
                change.lesson.start
            );
            if edits(conn, date, date)?.contains_key(&id) {
                return Err(Error::Bad("There is already an exam at this time".into()));
            }
        }
        conn.execute(
            "INSERT INTO school_edits VALUES (?1,?2,?3) ON CONFLICT(id) DO UPDATE SET id=?4,change=excluded.change",
            (&c.id, &c.day, json!(change).to_string(), &id),
        )?;
    } else {
        conn.execute("DELETE FROM school_edits WHERE id=?1", [c.id])?;
    }
    Ok(())
}

async fn revise(State(db): State<Db>, Json(c): Json<Correction>) -> Result<StatusCode> {
    correct(&db.lock(), c)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The lessons that take place from `from` to `to`, both included.
pub fn days(conn: &Connection, from: NaiveDate, to: NaiveDate) -> Vec<(NaiveDate, Lesson)> {
    let all = school_days(conn, from, to).into_iter();
    all.flat_map(|(date, day)| {
        let held = day.lessons.into_iter().filter(|l| !l.cancelled);
        held.map(move |l| (date, l.lesson))
    })
    .collect()
}

/// Each school day from `from` to `to`, with what the school changed on it.
pub fn school_days(conn: &Connection, from: NaiveDate, to: NaiveDate) -> Vec<(NaiveDate, Day)> {
    schedule(conn, from, to, to)
}

// Past the two weeks shown in School, only build days with assessments.
fn schedule(
    conn: &Connection,
    from: NaiveDate,
    to: NaiveDate,
    regular_until: NaiveDate,
) -> Vec<(NaiveDate, Day)> {
    let settings: Settings = get_section(conn);
    let (table, _): (Timetable, _) = cached(conn, "timetable");
    if settings.class.is_empty() {
        return Vec::new();
    }
    let (sheets, _): (Vec<changes::Sheet>, _) = cached(conn, "changes");
    let exams = exams::Schedule::load(conn, &settings.class);
    let edits = edits(conn, from, to).unwrap_or_default();
    let mut out = Vec::new();
    let mut date = from;
    while date <= to && out.len() < 400 {
        let text = date.to_string();
        let assessment = exams.week(&text).is_some();
        let off = settings.off.iter().any(|o| o.from <= text && text <= o.to);
        // Final-year assessments can overlap the general spring break.
        if !off && date <= regular_until
            || assessment
            || exams.has_entry(&text, &settings.class, &edits)
        {
            let weekday = date.weekday().num_days_from_monday() as u8;
            let mut day = if off || assessment || table.class != settings.class {
                Day::default()
            } else {
                let usual = table.lessons.iter().filter(|l| l.weekday == weekday);
                let usual: Vec<Lesson> = usual.cloned().collect();
                changes::apply(date, &settings.class, &usual, &settings.hidden, &sheets)
            };
            exams.apply(date, &settings, &edits, &mut day);
            for item in &mut day.lessons {
                if item.manual {
                    continue;
                }
                // A room or time change in a later sheet must not move this edit to another group.
                let old = item.was.as_ref().unwrap_or(&item.lesson);
                item.id = format!("{}-{date}-{}-{}", settings.class, old.period, old.key());
                if old.exam {
                    item.id.push_str(&format!("-exam-{}", old.start));
                }
                if let Some(change) = edits.get(&item.id) {
                    item.was.get_or_insert_with(|| item.lesson.clone());
                    item.lesson = change.lesson.clone();
                    item.cancelled = change.cancelled;
                    item.manual = true;
                }
            }
            day.lessons
                .sort_by(|a, b| a.lesson.start.cmp(&b.lesson.start));
            out.push((date, day));
        }
        let Some(next) = date.succ_opt() else { break };
        date = next;
    }
    out
}

/// Your school's Stuudium.
pub fn host(conn: &Connection) -> String {
    let settings: Settings = get_section(conn);
    match settings.stuudium.is_empty() {
        true => STUUDIUM.into(),
        false => settings.stuudium,
    }
}

/// Whether Trove has no sign-in that works.
fn signed_out(conn: &Connection) -> bool {
    secret(conn, "stuudium.cookie").is_empty()
        || errors(conn)
            .get("Stuudium")
            .is_some_and(|w| w == SIGNED_OUT)
}

/// Why the school page needs you, if it does: only you can sign in again. Without
/// a sign-in and an add-on to bring one, you are not using Stuudium here.
pub fn needs_you(conn: &Connection) -> Option<String> {
    let used =
        !secret(conn, "stuudium.cookie").is_empty() || auth::last_seen(conn, addon::DOOR).is_some();
    (used && signed_out(conn)).then(|| SIGNED_OUT.into())
}

/// What went wrong the last time, by source.
pub fn errors(conn: &Connection) -> BTreeMap<String, String> {
    cached(conn, "errors").0
}

/// An entry of your Stuudium calendar, on one day.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Happening {
    pub id: String,
    pub title: String,
    pub day: String,
    /// Both empty for one that takes the whole day.
    pub start: String,
    pub end: String,
    /// "Stuudium" or "Infoleht".
    pub source: String,
    /// Whether it is yours depends on something only you know: it is shown, but
    /// takes no time until you say so.
    pub maybe: bool,
}

/// An hour after "HH:MM", within the day.
pub fn an_hour_after(start: &str) -> String {
    match start.split_once(':') {
        Some((h, m)) => match h.parse::<u8>() {
            Ok(h) if h < 23 => format!("{:02}:{m}", h + 1),
            _ => "23:59".into(),
        },
        None => String::new(),
    }
}

/// Stuudium's own calendar answer. One that lasts for days comes once for each.
fn calendar_entries(body: &Value) -> Vec<Happening> {
    let clock = |v: &Value| {
        v.as_str()
            .and_then(|t| t.get(..5))
            .filter(|t| !t.is_empty() && crate::todos::time(t))
            .map(String::from)
    };
    let entries = body["posts"].as_array().into_iter().flatten();
    entries
        .filter(|p| p["is_draft"] != true && p["is_active"] != false)
        .filter_map(|p| {
            let date = p["event_date"].as_str().filter(|d| day(d).is_some())?;
            let title = p["title"].as_str().unwrap_or_default();
            let title = words(Html::parse_fragment(title).root_element());
            let (from, to) = (clock(&p["event_time"]), clock(&p["event_time_end"]));
            // The first, a middle or the last day of a longer one.
            let longer = p["_event_is_expanded"] == true;
            let first = !longer || p["_event_is_expanded_is_start"] == true;
            let last = !longer || p["_event_is_expanded_is_end"] == true;
            let start = match (first, last) {
                (true, _) => from,
                (false, true) => to.as_ref().map(|_| "00:00".into()),
                (false, false) => None,
            };
            let end = match &start {
                None => String::new(),
                Some(start) if !last => "23:59".max(start).to_string(),
                Some(start) => to
                    .filter(|to| to > start)
                    .unwrap_or_else(|| an_hour_after(start)),
            };
            let post = p["post_id"]
                .as_str()
                .map_or_else(|| p["post_id"].to_string(), String::from);
            Some(Happening {
                id: format!("stuudium:{post}:{date}"),
                title,
                day: date.into(),
                start: start.unwrap_or_default(),
                end,
                source: "Stuudium".into(),
                maybe: false,
            })
        })
        .take(1000)
        .collect()
}

/// What was made of things for one person; changed class or interests, it is
/// all asked again.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Judged<T: Default> {
    who: String,
    found: BTreeMap<String, T>,
}

fn judged<T: Default + serde::de::DeserializeOwned>(conn: &Connection, key: &str) -> Judged<T> {
    let settings: Settings = get_section(conn);
    let who = format!("{}|{}", settings.class, settings.mine);
    let (mut kept, _): (Judged<T>, _) = cached(conn, key);
    if kept.who != who {
        kept = Judged {
            who,
            found: BTreeMap::new(),
        };
    }
    kept
}

/// What an entry's title is remembered by.
fn mark(title: &str) -> String {
    Sha256::digest(title.trim().to_lowercase().as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The calendar and what the infoleht added to it between two days, each with
/// whether it concerns you: your own word first, then the model's, else yes.
pub fn dated(conn: &Connection, from: &str, to: &str) -> Vec<(Happening, bool)> {
    let (mut found, _): (Vec<Happening>, _) = cached(conn, "calendar");
    for h in judged::<Vec<Happening>>(conn, "sheet_events")
        .found
        .into_values()
        .flatten()
    {
        if !found
            .iter()
            .any(|f| f.day == h.day && mark(&f.title) == mark(&h.title))
        {
            found.push(h);
        }
    }
    found.retain(|h| h.day.as_str() >= from && h.day.as_str() <= to);
    let settings: Settings = get_section(conn);
    if settings.in_calendar
        && !found.is_empty()
        && let (Some(a), Some(b)) = (day(from), day(to))
    {
        for (d, l) in days(conn, a, b).into_iter().filter(|(_, l)| l.exam) {
            let when = d.to_string();
            found.retain(|h| h.day != when || !exams::same(&l.name, &l.start, &h.title, &h.start));
        }
    }
    found.sort_by(|a, b| (&a.day, &a.start).cmp(&(&b.day, &b.start)));
    let verdicts = judged::<bool>(conn, "judged").found;
    let chosen: BTreeMap<String, bool> = conn
        .prepare("SELECT mark, shown FROM school_choices")
        .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .unwrap_or_default();
    found
        .into_iter()
        .map(|mut h| {
            let key = mark(&h.title);
            h.maybe &= chosen.get(&key) != Some(&true);
            let shown = chosen.get(&key).or(verdicts.get(&key)).copied();
            (h, shown.unwrap_or(true))
        })
        .collect()
}

/// Only what concerns you.
pub fn happenings(conn: &Connection, from: &str, to: &str) -> Vec<Happening> {
    dated(conn, from, to)
        .into_iter()
        .filter_map(|(h, shown)| shown.then_some(h))
        .collect()
}

/// Calendar titles from a day on that no model has looked at.
pub fn unjudged(conn: &Connection, from: &str) -> Vec<Happening> {
    let (mut found, _): (Vec<Happening>, _) = cached(conn, "calendar");
    let known = judged::<bool>(conn, "judged").found;
    let mut seen = Vec::new();
    found.retain(|h| {
        let key = mark(&h.title);
        let new = h.day.as_str() >= from && !known.contains_key(&key) && !seen.contains(&key);
        seen.push(key);
        new
    });
    found.truncate(80);
    found
}

pub fn judge(db: &Db, verdicts: &[(String, bool)]) -> std::result::Result<(), String> {
    let mut kept = judged::<bool>(&db.lock(), "judged");
    for (title, concerns) in verdicts {
        kept.found.insert(mark(title), *concerns);
    }
    keep(db, "judged", &kept)
}

/// The infolehts no model has taken dates from yet.
pub fn unread_sheets(conn: &Connection) -> Vec<Sheet> {
    let (mut sheets, _): (Vec<Sheet>, _) = cached(conn, "infoleht");
    let done = judged::<Vec<Happening>>(conn, "sheet_events").found;
    sheets.retain(|s| !s.text.is_empty() && !done.contains_key(&s.url));
    sheets
}

pub fn found_in(db: &Db, url: &str, events: Vec<Happening>) -> std::result::Result<(), String> {
    let mut kept = judged::<Vec<Happening>>(&db.lock(), "sheet_events");
    // A sheet no longer listed is kept only while something in it is ahead.
    // A listed one stays, or it would be read again and again.
    let today = calendar::now(&db.lock()).date().to_string();
    let (sheets, _): (Vec<Sheet>, _) = cached(&db.lock(), "infoleht");
    kept.found.retain(|url, events| {
        sheets.iter().any(|s| s.url == *url) || events.iter().any(|e| e.day >= today)
    });
    kept.found.insert(url.into(), events);
    keep(db, "sheet_events", &kept)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choose {
    title: String,
    show: bool,
}

fn remember(conn: &Connection, title: &str, shown: bool) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO school_choices (mark, shown) VALUES (?1, ?2)
         ON CONFLICT (mark) DO UPDATE SET shown = excluded.shown",
        (mark(title), shown),
    )
}

/// Your word on whether an entry, and others of its name, concern you.
async fn choose(State(db): State<Db>, Json(c): Json<Choose>) -> Result<StatusCode> {
    remember(&db.lock(), &c.title, c.show)?;
    Ok(StatusCode::NO_CONTENT)
}

/// What differs from the timetable on each day, in short sentences.
pub fn changed_days(
    conn: &Connection,
    from: NaiveDate,
    to: NaiveDate,
) -> Vec<(NaiveDate, Vec<String>)> {
    school_days(conn, from, to)
        .into_iter()
        .map(|(date, day)| (date, differences(&day)))
        .filter(|(_, said)| !said.is_empty())
        .collect()
}

fn differences(day: &Day) -> Vec<String> {
    let each = day.lessons.iter().filter_map(|c| {
        let l = &c.lesson;
        let said = match &c.was {
            _ if c.cancelled => format!("{} {} is cancelled", l.start, l.name),
            Some(was) if was.name != l.name => {
                format!("{} {} instead of {}", l.start, l.title(), was.name)
            }
            Some(was) if was.room != l.room => {
                format!("{} {} is in {}", l.start, l.name, l.room)
            }
            Some(was) if was.teacher != l.teacher => {
                format!("{} {} with {}", l.start, l.name, l.teacher)
            }
            Some(was) if (&was.start, &was.end) != (&l.start, &l.end) => {
                format!("{} at {}–{}", l.name, l.start, l.end)
            }
            _ if c.note.is_empty() => return None,
            _ => format!("{} {}: {}", l.start, l.name, c.note),
        };
        Some(said)
    });
    each.chain(day.notes.iter().cloned()).collect()
}

/// When the timetable itself was changed, and how, if that is news.
pub fn new_timetable(conn: &Connection) -> Option<(i64, usize)> {
    let settings: Settings = get_section(conn);
    let (table, _): (Timetable, _) = cached(conn, "timetable");
    let news = table.news(&settings.hidden).len();
    let fresh = chrono::Utc::now().timestamp() - table.changed < NEWS;
    (fresh && news > 0 && table.class == settings.class).then_some((table.changed, news))
}

/// What a model or the front page is told about school.
pub fn summary(conn: &Connection) -> Value {
    let settings: Settings = get_section(conn);
    let today = calendar::now(conn).date();
    let until = today.checked_add_days(Days::new(14)).unwrap_or(today);
    let mut lessons = Vec::new();
    let mut assessments = Vec::new();
    let mut changed = Vec::new();
    for (date, schedule) in school_days(conn, today, until) {
        let day = date.to_string();
        let said = differences(&schedule);
        if !said.is_empty() {
            changed.push(json!({"day":day,"changes":said}));
        }
        if let Some(a) = schedule.assessment {
            assessments.push(
                json!({"day":day, "plan_found":!a.source.is_empty(), "possible_times":a.hours}),
            );
        }
        for c in schedule.lessons.into_iter().filter(|c| !c.cancelled) {
            let l = c.lesson;
            lessons.push(json!({ "day": day, "start": l.start, "end": l.end,
                "lesson": l.name, "exam": l.exam, "teacher": l.teacher, "room": l.room }));
        }
    }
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
    let later = today.checked_add_days(Days::new(21)).unwrap_or(today);
    let events = happenings(conn, &today.to_string(), &later.to_string());
    json!({ "class": settings.class, "lessons_next_two_weeks": lessons,
        "assessment_days": assessments,
        "changed_from_the_timetable": changed,
        "calendar_next_three_weeks": events,
        "next_days_off": off, "latest_infoleht": sheets.first(),
        "homework": homework })
}

/// Whether this homework has been made a task, whatever became of the task.
fn is_task(conn: &Connection, work: &Homework) -> bool {
    conn.query_row(
        "SELECT 1 FROM school_tasks WHERE subject = ?1 AND due = ?2 AND text = ?3",
        (&work.subject, &work.due, &work.text),
        |_| Ok(()),
    )
    .is_ok()
}

fn show_all(conn: &Connection) -> Value {
    let settings: Settings = get_section(conn);
    let (table, at): (Timetable, _) = cached(conn, "timetable");
    let (sheets, _): (Vec<Sheet>, _) = cached(conn, "infoleht");
    let (stuudium, stuudium_at): (Stuudium, _) = cached(conn, "stuudium");
    let (errors, _): (BTreeMap<String, String>, _) = cached(conn, "errors");
    let current = table.class == settings.class;
    let now = calendar::now(conn).date();
    let today = now.to_string();
    let later = now.checked_add_days(Days::new(120)).unwrap_or(now);
    let events: Vec<Value> = dated(conn, &today, &later.to_string())
        .into_iter()
        .map(|(h, shown)| {
            json!({ "title": h.title, "day": h.day, "start": h.start, "end": h.end,
                "source": h.source, "maybe": h.maybe, "shown": shown })
        })
        .collect();
    // This week and next, plus upcoming assessment dates.
    let monday = now - chrono::TimeDelta::days(now.weekday().num_days_from_monday().into());
    let until = monday + chrono::TimeDelta::days(13);
    let weeks: Vec<Value> = schedule(conn, monday, monday + Days::new(365), until)
        .into_iter()
        .filter(|(d, day)| *d <= until || day.assessment.is_some() || day.lessons.iter().any(|c| c.lesson.exam))
        .map(|(d, day)| json!({ "day": d.to_string(), "lessons": day.lessons, "notes": day.notes, "assessment":day.assessment }))
        .collect();
    let news = match new_timetable(conn) {
        Some((at, _)) => json!({ "at": at, "lessons": table.news(&settings.hidden) }),
        None => Value::Null,
    };
    json!({
        "settings": settings,
        "monday": monday.to_string(),
        "weeks": weeks,
        "new_timetable": news,
        "timetable": if current { json!(table) } else { Value::Null },
        "fetched": at,
        "infoleht": sheets,
        "events": events,
        "stuudium": { "fetched": stuudium_at, "grades": [],
            "homework": stuudium.homework.iter().filter(|h| h.due >= today).map(|h| {
                let mut work = json!(h);
                work["task"] = json!(is_task(conn, h));
                work
            }).collect::<Vec<_>>() },
        "cookie_set": !secret(conn, "stuudium.cookie").is_empty(),
        "signed_out": signed_out(conn),
        "addon": auth::last_seen(conn, addon::DOOR),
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
    let lessons = match settings.in_calendar {
        true => school_days(&conn, from, to),
        false => Vec::new(),
    };
    let mut found: Vec<Value> = Vec::new();
    for (date, day) in lessons {
        if exams::missing(&day) {
            found.push(
                json!({"id":format!("assessment-{date}"), "day":date.to_string(),
                "title": exams::MISSING, "assessment":day.assessment, "start":"","end":""}),
            );
        }
        found.extend(day.lessons.iter().map(|c| {
            let l = &c.lesson;
            json!({ "id": c.id, "lesson": l, "manual":c.manual, "title": l.title(),
                "day": date.to_string(), "start": l.start, "end": l.end, "teacher": l.teacher,
                "was": c.was.as_ref().map(|w| format!("{}–{} {}", w.start, w.end, w.title())),
                "cancelled": c.cancelled, "note": c.note })
        }));
    }
    for h in happenings(&conn, &from.to_string(), &to.to_string()) {
        found.push(
            json!({ "id": h.id, "title": h.title, "day": h.day, "start": h.start,
            "end": h.end, "teacher": h.source,
            "source": h.source, "maybe": h.maybe }),
        );
    }
    Ok(Json(found))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cookie {
    cookie: String,
    /// By the add-on, not by you.
    #[serde(default)]
    handed: bool,
}

/// What the add-on asks: whether to hand over your browser's sign-in.
async fn needed(State(db): State<Db>) -> Json<Value> {
    Json(json!({ "needed": signed_out(&db.lock()) }))
}

async fn sign_in(State(db): State<Db>, Json(c): Json<Cookie>) -> Result<Json<Value>> {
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
    if c.handed {
        // One that works is not replaced.
        if signed_out(&db.lock()) {
            keep_secret(&db.lock(), "stuudium.cookie", &kept)?;
            refresh(&db, false).await;
        }
        return Ok(needed(State(db)).await);
    }
    {
        let conn = db.lock();
        keep_secret(&conn, "stuudium.cookie", &kept)?;
        // It may be another account.
        conn.execute(
            "DELETE FROM school_cache WHERE key IN ('stuudium', 'errors', 'renews', 'student')",
            [],
        )?;
        if kept.is_empty() {
            // Or the add-on would bring it right back.
            auth::drop_limited(&conn, addon::DOOR)?;
        }
    }
    Ok(needed(State(db)).await)
}

fn routes() -> Router<Db> {
    Router::new()
        .route("/api/school", get(show))
        .route("/api/school/refresh", post(now))
        .route("/api/school/events", get(events))
        .route("/api/school/choose", post(choose))
        .route("/api/school/lesson", post(revise))
        .route("/api/school/homework", post(add_work))
        .route("/api/school/exams", post(exams::add))
        .route(addon::DOOR, get(needed).put(sign_in))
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
    fn homework_becomes_a_task_once() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let work = |text: &str, due: &str| Homework {
            previous: None,
            assigned: String::new(),
            subject: "Maths".into(),
            due: due.into(),
            text: text.into(),
        };
        let titles = || -> Vec<String> {
            let conn = db.lock();
            let mut all = conn.prepare("SELECT title FROM todos ORDER BY id").unwrap();
            all.query_map([], |r| r.get(0))
                .unwrap()
                .map(|t| t.unwrap())
                .collect()
        };
        let first = [work("ex 3", "2027-01-11"), work("old", "2026-01-01")];
        homework_tasks(&db, &first, "2026-12-29").unwrap();
        homework_tasks(&db, &first, "2026-12-29").unwrap();
        assert_eq!(titles(), ["Maths: ex 3"]);
        // Reworded: the same task, renamed.
        let reworded = [work("ex 3 and 4", "2027-01-11")];
        homework_tasks(&db, &reworded, "2026-12-29").unwrap();
        assert_eq!(titles(), ["Maths: ex 3 and 4"]);
        // Deleted by you: not made again.
        db.lock().execute("DELETE FROM todos", []).unwrap();
        homework_tasks(&db, &reworded, "2026-12-29").unwrap();
        assert!(titles().is_empty());
        // A second one for the same day is its own.
        let two = [
            work("ex 3 and 4", "2027-01-11"),
            work("essay", "2027-01-11"),
        ];
        homework_tasks(&db, &two, "2026-12-29").unwrap();
        assert_eq!(titles(), ["Maths: essay"]);
    }

    #[test]
    fn moved_work_across_groups_and_reused_task_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let work = |group: &str, due: &str, text: &str| Homework {
            previous: None,
            assigned: "2030-10-01".into(),
            subject: format!("Art ({group} rühm)"),
            due: format!("2030-10-{due}"),
            text: text.into(),
        };
        let sync = |items: &[Homework]| homework_tasks(&db, items, "2030-10-01").unwrap();
        let count = || {
            db.lock()
                .query_row("SELECT count(*) FROM todos", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let a = "Sketch the museum courtyard";
        sync(&[
            work("I", "12", a),
            work("II", "12", a),
            work("I", "12", "Puudub."),
            work("I", "12", "–"),
        ]);
        assert_eq!(count(), 1);
        let full = "Sketch the courtyard and label the trees. Bring pencils, paper and a clipboard for the next outdoor lesson.";
        sync(&[work("I", "15", full)]);
        assert_eq!(count(), 1);
        let (due, title, notes): (String, String, String) = db
            .lock()
            .query_row("SELECT due,title,notes FROM todos", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(due, "2030-10-15");
        assert_eq!(notes, full);
        assert!(title.chars().count() <= 72);
        db.lock().execute("DELETE FROM todos", []).unwrap();
        db.lock()
            .execute(
                "INSERT INTO todos(title,list,due) VALUES('Packing','school','2030-10-15')",
                [],
            )
            .unwrap();
        sync(&[work("II", "17", a)]);
        assert_eq!(count(), 1);
        assert_eq!(
            db.lock()
                .query_row("SELECT due FROM todos", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "2030-10-15"
        );
    }

    #[test]
    fn the_shared_page_keeps_only_homework() {
        let page = r#"<table><tr><th><a href="/subjects/student/1">Keemia<span class="grade_active">omit</span></a></th>
            <td class="x lesson_20261214"><span class="lesson_homework"><strong>Kodus <b>11.1.</b></strong> Ex 3<span class="grade_notes">omit</span></span>
            <span class="grade"><span class="grade_active">5</span></span></td>
            </tr><tr><th><span>Muusika</span></th>
            <td class="summary lesson_final"><span class="grade"><span class="grade_active">4</span></span></td></tr></table>"#;
        let found = parse_homework(page);
        assert_eq!(found.homework[0].due, "2027-01-11");
        assert_eq!(found.homework[0].text, "Ex 3");
        assert_eq!(found.homework[0].subject, "Keemia");
        let body = serde_json::to_value(found).unwrap();
        assert!(body.get("grades").is_none());
        assert!(!body.to_string().contains("omit"));
    }

    #[test]
    fn removing_nested_grades_preserves_open_and_deleted_task_links() {
        let page = r#"<table><tr><th>Pottery<span class="grade_active">4</span></th>
            <td class="lesson_20261214"><span class="lesson_homework"><strong>Due <b>11.1.</b></strong>
            Shape a bowl<span class="grade_notes">Retake score 2</span></span>
            <span class="lesson_homework"><strong>Due <b>13.1.</b></strong>
            Paint a tile<span class="grade_notes">Extra</span></span></td></tr></table>"#;
        for (auto, deleted, moved) in [
            (true, false, false),
            (true, true, false),
            (false, true, false),
            (true, false, true),
            (true, true, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (_, db, _) = crate::app(dir.path()).unwrap();
            let old = parse_homework(&page.replace("grade_", "old_"));
            let new = parse_homework(&page.replace("11.1.", if moved { "12.1." } else { "11.1." }));
            let today = "2026-12-29";
            homework_tasks(&db, &old.homework, today).unwrap();
            let ids = |due: &str| -> i64 {
                db.lock()
                    .query_row("SELECT id FROM todos WHERE due=?1", [due], |r| r.get(0))
                    .unwrap()
            };
            let id = ids("2027-01-11");
            let tile = ids("2027-01-13");
            if deleted {
                db.lock()
                    .execute("DELETE FROM todos WHERE id=?1", [id])
                    .unwrap();
            }
            sync_work(&db, &new.homework, today, None, auto).unwrap();
            let clean: Stuudium =
                serde_json::from_value(serde_json::to_value(new).unwrap()).unwrap();
            homework_tasks(&db, &clean.homework, today).unwrap();
            let conn = db.lock();
            assert!(is_task(&conn, &clean.homework[0]));
            assert!(!is_task(&conn, &old.homework[0]));
            assert!(is_task(&conn, &clean.homework[1]));
            assert!(!is_task(&conn, &old.homework[1]));
            let items = conn
                .prepare("SELECT id, title FROM todos ORDER BY id")
                .unwrap()
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            if deleted {
                assert_eq!(items, [(tile, "Pottery: Paint a tile".into())]);
            } else {
                assert_eq!(
                    items,
                    [
                        (id, "Pottery: Shape a bowl".into()),
                        (tile, "Pottery: Paint a tile".into())
                    ]
                );
                let due: String = conn
                    .query_row("SELECT due FROM todos WHERE id=?1", [id], |r| r.get(0))
                    .unwrap();
                assert_eq!(due, if moved { "2027-01-12" } else { "2027-01-11" });
            }
        }
    }

    #[test]
    fn old_grades_are_kept_separately_from_the_active_cache() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MODULE.migrations[0]).unwrap();
        let data = json!({"grades":[{"note":"Earlier result"}],"homework":[],"other":3});
        conn.execute(
            "INSERT INTO school_cache VALUES ('stuudium',?1,42)",
            [data.to_string()],
        )
        .unwrap();
        for _ in 0..2 {
            conn.execute_batch(KEEP_LEGACY_GRADES).unwrap();
            let (archive, fetched): (Value, _) = cached(&conn, "legacy_stuudium");
            assert_eq!(archive, data);
            assert_eq!(fetched, 42);
            assert_eq!(cached::<Value>(&conn, "stuudium"), (Value::Null, 0));
        }
    }

    #[test]
    fn replies_on_a_posts_page() {
        let post = inbox::New {
            app: "Stuudium".into(),
            sender: "Teacher".into(),
            title: "Trip".into(),
            text: "Who comes?".into(),
            key: "stuudium:7".into(),
            thread: "stuudium:7".into(),
            seen: true,
            mine: false,
            at: Some(1000),
        };
        let me = Me {
            guid: "me-1".into(),
            name: "Mina Ise".into(),
        };
        let page = r#"<div class="post-comments-list">
            <div class="post-comment" data-comment-id="11">
              <a data-suhtlus-user-card="u-2/s">Mari Maas</a>
              <span class="comment-date" data-suhtlus-time-to-render="readableLongDateAndTimeFromDatetime|2026-12-20 14:03:11">2026-12-20 14:03:11</span>
              <div class="post-comment-content"><h4>Mari Maas</h4>
                <div class="comment-body"><p>I do</p></div></div></div>
            <div class="post-comment" data-comment-id="12">
              <a data-suhtlus-user-card="me-1/s">M. Ise</a>
              <div class="post-comment-content">Me too</div></div>
          </div>"#;
        let zone = chrono_tz::Europe::Tallinn;
        let wrapped = serde_json::json!({ "data": { "comments-html": page } }).to_string();
        let found = replies(&page_html(wrapped), &post, &me, zone);
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].sender.as_str(), found[0].mine),
            ("Mari Maas", false)
        );
        assert_eq!(found[0].text, "I do");
        assert_eq!(found[0].key, "stuudium:7:11");
        assert_eq!(found[0].at, Some(1_797_768_180));
        assert!(found[1].mine);
        assert_eq!(found[1].at, Some(1002));
    }

    #[test]
    fn an_old_post_stays_above_its_new_replies() {
        let new = |key: &str, at: i64| inbox::New {
            app: "Stuudium".into(),
            sender: "T".into(),
            title: "Trip".into(),
            text: "x".into(),
            key: key.into(),
            thread: "stuudium:7".into(),
            seen: true,
            mine: false,
            at: Some(at),
        };
        let mut messages = vec![new("stuudium:7", 10), new("stuudium:7:1", 500)];
        keep_opening_posts(&mut messages, 100);
        assert_eq!(messages[0].at, Some(160));
        let mut alone = vec![new("stuudium:7", 10)];
        keep_opening_posts(&mut alone, 100);
        assert_eq!(alone[0].at, Some(10));
    }

    #[test]
    fn a_post_and_a_comment_on_it() {
        let zone = chrono_tz::Europe::Tallinn;
        let mut post = serde_json::json!({ "post_id": "7", "comment_id": null,
            "title_formatted": "Trip", "body_formatted": "<p>Bring <b>boots</b></p>",
            "user_name_first": "Mari", "user_name_last": "Tamm", "post_is_read": true,
            "created_at": "2027-01-04 10:00:00", "content_created_at": "2027-01-04 10:00:00" });
        let me = Me {
            guid: "me-1".into(),
            name: "Jaan Ise".into(),
        };
        let m = message(&post, &me, zone).unwrap();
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
        let c = message(&post, &me, zone).unwrap();
        assert_eq!(
            (c.sender.as_str(), c.key.as_str(), c.mine),
            ("Jaan", "stuudium:7:3", false)
        );
        // Your own, as you sent it to yourself.
        post["comment_user_name_last"] = "Ise".into();
        assert!(message(&post, &me, zone).unwrap().mine);
        // By number, however the name is written.
        post["comment_user_name_first"] = "J.".into();
        assert!(!message(&post, &me, zone).unwrap().mine);
        post["comment_user_client"] = "me".into();
        post["comment_user_id"] = "1".into();
        assert!(message(&post, &me, zone).unwrap().mine);
        assert_eq!((c.thread.as_str(), c.seen), ("stuudium:7", false));
    }

    #[test]
    fn your_word_beats_the_models() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let entry = |title: &str, day: &str| Happening {
            title: title.into(),
            day: day.into(),
            ..Happening::default()
        };
        let calendar = [
            entry("Choir camp", "2099-01-02"),
            entry("Ball", "2099-01-03"),
        ];
        keep(&db, "calendar", &calendar.as_slice()).unwrap();
        let sheet = vec![entry("ball", "2099-01-03"), entry("Exam", "2099-01-04")];
        found_in(&db, "sheet", sheet).unwrap();
        let shown = || {
            happenings(&db.lock(), "2099-01-01", "2099-02-01")
                .into_iter()
                .map(|h| h.title)
                .collect::<Vec<_>>()
        };
        // The sheet's copy of a calendar entry is not listed twice.
        assert_eq!(shown(), ["Choir camp", "Ball", "Exam"]);
        judge(&db, &[("Choir camp".into(), false), ("Ball".into(), true)]).unwrap();
        assert_eq!(shown(), ["Ball", "Exam"]);
        assert!(unjudged(&db.lock(), "2099-01-01").is_empty());
        remember(&db.lock(), "Choir camp", true).unwrap();
        assert_eq!(shown(), ["Choir camp", "Ball", "Exam"]);

        // What may not be yours is so until you say it is.
        let resit = Happening {
            maybe: true,
            ..entry("Resit", "2099-01-05")
        };
        found_in(&db, "other sheet", vec![resit]).unwrap();
        let maybe = || {
            happenings(&db.lock(), "2099-01-05", "2099-01-05")
                .into_iter()
                .map(|h| h.maybe)
                .collect::<Vec<_>>()
        };
        assert_eq!(maybe(), [true]);
        remember(&db.lock(), "Resit", true).unwrap();
        assert_eq!(maybe(), [false]);
    }

    #[test]
    fn a_new_timetable_is_news_for_a_week() {
        let lesson = |weekday, name: &str| Lesson {
            weekday,
            period: 1,
            name: name.into(),
            room: "101".into(),
            ..Default::default()
        };
        let table = |lessons: Vec<Lesson>| Timetable {
            class: "10a".into(),
            period: "II".into(),
            lessons,
            ..Default::default()
        };
        let first = table(vec![lesson(0, "Maths"), lesson(1, "Art")]);
        let second = table(vec![lesson(0, "Physics"), lesson(1, "Art")]);
        let now = second.clone().after(first.clone(), 1000);
        assert_eq!(now.changed, 1000);
        let news = now.news(&[]);
        assert_eq!(news.len(), 1);
        assert_eq!(news[0]["was"], "Maths · 101");
        // Fetched again, it is still news, until it is a week old.
        let again = second.clone().after(now.clone(), 2000);
        assert_eq!((again.changed, again.news(&[]).len()), (1000, 1));
        let old = second.clone().after(now.clone(), 1000 + NEWS);
        assert!(old.news(&[]).is_empty());
        // Put back as it was, nothing has changed.
        assert!(first.clone().after(now, 3000).news(&[]).is_empty());
        // Another class or period is another timetable.
        let next = Timetable {
            period: "III".into(),
            ..second
        };
        assert!(next.after(first, 1000).news(&[]).is_empty());
    }

    #[test]
    fn correct_one_lesson_then_undo() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let date = day("2030-03-04").unwrap();
        let l = Lesson {
            weekday: 0,
            period: 2,
            name: "Poetry".into(),
            start: "09:00".into(),
            end: "10:00".into(),
            ..Default::default()
        };
        keep(
            &db,
            "timetable",
            &Timetable {
                class: "10a".into(),
                lessons: vec![l.clone()],
                ..Default::default()
            },
        )
        .unwrap();
        let conn = db.lock();
        crate::prefs::write(&conn, "school", &json!({"class":"10a"})).unwrap();
        let get = || school_days(&conn, date, date).remove(0).1.lessons.remove(0);
        let mut change = Edit {
            lesson: l.clone(),
            cancelled: true,
        };
        let edit = |change| {
            correct(
                &conn,
                Correction {
                    day: date.to_string(),
                    id: get().id,
                    change,
                },
            )
        };
        edit(Some(change.clone())).unwrap();
        assert!(get().cancelled && days(&conn, date, date).is_empty());
        assert_eq!(days(&conn, date, date + Days::new(7)).len(), 1);
        change.cancelled = false;
        change.lesson.room = "Hall".into();
        edit(Some(change.clone())).unwrap();
        assert!(get().manual && get().lesson.room == "Hall");
        change.lesson.end = "08:30".into();
        assert!(edit(Some(change)).is_err());
        edit(None).unwrap();
        assert!(!get().manual);
        assert_eq!(get().lesson, l);
    }

    #[test]
    fn assessment_weeks() {
        let page = "<article><div class='field--name-body'><p>2026/2027 õa. õppeperioodid</p>\
            <p>I periood 28.09.–16.10.</p><p>Arvestused: 28.09.–02.10.</p>\
            <p>III periood 14.12.–12.02.</p><p>Arvestused: 08.–12.02.</p><p>IV periood</p>\
            <p>10.–11. kl: 15.02.–09.04. (Arvestused: 05.–09.04.)</p>\
            <p>12. kl: 15.02.–22.04. (Arvestused: 15.–22.04.)</p>\
            <p>V periood (10.–11. kl) 19.04.–07.06.</p><p>Arvestused: 01.–07.06.</p>\
            </div></article>";
        let weeks = |class| -> Vec<(String, String)> {
            let found = assessments(page, class).into_iter();
            found.map(|o| (o.from, o.to)).collect()
        };
        let span = |from: &str, to: &str| (from.to_string(), to.to_string());
        let both = [
            span("2026-09-28", "2026-10-02"),
            span("2027-02-08", "2027-02-12"),
        ];
        assert_eq!(weeks("12a")[..2], both);
        assert_eq!(weeks("12a")[2..], [span("2027-04-15", "2027-04-22")]);
        let younger = weeks("10a");
        assert_eq!(younger[..2], both);
        assert_eq!(
            younger[2..],
            [
                span("2027-04-05", "2027-04-09"),
                span("2027-06-01", "2027-06-07")
            ]
        );
        assert!(assessments("<p>nothing</p>", "10a").is_empty());
    }

    #[test]
    fn calendar_days() {
        let entry = |from: Value, to: Value, start: bool, end: bool, longer: bool| {
            let body = serde_json::json!({ "posts": [{ "post_id": "5", "title": "Exam",
                "event_date": "2027-01-04", "event_time": from, "event_time_end": to,
                "_event_is_expanded": longer, "_event_is_expanded_is_start": start,
                "_event_is_expanded_is_end": end }] });
            let h = calendar_entries(&body).remove(0);
            (h.start, h.end)
        };
        let is = |a: &str, b: &str| (a.to_string(), b.to_string());
        let (ten, two) = (Value::from("10:00:00"), Value::from("14:30:00"));
        let none = Value::Null;
        assert_eq!(
            entry(ten.clone(), two.clone(), false, false, false),
            is("10:00", "14:30")
        );
        assert_eq!(
            entry(ten.clone(), none.clone(), false, false, false),
            is("10:00", "11:00")
        );
        assert_eq!(entry(none.clone(), none, false, false, false), is("", ""));
        // The first, a middle and the last day of a longer one.
        assert_eq!(
            entry(ten.clone(), two.clone(), true, false, true),
            is("10:00", "23:59")
        );
        assert_eq!(
            entry(ten.clone(), two.clone(), false, false, true),
            is("", "")
        );
        assert_eq!(entry(ten, two, false, true, true), is("00:00", "14:30"));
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
        serve(
            Router::new()
                .route("/", get(home))
                .route("/auth/", get(auth)),
        )
        .await
    }

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        address
    }

    /// A post to yourself with two replies of your own comes through, and is
    /// opened again only when something happened to it.
    #[tokio::test]
    async fn your_own_post_and_its_replies() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        // How many replies there are, and how often the post was opened.
        let (said, opened) = (Arc::new(AtomicUsize::new(2)), Arc::new(AtomicUsize::new(0)));
        let (count, count2, seen) = (said.clone(), said.clone(), opened.clone());
        let time = |n: usize| {
            (chrono::Utc::now() + chrono::TimeDelta::hours(2))
                .format("%Y-%m-%d")
                .to_string()
                + &format!(" 00:0{n}:00")
        };
        let list = move || {
            let n = count.load(SeqCst);
            async move {
                Json(
                    serde_json::json!({ "has_older": false, "updates": [{ "post_id": 27,
                    "comment_id": null, "comment_count": n, "title_formatted": "tere",
                    "body_formatted": "<p>mulle</p>", "user_name_first": "Jaan",
                    "user_name_last": "Ise", "post_is_read": true,
                    "created_at": time(0), "last_activity_at": time(n) }] }),
                )
            }
        };
        let post = move || {
            seen.fetch_add(1, SeqCst);
            let n = count2.load(SeqCst);
            async move {
                (1..=n)
                    .map(|i| {
                        format!(
                            r#"<div class="post-comment" data-comment-id="{i}">
                            <a data-suhtlus-user-card="me-1/s">Jaan Ise</a>
                            <span data-t="x|{}"></span><div class="comment-body">{i}{i}{i}</div></div>"#,
                            time(i)
                        )
                    })
                    .collect::<String>()
            }
        };
        let config = r#"<meta name="suhtlus:config" content='{"authed":true,"user":{"guid":"me-1","name_first":"Jaan","name_last":"Ise"}}'>"#;
        let site = serve(
            Router::new()
                .route("/suhtlus/", get(async move || axum::response::Html(config)))
                .route(
                    "/suhtlus/api/channels/updates/a/unread",
                    get(async || Json(serde_json::json!({ "updates": [] }))),
                )
                .route("/suhtlus/api/channels/updates/a/inbox", get(list))
                .route("/suhtlus/api/posts/get/27", get(post)),
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        keep_secret(&db.lock(), "stuudium.cookie", "_stdmss=live").unwrap();
        let texts = || -> Vec<(String, bool)> {
            db.lock()
                .prepare("SELECT text, mine FROM inbox ORDER BY at, id")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let all = |words: &[&str]| -> Vec<(String, bool)> {
            words.iter().map(|w| (w.to_string(), true)).collect()
        };
        for _ in 0..2 {
            stuudium(&db, &site, true).await.unwrap();
            assert_eq!(texts(), all(&["mulle", "111", "222"]));
        }
        assert_eq!(opened.load(SeqCst), 1, "nothing new: it stays closed");
        said.store(3, SeqCst);
        stuudium(&db, &site, true).await.unwrap();
        assert_eq!(texts().len(), 4);
        assert_eq!(opened.load(SeqCst), 2);
        assert_eq!(own_name(&db.lock()), "Jaan Ise");
        // One that was taken for somebody else's is put right.
        let wrong = "UPDATE inbox SET mine = 0, seen = 0 WHERE key = 'stuudium:27'";
        assert_eq!(db.lock().execute(wrong, []).unwrap(), 1);
        assert_eq!(inbox::unread(&db.lock(), 9).unwrap().len(), 1);
        stuudium(&db, &site, true).await.unwrap();
        assert_eq!(texts()[0], ("mulle".into(), true));
        assert!(inbox::unread(&db.lock(), 9).unwrap().is_empty());
        // Cleared from the inbox, its replies come again.
        db.lock().execute("DELETE FROM inbox", []).unwrap();
        stuudium(&db, &site, true).await.unwrap();
        assert_eq!(texts().len(), 4);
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
    #[tokio::test]
    async fn the_addon_brings_your_sign_in() {
        let site = pretend().await;
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let settings = Settings {
            stuudium: site.replace("http://", ""),
            ..Settings::default()
        };
        db.lock()
            .execute(
                "INSERT INTO prefs VALUES ('school', ?1)",
                [serde_json::to_string(&settings).unwrap()],
            )
            .unwrap();
        let hand = async |cookie: &str| {
            let handed = Cookie {
                cookie: cookie.into(),
                handed: true,
            };
            let answer = sign_in(State(db.clone()), Json(handed)).await.unwrap();
            answer.0["needed"] == true
        };
        let kept = || secret(&db.lock(), "stuudium.cookie");

        assert!(needs_you(&db.lock()).is_none(), "not in use yet");
        assert!(hand("_stdmss=stale").await, "no good: another is needed");
        assert!(needs_you(&db.lock()).is_some());
        assert!(!hand("_stdmss=live").await);
        assert!(needs_you(&db.lock()).is_none());
        // One that works is not replaced.
        assert!(!hand("_stdmss=other").await);
        assert_eq!(kept(), "_stdmss=live");

        // Somebody else signed in there: nothing of theirs is fetched or kept.
        keep(&db, "student", &"7").unwrap();
        assert_eq!(
            stuudium(&db, &site, false).await.unwrap_err(),
            SOMEBODY_ELSE
        );
        assert_eq!(kept(), "");
    }
}
