//! Your files: a folder of the data directory, browsed in the interface and
//! reached by other apps over WebDAV at /dav with a device token. Deleting in
//! the interface moves to a trash that is emptied after 30 days.
use std::ffi::CString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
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

mod dav;

const KEEP_TRASH: Duration = Duration::from_secs(30 * 86400);
const TREE_DEPTH: u8 = 128;

// Keep version checks, trash and publication together across all Files handles.
// Never held while receiving bytes. Other writers can still add files, so the
// filesystem itself must refuse to overwrite a name.
static CHANGES: RwLock<()> = RwLock::new(());
// A background sweep can see a new part between creation and try_lock.
static CREATING: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub struct Files {
    root: Arc<Path>,
    trash: Arc<Path>,
}

#[derive(Deserialize)]
struct At {
    #[serde(default)]
    path: String,
    version: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    from: String,
    to: String,
    version: Option<String>,
}

#[derive(Default, Deserialize)]
struct Choice {
    #[serde(default)]
    both: bool,
    replace: Option<String>,
    directory: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    id: String,
    to: Option<String>,
}

#[derive(Deserialize)]
struct Recent {
    limit: Option<usize>,
}

enum Published {
    Saved(String, Option<String>),
    Changed,
    Taken(Value),
}

impl IntoResponse for Published {
    fn into_response(self) -> Response {
        match self {
            Self::Saved(_, Some(tag)) => {
                (StatusCode::NO_CONTENT, [("x-file-version", tag)]).into_response()
            }
            Self::Saved(_, None) => StatusCode::NO_CONTENT.into_response(),
            Self::Changed => (
                StatusCode::CONFLICT,
                "The file or folder changed. Check Files and Recently deleted.",
            )
                .into_response(),
            Self::Taken(entry) => (StatusCode::CONFLICT, Json(entry)).into_response(),
        }
    }
}

fn allowed(name: &str) -> bool {
    !matches!(
        name,
        "" | "." | ".." | ".stfolder" | ".stversions" | ".stignore"
    ) && !name.contains(['/', '\0'])
        && name.len() <= 255
        && !((name.starts_with(".syncthing.") || name.starts_with("~syncthing~"))
            && name.ends_with(".tmp"))
}

fn split(path: &str) -> Result<(&str, &str)> {
    let clean = path.trim_matches('/');
    if path.len() > 4095
        || clean.is_empty()
        || clean.split('/').any(|p| !p.is_empty() && !allowed(p))
    {
        return Err(Error::Bad("Choose a valid file or folder name.".into()));
    }
    Ok(clean.rsplit_once('/').unwrap_or(("", clean)))
}

// Pin each parent while using it. In particular a sync during an upload
// cannot substitute a link between checking a directory and writing into it.
// /proc/self/fd works on the phone's kernel, which predates openat2.
struct Dir(File);

impl Dir {
    fn open(path: &Path) -> Result<Self> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map(Self)
            .map_err(|_| Error::NotFound)
    }

    fn id(&self) -> Result<String> {
        let m = self.0.metadata()?;
        Ok(format!("{}-{}", m.dev(), m.ino()))
    }

    // A pinned directory is still usable after a rename. Check that the
    // selected path still names it after a long copy or directory walk.
    fn current(&self, root: &Path, parent: &str) -> Result<bool> {
        let current = Self::open(root)?.walk(parent, false)?;
        Ok(current.id()? == self.id()?)
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }

    fn walk(mut self, path: &str, create: bool) -> Result<Self> {
        for name in path.split('/').filter(|p| !p.is_empty()) {
            if !allowed(name) {
                return Err(Error::Bad("Choose a valid folder.".into()));
            }
            let next = self.path().join(name);
            if create
                && let Err(e) = fs::create_dir(&next)
                && e.kind() != ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
            self = Self::open(&next)?;
        }
        Ok(self)
    }
}

fn read_handle(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

fn open_file(path: &Path) -> Result<File> {
    let file = read_handle(path).map_err(|_| Error::NotFound)?;
    if !file.metadata()?.is_file() {
        return Err(Error::NotFound);
    }
    Ok(file)
}

// Only probe a displaced inode once its sole name is private. Linux refuses
// a read lease while a writable descriptor is open. Close it immediately,
// without waiting for or signalling any writer. If leases are unavailable
// keep the inode in the normal 30-day trash.
fn no_open_writer(path: &Path) -> bool {
    open_writer(path) == Some(false)
}

pub(crate) fn open_writer(path: &Path) -> Option<bool> {
    let file = read_handle(path).ok()?;
    if !file.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1) {
        return None;
    }
    let fd = file.as_raw_fd();
    const F_SETSIG: libc::c_int = 10; // Linux x86_64 and arm64, missing in libc.
    // SAFETY: fd is a live private descriptor. Use a harmless notification
    // instead of the default SIGIO in case of a concurrent reopen.
    if unsafe { libc::fcntl(fd, F_SETSIG, libc::SIGURG) } != 0 {
        return None;
    }
    if unsafe { libc::fcntl(fd, libc::F_SETLEASE, libc::F_RDLCK as libc::c_int) } == 0 {
        return Some(false);
    }
    (io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN)).then_some(true)
}

/// Open a regular file beneath Files or a chat folder without following
/// links in any component. Callers take the length from the open handle.
pub(crate) fn open_below(root: &Path, path: &str) -> Result<File> {
    let (parent, name) = split(path)?;
    let dir = Dir::open(root)?.walk(parent, false)?;
    open_file(&dir.path().join(name))
}

pub(crate) fn version(m: &Metadata) -> String {
    format!(
        "{}-{}-{}-{}-{}-{}-{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    )
}

fn entry(name: &str, m: &Metadata) -> Value {
    json!({
        "name": name, "folder": m.is_dir(), "size": m.len(),
        "modified": m.mtime().max(0), "version": version(m),
    })
}

fn check(path: &Path) -> Result<Metadata> {
    let m = path.symlink_metadata().map_err(|_| Error::NotFound)?;
    if !m.is_file() && !m.is_dir() {
        return Err(Error::Bad("Only files and folders can be used.".into()));
    }
    Ok(m)
}

// Linux 3.15 and later, including 3.18 on arm64. Never fall back to a
// separate existence check and ordinary rename.
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    rename(from, to, libc::RENAME_NOREPLACE)
}

pub(crate) fn rename(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are live, nul-terminated strings for this call.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Make room for a number without splitting a character or losing the suffix.
fn numbered(name: &str, n: usize, folder: bool, room: usize) -> Option<String> {
    let (stem, end) = match name.rfind('.') {
        Some(i) if !folder && i > 0 && name.len() - i < 128 => name.split_at(i),
        _ => (name, ""),
    };
    let suffix = format!(" {n}{end}");
    let len = stem.floor_char_boundary(room.checked_sub(suffix.len())?);
    (len > 0).then(|| format!("{}{suffix}", &stem[..len]))
}

enum Source<'a> {
    Upload(&'a Dir),
    Keep,
    Move(&'a str, &'a Dir, &'a Metadata),
}

// A cancelled request also drops its unfinished upload. Keep the file locked
// until publication so even overlapping server starts leave active parts alone.
struct Part {
    trash: Dir,
    path: PathBuf,
    file: File,
}

fn create_file(path: &Path, mode: u32) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode & 0o777)
        .open(path)
}

