//! Assessment plans belong to a class and one dated span, even after the
//! site goes back to offering only the ordinary timetable.
mod workbook;

use super::*;
use crate::changes::{Changed, exams::Issue};

const FILES: &str = "/veeb/tunniplaanikoostaja/uploads/";
type Hours = Vec<[String; 2]>;

#[derive(Debug, Serialize, Deserialize)]
pub struct Assessment {
    pub from: String,
    pub hours: Hours,
    pub source: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Plans {
    hours: Hours,
    weeks: BTreeMap<String, Plan>,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    dates: Off,
    hours: Hours,
    source: String,
    lessons: Vec<Lesson>,
}

pub(super) fn notices(conn: &Connection) -> BTreeMap<String, Issue> {
    cached(conn, "exam_notices").0
}

fn weeks(conn: &Connection, class: &str) -> Vec<Off> {
    let (known, at): (Vec<Off>, _) = cached(conn, &format!("assessments:{class}"));
    // Keep using the previous cache while upgrading, if it belongs to this class.
    if at == 0 && cached::<Timetable>(conn, "timetable").0.class == class {
        return cached(conn, "assessments").0;
    }
    known
}

fn default_hours() -> Hours {
    [
        ("08:30", "10:00"),
        ("10:30", "12:00"),
        ("12:30", "14:00"),
        ("14:30", "16:00"),
    ]
    .map(|(a, b)| [a.into(), b.into()])
    .into()
}

fn hours(page: &str) -> Option<Hours> {
    let doc = Html::parse_document(page);
    let heading = doc
        .select(&select(".htg-tp-times__label"))
        .find(|h| words(*h).to_lowercase().starts_with("arvest"))?;
    let list = heading.next_siblings().find_map(ElementRef::wrap)?;
    let found: Hours = list
        .select(&select(".htg-tp-times__range"))
        .filter_map(|item| {
            let s = words(item);
            let (a, b) = s.split_once(['–', '-'])?;
            let (a, b) = (clock(a)?, clock(b)?);
            (a < b).then_some([a, b])
        })
        .collect();
    (found.len() == 4).then_some(found)
}

fn exam_name(name: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .any(|w| {
            matches!(
                w,
                "arvestus" | "eksam" | "exam" | "test" | "assessment" | "arv"
            )
        })
}

fn identify(lesson: &mut Lesson) {
    lesson.exam = exam_name(&lesson.name);
    if lesson.name.to_lowercase().ends_with(" arvestus") {
        lesson.name.truncate(lesson.name.len() - " arvestus".len());
    }
}

fn special(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("arvest")
        || lower.contains("eksam")
        || lower
            .split(|c: char| !c.is_alphabetic())
            .any(|w| w == "arv")
}

fn is_plan(name: &str, found: &[Lesson]) -> bool {
    let long = found
        .iter()
        .filter(|l| {
            let minutes = |s: &str| chrono::NaiveTime::parse_from_str(s, "%H:%M").ok();
            minutes(&l.start)
                .zip(minutes(&l.end))
                .is_some_and(|(a, b)| (b - a).num_minutes() >= 90)
        })
        .count();
    special(name)
        || !found.is_empty()
            && (long * 2 >= found.len()
                || found.iter().any(|l| special(&l.name))
                || found.iter().filter(|l| exam_name(&l.name)).count() * 2 >= found.len())
}

// A label may give the exact span, a period number, or just "Arvestused".
// Never project a weekly template into another assessment period.
fn span<'a>(weeks: &'a [Off], title: &str, today: NaiveDate) -> Option<&'a Off> {
    let lower = title.to_lowercase();
    let label = lower.trim_start();
    let n = label.split(|c: char| !c.is_alphanumeric()).next()?;
    let numbered = ["i", "ii", "iii", "iv", "v"]
        .iter()
        .position(|&s| s == n)
        .or_else(|| {
            n.trim_end_matches('p')
                .parse::<usize>()
                .ok()?
                .checked_sub(1)
                .filter(|i| *i < 5)
        });
    for (i, dash) in label.match_indices(['–', '-', '—']) {
        let mut numbers = label[i + dash.len()..].trim_start().split('.');
        let Some(last) = numbers.next().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let Some(month) = numbers
            .next()
            .and_then(|n| n.split_whitespace().next()?.parse::<u32>().ok())
        else {
            continue;
        };
        if month <= 12 {
            return weeks
                .iter()
                .find(|w| day(&w.to).is_some_and(|d| d.day() == last && d.month() == month));
        }
    }
    if let Some(i) = numbered {
        return weeks.get(i);
    }
    weeks.iter().find(|w| {
        day(&w.from).is_some_and(|d| d <= today + Days::new(28)) && w.to >= today.to_string()
    })
}

