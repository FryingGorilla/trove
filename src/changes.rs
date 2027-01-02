//! Temporary timetable changes. Keep the wording until we know the pupil's
//! timetable, including which of the parallel groups they don't attend.
pub mod exams;

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use scraper::{ElementRef, Html, Node};
use serde::{Deserialize, Serialize};

use crate::school::{Lesson, clock, select};

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Day {
    pub lessons: Vec<Changed>,
    pub notes: Vec<String>,
    pub assessment: Option<crate::school::exams::Assessment>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Changed {
    pub lesson: Lesson,
    /// The original for a replacement, time change or cancellation.
    pub was: Option<Lesson>,
    pub cancelled: bool,
    pub note: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub manual: bool,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Sheet {
    days: BTreeMap<String, Notices>,
}

#[derive(Serialize, Deserialize, Debug, Default)]
struct Notices {
    lines: Vec<Line>,
    hours: Vec<Slot>,
    #[serde(default)]
    hours_note: String,
}

#[derive(Serialize, Deserialize, Debug)]
struct Line {
    classes: Vec<String>,
    text: String,
    kind: Kind,
}

#[derive(Serialize, Deserialize, Debug)]
enum Kind {
    Period(u8, String),
    Off,
    Electives,
    Note,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Slot {
    /// Zero for a timed lesson without a period number.
    period: u8,
    start: String,
    end: String,
    name: String,
    text: String,
}

fn lines(block: ElementRef<'_>) -> Vec<String> {
    let mut text = String::new();
    for node in block.descendants() {
        match node.value() {
            Node::Text(s) => text.push_str(&s.replace(['\r', '\n'], " ")),
            Node::Element(e) if e.name() == "br" => text.push('\n'),
            _ => {}
        }
    }
    text.lines()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .collect()
}

fn digits(s: &str) -> (&str, &str) {
    let rest = s.trim_start_matches(|c: char| c.is_ascii_digit());
    (&s[..s.len() - rest.len()], rest)
}

fn date_in(text: &str, written: NaiveDate) -> Option<NaiveDate> {
    const MONTHS: [&str; 12] = [
        "jaanuar", "veebruar", "märts", "aprill", "mai", "juuni", "juuli", "august", "septembr",
        "oktoobr", "novembr", "detsembr",
    ];
    let mut rest = text;
    while let Some(i) = rest.find(|c: char| c.is_ascii_digit()) {
        let (day, tail) = digits(&rest[i..]);
        let before = rest[..i].trim_end();
        rest = tail;
        let Some(after) = tail.strip_prefix('.') else {
            continue;
        };
        let (month, end) = digits(after);
        rest = end;
        if day.len() > 2
            || before.ends_with(['–', '-', ':'])
            || before.ends_with("kell")
            || before.ends_with("kl")
        {
            continue;
        }
        let m = if month.is_empty() {
            MONTHS
                .iter()
                .position(|m| after.trim_start().starts_with(m))
                .map(|n| n as u32 + 1)
        } else if month.len() <= 2 && !end.trim_start().starts_with(['–', '-']) {
            month.parse().ok()
        } else {
            None
        };
        if let Some(m) = m {
            // The school year starts in September.
            let year = written.year() + i32::from(written.month() >= 9) - i32::from(m >= 9);
            return NaiveDate::from_ymd_opt(year, m, day.parse().ok()?);
        }
    }
    None
}

fn weekday(s: &str) -> bool {
    [
        "esmaspäev",
        "teisipäev",
        "kolmapäev",
        "neljapäev",
        "reede",
        "laupäev",
        "pühapäev",
    ]
    .iter()
    .any(|d| s.starts_with(d))
}

pub fn read(page: &str, written: NaiveDate) -> Sheet {
    let doc = Html::parse_document(page);
    let mut sheet = Sheet::default();
    let mut section = false;
    let mut date = None;
    let mut rows = Vec::new();
    for block in doc.select(&select("h1,h2,h3,h4,h5,h6,p,li")) {
        // A paragraph in a list item is already in its parent's text.
        if block
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|p| p.value().name() == "li")
        {
            continue;
        }
        let heading = block.value().name().starts_with('h');
        let parts = lines(block);
        let Some(first) = parts.first() else { continue };
        let lower = first.to_lowercase();
        let title = lower.contains("muudatus") && lower.contains("tunniplaan") && lower.len() < 150;
        let day = section && weekday(&lower);
        if title || day || (heading && !hours_heading(&lower)) {
            if let Some(d) = date.take() {
                section_rows(sheet.days.entry(d).or_default(), &rows);
            }
            rows.clear();
            if title {
                section = !lower.contains("alates") && !lower.contains("perioodi lõpuni");
            } else if day {
                if !lower.contains("alates") {
                    date = date_in(&lower, written).map(|d| d.to_string());
                    rows.extend(parts.into_iter().skip(1));
                }
            } else {
                section = false;
            }
        } else if date.is_some() {
            rows.extend(parts);
        } else if !section {
            running_text(&mut sheet, &parts, written);
        }
    }
    if let Some(d) = date {
        section_rows(sheet.days.entry(d).or_default(), &rows);
    }
    sheet
}

fn class_list(mut s: &str) -> (Vec<String>, &str) {
    let mut classes = Vec::new();
    loop {
        let (grade, rest) = digits(s);
        if !matches!(grade, "10" | "11" | "12") {
            break;
        }
        let rest = rest.trim_start_matches(['.', ' ']);
        let tail = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let letters = &rest[..rest.len() - tail.len()];
        if letters.is_empty()
            || !letters
                .bytes()
                .all(|c| matches!(c.to_ascii_lowercase(), b'a'..=b'e'))
            || tail.starts_with(char::is_alphabetic)
        {
            break;
        }
        classes.extend(
            letters
                .to_ascii_lowercase()
                .chars()
                .map(|c| format!("{grade}{c}")),
        );
        s = tail.trim_start_matches([' ', ',', ':']);
        if let Some(next) = s.strip_prefix("ja ") {
            s = next.trim_start();
        }
    }
    (classes, s)
}

fn number(s: &str) -> Option<(u8, &str)> {
    let (n, rest) = digits(s);
    let n = n.parse().ok()?;
    (1..=9)
        .contains(&n)
        .then_some((n, rest.trim_start_matches([' ', '.'])))
}

fn periods(s: &str) -> Option<(u8, u8, &str)> {
    let (first, rest) = number(s)?;
    let (last, rest) = match rest.strip_prefix(['–', '-', '—']) {
        Some(s) => number(s.trim_start())?,
        None => (first, rest),
    };
    let tail = rest.strip_prefix("tund")?;
    let tail = tail.strip_prefix('i').unwrap_or(tail);
    (last >= first && !tail.starts_with(char::is_alphabetic)).then_some((
        first,
        last,
        tail.trim_start_matches([' ', ':']),
    ))
}

fn elective(text: &str) -> bool {
    text.contains("valikain") || text.contains("valikkurs")
}

fn off(lower: &str) -> Option<Kind> {
    if elective(lower) && (lower.contains("jääb ära") || lower.contains("tunde ei toimu")) {
        Some(Kind::Electives)
    } else if [
        "õppetööd ei toimu",
        "ainetunde ei toimu",
        "õppetunde ei toimu",
        "ainetunde koolimajas ei toimu",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || lower.starts_with("tunde ei toimu")
    {
        Some(Kind::Off)
    } else {
        None
    }
}

fn hours_heading(lower: &str) -> bool {
    lower.contains("muudetud")
        && (lower.contains("tundide aj")
            || lower.contains("tunniaj")
            || lower.contains("tunniplaan"))
}

fn running_text(sheet: &mut Sheet, rows: &[String], written: NaiveDate) {
    for (i, row) in rows.iter().enumerate() {
        let lower = row.to_lowercase();
        if lower.contains("alates") {
            continue;
        }
        let Some(date) = date_in(&lower, written) else {
            continue;
        };
        if let Some(kind) = off(&lower) {
            // A cancellation may give another date when the electives meet.
            if matches!(kind, Kind::Electives)
                && let Some((_, later)) = lower.split_once("ei toimu")
                && later.contains("toimuvad")
                && let Some(other) = date_in(later, written)
                && other != date
            {
                sheet
                    .days
                    .entry(other.to_string())
                    .or_default()
                    .lines
                    .push(Line {
                        classes: vec![],
                        text: row.clone(),
                        kind: Kind::Note,
                    });
            }
            let before = lower.split("ei toimu").next().unwrap_or_default();
            let scope = before.rsplit_once("sel päeval").map_or(before, |(_, s)| s);
            let mut classes = scope
                .match_indices('1')
                .flat_map(|(i, _)| class_list(&scope[i..]).0)
                .collect::<Vec<_>>();
            classes.sort();
            classes.dedup();
            if !classes.is_empty() || !before.contains("klassi") {
                sheet
                    .days
                    .entry(date.to_string())
                    .or_default()
                    .lines
                    .push(Line {
                        classes,
                        kind,
                        text: row.clone(),
                    });
            }
        }
        if hours_heading(&lower) || (i == 0 && rows.len() > 1) {
            let hours = schedule(&rows[i..]);
            if !hours.is_empty() {
                let day = sheet.days.entry(date.to_string()).or_default();
                if day.hours.is_empty() {
                    day.hours_note = short_notice(row);
                    day.hours = hours;
                }
            }
        }
    }
}

fn short_notice(row: &str) -> String {
    row.split_once(". ")
        .filter(|(head, _)| hours_heading(&head.to_lowercase()))
        .map_or_else(|| row.into(), |(head, _)| format!("{head}."))
}

fn general(s: &str) -> bool {
    s.starts_with("kell ")
        || s.contains("söögivahetund")
        || hours_heading(s)
        || s.starts_with("ainetunde ei toimu")
        || s.starts_with("õppetööd ei toimu")
        || s.starts_with("valik") && off(s).is_some()
        || !time_ranges(s).is_empty()
            && (periods(s).is_some()
                || s.starts_with(|c: char| c.is_ascii_digit()) && s.contains(" tund"))
}

fn group(s: &str) -> bool {
    let Some((code, rest)) = s.split_once(' ') else {
        return false;
    };
    code.chars().take_while(|c| c.is_uppercase()).count() >= 2
        && code.chars().all(|c| c.is_uppercase() || c.is_ascii_digit())
        && periods(rest).is_some()
}

fn section_rows(day: &mut Notices, rows: &[String]) {
    let mut previous = Vec::new();
    let mut i = 0;
    while let Some(row) = rows.get(i) {
        i += 1;
        let (classes, rest) = class_list(row);
        let grade = ["10.", "11.", "12."]
            .iter()
            .find(|g| row.starts_with(&format!("{g} klass")));
        if group(row) {
            previous.clear();
            day.lines.push(Line {
                classes: vec![],
                text: row.clone(),
                kind: Kind::Note,
            });
            continue;
        }
        if !classes.is_empty() {
            previous = classes;
        } else if let Some(grade) = grade {
            previous = ('a'..='e')
                .map(|c| format!("{}{c}", grade.trim_end_matches('.')))
                .collect();
        } else if previous.is_empty() || periods(rest).is_none() || general(&row.to_lowercase()) {
            previous.clear();
            if let Some(kind) = off(&row.to_lowercase()) {
                day.lines.push(Line {
                    classes: vec![],
                    text: row.clone(),
                    kind,
                });
            }
            continue;
        }

        // A line break may be in the middle of a name or even a parenthesis.
        let mut text = row.clone();
        let offset = row.len() - rest.len();
        while let Some(next) = rows.get(i) {
            let lower = next.to_lowercase();
            if !class_list(next).0.is_empty()
                || group(next)
                || next.contains(". klasside ")
                || periods(next).is_some_and(|(_, _, s)| !s.starts_with(')'))
                || general(&lower)
                || next.starts_with("Tähelepanu")
            {
                break;
            }
            text.push(' ');
            text.push_str(next);
            i += 1;
        }
        let rest = text[offset..].trim();
        if let Some((a, b, body)) = periods(rest) {
            for n in a..=b {
                day.lines.push(Line {
                    classes: previous.clone(),
                    text: text.clone(),
                    kind: Kind::Period(n, body.into()),
                });
            }
        } else {
            let kind = off(&rest.to_lowercase()).unwrap_or(Kind::Note);
            day.lines.push(Line {
                classes: previous.clone(),
                text,
                kind,
            });
        }
    }
    let start = rows
        .iter()
        .position(|s| {
            general(&s.to_lowercase())
                && (hours_heading(&s.to_lowercase()) || !time_ranges(s).is_empty())
        })
        .unwrap_or(0);
    let hours = schedule(&rows[start..]);
    if !hours.is_empty() {
        day.hours_note = short_notice(&rows[start]);
        day.hours = hours;
    }
}

fn time_ranges(row: &str) -> Vec<(usize, usize, String, String)> {
    let time_char = |c: char| c.is_ascii_digit() || matches!(c, '.' | ':');
    row.match_indices(['–', '-', '—'])
        .filter_map(|(i, dash)| {
            let left = row[..i].trim_end();
            let right = row[i + dash.len()..].trim_start();
            let a = left.trim_end_matches(time_char).len();
            let len = right.len() - right.trim_start_matches(time_char).len();
            let start = clock(&left[a..])?;
            let end = clock(right[..len].trim_end_matches('.'))?;
            (start < end).then_some((a, row.len() - right.len() + len, start, end))
        })
        .collect()
}

fn label(s: &str) -> Option<(u8, String)> {
    let s = s
        .rsplit_once(':')
        .map_or(s, |(_, tail)| tail)
        .trim_matches([' ', '-', '–', ',']);
    let s = s.trim_start_matches("tunniplaanis ").trim_start();
    if let Some((n, _, _)) = periods(s) {
        return Some((n, String::new()));
    }
    let s = s.trim_end_matches("kell").trim_end_matches("kl").trim();
    let lower = s.to_lowercase();
    if lower.contains("vahetund") || lower.contains("söök") || lower.contains("lõuna") {
        return None;
    }
    let (name, rest) = s.split_once(" tund")?;
    if rest.starts_with(char::is_alphabetic) || lower.contains("jääb ära") {
        return None;
    }
    if name.is_empty() || name.split_whitespace().count() > 4 {
        return None;
    }
    Some((0, format!("{} tund", name.trim())))
}

fn schedule(rows: &[String]) -> Vec<Slot> {
    let mut slots: Vec<Slot> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        // A second notice can start in the very same list item.
        if i > 0 && hours_heading(&row.to_lowercase()) {
            break;
        }
        if off(&row.to_lowercase()).is_some() {
            continue;
        }
        if !class_list(row).0.is_empty() || group(row) {
            break;
        }
        let ranges = time_ranges(row);
        let Some((a, ..)) = ranges.first() else {
            continue;
        };
        let before = label(&row[..*a]).is_some();
        for (j, (a, b, start, end)) in ranges.iter().enumerate() {
            if j > 0 && ranges[j - 1].1 > *a || ranges.get(j + 1).is_some_and(|r| r.0 < *b) {
                continue;
            }
            let desc = if before {
                &row[if j == 0 { 0 } else { ranges[j - 1].1 }..*a]
            } else {
                &row[*b..ranges.get(j + 1).map_or(row.len(), |r| r.0)]
            };
            let Some((period, name)) = label(desc) else {
                continue;
            };
            if period != 0 && slots.iter().any(|s| s.period == period) {
                continue;
            }
            slots.push(Slot {
                period,
                name,
                start: start.clone(),
                end: end.clone(),
                text: row.clone(),
            });
        }
    }
    if slots.iter().filter(|s| s.period != 0).count() < 2 {
        slots.clear()
    }
    slots
}

fn bells(weekday: u8, period: u8) -> Option<(&'static str, &'static str)> {
    match (weekday, period) {
        (0, 1) => Some(("08:00", "09:15")),
        (0, 2) => Some(("09:20", "10:35")),
        (0, 3) => Some(("11:10", "12:25")),
        (0, 4) => Some(("13:00", "14:15")),
        (_, 1) => Some(("08:15", "09:30")),
        (_, 2) => Some(("09:40", "10:55")),
        (_, 3) => Some(("11:30", "12:45")),
        (_, 4) => Some(("13:20", "14:35")),
        (_, 5) => Some(("14:45", "16:00")),
        _ => None,
    }
}

impl Changed {
    pub(crate) fn new(lesson: Lesson) -> Self {
        Self {
            lesson,
            was: None,
            cancelled: false,
            note: String::new(),
            id: String::new(),
            manual: false,
        }
    }

    fn annotate(&mut self, text: &str) {
        if !self.note.is_empty() {
            self.note.push('\n');
        }
        self.note.push_str(text);
    }

    fn retime(&mut self, slot: &Slot) {
        self.lesson.start.clone_from(&slot.start);
        self.lesson.end.clone_from(&slot.end);
        self.annotate(&slot.text);
    }
}

fn split_teacher(s: &str) -> (&str, &str) {
    if let Some(t) = s.strip_prefix("õp ") {
        return ("", t);
    }
    s.split_once(" õp ").unwrap_or((s, ""))
}

fn subject_matches(name: &str, left: &str) -> bool {
    let a = name.to_lowercase();
    let (b, _) = split_teacher(left);
    let b = b
        .split('(')
        .next()
        .unwrap_or_default()
        .trim_matches([' ', ',']);
    let mut words = b.split_whitespace();
    !a.is_empty()
        && a.split_whitespace().all(|w| {
            words.next().is_some_and(|v| {
                w == v
                    || (v.ends_with('.') && w.starts_with(v.trim_end_matches('.')))
                    || (w.ends_with('.') && v.starts_with(w.trim_end_matches('.')))
            })
        })
}

fn mentions(left: &str, teacher: &str) -> bool {
    let teacher = teacher.to_lowercase();
    let Some(surname) = teacher.rsplit([' ', '.']).find(|s| !s.is_empty()) else {
        return false;
    };
    left.split(|c: char| !c.is_alphabetic() && c != '-')
        .any(|w| {
            w.strip_prefix(surname).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "" | "e" | "i" | "a" | "u" | "le" | "ga" | "l" | "il" | "el" | "al" | "ul"
                )
            })
        })
        || teacher.contains('.')
            && left
                .replace(' ', "")
                .split([',', '/', '('])
                .any(|part| part.ends_with(&teacher.replace(' ', "")))
}