impl Part {
    fn new(files: &Files, mode: u32) -> Result<Self> {
        let trash = Dir::open(&files.trash)?;
        let random = crate::auth::random_hex().map_err(Error::Internal)?;
        let path = trash.path().join(format!("upload-{random}"));
        let _creating = CREATING.lock().unwrap();
        let file = create_file(&path, mode)?;
        let part = Self { trash, path, file };
        part.file.try_lock().map_err(io::Error::from)?;
        Ok(part)
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

// A DAV part can already have its destination's write-only permissions.
// Opening it for the lock must never create or truncate it.
fn abandoned_file(path: &Path) -> Option<File> {
    let _creating = CREATING.lock().unwrap();
    let file = read_handle(path).ok().or_else(|| {
        OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()
    })?;
    file.try_lock().ok()?;
    let m = file.metadata().ok()?;
    (m.is_file() && m.nlink() == 1 && same_after_rename(&m, &path.symlink_metadata().ok()?))
        .then_some(file)
}

fn abandoned_dir(path: &Path) -> Option<Dir> {
    let _creating = CREATING.lock().unwrap();
    let dir = Dir::open(path).ok()?;
    dir.0.try_lock().ok()?;
    Some(dir)
}

// Both historical and current temporary names are lower-case hex of a
// fixed length. Keep each lock until the private name is gone.
fn clean_parts(files: &Files) -> Result<()> {
    let trash = Dir::open(&files.trash)?;
    for e in fs::read_dir(trash.path())?.flatten() {
        let name = e.file_name();
        let Some((kind, id)) = name.to_str().and_then(|s| s.split_once('-')) else {
            continue;
        };
        if !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            continue;
        }
        if kind == "upload"
            && matches!(id.len(), 16 | 64)
            && e.file_type().is_ok_and(|t| t.is_file())
            && let Some(_file) = abandoned_file(&e.path())
        {
            let _ = fs::remove_file(e.path());
        } else if kind == "restore"
            && id.len() == 64
            && let Some(_dir) = abandoned_dir(&e.path())
        {
            clean_recovery(&e.path());
        }
    }
    Ok(())
}

fn copy_file(path: &Path, expected: &Metadata, out: &mut File) -> Result<bool> {
    copy_contents(open_file(path)?, expected, out)
}

fn copy_contents(mut file: File, expected: &Metadata, out: &mut File) -> Result<bool> {
    let wanted = version(expected);
    if version(&file.metadata()?) != wanted {
        return Ok(false);
    }
    let bytes = io::copy(&mut (&mut file).take(expected.len()), out)?;
    out.set_modified(expected.modified()?)?;
    Ok(bytes == expected.len() && version(&file.metadata()?) == wanted)
}

impl Files {
    pub fn new(dir: &Path) -> Files {
        let files = Files {
            root: dir.join("files").into(),
            trash: dir.join("trash").into(),
        };
        let _ = fs::create_dir_all(&files.root);
        let _ = fs::create_dir_all(&files.trash);
        files
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn list(&self, path: &str) -> Result<(HeaderMap, Json<Vec<Value>>)> {
        let _read = CHANGES.read().unwrap();
        let dir = Dir::open(&self.root)?.walk(path, false)?;
        let mut found = Vec::new();
        for e in fs::read_dir(dir.path())?.flatten().take(5000) {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            let Ok(m) = e.metadata() else { continue };
            if allowed(&name) && (m.is_file() || m.is_dir()) {
                found.push(entry(&name, &m));
            }
        }
        let mut headers = HeaderMap::new();
        headers.insert("x-directory", HeaderValue::from_str(&dir.id()?).unwrap());
        Ok((headers, Json(found)))
    }

    fn size(&self) -> Value {
        let _read = CHANGES.read().unwrap();
        let mut incomplete = false;
        let bytes = total(&self.root, 0, &mut incomplete);
        json!({ "bytes": bytes, "incomplete": incomplete })
    }

    fn discard(&self, at: At) -> Result<Published> {
        let _change = CHANGES.write().unwrap();
        let (parent, name) = split(&at.path)?;
        let dir = Dir::open(&self.root)?.walk(parent, false)?;
        let from = dir.path().join(name);
        let meta = check(&from)?;
        if at.version.is_some_and(|v| v != version(&meta)) {
            return Ok(Published::Changed);
        }
        let trash = Dir::open(&self.trash)?;
        let Some(parked) = park(&trash, &from, &at.path, &meta)? else {
            return Ok(Published::Changed);
        };
        if !dir.current(&self.root, parent).unwrap_or(false) {
            parked.rollback()?;
            return Ok(Published::Changed);
        }
        parked.keep();
        Ok(Published::Saved(at.path, None))
    }

    fn move_to(&self, m: Move, choice: Choice) -> Result<Published> {
        let _change = CHANGES.write().unwrap();
        let (parent, name) = split(&m.from)?;
        let dir = Dir::open(&self.root)?.walk(parent, false)?;
        let from = dir.path().join(name);
        let meta = check(&from)?;
        if m.version.is_some_and(|v| v != version(&meta)) {
            return Ok(Published::Changed);
        }
        if meta.is_dir() && Path::new(split(&m.to)?.0).starts_with(m.from.trim_matches('/')) {
            return Err(Error::Bad("A folder cannot be moved inside itself.".into()));
        }
        self.publish(&from, &m.to, choice, Source::Move(&m.from, &dir, &meta))
    }

    /// The caller holds CHANGES. Other writers can still exchange a name
    /// between any two calls. Verify what we actually took before publishing.
    fn publish(
        &self,
        from: &Path,
        path: &str,
        choice: Choice,
        source: Source,
    ) -> Result<Published> {
        let (parent, name) = split(path)?;
        if choice.both && choice.replace.is_some() {
            return Err(Error::Bad("Choose either Keep both or Replace.".into()));
        }
        let dir = Dir::open(&self.root)?.walk(parent, matches!(source, Source::Keep))?;
        let directory = dir.id()?;
        if choice.directory.is_some_and(|id| id != directory)
            || matches!(source, Source::Upload(selected) if selected.id()? != directory)
        {
            return Ok(Published::Changed);
        }
        let taken = |old: &Metadata| {
            let mut item = entry(name, old);
            item["directory"] = directory.clone().into();
            item
        };
        let to = dir.path().join(name);
        let folder = matches!(source, Source::Move(_, _, m) if m.is_dir());
        let trash = Dir::open(&self.trash)?;
        let replacing = if let Some(expected) = choice.replace {
            let old = check(&to)?;
            if folder || !old.is_file() || version(&old) != expected {
                return Ok(Published::Taken(taken(&old)));
            }
            if matches!(source, Source::Move(_, _, m) if m.dev() == old.dev() && m.ino() == old.ino())
            {
                return Err(Error::Bad("This is already the same file.".into()));
            }
            Some(old)
        } else {
            // Avoid changing a move source's ctime while asking for a decision.
            if !choice.both && to.symlink_metadata().is_ok() {
                return Ok(Published::Taken(taken(&check(&to)?)));
            }
            None
        };

        let live_folder = match source {
            Source::Move(original, source_dir, meta) if folder => {
                Some((source_dir, split(original)?.0, version(meta), meta))
            }
            _ => None,
        };
        let place = |from: &Path, longest: usize| {
            fits(path, longest)?;
            let current = || {
                // Recheck the live source even after a long numbered-name search.
                if let Some((source_dir, source_parent, expected, _)) = &live_folder
                    && (!source_dir
                        .current(&self.root, source_parent)
                        .unwrap_or(false)
                        || !check(from).is_ok_and(|m| version(&m) == *expected))
                {
                    return Ok(false);
                }
                dir.current(&self.root, parent)
            };
            let verify_move = |to: &Path| {
                if let Some((_, _, _, expected)) = &live_folder
                    && (!dir.current(&self.root, parent).unwrap_or(false)
                        || !to
                            .symlink_metadata()
                            .is_ok_and(|m| (m.dev(), m.ino()) == (expected.dev(), expected.ino())))
                {
                    return Err(Error::Bad(
                        "The folders changed during the move. Check both locations.".into(),
                    ));
                }
                Ok(())
            };
            if !current()? {
                return Ok(Published::Changed);
            }
            if let Some(old) = replacing {
                let Some(displaced) = park(&trash, &to, path, &old)? else {
                    return Ok(Published::Changed);
                };
                let prepare = || -> Result<_> {
                    let item = displaced.item();
                    let meta = check(&item)?;
                    if version(&meta) != displaced.version {
                        return Ok(None);
                    }
                    // While the only name is private, an idle inode is already
                    // a snapshot. Copy only if a writer could still change it.
                    if no_open_writer(&item) {
                        return Ok(Some(None));
                    }
                    let mut copy = Part::new(self, old.mode())?;
                    if !copy_file(&item, &meta, &mut copy.file)? {
                        return Ok(None);
                    }
                    copy.file.sync_all()?;
                    let backup = park(&trash, &copy.path, path, &copy.file.metadata()?)?;
                    Ok(backup.map(|backup| Some((backup, copy))))
                };
                let backup = match prepare() {
                    Ok(Some(backup)) => backup,
                    result => {
                        displaced.rollback()?;
                        result?;
                        return Ok(Published::Changed);
                    }
                };
                if !current().unwrap_or(false)
                    || !displaced
                        .item()
                        .symlink_metadata()
                        .is_ok_and(|m| version(&m) == displaced.version)
                {
                    displaced.rollback()?;
                    return Ok(Published::Changed);
                }
                if rename_new(from, &to).is_err() {
                    displaced.rollback()?;
                    return Err(Error::Bad(
                        "Could not replace the file. Check Files and Recently deleted.".into(),
                    ));
                }
                if let Some((backup, _copy)) = backup {
                    backup.keep();
                    displaced.keep_original();
                } else {
                    displaced.keep();
                }
            } else if let Err(e) = rename_new(from, &to) {
                if e.kind() != ErrorKind::AlreadyExists {
                    return Err(Error::Bad(
                        "Could not save here. Check the destination.".into(),
                    ));
                }
                if !choice.both {
                    return Ok(Published::Taken(taken(&check(&to)?)));
                }
                let room = (4095 - longest - (path.len() - name.len())).min(255);
                for n in 2..=10_000 {
                    let Some(next) = numbered(name, n, folder, room) else {
                        break;
                    };
                    let numbered = dir.path().join(&next);
                    if numbered.symlink_metadata().is_ok() {
                        continue;
                    }
                    if !current()? {
                        return Ok(Published::Changed);
                    }
                    match rename_new(from, &numbered) {
                        Ok(()) => {
                            verify_move(&numbered)?;
                            let path = if parent.is_empty() {
                                next
                            } else {
                                format!("{parent}/{next}")
                            };
                            return Ok(Published::Saved(path, None));
                        }
                        Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                        Err(e) => return Err(e.into()),
                    }
                }
                return Err(Error::Bad(
                    "Choose a shorter name or another folder.".into(),
                ));
            }
            verify_move(&to)?;
            Ok(Published::Saved(path.into(), None))
        };
        let Source::Move(original, source_dir, meta) = source else {
            return place(from, 0);
        };
        if !source_dir.current(&self.root, split(original)?.0)? {
            return Ok(Published::Changed);
        }
        if let Some((_, _, expected, _)) = live_folder.as_ref() {
            // Validate in place so external sync readers always see the source
            // until the single no-clobber rename commits.
            let mut result = place(from, tree(from, TREE_DEPTH, Tree::Move)?)?;
            if let Published::Taken(conflict) = &mut result {
                conflict["sourceVersion"] = expected.clone().into();
            }
            return Ok(result);
        }
        let Some(staged) = park(&trash, from, original, meta)? else {
            return Ok(Published::Changed);
        };
        let mut result = place(&staged.item(), staged.longest);
        if !matches!(result, Ok(Published::Saved(..))) {
            let restored = staged.rollback()?;
            if let Ok(Published::Taken(conflict)) = &mut result {
                // A rollback changes ctime. Only retry the same restored source.
                let Some(tag) = restored else {
                    return Ok(Published::Changed);
                };
                conflict["sourceVersion"] = tag.into();
            }
        }
        result
    }

    async fn receive(
        &self,
        path: &str,
        body: Body,
        expected: Option<u64>,
        choice: Choice,
    ) -> Result<Published> {
        let (parent, _) = split(path)?;
        // Keep the descriptor open so even a removed directory's inode can't
        // be reused while the request is streaming.
        let selected = Dir::open(&self.root)?.walk(parent, false)?;
        if let Some(id) = &choice.directory
            && *id != selected.id()?
        {
            return Ok(Published::Changed);
        }
        self.write(path, body, expected, choice, Some(selected))
            .await
    }

    async fn write(
        &self,
        path: &str,
        body: Body,
        expected: Option<u64>,
        choice: Choice,
        selected: Option<Dir>,
    ) -> Result<Published> {
        let part = Part::new(self, 0o666)?;
        let mut file = tokio::fs::File::from_std(part.file.try_clone()?);
        let mut stream = body.into_data_stream();
        let mut length = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(io::Error::other)?;
            length += chunk.len() as u64;
            if expected.is_some_and(|n| length > n) {
                return Err(Error::Bad("The file is larger than expected.".into()));
            }
            file.write_all(&chunk).await?;
        }
        if expected.is_some_and(|n| length != n) {
            return Err(Error::Bad("The file arrived only in part.".into()));
        }
        file.flush().await?;
        drop(file);
        let files = self.clone();
        let path = path.to_owned();
        let sync = File::sync_all;
        #[cfg(test)]
        let sync = tests::NEXT_SYNC.take().unwrap_or(sync);
        // A successful flush can still be followed by a writeback error.
        let (part, prepared) = walk(move || {
            let prepared = version(&part.file.metadata()?);
            sync(&part.file)?;
            Ok((part, prepared))
        })
        .await?;
        change(move || {
            let _change = CHANGES.write().unwrap();
            if !part
                .path
                .symlink_metadata()
                .is_ok_and(|m| version(&m) == prepared)
            {
                return Ok(Published::Changed);
            }
            let source = selected.as_ref().map_or(Source::Keep, Source::Upload);
            let mut saved = files.publish(&part.path, &path, choice, source)?;
            if let Published::Saved(name, tag) = &mut saved
                && *name == path
            {
                *tag = part.file.metadata().ok().map(|m| version(&m));
            }
            Ok(saved)
        })
        .await
    }

