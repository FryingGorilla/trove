//! Vaultwarden beside Trove: whether it runs, where it is, and the token for
//! its own settings page. `deploy/vaultwarden.sh` installs it and leaves
//! `vaultwarden.json` in the data directory; Trove has no rights over the
//! system and changes nothing itself. To move in an existing vault, Trove only
//! keeps the upload: the same script puts it in place.
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Query, State};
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

/// Left by setup until the new vault or its predecessor is healthy again.
const RECOVERY: &str = "/etc/conf.d/.vaultwarden-import";

/// Where `deploy/vaultwarden.sh` leaves the newest nightly copy, in a folder
/// named by its day, for Trove to send away with the rest.
pub const COPIES: &str = "/var/lib/trove-vault-backup/vaultwarden";
const LEGACY_COPIES: &str = "/var/backups/vaultwarden";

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

// Setup uses flock on this same directory. A nightly copy has its own lock.
struct UploadLock(std::fs::File);

impl Drop for UploadLock {
    fn drop(&mut self) {
        // A concurrently spawned child can hold a duplicate until exec.
        // Closing our descriptor alone can leave an immediate retry blocked.
        let _ = self.0.unlock();
    }
}

fn lock_upload(dir: &Path) -> Result<UploadLock, Error> {
    let lock = std::fs::File::open(dir)?;
    match lock.try_lock() {
        Ok(()) => Ok(UploadLock(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Err(Error::Bad(
            "The vault is busy. Wait for setup or upload to finish.".into(),
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

async fn remove(path: &Path) -> Result<(), Error> {
    match tokio::fs::remove_file(path).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

// Match check_upload in deploy/vaultwarden.sh even for older uploads.
// Pinning the file changes ctime, but leaves its inode and mtime intact.
fn upload_id(dir: &Path) -> Option<String> {
    let m = dir.join(UPLOAD).symlink_metadata().ok()?;
    m.is_file().then(|| {
        format!(
            "{}-{}-{}-{:09}",
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec()
        )
    })
}

#[derive(Deserialize)]
struct Discard {
    id: Option<String>,
}

fn upload_changed() -> Error {
    Error::Bad("The waiting upload changed. Refresh and check it before discarding.".into())
}

fn discard_upload(dir: &Path, id: Option<String>, recovery: &Path) -> Result<(), Error> {
    let _lock = lock_upload(dir)?;
    if recovery.is_dir() {
        return Err(Error::Bad("Finish recovering the vault first.".into()));
    }
    let id = id.ok_or_else(upload_changed)?;
    if upload_id(dir).as_deref() != Some(&id) {
        return Err(upload_changed());
    }

    // Older writers can replace the upload without taking the lock. Capture
    // the file before checking it again, and never overwrite a previous hold.
    let hold = dir.join(".vaultwarden-discard");
    if hold.try_exists()? {
        return Err(Error::Bad(
            "Check .vaultwarden-discard in Trove’s data folder for an interrupted discard.".into(),
        ));
    }
    std::fs::DirBuilder::new().mode(0o700).create(&hold)?;
    let result = std::fs::rename(dir.join(UPLOAD), hold.join(UPLOAD))
        .map_err(Error::from)
        .and_then(|()| discard_captured(dir, &hold, &id));
    if !hold.join(UPLOAD).try_exists()? {
        std::fs::remove_dir(hold)?;
    }
    result
}

fn discard_captured(dir: &Path, hold: &Path, id: &str) -> Result<(), Error> {
    let changed = upload_id(hold).as_deref() != Some(id);
    let file = hold.join(UPLOAD);
    if changed && std::fs::hard_link(&file, dir.join(UPLOAD)).is_err() {
        return Err(Error::Bad(
            "The upload changed. Keep the replacement in .vaultwarden-discard in Trove’s data folder.".into(),
        ));
    }
    std::fs::remove_file(file)?;
    if changed {
        Err(upload_changed())
    } else {
        Ok(())
    }
}

async fn receive(dir: &Path, body: Body) -> Result<(), Error> {
    let _lock = lock_upload(dir)?;
    let waiting = dir.join(UPLOAD);
    if waiting.try_exists()? {
        return Err(Error::Bad("A vault is already waiting for import.".into()));
    }
    // Older versions use .part without locking. Leave that file alone.
    let part = dir.join(format!("{UPLOAD}.uploading"));
    remove(&part).await?;
    let written = async {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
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
        file.sync_all().await?;
        // Never overwrite another upload, even from a version without the lock.
        tokio::fs::hard_link(&part, waiting).await?;
        Ok(())
    };
    let written = written.await;
    remove(&part).await?;
    written
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Setup {
    url: String,
    token: String,
    published: Option<bool>,
}

fn setup(dir: &Path) -> Option<Setup> {
    serde_json::from_slice(&std::fs::read(dir.join("vaultwarden.json")).ok()?).ok()
}

fn made(file: &Path) -> Option<i64> {
    Some(file.metadata().ok()?.mtime())
}

// Setup marks a change of vault before replacement. The backup job renames
// the marker only after publishing a complete snapshot of that vault.
fn backup_pending(copies: &Path) -> bool {
    copies.with_file_name(".vaultwarden-pending").exists()
}

fn sent_copy(copies: &Path, sent: Option<i64>) -> Option<i64> {
    if backup_pending(copies) {
        return None;
    }
    let since = copies.with_file_name(".vaultwarden-since");
    match since.metadata() {
        // The offsite record contains the snapshot's time in whole seconds.
        // A tie with the import itself cannot identify the new vault.
        Ok(import) => sent.filter(|at| *at > import.mtime()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => sent,
        Err(_) => None,
    }
}

// The job installs its lock before it can verify or publish anything.
fn published(copies: &Path) -> bool {
    copies.with_file_name(".vaultwarden-ready").is_file()
}

/// The sender only takes a guarded export. Older copies are for recovery.
pub fn newest_copy(copies: &Path) -> Option<(String, i64)> {
    if !published(copies) {
        return None;
    }
    inspect_copies(copies).ok().flatten()
}

// A legacy installation can have good backups in a directory that only
// the administrator can enter. Don't describe a failed check as a loss.
fn inspect_copies(copies: &Path) -> std::io::Result<Option<(String, i64)>> {
    if backup_pending(copies) {
        return Ok(None);
    }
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
            .then_some("No vault copy off the device has been confirmed in the last two days"),
    }
}

/// Why the vault's copies need you, if they do.
pub fn needs_you(conn: &Connection, dir: &Path) -> Option<&'static str> {
    if Path::new(RECOVERY).is_dir() {
        return Some("Vaultwarden setup or recovery is unfinished");
    }
    backup_status(conn, dir).warning
}

#[derive(Default)]
struct Backups {
    pending: bool,
    upgrade: bool,
    unreadable: bool,
    copied: Option<i64>,
    sent: Option<i64>,
    warning: Option<&'static str>,
}

fn backup_status(conn: &Connection, dir: &Path) -> Backups {
    let job = Path::new("/etc/periodic/daily/vaultwarden-backup").is_file();
    if !job
        && !Path::new("/etc/init.d/vaultwarden").exists()
        && !dir.join("vaultwarden.json").is_file()
        && !Path::new(COPIES).parent().unwrap().exists()
    {
        return Backups::default();
    }
    check_backups(
        Path::new(COPIES),
        Path::new(LEGACY_COPIES),
        job,
        dir,
        offsite::vault_sent(conn),
        chrono::Utc::now().timestamp(),
    )
}

fn check_backups(
    current: &Path,
    legacy: &Path,
    job: bool,
    dir: &Path,
    sent: Option<i64>,
    now: i64,
) -> Backups {
    // Never fall back to an older generation after setup has begun, even
    // when the new folder is missing or inaccessible.
    let started = !matches!(current.parent().unwrap().try_exists(), Ok(false));
    let copies = if started { current } else { legacy };
    let pending = backup_pending(copies);
    let ready = started && published(copies);
    let result = inspect_copies(copies);
    let unreadable = result
        .as_ref()
        .is_err_and(|e| e.kind() != ErrorKind::NotFound);
    let copied = result
        .as_ref()
        .ok()
        .and_then(|c| c.as_ref())
        .filter(|_| !started || ready)
        .map(|(_, at)| *at);
    let warning = match result {
        _ if pending => Some("The imported vault has no verified backup yet"),
        Ok(_) if started && !ready => Some("The upgraded vault backup has not been confirmed"),
        Ok(_) => overdue(0, copied, sent, now),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Rewriting the setup address cannot renew a first-night grace period.
            let since = if started
                || job
                || sent.is_some()
                || !matches!(copies.parent().unwrap().try_exists(), Ok(false))
            {
                0
            } else {
                made(&dir.join("vaultwarden.json")).unwrap_or_default()
            };
            overdue(since, None, sent, now)
        }
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            Some("Trove lacks permission to check the vault backup folder")
        }
        Err(_) => Some("Trove could not check the vault backup folder"),
    };
    Backups {
        pending,
        unreadable,
        upgrade: (job || started || copied.is_some() || warning.is_some())
            && (!ready || copied.is_none()),
        copied,
        sent: copied.and_then(|_| sent_copy(copies, sent)),
        warning,
    }
}

// A generic HTTP success page is not evidence that Vaultwarden answered.
// Versions that don't report a version can still return their clock on /alive.
fn responding(alive: Option<&str>, version: Option<&str>) -> bool {
    let Some(reply) = alive else { return false };
    version.is_some()
        || chrono::DateTime::parse_from_rfc3339(reply.trim().trim_matches('"')).is_ok()
}

async fn status(dir: PathBuf, db: Db) -> Json<Value> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok();
    let ask = async |path: &str| -> Option<String> {
        let response = client
            .as_ref()?
            .get(format!("{LOCAL}{path}"))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.text().await.ok()
    };
    let alive = ask("/alive").await;
    let version = ask("/api/version")
        .await
        .map(|v| v.trim().trim_matches('"').to_string())
        .filter(|v| {
            v.len() < 40
                && v.trim_start_matches('v')
                    .split_once('.')
                    .is_some_and(|(major, minor)| {
                        major.parse::<u32>().is_ok()
                            && minor.starts_with(|c: char| c.is_ascii_digit())
                    })
        });
    let found = setup(&dir);
    let recovering = Path::new(RECOVERY).is_dir();
    let url = found
        .as_ref()
        .map(|s| &s.url)
        .filter(|u| !recovering && u.starts_with("https://"));
    let upload = upload_id(&dir);
    let backups = backup_status(&db.lock(), &dir);
    Json(json!({
        "set_up": found.is_some(),
        "key_available": !recovering && found.as_ref().is_some_and(|s| !s.token.is_empty()),
        "published": found.as_ref().and_then(|s| s.published),
        "backup_upgrade": backups.upgrade,
        "backup_unreadable": backups.unreadable,
        "running": !recovering && responding(alive.as_deref(), version.as_deref()),
        "version": version,
        "url": url,
        "import": upload.is_some(),
        "upload_id": upload,
        "recovering": recovering,
        "backup_pending": backups.pending,
        "copied": backups.copied,
        "sent": backups.sent,
        "overdue": if recovering { Some("Vaultwarden setup or recovery is unfinished") } else { backups.warning },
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
            .delete(
                move |State(db): State<Db>, headers: HeaderMap, Query(upload): Query<Discard>| {
                    let dir = discard.clone();
                    async move {
                        auth::only_browser(&db, &headers)?;
                        tokio::task::spawn_blocking(move || {
                            discard_upload(&dir, upload.id, Path::new(RECOVERY))
                        })
                        .await
                        .map_err(std::io::Error::other)??;
                        Ok::<_, Error>(StatusCode::NO_CONTENT)
                    }
                },
            )
            .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/vault/token",
            post(move |State(db): State<Db>, headers: HeaderMap| {
                let dir = reveal.clone();
                async move {
                    auth::only_browser(&db, &headers)?;
                    let found = setup(&dir)
                        .filter(|s| !s.token.is_empty())
                        .ok_or(Error::NotFound)?;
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
        let current = data.join("new/vaultwarden");
        let warning = |at| check_backups(&current, &copies, false, data, None, at).warning;
        assert_eq!(warning(now + 3600), None);
        assert!(warning(now + PATIENCE + 1).unwrap().contains("no copy"));
        let day = copies.join("2027-01-04");
        std::fs::create_dir_all(&day).unwrap();
        assert!(warning(now).unwrap().contains("no copy"));
        std::fs::write(day.join("db.sqlite3"), "sample").unwrap();
        assert_eq!(warning(now), None);
        // No search permission, as with a parent owned by a different user.
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o600)).unwrap();
        let denied = warning(now);
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        if data.metadata().unwrap().uid() != 0 {
            assert!(denied.unwrap().contains("permission"));
        }
        assert_eq!(warning(now), None);
        std::fs::rename(&copies, data.join("prior")).unwrap();
        assert!(warning(now).unwrap().contains("no copy"));
        std::fs::create_dir(&copies).unwrap();
        std::os::unix::fs::symlink(data.join("prior/2027-01-04"), day).unwrap();
        assert!(check_backups(&current, &copies, false, data, None, now).unreadable);
        let invalid = data.join("not-a-folder");
        std::fs::write(&invalid, "sample").unwrap();
        assert!(
            check_backups(&current, &invalid, false, data, None, now)
                .warning
                .unwrap()
                .contains("could not check")
        );
    }

    #[test]
    fn installing_the_lock_or_rewriting_setup_cannot_confirm_a_backup() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().unwrap();
        let dir = data.path();
        let legacy = dir.join("old/vaultwarden");
        let current = dir.join("new/vaultwarden");
        let old = legacy.join("2031-02-20");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("db.sqlite3"), "previous").unwrap();
        let now = made(&old.join("db.sqlite3")).unwrap();
        let status = || check_backups(&current, &legacy, true, dir, Some(now), now);
        assert_eq!(status().copied, Some(now));
        assert!(status().upgrade);
        assert_eq!(newest_copy(&legacy), None);

        std::fs::create_dir(dir.join("new")).unwrap();
        std::fs::write(current.with_file_name(".vaultwarden-lock"), "").unwrap();
        std::fs::write(dir.join("vaultwarden.json"), "{}").unwrap();
        assert!(status().warning.unwrap().contains("no copy"));
        assert!(status().upgrade && status().copied.is_none() && status().sent.is_none());
        let day = current.join("2031-02-20");
        std::fs::create_dir_all(&day).unwrap();
        let db = day.join("db.sqlite3");
        std::fs::write(&db, "current").unwrap();
        assert!(status().warning.is_some() && status().upgrade);
        assert_eq!(newest_copy(&current), None);
        std::fs::write(current.with_file_name(".vaultwarden-ready"), "").unwrap();
        assert!(!status().upgrade && status().warning.is_none());
        assert!(newest_copy(&current).is_some());

        if dir.metadata().unwrap().uid() != 0 {
            std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o000)).unwrap();
            assert!(db.metadata().unwrap().len() > 0);
            assert!(status().warning.unwrap().contains("permission"));
            assert!(status().upgrade && status().copied.is_none() && status().sent.is_none());
            assert_eq!(newest_copy(&current), None);
        }
        std::fs::remove_file(db).unwrap();
        assert!(status().upgrade && status().warning.is_some());
    }

    #[test]
    fn a_copy_has_the_database_in_it() {
        let parent = tempfile::tempdir().unwrap();
        std::fs::write(parent.path().join(".vaultwarden-ready"), "").unwrap();
        let dir = tempfile::tempdir_in(parent.path()).unwrap();
        assert_eq!(newest_copy(&parent.path().join("none")), None);
        let add = |day: &str| {
            std::fs::create_dir(dir.path().join(day)).unwrap();
            dir.path().join(day).join("db.sqlite3")
        };
        let missing = add("2027-01-03");
        assert_eq!(newest_copy(dir.path()), None);
        std::fs::create_dir(missing).unwrap();
        std::fs::write(add("2027-01-04"), "").unwrap();
        assert_eq!(newest_copy(dir.path()), None);
        std::fs::write(add("2027-01-02"), "vault").unwrap();
        assert_eq!(newest_copy(dir.path()).unwrap().0, "2027-01-02");
    }

    #[test]
    fn setup_keeps_previous_addresses_and_distinguishes_unconfirmed_publication() {
        let dir = tempfile::tempdir().unwrap();
        let info = dir.path().join("vaultwarden.json");
        std::fs::write(&info, r#"{"url":"https://vault.invalid"}"#).unwrap();
        assert_eq!(setup(dir.path()).unwrap().published, None);
        std::fs::write(
            &info,
            r#"{"url":"https://vault.invalid","published":false}"#,
        )
        .unwrap();
        let saved = setup(dir.path()).unwrap();
        assert_eq!(saved.url, "https://vault.invalid");
        assert_eq!(saved.published, Some(false));
    }

    #[test]
    fn setup_can_pin_a_waiting_upload_without_changing_its_identity() {
        use std::fs::FileTimes;
        use std::time::UNIX_EPOCH;

        let dir = tempfile::tempdir().unwrap();
        let waiting = dir.path().join(UPLOAD);
        std::fs::write(&waiting, b"example").unwrap();
        let file = std::fs::File::options().write(true).open(&waiting).unwrap();
        let mtime = UNIX_EPOCH + Duration::new(1_800_000_000, 123_000_000);
        file.set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
        let id = upload_id(dir.path()).unwrap();
        assert_eq!(
            id,
            format!("{}-7-1800000000-123000000", file.metadata().unwrap().ino())
        );
        std::fs::hard_link(&waiting, dir.path().join("source")).unwrap();
        assert_eq!(upload_id(dir.path()), Some(id));
    }

    #[test]
    fn a_previous_vaults_copies_do_not_cover_an_import() {
        let dir = tempfile::tempdir().unwrap();
        let copies = dir.path().join("published");
        std::fs::write(dir.path().join(".vaultwarden-ready"), "").unwrap();
        let day = copies.join("2031-02-20");
        std::fs::create_dir_all(&day).unwrap();
        let database = day.join("db.sqlite3");
        std::fs::write(&database, "previous").unwrap();
        let old = made(&database).unwrap();
        assert_eq!(sent_copy(&copies, Some(old)), Some(old));

        let pending = dir.path().join(".vaultwarden-pending");
        std::fs::write(&pending, "").unwrap();
        assert_eq!(newest_copy(&copies), None);
        assert_eq!(sent_copy(&copies, Some(old)), None);
        let since = made(&pending).unwrap();
        std::fs::write(&database, "new").unwrap();
        std::fs::rename(pending, dir.path().join(".vaultwarden-since")).unwrap();
        assert!(newest_copy(&copies).is_some());
        assert_eq!(sent_copy(&copies, Some(since)), None);
        assert_eq!(sent_copy(&copies, Some(since + 1)), Some(since + 1));
    }

    #[test]
    fn a_placeholder_page_is_not_a_running_vault() {
        assert!(!responding(Some("ready"), None));
        assert!(!responding(None, Some("1.2.3")));
        assert!(responding(Some("ready"), Some("1.2.3")));
        assert!(responding(Some("\"2031-02-20T08:15:05Z\""), None));
    }

    #[tokio::test]
    async fn only_the_upload_that_was_confirmed_can_be_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = dir.path().join("recovery");
        let dir = dir.path();
        let waiting = dir.join(UPLOAD);
        std::fs::write(&waiting, b"older upload").unwrap();
        let id = upload_id(dir);
        assert!(discard_upload(dir, None, &recovery).is_err());
        discard_upload(dir, id.clone(), &recovery).unwrap();
        receive(dir, Body::from("SQLite format 3\0replacement"))
            .await
            .unwrap();
        assert!(discard_upload(dir, id, &recovery).is_err());
        std::fs::create_dir(&recovery).unwrap();
        assert!(discard_upload(dir, upload_id(dir), &recovery).is_err());
        assert_eq!(
            std::fs::read(waiting).unwrap(),
            b"SQLite format 3\0replacement"
        );
    }

    #[test]
    fn a_replacement_during_discard_is_returned_or_kept_separately() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let waiting = dir.join(UPLOAD);
        std::fs::write(&waiting, b"selected").unwrap();
        let id = upload_id(dir).unwrap();
        let hold = dir.join(".vaultwarden-discard");
        std::fs::create_dir(&hold).unwrap();
        let captured = hold.join(UPLOAD);
        std::fs::write(&captured, b"replacement").unwrap();
        std::fs::remove_file(&waiting).unwrap();
        assert!(discard_captured(dir, &hold, &id).is_err());
        assert_eq!(std::fs::read(&waiting).unwrap(), b"replacement");

        std::fs::rename(&waiting, &captured).unwrap();
        std::fs::write(&waiting, b"third upload").unwrap();
        assert!(discard_captured(dir, &hold, &id).is_err());
        assert!(discard_upload(dir, upload_id(dir), &dir.join("recovery")).is_err());
        assert_eq!(std::fs::read(waiting).unwrap(), b"third upload");
        assert_eq!(std::fs::read(captured).unwrap(), b"replacement");
    }

    #[tokio::test]
    async fn changing_the_upload_and_revealing_the_key_need_a_browser_session() {
        use axum::http::Request;
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let (db, _) = crate::database(dir.path()).unwrap();
        let app = routes(dir.path()).with_state(db);
        for request in [
            Request::put("/api/vault/import"),
            Request::delete("/api/vault/import"),
            Request::post("/api/vault/token"),
        ] {
            let request = request.body(Body::from("SQLite format 3\0test")).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        assert!(!dir.path().join(UPLOAD).exists());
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
        let other = Body::from("SQLite format 3\0second");
        assert!(matches!(
            receive(dir.path(), other).await,
            Err(Error::Bad(_))
        ));
        assert_eq!(std::fs::read(waiting).unwrap(), b"SQLite format 3\0rest");
    }

    #[tokio::test]
    async fn an_interrupted_upload_is_safe_to_retry_once_setup_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join(format!("{UPLOAD}.uploading"));
        let lock = lock_upload(dir.path()).unwrap();
        let _inherited = lock.0.try_clone().unwrap();
        std::fs::write(&part, b"still writing").unwrap();
        let database = || Body::from("SQLite format 3\0new");
        assert!(matches!(
            receive(dir.path(), database()).await,
            Err(Error::Bad(_))
        ));
        assert_eq!(std::fs::read(&part).unwrap(), b"still writing");
        drop(lock);

        let chunks = tokio_stream::iter([
            Ok("SQLite format 3\0partial"),
            Err(std::io::Error::other("disconnected")),
        ]);
        assert!(
            receive(dir.path(), Body::from_stream(chunks))
                .await
                .is_err()
        );
        assert!(!part.exists() && !dir.path().join(UPLOAD).exists());
        receive(dir.path(), database()).await.unwrap();
        assert_eq!(
            std::fs::read(dir.path().join(UPLOAD)).unwrap(),
            b"SQLite format 3\0new"
        );
    }
}