fn file(index: &str, week: &Off, period: usize) -> Option<String> {
    let d = day(&week.from)?;
    let year = d.year() - i32::from(d.month() < 8);
    let prefix = format!("{year}{period}_ARV");
    Html::parse_document(index)
        .select(&select("a[href]"))
        .filter_map(|a| {
            let name = a.value().attr("href")?;
            let version = name.strip_prefix(&prefix)?.strip_suffix(".xlsx")?;
            let n = if version.is_empty() {
                0
            } else {
                version.parse::<u32>().ok()?
            };
            Some((n, name.to_owned()))
        })
        .max()
        .map(|(_, name)| name)
}

impl Plans {
    // Look up actual filenames instead of guessing revisions. Fetch a past
    // workbook only once, and recheck the active one in case it is amended.
    async fn workbooks(&mut self, weeks: &[Off], class: &str, today: NaiveDate) {
        let mut index = None;
        for (i, w) in weeks.iter().enumerate() {
            if w.from > (today + Days::new(28)).to_string()
                || w.to < (today - Days::new(45)).to_string()
            {
                continue;
            }
            let old = self.weeks.get(&w.from);
            if old.is_some_and(|p| p.source == "Timetable" || w.to < today.to_string()) {
                continue;
            }
            if index.is_none() {
                let Ok(list) = page(&format!("{SITE}{FILES}")).await else {
                    return;
                };
                index = Some(list);
            }
            let Some(name) = file(index.as_deref().unwrap_or_default(), w, i + 1) else {
                continue;
            };
            let Ok((status, bytes)) =
                crate::ai::download_bytes(&format!("{SITE}{FILES}{name}"), 2_000_000).await
            else {
                continue;
            };
            if status.is_success()
                && let Some(lessons) = workbook::parse(&bytes, class)
            {
                self.weeks.insert(
                    w.from.clone(),
                    Plan {
                        dates: w.clone(),
                        hours: self.hours.clone(),
                        source: name,
                        lessons,
                    },
                );
            }
        }
    }

    fn printed(&mut self, weeks: &[Off], title: &str, today: NaiveDate, mut lessons: Vec<Lesson>) {
        if let Some(w) = span(weeks, title, today) {
            for l in &mut lessons {
                identify(l);
            }
            self.weeks.insert(
                w.from.clone(),
                Plan {
                    dates: w.clone(),
                    hours: self.hours.clone(),
                    source: "Timetable".into(),
                    lessons,
                },
            );
        }
    }
}

pub(super) async fn timetable(db: &Db, class: &str) -> std::result::Result<(), String> {
    let key = format!("plans:{class}");
    let (mut plans, _): (Plans, _) = cached(&db.lock(), &key);
    let today = calendar::now(&db.lock()).date();
    let weeks = weeks(&db.lock(), class);
    let result = read_tables(db, class, &mut plans, &weeks, today).await;
    plans.workbooks(&weeks, class, today).await;
    keep(db, &key, &plans)?;
    result
}