    pub async fn keep(&self, path: &str, body: Body, size: u64) -> Result<String> {
        split(path)?;
        let both = Choice {
            both: true,
            ..Choice::default()
        };
        match self.write(path, body, Some(size), both, None).await? {
            Published::Saved(path, _) => Ok(path),
            _ => Err(Error::Bad("Choose another name.".into())),
        }
    }

    fn send(&self, path: &str) -> Result<Response> {
        let _read = CHANGES.read().unwrap();
        let file = open_below(&self.root, path)?;
        let name = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(path);
        let size = file.metadata()?.len();
        let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(file));
        Ok((shown(name, size), Body::from_stream(stream)).into_response())
    }

    fn recent(&self, limit: usize) -> Result<Vec<Value>> {
        let _read = CHANGES.read().unwrap();
        let trash = Dir::open(&self.trash)?;
        // Sort the dated names first. Only open records the page needs.
        let mut ids: Vec<_> = fs::read_dir(trash.path())?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        let mut found = Vec::new();
        for id in ids {
            if found.len() == limit {
                break;
            }
            let Ok(item) = deleted(&trash, &id) else {
                continue;
            };
            if item
                .before
                .as_ref()
                .is_some_and(|tag| *tag == version(&item.meta))
            {
                continue;
            }
            found.push(json!({
                "id": id, "path": item.original, "folder": item.meta.is_dir(),
                "size": item.meta.len(), "deleted": item.when / 1_000_000_000,
                "legacy": id.contains('-'), "later": item.before.is_some(),
            }));
        }
        Ok(found)
    }

    fn restore(&self, request: Restore) -> Result<bool> {
        let _change = CHANGES.write().unwrap();
        let trash = Dir::open(&self.trash)?;
        let item = deleted(&trash, &request.id)?;
        let path = request.to.as_deref().unwrap_or(&item.original);
        if request.to.is_some() && path.split('/').any(str::is_empty) {
            return Err(Error::Bad(
                "Choose a path relative to Files, including the name.".into(),
            ));
        }
        let (parent, name) = split(path)?;
        let dir = Dir::open(&self.root)?.walk(parent, true)?;
        let to = dir.path().join(name);
        let publish = |from: &Path, longest| {
            fits(path, longest)?;
            if !dir.current(&self.root, parent)? {
                return Err(Error::Bad(
                    "The destination folder changed. Please try again.".into(),
                ));
            }
            restore_new(from, &to)
        };
        let longest = if item.meta.is_dir() {
            // Avoid walking or copying a whole tree on an obvious collision.
            if to.symlink_metadata().is_ok() {
                return Err(restore_taken());
            }
            match tree(&item.source, TREE_DEPTH, Tree::Check) {
                Err(Error::Bad(_) | Error::NotFound) => {
                    recover(&trash, &item.source, publish)?;
                    return Ok(true);
                }
                Err(e) => return Err(e),
                Ok(longest) => longest,
            }
        } else {
            0
        };
        publish(&item.source, longest)?;
        if let Some(record) = item.record {
            for name in ["before", "before.tmp"] {
                let path = record.path().join(name);
                if marker(&path).is_some() {
                    let _ = fs::remove_file(path);
                }
            }
            clear_record(&trash.path().join(request.id));
        }
        Ok(false)
    }

    pub fn empty_old_trash(&self) {
        // Runs at startup and once a day. Neither constructing the router
        // nor the single async thread should have to walk old trees.
        let files = self.clone();
        tokio::task::spawn_blocking(move || {
            let _ = clean_parts(&files);
            if let Ok(_change) = CHANGES.try_write() {
                files.prune();
            }
        });
    }

    fn prune(&self) {
        let Ok(trash) = Dir::open(&self.trash) else {
            return;
        };
        let Ok(entries) = fs::read_dir(trash.path()) else {
            return;
        };
        for e in entries.flatten() {
            let Ok(id) = e.file_name().into_string() else {
                continue;
            };
            if !dated(&id).is_some_and(|(at, _)| expired(at)) {
                continue;
            }
            if id.contains('-') {
                let _ = remove_payload(&e.path());
            } else if let Ok(record) = Dir::open(&e.path())
                && known_record(&record)
                && remove_payload(&record.path().join("item")).is_ok()
            {
                // A failed or interrupted removal must leave the record
                // recognizable for the next sweep. Remove the path last.
                for name in ["before", "before.tmp"] {
                    let _ = fs::remove_file(record.path().join(name));
                }
                clear_record(&e.path());
            }
        }
    }
}

/// A privately staged name is already recoverable in the 30-day trash
/// if the process stops. On error, put it back only if its place is free.
struct Parked {
    bucket: PathBuf,
    from: PathBuf,
    version: String,
    longest: usize,
    retained: bool,
}

impl Parked {
    fn item(&self) -> PathBuf {
        self.bucket.join("item")
    }

    fn keep(mut self) {
        self.retained = true;
    }

    // Writers with open descriptors may finish even after we return. Keep
    // the inode for the full retention period. Suppress the duplicate in
    // the listing while it is unchanged. If marking fails, show both.
    fn keep_original(mut self) {
        self.retained = true;
        let temp = self.bucket.join("before.tmp");
        if write_record(&temp, self.version.as_bytes()).is_ok() {
            let _ = rename_new(&temp, &self.bucket.join("before"));
        }
    }

    fn rollback(mut self) -> Result<Option<String>> {
        let before = self.item().symlink_metadata().ok();
        self.retained = true;
        rename_new(&self.item(), &self.from).map_err(|_| {
            Error::Bad("Could not put the original back. Check Files and Recently deleted.".into())
        })?;
        clear_record(&self.bucket);
        Ok(before.and_then(|before| {
            let after = check(&self.from).ok()?;
            (version(&before) == self.version && same_after_rename(&before, &after))
                .then(|| version(&after))
        }))
    }
}

impl Drop for Parked {
    fn drop(&mut self) {
        if self.retained {
            return;
        }
        let item = self.item();
        if item
            .symlink_metadata()
            .is_err_and(|e| e.kind() == ErrorKind::NotFound)
            || rename_new(&item, &self.from).is_ok()
        {
            clear_record(&self.bucket);
        }
    }
}

fn write_record(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    #[cfg(test)]
    if let Some(sync) = tests::NEXT_SYNC.take() {
        return sync(&file);
    }
    file.sync_all()
}

fn park(
    trash: &Dir,
    from: &Path,
    path: impl AsRef<Path>,
    expected: &Metadata,
) -> Result<Option<Parked>> {
    let mut now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let bucket = loop {
        let next = trash.path().join(format!("{now:019}"));
        match fs::create_dir(&next) {
            Ok(()) => break next,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => now += 1,
            Err(e) => return Err(e.into()),
        }
    };
    let mut parked = Parked {
        bucket,
        from: from.into(),
        version: String::new(),
        longest: 0,
        retained: false,
    };
    // The path and both directory entries must be durable before taking
    // the original out of Files.
    // DAV can address OS names that Files cannot. Never write a record
    // that Recently deleted cannot list or restore under a safe name.
    let path = recovery_name(path.as_ref());
    write_record(&parked.bucket.join("path"), path.as_bytes())?;
    Dir::open(&parked.bucket)?.0.sync_all()?;
    trash.0.sync_all()?;
    if !from
        .symlink_metadata()
        .is_ok_and(|m| version(&m) == version(expected))
    {
        return Ok(None);
    }
    if let Err(e) = rename_new(from, &parked.item()) {
        if e.kind() == ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(e.into());
    }
    // A rename changes ctime. Verify everything else on the object we got.
    let m = parked.item().symlink_metadata();
    let Some(m) = m.ok().filter(|m| same_after_rename(expected, m)) else {
        parked.rollback()?;
        return Ok(None);
    };
    // Nested changes need not change the top folder's timestamp. Walk the
    // tree here, after the rename has put it out of reach of other clients.
    if m.is_dir() {
        match tree(&parked.item(), TREE_DEPTH, Tree::Move) {
            Ok(longest) => parked.longest = longest,
            Err(e) => {
                parked.rollback()?;
                return Err(e);
            }
        }
    }
    parked.version = version(&m);
    Ok(Some(parked))
}

pub(crate) fn same_after_rename(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.file_type() == b.file_type()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
}

fn clear_record(bucket: &Path) {
    let _ = fs::remove_file(bucket.join("path"));
    let _ = fs::remove_dir(bucket);
}

/// Older entries are just "<nanoseconds>-<basename>". Neither format
/// accepts paths supplied as ids, links or unfinished upload-* files.
fn dated(id: &str) -> Option<(u64, Option<&str>)> {
    let (at, name) = match id.split_once('-') {
        Some((at, name)) if !matches!(name, "" | "." | "..") && !name.contains(['/', '\0']) => {
            (at, Some(name))
        }
        Some(_) => return None,
        None => (id, None),
    };
    if id.len() > 255 || at.len() != 19 || !at.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((at.parse().ok()?, name))
}

fn expired(at: u64) -> bool {
    (UNIX_EPOCH + Duration::from_nanos(at))
        .elapsed()
        .is_ok_and(|age| age > KEEP_TRASH)
}

