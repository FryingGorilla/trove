//! A chat's folder for the page: what is in it, opening, adding and removing.
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_util::io::{ReaderStream, StreamReader};

use super::{Found, Workspace, is_folder};
use crate::ai::in_folder;
use crate::error::{Error, Result};
use crate::files::{Files, shown};
use crate::store::Db;

/// The most that one file may be.
const MOST: u64 = 300 << 20;

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct At {
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct Keep {
    path: String,
    size: Option<u64>,
    version: Option<String>,
}

#[derive(Clone)]
struct Shared {
    workspace: Workspace,
    files: Files,
}

fn folder(name: &str) -> Result<&str> {
    match is_folder(name) {
        true => Ok(name),
        false => Err(Error::NotFound),
    }
}

/// A file's own name, fit for any folder.
fn tidy(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = last.chars().filter(|c| !c.is_control()).collect();
    let plain = plain.trim_start_matches(['.', '-', ' ']).trim_end();
    let (stem, ending) = match plain.rsplit_once('.') {
        Some((stem, ending)) if ending.len() <= 10 => (stem, format!(".{ending}")),
        _ => (plain, String::new()),
    };
    let stem: String = stem.chars().take(100).collect();
    // Linux limits each component in bytes. Leave room for " 999" as well.
    let stem = &stem[..stem.floor_char_boundary(255 - ending.len() - 4)];
    match stem.is_empty() {
        true => format!("file{ending}"),
        false => format!("{stem}{ending}"),
    }
}

/// The name, or "name 2" if that is taken.
fn free(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (stem, ending) = match name.rsplit_once('.') {
        Some((stem, ending)) => (stem, format!(".{ending}")),
        None => (name, String::new()),
    };
    let more = (2..1000).map(|n| format!("{stem} {n}{ending}"));
    std::iter::once(name.to_string())
        .chain(more)
        .find(|n| !taken(n))
        .unwrap_or_else(|| name.into())
}

async fn list(at: Shared, name: String) -> Result<Json<Vec<Found>>> {
    let found = at.workspace.list(folder(&name)?).await;
    found.map(Json).map_err(Error::Bad)
}

async fn add(
    at: Shared,
    name: String,
    file: Named,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>> {
    let folder = folder(&name)?;
    let size = headers.get(header::CONTENT_LENGTH);
    let size = size.and_then(|s| s.to_str().ok()?.parse::<u64>().ok());
    let size = size.ok_or(Error::Bad("how large it is was not said".into()))?;
    if size > MOST {
        return Err(Error::Bad("that is too large (300 MB at most)".into()));
    }
    let there = at.workspace.list(folder).await.map_err(Error::Bad)?;
    let path = free(&tidy(&file.name), |n| there.iter().any(|f| f.path == n));
    let bytes = body
        .into_data_stream()
        .map(|part| part.map_err(std::io::Error::other));
    let written = at
        .workspace
        .write(folder, &path, size, &mut StreamReader::new(bytes))
        .await;
    written.map_err(Error::Bad)?;
    Ok(Json(json!({ "path": path, "size": size })))
}

async fn send(at: Shared, name: String, file: At) -> Result<Response> {
    let folder = folder(&name)?;
    let path = in_folder(folder, &file.path).ok_or(Error::NotFound)?;
    let read = at.workspace.read(folder, path).await;
    let (size, bytes) = read.map_err(|_| Error::NotFound)?;
    let name = path.rsplit('/').next().unwrap_or(path);
    let body = Body::from_stream(ReaderStream::new(bytes));
    Ok((shown(name, size), body).into_response())
}

/// Copies a file to the person's own, where it stays when the chat is gone.
async fn keep(at: Shared, name: String, file: Keep) -> Result<Json<Value>> {
    const TO: &str = "From chats";
    let folder = folder(&name)?;
    let path = in_folder(folder, &file.path).ok_or(Error::NotFound)?;
    let read = at.workspace.read_version(folder, path).await;
    let (size, version, bytes) = read.map_err(|_| Error::NotFound)?;
    if file.size.is_some_and(|expected| expected != size)
        || (file.version.is_some() && file.version != version)
    {
        return Err(Error::Bad(
            "The file changed. Check the chat's files and try again.".into(),
        ));
    }
    let to = format!("{TO}/{}", tidy(path));
    let body = Body::from_stream(ReaderStream::new(bytes));
    let to = at.files.keep(&to, body, size).await?;
    Ok(Json(json!({ "path": to })))
}

async fn remove(at: Shared, name: String, file: At) -> Result<StatusCode> {
    let folder = folder(&name)?;
    let path = match file.path.as_str() {
        "" => "",
        path => in_folder(folder, path).ok_or(Error::NotFound)?,
    };
    let removed = at.workspace.remove(folder, path).await;
    removed.map_err(Error::Bad)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes(workspace: &Workspace, files: &Files) -> Router<Db> {
    let at = Shared {
        workspace: workspace.clone(),
        files: files.clone(),
    };
    Router::new()
        .route(
            "/api/workspace/{folder}",
            get(|State(at): State<Shared>, Path(f): Path<String>| list(at, f))
                .post(
                    |State(at): State<Shared>,
                     Path(f): Path<String>,
                     Query(named),
                     headers,
                     body| { add(at, f, named, headers, body) },
                )
                .delete(
                    |State(at): State<Shared>, Path(f): Path<String>, Query(file)| {
                        remove(at, f, file)
                    },
                )
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/workspace/{folder}/file",
            get(|State(at): State<Shared>, Path(f): Path<String>, Query(file)| send(at, f, file)),
        )
        .route(
            "/api/workspace/{folder}/keep",
            post(|State(at): State<Shared>, Path(f): Path<String>, Json(file)| keep(at, f, file)),
        )
        .with_state(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keep_during_an_overwrite_uses_only_the_selected_complete_file() {
        use crate::workspace::{Answer, Order, hear};
        use std::fs;
        use tokio::io::AsyncWriteExt;

        let (dir, workspace) = crate::workspace::tests::open();
        let at = Shared {
            workspace: workspace.clone(),
            files: Files::new(dir.path()),
        };
        let folder = "0123abcd";
        let path = "report.txt";
        workspace
            .write(folder, path, 15, &mut &b"original report"[..])
            .await
            .unwrap();
        let old = workspace.list(folder).await.unwrap().pop().unwrap();
        let selected = || Keep {
            path: path.into(),
            size: Some(old.size),
            version: old.version.clone(),
        };
        let saved = at.files.root().join("From chats/report.txt");

        // More than the socket can buffer. The receiver is writing but
        // cannot finish until it gets the last byte.
        let size = 1 << 20;
        let mut pending = workspace
            .order(&Order::Write {
                folder: folder.into(),
                path: path.into(),
                size,
            })
            .await
            .unwrap();
        pending
            .line
            .write_all(&vec![b'x'; size as usize - 1])
            .await
            .unwrap();
        assert_eq!(
            workspace.list(folder).await.unwrap().as_slice(),
            std::slice::from_ref(&old)
        );
        let _ = keep(at.clone(), folder.into(), selected()).await.unwrap();
        assert_eq!(fs::read(&saved).unwrap(), b"original report");
        pending.line.write_all(b"y").await.unwrap();
        assert!(matches!(hear(&mut pending.line).await, Ok(Answer::Done)));
        assert!(keep(at.clone(), folder.into(), selected()).await.is_err());

        // An equally long rewrite must also invalidate the old selection.
        workspace
            .write(folder, path, 15, &mut &b"finished report"[..])
            .await
            .unwrap();
        assert!(keep(at.clone(), folder.into(), selected()).await.is_err());
        assert!(!saved.with_file_name("report 2.txt").exists());
        let current = workspace.list(folder).await.unwrap().pop().unwrap();
        let file = serde_json::from_value(serde_json::to_value(current).unwrap()).unwrap();
        let _ = keep(at, folder.into(), file).await.unwrap();
        assert_eq!(
            fs::read(saved.with_file_name("report 2.txt")).unwrap(),
            b"finished report"
        );
    }

    #[tokio::test]
    async fn keep_from_a_reply_rejects_a_same_size_rewrite() {
        let (dir, workspace) = crate::workspace::tests::open();
        let at = Shared {
            workspace: workspace.clone(),
            files: Files::new(dir.path()),
        };
        let work = crate::ai::Work {
            place: workspace,
            folder: "0123abcd".into(),
            has: String::new(),
        };
        let path = "report.txt";
        work.place
            .write(&work.folder, path, 7, &mut &b"draft A"[..])
            .await
            .unwrap();
        let attachment = serde_json::to_value(work.attachment(path).await.unwrap()).unwrap();
        assert!(attachment["version"].is_string());
        work.place
            .write(&work.folder, path, 7, &mut &b"draft B"[..])
            .await
            .unwrap();
        let request = serde_json::from_value(attachment).unwrap();
        assert!(
            keep(at.clone(), work.folder.clone(), request)
                .await
                .is_err()
        );
        let target = at.files.root().join("From chats/report.txt");
        assert!(!target.exists());

        // Older saved replies still decode and use their size as before.
        let old = serde_json::from_value::<crate::ai::Attachment>(
            json!({"name": path, "mime": "text/plain", "path": path, "size": 7}),
        )
        .unwrap();
        assert!(old.version.is_none());
        let request = serde_json::from_value(serde_json::to_value(old).unwrap()).unwrap();
        let _ = keep(at, work.folder, request).await.unwrap();
        assert_eq!(std::fs::read(target).unwrap(), b"draft B");
    }

    #[tokio::test]
    async fn keep_checks_the_size_reported_before_reading() {
        use crate::workspace::{Answer, Caller, Line, Order, hear, say};
        use tokio::io::AsyncWriteExt;

        let dir = tempfile::tempdir().unwrap();
        let at = Shared {
            workspace: Workspace::new(dir.path()),
            files: Files::new(dir.path()),
        };
        let saved = at.files.root().join("From chats/note");
        for size in [8, 4] {
            // A synthetic workspace announces a size, then hangs up after four bytes.
            let (a, b) = tokio::net::UnixStream::pair().unwrap();
            let hub = &at.workspace.0;
            hub.state().waiting.push_back(Caller {
                line: Line::new(a),
                _room: hub.room.clone().try_acquire_owned().unwrap(),
            });
            let reply = async move {
                let mut line = Line::new(b);
                assert!(matches!(hear(&mut line).await, Ok(Order::Read { .. })));
                say(
                    &mut line,
                    &Answer::File {
                        size,
                        version: None,
                    },
                )
                .await
                .unwrap();
                line.write_all(b"note").await.unwrap();
            };
            let file = serde_json::from_value(json!({"path":"note"})).unwrap();
            let (result, ()) = tokio::join!(keep(at.clone(), "0123abcd".into(), file), reply);
            assert_eq!(result.is_ok(), size == 4);
            assert_eq!(saved.exists(), size == 4);
        }
        assert_eq!(std::fs::read(saved).unwrap(), b"note");
    }

    #[test]
    fn names_are_plain_and_free() {
        assert_eq!(tidy("../../etc/pass wd.txt"), "pass wd.txt");
        assert_eq!(tidy("C:\\x\\Töö.xlsx"), "Töö.xlsx");
        assert_eq!(tidy(".bashrc"), "bashrc");
        assert_eq!(tidy("..."), "file");
        assert_eq!(tidy(".\u{7}.png"), "png");
        assert_eq!(tidy(&format!("{}.png", "a".repeat(300))).len(), 104);
        let wide = tidy(&format!("{}.png", "🌿".repeat(100)));
        assert!(wide.ends_with(".png") && wide.len() <= 251);
        let taken = |n: &str| ["a.png", "a 2.png", "b"].contains(&n);
        assert_eq!(free("a.png", taken), "a 3.png");
        assert_eq!(free("b", taken), "b 2");
        assert_eq!(free("c.png", taken), "c.png");
    }
}