// Match against the originals even after another line changed a teacher.
// Otherwise a substitute can pick up the changes for their own group too.
fn targets(usual: &[Lesson], left: &str, announcement: bool) -> (Vec<usize>, bool) {
    let mut found = Vec::new();
    let mut partial = false;
    for (i, l) in usual.iter().enumerate() {
        let mut teachers = l
            .teacher
            .split('/')
            .filter(|s| !s.trim().is_empty())
            .peekable();
        if teachers.peek().is_none() {
            continue;
        }
        let hits: Vec<_> = teachers.map(|t| mentions(left, t.trim())).collect();
        if hits.contains(&true) {
            found.push(i);
            partial |= hits.contains(&false);
        }
    }
    if found.is_empty() {
        let explicit = split_teacher(left).1;
        for (i, l) in usual.iter().enumerate() {
            if left.is_empty()
                || left.starts_with('(') && left.contains(&format!("({})", l.room))
                || (explicit.is_empty() || l.teacher.is_empty()) && subject_matches(&l.name, left)
            {
                found.push(i);
            }
        }
        // An announcement gives the new subject, so it needn't match the old one.
        if found.is_empty() && announcement && !usual.is_empty() {
            if !explicit.is_empty() && usual.iter().any(|l| subject_matches(&l.name, left)) {
                return (found, false);
            }
            found.extend(0..usual.len());
        }
    }
    (found, partial)
}