async fn read_tables(
    db: &Db,
    class: &str,
    plans: &mut Plans,
    weeks: &[Off],
    today: NaiveDate,
) -> std::result::Result<(), String> {
    let index = page(&format!("{SITE}/tunniplaan")).await?;
    if let Some(hours) = hours(&index) {
        plans.hours = hours;
    }
    let templates = periods(&index);
    if templates.is_empty() {
        return Err("no period on the timetable page".into());
    }
    for (i, (number, label)) in templates
        .into_iter()
        .enumerate()
        .filter(|(i, (_, name))| *i == 0 || special(name))
        .take(3)
    {
        let html = page(&format!(
            "{SITE}/tunniplaan/prindi?tpl={number}&klass={class}"
        ))
        .await?;
        // A retired id can redirect silently to the ordinary timetable.
        let actual = part(
            Html::parse_document(&html).root_element(),
            "header h1 small",
        );
        let name = if actual.is_empty() { label } else { actual };
        let found = lessons(&html);
        if found.is_empty() {
            return Err(format!("no lessons found for {class}"));
        }
        if is_plan(&name, &found) {
            plans.printed(weeks, &name, today, found);
        } else if i == 0 {
            let table = Timetable {
                class: class.into(),
                period: name,
                lessons: found,
                ..Default::default()
            };
            let (old, _): (Timetable, _) = cached(&db.lock(), "timetable");
            keep(
                db,
                "timetable",
                &table.after(old, chrono::Utc::now().timestamp()),
            )?;
        }
    }
    Ok(())
}

pub(super) struct Schedule {
    weeks: Vec<Off>,
    plans: Plans,
    issues: BTreeMap<String, Issue>,
}

impl Schedule {
    pub(super) fn load(conn: &Connection, class: &str) -> Self {
        Self {
            weeks: weeks(conn, class),
            plans: cached(conn, &format!("plans:{class}")).0,
            issues: notices(conn),
        }
    }

    fn hours(&self, from: &str) -> Hours {
        if let Some(first) = day(from) {
            let since = (first - Days::new(21)).to_string();
            for (_, issue) in self
                .issues
                .range(since..=(first + Days::new(5)).to_string())
                .rev()
            {
                if issue.hours.len() == 4 {
                    return issue.hours.clone();
                }
            }
        }
        if let Some(plan) = self.plans.weeks.get(from)
            && plan.hours.len() == 4
        {
            return plan.hours.clone();
        }
        if self.plans.hours.len() == 4 {
            self.plans.hours.clone()
        } else {
            default_hours()
        }
    }

    pub(super) fn has_entry(
        &self,
        date: &str,
        class: &str,
        edits: &BTreeMap<String, Edit>,
    ) -> bool {
        let prefix = format!("exam-{class}-{date}-");
        edits
            .range(prefix.clone()..)
            .next()
            .is_some_and(|(key, _)| key.starts_with(&prefix))
            || self
                .issues
                .values()
                .flat_map(|i| &i.entries)
                .any(|e| e.date == date && e.classes.iter().any(|c| c == class))
    }

    pub(super) fn week(&self, date: &str) -> Option<&Off> {
        self.weeks
            .iter()
            .chain(self.plans.weeks.values().map(|plan| &plan.dates))
            .find(|w| w.from.as_str() <= date && date <= w.to.as_str())
    }

