//! ARV workbooks use the same class blocks as the ordinary timetable.
//! Read only the timetable grid. Even tiny plans have hundreds of styled empty rows.
use std::collections::BTreeMap;
use std::io::Cursor;

use calamine::{DataType, Reader, Xlsx};

use super::{Lesson, identify};

type Book<'a> = Xlsx<Cursor<&'a [u8]>>;

#[derive(Default)]
struct Grid(BTreeMap<(u32, u32), String>);

impl Grid {
    fn read(book: &mut Book<'_>, name: &str) -> Option<Self> {
        let mut reader = book.worksheet_cells_reader(name).ok()?;
        let mut grid = Self::default();
        while let Some(cell) = reader.next_cell().ok()? {
            let (r, c) = cell.get_position();
            if r >= 64 {
                break;
            }
            if c < 128
                && let Some(s) = cell.get_value().as_string()
                && !s.trim().is_empty()
                && s.len() <= 500
            {
                grid.0.insert((r, c), s.trim().to_owned());
            }
        }
        Some(grid)
    }

    fn at(&self, r: u32, c: u32) -> &str {
        self.0.get(&(r, c)).map_or("", String::as_str)
    }

    // Some rooms are listed separately by teacher, including combined classes.
    fn room(&self, row: u32, class: &str, teacher: &str) -> Option<&str> {
        let (grade, letter) = class.split_at_checked(2)?;
        for (&(_, col), name) in self.0.range((0, 0)..(1, 0)) {
            if name.replace(' ', "") != teacher.replace(' ', "") {
                continue;
            }
            let label = self
                .at(row, col)
                .split(['/', '('])
                .next()?
                .to_lowercase()
                .replace(['.', ' '], "");
            if label
                .strip_prefix(grade)
                .is_some_and(|group| group.contains(letter))
            {
                return Some(self.at(row, col + 1));
            }
        }
        None
    }
}

pub(super) fn parse(bytes: &[u8], class: &str) -> Option<Vec<Lesson>> {
    let mut book = Xlsx::new(Cursor::new(bytes)).ok()?;
    let names = book.sheet_names();
    let sheet = |part: &str| names.iter().find(|n| n.to_lowercase().contains(part));
    let students = sheet("õpilas").or_else(|| sheet("opilas"))?;
    let grid = Grid::read(&mut book, students)?;
    let start = (2..128).find(|&c| grid.at(0, c).to_lowercase().replace('.', "") == class)?;
    // Two or three columns per class, with the room(s) at the right.
    let end = (start + 1..128)
        .find(|&c| !grid.at(0, c).is_empty())
        .map(|c| c - 1)
        .or_else(|| grid.0.keys().map(|&(_, c)| c).max())?;
    if !(1..=6).contains(&(end - start)) {
        return None;
    }
    let teachers = sheet("õpetaj")
        .or_else(|| sheet("opetaj"))
        .and_then(|n| Grid::read(&mut book, n))
        .unwrap_or_default();
    let rooms = sheet("ruumid")
        .and_then(|n| Grid::read(&mut book, n))
        .unwrap_or_default();
    read_class(&grid, &teachers, &rooms, class, start, end)
}

fn read_class(
    grid: &Grid,
    teachers: &Grid,
    rooms: &Grid,
    class: &str,
    start: u32,
    end: u32,
) -> Option<Vec<Lesson>> {
    let mut out = Vec::new();
    let mut day = None;
    for r in 1..64 {
        if let Some(first) = grid.at(r, 0).chars().next() {
            day = "ETKNR".find(first.to_ascii_uppercase());
        }
        let (Some(weekday), Ok(period @ 1..=4)) =
            (day, grid.at(r, 1).trim_end_matches('.').parse::<u8>())
        else {
            continue;
        };
        let single = |g: &Grid| (start..end).filter(|&c| !g.at(r, c).is_empty()).count() == 1;
        for c in start..end {
            let subject = grid.at(r, c);
            if subject.is_empty() {
                continue;
            }
            let (name, embedded) = subject.split_once(" õp ").unwrap_or((subject, ""));
            let mut teacher = teachers.at(r, c);
            if teacher.is_empty() && single(grid) && single(teachers) {
                teacher = (start..end)
                    .map(|k| teachers.at(r, k))
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
            }
            if teacher == name || teacher.is_empty() {
                teacher = embedded;
            }
            let places = grid.at(r, end);
            let mut known = Vec::new();
            for person in teacher.split('/') {
                if let Some(room) = rooms.room(r, class, person)
                    && !room.is_empty()
                    && !known.contains(&room)
                {
                    known.push(room);
                }
            }
            let room = if known.is_empty() {
                places
                    .split('/')
                    .nth((c - start) as usize)
                    .unwrap_or(places)
                    .trim()
                    .to_string()
            } else {
                known.join("/")
            };
            let mut lesson = Lesson {
                name: name.into(),
                teacher: teacher.into(),
                room,
                weekday: weekday as u8,
                period,
                ..Default::default()
            };
            identify(&mut lesson);
            out.push(lesson);
        }
    }
    (!out.is_empty()).then_some(out)
}

#[test]
fn parallel_rooms_and_teachers() {
    let grid = |cells: &[(u32, u32, &str)]| {
        Grid(
            cells
                .iter()
                .map(|&(r, c, s)| ((r, c), s.to_string()))
                .collect(),
        )
    };
    let students = grid(&[
        (1, 0, "K."),
        (1, 1, "2"),
        (1, 2, "Art arvestus"),
        (1, 3, "Dance"),
        (1, 4, "West/East"),
        (2, 1, "3"),
        (2, 2, "Music arvestus"),
    ]);
    let teachers = grid(&[(1, 2, "X"), (1, 3, "Y"), (2, 2, "Q/Z")]);
    let rooms = grid(&[
        (0, 2, "Q"),
        (0, 4, "Z"),
        (2, 2, "10ab"),
        (2, 3, "Red"),
        (2, 4, "10b"),
        (2, 5, "Blue"),
    ]);
    let l = read_class(&students, &teachers, &rooms, "10b", 2, 4).unwrap();
    assert_eq!(l.len(), 3);
    assert!(l[0].exam && !l[1].exam && l[2].exam);
    assert_eq!((l[0].weekday, l[0].period), (2, 2));
    assert_eq!(l[0].room, "West");
    assert_eq!(l[1].room, "East");
    assert_eq!(l[2].room, "Red/Blue");
}
