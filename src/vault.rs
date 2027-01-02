//! Vaultwarden beside Trove: whether it runs, where it is, and the token for
//! its own settings page. `deploy/vaultwarden.sh` installs it and leaves
//! `vaultwarden.json` in the data directory; Trove has no rights over the
//! system and changes nothing itself. To move in an existing vault, Trove only
//! keeps the upload: the same script puts it in place.
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio_stream::StreamExt;

use crate::error::Error;
use crate::store::Db;
use crate::{auth, offsite};

/// Where Vaultwarden listens, as the setup script configures it.
const LOCAL: &str = "http://127.0.0.1:8222";

/// The uploaded vault, waiting for the setup script.
const UPLOAD: &str = "vaultwarden-import";

/// Where `deploy/vaultwarden.sh` leaves the newest nightly copy, in a folder
/// named by its day, for Trove to send away with the rest.
pub const COPIES: &str = "/var/backups/vaultwarden";

/// Copies are made and sent every night. One of them may fail.
const PATIENCE: i64 = 2 * 86_400;

/// Whether these first bytes are of something the script can unpack.
fn check(head: &[u8]) -> Result<(), Error> {
    if head.starts_with(b"\x1f\x8b")
        || head.starts_with(b"PK\x03\x04")
        || head.starts_with(b"SQLite format 3\0")
        || head.get(257..262) == Some(b"ustar")
    {
        return Ok(());
    }
    Err(Error::Bad(
        if head.trim_ascii_start().starts_with(b"{") || head.starts_with(b"folder,") {
            "That is a password export: import it in the vault itself, under Tools > Import data."
        } else {
            "That is not a Vaultwarden data folder (.tar.gz, .tar or .zip) or its db.sqlite3."
        }
        .into(),
    ))
}

async fn receive(dir: &Path, body: Body) -> Result<(), Error> {
    let part = dir.join(format!("{UPLOAD}.part"));
    let written = async {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o600);
        let mut file = options.open(&part).await?;
        let mut head = Vec::new();
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(std::io::Error::other)?;
            if head.len() < 262 {
                head.extend(chunk.iter().take(262 - head.len()));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        check(&head)?;
        tokio::fs::rename(&part, dir.join(UPLOAD)).await?;
        Ok(())
    };
    let written = written.await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    written
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Setup {
    url: String,
    token: String,
}

fn setup(dir: &Path) -> Option<Setup> {
    serde_json::from_slice(&std::fs::read(dir.join("vaultwarden.json")).ok()?).ok()
}

fn made(file: &Path) -> Option<i64> {
    Some(file.metadata().ok()?.mtime())
}

/// The newest copy on this device: its folder's name and when it was made. A
/// folder without the database is no copy.
pub fn newest_copy(copies: &Path) -> Option<(String, i64)> {
    std::fs::read_dir(copies)
        .ok()?
        .flatten()
        .filter_map(|folder| {
            let at = made(&folder.path().join("db.sqlite3"))?;
            Some((folder.file_name().into_string().ok()?, at))
        })
        .max_by_key(|(_, at)| *at)
}

// A legacy installation can have good backups in a directory that only
// the administrator can enter. Don't describe a failed check as a loss.
fn inspect_copies(copies: &Path) -> std::io::Result<Option<(String, i64)>> {
    let mut newest = None;
    for folder in std::fs::read_dir(copies)? {
        let folder = folder?;
        let kind = folder.file_type()?;
        if kind.is_symlink() {
            return Err(ErrorKind::InvalidData.into());
        }
        if !kind.is_dir() {
            continue;
        }
        let Ok(day) = folder.file_name().into_string() else {
            continue;
        };
        let db = match folder.path().join("db.sqlite3").symlink_metadata() {
            Ok(db) => db,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if db.is_symlink() {
            return Err(ErrorKind::InvalidData.into());
        }
        if !db.is_file() || db.len() == 0 {
            continue;
        }
        // Seeing a timestamp doesn't mean Trove can read the file to send
        // it off the device. Check access without reading the contents.
        let opened = std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(folder.path().join("db.sqlite3"))?
            .metadata()?;
        if opened.is_file()
            && opened.len() > 0
            && newest.as_ref().is_none_or(|(_, at)| opened.mtime() > *at)
        {
            newest = Some((day, opened.mtime()));
        }
    }
    Ok(newest)
}

/// What is wrong with the copies: the newest one `here`, and the one known to be
/// `away` from this device. They are made since `set_up`.
fn overdue(set_up: i64, here: Option<i64>, away: Option<i64>, now: i64) -> Option<&'static str> {
    let old = |at: i64| now - at > PATIENCE;
    match here {
        None => old(set_up).then_some("Trove finds no copy of the password vault"),
        Some(at) if old(at) => Some("The newest copy of the password vault is over two days old"),
        _ => away
            .is_some_and(old)
            .then_some("The newest copy of the password vault off the device is over two days old"),
    }
}

/// Why the vault's copies need you, if they do.
pub fn needs_you(conn: &Connection, dir: &Path) -> Option<&'static str> {
    // Only watched if it is installed.
    if !Path::new("/etc/init.d/vaultwarden").exists() {
        return None;
    }
    backup_status(
        Path::new(COPIES),
        dir,
        offsite::vault_sent(conn),
        chrono::Utc::now().timestamp(),
    )
    .warning
}