    pub(super) fn apply(
        &self,
        date: NaiveDate,
        settings: &Settings,
        edits: &BTreeMap<String, Edit>,
        day: &mut Day,
    ) {
        let text = date.to_string();
        let weekday = date.weekday().num_days_from_monday() as u8;
        if let Some(w) = self.week(&text)
            && weekday < 5
        {
            // Some senior assessment periods include two Thursdays. A grid
            // with one column per weekday cannot describe both.
            let plan =
                self.plans.weeks.get(&w.from).filter(|_| {
                    super::day(&w.from).is_some_and(|first| (date - first).num_days() < 7)
                });
            let hours = self.hours(&w.from);
            if let Some(plan) = plan {
                for mut l in plan
                    .lessons
                    .iter()
                    .filter(|l| l.weekday == weekday && !settings.hidden.contains(&l.key()))
                    .cloned()
                {
                    if l.start.is_empty() {
                        if l.period == 0 {
                            continue;
                        }
                        let Some([a, b]) = hours.get(usize::from(l.period) - 1) else {
                            continue;
                        };
                        l.start = a.clone();
                        l.end = b.clone();
                    }
                    day.lessons.push(Changed::new(l));
                }
            }
            day.assessment = Some(Assessment {
                from: w.from.clone(),
                hours,
                source: plan.map(|p| p.source.clone()).unwrap_or_default(),
            });
        }

        for e in self
            .issues
            .values()
            .flat_map(|issue| &issue.entries)
            .filter(|e| e.date == text && e.classes.contains(&settings.class))
        {
            let mut l = e.lesson.clone();
            if l.start.is_empty() {
                let mut matches = day.lessons.iter_mut().filter(|c| {
                    c.lesson.exam && !l.teacher.is_empty() && c.lesson.teacher == l.teacher
                });
                if let Some(c) = matches.next()
                    && matches.next().is_none()
                {
                    c.was.get_or_insert_with(|| c.lesson.clone());
                    c.lesson.room = l.room;
                }
                day.notes.push(e.note.clone());
                continue;
            }
            if let Some(a) = &day.assessment
                && let Some(i) = a.hours.iter().position(|[start, _]| *start == l.start)
            {
                l.period = (i + 1) as u8;
                if l.end.is_empty() {
                    l.end = a.hours[i][1].clone();
                }
            }
            if l.end.is_empty() {
                continue;
            }
            let mut item = Changed::new(l);
            item.note = "Infoleht".into();
            // A correction replaces the old slot. An exam after the week
            // replaces only lessons it actually overlaps.
            day.lessons
                .retain(|c| c.lesson.end <= item.lesson.start || item.lesson.end <= c.lesson.start);
            day.lessons.push(item);
        }

        // Additions are backed up with other one-day edits. Their identity
        // does not depend on the school later publishing the same exam.
        let prefix = format!("exam-{}-{text}-", settings.class);
        for (id, edit) in edits
            .range(prefix.clone()..)
            .take_while(|(id, _)| id.starts_with(&prefix))
        {
            let mut item = Changed::new(edit.lesson.clone());
            item.id = id.clone();
            item.manual = true;
            item.cancelled = edit.cancelled;
            day.lessons.retain(|c| {
                c.lesson.start != item.lesson.start
                    || (c.lesson.exam
                        && c.lesson.name.to_lowercase() != item.lesson.name.to_lowercase())
            });
            day.lessons.push(item);
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Add {
    class: String,
    entries: Vec<Exam>,
}

#[derive(Deserialize)]
struct Exam {
    day: String,
    #[serde(flatten)]
    lesson: Lesson,
}

fn insert(conn: &mut Connection, data: Add) -> Result<()> {
    let settings: Settings = get_section(conn);
    if settings.class.is_empty()
        || settings.class != data.class
        || !(1..=80).contains(&data.entries.len())
    {
        return Err(Error::Bad(
            "Check the class and enter up to 80 exams".into(),
        ));
    }
    let tx = conn.transaction()?;
    for mut exam in data.entries {
        let date = day(&exam.day).ok_or_else(|| Error::Bad("Choose an exam date".into()))?;
        let l = &mut exam.lesson;
        l.weekday = date.weekday().num_days_from_monday() as u8;
        l.period = 0;
        l.exam = true;
        let id = format!("exam-{}-{date}-{}", data.class, l.start);
        let edit = Edit {
            lesson: exam.lesson,
            cancelled: false,
        };
        if !edit.valid() {
            return Err(Error::Bad(format!("Check the subject and times on {date}")));
        }
        let current = edits(&tx, date, date)?;
        if let Some(previous) = current.get(&id) {
            if previous.lesson == edit.lesson {
                continue;
            }
            return Err(Error::Bad(format!(
                "An exam is already saved on {date} at {}. Edit it first.",
                edit.lesson.start
            )));
        }
        tx.execute(
            "INSERT INTO school_edits VALUES (?1,?2,?3)",
            (&id, &exam.day, json!(edit).to_string()),
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) async fn add(State(db): State<Db>, Json(data): Json<Add>) -> Result<StatusCode> {
    insert(&mut db.lock(), data)?;
    Ok(StatusCode::NO_CONTENT)
}

// Compare events without changing the editable originals. A different
// subject or an explicit different time can be another exam on the same day.
pub fn same(subject: &str, start: &str, title: &str, at: &str) -> bool {
    if !at.is_empty() && at != start {
        return false;
    }
    let lower = title.to_lowercase();
    let subject = subject.to_lowercase();
    if lower.trim() == subject.trim() && !at.is_empty() {
        return true;
    }
    if !exam_name(&lower) {
        return false;
    }
    let mut words = subject
        .split(|c: char| !c.is_alphabetic())
        .filter(|s| !s.is_empty() && !exam_name(s))
        .peekable();
    words.peek().is_some()
        && words.all(|w| lower.split(|c: char| !c.is_alphabetic()).any(|s| s == w))
}

pub fn listed(lessons: &Value, event: &Value) -> bool {
    lessons.as_array().into_iter().flatten().any(|l| {
        l["exam"] == true
            && event["day"] == l["day"]
            && same(
                l["lesson"].as_str().unwrap_or_default(),
                l["start"].as_str().unwrap_or_default(),
                event["title"].as_str().unwrap_or_default(),
                event["start"].as_str().unwrap_or_default(),
            )
    })
}

pub fn missing(day: &Day) -> bool {
    day.assessment.as_ref().is_some_and(|a| a.source.is_empty())
}

pub const MISSING: &str = "Assessments · Full plan not found yet";

#[cfg(test)]
mod tests {
    use super::*;
    fn week() -> Off {
        Off {
            from: "2030-03-04".into(),
            to: "2030-03-08".into(),
            name: "Assessments".into(),
        }
    }

    #[test]
    fn published_versions_and_template_signals() {
        let w = week();
        let index = "<a href='20293_ARV2.xlsx'></a><a href='20293_ARV10.xlsx'></a><a href='20293_TP11.xlsx'></a><a href='20294_ARV21.xlsx'></a>";
        assert_eq!(file(index, &w, 3).as_deref(), Some("20293_ARV10.xlsx"));
        assert_eq!(file(index, &w, 1), None);
        let mut l = Lesson {
            name: "Craft".into(),
            start: "09:00".into(),
            end: "10:15".into(),
            ..Default::default()
        };
        let test = |title: &str, l: &Lesson| is_plan(title, std::slice::from_ref(l));
        assert!(!test("II", &l));
        assert!(test("II arvestused", &l));
        l.name = "Writing arvestus".into();
        assert!(test("Schedule", &l));
        l.name = "Writing".into();
        l.end = "10:30".into();
        assert!(test("Schedule", &l));
    }

    #[test]
    fn plan_survives_the_switch_back_and_is_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        crate::prefs::write(&db.lock(), "school", &json!({"class":"12b","off":[week()]})).unwrap();
        let first = day("2030-03-04").unwrap();
        let w = vec![week()];
        keep(&db, "assessments:12b", &w).unwrap();
        let get = |d| school_days(&db.lock(), d, d).remove(0).1;
        assert!(missing(&get(first)));
        assert!(get(first).lessons.is_empty());
        let ordinary = Lesson {
            name: "Craft".into(),
            period: 1,
            start: "08:00".into(),
            end: "09:15".into(),
            ..Default::default()
        };
        let mut plans = Plans::default();
        let mut exam = ordinary.clone();
        exam.name = "Sailing arvestus".into();
        exam.start = "10:30".into();
        exam.end = "12:00".into();
        plans.printed(
            &w,
            "Arvestused 04.–08.03.",
            first,
            vec![exam, ordinary.clone()],
        );
        keep(&db, "plans:12b", &plans).unwrap();
        keep(
            &db,
            "timetable",
            &Timetable {
                class: "12b".into(),
                lessons: vec![ordinary],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(new_timetable(&db.lock()).is_none());
        let d = get(first);
        assert!(!missing(&d));
        assert_eq!(d.lessons.len(), 2);
        assert_eq!(d.lessons[1].lesson.label(), "Exam · Sailing");
        assert!(!d.lessons[0].lesson.exam);
        assert_eq!(get(first + Days::new(7)).lessons.len(), 1);
        // Even after the next school year's dates take over.
        keep(&db, "assessments:12b", &Vec::<Off>::new()).unwrap();
        assert_eq!(get(first).lessons.len(), 2);
        assert!(get(first + Days::new(5)).assessment.is_none());
        crate::prefs::write(&db.lock(), "school", &json!({"class":"11b","off":[]})).unwrap();
        assert!(get(first).lessons.is_empty());
    }

    #[test]
    fn one_class_two_corrections_and_extra_monday() {
        let page="<li>11.c klassi arvestuste plaanis uus: 4. märtsil kl 10.30 on savi arvestus õp X (42) ja 5. märtsil kl 12.30 värvi arvestus õp Y (41).<br>
            Esmaspäeval, 11.03 on viimased arvestused:<br>kell 7.30 – 9.00 toimuvad järgmised arvestused:<br>
            10.b luule arvestus õp Z (43)<br>11.c laulu arvestus õp X (44)<br>
            Arvestuste nädalal uued ajad arvestuste ajal:<br>1. tund 8.00–9.30<br>2. tund 10.30–11.50<br>3. tund 12.30–14.00<br>4. tund 15.00–16.30</li>
            <p>Viimane arvestus 12. märtsil kl 7.00–8.30. Need on<br>11.c savi, õp Z (99)</p>";
        let issue = changes::exams::read(page, day("2030-02-25").unwrap());
        assert_eq!(issue.entries.len(), 5);
        let schedule = Schedule {
            weeks: vec![week()],
            plans: Plans::default(),
            issues: BTreeMap::from([("2030-02-25".into(), issue)]),
        };
        let get = |when: &str, class: &str| {
            let mut d = Day::default();
            schedule.apply(
                day(when).unwrap(),
                &Settings {
                    class: class.into(),
                    ..Default::default()
                },
                &BTreeMap::new(),
                &mut d,
            );
            d
        };
        let d = get("2030-03-04", "11c");
        assert!(missing(&d));
        assert_eq!(d.lessons[0].lesson.end, "11:50");
        assert_eq!(get("2030-03-05", "11c").lessons[0].lesson.name, "värvi");
        assert!(get("2030-03-05", "11a").lessons.is_empty());
        let extra = get("2030-03-11", "11c");
        assert_eq!(extra.lessons.len(), 1);
        assert_eq!(extra.lessons[0].lesson.room, "44");
        assert_eq!(get("2030-03-12", "11c").lessons[0].lesson.start, "07:00");
    }

    #[test]
    fn paste_is_atomic_and_a_manual_exam_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (_, db, _) = crate::app(dir.path()).unwrap();
        let mut conn = db.lock();
        crate::prefs::write(&conn, "school", &json!({"class":"10a"})).unwrap();
        let date = day("2030-03-04").unwrap();
        let add = |c: &mut Connection, end: &str| {
            insert(c,serde_json::from_value(json!({"class":"10a","entries":[
            {"day":"2030-03-04","name":"Writing","start":"10:00","end":"11:20","room":"Studio"},
            {"day":"2030-03-05","name":"Craft","start":"08:00","end":end}
        ]})).unwrap())
        };
        assert!(add(&mut conn, "07:00").is_err());
        assert!(days(&conn, date, date).is_empty());
        add(&mut conn, "09:30").unwrap();
        add(&mut conn, "09:30").unwrap();
        let c = school_days(&conn, date, date).remove(0).1.lessons.remove(0);
        assert!(c.manual && c.lesson.exam);
        assert!(same("Writing", "10:00", "Writing arvestus", "10:00"));
        assert!(!same("Writing", "10:00", "Craft exam", "10:00"));
        assert!(!same("Writing", "10:00", "Writing exam", "11:00"));
        correct(
            &conn,
            Correction {
                day: date.to_string(),
                id: c.id,
                change: None,
            },
        )
        .unwrap();
        assert!(days(&conn, date, date).is_empty());
    }
}