struct Deleted {
    when: u64,
    original: String,
    record: Option<Dir>,
    source: PathBuf,
    meta: Metadata,
    before: Option<String>,
}

fn recovery_name(path: &Path) -> &str {
    path.to_str()
        .filter(|s| split(s).is_ok())
        .unwrap_or("Recovered DAV file")
}

fn original(dir: &Dir) -> Result<String> {
    let mut bytes = Vec::new();
    open_file(&dir.path().join("path"))?
        .take(4096)
        .read_to_end(&mut bytes)?;
    // Earlier DAV records may contain the raw name. Accept only ordinary
    // path components, including names reserved by the sync client.
    if bytes.len() > 4095
        || bytes.contains(&0)
        || bytes.iter().all(|b| *b == b'/')
        || bytes
            .split(|b| *b == b'/')
            .any(|p| p.len() > 255 || p == b"." || p == b"..")
    {
        return Err(Error::NotFound);
    }
    let path = Path::new(std::ffi::OsStr::from_bytes(&bytes));
    Ok(recovery_name(path).to_owned())
}

fn before(dir: &Dir) -> Option<String> {
    marker(&dir.path().join("before"))
        .filter(|tag| tag.split('-').filter(|s| !s.is_empty()).count() == 7)
}

// Older versions wrote "before" in place. A stopped write can leave just
// a prefix (even empty). Never hide the item on a partial marker.
fn marker(path: &Path) -> Option<String> {
    let mut tag = String::new();
    open_file(path)
        .ok()?
        .take(160)
        .read_to_string(&mut tag)
        .ok()?;
    (tag.len() < 160 && tag.bytes().all(|c| c == b'-' || c.is_ascii_digit())).then_some(tag)
}

// An interrupted rename may leave only the original path. Never discard an
// unknown entry along with the expired record.
fn known_record(dir: &Dir) -> bool {
    original(dir).is_ok()
        && fs::read_dir(dir.path()).is_ok_and(|mut entries| {
            entries.all(|e| {
                e.is_ok_and(|e| match e.file_name().to_str() {
                    Some("path") => true,
                    Some("item") => check(&e.path()).is_ok(),
                    Some("before" | "before.tmp") => marker(&e.path()).is_some(),
                    _ => false,
                })
            })
        })
}

fn deleted(trash: &Dir, id: &str) -> Result<Deleted> {
    let (when, legacy) = dated(id)
        .filter(|(at, _)| !expired(*at))
        .ok_or(Error::NotFound)?;
    let record = trash.path().join(id);
    let (original, source, dir) = if let Some(name) = legacy {
        let name = if allowed(name) {
            name
        } else {
            "Recovered file"
        };
        (name.to_owned(), record, None)
    } else {
        let dir = Dir::open(&record)?;
        (original(&dir)?, dir.path().join("item"), Some(dir))
    };
    let meta = check(&source)?;
    Ok(Deleted {
        when,
        original,
        before: dir.as_ref().and_then(before),
        record: dir,
        source,
        meta,
    })
}

fn fits(path: &str, longest: usize) -> Result<()> {
    if path.len() + longest > 4095 {
        return Err(Error::Bad(
            "A path inside this folder would be too long. Choose a shorter destination.".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Tree<'a> {
    // A rename keeps ordinary OS names intact, even ones Files can't display.
    Move,
    Check,
    Recover(&'a Path),
}

// Return the longest descendant suffix in bytes, including slashes. During
// partial recovery count the new names, skipping unreadable source entries.
fn tree(path: &Path, levels: u8, action: Tree) -> Result<usize> {
    #[cfg(test)]
    if let Some(action) = tests::DURING_WALK.take() {
        action();
    }
    if levels == 0 {
        return Err(Error::Bad("This folder is too deeply nested.".into()));
    }
    let dir = Dir::open(path)?;
    let copy_to = match action {
        Tree::Recover(to) => Some(Dir::open(to)?),
        _ => None,
    };
    let mut longest = 0;
    let mut renamed = 0;
    for e in fs::read_dir(dir.path())? {
        let e = e?;
        let kind = e.file_type()?;
        let mut name = e.file_name();
        let ordinary = kind.is_file() || kind.is_dir();
        let raw = name.to_str().is_none()
            && !name.as_bytes().starts_with(b".")
            && !name.as_bytes().starts_with(b"~syncthing~");
        let usable = name.to_str().is_some_and(allowed) || raw && matches!(action, Tree::Move);
        if !ordinary || !usable {
            if copy_to.is_none() {
                return Err(Error::Bad(
                    "This folder contains a link or reserved item.".into(),
                ));
            }
            // Recover undecodable ordinary names without hiding other files.
            if !ordinary || !raw {
                continue;
            }
            loop {
                renamed += 1;
                name = format!("Recovered item {renamed}").into();
                match dir.path().join(&name).symlink_metadata() {
                    Ok(_) => continue,
                    Err(e) if e.kind() == ErrorKind::NotFound => break,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        let mut length = 1 + name.len();
        if let Some(out) = &copy_to {
            let target = out.path().join(name);
            if kind.is_dir() && levels == 1 {
                continue;
            }
            let input = match read_handle(&e.path()) {
                Err(e) if e.kind() == ErrorKind::PermissionDenied => continue,
                result => result?,
            };
            let meta = input.metadata()?;
            if meta.file_type() != kind {
                return Err(Error::Bad("The file changed during recovery.".into()));
            }
            if kind.is_dir() {
                drop(input);
                private_dir(&target)?;
                length += tree(&e.path(), levels - 1, Tree::Recover(&target))?;
                finish_dir(&Dir::open(&target)?, &meta)?;
            } else {
                let mut file = create_file(&target, meta.mode())?;
                if !copy_contents(input, &meta, &mut file)? {
                    return Err(Error::Bad("The file changed during recovery.".into()));
                }
                file.sync_all()?;
            }
        } else if kind.is_dir() {
            length += tree(&e.path(), levels - 1, action)?;
        }
        longest = longest.max(length);
    }
    Ok(longest)
}

fn private_dir(to: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(to)
}

fn finish_dir(dir: &Dir, meta: &Metadata) -> io::Result<()> {
    dir.0
        .set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777))
}

fn clean_recovery(path: &Path) {
    // Older copies could contain one extra empty level. Only remove known
    // ordinary copies. A completed child may already be read-only.
    if tree(path, TREE_DEPTH + 1, Tree::Check).is_ok() {
        let _ = remove_payload(path);
    }
}

// Only expired trash or a verified abandoned copy. A previous attempt may
// already have removed some or all of it. Never follow a link to chmod it.
fn remove_payload(path: &Path) -> io::Result<()> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    if meta.is_file() {
        return fs::remove_file(path);
    }
    if !meta.is_dir() {
        return Err(io::Error::other("unexpected trash item"));
    }
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            let _ = reopen_for_removal(path, TREE_DEPTH + 1);
            fs::remove_dir_all(path)
        }
        result => result,
    }
}

fn reopen_for_removal(path: &Path, levels: u8) -> Result<()> {
    if levels == 0 {
        return Ok(());
    }
    let dir = Dir::open(path)?;
    dir.0.set_permissions(fs::Permissions::from_mode(0o700))?;
    for e in fs::read_dir(dir.path())? {
        let e = e?;
        if e.file_type()?.is_dir() {
            reopen_for_removal(&e.path(), levels - 1)?;
        }
    }
    Ok(())
}

fn recover(
    trash: &Dir,
    source: &Path,
    publish: impl FnOnce(&Path, usize) -> Result<()>,
) -> Result<()> {
    let random = crate::auth::random_hex().map_err(Error::Internal)?;
    let temp = trash.path().join(format!("restore-{random}"));
    let meta = source.symlink_metadata()?;
    let creating = CREATING.lock().unwrap();
    private_dir(&temp)?;
    let dir = Dir::open(&temp)?;
    dir.0.try_lock().map_err(io::Error::from)?;
    drop(creating);
    let saved = (|| {
        let longest = tree(source, TREE_DEPTH, Tree::Recover(&temp))?;
        if longest == 0 {
            return Err(Error::Bad("There are no ordinary files to restore.".into()));
        }
        publish(&temp, longest)?;
        // The root needs write permission for the final cross-parent rename.
        finish_dir(&dir, &meta)?;
        Ok(())
    })();
    if saved.is_err() {
        clean_recovery(&temp);
    }
    saved
}

fn restore_taken() -> Error {
    Error::Bad("That name is taken. Use Restore as to choose another.".into())
}

fn restore_new(from: &Path, to: &Path) -> Result<()> {
    rename_new(from, to).map_err(|e| {
        if e.kind() == ErrorKind::AlreadyExists {
            restore_taken()
        } else {
            Error::Bad("Could not restore here. Try another folder.".into())
        }
    })
}

/// The headers for sending a file to a browser.
pub fn shown(name: &str, size: u64) -> HeaderMap {
    let ending = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    // Only what a browser shows without running anything is shown; the rest is
    // saved.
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
        .map(|c| match c {
            ' ' => c,
            _ if c.is_ascii_graphic() => c,
            _ => '_',
        })
        .filter(|c| !"\"\\".contains(*c))
        .collect();
    let full_name: String = name
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let how = if kind.is_some() {
        "inline"
    } else {
        "attachment"
    };
    let disposition = format!("{how}; filename=\"{safe}\"; filename*=UTF-8''{full_name}");
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(kind.unwrap_or("application/octet-stream")),
    );
    headers.insert(header::CONTENT_LENGTH, size.into());
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers
}

fn total(path: &Path, depth: u8, incomplete: &mut bool) -> u64 {
    let Ok(dir) = Dir::open(path) else {
        *incomplete = true;
        return 0;
    };
    let Ok(entries) = fs::read_dir(dir.path()) else {
        *incomplete = true;
        return 0;
    };
    let mut bytes = 0;
    for e in entries {
        let Ok(e) = e else {
            *incomplete = true;
            continue;
        };
        let name = e.file_name();
        let Some(name) = name.to_str() else {
            *incomplete = true;
            continue;
        };
        if !allowed(name) {
            continue;
        }
        match e.metadata() {
            Ok(m) if m.is_dir() && depth < 128 => bytes += total(&e.path(), depth + 1, incomplete),
            Ok(m) if m.is_file() => bytes += m.len(),
            Ok(m) if m.is_symlink() => (),
            _ => *incomplete = true,
        }
    }
    bytes
}

// Directory walks can take a while on the phone.
async fn walk<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Error::Internal(e.to_string()))?
}