#[derive(Default)]
struct BackupStatus {
    copied: Option<i64>,
    warning: Option<&'static str>,
    unreadable: bool,
}

fn backup_status(copies: &Path, dir: &Path, sent: Option<i64>, now: i64) -> BackupStatus {
    let (copied, since) = match inspect_copies(copies) {
        Ok(newest) => (newest.map(|(_, at)| at), 0),
        // A new installation may not yet have a folder for its first export.
        Err(e) if e.kind() == ErrorKind::NotFound && !copies.exists() => {
            // The parent is created by the original job. Once present,
            // rewriting settings must not grant grace after a lost export.
            let since = if sent.is_none()
                && copies
                    .parent()
                    .is_some_and(|p| matches!(p.try_exists(), Ok(false)))
            {
                made(&dir.join("vaultwarden.json")).unwrap_or_default()
            } else {
                0
            };
            (None, since)
        }
        Err(e) => {
            return BackupStatus {
                copied: None,
                warning: Some(if e.kind() == ErrorKind::PermissionDenied {
                    "Trove lacks permission to check the vault backup folder"
                } else {
                    "Trove could not check the vault backup folder"
                }),
                unreadable: true,
            };
        }
    };
    BackupStatus {
        copied,
        warning: overdue(since, copied, sent, now),
        unreadable: false,
    }
}

async fn status(dir: PathBuf, db: Db) -> Json<Value> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap_or_default();
    let ask = async |path: &str| -> Option<String> {
        let response = client.get(format!("{LOCAL}{path}")).send().await.ok()?;
        response
            .status()
            .is_success()
            .then_some(response.text().await.ok()?)
    };
    let running = ask("/alive").await.is_some();
    let version = ask("/api/version")
        .await
        .map(|v| v.trim().trim_matches('"').to_string())
        .filter(|v| v.len() < 40);
    let found = setup(&dir);
    let sent = offsite::vault_sent(&db.lock());
    let backup = if Path::new("/etc/init.d/vaultwarden").exists() {
        backup_status(
            Path::new(COPIES),
            &dir,
            sent,
            chrono::Utc::now().timestamp(),
        )
    } else {
        BackupStatus {
            copied: newest_copy(Path::new(COPIES)).map(|(_, at)| at),
            ..BackupStatus::default()
        }
    };
    Json(json!({
        "set_up": found.is_some(),
        "running": running,
        "version": version,
        "url": found.as_ref().map(|s| s.url.clone()).filter(|u| u.starts_with("https://")),
        "import": dir.join(UPLOAD).is_file(),
        "copied": backup.copied,
        "sent": sent,
        "overdue": backup.warning,
        "backup_unreadable": backup.unreadable,
    }))
}

