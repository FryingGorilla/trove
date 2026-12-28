//! Your files: a folder of the data directory, browsed in the interface and
//! reached by other apps over WebDAV at /dav with a device token. Deleting in
//! the interface moves to a trash that is emptied after 30 days.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Query, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use dav_server::{DavHandler, fakels::FakeLs, localfs::LocalFs};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio_stream::StreamExt;

use crate::error::{Error, Result};
use crate::store::Db;

const KEEP_TRASH: Duration = Duration::from_secs(30 * 86400);

#[derive(Clone)]
pub struct Files {
    root: Arc<Path>,
    trash: Arc<Path>,
}

#[derive(Deserialize)]
struct At {
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    from: String,
    to: String,
}

impl Files {
    pub fn new(dir: &Path) -> Files {
        let files = Files {
            root: dir.join("files").into(),
            trash: dir.join("trash").into(),
        };
        let _ = std::fs::create_dir_all(&files.root);
        let _ = std::fs::create_dir_all(&files.trash);
        files
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file a path of the interface names, never outside the folder.
    fn at(&self, path: &str) -> Result<PathBuf> {
        let mut full = self.root.to_path_buf();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if part == "." || part == ".." || part.contains('\0') || part.len() > 255 {
                return Err(Error::Bad("not a file name".into()));
            }
            full.push(part);
            // A link could lead anywhere.
            if full.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
                return Err(Error::Bad("links are not followed".into()));
            }
        }
        Ok(full)
    }

    /// As `at`, but not the folder itself.
    fn inside(&self, path: &str) -> Result<PathBuf> {
        let full = self.at(path)?;
        if full == *self.root {
            return Err(Error::Bad("name a file or a folder".into()));
        }
        Ok(full)
    }

    fn list(&self, path: &str) -> Result<Vec<Value>> {
        let dir = self.at(path)?;
        let entries = std::fs::read_dir(dir).map_err(|_| Error::NotFound)?;
        let mut found = Vec::new();
        for entry in entries.flatten().take(5000) {
            let Ok(meta) = entry.metadata() else { continue };
            // Syncthing's own folders are not yours to tidy.
            let name = entry.file_name();
            let syncs = matches!(
                name.to_str(),
                Some(".stfolder" | ".stversions" | ".stignore")
            );
            if meta.is_symlink() || syncs {
                continue;
            }
            found.push(json!({
                "name": name.to_string_lossy(),
                "folder": meta.is_dir(),
                "size": meta.len(),
                "modified": meta.modified().ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
            }));
        }
        Ok(found)
    }

    /// Moves to the trash, keeping when it happened in the name.
    fn discard(&self, path: &str) -> Result<()> {
        let from = self.inside(path)?;
        let name = from
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::fs::create_dir_all(&self.trash)?;
        std::fs::rename(from, self.trash.join(format!("{now}-{name}"))).map_err(|_| Error::NotFound)
    }

    pub fn empty_old_trash(&self) {
        let Ok(entries) = std::fs::read_dir(&self.trash) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let at = name
                .split('-')
                .next()
                .and_then(|n| n.parse::<u128>().ok())
                .map(|n| UNIX_EPOCH + Duration::from_nanos(n.min(u64::MAX.into()) as u64));
            if at.is_some_and(|t| t.elapsed().is_ok_and(|e| e > KEEP_TRASH)) {
                let path = entry.path();
                let _ = if path.is_dir() {
                    std::fs::remove_dir_all(path)
                } else {
                    std::fs::remove_file(path)
                };
            }
        }
    }

    /// Writes an upload beside its place, then moves it there, so a broken
    /// connection leaves the old file.
    async fn receive(&self, path: &str, body: Body) -> Result<()> {
        let to = self.inside(path)?;
        let parent = to.parent().ok_or(Error::NotFound)?.to_path_buf();
        tokio::fs::create_dir_all(&parent).await?;
        if to.is_dir() {
            return Err(Error::Bad("a folder has that name".into()));
        }
        let random = crate::auth::random_hex().map_err(Error::Internal)?;
        let part = self.trash.join(format!("upload-{}", &random[..16]));
        let written = async {
            let mut file = tokio::fs::File::create(&part).await?;
            let mut stream = body.into_data_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(std::io::Error::other)?;
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            tokio::fs::rename(&part, &to).await
        }
        .await;
        if written.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        written.map_err(Error::from)
    }

    async fn send(&self, path: &str) -> Result<Response> {
        let full = self.inside(path)?;
        let file = tokio::fs::File::open(&full)
            .await
            .map_err(|_| Error::NotFound)?;
        let meta = file.metadata().await?;
        if !meta.is_file() {
            return Err(Error::NotFound);
        }
        let name = full
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ending = name.rsplit('.').next().unwrap_or_default().to_lowercase();
        // Only what a browser shows without running anything is shown; the
        // rest is saved.
        let kind = match ending.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            "mp3" => Some("audio/mpeg"),
            "m4a" => Some("audio/mp4"),
            "mp4" => Some("video/mp4"),
            "webm" => Some("video/webm"),
            "txt" | "md" | "csv" | "json" | "log" => Some("text/plain; charset=utf-8"),
            _ => None,
        };
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    c
                } else {
                    '_'
                }
            })
            .filter(|c| !"\"\\".contains(*c))
            .collect();
        let full_name: String = name
            .bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect();
        let shown = if kind.is_some() {
            "inline"
        } else {
            "attachment"
        };
        let disposition = format!("{shown}; filename=\"{safe}\"; filename*=UTF-8''{full_name}");
        let stream = tokio_util::io::ReaderStream::new(file);
        let mut response = Response::new(Body::from_stream(stream));
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(kind.unwrap_or("application/octet-stream")),
        );
        headers.insert(header::CONTENT_LENGTH, meta.len().into());
        if let Ok(value) = HeaderValue::from_str(&disposition) {
            headers.insert(header::CONTENT_DISPOSITION, value);
        }
        Ok(response)
    }
}