// Keep DAV readers out until a temporary rename has committed or rolled
// back, even if the request that started the blocking work is cancelled.
async fn change<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let guard = dav::MUTATIONS.write().await;
    walk(move || {
        let _held = guard;
        work()
    })
    .await
}

pub fn routes(dir: &Path) -> Router<Db> {
    let files = Files::new(dir);
    let dav = DavHandler::builder()
        .strip_prefix("/dav")
        .filesystem(LocalFs::new(files.root(), false, false, false))
        .locksystem(FakeLs::new())
        .build_handler();
    let dav_files = files.clone();
    let serve = move |request: Request| dav::handle(dav.clone(), dav_files.clone(), request);
    Router::new()
        .route(
            "/api/files",
            get(async |State(f): State<Files>, Query(at): Query<At>| {
                walk(move || f.list(&at.path)).await
            })
            .delete(async |State(f): State<Files>, Query(at)| change(move || f.discard(at)).await),
        )
        .route(
            "/api/files/raw",
            get(async |State(f): State<Files>, Query(at): Query<At>| {
                walk(move || f.send(&at.path)).await
            })
            .put(
                async |State(f): State<Files>,
                       Query(at): Query<At>,
                       Query(choice),
                       headers: HeaderMap,
                       body| {
                    let size = headers
                        .get(header::CONTENT_LENGTH)
                        .and_then(|s| s.to_str().ok()?.parse().ok());
                    f.receive(&at.path, body, size, choice).await
                },
            )
            .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/files/folder",
            post(
                async |State(f): State<Files>, Json(at): Json<At>| -> Result<StatusCode> {
                    change(move || {
                        let _change = CHANGES.write().unwrap();
                        let (parent, name) = split(&at.path)?;
                        let dir = Dir::open(&f.root)?.walk(parent, false)?;
                        fs::create_dir(dir.path().join(name))
                            .map_err(|_| Error::Bad("cannot make it".into()))?;
                        Ok(StatusCode::NO_CONTENT)
                    })
                    .await
                },
            ),
        )
        .route(
            "/api/files/move",
            post(async |State(f): State<Files>, Query(choice), Json(m)| {
                change(move || f.move_to(m, choice)).await
            }),
        )
        .route(
            "/api/files/trash",
            get(async |State(f): State<Files>, Query(page): Query<Recent>| {
                walk(move || f.recent(page.limit.unwrap_or(20)))
                    .await
                    .map(Json)
            })
            .post(async |State(f): State<Files>, Json(request)| {
                change(move || f.restore(request)).await.map(|partial| {
                    if partial {
                        Json(json!({"partial": true})).into_response()
                    } else {
                        StatusCode::NO_CONTENT.into_response()
                    }
                })
            }),
        )
        .route(
            "/api/files/size",
            get(async |State(f): State<Files>| walk(move || Ok(Json(f.size()))).await),
        )
        .route("/dav", any(serve.clone()))
        .route("/dav/", any(serve.clone()))
        .route("/dav/{*path}", any(serve))
        .with_state(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    type SyncFile = fn(&File) -> io::Result<()>;

    // Interleave a second local client deterministically during staging.
    thread_local! {
        pub(super) static DURING_WALK: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
        pub(super) static NEXT_SYNC: std::cell::Cell<Option<SyncFile>> = const { std::cell::Cell::new(None) };
    }

    fn at(path: &str) -> At {
        At {
            path: path.into(),
            version: None,
        }
    }

    fn restore(id: &str, to: Option<&str>) -> Restore {
        Restore {
            id: id.into(),
            to: to.map(String::from),
        }
    }

    pub(super) fn replace(path: &Path) -> Choice {
        Choice {
            both: false,
            replace: Some(version(&path.metadata().unwrap())),
            ..Choice::default()
        }
    }

    #[tokio::test]
    async fn paths_stay_inside() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let root = f.root();
        fs::create_dir(root.join(".stversions")).unwrap();
        symlink(dir.path(), root.join("out")).unwrap();
        for bad in [
            "..",
            "a/../../b",
            "./a",
            "",
            "out/doc",
            ".stversions/doc",
            "a/.stfolder",
            ".stignore",
            ".syncthing.file.tmp",
        ] {
            assert!(f.keep(bad, Body::from("a"), 1).await.is_err(), "{bad}");
        }
        assert!(f.list("out").is_err());
        assert!(f.list(".stversions").is_err());
        assert!(f.list("").unwrap().1.is_empty());
        assert!(!dir.path().join("doc").exists());
        f.keep("/nested//file", Body::from("a"), 1).await.unwrap();
        assert_eq!(fs::read(root.join("nested/file")).unwrap(), b"a");
    }

    #[tokio::test]
    async fn concurrent_publication_and_keep_both() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let upload = |text| f.receive("card.txt", Body::from(text), None, Choice::default());
        let (a, b) = tokio::join!(upload("first"), upload("second"));
        let saved = match (a.unwrap(), b.unwrap()) {
            (Published::Saved(..), Published::Taken(_)) => "first",
            (Published::Taken(_), Published::Saved(..)) => "second",
            _ => panic!("exactly one upload should succeed"),
        };
        let keep = || f.keep("card.txt", Body::from("copy"), 4);
        let (a, b) = tokio::join!(keep(), keep());
        let mut names = [a.unwrap(), b.unwrap()];
        names.sort();
        assert_eq!(names, ["card 2.txt", "card 3.txt"]);
        assert_eq!(fs::read_to_string(f.root.join("card.txt")).unwrap(), saved);
        assert!(f.recent(20).unwrap().is_empty());
    }

    #[tokio::test]
    async fn incomplete_files_are_never_published() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let to = f.root.join("draft");
        fs::write(&to, "old").unwrap();
        for size in [2, 4] {
            assert!(
                f.keep("From chats/a", Body::from("abc"), size)
                    .await
                    .is_err()
            );
        }
        assert!(!f.root.join("From chats").exists());

        let chunks = tokio_stream::iter([Ok("start"), Err(io::Error::other("stopped"))]);
        assert!(
            f.receive("draft", Body::from_stream(chunks), None, replace(&to))
                .await
                .is_err()
        );
        // Dropping the request mid-stream should also clean up its private file.
        let (_tx, rx) = tokio::sync::mpsc::channel::<io::Result<String>>(1);
        let pending = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx));
        let receiving = f.receive("draft", pending, Some(10), replace(&to));
        tokio::select! {
            biased;
            _ = receiving => panic!("no bytes sent yet"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(fs::read(to).unwrap(), b"old");
        assert_eq!(fs::read_dir(&f.trash).unwrap().count(), 0);
        f.keep("empty", Body::empty(), 0).await.unwrap();
    }

    #[tokio::test]
    async fn delayed_write_errors_stop_uploads_keep_and_parking() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let target = f.root.join("draft");
        fs::write(&target, "old").unwrap();
        NEXT_SYNC.set(Some(|_| Err(io::Error::from_raw_os_error(libc::ENOSPC))));
        assert!(
            f.receive("draft", Body::from("new"), Some(3), replace(&target))
                .await
                .is_err()
        );
        NEXT_SYNC.set(Some(|_| Err(io::Error::from_raw_os_error(libc::EIO))));
        assert!(
            f.keep("From chats/file", Body::from("new"), 3)
                .await
                .is_err()
        );
        let tag = version(&check(&target).unwrap());
        NEXT_SYNC.set(Some(|_| Err(io::Error::from_raw_os_error(libc::EIO))));
        assert!(f.discard(at("draft")).is_err());
        assert_eq!(version(&check(&target).unwrap()), tag);
        assert_eq!(fs::read(target).unwrap(), b"old");
        assert!(!f.root.join("From chats").exists());
        assert_eq!(fs::read_dir(&f.trash).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn replacing_a_closed_file_keeps_one_recoverable_copy() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let path = f.root.join("report");
        let contents = vec![b'x'; 100 * 1024];
        fs::write(&path, &contents).unwrap();
        let leases = no_open_writer(&path);
        let saved = f
            .receive("report", Body::from("updated"), None, replace(&path))
            .await
            .unwrap();
        assert!(matches!(saved, Published::Saved(..)));
        let list = f.recent(20).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            fs::read_dir(&f.trash).unwrap().count(),
            if leases { 1 } else { 2 }
        );
        f.restore(restore(list[0]["id"].as_str().unwrap(), Some("old")))
            .unwrap();
        assert_eq!(fs::read(f.root.join("old")).unwrap(), contents);
        assert_eq!(fs::read(path).unwrap(), b"updated");
    }

    #[test]
    fn closed_replacement_only_stages_the_displaced_inode() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let path = f.root.join("report");
        fs::write(&path, "old").unwrap();
        if !no_open_writer(&path) {
            return;
        }
        let from = Part::new(&f, 0o600).unwrap();
        (&from.file).write_all(b"new").unwrap();
        // One trash record can be written. Creating a second record for
        // a full snapshot would exhaust the simulated remaining space.
        NEXT_SYNC.set(Some(|file| {
            NEXT_SYNC.set(Some(|_| Err(io::Error::from_raw_os_error(libc::ENOSPC))));
            file.sync_all()
        }));
        let saved = {
            let _change = CHANGES.write().unwrap();
            f.publish(&from.path, "report", replace(&path), Source::Keep)
        };
        assert!(NEXT_SYNC.take().is_some());
        assert!(matches!(saved.unwrap(), Published::Saved(..)));
        let list = f.recent(20).unwrap();
        assert_eq!(list.len(), 1);
        f.restore(restore(list[0]["id"].as_str().unwrap(), Some("old")))
            .unwrap();
        assert_eq!(fs::read(f.root.join("old")).unwrap(), b"old");
    }

    #[test]
    fn discard_rolls_back_when_the_selected_parent_moves() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        fs::create_dir(f.root.join("Album")).unwrap();
        fs::write(f.root.join("Album/note"), "kept").unwrap();
        NEXT_SYNC.set(Some(|record| {
            let record = fs::read_link(format!("/proc/self/fd/{}", record.as_raw_fd()))?;
            let root = record.ancestors().nth(3).unwrap().join("files");
            fs::rename(root.join("Album"), root.join("Archive"))?;
            fs::create_dir(root.join("Album"))?;
            File::open(record)?.sync_all()
        }));
        assert!(matches!(
            f.discard(at("Album/note")).unwrap(),
            Published::Changed
        ));
        assert_eq!(fs::read(f.root.join("Archive/note")).unwrap(), b"kept");
        assert!(!f.root.join("Album/note").exists());
        assert!(f.recent(20).unwrap().is_empty());
    }

    #[test]
    fn legacy_sync_temporary_names_can_be_restored_and_expire() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let id = format!("{now}-.syncthing.sample.zip.tmp");
        let expired = format!(
            "{}-.syncthing.sample.zip.tmp",
            now - KEEP_TRASH.as_nanos() - 10
        );
        fs::write(f.trash.join(&id), "kept").unwrap();
        fs::write(f.trash.join(&expired), "expired").unwrap();
        f.prune();
        assert!(!f.trash.join(expired).exists());
        let list = f.recent(20).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["path"], "Recovered file");
        f.restore(restore(&id, None)).unwrap();
        assert_eq!(fs::read(f.root.join("Recovered file")).unwrap(), b"kept");
    }

    #[tokio::test]
    async fn replacement_requires_the_current_version_and_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let target = f.root.join("a");
        fs::write(&target, "old").unwrap();
        let stale = replace(&target);
        fs::write(f.root.join("b"), "new").unwrap();
        fs::rename(f.root.join("b"), &target).unwrap();
        let send = |choice| f.receive("a", Body::from("last"), Some(4), choice);
        assert!(matches!(send(stale).await.unwrap(), Published::Taken(_)));
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(f.recent(20).unwrap().is_empty());
        let mut writer = OpenOptions::new().write(true).open(&target).unwrap();
        assert!(matches!(
            send(replace(&target)).await.unwrap(),
            Published::Saved(..)
        ));
        let list = f.recent(20).unwrap();
        assert_eq!(list.len(), 1);
        let id = list[0]["id"].as_str().unwrap();
        writer.set_len(0).unwrap();
        writer.write_all(b"later").unwrap();
        writer.sync_all().unwrap();
        assert!(writer.metadata().unwrap().nlink() > 0);
        let list = f.recent(20).unwrap();
        assert_eq!(list.len(), 2);
        let later = list.iter().find(|i| i["later"] == true).unwrap();
        f.restore(restore(later["id"].as_str().unwrap(), Some("back/later")))
            .unwrap();
        assert_eq!(fs::read(f.root.join("back/later")).unwrap(), b"later");
        assert!(f.restore(restore(id, None)).is_err());
        f.restore(restore(id, Some("back/b"))).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"last");
        assert_eq!(fs::read(f.root.join("back/b")).unwrap(), b"new");
    }

    #[test]
    fn exchanged_sources_and_occupied_rollback_paths() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let from = f.root.join("draft");
        let to = f.root.join("final");
        let other = f.root.join("other");
        fs::write(&from, "draft").unwrap();
        fs::write(&to, "final").unwrap();
        let expected = check(&from).unwrap();
        // Another writer exchanged the name after move_to or discard checked it.
        fs::rename(&from, &other).unwrap();
        fs::create_dir(&from).unwrap();
        let source_dir = Dir::open(f.root()).unwrap();
        let source = Source::Move("draft", &source_dir, &expected);
        assert!(matches!(
            f.publish(&from, "final", replace(&to), source).unwrap(),
            Published::Changed
        ));
        let trash = Dir::open(&f.trash).unwrap();
        assert!(park(&trash, &from, "draft", &expected).unwrap().is_none());
        assert!(from.is_dir());
        assert_eq!(fs::read(&to).unwrap(), b"final");
        assert_eq!(fs::read(&other).unwrap(), b"draft");
        assert!(f.recent(20).unwrap().is_empty());

        let parked = park(&trash, &other, "other", &check(&other).unwrap())
            .unwrap()
            .unwrap();
        fs::write(&other, "new arrival").unwrap();
        drop(parked);
        assert_eq!(fs::read(&other).unwrap(), b"new arrival");
        let list = f.recent(20).unwrap();
        f.restore(restore(list[0]["id"].as_str().unwrap(), Some("saved")))
            .unwrap();
        assert_eq!(fs::read(f.root.join("saved")).unwrap(), b"draft");
    }

    #[test]
    fn moved_parents_do_not_redirect_a_move_or_consume_a_restore() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        fs::create_dir(f.root.join("Album")).unwrap();
        fs::write(f.root.join("Album/note"), "draft").unwrap();
        fs::create_dir(f.root.join("Box")).unwrap();
        let exchange = |new_name: &str| {
            let old = f.root.join("Box");
            let new = f.root.join(new_name);
            DURING_WALK.set(Some(Box::new(move || {
                fs::rename(&old, new).unwrap();
                fs::create_dir(&old).unwrap();
            })));
        };
        let moving = Move {
            from: "Album".into(),
            to: "Box/Album".into(),
            version: None,
        };
        exchange("Archive");
        assert!(matches!(
            f.move_to(moving, Choice::default()).unwrap(),
            Published::Changed
        ));
        assert_eq!(fs::read(f.root.join("Album/note")).unwrap(), b"draft");
        f.discard(at("Album")).unwrap();
        let list = f.recent(20).unwrap();
        let id = list[0]["id"].as_str().unwrap();
        exchange("Another");
        assert!(f.restore(restore(id, Some("Box/Album"))).is_err());
        for folder in ["Archive", "Another", "Box"] {
            assert!(!f.root.join(folder).join("Album").exists());
        }
        f.restore(restore(id, None)).unwrap();
        let parent = Dir::open(&f.root.join("Album")).unwrap();
        let from = parent.path().join("note");
        let meta = check(&from).unwrap();
        let target = f.root.join("final");
        fs::write(&target, "old").unwrap();
        fs::rename(f.root.join("Album"), f.root.join("Moved")).unwrap();
        fs::create_dir(f.root.join("Album")).unwrap();
        let source = Source::Move("Album/note", &parent, &meta);
        assert!(matches!(
            f.publish(&from, "final", replace(&target), source).unwrap(),
            Published::Changed
        ));
        assert_eq!(fs::read(f.root.join("Moved/note")).unwrap(), b"draft");
        assert_eq!(fs::read(target).unwrap(), b"old");
    }

    #[test]
    fn move_retries_stay_in_the_selected_directory() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let from = f.root.join("report");
        let dest = f.root.join("Box");
        fs::write(&from, "draft").unwrap();
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("report"), "old").unwrap();
        let tag = version(&check(&from).unwrap());
        let moving = || Move {
            from: "report".into(),
            to: "Box/report".into(),
            version: Some(tag.clone()),
        };
        let Published::Taken(taken) = f.move_to(moving(), Choice::default()).unwrap() else {
            panic!()
        };
        assert_eq!(taken["directory"], Dir::open(&dest).unwrap().id().unwrap());
        fs::rename(&dest, f.root.join("Archive")).unwrap();
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("report"), "other").unwrap();
        for both in [true, false] {
            let choice = Choice {
                both,
                directory: Some(taken["directory"].as_str().unwrap().into()),
                replace: (!both).then(|| taken["version"].as_str().unwrap().into()),
            };
            assert!(matches!(
                f.move_to(moving(), choice).unwrap(),
                Published::Changed
            ));
            assert_eq!(version(&check(&from).unwrap()), tag);
            assert_eq!(fs::read(dest.join("report")).unwrap(), b"other");
            assert!(!dest.join("report 2").exists());
        }
        assert_eq!(fs::read(f.root.join("Archive/report")).unwrap(), b"old");
    }

    #[test]
    fn rejects_descendants_and_keeps_source_visible_on_a_late_collision() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let from = f.root.join("Album");
        fs::create_dir_all(from.join("summer")).unwrap();
        fs::write(from.join("note"), "draft").unwrap();
        let moving = |to: &str| Move {
            from: "/Album/".into(),
            to: to.into(),
            version: None,
        };
        let tag = version(&check(&from).unwrap());
        DURING_WALK.set(Some(Box::new(|| panic!("must not park a descendant move"))));
        for to in ["Album/child", "/Album//summer/Album"] {
            assert!(matches!(
                f.move_to(moving(to), Choice::default()),
                Err(Error::Bad(_))
            ));
        }
        assert_eq!(tag, version(&check(&from).unwrap()));
        assert!(DURING_WALK.take().is_some());

        fs::create_dir(f.root.join("Box")).unwrap();
        let to = f.root.join("Box/Album");
        let visible = from.clone();
        DURING_WALK.set(Some(Box::new(move || {
            assert_eq!(fs::read(visible.join("note")).unwrap(), b"draft");
            fs::create_dir(to).unwrap();
        })));
        assert!(matches!(
            f.move_to(moving("Box/Album"), Choice::default()).unwrap(),
            Published::Taken(_)
        ));
        assert_eq!(fs::read(from.join("note")).unwrap(), b"draft");
        assert!(f.recent(20).unwrap().is_empty());
    }

    #[test]
    fn late_collision_returns_the_source_version_for_keep_both() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let from = f.root.join("Album");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("note"), "abc").unwrap();
        let moving = |version| Move {
            from: "Album".into(),
            to: "Box".into(),
            version,
        };
        let to = f.root.join("Box");
        DURING_WALK.set(Some(Box::new(move || fs::create_dir(to).unwrap())));
        let Published::Taken(taken) = f.move_to(moving(None), Choice::default()).unwrap() else {
            panic!()
        };
        let tag = taken["sourceVersion"].as_str().unwrap();
        assert_eq!(tag, version(&check(&from).unwrap()));
        let both = Choice {
            both: true,
            ..Choice::default()
        };
        assert!(matches!(
            f.move_to(moving(Some(tag.into())), both).unwrap(),
            Published::Saved(..)
        ));
        assert_eq!(fs::read(f.root.join("Box 2/note")).unwrap(), b"abc");
        assert!(f.recent(20).unwrap().is_empty());
    }

    #[test]
    fn reads_wait_for_rollback_and_report_unknown_names() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        fs::create_dir_all(f.root.join("Album/child")).unwrap();
        fs::write(f.root.join("Album/note"), "abc").unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let reader = f.clone();
        let to = f.root.join("Taken");
        DURING_WALK.set(Some(Box::new(move || {
            let list = reader.clone();
            let raw = reader.clone();
            let listing = std::thread::spawn(move || list.list("Album").unwrap().1.len());
            let size = std::thread::spawn(move || reader.size());
            let open = std::thread::spawn(move || raw.send("Album/note").is_ok());
            send.send((listing, size, open)).unwrap();
            fs::create_dir(to).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        })));
        let moving = Move {
            from: "Album".into(),
            to: "Taken".into(),
            version: None,
        };
        assert!(matches!(
            f.move_to(moving, Choice::default()).unwrap(),
            Published::Taken(_)
        ));
        let (listing, size, open) = receive.try_recv().unwrap();
        assert!(open.join().unwrap());
        assert_eq!(listing.join().unwrap(), 2);
        assert_eq!(size.join().unwrap(), json!({"bytes":3, "incomplete":false}));
        let tag = version(&check(&f.root.join("Album")).unwrap());
        let retry = Move {
            from: "Album".into(),
            to: "Saved".into(),
            version: Some(tag),
        };
        assert!(matches!(
            f.move_to(retry, Choice::default()).unwrap(),
            Published::Saved(..)
        ));
        fs::write(
            f.root.join(std::ffi::OsStr::from_bytes(b"bad\xff")),
            "unknown",
        )
        .unwrap();
        assert_eq!(f.size(), json!({"bytes":3, "incomplete":true}));
    }

    #[tokio::test]
    async fn uploads_require_the_same_folder_at_publication() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let album = f.root.join("Album");
        for action in ["move", "delete", "recreate"] {
            fs::create_dir(&album).unwrap();
            let (tx, rx) = tokio::sync::mpsc::channel::<io::Result<String>>(1);
            let body = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx));
            let receiving = f.receive("Album/owl", body, Some(3), Choice::default());
            tokio::pin!(receiving);
            tokio::select! {
                biased;
                _ = &mut receiving => panic!("no bytes sent yet"),
                _ = std::future::ready(()) => {}
            }
            if action == "move" {
                fs::rename(&album, f.root.join("moved")).unwrap();
            } else {
                f.discard(at("Album")).unwrap();
                if action == "recreate" {
                    fs::create_dir(&album).unwrap();
                }
            }
            tx.send(Ok("owl".into())).await.unwrap();
            drop(tx);
            assert!(matches!(
                receiving.await,
                Ok(Published::Changed) | Err(Error::NotFound)
            ));
            assert_eq!(album.exists(), action == "recreate");
            assert!(!album.join("owl").exists());
            assert!(!f.root.join("moved/owl").exists());
        }
    }

    #[test]
    fn startup_only_removes_abandoned_parts() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let part = Part::new(&f, 0o666).unwrap();
        part.file
            .set_permissions(fs::Permissions::from_mode(0o200))
            .unwrap();
        let abandoned = f.trash.join(format!("upload-{}", "e".repeat(64)));
        create_file(&abandoned, 0o200)
            .unwrap()
            .write_all(b"part")
            .unwrap();
        for n in [16, 64] {
            fs::write(f.trash.join(format!("upload-{}", "a".repeat(n))), "part").unwrap();
        }
        let unknown = f.trash.join("upload-unfinished");
        fs::write(&unknown, "keep").unwrap();
        let link = f.trash.join(format!("upload-{}", "b".repeat(16)));
        symlink(&unknown, &link).unwrap();
        let folder = f.trash.join(format!("upload-{}", "c".repeat(64)));
        fs::create_dir(&folder).unwrap();
        fs::hard_link(&unknown, f.trash.join(format!("upload-{}", "d".repeat(16)))).unwrap();
        for _ in 0..2 {
            clean_parts(&f).unwrap();
            assert!(!abandoned.exists());
        }
        assert_eq!(fs::read_dir(&f.trash).unwrap().count(), 5);
        assert!(part.path.is_file() && link.is_symlink() && folder.is_dir());
        assert_eq!(fs::read(unknown).unwrap(), b"keep");
        assert!(f.recent(20).unwrap().is_empty());
    }

    #[test]
    fn interrupted_recoveries_and_expired_path_only_records() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let recovery = |c: &str| f.trash.join(format!("restore-{}", c.repeat(64)));
        let empty = recovery("a");
        let partial = recovery("b");
        let active = recovery("c");
        let other = recovery("d");
        for path in [&empty, &partial, &active, &other] {
            fs::create_dir(path).unwrap();
        }
        fs::write(partial.join("draft"), "unfinished").unwrap();
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o555)).unwrap();
        symlink(f.root(), other.join("link")).unwrap();
        let lock = Dir::open(&active).unwrap();
        lock.0.try_lock().unwrap();
        clean_parts(&f).unwrap();
        assert!(!empty.exists() && !partial.exists());
        assert!(active.exists() && other.join("link").is_symlink());
        drop(lock);
        clean_parts(&f).unwrap();
        assert!(!active.exists());

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let expired = now - KEEP_TRASH.as_nanos() - 10;
        let bucket = |stamp: u128| f.trash.join(stamp.to_string());
        for stamp in [now, expired, expired + 1] {
            fs::create_dir(bucket(stamp)).unwrap();
            fs::write(bucket(stamp).join("path"), "Album/draft").unwrap();
        }
        fs::write(bucket(expired + 1).join("unknown"), "kept").unwrap();
        for (i, marker, text) in [
            (2, "before", ""),
            (3, "before", "12-34-"),
            (4, "before.tmp", "123"),
            (5, "before", "unrelated"),
        ] {
            let record = bucket(expired + i);
            fs::create_dir(&record).unwrap();
            fs::write(record.join("path"), "draft").unwrap();
            fs::write(record.join("item"), "old").unwrap();
            fs::write(record.join(marker), text).unwrap();
        }
        for _ in 0..2 {
            f.prune();
            for i in 2..=4 {
                assert!(!bucket(expired + i).exists());
            }
            assert_eq!(fs::read(bucket(expired + 5).join("item")).unwrap(), b"old");
        }
        assert!(!bucket(expired).exists());
        assert!(bucket(now).exists());
        assert_eq!(
            fs::read(bucket(expired + 1).join("unknown")).unwrap(),
            b"kept"
        );
    }

    #[test]
    fn older_dav_records_with_raw_or_reserved_paths_are_recoverable_and_expire() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for (i, path) in [b"old\xff.txt".as_slice(), b".stignore"].iter().enumerate() {
            let id = (now + i as u128).to_string();
            let expired = (now - KEEP_TRASH.as_nanos() - 10 + i as u128).to_string();
            for name in [&id, &expired] {
                let bucket = f.trash.join(name);
                fs::create_dir(&bucket).unwrap();
                fs::write(bucket.join("path"), path).unwrap();
                fs::write(bucket.join("item"), "kept").unwrap();
            }
            let restarted = Files::new(dir.path());
            restarted.prune();
            restarted.prune();
            assert!(!f.trash.join(expired).exists());
            let list = restarted.recent(20).unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0]["path"], "Recovered DAV file");
            let to = format!("restored {i}");
            restarted.restore(restore(&id, Some(&to))).unwrap();
            assert_eq!(fs::read(f.root.join(to)).unwrap(), b"kept");
        }
    }

    #[test]
    fn pruning_a_read_only_tree_keeps_the_record_until_the_payload_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let album = f.root.join("Album/Nested");
        fs::create_dir_all(&album).unwrap();
        fs::write(album.join("photo"), "photo").unwrap();
        fs::set_permissions(&album, fs::Permissions::from_mode(0o555)).unwrap();
        f.discard(at("Album")).unwrap();
        let list = f.recent(20).unwrap();
        let record = f.trash.join("1000000000000000000");
        fs::rename(f.trash.join(list[0]["id"].as_str().unwrap()), &record).unwrap();
        let nested = record.join("item/Nested");
        // Simulate an interrupted removal that cannot finish on this pass.
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o000)).unwrap();
        if Dir::open(&nested).is_err() {
            f.prune();
            assert_eq!(fs::read(record.join("path")).unwrap(), b"Album");
            fs::set_permissions(&nested, fs::Permissions::from_mode(0o555)).unwrap();
        }
        assert_eq!(fs::read(nested.join("photo")).unwrap(), b"photo");
        let restarted = Files::new(dir.path());
        restarted.prune();
        restarted.prune();
        assert!(!record.exists());
    }

    #[test]
    fn ordinary_raw_names_survive_moves_and_are_recoverable_after_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let raw = std::ffi::OsStr::from_bytes(b"old\xff.txt");
        fs::create_dir_all(f.root.join("Album/Nested")).unwrap();
        fs::write(f.root.join("Album/Nested").join(raw), "photo").unwrap();
        let moving = Move {
            from: "Album".into(),
            to: "Archive".into(),
            version: None,
        };
        assert!(matches!(
            f.move_to(moving, Choice::default()).unwrap(),
            Published::Saved(..)
        ));
        assert_eq!(
            fs::read(f.root.join("Archive/Nested").join(raw)).unwrap(),
            b"photo"
        );
        f.discard(at("Archive")).unwrap();
        let list = f.recent(20).unwrap();
        let id = list[0]["id"].as_str().unwrap();
        assert!(f.restore(restore(id, None)).unwrap());
        assert_eq!(
            fs::read(f.root.join("Archive/Nested/Recovered item 1")).unwrap(),
            b"photo"
        );
        assert_eq!(
            fs::read(f.trash.join(id).join("item/Nested").join(raw)).unwrap(),
            b"photo"
        );
    }

    #[test]
    fn read_only_rename_and_partial_legacy_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let folder = f.root.join("Album");
        let renamed = f.root.join("Archive");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("note"), "kept").unwrap();
        let mode = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap()
        };
        mode(&folder, 0o555);
        let moving = Move {
            from: "Album".into(),
            to: "Archive".into(),
            version: Some(version(&check(&folder).unwrap())),
        };
        assert!(matches!(
            f.move_to(moving, Choice::default()).unwrap(),
            Published::Saved(..)
        ));
        assert_eq!(fs::read(renamed.join("note")).unwrap(), b"kept");
        assert!(renamed.metadata().unwrap().permissions().readonly());
        mode(&renamed, 0o700);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let id = format!("{now}-Album");
        let old = f.trash.join(&id);
        let locked = old.join("locked");
        let readable = old.join("readable");
        fs::create_dir_all(&locked).unwrap();
        fs::write(locked.join("note"), "original").unwrap();
        fs::write(old.join("closed"), "unreadable").unwrap();
        fs::rename(&renamed, &readable).unwrap();
        symlink("readable", old.join("shortcut")).unwrap();
        mode(&readable, 0o555);
        mode(&locked, 0);
        mode(&old.join("closed"), 0);
        assert!(f.restore(restore(&id, None)).unwrap());
        assert_eq!(fs::read(folder.join("readable/note")).unwrap(), b"kept");
        assert_eq!(
            folder.join("readable").metadata().unwrap().mode() & 0o777,
            0o555
        );
        assert!(!folder.join("shortcut").is_symlink());
        if Dir::open(&locked).is_err() {
            assert!(!folder.join("locked").exists());
            assert!(!folder.join("closed").exists());
        }
        mode(&locked, 0o700);
        mode(&old.join("closed"), 0o600);
        assert_eq!(fs::read(locked.join("note")).unwrap(), b"original");
        assert_eq!(fs::read(old.join("closed")).unwrap(), b"unreadable");
        assert_eq!(f.recent(20).unwrap().len(), 1);
        mode(&readable, 0o700);
        mode(&folder.join("readable"), 0o700);
    }

    #[test]
    fn recovery_stops_before_an_unusable_directory() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let id = format!("{now}-Album");
        let original = f.trash.join(&id);
        let last = "d/".repeat(usize::from(TREE_DEPTH - 1));
        fs::create_dir_all(original.join(&last).join("extra")).unwrap();
        fs::write(original.join(&last).join("last"), "saved").unwrap();
        fs::write(original.join(&last).join("extra/deeper"), "kept").unwrap();
        assert!(f.restore(restore(&id, None)).unwrap());
        let saved = f.root.join("Album").join(&last);
        assert_eq!(fs::read(saved.join("last")).unwrap(), b"saved");
        assert!(!saved.join("extra").exists());
        assert!(matches!(
            f.discard(at("Album")).unwrap(),
            Published::Saved(..)
        ));
        let interrupted = f.trash.join(format!("restore-{}", "b".repeat(64)));
        fs::create_dir_all(interrupted.join(&last).join("extra")).unwrap();
        for _ in 0..2 {
            clean_parts(&f).unwrap();
            f.prune();
            assert!(!interrupted.exists());
            assert_eq!(
                fs::read(original.join(&last).join("extra/deeper")).unwrap(),
                b"kept"
            );
        }
    }

    #[test]
    fn moves_do_not_overwrite_or_lose_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let from = f.root.join("a");
        let to = f.root.join("b");
        fs::write(&from, "source").unwrap();
        fs::write(&to, "destination").unwrap();
        let moving = || Move {
            from: "a".into(),
            to: "b".into(),
            version: None,
        };
        assert!(matches!(
            f.move_to(moving(), Choice::default()).unwrap(),
            Published::Taken(_)
        ));
        assert_eq!(fs::read(&from).unwrap(), b"source");
        assert_eq!(fs::read(&to).unwrap(), b"destination");
        let mut stale = moving();
        stale.version = Some(version(&from.metadata().unwrap()));
        fs::write(&from, "updated source").unwrap();
        assert!(matches!(
            f.move_to(stale, replace(&to)).unwrap(),
            Published::Changed
        ));
        assert_eq!(fs::read(&from).unwrap(), b"updated source");

        f.move_to(moving(), replace(&to)).unwrap();
        assert_eq!(fs::read(to).unwrap(), b"updated source");
        assert_eq!(f.recent(20).unwrap()[0]["path"], "b");
    }

    #[tokio::test]
    async fn a_whole_folder_and_long_names_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let name = format!("{}abc.md", "🌿".repeat(62));
        let path = format!("top/{name}");
        let doc = format!("{path}/inner/doc");
        f.keep(&doc, Body::from("text"), 4).await.unwrap();
        f.discard(at(&path)).unwrap();
        let items = f.recent(20).unwrap();
        assert_eq!(items[0]["path"], path);
        assert_eq!(items[0]["folder"], true);
        let id = items[0]["id"].as_str().unwrap();
        f.restore(restore(id, None)).unwrap();
        assert_eq!(fs::read(f.root.join(doc)).unwrap(), b"text");
        let second = f.keep(&path, Body::empty(), 0).await.unwrap();
        assert!(second.ends_with(" 2.md"));
        assert!(f.recent(20).unwrap().is_empty());
    }

    #[tokio::test]
    async fn numbered_paths_remain_usable_and_deep_files_count() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let path = format!(
            "{}{}abc.txt",
            ("a".repeat(124) + "/").repeat(32),
            "🌿".repeat(22)
        );
        assert_eq!(path.len(), 4095);
        f.keep(&path, Body::from("a"), 1).await.unwrap();
        let second = f.keep(&path, Body::from("b"), 1).await.unwrap();
        assert!(second.len() <= 4095 && second.ends_with(" 2.txt"));
        assert!(f.send(&second).is_ok());
        f.discard(at(&second)).unwrap();
        let deep = format!("{}leaf", "b/".repeat(33));
        f.keep(&deep, Body::from("all"), 3).await.unwrap();
        let mut incomplete = false;
        assert_eq!(total(f.root(), 0, &mut incomplete), 4);
        assert!(!incomplete);
    }

    #[tokio::test]
    async fn moving_or_restoring_budgets_the_longest_descendant() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let name = "🌿".repeat(4);
        let tail = ("x".repeat(127) + "/").repeat(30) + &"y".repeat(17);
        let source = format!("{name}/{tail}");
        f.keep(&source, Body::from("a"), 1).await.unwrap();
        let long = "z".repeat(250);
        let fits = "q".repeat(220);
        assert_eq!(format!("{fits}/{source}").len(), 4095);
        fs::create_dir(f.root.join(&long)).unwrap();
        let moving = |parent: &str| Move {
            from: name.clone(),
            to: format!("{parent}/{name}"),
            version: None,
        };
        assert!(f.move_to(moving(&long), Choice::default()).is_err());
        assert!(f.send(&source).is_ok());
        f.discard(at(&name)).unwrap();
        let list = f.recent(20).unwrap();
        let id = list[0]["id"].as_str().unwrap();
        assert!(f.restore(restore(id, Some(&moving(&long).to))).is_err());
        f.restore(restore(id, None)).unwrap();
        fs::create_dir_all(f.root.join(&fits).join(&name)).unwrap();
        let both = Choice {
            both: true,
            ..Choice::default()
        };
        let Published::Saved(saved, _) = f.move_to(moving(&fits), both).unwrap() else {
            panic!()
        };
        assert!(saved.ends_with(" 2"));
        assert!(f.send(&format!("{saved}/{tail}")).is_ok());
    }

    #[test]
    fn late_reserved_children_roll_back_and_legacy_contents_can_be_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let album = f.root.join("Album");
        let summer = album.join("summer");
        fs::create_dir_all(&summer).unwrap();
        fs::write(summer.join("owl.txt"), "owl").unwrap();
        let mut selected = at("Album");
        selected.version = Some(version(&check(&album).unwrap()));
        fs::write(summer.join(".syncthing.owl.txt.tmp"), "part").unwrap();
        assert!(f.discard(selected).is_err());
        assert!(f.recent(20).unwrap().is_empty());
        assert_eq!(fs::read(summer.join("owl.txt")).unwrap(), b"owl");

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let id = format!("{now}-Album");
        let old = f.trash.join(&id);
        fs::rename(&album, &old).unwrap();
        symlink(f.root(), old.join("link")).unwrap();
        fs::write(old.join("Recovered item 1"), "existing").unwrap();
        let raw = old.join(std::ffi::OsStr::from_bytes(b"bad\xff"));
        fs::write(&raw, "raw").unwrap();
        assert!(f.restore(restore(&id, None)).unwrap());
        assert_eq!(fs::read(summer.join("owl.txt")).unwrap(), b"owl");
        assert!(!summer.join(".syncthing.owl.txt.tmp").exists());
        assert!(!album.join("link").is_symlink());
        assert_eq!(
            fs::read(album.join("Recovered item 1")).unwrap(),
            b"existing"
        );
        assert_eq!(fs::read(album.join("Recovered item 2")).unwrap(), b"raw");
        assert_eq!(fs::read(raw).unwrap(), b"raw");
        assert!(f.restore(restore(&id, None)).is_err());
        assert_eq!(f.recent(20).unwrap().len(), 1);
    }

    #[test]
    fn only_dated_trash_is_restorable() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let old = format!("{now}-old-name");
        let link = format!("{now}-link");
        fs::write(f.trash.join(&old), "kept").unwrap();
        symlink(f.root(), f.trash.join(&link)).unwrap();
        fs::write(f.trash.join("upload-unfinished"), "part").unwrap();
        let past = now - KEEP_TRASH.as_nanos() - 1;
        let expired = f.trash.join(format!("{past}-expired"));
        fs::write(&expired, "expired").unwrap();
        let unknown = f.trash.join(past.to_string());
        fs::create_dir(&unknown).unwrap();
        fs::write(unknown.join("unexpected"), "keep").unwrap();
        f.prune();
        assert!(!expired.exists());
        assert!(unknown.join("unexpected").exists());
        assert_eq!(f.recent(20).unwrap().len(), 1);
        for id in [
            "upload-unfinished",
            &link,
            "../files",
            &format!("{now}-x/y"),
        ] {
            assert!(f.restore(restore(id, Some("copy"))).is_err());
        }
        symlink(dir.path(), f.root.join("out")).unwrap();
        for bad in [
            "../other",
            "/other",
            "out/doc",
            ".stversions/hidden",
            ".stignore",
            "",
        ] {
            assert!(f.restore(restore(&old, Some(bad))).is_err());
        }
        assert!(!dir.path().join("doc").exists());
        f.restore(restore(&old, None)).unwrap();
        assert_eq!(fs::read(f.root.join("old-name")).unwrap(), b"kept");
        let folder = format!("{now}-album");
        fs::create_dir(f.trash.join(&folder)).unwrap();
        symlink(dir.path(), f.trash.join(&folder).join("nested")).unwrap();
        assert!(f.restore(restore(&folder, None)).is_err());
        assert!(!f.root.join("album").exists());
    }
}
