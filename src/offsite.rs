//! A second copy of everything somewhere else: the daily database snapshots,
//! your files and the vault's own backups, sent with rclone to MEGA or any of
//! the providers it knows, encrypted before they leave.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Local;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::error::{Error, Result};
use crate::prefs::{keep_secret, secret};
use crate::store::Db;
use crate::vault;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// "mega", "webdav", "sftp", "s3" or "rclone" (a pasted configuration).
    pub kind: String,
    /// The folder there.
    pub folder: String,
    pub encrypt: bool,
    /// Your files too, not only the database.
    pub files: bool,
    /// Once a day on its own.
    pub daily: bool,
}

/// What the form sends. Secrets left empty keep what was stored.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Setup {
    kind: String,
    folder: String,
    encrypt: bool,
    files: bool,
    daily: bool,
    user: String,
    password: String,
    /// WebDAV's address, SFTP's host, S3's endpoint.
    address: String,
    /// A section of `rclone config show`, for anything else.
    conf: String,
    /// The phrase the copies are encrypted with.
    phrase: String,
    /// MEGA's two-factor code, good for the one sign-in.
    code: String,
}

#[derive(Clone)]
pub struct Offsite {
    dir: Arc<Path>,
    running: Arc<Mutex<()>>,
}

fn program() -> String {
    std::env::var("TROVE_RCLONE").unwrap_or_else(|_| "rclone".into())
}

fn installed() -> bool {
    let program = program();
    Path::new(&program).is_file()
        || std::env::var_os("PATH")
            .is_some_and(|all| std::env::split_paths(&all).any(|d| d.join(&program).is_file()))
}

