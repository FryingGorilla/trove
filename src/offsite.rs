//! A second copy of everything somewhere else: the daily database snapshots,
//! your files and the vault's own backups, sent with rclone to MEGA or any of
//! the providers it knows, encrypted before they leave.
use std::fs::{self, File};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Local, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::backup::{Daily, check_snapshot, dailies};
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
    program: Arc<Path>,
    copies: Arc<Path>,
}

/// rclone's own disguise for passwords in its configuration.
async fn obscure(program: &Path, password: &str) -> std::result::Result<String, String> {
    let mut child = Command::new(program)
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
    let value = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || value.trim().is_empty() {
        return Err("rclone could not take the password".into());
    }
    Ok(value.trim().into())
}

fn one_line(value: &str) -> std::result::Result<&str, String> {
    if value.contains(['\n', '\r']) {
        return Err("a value has a line break in it".into());
    }
    Ok(value.trim())
}

/// The lines of the `[offsite]` section a setup describes.
async fn section(program: &Path, setup: &Setup) -> std::result::Result<String, String> {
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
                obscure(program, password).await?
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
                obscure(program, password).await?
            )
        }
        "sftp" => {
            need(address, "host")?;
            need(user, "user")?;
            format!(
                "type = sftp\nhost = {address}\nuser = {user}\npass = {}\n",
                obscure(program, password).await?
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
                    return Err("External commands are not allowed here.".into());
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

fn configuration(settings: &Settings, section: &str, sealed: &str) -> (String, String) {
    let mut conf = format!("[offsite]\n{section}");
    let mut to = format!("offsite:{}", settings.folder);
    if settings.encrypt {
        conf.push_str(&format!(
            "\n[sealed]\ntype = crypt\nremote = {to}\npassword = {sealed}\n"
        ));
        to = "sealed:".into();
    }
    (conf, to)
}

/// Keep rclone's refreshed credentials, never the one-use code.
fn signed_in(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path)?;
    let mut lines = text.lines().skip_while(|line| line.trim() != "[offsite]");
    lines.next();
    let mut section = String::new();
    for line in lines.take_while(|line| !line.trim_start().starts_with('[')) {
        if !line
            .split_once('=')
            .is_some_and(|(key, _)| key.trim() == "2fa")
        {
            section.push_str(line);
            section.push('\n');
        }
    }
    if section.trim().is_empty() {
        return Err(Error::Bad("rclone did not keep the sign-in.".into()));
    }
    Ok(format!("{}\n", section.trim_end()))
}

/// rclone can rewrite the file and leave a previous version alongside it.
/// Keep both separate from the working sign-in, even on cancellation.
struct Trial(PathBuf);

struct VaultCopy {
    made: i64,
    generation: String,
    digest: String,
}

impl Drop for Trial {
    fn drop(&mut self) {
        if fs::remove_dir_all(&self.0).is_err() {
            crate::log::error("backup", "Could not remove the temporary sign-in.");
        }
    }
}

impl Offsite {
    pub fn new(dir: &Path) -> Offsite {
        Offsite {
            dir: dir.into(),
            running: Arc::default(),
            program: PathBuf::from(
                std::env::var_os("TROVE_RCLONE").unwrap_or_else(|| "rclone".into()),
            )
            .into(),
            copies: Path::new(vault::COPIES).into(),
        }
    }

    fn installed(&self) -> bool {
        self.program.is_file()
            || std::env::var_os("PATH").is_some_and(|all| {
                std::env::split_paths(&all).any(|d| d.join(&self.program).is_file())
            })
    }

    fn settings(conn: &Connection) -> Settings {
        serde_json::from_str(&secret(conn, "backup.settings")).unwrap_or_default()
    }

    /// Writes rclone's configuration and says where to copy to.
    async fn prepare(&self, db: &Db) -> std::result::Result<(PathBuf, String), String> {
        let (settings, section, phrase, mut sealed) = {
            let conn = db.lock();
            (
                Self::settings(&conn),
                secret(&conn, "backup.section"),
                secret(&conn, "backup.phrase"),
                secret(&conn, "backup.sealed"),
            )
        };
        if section.is_empty() || settings.kind.is_empty() || settings.folder.is_empty() {
            return Err("not set up yet".into());
        }
        if settings.encrypt && sealed.is_empty() {
            // Disguised once and kept: rclone does it differently every time, and
            // a configuration that looks new is written afresh, which would lose
            // the sessions and renewed tokens rclone saved in it.
            if phrase.is_empty() {
                return Err("The backup encryption phrase is missing.".into());
            }
            sealed = obscure(&self.program, &phrase).await?;
            keep_secret(&db.lock(), "backup.sealed", &sealed)
                .map_err(|_| "Could not save the encryption settings.")?;
        }
        let (conf, to) = configuration(&settings, &section, &sealed);
        let path = self.dir.join("rclone.conf");
        // rclone rewrites it when a provider renews a token: keep that.
        let from = self.dir.join("rclone.from");
        let kept = match fs::read_to_string(&from) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return Err("Could not read the backup configuration.".into()),
        };
        if kept != conf || !path.exists() {
            // An interruption between writes must never leave the old marker
            // alongside credentials for a different destination.
            remove(&from).map_err(|e| e.to_string())?;
            private(&path, &conf).map_err(|e| e.to_string())?;
            private(&from, &conf).map_err(|e| e.to_string())?;
        }
        Ok((path, to))
    }

    async fn rclone(&self, conf: &Path, args: &[&str]) -> std::result::Result<String, String> {
        let child = Command::new(self.program.as_ref())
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
        // Provider diagnostics can contain URLs, credentials or file names.
        Err(if said.contains("previous auth keys") {
            "MEGA no longer accepts the saved sign-in. Enter email, password and, with two-factor, a new code."
        } else if said.to_ascii_lowercase().contains("quota") {
            "The provider reported a storage or transfer limit. Check the account quota."
        } else {
            "rclone could not finish. Check the destination, sign-in and available space."
        }.into())
    }

    async fn sign_in(&self, settings: &Settings, section: &str, sealed: &str) -> Result<String> {
        let id = crate::auth::random_hex().map_err(Error::Internal)?;
        let dir = self.dir.join(format!(".backup-{id}"));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let trial = Trial(dir);
        let path = trial.0.join("rclone.conf");
        let (conf, to) = configuration(settings, section, sealed);
        private(&path, &conf)?;
        // Check the effective destination, including the crypt layer, before
        // accepting a new sign-in or replacing a working destination.
        tokio::time::timeout(Duration::from_secs(90), async {
            self.rclone(&path, &["mkdir", &format!("offsite:{}", settings.folder)])
                .await
                .map_err(Error::Bad)?;
            // Check the session as the next send will use it, without a
            // one-time code that might still work during this request.
            let session = signed_in(&path)?;
            private(&path, &configuration(settings, &session, sealed).0)?;
            self.rclone(&path, &["lsf", &to, "--max-depth", "1", "--dirs-only"])
                .await
                .map_err(Error::Bad)?;
            let probe = trial.0.join("probe");
            private(&probe, &id)?;
            let there = remote_path(&to, &format!(".trove-check-{id}"));
            let sent = self
                .rclone(&path, &["copyto", &probe.to_string_lossy(), &there])
                .await;
            let read = match sent {
                Ok(_) => self.rclone(&path, &["cat", &there, "--count", "65"]).await,
                Err(error) => Err(error),
            };
            // Some writable destinations do not grant deletion.
            let _ = self.rclone(&path, &["deletefile", &there]).await;
            if read.map_err(Error::Bad)? != id {
                return Err(Error::Bad(
                    "Could not read back the destination check.".into(),
                ));
            }
            signed_in(&path)
        })
        .await
        .map_err(|_| Error::Bad("Checking the backup destination timed out.".into()))?
    }

    /// How much the copies take there, and how full the account is. Not every
    /// provider tells; MEGA does.
    async fn space(&self, conf: &Path, to: &str) -> Value {
        let ask = async |command: &str| -> Value {
            let said = self.rclone(conf, &[command, to, "--json"]).await;
            said.ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        };
        space(&ask("size").await, &ask("about").await)
    }

    async fn databases(
        &self,
        conf: &Path,
        there: &str,
        copies: &[Daily],
    ) -> std::result::Result<String, String> {
        let latest = copies.last().filter(|d| d.recent()).ok_or(NO_DAILY)?;
        let dir = self.dir.join("backups");
        let here = dir.to_string_lossy();
        self.rclone(
            conf,
            &[
                "copy",
                &here,
                there,
                "--max-depth",
                "1",
                "--include",
                &latest.name,
            ],
        )
        .await?;
        // Backfill older dates without replacing any remote copy. A problem
        // with that history must not block sending the current copy.
        if let Some((_, older)) = copies.split_last()
            && !older.is_empty()
        {
            let mut args = vec![
                "copy",
                &here,
                there,
                "--max-depth",
                "1",
                "--ignore-existing",
            ];
            for copy in older {
                args.extend(["--include", &copy.name]);
            }
            if let Err(why) = self.rclone(conf, &args).await {
                crate::log::error(
                    "backup",
                    &format!("Could not backfill older daily snapshots. {why}"),
                );
            }
        }
        // Check the content through the same remote, including when the
        // provider or crypt layer has no common checksum with the local file.
        self.rclone(
            conf,
            &[
                "check",
                &here,
                there,
                "--download",
                "--max-depth",
                "1",
                "--include",
                &latest.name,
            ],
        )
        .await
        .map_err(|_| "Could not verify the remote database copy. Check the destination.")?;
        if dailies(&dir).map_err(|_| NO_DAILY)?.last() != Some(latest) || !latest.recent() {
            return Err("The daily snapshot changed during transfer. Try Send now again.".into());
        }
        // Keep at least two months. Exclude the verified copy explicitly:
        // the provider's modification times need not match ours.
        self.rclone(
            conf,
            &[
                "delete",
                there,
                "--min-age",
                "60d",
                "--max-depth",
                "1",
                "--filter",
                &format!("- /{}", latest.name),
                "--filter",
                "+ /daily-????-??-??.db",
                "--filter",
                "- **",
            ],
        )
        .await?;
        Ok(latest.name.clone())
    }

    async fn vault(
        &self,
        conf: &Path,
        there: &str,
        db: &Db,
        status: &mut Value,
    ) -> std::result::Result<Option<VaultCopy>, String> {
        // Never copy while setup or the backup job is publishing, or use
        // an unverified pre-upgrade folder as the source for a new send.
        let copies = &self.copies;
        let _lock = match File::open(copies.with_file_name(".vaultwarden-lock")) {
            Ok(lock) => match lock.try_lock_shared() {
                Ok(()) => lock,
                Err(fs::TryLockError::WouldBlock) => return Err(VAULT_BUSY.into()),
                Err(fs::TryLockError::Error(_)) => {
                    return Err("Could not lock the vault backup.".into());
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self
                    .dir
                    .join("vaultwarden.json")
                    .try_exists()
                    .unwrap_or(true)
                    || copies.try_exists().unwrap_or(true)
                    || (copies.as_ref() == Path::new(vault::COPIES)
                        && Path::new("/etc/init.d/vaultwarden").exists())
                {
                    return Err(VAULT_UNREADY.into());
                }
                return Ok(None);
            }
            Err(_) => return Err("Could not open the vault backup lock.".into()),
        };
        let (day, made) = vault::newest_copy(copies).ok_or(VAULT_UNREADY)?;
        if !current_vault(copies, made) {
            return Err(VAULT_BUSY.into());
        }
        let source = copies.join(day);
        let path = source.join("db.sqlite3");
        let before = path.symlink_metadata().map_err(|_| VAULT_BUSY)?;
        if !before.is_file() || before.len() == 0 || before.mtime() != made {
            return Err(VAULT_BUSY.into());
        }
        let checked = source.clone();
        let digest = tokio::task::spawn_blocking(move || {
            check_snapshot(&checked.join("db.sqlite3")).map_err(|_| VAULT_UNREADY)?;
            vault_digest(&checked).map_err(|_| VAULT_UNREADY)
        })
        .await
        .map_err(|_| VAULT_UNREADY)??;
        // A completion marker can survive an accidental remote deletion.
        // Before reusing a generation, check the files as well.
        let here = source.to_string_lossy();
        let mut generation = None;
        let previous = &status["success"];
        if previous["vault_digest"] == digest
            && let Some(id) = previous["vault_generation"].as_str()
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            let marker = format!("{there}/{id}/complete");
            if self
                .rclone(conf, &["cat", &marker, "--count", "65"])
                .await
                .as_deref()
                == Ok(&digest)
                && self
                    .rclone(
                        conf,
                        &[
                            "check",
                            &here,
                            &format!("{there}/{id}/snapshot"),
                            "--download",
                        ],
                    )
                    .await
                    .is_ok()
            {
                generation = Some(id.to_owned());
            } else {
                status["vault_unverified"] = id.into();
                status["vault"] = Value::Null;
                // Record the failed recheck before attempting a replacement
                // so even an interrupted send retains the warning.
                if keep_secret(&db.lock(), "backup.status", &status.to_string()).is_err() {
                    crate::log::error("backup", "Could not record the failed vault recheck.");
                }
            }
        }
        let fresh = generation.is_none();
        let generation = match generation {
            Some(id) => id,
            None => {
                let id = crate::auth::random_hex()?;
                format!("{}-{}", Utc::now().format("%Y%m%dT%H%M%S%3fZ"), &id[..32])
            }
        };
        let target = format!("{there}/{generation}/snapshot");
        if fresh {
            self.rclone(conf, &["copy", &here, &target, "--immutable"])
                .await?;
            self.rclone(conf, &["check", &here, &target, "--download"])
                .await
                .map_err(|_| "Could not verify all files in the remote vault copy.")?;
        }
        let after = path.symlink_metadata().map_err(|_| VAULT_BUSY)?;
        if before.ino() != after.ino()
            || before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
            || !current_vault(copies, made)
        {
            return Err(VAULT_BUSY.into());
        }
        if fresh {
            let dir = self.dir.join(format!(".backup-{generation}"));
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|_| VAULT_UNREADY)?;
            let trial = Trial(dir);
            let marker = trial.0.join("complete");
            private(&marker, &digest).map_err(|_| VAULT_UNREADY)?;
            let remote = format!("{there}/{generation}/complete");
            self.rclone(
                conf,
                &["copyto", &marker.to_string_lossy(), &remote, "--immutable"],
            )
            .await?;
            if self
                .rclone(conf, &["cat", &remote, "--count", "65"])
                .await?
                .as_str()
                != digest
            {
                return Err("Could not verify the vault completion marker.".into());
            }
        }
        Ok(Some(VaultCopy {
            made,
            generation,
            digest,
        }))
    }

    async fn copy(
        &self,
        conf: &Path,
        to: &str,
        files: bool,
        copies: &[Daily],
        db: &Db,
        status: &mut Value,
    ) -> std::result::Result<Value, String> {
        let join = |name: &str| remote_path(to, name);
        let database = self.databases(conf, &join("database"), copies).await?;
        let today = Local::now().date_naive();
        if files {
            let here = self.dir.join("files");
            let old = join(&format!("files-old/{today}"));
            self.rclone(
                conf,
                &[
                    "sync",
                    &here.to_string_lossy(),
                    &join("files"),
                    "--backup-dir",
                    &old,
                ],
            )
            .await?;
        }
        let vault = self
            .vault(conf, &join("vaultwarden-generations"), db, status)
            .await?;
        let mut success =
            json!({"database": database, "files": files, "at": Utc::now().to_rfc3339()});
        if let Some(vault) = vault {
            success["vault"] = vault.made.into();
            success["vault_generation"] = vault.generation.into();
            success["vault_digest"] = vault.digest.into();
        }
        Ok(success)
    }

    /// Take the lock before accepting a manual request. Settings and Stop
    /// use this same lock, so completion belongs to this destination.
    fn start(&self, db: &Db, scheduled: bool) -> Result<()> {
        let one = self.running.clone().try_lock_owned().map_err(|_| busy())?;
        let mut status = {
            let conn = db.lock();
            let mut status = last_status(&conn);
            if scheduled && (!Self::settings(&conn).daily || !due(&status, Local::now())) {
                return Ok(());
            }
            if !scheduled && !self.installed() {
                return Err(Error::Bad("rclone is not installed on the server".into()));
            }
            if !scheduled && secret(&conn, "backup.section").is_empty() {
                return Err(Error::Bad("Set up a backup destination first.".into()));
            }
            if status["state"] == "done" && status["success"].is_null() {
                status["previous"] = status["at"].clone();
            }
            let tonight = night(Local::now().naive_local());
            status["retried"] = (scheduled && attempt_day(&status) == Some(&tonight)).into();
            status["state"] = "running".into();
            status["why"] = "".into();
            status["at"] = Utc::now().to_rfc3339().into();
            status["attempt_day"] = tonight.into();
            keep_secret(&conn, "backup.status", &status.to_string())?;
            status
        };
        let sender = self.clone();
        let db = db.clone();
        tokio::spawn(async move {
            let _one = one;
            sender.send(&db, &mut status).await;
            let saved = keep_secret(&db.lock(), "backup.status", &status.to_string());
            if saved.is_err() {
                crate::log::error("backup", "Could not record the result of the backup.");
            }
        });
        Ok(())
    }

    async fn send(&self, db: &Db, status: &mut Value) {
        let sent = async {
            let dir = self.dir.join("backups");
            let copies = dailies(&dir).map_err(|_| NO_DAILY)?;
            let latest = copies.last().filter(|copy| copy.recent()).ok_or(NO_DAILY)?;
            let path = dir.join(&latest.name);
            tokio::task::spawn_blocking(move || check_snapshot(&path))
                .await
                .ok()
                .and_then(std::result::Result::ok)
                .ok_or("The daily snapshot failed its integrity check. Check Settings → Server.")?;
            if dailies(&dir).map_err(|_| NO_DAILY)?.last() != Some(latest) {
                return Err(
                    "The daily snapshot changed while checking it. Try Send now again.".into(),
                );
            }
            let files = Self::settings(&db.lock()).files;
            let (conf, to) = self.prepare(db).await?;
            let result = self.copy(&conf, &to, files, &copies, db, status).await;
            // A full account is a reason to fail. Replace old figures even
            // when the provider can no longer report them.
            let space = self.space(&conf, &to).await;
            for key in ["size", "used", "total", "nearly_full"] {
                status[key] = space[key].clone();
            }
            result
        }
        .await;
        status["at"] = Utc::now().to_rfc3339().into();
        match sent {
            Ok(success) => {
                if success["vault"].is_i64() {
                    status["vault"] = success["vault"].clone();
                    status["vault_unverified"] = Value::Null;
                }
                status["success"] = success;
                status["state"] = "done".into();
                status["day"] = status["attempt_day"].clone();
            }
            Err(why) => {
                crate::log::error("backup", &why);
                status["state"] = "failed".into();
                status["why"] = why.into();
            }
        }
    }

    pub async fn run(self, db: Db) {
        loop {
            tokio::time::sleep(Duration::from_secs(900)).await;
            if let Err(Error::Internal(why)) = self.start(&db, true) {
                crate::log::error("backup", &why);
            }
        }
    }
}

