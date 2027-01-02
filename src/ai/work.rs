//! The workspace as tools: run a command, write, change and read files, and
//! give the person one. None of it asks, except for the internet.
use std::path::{Component, Path};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use super::tools::{Access, Said, Tools};
use super::{Attachment, Event, Step};
use crate::workspace::{Ran, Workspace};

/// A chat's own folder in the workspace.
#[derive(Clone)]
pub struct Work {
    pub place: Workspace,
    pub folder: String,
    /// What is installed there.
    pub has: String,
}

/// What a model is shown of one file, and the largest it may change.
const MOST_SHOWN: usize = 30_000;
const MOST_TEXT: u64 = 2 << 20;
/// Models refuse larger pictures.
const MOST_PICTURE: u64 = 3_700_000;
const LONGEST: u64 = 3600;

const PATH: &str = "Where, from this chat's folder on.";

/// How a path reads from the chat's folder, if it is in there.
pub fn inside<'a>(folder: &str, path: &'a str) -> Option<&'a str> {
    let full = format!("/chats/{folder}/");
    let path = path.split_once(&full).map_or(path, |(_, rest)| rest);
    let path = path.trim_start_matches("./");
    let plain = |c| matches!(c, Component::Normal(_));
    (!path.is_empty() && Path::new(path).components().all(plain)).then_some(path)
}

fn ending(path: &str) -> String {
    path.rsplit('.').next().unwrap_or_default().to_lowercase()
}

fn picture(path: &str) -> Option<&'static str> {
    match ending(path).as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

/// 1234567 as "1.2 MB".
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{} kB", bytes.div_ceil(1000)),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// What the model reads about a command that has run.
fn report(ran: &Ran, online: bool) -> String {
    let mut text = match ran.output.is_empty() {
        true => "(no output)".to_string(),
        false => ran.output.clone(),
    };
    match ran.code {
        Some(0) => {}
        Some(code) => text.push_str(&format!("\n\n[exit code {code}]")),
        None => text.push_str(&format!("\n\n[stopped: {}]", ran.stopped)),
    }
    if !ran.went.is_empty() {
        text.push_str(&format!("\n\n[on the internet: {}]", ran.went.join(", ")));
    }
    const LOST: [&str; 9] = [
        "resolve",
        "unreachable",
        "ENOTFOUND",
        "EAI_AGAIN",
        "getaddrinfo",
        "ProxyError",
        "Max retries exceeded",
        "No matching distribution",
        "onnection refused",
    ];
    if !online && ran.code != Some(0) && LOST.iter().any(|l| ran.output.contains(l)) {
        text.push_str("\n\n[It ran without the internet. If it needs that, set internet.]");
    }
    text
}

/// A part of a text, by lines counted from 1.
fn part(text: &str, from: usize, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let from = from.clamp(1, all.len().max(1));
    let mut shown = String::new();
    let mut last = from - 1;
    for line in all.iter().skip(from - 1).take(lines) {
        if shown.len() + line.len() > MOST_SHOWN && last >= from {
            break;
        }
        shown.push_str(&cut(line, 2000));
        shown.push('\n');
        last += 1;
    }
    if from > 1 || last < all.len() {
        shown.push_str(&format!("[lines {from} to {last} of {}]", all.len()));
    }
    shown
}

/// Puts `new` where `old` is.
fn change(text: &str, old: &str, new: &str, all: bool) -> Result<String, String> {
    if old.is_empty() || old == new {
        return Err("say what to change, and into what".into());
    }
    match text.matches(old).count() {
        0 => Err("that text is not in the file, exactly as you wrote it".into()),
        1 => Ok(text.replacen(old, new, 1)),
        _ if all => Ok(text.replace(old, new)),
        n => Err(format!(
            "that text is there {n} times: include more of what is around it, or set all"
        )),
    }
}

