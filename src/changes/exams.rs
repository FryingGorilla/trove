//! Class-specific assessment notices. A list can inherit its date and time
//! from a heading, or a single class can have several dated corrections.
use super::*;

#[derive(Default, Serialize, Deserialize)]
pub struct Issue {
    pub hours: Vec<[String; 2]>,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub classes: Vec<String>,
    pub date: String,
    pub lesson: Lesson,
    pub note: String,
}

fn entry(
    classes: Vec<String>,
    date: NaiveDate,
    start: &str,
    end: &str,
    text: &str,
) -> Option<Entry> {
    let (body, place) = room(text);
    let (subject, teacher) = split_teacher(body);
    let name = subject
        .trim_end_matches([',', ' ', '.'])
        .trim_end_matches(" arvestus")
        .trim();
    if name.is_empty()
        || name.len() > 90
        || name.contains("klassi")
        || name.contains("ei toimu")
        || teacher.is_empty() && !subject.contains("arvestus")
    {
        return None;
    }
    Some(Entry {
        classes,
        date: date.to_string(),
        note: String::new(),
        lesson: Lesson {
            name: name.into(),
            start: start.into(),
            end: end.into(),
            teacher: teacher.trim().into(),
            room: place.into(),
            exam: true,
            weekday: date.weekday().num_days_from_monday() as u8,
            ..Default::default()
        },
    })
}

fn corrections(row: &str, written: NaiveDate, issue: &mut Issue) {
    let Some((at, classes)) = row.match_indices('1').find_map(|(i, _)| {
        let (classes, rest) = class_list(&row[i..]);
        (!classes.is_empty() && rest.starts_with("klassi arvestus")).then_some((i, classes))
    }) else {
        return;
    };
    let text = &row[at..];
    if text.contains("plaan") {
        let Some((_, body)) = text.split_once(':') else {
            return;
        };
        for clause in body.split(" ja ") {
            let Some((when, rest)) = clause
                .split_once(" kl ")
                .or_else(|| clause.split_once(" kell "))
            else {
                continue;
            };
            let Some(date) = date_in(&when.to_lowercase(), written) else {
                continue;
            };
            let Some((time, subject)) = rest.split_once(' ') else {
                continue;
            };
            let (start, end) = time.split_once(['–', '-']).unwrap_or((time, ""));
            let Some(start) = clock(start) else { continue };
            let subject = subject.trim_start_matches("on ");
            if subject.contains("arvestus")
                && let Some(e) = entry(
                    classes.clone(),
                    date,
                    &start,
                    &clock(end).unwrap_or_default(),
                    subject,
                )
            {
                issue.entries.push(e);
            }
        }
    } else if let Some((_, place)) = text.rsplit_once("ruumis ")
        && let Some(date) = date_in(&row.to_lowercase(), written)
    {
        // No time. Change the room only if the teacher identifies an exam.
        let teacher = row[..at].rsplit_once("õp ").map_or("", |(_, t)| t.trim());
        issue.entries.push(Entry {
            date: date.to_string(),
            classes,
            note: row.to_string(),
            lesson: Lesson {
                teacher: teacher.into(),
                room: place.trim_end_matches('.').into(),
                ..Default::default()
            },
        });
    }
}

fn block(rows: &[String], written: NaiveDate, issue: &mut Issue) {
    let mut date = None;
    let mut list: Option<(NaiveDate, String, String)> = None;
    for (i, row) in rows.iter().enumerate() {
        let lower = row.to_lowercase();
        if lower.contains("arvestuste ajal") || lower.starts_with("arvestuste nädalal") {
            let slots = schedule(&rows[i..]);
            if slots.len() == 4
                && slots
                    .iter()
                    .enumerate()
                    .all(|(i, s)| s.period as usize == i + 1)
            {
                issue.hours = slots.into_iter().map(|s| [s.start, s.end]).collect();
            }
            list = None;
        }
        let (classes, body) = class_list(row);
        if !classes.is_empty()
            && let Some((d, ref a, ref b)) = list
        {
            if let Some(e) = entry(classes, d, a, b, body) {
                issue.entries.push(e);
            }
            continue;
        }
        list = None;
        if !lower.contains("arvestus") || lower.contains("järelarvestus") {
            continue;
        }
        if lower.contains("klassi arvestus") {
            corrections(row, written, issue);
        }
        // Only a heading introducing a class list supplies its time.
        let heading = lower
            .rsplit_once("viimane arvestus ")
            .map_or(lower.as_str(), |(_, s)| s);
        if let Some(d) = date_in(heading, written) {
            date = Some(d);
        }
        if (lower.contains("järgmised arvestused")
            || lower.contains("viimane arvestus")
            || lower.contains("viimased arvestused"))
            && let Some(d) = date
            && let Some((_, _, a, b)) = time_ranges(heading).pop()
        {
            list = Some((d, a, b));
        }
    }
}

pub fn read(page: &str, written: NaiveDate) -> Issue {
    let doc = Html::parse_document(page);
    let mut issue = Issue::default();
    for element in doc.select(&select("p,li")) {
        if element
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|p| p.value().name() == "li")
        {
            continue;
        }
        let rows = lines(element);
        if rows.iter().any(|r| r.to_lowercase().contains("arvestus")) {
            block(&rows, written, &mut issue);
        }
    }
    issue
}
