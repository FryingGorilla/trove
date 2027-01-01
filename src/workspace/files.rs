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
async fn keep(at: Shared, name: String, file: At) -> Result<Json<Value>> {
    const TO: &str = "From chats";
    let folder = folder(&name)?;
    let path = in_folder(folder, &file.path).ok_or(Error::NotFound)?;
    let read = at.workspace.read(folder, path).await;
    let (_, bytes) = read.map_err(|_| Error::NotFound)?;
    let name = tidy(path);
    let to = free(&name, |n| at.files.has(&format!("{TO}/{n}")));
    let to = format!("{TO}/{to}");
    let body = Body::from_stream(ReaderStream::new(bytes));
    at.files.receive(&to, body).await?;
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

    #[test]
    fn names_are_plain_and_free() {
        assert_eq!(tidy("../../etc/pass wd.txt"), "pass wd.txt");
        assert_eq!(tidy("C:\\x\\Töö.xlsx"), "Töö.xlsx");
        assert_eq!(tidy(".bashrc"), "bashrc");
        assert_eq!(tidy("..."), "file");
        assert_eq!(tidy(".\u{7}.png"), "png");
        assert_eq!(tidy(&format!("{}.png", "a".repeat(300))).len(), 104);
        let taken = |n: &str| ["a.png", "a 2.png", "b"].contains(&n);
        assert_eq!(free("a.png", taken), "a 3.png");
        assert_eq!(free("b", taken), "b 2");
        assert_eq!(free("c.png", taken), "c.png");
    }
}