impl Work {
    pub fn offered(&self) -> Vec<(&'static str, String, Value)> {
        let has = match self.has.as_str() {
            "" => "the usual command line programs",
            has => has,
        };
        let run = format!(
            "Run a command in your workspace: a small Linux that is yours to use and closed off \
             from everything else. Use it without asking whenever working something out, trying \
             code or making a file beats guessing. There: {has}. You are an ordinary user without \
             sudo. A command starts in this chat's folder, whose files stay for later messages; \
             keep everything there. Whatever a command leaves running is stopped when it ends, \
             and it cannot ask for input."
        );
        let path = json!({ "type": "string", "description": PATH });
        vec![
            (
                "run",
                run,
                json!({ "type": "object", "required": ["command", "reason"],
                    "additionalProperties": false, "properties": {
                    "command": { "type": "string", "description": "For bash." },
                    "reason": { "type": "string", "description":
                        "What this does, for the user, in a few plain words, like “Draw the chart”." },
                    "internet": { "type": "boolean", "description":
                        "It needs the internet: to install packages (pip, npm) or to download something. Off unless you set it. The user may be asked." },
                    "seconds": { "type": "integer", "description":
                        "When to stop it, if it still runs. 120 if left out, at most 3600." } } }),
            ),
            (
                "write_file",
                "Write a text file in your workspace, new or anew.".into(),
                json!({ "type": "object", "required": ["path", "text"],
                    "additionalProperties": false,
                    "properties": { "path": path, "text": { "type": "string" } } }),
            ),
            (
                "edit_file",
                "Change part of a text file in your workspace: `old`, exactly as it is there and \
                 only there, becomes `new`."
                    .into(),
                json!({ "type": "object", "required": ["path", "old", "new"],
                    "additionalProperties": false, "properties": {
                    "path": path, "old": { "type": "string" }, "new": { "type": "string" },
                    "all": { "type": "boolean", "description": "Everywhere it is found." } } }),
            ),
            (
                "read_file",
                "Look at a file in your workspace: a text, or a picture (to check what you drew)."
                    .into(),
                json!({ "type": "object", "required": ["path"], "additionalProperties": false,
                    "properties": { "path": path,
                    "from": { "type": "integer", "description": "The first line, from 1." },
                    "lines": { "type": "integer", "description": "How many lines." } } }),
            ),
            (
                "give_files",
                "Give the user files from your workspace: they appear under your reply, to open or \
                 save. The user cannot see the workspace, so give what they asked for, once it is \
                 finished and checked."
                    .into(),
                json!({ "type": "object", "required": ["paths"], "additionalProperties": false,
                    "properties": { "paths": { "type": "array", "items": { "type": "string" } } } }),
            ),
        ]
    }

    /// What is in the folder, for the instructions.
    pub async fn about(&self) -> String {
        let files = self.place.list(&self.folder).await.unwrap_or_default();
        if files.is_empty() {
            return String::new();
        }
        let list: Vec<String> = files
            .iter()
            .take(40)
            .map(|f| format!("{} ({})", f.path, size(f.size)))
            .collect();
        let more = match files.len() {
            0..=40 => "",
            _ => ", and more",
        };
        format!("\nIn your workspace folder: {}{more}.", list.join(", "))
    }

    async fn text(&self, path: &str) -> Result<String, String> {
        let (length, bytes) = self.place.read(&self.folder, path).await?;
        if length > MOST_TEXT {
            return Err(format!(
                "that is {}: look at parts of it with a command",
                size(length)
            ));
        }
        let mut text = Vec::new();
        bytes
            .take(MOST_TEXT)
            .read_to_end(&mut text)
            .await
            .map_err(|e| e.to_string())?;
        if text.contains(&0) {
            return Err(format!(
                "that is not a text, but {} of something else: use a command",
                size(length)
            ));
        }
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    async fn write(&self, path: &str, text: &str) -> Result<(), String> {
        let mut bytes = text.as_bytes();
        let length = bytes.len() as u64;
        self.place
            .write(&self.folder, path, length, &mut bytes)
            .await
    }

    async fn edit(&self, path: &str, old: &str, new: &str, all: bool) -> Result<(), String> {
        let text = self.text(path).await?;
        let text = change(&text, old, new, all)?;
        self.write(path, &text).await
    }
    pub(crate) async fn attachment(&self, path: &str) -> Result<Attachment, String> {
        let (size, version, _) = self.place.read_version(&self.folder, path).await?;
        Ok(Attachment {
            name: path.rsplit('/').next().unwrap_or(path).into(),
            mime: picture(path).unwrap_or("application/octet-stream").into(),
            path: path.into(),
            size,
            version,
            ..Attachment::default()
        })
    }
}

impl Tools {
    async fn step(&self, title: String, detail: &str) {
        let step = Step {
            title: cut(&title, 200),
            detail: cut(detail, 6000),
        };
        let _ = self.sink.send(Event::Step(step)).await;
    }