/// rclone's own disguise for passwords in its configuration.
async fn obscure(password: &str) -> std::result::Result<String, String> {
    let mut child = Command::new(program())
        .args(["obscure", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start rclone: {e}"))?;
    let mut input = child.stdin.take().ok_or("no stdin")?;
    input
        .write_all(password.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    drop(input);
    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("rclone could not take the password".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

fn one_line(value: &str) -> std::result::Result<&str, String> {
    if value.contains(['\n', '\r']) {
        return Err("a value has a line break in it".into());
    }
    Ok(value.trim())
}

/// The lines of the `[offsite]` section a setup describes.
async fn section(setup: &Setup) -> std::result::Result<String, String> {
    let user = one_line(&setup.user)?;
    let address = one_line(&setup.address)?;
    let password = one_line(&setup.password)?;
    let need = |value: &str, what: &str| {
        (!value.is_empty())
            .then_some(())
            .ok_or_else(|| format!("fill in the {what}"))
    };
    Ok(match setup.kind.as_str() {
        "mega" => {
            need(user, "email address")?;
            need(password, "password")?;
            let code = one_line(&setup.code)?;
            if !code.is_empty() && !(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())) {
                return Err("the two-factor code is six digits".into());
            }
            let mut lines = format!(
                "type = mega\nuser = {user}\npass = {}\n",
                obscure(password).await?
            );
            if !code.is_empty() {
                lines.push_str(&format!("2fa = {code}\n"));
            }
            lines
        }
        "webdav" => {
            need(address, "address")?;
            format!(
                "type = webdav\nvendor = other\nurl = {address}\nuser = {user}\npass = {}\n",
                obscure(password).await?
            )
        }
        "sftp" => {
            need(address, "host")?;
            need(user, "user")?;
            format!(
                "type = sftp\nhost = {address}\nuser = {user}\npass = {}\n",
                obscure(password).await?
            )
        }
        "s3" => {
            need(address, "endpoint")?;
            need(user, "access key")?;
            need(password, "secret key")?;
            format!(
                "type = s3\nprovider = Other\nendpoint = {address}\n\
                 access_key_id = {user}\nsecret_access_key = {password}\n"
            )
        }
        "rclone" => {
            let mut lines = String::new();
            for line in setup.conf.lines().map(str::trim) {
                if line.is_empty() || line.starts_with(['[', '#', ';']) {
                    continue;
                }
                let key = line.split('=').next().unwrap_or_default().trim();
                // These would have rclone run a program.
                if key == "ssh" || key.contains("command") {
                    return Err(format!("{key} is not allowed here"));
                }
                if !line.contains('=') {
                    return Err("each line is like name = value".into());
                }
                lines.push_str(line);
                lines.push('\n');
            }
            need(&lines, "configuration")?;
            lines
        }
        _ => return Err("pick where the copies go".into()),
    })
}

impl Offsite {
    pub fn new(dir: &Path) -> Offsite {
        Offsite {
            dir: dir.into(),
            running: Arc::default(),
        }
    }

    fn settings(db: &Db) -> Settings {
        serde_json::from_str(&secret(&db.lock(), "backup.settings")).unwrap_or_default()
    }

    /// Writes rclone's configuration and says where to copy to.
    async fn prepare(&self, db: &Db) -> std::result::Result<(PathBuf, String), String> {
        let (section, phrase, mut sealed) = {
            let conn = db.lock();
            (
                secret(&conn, "backup.section"),
                secret(&conn, "backup.phrase"),
                secret(&conn, "backup.sealed"),
            )
        };
        if section.is_empty() {
            return Err("not set up yet".into());
        }
        let settings = Self::settings(db);
        let mut conf = format!("[offsite]\n{section}");
        let mut to = format!("offsite:{}", settings.folder);
        if settings.encrypt {
            // Disguised once and kept: rclone does it differently every time, and
            // a configuration that looks new is written afresh, which would lose
            // the sessions and renewed tokens rclone saved in it.
            if sealed.is_empty() {
                sealed = obscure(&phrase).await?;
                keep_secret(&db.lock(), "backup.sealed", &sealed).map_err(|e| format!("{e:?}"))?;
            }
            conf.push_str(&format!(
                "\n[sealed]\ntype = crypt\nremote = {to}\npassword = {sealed}\n"
            ));
            to = "sealed:".into();
        }
        let path = self.dir.join("rclone.conf");
        // rclone rewrites it when a provider renews a token: keep that.
        let kept = std::fs::read_to_string(self.dir.join("rclone.from")).unwrap_or_default();
        if kept != conf || !path.exists() {
            private(&path, &conf).map_err(|e| e.to_string())?;
            private(&self.dir.join("rclone.from"), &conf).map_err(|e| e.to_string())?;
        }
        Ok((path, to))
    }

    async fn rclone(&self, conf: &Path, args: &[&str]) -> std::result::Result<String, String> {
        let child = Command::new(program())
            .arg("--config")
            .arg(conf)
            // Easy on a phone's memory.
            .args(["--transfers", "2", "--checkers", "4", "--buffer-size", "4M"])
            .args(["--retries", "2", "--contimeout", "30s"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("cannot start rclone: {e}"))?;
        let output = tokio::time::timeout(Duration::from_secs(6 * 3600), child.wait_with_output())
            .await
            .map_err(|_| "it took over six hours".to_string())?
            .map_err(|e| e.to_string())?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        let last = said.lines().rfind(|l| !l.trim().is_empty());
        Err(last.unwrap_or("rclone failed").chars().take(300).collect())
    }

    /// Signs in at once, while a two-factor code is still good. rclone keeps the
    /// session in its configuration, so later runs need no code.
    async fn sign_in(&self, db: &Db) -> std::result::Result<(), String> {
        let _one = self
            .running
            .try_lock()
            .map_err(|_| "copies are being sent: try again after that")?;
        let folder = Self::settings(db).folder;
        let (conf, _) = self.prepare(db).await?;
        self.rclone(&conf, &["mkdir", &format!("offsite:{folder}")])
            .await
            .map(drop)
    }

    /// How much the copies take there, and how full the account is. Not every
    /// provider tells; MEGA does.
    async fn space(&self, db: &Db) -> Value {
        let Ok((conf, to)) = self.prepare(db).await else {
            return json!({});
        };
        let ask = async |command: &str| -> Value {
            let said = self.rclone(&conf, &[command, &to, "--json"]).await;
            said.ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        };
        space(&ask("size").await, &ask("about").await)
    }

    /// Sends everything. When the vault's copy among it was made, if there is one.
    async fn copy(&self, db: &Db) -> std::result::Result<Option<i64>, String> {
        let settings = Self::settings(db);
        let (conf, to) = self.prepare(db).await?;
        let join = |name: &str| match to.ends_with(':') || to.ends_with('/') {
            true => format!("{to}{name}"),
            false => format!("{to}/{name}"),
        };
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        let backups = text(self.dir.join("backups"));
        self.rclone(
            &conf,
            &[
                "copy",
                &backups,
                &join("database"),
                "--include",
                "daily-*.db",
            ],
        )
        .await?;
        // Two months of snapshots are enough there.
        self.rclone(&conf, &["delete", &join("database"), "--min-age", "60d"])
            .await?;
        if settings.files {
            let files = text(self.dir.join("files"));
            // What was changed or deleted here is moved aside there, not lost.
            let old = join(&format!("files-old/{}", Local::now().date_naive()));
            self.rclone(
                &conf,
                &["sync", &files, &join("files"), "--backup-dir", &old],
            )
            .await?;
        }
        // Only when there is a copy: an empty folder must not empty the other side.
        let Some((day, made)) = vault::newest_copy(Path::new(vault::COPIES)) else {
            return Ok(None);
        };
        let there = join("vaultwarden");
        let old = join(&format!("vaultwarden-old/{}", Local::now().date_naive()));
        self.rclone(
            &conf,
            &["sync", vault::COPIES, &there, "--backup-dir", &old],
        )
        .await?;
        let arrived = self
            .rclone(&conf, &["lsf", &format!("{there}/{day}")])
            .await?;
        if !arrived.lines().any(|name| name == "db.sqlite3") {
            return Err("the vault's copy did not arrive".into());
        }
        Ok(Some(made))
    }

    /// Copies now, and notes how it went.
    pub async fn run_once(&self, db: &Db) {
        let Ok(_one) = self.running.try_lock() else {
            return;
        };
        let note = |state: &str, why: &str, mut status: Value| {
            status["state"] = state.into();
            status["why"] = why.into();
            status["at"] = chrono::Utc::now().to_rfc3339().into();
            status["day"] = night(Local::now().naive_local()).into();
            let _ = keep_secret(&db.lock(), "backup.status", &status.to_string());
        };
        // The last figures stay up while it sends.
        let before: Value = serde_json::from_str(&secret(&db.lock(), "backup.status"))
            .unwrap_or_else(|_| json!({}));
        let vault_before = before["vault"].as_i64();
        note("running", "", before);
        let sent = self.copy(db).await;
        // Asked after a failure too: a full account is a reason to fail.
        let mut space = self.space(db).await;
        // What is there of the vault stays there when nothing newer is sent.
        space["vault"] = sent.clone().ok().flatten().or(vault_before).into();
        match sent {
            Ok(_) => note("done", "", space),
            Err(mut why) => {
                if why.contains("previous auth keys") {
                    why = "MEGA no longer accepts the saved sign-in: enter email, password \
                           and, with two-factor, a new code again"
                        .into();
                }
                crate::log::error("backup", &why);
                note("failed", &why, space);
            }
        }
    }

    /// Once a night, after the database snapshot and the vault's own copy. It
    /// never returns.
    pub async fn run(self, db: Db) {
        loop {
            tokio::time::sleep(Duration::from_secs(900)).await;
            let status: Value =
                serde_json::from_str(&secret(&db.lock(), "backup.status")).unwrap_or_default();
            let tonight = night(Local::now().naive_local());
            if Self::settings(&db).daily && status["day"] != tonight.as_str() {
                self.run_once(&db).await;
            }
        }
    }
}

/// The day a copy counts for. It turns at three, not at midnight: the vault is
/// copied at two (Alpine's daily cron), and that copy should go the same night.
fn night(now: chrono::NaiveDateTime) -> String {
    (now - chrono::Duration::hours(3)).date().to_string()
}

/// When the vault's newest copy off the device was made, where copies are to go
/// every night and one has.
pub fn vault_sent(conn: &Connection) -> Option<i64> {
    let settings: Settings =
        serde_json::from_str(&secret(conn, "backup.settings")).unwrap_or_default();
    let status: Value = serde_json::from_str(&secret(conn, "backup.status")).unwrap_or_default();
    status["vault"].as_i64().filter(|_| settings.daily)
}

/// The figures from what `rclone size` and `rclone about` answered.
fn space(size: &Value, about: &Value) -> Value {
    let mut found = json!({});
    if let Some(bytes) = size["bytes"].as_u64() {
        found["size"] = bytes.into();
    }
    if let (Some(used), Some(total @ 1..)) = (about["used"].as_u64(), about["total"].as_u64()) {
        found["used"] = used.into();
        found["total"] = total.into();
        found["nearly_full"] = (used as f64 >= total as f64 * 0.85).into();
    }
    found
}

/// Written so that only this server's user can read it.
fn private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(text.as_bytes())
}

async fn show(offsite: Offsite, State(db): State<Db>) -> Json<Value> {
    let settings = Offsite::settings(&db);
    let conn = db.lock();
    let status: Value = serde_json::from_str(&secret(&conn, "backup.status")).unwrap_or_default();
    let busy = offsite.running.try_lock().is_err();
    Json(json!({
        "installed": installed(),
        "configured": !secret(&conn, "backup.section").is_empty(),
        "settings": settings,
        "status": status,
        "running": busy,
    }))
}

async fn setup(
    offsite: Offsite,
    State(db): State<Db>,
    Json(setup): Json<Setup>,
) -> Result<StatusCode> {
    let folder = setup.folder.trim().trim_matches('/').to_string();
    let plain = |c: char| c.is_alphanumeric() || "-_./ ".contains(c);
    if folder.is_empty() || folder.len() > 100 || !folder.chars().all(plain) {
        return Err(Error::Bad("give a folder name".into()));
    }
    let (had, had_phrase) = {
        let conn = db.lock();
        let had: Settings =
            serde_json::from_str(&secret(&conn, "backup.settings")).unwrap_or_default();
        (had, secret(&conn, "backup.phrase"))
    };
    if setup.encrypt && setup.phrase.is_empty() && had_phrase.is_empty() {
        return Err(Error::Bad("choose an encryption phrase".into()));
    }
    // Nothing new typed for the same place: keep how to reach it.
    let keep = had.kind == setup.kind
        && setup.password.is_empty()
        && setup.conf.is_empty()
        && setup.code.is_empty();
    let has_code = setup.kind == "mega" && !setup.code.trim().is_empty();
    let new_section = match keep && !secret(&db.lock(), "backup.section").is_empty() {
        true => None,
        false => Some(section(&setup).await.map_err(Error::Bad)?),
    };
    let settings = Settings {
        kind: setup.kind,
        folder,
        encrypt: setup.encrypt,
        files: setup.files,
        daily: setup.daily,
    };
    let text = serde_json::to_string(&settings).map_err(|e| Error::Internal(e.to_string()))?;
    {
        let conn = db.lock();
        if let Some(section) = new_section {
            keep_secret(&conn, "backup.section", &section)?;
        }
        if !setup.phrase.is_empty() {
            keep_secret(&conn, "backup.phrase", &setup.phrase)?;
            keep_secret(&conn, "backup.sealed", "")?;
        }
        keep_secret(&conn, "backup.settings", &text)?;
    }
    if has_code && installed() {
        offsite.sign_in(&db).await.map_err(Error::Bad)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn forget(offsite: Offsite, State(db): State<Db>) -> Result<StatusCode> {
    let conn = db.lock();
    for key in [
        "backup.section",
        "backup.phrase",
        "backup.sealed",
        "backup.settings",
        "backup.status",
    ] {
        keep_secret(&conn, key, "")?;
    }
    for name in ["rclone.conf", "rclone.from"] {
        let _ = std::fs::remove_file(offsite.dir.join(name));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes(offsite: &Offsite) -> Router<Db> {
    let (read, save, now, remove) = (
        offsite.clone(),
        offsite.clone(),
        offsite.clone(),
        offsite.clone(),
    );
    Router::new()
        .route(
            "/api/backup",
            get(move |db| show(read.clone(), db))
                .put(move |db, body| setup(save.clone(), db, body))
                .delete(move |db| forget(remove.clone(), db)),
        )
        .route(
            "/api/backup/run",
            post(async move |State(db): State<Db>| {
                if !installed() {
                    return Err(Error::Bad("rclone is not installed on the server".into()));
                }
                let offsite = now.clone();
                tokio::spawn(async move { offsite.run_once(&db).await });
                Ok(StatusCode::ACCEPTED)
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_night_turns_after_the_vault_is_copied() {
        let at = |time: &str| night(time.parse().unwrap());
        assert_eq!(at("2026-12-30T02:30:00"), "2026-12-29");
        assert_eq!(at("2026-12-30T03:00:00"), "2026-12-30");
    }

    #[test]
    fn a_nearly_full_account_is_noticed() {
        let size = json!({ "count": 3, "bytes": 1200 });
        let at = |used: u64| space(&size, &json!({ "used": used, "total": 1000, "free": 0 }));
        assert_eq!(at(840)["nearly_full"], false);
        assert_eq!(at(850)["nearly_full"], true);
        assert_eq!(at(850)["size"], 1200);
        // A provider that does not tell.
        assert_eq!(space(&size, &Value::Null), json!({ "size": 1200 }));
    }
}