fn total(dir: &Path, depth: u8) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() && depth < 32 => total(&e.path(), depth + 1),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

pub fn routes(dir: &Path) -> Router<Db> {
    let files = Files::new(dir);
    let dav = DavHandler::builder()
        .strip_prefix("/dav")
        .filesystem(LocalFs::new(files.root(), false, false, false))
        .locksystem(FakeLs::new())
        .build_handler();
    let serve = move |request: Request| {
        let dav = dav.clone();
        async move { dav.handle(request).await.map(Body::new).into_response() }
    };
    let (list, discard, send, receive, make, rename, size) = (
        files.clone(),
        files.clone(),
        files.clone(),
        files.clone(),
        files.clone(),
        files.clone(),
        files,
    );
    Router::new()
        .route(
            "/api/files",
            get(async move |Query(at): Query<At>| list.list(&at.path).map(Json)).delete(
                async move |Query(at): Query<At>| {
                    discard.discard(&at.path).map(|()| StatusCode::NO_CONTENT)
                },
            ),
        )
        .route(
            "/api/files/raw",
            get(async move |Query(at): Query<At>| send.send(&at.path).await)
                .put(async move |Query(at): Query<At>, body: Body| {
                    receive
                        .receive(&at.path, body)
                        .await
                        .map(|()| StatusCode::NO_CONTENT)
                })
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/files/folder",
            post(async move |Json(at): Json<At>| -> Result<StatusCode> {
                let path = make.inside(&at.path)?;
                std::fs::create_dir(path).map_err(|_| Error::Bad("cannot make it".into()))?;
                Ok(StatusCode::NO_CONTENT)
            }),
        )
        .route(
            "/api/files/move",
            post(async move |Json(m): Json<Move>| -> Result<StatusCode> {
                let (from, to) = (rename.inside(&m.from)?, rename.inside(&m.to)?);
                if to.exists() {
                    return Err(Error::Bad("something is there already".into()));
                }
                std::fs::rename(from, to).map_err(|_| Error::Bad("cannot move it".into()))?;
                Ok(StatusCode::NO_CONTENT)
            }),
        )
        .route(
            "/api/files/size",
            get(async move || {
                let root = size.root.clone();
                let bytes = tokio::task::spawn_blocking(move || total(&root, 0))
                    .await
                    .unwrap_or(0);
                Json(json!({ "bytes": bytes }))
            }),
        )
        .route("/dav", any(serve.clone()))
        .route("/dav/", any(serve.clone()))
        .route("/dav/{*path}", any(serve))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::new(dir.path());
        for bad in ["..", "a/../../b", "./a"] {
            assert!(files.at(bad).is_err(), "{bad}");
        }
        assert_eq!(
            files.at("/etc//passwd").unwrap(),
            files.root.join("etc/passwd")
        );
        assert!(files.inside("").is_err());
        std::os::unix::fs::symlink("/etc", files.root.join("out")).unwrap();
        assert!(files.at("out/passwd").is_err());
    }
}