    async fn command(&self, work: &Work, input: &Value) -> Result<Said, String> {
        let command = input["command"].as_str().unwrap_or_default();
        if command.trim().is_empty() {
            return Err("no command".into());
        }
        let first = command.trim().lines().next().unwrap_or_default();
        let title = match input["reason"].as_str().unwrap_or_default().trim() {
            "" => cut(first, 80),
            reason => cut(reason, 120),
        };
        let online = input["internet"] == true;
        if online && self.internet == Access::Deny {
            return Err("the user has switched the internet off in this chat".into());
        }
        if online && !self.web_from_workspace(&title, command).await {
            return Err("the user did not allow the internet for this".into());
        }
        let seconds = input["seconds"].as_u64().unwrap_or(120).clamp(1, LONGEST);
        // Shown while it runs, and not worth waiting for.
        let status = |text| {
            let _ = self.sink.try_send(Event::Status(text));
        };
        status(format!("{title}…"));
        let ran = work
            .place
            .command(&work.folder, command, seconds, online, |line| {
                status(format!("{title} · {line}"));
            })
            .await;
        let text = match &ran {
            Ok(ran) => report(ran, online),
            Err(why) => format!("[{why}]"),
        };
        self.step(title, &format!("$ {}\n\n{text}", command.trim()))
            .await;
        ran.map(|_| text.into())
    }

    /// Runs one of the workspace's tools; None if it is not one.
    pub(super) async fn work(&self, name: &str, input: &Value) -> Option<Result<Said, String>> {
        let work = self.work.as_ref()?;
        let word = |field: &str| input[field].as_str().unwrap_or_default();
        let path = word("path");
        Some(match name {
            "run" => self.command(work, input).await,
            "write_file" => match work.write(path, word("text")).await {
                Ok(()) => {
                    self.step(format!("Wrote {path}"), word("text")).await;
                    Ok("written".to_string().into())
                }
                Err(why) => Err(why),
            },
            "edit_file" => {
                let (old, new) = (word("old"), word("new"));
                match work.edit(path, old, new, input["all"] == true).await {
                    Ok(()) => {
                        let before = old.lines().map(|l| format!("- {l}\n"));
                        let after = new.lines().map(|l| format!("+ {l}\n"));
                        let detail: String = before.chain(after).collect();
                        self.step(format!("Changed {path}"), &detail).await;
                        Ok("changed".to_string().into())
                    }
                    Err(why) => Err(why),
                }
            }
            "read_file" => {
                let read = self.look(work, path, input).await;
                if read.is_ok() {
                    self.step(format!("Looked at {path}"), "").await;
                }
                read
            }
            "give_files" => self.give(work, input).await,
            _ => return None,
        })
    }

    async fn look(&self, work: &Work, path: &str, input: &Value) -> Result<Said, String> {
        if let Some(mime) = picture(path) {
            let (length, mut bytes) = work.place.read(&work.folder, path).await?;
            if length > MOST_PICTURE {
                return Err(format!(
                    "that picture is {}: make a smaller copy to look at",
                    size(length)
                ));
            }
            let mut data = Vec::new();
            bytes
                .read_to_end(&mut data)
                .await
                .map_err(|e| e.to_string())?;
            return Ok(Said {
                text: format!("{path}, {}", size(length)),
                picture: Some(Attachment {
                    name: path.into(),
                    mime: mime.into(),
                    data: STANDARD.encode(data),
                    ..Attachment::default()
                }),
            });
        }
        let text = work.text(path).await?;
        let from = input["from"].as_u64().unwrap_or(1) as usize;
        let lines = input["lines"].as_u64().unwrap_or(2000) as usize;
        Ok(match text.is_empty() {
            true => "(the file is empty)".to_string().into(),
            false => part(&text, from, lines.max(1)).into(),
        })
    }