pub fn routes(dir: &Path) -> Router<Db> {
    let (read, reveal) = (dir.to_owned(), dir.to_owned());
    let (upload, discard) = (dir.to_owned(), dir.to_owned());
    Router::new()
        .route(
            "/api/vault",
            get(move |State(db): State<Db>| status(read.clone(), db)),
        )
        .route(
            "/api/vault/import",
            put(
                move |State(db): State<Db>, headers: HeaderMap, body: Body| {
                    let dir = upload.clone();
                    async move {
                        auth::only_browser(&db, &headers)?;
                        receive(&dir, body).await?;
                        Ok::<_, Error>(StatusCode::NO_CONTENT)
                    }
                },
            )
            .delete(move |State(db): State<Db>, headers: HeaderMap| {
                let dir = discard.clone();
                async move {
                    auth::only_browser(&db, &headers)?;
                    let _ = tokio::fs::remove_file(dir.join(UPLOAD)).await;
                    Ok::<_, Error>(StatusCode::NO_CONTENT)
                }
            })
            .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/vault/token",
            post(move |State(db): State<Db>, headers: HeaderMap| {
                let dir = reveal.clone();
                async move {
                    auth::only_browser(&db, &headers)?;
                    let found = setup(&dir).ok_or(Error::NotFound)?;
                    Ok::<_, Error>(Json(json!({ "token": found.token })))
                }
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vault_without_a_fresh_copy_is_noticed() {
        let now = 1_800_000_000;
        let ago = |hours: i64| now - hours * 3600;
        // The night before the last one failed, or nothing did.
        assert_eq!(overdue(0, Some(ago(47)), Some(ago(47)), now), None);
        assert_eq!(overdue(0, Some(ago(20)), None, now), None);
        let why = |here, away| overdue(0, here, away, now).unwrap();
        assert!(why(None, Some(ago(20))).contains("finds no copy"));
        assert!(why(Some(ago(49)), Some(ago(20))).contains("vault is over two days"));
        assert!(why(Some(ago(20)), Some(ago(49))).contains("off the device"));
        // A new vault has until the night after the next.
        assert_eq!(overdue(ago(20), None, None, now), None);
    }

    #[test]
    fn a_new_vault_and_an_inaccessible_backup_are_different() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let setup = data.join("vaultwarden.json");
        std::fs::write(&setup, "{}").unwrap();
        let now = made(&setup).unwrap();
        let parent = data.join("backups");
        let copies = parent.join("vaultwarden");
        let warning = |at| backup_status(&copies, data, None, at).warning;
        assert_eq!(warning(now + 3600), None);
        assert!(
            backup_status(&copies, data, Some(now - 4 * 86400), now)
                .warning
                .unwrap()
                .contains("no copy")
        );
        assert!(warning(now + PATIENCE + 1).unwrap().contains("no copy"));
        let day = copies.join("2027-01-04");
        std::fs::create_dir_all(&day).unwrap();
        assert!(warning(now).unwrap().contains("no copy"));
        let db = day.join("db.sqlite3");
        std::fs::write(&db, "").unwrap();
        assert!(warning(now).unwrap().contains("no copy"));
        std::fs::write(&db, "sample").unwrap();
        if data.metadata().unwrap().uid() != 0 {
            std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o000)).unwrap();
            let status = backup_status(&copies, data, None, now);
            assert!(status.unreadable);
            assert!(status.copied.is_none());
            // The sender must still attempt the readable day's export and
            // report transfer errors, even with an unreadable earlier day.
            let next = copies.join("2027-01-05");
            std::fs::create_dir(&next).unwrap();
            let latest = next.join("db.sqlite3");
            std::fs::write(&latest, "sample").unwrap();
            let at = std::time::UNIX_EPOCH + Duration::from_secs((now + 1) as u64);
            std::fs::File::open(&latest)
                .unwrap()
                .set_modified(at)
                .unwrap();
            assert_eq!(newest_copy(&copies), Some(("2027-01-05".into(), now + 1)));
            assert!(backup_status(&copies, data, None, now).unreadable);
            std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(warning(now), None);
        // No search permission, as with a parent owned by a different user.
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o600)).unwrap();
        let denied = warning(now);
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        if data.metadata().unwrap().uid() != 0 {
            assert!(denied.unwrap().contains("permission"));
        }
        assert_eq!(warning(now), None);
        std::fs::rename(&copies, data.join("saved")).unwrap();
        assert!(warning(now).unwrap().contains("no copy"));
        std::fs::create_dir(&copies).unwrap();
        std::os::unix::fs::symlink(data.join("saved/2027-01-04"), day).unwrap();
        assert!(backup_status(&copies, data, None, now).unreadable);
        let invalid = data.join("not-a-folder");
        std::fs::write(&invalid, "sample").unwrap();
        assert!(
            backup_status(&invalid, data, None, now)
                .warning
                .unwrap()
                .contains("could not check")
        );
    }

    #[test]
    fn a_copy_has_the_database_in_it() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(newest_copy(&dir.path().join("none")), None);
        let add = |day: &str| {
            std::fs::create_dir(dir.path().join(day)).unwrap();
            dir.path().join(day).join("db.sqlite3")
        };
        add("2027-01-03");
        assert_eq!(newest_copy(dir.path()), None);
        std::fs::write(add("2027-01-02"), "vault").unwrap();
        assert_eq!(newest_copy(dir.path()).unwrap().0, "2027-01-02");
    }

    #[tokio::test]
    async fn only_a_vault_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let waiting = dir.path().join(UPLOAD);
        let said = receive(dir.path(), Body::from(r#"{"items":[]}"#)).await;
        assert!(matches!(said, Err(Error::Bad(why)) if why.contains("password export")));
        assert!(!waiting.exists());
        let database = b"SQLite format 3\0rest".to_vec();
        receive(dir.path(), Body::from(database)).await.unwrap();
        assert!(waiting.exists());
    }
}