const NO_DAILY: &str =
    "No complete daily snapshot from the last two days. Check Settings → Server before sending.";
const VAULT_UNREADY: &str = "The vault could not be sent. Check the backup in Password manager.";
const VAULT_BUSY: &str = "The vault backup is changing. Its transfer has been deferred.";

fn busy() -> Error {
    Error::Bad("A backup or sign-in is in progress. Try again when it finishes.".into())
}

fn last_status(conn: &Connection) -> Value {
    serde_json::from_str(&secret(conn, "backup.status"))
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

// Older versions also stamped 'day' on unfinished and failed attempts.
fn attempt_day(status: &Value) -> Option<&str> {
    status["attempt_day"]
        .as_str()
        .or_else(|| status["day"].as_str())
}

fn due(status: &Value, now: DateTime<Local>) -> bool {
    // At most one extra scheduled try per night, after an hour. Other failures
    // wait until the next night instead of repeatedly trying a rejected login.
    let another_night = attempt_day(status) != Some(&night(now.naive_local()));
    if status["state"] == "running" || status["why"] == VAULT_BUSY || status["why"] == NO_DAILY {
        return (another_night || status["retried"] != true)
            && status["at"]
                .as_str()
                .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                .is_none_or(|at| now.signed_duration_since(at) >= chrono::Duration::hours(1));
    }
    another_night
}

/// The day a copy counts for. It turns at three, not at midnight: the vault is
/// copied at two (Alpine's daily cron), and that copy should go the same night.
fn night(now: chrono::NaiveDateTime) -> String {
    (now - chrono::Duration::hours(3)).date().to_string()
}

/// When the vault's newest copy off the device was made, where copies are to go
/// every night and one has.
pub fn vault_sent(conn: &Connection) -> Option<i64> {
    last_status(conn)["vault"]
        .as_i64()
        .filter(|at| Offsite::settings(conn).daily && current_vault(Path::new(vault::COPIES), *at))
}

fn current_vault(copies: &Path, at: i64) -> bool {
    if copies
        .with_file_name(".vaultwarden-pending")
        .try_exists()
        .unwrap_or(true)
    {
        return false;
    }
    match copies.with_file_name(".vaultwarden-since").metadata() {
        Ok(since) => at > since.mtime(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

fn remote_path(root: &str, name: &str) -> String {
    let separator = if root.ends_with([':', '/']) { "" } else { "/" };
    format!("{root}{separator}{name}")
}

/// Fingerprint file names and contents, independent of the export date and mtimes.
fn vault_digest(root: &Path) -> std::io::Result<String> {
    fn hash_tree(root: &Path, dir: &Path, digest: &mut Sha256) -> std::io::Result<()> {
        let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                hash_tree(root, &path, digest)?;
            } else if kind.is_file() {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .as_os_str()
                    .as_encoded_bytes();
                digest.update((name.len() as u64).to_le_bytes());
                digest.update(name);
                let mut file = Sha256::new();
                std::io::copy(&mut File::open(&path)?, &mut file)?;
                digest.update(file.finalize());
            } else {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
        }
        Ok(())
    }
    let mut digest = Sha256::new();
    hash_tree(root, root, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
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

fn remove(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Written so that only this server's user can read it.
fn private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    remove(path)?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(text.as_bytes())
}

async fn show(offsite: Offsite, State(db): State<Db>) -> Json<Value> {
    let dir = offsite.dir.join("backups");
    let daily = dailies(&dir);
    let latest = daily.as_ref().ok().and_then(|copies| copies.last());
    let conn = db.lock();
    let mut status = last_status(&conn);
    let busy = offsite.running.try_lock().is_err();
    if !busy && status["state"] == "running" {
        status["state"] = "interrupted".into();
    }
    if status["state"] == "failed" && status["attempt_day"].is_null() {
        // Older versions kept raw provider errors, which can include secrets.
        status["why"] = "Check your backup destination and sign-in.".into();
    }
    if status["vault"]
        .as_i64()
        .is_some_and(|at| !current_vault(&offsite.copies, at))
    {
        status["vault"] = Value::Null;
    }
    if status["success"]["vault"]
        .as_i64()
        .is_some_and(|at| !current_vault(&offsite.copies, at))
    {
        status["success"]["vault"] = Value::Null;
    }
    if let Some(success) = status["success"].as_object_mut() {
        success.remove("vault_digest");
    }
    let recent = latest.is_some_and(Daily::recent);
    let verified = latest.is_some_and(|copy| copy.verified(&dir));
    Json(json!({
        "installed": offsite.installed(),
        "configured": !secret(&conn, "backup.section").is_empty(),
        "settings": Offsite::settings(&conn),
        "status": status,
        "running": busy,
        "snapshot": latest.map(|d| DateTime::<Utc>::from(d.made).to_rfc3339()),
        "recent": recent && verified,
        "snapshot_unverified": recent && !verified,
        "snapshot_error": daily.is_err(),
    }))
}

/// Blank fields retain the same provider's settings. Never carry a stored
/// password to a newly typed server or account.
fn retain(setup: &mut Setup, had: &Settings, section: &str) -> Result<bool> {
    if setup.kind != had.kind || section.is_empty() {
        return Ok(false);
    }
    if setup.kind == "rclone" {
        return Ok(setup.conf.is_empty());
    }
    let previous = |key| {
        section
            .lines()
            .filter_map(|line| line.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim())
            .unwrap_or_default()
    };
    let address = match setup.kind.as_str() {
        "webdav" => previous("url"),
        "sftp" => previous("host"),
        "s3" => previous("endpoint"),
        _ => "",
    };
    let user = previous(if setup.kind == "s3" {
        "access_key_id"
    } else {
        "user"
    });
    if setup.address.is_empty() {
        setup.address = address.into();
    }
    let moved = one_line(&setup.address).map_err(Error::Bad)? != address;
    if moved && setup.user.is_empty() && !user.is_empty() {
        return Err(Error::Bad(
            "Enter the account and credentials again for a different address.".into(),
        ));
    }
    if setup.user.is_empty() {
        setup.user = user.into();
    }
    let changed = moved || one_line(&setup.user).map_err(Error::Bad)? != user;
    if changed && setup.password.trim().is_empty() {
        return Err(Error::Bad(
            "Enter the password or secret key again for a different address or account.".into(),
        ));
    }
    Ok(!changed && setup.password.is_empty() && setup.code.is_empty())
}

async fn setup(
    offsite: Offsite,
    State(db): State<Db>,
    Json(mut setup): Json<Setup>,
) -> Result<StatusCode> {
    let _one = offsite.running.try_lock().map_err(|_| busy())?;
    let folder = setup.folder.trim().trim_matches('/').to_string();
    let plain = |c: char| c.is_alphanumeric() || "-_./ ".contains(c);
    if folder.is_empty() || folder.len() > 100 || !folder.chars().all(plain) {
        return Err(Error::Bad("give a folder name".into()));
    }
    let (had, mut saved, mut phrase, mut sealed) = {
        let conn = db.lock();
        (
            Offsite::settings(&conn),
            secret(&conn, "backup.section"),
            secret(&conn, "backup.phrase"),
            secret(&conn, "backup.sealed"),
        )
    };
    let keep = retain(&mut setup, &had, &saved)?;
    let new_phrase = !setup.phrase.is_empty() && setup.phrase != phrase;
    if setup.encrypt && setup.phrase.is_empty() && phrase.is_empty() {
        return Err(Error::Bad("choose an encryption phrase".into()));
    }
    let settings = Settings {
        kind: setup.kind.clone(),
        folder,
        encrypt: setup.encrypt,
        files: setup.files,
        daily: setup.daily,
    };
    let changed =
        !keep || had.folder != settings.folder || had.encrypt != settings.encrypt || new_phrase;
    if changed {
        if !offsite.installed() {
            return Err(Error::Bad("rclone is not installed on the server".into()));
        }
        if !keep {
            saved = section(&offsite.program, &setup)
                .await
                .map_err(Error::Bad)?;
        } else {
            // Moving the folder or changing encryption should keep renewed tokens.
            let (from, _) = configuration(&had, &saved, &sealed);
            let path = offsite.dir.join("rclone.conf");
            if path.exists()
                && fs::read_to_string(offsite.dir.join("rclone.from")).is_ok_and(|s| s == from)
            {
                saved = signed_in(&path)?;
            }
        }
        if new_phrase {
            phrase = setup.phrase;
            sealed.clear();
        }
        if settings.encrypt && sealed.is_empty() {
            sealed = obscure(&offsite.program, &phrase)
                .await
                .map_err(Error::Bad)?;
        }
        saved = offsite.sign_in(&settings, &saved, &sealed).await?;
    }
    let text = serde_json::to_string(&settings).map_err(|e| Error::Internal(e.to_string()))?;
    // Save the validated session, its destination and the reset of its
    // history in one transaction. prepare builds the local cache on demand.
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    if changed {
        keep_secret(&tx, "backup.section", &saved)?;
        keep_secret(&tx, "backup.phrase", &phrase)?;
        keep_secret(&tx, "backup.sealed", &sealed)?;
        keep_secret(&tx, "backup.status", "")?;
    }
    keep_secret(&tx, "backup.settings", &text)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forget(offsite: Offsite, State(db): State<Db>) -> Result<StatusCode> {
    let _one = offsite.running.try_lock().map_err(|_| busy())?;
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    for key in [
        "backup.section",
        "backup.phrase",
        "backup.sealed",
        "backup.settings",
        "backup.status",
    ] {
        keep_secret(&tx, key, "")?;
    }
    tx.commit()?;
    for name in ["rclone.from", "rclone.conf"] {
        remove(&offsite.dir.join(name))?;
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
                now.start(&db, false)?;
                Ok::<_, Error>(StatusCode::ACCEPTED)
            }),
        )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::time::SystemTime;

    use super::*;

    /// A private executable per test. No environment changes and no real remotes.
    fn example() -> (tempfile::TempDir, Db, Offsite) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (db, _) = crate::database(root).unwrap();
        let mut offsite = Offsite::new(root);
        offsite.copies = root.join("vaultwarden").into();
        let program = root.join("mock");
        fs::write(
            &program,
            r#"#!/bin/sh
set -eu
cd "${0%/*}"
if [ "$1" = obscure ]; then
    cat >/dev/null
    echo disguised
    exit 0
fi
conf=$2
while [ "${1#--}" != "$1" ]; do shift 2; done
echo "$@" >>calls
case $1 in
    mkdir)
        if [ -f reject ]; then echo "private diagnostic" >&2; exit 1; fi
        if grep -q '^2fa =' "$conf"; then
            sed -i '/^2fa =/a session = renewed' "$conf"
            if [ -f hold ]; then touch waiting; exec sleep 15; fi
        fi ;;
    lsf)
        if grep -q '^2fa =' "$conf" || [ -f expired ]; then exit 1; fi ;;
    copyto)
        if [ -f list-only ]; then exit 1; fi
        out=remote/${3#*:}
        mkdir -p "${out%/*}"
        cp "$2" "$out" ;;
    cat) cat "remote/${2#*:}" ;;
    deletefile) rm -f "remote/${2#*:}" ;;
    copy)
        if [ -f quota ]; then echo "quota" >&2; exit 1; fi
        src=$2
        out=remote/${3#*:}
        case $out in
            */snapshot) if [ -f vault-quota ]; then echo "quota" >&2; exit 1; fi ;;
        esac
        mkdir -p "$out"
        case $out in
            */database)
                shift 5
                ignore=false
                if [ "$1" = --ignore-existing ]; then ignore=true; shift; fi
                while [ "$#" -gt 0 ]; do
                    if ! $ignore || [ ! -e "$out/$2" ]; then
                        cp "$src/$2" "$out/$2"
                        if [ -f mismatch ]; then printf X | dd of="$out/$2" conv=notrunc status=none; fi
                    fi
                    shift 2
                done ;;
            *)
                if [ -f partial ]; then cp "$src/db.sqlite3" "$out/"; exit 1; fi
                cp -R "$src/." "$out/" ;;
        esac ;;
    check)
        out=remote/${3#*:}
        case $out in
            */snapshot)
                if [ -f hold ]; then
                touch waiting
                while [ -f hold ]; do sleep 0.02; done
                fi
                diff -qr "$2" "$out" ;;
            */database) cmp "$2/$8" "$out/$8" ;;
        esac
        ;;
    about) if [ -f quota ] || [ -f vault-quota ]; then echo '{"used":99,"total":100}'; else exit 1; fi ;;
    size) echo '{"bytes":4}' ;;
    sync|delete) ;;
    *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        offsite.program = program.into();
        (dir, db, offsite)
    }

    fn destination() -> Setup {
        Setup {
            kind: "sftp".into(),
            folder: "copies".into(),
            user: "sample".into(),
            address: "storage.invalid".into(),
            password: "example".into(),
            daily: true,
            ..Setup::default()
        }
    }

    fn sample_snapshot(path: &Path) {
        Connection::open(path)
            .unwrap()
            .execute_batch("CREATE TABLE sample (label TEXT); INSERT INTO sample VALUES ('fern');")
            .unwrap();
    }

    async fn waiting(dir: &Path) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !dir.join("waiting").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    async fn finish(offsite: &Offsite, db: &Db) -> Value {
        let _one = tokio::time::timeout(Duration::from_secs(5), offsite.running.lock())
            .await
            .unwrap();
        last_status(&db.lock())
    }

    #[tokio::test]
    async fn only_a_checked_destination_replaces_the_working_one() {
        let (dir, db, sender) = example();
        let save = |candidate| setup(sender.clone(), State(db.clone()), Json(candidate));
        save(destination()).await.unwrap();
        let (conf, _) = sender.prepare(&db).await.unwrap();
        let before = fs::read(&conf).unwrap();
        let receipt = json!({"state":"done","vault":123,"day":"2027-01-03","size":20});
        keep_secret(&db.lock(), "backup.status", &receipt.to_string()).unwrap();
        let another = || Setup {
            address: "different.invalid".into(),
            password: String::new(),
            ..destination()
        };
        assert!(save(another()).await.is_err());
        assert!(
            save(Setup {
                user: "other".into(),
                password: String::new(),
                ..destination()
            })
            .await
            .is_err()
        );
        save(Setup {
            password: String::new(),
            files: true,
            ..destination()
        })
        .await
        .unwrap();
        assert_eq!(last_status(&db.lock()), receipt);
        let change = || Setup {
            password: "replacement".into(),
            ..another()
        };
        let path = dir.path();
        fs::write(path.join("list-only"), "").unwrap();
        assert!(
            save(Setup {
                folder: "different-folder".into(),
                encrypt: true,
                phrase: "sample phrase".into(),
                ..change()
            })
            .await
            .is_err()
        );
        assert_eq!(Offsite::settings(&db.lock()).folder, "copies");
        assert_eq!(last_status(&db.lock()), receipt);
        assert_eq!(fs::read(&conf).unwrap(), before);
        fs::remove_file(path.join("list-only")).unwrap();
        fs::write(path.join("reject"), "").unwrap();
        assert!(save(change()).await.is_err());
        let mega = || Setup {
            kind: "mega".into(),
            user: "sample@storage.invalid".into(),
            address: String::new(),
            code: "111111".into(),
            ..destination()
        };
        let error = save(mega()).await.unwrap_err();
        assert!(matches!(error, Error::Bad(why) if !why.contains("private diagnostic")));
        fs::remove_file(path.join("reject")).unwrap();
        fs::write(path.join("expired"), "").unwrap();
        assert!(save(mega()).await.is_err());
        fs::remove_file(path.join("expired")).unwrap();
        fs::write(path.join("hold"), "").unwrap();
        let pending = tokio::spawn(save(mega()));
        waiting(path).await;
        assert!(sender.start(&db, false).is_err());
        assert!(forget(sender.clone(), State(db.clone())).await.is_err());
        assert_eq!(Offsite::settings(&db.lock()).kind, "sftp");
        pending.abort();
        assert!(pending.await.unwrap_err().is_cancelled());
        assert_eq!(fs::read(&conf).unwrap(), before);
        assert_eq!(last_status(&db.lock()), receipt);
        assert!(
            !fs::read_dir(path)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(".backup-"))
        );
        fs::remove_file(path.join("hold")).unwrap();
        save(change()).await.unwrap();
        assert_eq!(last_status(&db.lock()), json!({}));
        assert!(secret(&db.lock(), "backup.section").contains("host = different.invalid"));
        save(mega()).await.unwrap();
        let (conf, _) = sender.prepare(&db).await.unwrap();
        let text = fs::read_to_string(&conf).unwrap();
        assert!(text.contains("session = renewed"));
        assert!(!text.contains("2fa"));
        // A later token refresh lives in the working file only.
        fs::write(&conf, text.replace("renewed", "refreshed")).unwrap();
        keep_secret(&db.lock(), "backup.status", &receipt.to_string()).unwrap();
        save(Setup {
            kind: "mega".into(),
            folder: "copies".into(),
            encrypt: true,
            phrase: "sample phrase".into(),
            ..Setup::default()
        })
        .await
        .unwrap();
        assert_eq!(last_status(&db.lock()), json!({}));
        assert!(secret(&db.lock(), "backup.section").contains("session = refreshed"));
    }

    #[test]
    fn a_password_alone_can_change_only_the_existing_sign_in() {
        for (kind, address, account) in [
            ("webdav", "url", "user"),
            ("sftp", "host", "user"),
            ("s3", "endpoint", "access_key_id"),
        ] {
            let had = Settings {
                kind: kind.into(),
                ..Settings::default()
            };
            let section = format!("{address} = old.invalid\n{account} = sample\n");
            let mut change = Setup {
                kind: kind.into(),
                ..Setup::default()
            };
            assert!(retain(&mut change, &had, &section).unwrap());
            assert_eq!(change.address, "old.invalid");
            assert_eq!(change.user, "sample");
            change.address = "other.invalid".into();
            assert!(retain(&mut change, &had, &section).is_err());
            change.address.clear();
            change.password = "replacement".into();
            assert!(!retain(&mut change, &had, &section).unwrap());
            assert_eq!(change.address, "old.invalid");
        }
    }

    #[tokio::test]
    async fn only_verified_daily_snapshots_allow_pruning() {
        let (dir, db, sender) = example();
        let settings = Setup {
            files: true,
            ..destination()
        };
        setup(sender.clone(), State(db.clone()), Json(settings))
            .await
            .unwrap();
        let root = dir.path();
        let calls = root.join("calls");
        fs::write(&calls, "").unwrap();
        let backups = root.join("backups");
        let today = Local::now().date_naive();
        let name = format!("daily-{today}.db");
        let copy = backups.join(&name);
        let send = || async {
            sender.start(&db, false).unwrap();
            finish(&sender, &db).await
        };
        assert_eq!(send().await["state"], "failed");
        fs::write(backups.join("before-restore.db"), "good").unwrap();
        let old = today - chrono::Duration::days(61);
        fs::write(backups.join(format!("daily-{old}.db")), "copy").unwrap();
        fs::write(copy.with_extension("tmp"), "work").unwrap();
        fs::write(&copy, "").unwrap();
        assert_eq!(send().await["state"], "failed");
        sample_snapshot(&copy);
        let file = File::options().write(true).open(&copy).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(61 * 86400))
            .unwrap();
        assert_eq!(send().await["state"], "failed");
        assert_eq!(fs::read_to_string(&calls).unwrap(), "");
        let good = fs::read(&copy).unwrap();
        let remote = root.join("remote/copies/database");
        fs::create_dir_all(&remote).unwrap();
        let yesterday = today - chrono::Duration::days(1);
        let older_name = format!("daily-{yesterday}.db");
        fs::write(backups.join(&older_name), &good[..512]).unwrap();
        let remote_copy = remote.join(&older_name);
        fs::write(&remote_copy, &good).unwrap();
        file.set_len(512).unwrap();
        file.set_modified(SystemTime::now()).unwrap();
        let shown = show(sender.clone(), State(db.clone())).await.0;
        assert_eq!(shown["snapshot_unverified"], true);
        assert_eq!(shown["recent"], false);
        let failed = send().await;
        assert_eq!(failed["state"], "failed");
        assert!(failed["success"].is_null());
        assert_eq!(fs::read(&remote_copy).unwrap(), good);
        assert_eq!(fs::read_to_string(&calls).unwrap(), "");
        fs::write(&copy, &good).unwrap();
        fs::write(root.join("mismatch"), "").unwrap();
        let failed = send().await;
        assert_eq!(failed["state"], "failed");
        assert!(failed["success"].is_null());
        assert_eq!(
            fs::metadata(remote.join(&name)).unwrap().len(),
            good.len() as u64
        );
        assert!(!fs::read_to_string(&calls).unwrap().contains("delete"));
        fs::remove_file(root.join("mismatch")).unwrap();
        // Restart in the middle of a legacy transfer that stamped tonight
        // before any remote confirmation.
        let interrupted = json!({
            "state": "running", "day": night(Local::now().naive_local()),
            "at": (Utc::now() - chrono::Duration::minutes(61)).to_rfc3339()
        });
        keep_secret(&db.lock(), "backup.status", &interrupted.to_string()).unwrap();
        let shown = show(sender.clone(), State(db.clone())).await.0;
        assert_eq!(shown["status"]["state"], "interrupted");
        sender.start(&db, true).unwrap();
        let sent = finish(&sender, &db).await;
        assert_eq!(sent["state"], "done");
        assert_eq!(sent["success"]["database"], name);
        assert_eq!(fs::read(remote.join(&name)).unwrap(), good);
        assert_eq!(fs::read(&remote_copy).unwrap(), good);
        assert_eq!(sent["success"]["files"], true);
        assert!(sent["total"].is_null());
        let log = fs::read_to_string(&calls).unwrap();
        assert!(log.rfind("check").unwrap() < log.find("delete").unwrap());
        assert!(log.contains(&format!("--include {name}")));
        assert!(!log.contains("before-restore"));
        assert!(log.contains("--min-age 60d"));
        assert!(log.contains("--backup-dir offsite:copies/files-old/"));
        fs::write(root.join("quota"), "").unwrap();
        let failed = send().await;
        assert_eq!(failed["state"], "failed");
        assert_eq!(failed["success"], sent["success"]);
        assert_eq!(failed["nearly_full"], true);
        assert_eq!(
            fs::read_to_string(calls).unwrap().matches("delete").count(),
            1
        );
    }

    #[tokio::test]
    async fn a_vault_is_locked_through_verification_and_credited_to_its_generation() {
        let (dir, db, sender) = example();
        setup(sender.clone(), State(db.clone()), Json(destination()))
            .await
            .unwrap();
        let root = dir.path();
        let today = Local::now().date_naive();
        sample_snapshot(&root.join(format!("backups/daily-{today}.db")));
        let vault = sender.copies.join(today.to_string());
        fs::create_dir_all(&vault).unwrap();
        let database = vault.join("db.sqlite3");
        sample_snapshot(&database);
        let made = database.metadata().unwrap().mtime();
        // Neither the legacy export nor a half-finished setup can be sent.
        sender.start(&db, false).unwrap();
        assert_eq!(finish(&sender, &db).await["why"], VAULT_UNREADY);
        let writer = File::create(root.join(".vaultwarden-lock")).unwrap();
        sender.start(&db, false).unwrap();
        assert_eq!(finish(&sender, &db).await["why"], VAULT_UNREADY);
        fs::write(root.join(".vaultwarden-ready"), "").unwrap();
        sender.start(&db, false).unwrap();
        assert_eq!(finish(&sender, &db).await["vault"], made);
        writer.try_lock().unwrap();
        fs::write(root.join("calls"), "").unwrap();
        sender.start(&db, false).unwrap();
        assert_eq!(finish(&sender, &db).await["why"], VAULT_BUSY);
        assert!(
            !fs::read_to_string(root.join("calls"))
                .unwrap()
                .contains("sync")
        );
        writer.unlock().unwrap();
        fs::write(vault.join("attachment"), "new").unwrap();
        fs::write(root.join("hold"), "").unwrap();
        sender.start(&db, false).unwrap();
        waiting(root).await;
        assert!(matches!(
            writer.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        assert!(sender.start(&db, false).is_err());
        assert!(
            setup(sender.clone(), State(db.clone()), Json(destination()))
                .await
                .is_err()
        );
        fs::remove_file(root.join("hold")).unwrap();
        assert_eq!(finish(&sender, &db).await["state"], "done");
        writer.try_lock().unwrap();
        let pending = root.join(".vaultwarden-pending");
        File::create(&pending)
            .unwrap()
            .set_modified(database.metadata().unwrap().modified().unwrap())
            .unwrap();
        assert!(!current_vault(&sender.copies, made + 1));
        fs::rename(pending, root.join(".vaultwarden-since")).unwrap();
        assert!(!current_vault(&sender.copies, made));
        assert!(current_vault(&sender.copies, made + 1));
        writer.unlock().unwrap();
        sender.start(&db, false).unwrap();
        assert_eq!(finish(&sender, &db).await["why"], VAULT_BUSY);
        assert!(show(sender, State(db)).await.0["status"]["vault"].is_null());
    }

    #[tokio::test]
    async fn two_partial_vault_sends_leave_the_previous_generation_restorable() {
        let (dir, db, sender) = example();
        setup(sender.clone(), State(db.clone()), Json(destination()))
            .await
            .unwrap();
        let root = dir.path();
        let today = Local::now().date_naive();
        sample_snapshot(&root.join(format!("backups/daily-{today}.db")));
        let vault = sender.copies.join(today.to_string());
        fs::create_dir_all(vault.join("attachments")).unwrap();
        let local = vault.join("db.sqlite3");
        sample_snapshot(&local);
        fs::write(vault.join("attachments/sample"), "first").unwrap();
        File::create(root.join(".vaultwarden-lock")).unwrap();
        File::create(root.join(".vaultwarden-ready")).unwrap();
        let send = || async {
            sender.start(&db, false).unwrap();
            finish(&sender, &db).await
        };
        let complete = send().await;
        assert_eq!(complete["state"], "done");
        let id = complete["success"]["vault_generation"].as_str().unwrap();
        let remote = root.join("remote/copies/vaultwarden-generations");
        let first = remote.join(id);
        let good = fs::read(&local).unwrap();
        let reused = send().await;
        assert_eq!(reused["success"]["vault_generation"], id);
        assert_eq!(fs::read_dir(&remote).unwrap().count(), 1);
        fs::write(root.join("partial"), "").unwrap();
        for (i, label) in ["second", "third"].iter().enumerate() {
            Connection::open(&local)
                .unwrap()
                .execute("UPDATE sample SET label = ?1", [label])
                .unwrap();
            fs::write(vault.join("attachments/sample"), label).unwrap();
            let failed = send().await;
            assert_eq!(failed["state"], "failed");
            assert_eq!(failed["success"], reused["success"]);
            assert!(first.join("complete").is_file());
            check_snapshot(&first.join("snapshot/db.sqlite3")).unwrap();
            assert_eq!(fs::read(first.join("snapshot/db.sqlite3")).unwrap(), good);
            assert_eq!(
                fs::read(first.join("snapshot/attachments/sample")).unwrap(),
                b"first"
            );
            let generations = fs::read_dir(&remote)
                .unwrap()
                .collect::<std::io::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(generations.len(), i + 2);
            for entry in generations.into_iter().filter(|e| e.path() != first) {
                assert!(entry.path().join("snapshot/db.sqlite3").is_file());
                assert!(!entry.path().join("snapshot/attachments/sample").exists());
                assert!(!entry.path().join("complete").exists());
            }
        }

        // The local snapshot matches the previous success, but one remote
        // attachment was replaced by a file of exactly the same size.
        fs::remove_file(root.join("partial")).unwrap();
        fs::write(&local, &good).unwrap();
        fs::write(vault.join("attachments/sample"), "first").unwrap();
        fs::write(first.join("snapshot/attachments/sample"), "other").unwrap();
        fs::write(root.join("vault-quota"), "").unwrap();
        let failed = send().await;
        assert_eq!(failed["state"], "failed");
        assert_eq!(failed["success"], reused["success"]);
        assert_eq!(failed["vault_unverified"], id);
        assert_eq!(failed["nearly_full"], true);
        assert!(failed["vault"].is_null());
        assert_eq!(vault_sent(&db.lock()), None);
        let shown = show(sender.clone(), State(db.clone())).await.0;
        assert_eq!(shown["status"]["vault_unverified"], id);
        assert_eq!(shown["status"]["success"]["vault"], reused["vault"]);
        assert!(first.join("complete").is_file());
        assert_eq!(fs::read_dir(&remote).unwrap().count(), 3);

        fs::remove_file(root.join("vault-quota")).unwrap();
        let repaired = send().await;
        assert_eq!(repaired["state"], "done");
        assert!(repaired["vault_unverified"].is_null());
        assert_eq!(repaired["vault"], repaired["success"]["vault"]);
        let repaired = repaired["success"]["vault_generation"].as_str().unwrap();
        assert_ne!(repaired, id);
        assert_eq!(
            fs::read(remote.join(repaired).join("snapshot/attachments/sample")).unwrap(),
            b"first"
        );
    }

    #[test]
    fn an_interrupted_night_retries_after_a_pause() {
        let now = Local::now();
        let tonight = night(now.naive_local());
        let mut status = json!({"state":"running", "day":tonight, "at":now.to_rfc3339()});
        assert!(!due(&status, now));
        assert!(due(&status, now + chrono::Duration::minutes(61)));
        status["at"] = (now - chrono::Duration::hours(2)).to_rfc3339().into();
        status["retried"] = true.into();
        assert!(!due(&status, now));
        status["retried"] = false.into();
        status["state"] = "failed".into();
        assert!(!due(&status, now));
        status["state"] = "done".into();
        assert!(!due(&status, now));
        assert!(due(&status, now + chrono::Duration::hours(26)));
    }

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