    async fn give(&self, work: &Work, input: &Value) -> Result<Said, String> {
        let paths: Vec<&str> = input["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(20)
            .collect();
        let mut found = Vec::new();
        for given in paths {
            let path = inside(&work.folder, given)
                .ok_or(format!("{given}: put it in this chat's folder first"))?;
            found.push(
                work.attachment(path)
                    .await
                    .map_err(|why| format!("{given}: {why}"))?,
            );
        }
        if found.is_empty() {
            return Err("name at least one file".into());
        }
        for file in found {
            let _ = self.sink.send(Event::File(file)).await;
        }
        Ok("the user has them under your reply".to_string().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_short_read_stops_an_edit_before_the_write() {
        let dir = tempfile::tempdir().unwrap();
        let work = Work {
            place: Workspace::new(dir.path()),
            folder: "0123abcd".into(),
            has: String::new(),
        };
        // The prefix alone would be a successful match. Only a read is
        // available, so attempting a write would time out waiting for a job.
        let (result, ()) = tokio::join!(
            work.edit("draft", "1", "2", false),
            work.place.answer_read(7, br#"{"n":1"#),
        );
        assert_eq!(result.unwrap_err(), "the file came only in part");
    }

    #[test]
    fn paths_stay_in_the_folder() {
        let inside = |path| super::inside("0123456789ab", path);
        assert_eq!(inside("a.png"), Some("a.png"));
        assert_eq!(inside("./out/a.png"), Some("out/a.png"));
        let full = "/work/chats/0123456789ab/out/a.png";
        assert_eq!(inside(full), Some("out/a.png"));
        for path in [
            "",
            "/tmp/a.png",
            "../x/a.png",
            "out/../../a",
            "/work/chats/ffffffffffff/a",
        ] {
            assert_eq!(inside(path), None, "{path}");
        }
    }

    #[test]
    fn a_change_has_to_be_clear() {
        assert_eq!(change("a b a", "b", "c", false).unwrap(), "a c a");
        assert_eq!(change("a b a", "a", "c", true).unwrap(), "c b c");
        assert!(change("a b a", "a", "c", false).unwrap_err().contains('2'));
        assert!(change("a b a", "x", "c", false).is_err());
        assert!(change("a b a", "", "c", false).is_err());
    }

    #[test]
    fn long_texts_are_shown_in_parts() {
        let text: String = (1..=10).map(|n| format!("line {n}\n")).collect();
        assert_eq!(part(&text, 1, 2000), text);
        assert_eq!(part(&text, 3, 2), "line 3\nline 4\n[lines 3 to 4 of 10]");
        let wide = format!("{}\n", "x".repeat(1900)).repeat(100);
        let shown = part(&wide, 1, 2000);
        assert!(shown.len() < MOST_SHOWN + 2000);
        assert!(shown.ends_with("of 100]"));
    }

    #[test]
    fn a_report_says_what_went_wrong() {
        let ran = |output: &str, code, stopped: &str| Ran {
            output: output.into(),
            code,
            stopped: stopped.into(),
            ..Ran::default()
        };
        assert_eq!(report(&ran("hi", Some(0), ""), false), "hi");
        assert_eq!(report(&ran("", Some(0), ""), false), "(no output)");
        assert_eq!(
            report(&ran("no", Some(2), ""), false),
            "no\n\n[exit code 2]"
        );
        assert!(report(&ran("", None, "its time was up"), false).contains("time was up"));
        let lost = ran("curl: (6) Could not resolve host: a.example", Some(6), "");
        assert!(report(&lost, false).contains("set internet"));
        assert!(!report(&lost, true).contains("set internet"));
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size(12), "12 B");
        assert_eq!(size(1500), "2 kB");
        assert_eq!(size(1_234_567), "1.2 MB");
    }
}