fn parallel(s: &str) -> bool {
    let (subject, teacher) = split_teacher(s);
    subject.contains('/')
        || teacher.contains("õp ")
        || teacher.contains(") ja ")
        || teacher.contains(") /")
        || teacher.contains(")/")
        || s.contains("rühma")
        || s.starts_with('(') && s.contains(" õp ")
}

fn room(s: &str) -> (&str, &str) {
    let Some((before, last)) = s.rsplit_once('(') else {
        return (s, "");
    };
    let Some((inside, _)) = last.split_once(')') else {
        return (s, "");
    };
    let place = inside
        .split(',')
        .map(str::trim)
        .find(|p| p.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(inside);
    (before.trim(), place)
}

fn replacement(l: &mut Lesson, right: &str) -> bool {
    let (body, place) = room(right);
    let (name, teacher) = split_teacher(body);
    let name = name.trim_matches([' ', ',']);
    let substitute = name.ends_with("asendab");
    if substitute && teacher.is_empty() || name.is_empty() && teacher.is_empty() && place.is_empty()
    {
        return false;
    }
    if !substitute && !name.is_empty() {
        l.name = name.into();
        l.teacher.clear();
        l.room.clear();
    }
    if !teacher.is_empty() {
        let teacher = teacher.split('(').next().unwrap_or_default().trim();
        l.teacher = teacher
            .split('/')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("/");
    }
    if !place.is_empty() {
        l.room = place.into();
    }
    !l.name.is_empty()
}

fn entry(day: &mut Day, usual: &[Lesson], weekday: u8, n: u8, body: &str, text: &str) {
    let arrow = body.split_once(['→', '⟶']);
    let (left, right) = arrow.unwrap_or_else(|| {
        body.find("asendab")
            .map_or((body, body), |i| (&body[..i], &body[i..]))
    });
    let lower = right.trim().to_lowercase();
    let cancel = lower.starts_with("jääb ära")
        || lower.starts_with("tund jääb ära")
        || lower.starts_with("ei toimu")
        || arrow.is_none() && lower.contains("jääb ära");
    let announcement = arrow.is_none() && !cancel && !lower.contains("asendab");
    let left = left.trim().to_lowercase();
    let left = left.split("jääb ära").next().unwrap_or_default().trim();
    let left = if left == "ei toimu" { "" } else { left };
    let (mut indices, partial) = targets(usual, left, announcement);
    // Each arrow may refer to a different group, including one hidden from view.
    if right.contains(['→', '⟶']) {
        for part in right.split(['→', '⟶']).rev().skip(1) {
            let other = part.rsplit(['/', ')']).next().unwrap_or_default().trim();
            indices.extend(targets(usual, &other.to_lowercase(), false).0);
        }
        indices.sort();
        indices.dedup();
    }
    let unclear = partial
        || indices.len() > 1
        || right.contains(['→', '⟶'])
        || parallel(left)
        || !cancel
            && (parallel(&lower)
                || lower.starts_with("tunnid toimuvad")
                || lower.contains("õppekäigul"))
        || lower.contains("jääb ära") && !cancel;

    if indices.is_empty() {
        if !usual.is_empty() {
            return;
        }
        let mut lesson = Lesson {
            weekday,
            period: n,
            start: String::new(),
            end: String::new(),
            ..Default::default()
        };
        if !unclear
            && !cancel
            && (announcement || arrow.is_some())
            && replacement(&mut lesson, right.trim())
        {
            if let Some((a, b)) = bells(weekday, n) {
                lesson.start = a.into();
                lesson.end = b.into();
            }
            let mut item = Changed::new(lesson);
            item.annotate(text);
            day.lessons.push(item);
        } else if !day.notes.iter().any(|s| s == text) {
            day.notes.push(text.into());
        }
        return;
    }
    for i in indices {
        let item = &mut day.lessons[i];
        item.annotate(text);
        if !unclear {
            if cancel {
                item.cancelled = true;
            } else {
                replacement(&mut item.lesson, right.trim());
            }
        }
    }
}

fn apply_hours(day: &mut Day, slots: &[Slot], note: &str, newer: bool) {
    if slots.is_empty() {
        return;
    }
    let moved = slots.iter().find(|s| elective(&s.name.to_lowercase()));
    for item in &mut day.lessons {
        let n = item.lesson.period;
        let slot = if elective(&item.lesson.name.to_lowercase()) {
            moved
        } else {
            None
        }
        .or_else(|| slots.iter().find(|s| s.period == n));
        if let Some(slot) = slot {
            if item.lesson.start != slot.start || item.lesson.end != slot.end {
                item.retime(slot);
            }
        } else if !newer && !item.cancelled {
            item.cancelled = true;
            item.annotate(if note.is_empty() {
                &slots[0].text
            } else {
                note
            });
        }
    }
}

fn extras(day: &mut Day, slots: &[Slot], weekday: u8) {
    for slot in slots
        .iter()
        .filter(|s| s.period == 0 && !elective(&s.name.to_lowercase()))
    {
        let mut item = Changed::new(Lesson {
            weekday,
            period: 0,
            name: slot.name.clone(),
            ..Default::default()
        });
        item.retime(slot);
        day.lessons.push(item);
    }
}

impl Line {
    fn announcement(&self) -> bool {
        matches!(&self.kind,Kind::Period(_,s) if !s.contains(['→','⟶']) && !s.contains("jääb ära"))
    }
}

pub fn apply(
    date: NaiveDate,
    class: &str,
    usual: &[Lesson],
    hidden: &[String],
    sheets: &[Sheet],
) -> Day {
    let class = class.to_lowercase().replace(['.', ' '], "");
    let weekday = date.weekday().num_days_from_monday() as u8;
    let date = date.to_string();
    let mut result = Day::default();
    let mut entries: BTreeMap<u8, (usize, Vec<&Line>)> = BTreeMap::new();
    for lesson in usual {
        entries.entry(lesson.period).or_insert((usize::MAX, vec![]));
    }
    let mut hours = None;
    let mut off = None;
    let mut electives = None;
    for (i, sheet) in sheets.iter().enumerate() {
        let Some(day) = sheet.days.get(&date) else {
            continue;
        };
        if !day.hours.is_empty() {
            hours.get_or_insert((i, day.hours.as_slice(), day.hours_note.as_str()));
        }
        for line in &day.lines {
            if !line.classes.is_empty() && !line.classes.contains(&class) {
                continue;
            }
            match line.kind {
                Kind::Off => {
                    off.get_or_insert((i, line));
                }
                Kind::Electives => {
                    electives.get_or_insert((i, line));
                }
                Kind::Note => {
                    if !result.notes.contains(&line.text) {
                        result.notes.push(line.text.clone());
                    }
                }
                Kind::Period(n, _) => {
                    let (issue, lines) = entries.entry(n).or_default();
                    if lines.is_empty() || *issue == i {
                        *issue = i;
                        lines.push(line);
                    }
                }
            }
        }
    }
    let (schedule_issue, slots, note) = hours.unwrap_or((usize::MAX, &[], ""));
    let mut slots = slots.to_vec();
    if let Some(last) = slots.iter().max_by_key(|s| s.period)
        && let Some(n) = last.period.checked_add(1)
        && let Some((issue, lines)) = entries.get(&n)
        && *issue <= schedule_issue
        && lines.iter().any(|line| line.announcement())
    {
        // The class programme can fill in the details of an unnumbered last lesson.
        let end = last.end.clone();
        if let Some(extra) = slots
            .iter_mut()
            .find(|s| s.period == 0 && !elective(&s.name) && s.start >= end)
        {
            extra.period = n;
        }
    }
    for (n, (issue, lines)) in entries {
        let original: Vec<_> = usual.iter().filter(|l| l.period == n).cloned().collect();
        let mut day = Day {
            lessons: original.iter().cloned().map(Changed::new).collect(),
            ..Default::default()
        };
        if let Some((_, line)) = off.filter(|(i, _)| *i <= issue) {
            for item in &mut day.lessons {
                item.cancelled = true;
                item.annotate(&line.text);
            }
        } else {
            for line in lines {
                if let Kind::Period(_, body) = &line.kind {
                    entry(&mut day, &original, weekday, n, body, &line.text);
                }
            }
        }
        if let Some((_, line)) = electives.filter(|(i, _)| *i <= issue) {
            for item in &mut day.lessons {
                if elective(&item.lesson.name.to_lowercase()) {
                    item.cancelled = true;
                    item.annotate(&line.text);
                }
            }
        }
        apply_hours(&mut day, &slots, note, issue < schedule_issue);
        for (i, mut item) in day.lessons.into_iter().enumerate() {
            if let Some(old) = original.get(i) {
                if hidden.contains(&old.key()) {
                    continue;
                }
                if item.lesson != *old || item.cancelled {
                    item.was = Some(old.clone());
                }
            } else if hidden.contains(&item.lesson.key()) {
                continue;
            }
            result.lessons.push(item);
        }
        for note in day.notes {
            if !result.notes.contains(&note) {
                result.notes.push(note);
            }
        }
    }
    if off.is_none_or(|(i, _)| i > schedule_issue) {
        extras(&mut result, &slots, weekday);
    }
    result
        .lessons
        .sort_by(|a, b| a.lesson.start.cmp(&b.lesson.start));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date() -> NaiveDate {
        NaiveDate::from_ymd_opt(2028, 11, 7).unwrap()
    }

    fn sheet(rows: &str) -> Sheet {
        read(
            &format!(
                "<h2>Tunniplaani muudatused</h2><h3>Teisipäev, 07.11</h3><p class='tunniplaan'>{rows}</p>"
            ),
            date(),
        )
    }

    fn lesson(period: u8, name: &str, teacher: &str) -> Lesson {
        let (start, end) = bells(1, period).unwrap();
        Lesson {
            period,
            weekday: 1,
            start: start.into(),
            end: end.into(),
            name: name.into(),
            teacher: teacher.into(),
            room: "406".into(),
            exam: false,
        }
    }

    fn one(rows: &str, l: &Lesson) -> Changed {
        let d = apply(date(), "10a", std::slice::from_ref(l), &[], &[sheet(rows)]);
        assert_eq!(d.lessons.len(), 1);
        d.lessons.into_iter().next().unwrap()
    }

    #[test]
    fn wrapped_entries_and_class_lists() {
        let s = sheet(
            "<b>10.a, 10. b ja 10.C</b>&nbsp;1.–2. tund keeled õp K.<br>Kask ⟶<br>tants õp<br>L. Säde (408, koos külalistega)<br>3. tund matk õp L. Säde (õues)<br>11.bcd 1. tund jääb ära",
        );
        let s: Sheet = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        let usual = [
            lesson(1, "keeled", "K. Kask"),
            lesson(2, "keeled", "K. Kask"),
        ];
        for c in ["10a", "10b", "10.C"] {
            let d = apply(date(), c, &usual, &[], std::slice::from_ref(&s));
            assert_eq!(d.lessons.len(), 3);
            for (i, l) in d.lessons[..2].iter().enumerate() {
                assert_eq!(l.was.as_ref(), Some(&usual[i]));
                assert_eq!(l.lesson.teacher, "L. Säde");
                assert_eq!(l.lesson.name, "tants");
                assert_eq!(l.lesson.room, "408");
                assert!(l.note.contains("K. Kask ⟶ tants"));
            }
            assert_eq!(d.lessons[2].lesson.start, "11:30");
            assert!(d.lessons[2].was.is_none());
            assert!(!d.lessons[2].note.is_empty());
        }
        for c in ["11b", "11c", "11d", "11a"] {
            assert_eq!(
                apply(date(), c, &usual, &[], std::slice::from_ref(&s)).lessons[0].cancelled,
                c != "11a"
            );
        }
    }

    #[test]
    fn hidden_and_other_groups() {
        let a = lesson(1, "tants", "K. Kask");
        let b = lesson(1, "tants", "L. Säde");
        let s = sheet(
            "10a 1. tund tants õp L. Säde jääb ära<br>1.tund tants õp O. Udu ⟶ (412)<br>1. tund tants õp K. Kask → asendab õp L. Säde (419)",
        );
        let d = apply(date(), "10a", &[a.clone(), b.clone()], &[b.key()], &[s]);
        // The replacement teacher also teaches the hidden group.
        assert_eq!(d.lessons.len(), 1);
        assert_eq!(d.lessons[0].lesson.teacher, b.teacher);
        assert_eq!(d.lessons[0].lesson.room, "419");
        assert!(!d.lessons[0].cancelled);
        assert!(!d.lessons[0].note.contains("jääb"));
        assert!(d.notes.is_empty());
        let d = one("10a 1. tund tants õp O. Udu jääb ära", &a);
        assert!(d.note.is_empty());
    }

    #[test]
    fn multiple_teachers_and_arrows() {
        let l = lesson(2, "tants", "K. Kask/L. Säde");
        for rows in [
            "10.a 2. tund tants õp K. Kask ⟶ jääb ära",
            "10.a 2. tund tants õp K. Kask / rütm õp L. Säde → mäng",
            "10.a 2. tund tants → rütm õp K. Kask (404) / laul õp L. Säde (417)",
            "10.a 2. tund tants → (404) / laul → (417)",
        ] {
            let c = one(rows, &l);
            assert!(!c.cancelled && c.was.is_none());
            assert_eq!(c.note, rows);
            assert_eq!(c.lesson, l);
        }
        let c = one("10.a 2. tund tants õp K. Kask/L. Säde → laul", &l);
        assert_eq!(c.lesson.name, "laul");
        assert!(c.lesson.room.is_empty() && c.lesson.teacher.is_empty());
    }

    #[test]
    fn match_the_left_and_preserve_unaffected_fields() {
        let l = lesson(2, "matemaatika", "M. Pilv");
        let c = one("10.a 2. tund matem. (406) → (411)", &l);
        assert_eq!(c.lesson.room, "411");
        assert_eq!(c.lesson.teacher, l.teacher);
        assert!(one("10.a 2. tund õp M. Pilve tund jääb ära", &l).cancelled);
        let c = one("10.a 2. tund matem. õp M. Pilv ⟶ asendab õp K. Kask", &l);
        assert_eq!(c.lesson.teacher, "K. Kask");
        assert_eq!(c.lesson.room, "406");
        assert_eq!(c.lesson.name, l.name);
        let c = one("10.a 2. tund mudeliehitus õp K. Kask (410)", &l);
        assert_eq!(c.lesson.name, "mudeliehitus");
        assert_eq!(c.lesson.start, l.start);
        assert_eq!(c.was, Some(l));
    }

    #[test]
    fn class_notes_and_group_codes() {
        let d = apply(
            date(),
            "10a",
            &[lesson(3, "laul", "")],
            &[],
            &[sheet(
                "10.a kohtumine lõuna ajal<br>XY9 3. tund jääb ära<br>11.a õhtune matk",
            )],
        );
        assert_eq!(
            d.notes,
            ["10.a kohtumine lõuna ajal", "XY9 3. tund jääb ära"]
        );
        assert!(!d.lessons[0].cancelled);
    }

    #[test]
    fn a_wrapped_trip_is_only_for_the_named_classes() {
        let s = sheet(
            "11.a ja 10.a külastavad<br>näitust, ainetunde koolimajas ei toimu.<br>11.b koguneb pargis",
        );
        let usual = [lesson(1, "laul", "")];
        for c in ["10a", "11a", "11b", "12a"] {
            let d = apply(date(), c, &usual, &[], std::slice::from_ref(&s));
            assert_eq!(d.lessons[0].cancelled, matches!(c, "10a" | "11a"));
        }
    }

    #[test]
    fn lasting_changes_and_unrelated_sections() {
        let s = sheet(
            "10a 1. tund laul</p><h3>Kolmapäev, alates 08.11</h3><p>10a 1. tund jääb ära</p><h2>Varia</h2><h3>Reede, 10.11</h3><p>10a 3. tund laul",
        );
        assert_eq!(s.days.len(), 1);
        assert_eq!(s.days[&date().to_string()].lines.len(), 1);
    }

    #[test]
    fn prose_and_new_year() {
        let s=read("<li>7. novembril on matkapäev. Sel päeval 11.a ja 10. b klassi õpilastel õppetunde ei toimu.</li>
            <p>Esmaspäeval, 8. jaanuaril õppetööd ei toimu. 10.a ootab külalisi.</p>",date());
        let usual = [lesson(1, "laul", "")];
        for c in ["10a", "10b", "11a"] {
            let at =
                |date| apply(date, c, &usual, &[], std::slice::from_ref(&s)).lessons[0].cancelled;
            assert_eq!(at(date()), c != "10a");
            assert!(at(NaiveDate::from_ymd_opt(2029, 1, 8).unwrap()));
            assert!(!at(NaiveDate::from_ymd_opt(2028, 1, 8).unwrap()));
        }
    }

    #[test]
    fn newer_wins_only_where_it_speaks() {
        let old = sheet("10a 1.–2. tund jääb ära<br>3. tund matk (õues)");
        let new = sheet("10.a 1. tund mäng<br>11.b 2. tund laul");
        let d = apply(
            date(),
            "10a",
            &[lesson(1, "laul", ""), lesson(2, "laul", "")],
            &[],
            &[new, old],
        );
        assert_eq!(d.lessons.len(), 3);
        assert_eq!(d.lessons[0].lesson.name, "mäng");
        assert!(d.lessons[1].cancelled);
        assert_eq!(d.lessons[2].lesson.name, "matk");
    }

    #[test]
    fn hours_in_prose_and_no_date_leak() {
        let s = read(
            "<li>9. novembril on proov.<br>7.11 on tunniajad muudetud:<br>
            kell 8.20-9.10 tunniplaanis 1. tund kell 09.25–10.15 tunniplaanis 2.tund<br>
            I söögivahetund kell 10.45–11.50 4. tund tunniplaanis<br>
            12.00–12.40 ühine tund saalis<br>12.40–13.30 lõuna<br>
            Hiljem on tundide ajad muudetud:<br>1. tund 9.00–11.00<br>3. tund 12.00–14.00</li>",
            date(),
        );
        assert_eq!(s.days.len(), 1);
        let d = apply(
            date(),
            "10a",
            &[
                lesson(1, "laul", ""),
                lesson(2, "laul", ""),
                lesson(3, "mäng", ""),
                lesson(4, "tants", ""),
            ],
            &[],
            &[s],
        );
        assert_eq!(d.lessons.len(), 5);
        assert_eq!(d.lessons[0].lesson.start, "08:20");
        assert_eq!(d.lessons[1].lesson.start, "09:25");
        assert!(
            d.lessons
                .iter()
                .any(|c| c.cancelled && c.lesson.period == 3)
        );
        assert_eq!(d.lessons.last().unwrap().lesson.name, "ühine tund");
        assert!(d.lessons.iter().all(|l| !l.note.is_empty()));
    }

    #[test]
    fn short_or_undated_schedules_do_nothing() {
        for page in [
            "<p>Tundide ajad on muudetud<br>1. tund 08.00–9.00<br>2. tund 9.10–10.00</p>",
            "<li>07.11 muudetud tunniplaan<br>1. tund 08.00–9.00<br>1. tund 8.00–9.00</li>",
            "<p>31.11 tunniajad muudetud<br>1. tund 8.00–9.00<br>2. tund 9.00–10.00</p>",
        ] {
            assert!(read(page, date()).days.is_empty());
        }
    }

    #[test]
    fn elective_moves_only_for_those_who_have_it() {
        let s = sheet(
            "Tunniajad muudetud: valikainete tund 8.25–9.05<br>
            1. tund 9.15–10.05 2. tund 10.20–11.10<br>11.a 2. tund tants",
        );
        let choice = lesson(5, "valikained", "");
        let d = apply(
            date(),
            "11a",
            std::slice::from_ref(&choice),
            &[],
            std::slice::from_ref(&s),
        );
        assert_eq!(d.lessons.len(), 2);
        assert_eq!(d.lessons[0].lesson.start, "08:25");
        assert!(!d.lessons[0].cancelled);
        assert_eq!(d.lessons[1].lesson.start, "10:20");
        assert!(apply(date(), "11b", &[], &[], &[s]).lessons.is_empty());
        for rows in [
            "Valikainete tund jääb ära.",
            "Valikkursuste tunde ei toimu.",
        ] {
            assert!(one(rows, &choice).cancelled);
            assert!(!one(rows, &lesson(5, "laul", "")).cancelled);
        }
    }

    #[test]
    fn new_lessons_and_general_hours_do_not_run_together() {
        let s = sheet(
            "10a 2. tund mäng → laul õp K. Kask (418)<br>kell 8.00–9.00 tunniplaanis 1. tund<br>II söögivahetund kell 9.40–10.30 tunniplaanis 2. tund",
        );
        let d = apply(date(), "10a", &[lesson(3, "kunst", "")], &[], &[s]);
        assert_eq!(d.lessons[0].lesson.name, "laul");
        assert_eq!(d.lessons[0].lesson.end, "10:30");
        assert!(!d.lessons[0].note.contains("8.00"));
        assert!(d.lessons[1].cancelled);
        assert!(d.lessons[1].note.lines().count() == 1);
    }

    #[test]
    fn rescheduled_electives_get_a_note_on_the_new_day() {
        let s = read(
            "<li>7. novembril valikkursuste tunde ei toimu. Need toimuvad 9. novembril kell 14.30.</li>",
            date(),
        );
        let d = apply(date() + chrono::Days::new(2), "12e", &[], &[], &[s]);
        assert_eq!(d.notes.len(), 1);
        assert!(d.notes[0].contains("14.30"));
    }

    #[test]
    fn malformed_text_and_overlapping_clocks() {
        for s in [
            "",
            "💡<li>9.9. ü</p>",
            "10.a 2. tund õp Ü. Õ<br>→",
            "8.00-9.00-10.00 2. tund",
            "11.õ 1. tund (",
            "10.a 1.–99999999999. tund",
            "10.a 2. tund →→→",
        ] {
            let _ = apply(date(), "10a", &[], &[], &[sheet(s)]);
        }
    }
}
