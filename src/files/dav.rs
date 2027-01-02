//! Keep DAV's normal conditionals, locks and streaming writer. Only PUT and
//! PATCH get a private file, and only the completed request can publish it.
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use dav_server::davpath::DavPath;
use dav_server::fs::{
    DavDirEntry, DavFile, DavFileSystem, DavMetaData, FsError, FsFuture, FsResult, FsStream,
    OpenOptions as DavOptions, ReadDirMeta,
};
use dav_server::{DavConfig, DavHandler, localfs::LocalFs};
use tokio::sync::RwLock;
use tokio_stream::StreamExt;

use super::{
    CHANGES, Dir, Files, Part, clear_record, copy_file, park, rename, rename_new,
    same_after_rename, version,
};

// A streamed PROPFIND must never see a name temporarily parked by Files.
// LocalFs can also change several names during a single MOVE, COPY or DELETE.
// Never hold this while receiving the contents of a PUT or PATCH.
pub(super) static MUTATIONS: RwLock<()> = RwLock::const_new(());

const REQUEST_LIMIT: Duration = Duration::from_secs(30);

#[cfg(test)]
#[derive(Clone, Copy)]
struct ResponseLimit(Duration);

fn timed_out() -> Response {
    StatusCode::REQUEST_TIMEOUT.into_response()
}

// dav-server reads up to 64 KiB before dispatching these methods. Read the
// network body before locking so a slow request can't block local work.
async fn buffered(req: Request) -> Result<Request, StatusCode> {
    let (parts, body) = req.into_parts();
    let mut stream = body.into_data_stream();
    let mut data = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| StatusCode::BAD_REQUEST)?;
        if data.len() + chunk.len() > 65536 {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(Request::from_parts(parts, Body::from(data)))
}

// Recursive mutations can run inside the response stream. Keep polling
// local work after the client disconnects or stops accepting output.
fn multistatus(
    body: Body,
    guard: impl Send + 'static,
    limit: std::time::Duration,
    read_until: Option<tokio::time::Instant>,
) -> Body {
    use tokio::sync::{mpsc, oneshot};
    let (send, receive) = mpsc::channel(4);
    let (done, finished) = oneshot::channel();
    tokio::spawn(async move {
        let _held = guard;
        let mut stream = body.into_data_stream();
        let forward = async {
            let mut remaining = limit;
            loop {
                let chunk = if read_until.is_some() {
                    tokio::select! {
                        _ = send.closed() => return false,
                        chunk = stream.next() => chunk,
                    }
                } else {
                    stream.next().await
                };
                let Some(chunk) = chunk else { return true };
                let chunk = match send.try_send(chunk) {
                    Ok(()) => continue,
                    Err(mpsc::error::TrySendError::Closed(_)) => return false,
                    Err(mpsc::error::TrySendError::Full(chunk)) => chunk,
                };
                // Charge only time waiting for the client, never local work.
                let waiting = tokio::time::Instant::now();
                if !matches!(
                    tokio::time::timeout(remaining, send.send(chunk)).await,
                    Ok(Ok(()))
                ) {
                    return false;
                }
                remaining = remaining.saturating_sub(waiting.elapsed());
            }
        };
        let complete = match read_until {
            Some(deadline) => tokio::time::timeout_at(deadline, forward)
                .await
                .unwrap_or(false),
            None => forward.await,
        };
        let _ = done.send(complete);
        drop(send);
        if !complete && read_until.is_none() {
            while stream.next().await.is_some() {}
        }
    });
    let end = tokio_stream::once(finished)
        .then(|done| async move {
            (!matches!(done.await, Ok(true))).then(|| {
                Err(axum::Error::new(io::Error::new(
                    ErrorKind::TimedOut,
                    "DAV multistatus response timed out",
                )))
            })
        })
        .filter_map(|error| error);
    Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receive).chain(end))
}

enum Commit {
    Saved,
    Uncertain,
}

pub(super) async fn handle(dav: DavHandler, files: Files, req: Request) -> Response {
    let limit = REQUEST_LIMIT;
    #[cfg(test)]
    let limit = req
        .extensions()
        .get::<std::time::Duration>()
        .copied()
        .unwrap_or(limit);

    let response_limit = limit;
    #[cfg(test)]
    let response_limit = req
        .extensions()
        .get::<ResponseLimit>()
        .map_or(response_limit, |limit| limit.0);

    if !matches!(*req.method(), Method::PUT | Method::PATCH) {
        use tokio::time::{Instant, timeout_at};
        let deadline = Instant::now() + limit;
        if matches!(
            req.method().as_str(),
            "GET" | "HEAD" | "OPTIONS" | "PROPFIND"
        ) {
            let read = async {
                let guard = if req.method() == Method::OPTIONS {
                    None
                } else {
                    Some(MUTATIONS.read().await)
                };
                let response = dav.handle(req).await.map(Body::new);
                if response.status() == StatusCode::MULTI_STATUS {
                    response.map(|body| multistatus(body, guard, response_limit, Some(deadline)))
                } else {
                    response
                }
            };
            return timeout_at(deadline, read)
                .await
                .unwrap_or_else(|_| timed_out());
        }
        let req = match timeout_at(deadline, buffered(req)).await {
            Ok(Ok(req)) => req,
            Ok(Err(status)) => return status.into_response(),
            Err(_) => return timed_out(),
        };
        let Ok(guard) = timeout_at(deadline, MUTATIONS.write()).await else {
            return timed_out();
        };
        // Dropping the HTTP future must not cancel an active local mutation.
        return tokio::spawn(async move {
            let response = dav.handle(req).await.map(Body::new);
            if response.status() == StatusCode::MULTI_STATUS {
                response.map(|body| multistatus(body, guard, response_limit, None))
            } else {
                response
            }
        })
        .await
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let conditional = ["if", "if-match", "if-none-match", "if-unmodified-since"]
        .iter()
        .any(|key| req.headers().contains_key(*key));
    let upload = Upload {
        live: LocalFs::new(files.root(), false, false, false),
        files,
        target: Arc::default(),
        limit,
        lock_timed_out: Arc::default(),
    };
    let config = DavConfig::new().filesystem(Box::new(upload.clone()));
    let response = dav.handle_with(config, req).await.map(Body::new);
    if upload.lock_timed_out.load(Ordering::Relaxed) {
        return timed_out();
    }
    // handle_put flushes and drops its DavFile *before* validating the length.
    if !response.status().is_success() {
        return response;
    }
    let sync = File::sync_all;
    #[cfg(test)]
    let sync = super::tests::NEXT_SYNC.take().unwrap_or(sync);
    let sync_part = File::sync_all;
    #[cfg(test)]
    let sync_part = tests::NEXT_PART_SYNC.take().unwrap_or(sync_part);
    let prepared = upload.clone();
    let result = tokio::task::spawn_blocking(move || prepared.target()?.prepare(sync_part)).await;
    let published = match result {
        Ok(Ok(new)) => commit_upload(upload, sync, new, limit).await,
        Ok(Err(error)) => Some(Ok(Err(error))),
        Err(error) => Some(Err(error)),
    };
    let Some(published) = published else {
        return timed_out();
    };
    match published {
        Ok(Ok(Commit::Saved)) => response,
        Ok(Ok(Commit::Uncertain)) => (
            StatusCode::CONFLICT,
            "The save may have completed. Read the file before retrying.",
        )
            .into_response(),
        Ok(Err(FsError::Exists | FsError::NotFound)) if conditional => {
            StatusCode::PRECONDITION_FAILED.into_response()
        }
        Ok(Err(FsError::Exists | FsError::NotFound)) => StatusCode::CONFLICT.into_response(),
        Ok(Err(FsError::InsufficientStorage)) => StatusCode::INSUFFICIENT_STORAGE.into_response(),
        Ok(Err(FsError::Forbidden)) => StatusCode::FORBIDDEN.into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn commit_upload(
    upload: Upload,
    sync: fn(&File) -> io::Result<()>,
    new: Metadata,
    limit: Duration,
) -> Option<Result<FsResult<Commit>, tokio::task::JoinError>> {
    use std::sync::TryLockError;
    use tokio::{
        sync::oneshot,
        time::{Instant, timeout_at},
    };

    let changes = &CHANGES;
    #[cfg(test)]
    let (changes, limit) = tests::PUBLISH_WAIT.take().unwrap_or((changes, limit));
    let deadline = Instant::now() + limit;
    let dav = timeout_at(deadline, MUTATIONS.write()).await.ok()?;
    let (ready, acquired) = oneshot::channel();
    let (commit, proceed) = oneshot::channel();
    // CHANGES is a synchronous lock. Keep its guard on the blocking thread,
    // and only hand off the DAV guard once both locks are ready. A timeout or
    // disconnect before that handoff drops the sender and cancels publication.
    let worker = tokio::task::spawn_blocking(move || {
        let changes = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if ready.is_closed() || remaining.is_zero() {
                return None;
            }
            match changes.try_write() {
                Ok(changes) => break changes,
                Err(TryLockError::Poisoned(_)) => return Some(Err(FsError::GeneralFailure)),
                Err(TryLockError::WouldBlock) => {
                    std::thread::sleep(remaining.min(Duration::from_millis(10)));
                }
            }
        };
        ready.send(()).ok()?;
        let _dav = proceed.blocking_recv().ok()?;
        Some(
            upload
                .target()
                .and_then(|target| target.publish(&upload.files, sync, &new, changes)),
        )
    });
    match timeout_at(deadline, acquired).await {
        Ok(Ok(())) if Instant::now() < deadline => commit.send(dav).ok()?,
        Ok(Err(_)) => {}
        _ => return None,
    }
    worker.await.transpose()
}

#[derive(Clone)]
struct Upload {
    live: Box<LocalFs>,
    files: Files,
    target: Arc<OnceLock<FsResult<Target>>>,
    limit: Duration,
    lock_timed_out: Arc<AtomicBool>,
}

struct Target {
    requested: PathBuf,
    dir: Dir,
    to: PathBuf,
    old: Option<Metadata>,
    part: OnceLock<Part>,
}

// LocalFs follows links. Pin the actual destination directory and replace
// the target of an existing link, never the link itself.
fn destination(root: &Path, path: &Path) -> FsResult<(Dir, PathBuf)> {
    let resolved;
    let path = if path.is_symlink() {
        resolved = path.canonicalize()?;
        &resolved
    } else {
        path
    };
    let parent = path.parent().ok_or(FsError::Forbidden)?;
    let dir = Dir(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY)
        .open(parent)?);
    // A replacement may move the old name to our private recovery area.
    // Only accept links within Files. Check the directory actually opened.
    if !dir.path().canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(FsError::Forbidden);
    }
    let to = dir.path().join(path.file_name().ok_or(FsError::Forbidden)?);
    Ok((dir, to))
}

impl Target {
    fn select(root: &Path, path: &DavPath) -> FsResult<Self> {
        // Keep DAV's decoded OS names, including non-UTF-8 names.
        let path = path.as_rel_ospath();
        if path.file_name().is_none() {
            return Err(FsError::Forbidden);
        }
        let requested = root.join(path);
        let (dir, to) = destination(root, &requested)?;
        let old = match to.symlink_metadata() {
            Ok(m) if m.is_file() => Some(m),
            Ok(_) => return Err(FsError::Forbidden),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            requested,
            dir,
            to,
            old,
            part: OnceLock::new(),
        })
    }

    fn stage(&self, files: &Files, options: &DavOptions) -> FsResult<()> {
        if let Some(old) = &self.old {
            if options.create_new {
                return Err(FsError::Exists);
            }
            // An atomic replacement cannot update the other names. Leave
            // every alias intact instead of silently splitting a hard link.
            if old.nlink() != 1 {
                return Err(FsError::Forbidden);
            }
            // Replacing a directory entry must still require write access to
            // the file itself. Never open the original with O_TRUNC.
            let file = OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&self.to)?;
            if version(&file.metadata()?) != version(old) {
                return Err(FsError::Exists);
            }
        } else if !options.create && !options.create_new {
            return Err(FsError::NotFound);
        }
        let mut part = Part::new(files, 0o600).map_err(|_| FsError::GeneralFailure)?;
        // Only ranged PUT and PATCH need the bytes outside the written range.
        if !options.truncate
            && let Some(old) = &self.old
            && !copy_file(&self.to, old, &mut part.file).map_err(|_| FsError::GeneralFailure)?
        {
            return Err(FsError::Exists);
        }
        self.part.set(part).map_err(|_| FsError::GeneralFailure)
    }

    fn prepare(&self, sync: fn(&File) -> io::Result<()>) -> FsResult<Metadata> {
        let part = self.part.get().ok_or(FsError::GeneralFailure)?;
        let new = part.file.metadata()?;
        // LocalFs reopens the private name. It must still be our locked file.
        if !part
            .path
            .symlink_metadata()
            .is_ok_and(|m| version(&m) == version(&new))
        {
            return Err(FsError::GeneralFailure);
        }
        if let Some(old) = &self.old {
            if (old.uid(), old.gid()) != (new.uid(), new.gid()) {
                fchown(&part.file, Some(old.uid()), Some(old.gid()))?;
            }
            if old.mode() & 0o777 != new.mode() & 0o777 {
                part.file
                    .set_permissions(fs::Permissions::from_mode(old.mode() & 0o777))?;
            }
        }
        let prepared = part.file.metadata()?;
        sync(&part.file)?;
        Ok(prepared)
    }

    fn publish(
        &self,
        files: &Files,
        sync: fn(&File) -> io::Result<()>,
        new: &Metadata,
        changes: std::sync::RwLockWriteGuard<'_, ()>,
    ) -> FsResult<Commit> {
        let part = self.part.get().ok_or(FsError::GeneralFailure)?;
        if !part
            .path
            .symlink_metadata()
            .is_ok_and(|m| version(&m) == version(new))
        {
            return Err(FsError::GeneralFailure);
        }
        if let Some(old) = &self.old {
            return self.replace(files, part, old, new, sync);
        }
        self.check_destination(files.root())?;
        rename_new(&part.path, &self.to)?;
        drop(changes);
        Ok(
            if sync(&self.dir.0).is_ok()
                && self.check_destination(files.root()).is_ok()
                && self
                    .to
                    .symlink_metadata()
                    .is_ok_and(|m| same_after_rename(new, &m))
            {
                Commit::Saved
            } else {
                Commit::Uncertain
            },
        )
    }

    fn check_destination(&self, root: &Path) -> FsResult<()> {
        let (current, to) = destination(root, &self.requested)?;
        let id = |dir: &Dir| dir.id().map_err(|_| FsError::GeneralFailure);
        if to.file_name() != self.to.file_name() || id(&current)? != id(&self.dir)? {
            return Err(FsError::Exists);
        }
        Ok(())
    }

    fn replace(
        &self,
        files: &Files,
        part: &Part,
        old: &Metadata,
        new: &Metadata,
        sync: fn(&File) -> io::Result<()>,
    ) -> FsResult<Commit> {
        // After exchange the private name may belong to a competing writer.
        // Put it beyond Part::drop and startup cleanup *before* that can happen.
        let path = self
            .requested
            .strip_prefix(files.root())
            .map_err(|_| FsError::Forbidden)?;
        let pending = park(&part.trash, &part.path, path, new)
            .map_err(|_| FsError::GeneralFailure)?
            .ok_or(FsError::Exists)?;
        let item = pending.item();
        self.check_destination(files.root())?;
        if version(&self.to.symlink_metadata()?) != version(old) {
            return Err(FsError::Exists);
        }
        #[cfg(test)]
        if let Some(action) = tests::BEFORE_EXCHANGE.take() {
            action();
        }
        rename(&item, &self.to, libc::RENAME_EXCHANGE)?;
        let bucket = pending.bucket.clone();
        pending.keep();
        #[cfg(test)]
        if let Some(action) = tests::AFTER_EXCHANGE.take() {
            action();
        }
        let matches = |path: &Path, expected: &Metadata| {
            path.symlink_metadata().is_ok_and(|m| {
                same_after_rename(expected, &m)
                    && m.nlink() == 1
                    && (m.uid(), m.gid(), m.mode())
                        == (expected.uid(), expected.gid(), expected.mode())
            })
        };
        let discard = || {
            if fs::remove_file(&item).is_ok() {
                clear_record(&bucket);
            }
        };
        let failure = if !matches(&item, old) {
            // Restore the competing save if ours is still there.
            FsError::Exists
        } else if let Err(e) = sync(&self.dir.0) {
            if !matches(&item, old) {
                return Ok(Commit::Uncertain);
            }
            e.into()
        } else if self.check_destination(files.root()).is_err() {
            FsError::Exists
        } else if !matches(&self.to, new) {
            return Ok(Commit::Uncertain);
        } else {
            // A cleanup error cannot undo a committed append. Leave any
            // changed or undeletable original in Recently deleted.
            if super::no_open_writer(&item) && matches(&item, old) {
                discard();
            }
            return Ok(Commit::Saved);
        };

        // Never invite a blind retry of a possibly committed append.
        // Recheck both names after rollback. An outside rename may have
        // arrived even during the exchange back.
        let Ok(displaced) = item.symlink_metadata() else {
            return Ok(Commit::Uncertain);
        };
        if !matches(&self.to, new)
            || rename(&item, &self.to, libc::RENAME_EXCHANGE).is_err()
            || self.dir.0.sync_all().is_err()
            || !matches(&self.to, &displaced)
            || !matches(&item, new)
        {
            return Ok(Commit::Uncertain);
        }
        discard();
        Err(failure)
    }
}

impl Upload {
    async fn read_lock(&self) -> FsResult<tokio::sync::RwLockReadGuard<'static, ()>> {
        // dav-server may interpret a failed metadata lookup as a missing
        // target. Remember a timeout so open cannot then stage a new file.
        if self.lock_timed_out.load(Ordering::Relaxed) {
            return Err(FsError::GeneralFailure);
        }
        tokio::time::timeout(self.limit, MUTATIONS.read())
            .await
            .map_err(|_| {
                self.lock_timed_out.store(true, Ordering::Relaxed);
                FsError::GeneralFailure
            })
    }

    fn target(&self) -> FsResult<&Target> {
        self.target
            .get()
            .ok_or(FsError::GeneralFailure)?
            .as_ref()
            .map_err(|e| *e)
    }

    fn staged(&self) -> FsResult<Box<LocalFs>> {
        let part = self.target()?.part.get().ok_or(FsError::GeneralFailure)?;
        Ok(LocalFs::new_file(&part.path, false))
    }
}

impl DavFileSystem for Upload {
    fn metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        Box::pin(async move {
            let _reading = self.read_lock().await?;
            // The first lookup is the target used for preconditions. A DAV
            // If header may then look up other resources before open.
            if self.target.get().is_none() {
                let root = self.files.root.clone();
                let name = path.clone();
                let target = tokio::task::spawn_blocking(move || Target::select(&root, &name))
                    .await
                    .map_err(|_| FsError::GeneralFailure)?;
                let meta = self.live.metadata(path).await;
                let target = target.and_then(|t| match &meta {
                    Ok(_) if t.old.is_some() => Ok(t),
                    Err(FsError::NotFound) if t.old.is_none() => Ok(t),
                    Err(e) => Err(*e),
                    _ => Err(FsError::Exists),
                });
                self.target
                    .set(target)
                    .map_err(|_| FsError::GeneralFailure)?;
                return meta;
            }
            if let Ok(staged) = self.staged() {
                return staged.metadata(path).await;
            }
            self.live.metadata(path).await
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a DavPath,
        mut options: DavOptions,
    ) -> FsFuture<'a, Box<dyn DavFile>> {
        Box::pin(async move {
            let upload = self.clone();
            let opts = options.clone();
            let reading = self.read_lock().await?;
            tokio::task::spawn_blocking(move || {
                let _reading = reading;
                upload.target()?.stage(&upload.files, &opts)
            })
            .await
            .map_err(|_| FsError::GeneralFailure)??;
            // Existence checks concern the destination. Part already exists.
            options.create = false;
            options.create_new = false;
            self.staged()?.open(path, options).await
        })
    }

    fn set_modified<'a>(&'a self, path: &'a DavPath, time: SystemTime) -> FsFuture<'a, ()> {
        Box::pin(async move { self.staged()?.set_modified(path, time).await })
    }

    fn set_created<'a>(&'a self, path: &'a DavPath, time: SystemTime) -> FsFuture<'a, ()> {
        Box::pin(async move { self.staged()?.set_created(path, time).await })
    }

    fn symlink_metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        self.live.symlink_metadata(path)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a DavPath,
        meta: ReadDirMeta,
    ) -> FsFuture<'a, FsStream<Box<dyn DavDirEntry>>> {
        self.live.read_dir(path, meta)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::{fs, io, path::Path, time::Duration};

    use axum::Router;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use tokio::sync::mpsc;
    use tokio_stream::wrappers::ReceiverStream;
    use tower::ServiceExt;

    use crate::files::{self, Files};

    type SyncFile = fn(&fs::File) -> io::Result<()>;

    type Wait = (&'static std::sync::RwLock<()>, Duration);
    thread_local! {
        pub(super) static PUBLISH_WAIT: std::cell::Cell<Option<Wait>> = const { std::cell::Cell::new(None) };
        pub(super) static NEXT_PART_SYNC: std::cell::Cell<Option<SyncFile>> = const { std::cell::Cell::new(None) };
        pub(super) static BEFORE_EXCHANGE: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
        pub(super) static AFTER_EXCHANGE: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    }

    fn app(dir: &Path) -> Router {
        files::routes(dir).with_state(crate::store::open(Path::new(":memory:"), &[]).unwrap())
    }

    async fn send(
        app: &Router,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: impl Into<Body>,
    ) -> Response {
        let mut req = Request::builder().method(method).uri(uri);
        for &(name, value) in headers {
            req = req.header(name, value);
        }
        app.clone()
            .oneshot(req.body(body.into()).unwrap())
            .await
            .unwrap()
    }

    const PATCH: &[(&str, &str)] = &[
        ("Content-Type", "application/x-sabredav-partialupdate"),
        ("X-Update-Range", "bytes=1-3"),
        ("Content-Length", "3"),
    ];

    #[tokio::test]
    async fn a_failed_append_can_be_retried_after_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let files = Files::new(dir.path());
        let path = files.root().join("note");
        fs::write(&path, "a").unwrap();
        let append = &[
            PATCH[0],
            ("X-Update-Range", "append"),
            ("Content-Length", "1"),
        ];
        files::tests::NEXT_SYNC.set(Some(|_| Err(io::Error::other("sync failed"))));
        let failed = send(&app, "PATCH", "/dav/note", append, "b").await;
        assert!(failed.status().is_server_error());
        assert_eq!(fs::read(&path).unwrap(), b"a");
        assert_eq!(
            send(&app, "PATCH", "/dav/note", append, "b").await.status(),
            204
        );
        assert_eq!(fs::read(&path).unwrap(), b"ab");
        assert!(files.recent(20).unwrap().is_empty());

        // A later save prevents rollback. Report the uncertainty and leave
        // the displaced file available for recovery.
        files::tests::NEXT_SYNC.set(Some(|dir| {
            use std::os::fd::AsRawFd;
            fs::write(format!("/proc/self/fd/{}/note", dir.as_raw_fd()), "later")?;
            Err(io::Error::other("sync failed"))
        }));
        let failed = send(&app, "PATCH", "/dav/note", append, "c").await;
        assert_eq!(failed.status(), 409);
        let body = to_bytes(failed.into_body(), 1024).await.unwrap();
        assert!(
            std::str::from_utf8(&body)
                .unwrap()
                .contains("before retrying")
        );
        assert_eq!(fs::read(&path).unwrap(), b"later");
        let list = files.recent(20).unwrap();
        files
            .restore(files::Restore {
                id: list[0]["id"].as_str().unwrap().into(),
                to: Some("previous".into()),
            })
            .unwrap();
        assert_eq!(fs::read(files.root().join("previous")).unwrap(), b"ab");
    }

    #[tokio::test]
    async fn propfind_and_sync_root_keep_a_folder_visible_during_failed_validation() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let files = Files::new(dir.path());
        let folder = files.root().join("Album");
        fs::create_dir_all(folder.join("summer")).unwrap();
        fs::write(folder.join("summer/.syncthing.note.tmp"), "part").unwrap();
        let (parked, wait) = tokio::sync::oneshot::channel();
        let (resume, next) = std::sync::mpsc::channel();
        let moving = tokio::spawn(files::change(move || {
            files::tests::DURING_WALK.set(Some(Box::new(move || {
                parked.send(()).unwrap();
                next.recv_timeout(Duration::from_secs(5)).unwrap();
            })));
            let request = files::Move {
                from: "Album".into(),
                to: "Archive".into(),
                version: None,
            };
            files.move_to(request, files::Choice::default())
        }));
        wait.await.unwrap();
        assert!(folder.join("summer/.syncthing.note.tmp").exists());
        let request = send(&app, "PROPFIND", "/dav/", &[("Depth", "1")], "");
        tokio::pin!(request);
        tokio::select! {
            biased;
            _ = &mut request => panic!("the move is still validating"),
            _ = std::future::ready(()) => {}
        }
        resume.send(()).unwrap();
        assert!(moving.await.unwrap().is_err());
        let listing = request.await;
        assert_eq!(listing.status(), 207);
        let body = to_bytes(listing.into_body(), 64 * 1024).await.unwrap();
        assert!(std::str::from_utf8(&body).unwrap().contains("/Album/"));
    }

    #[tokio::test]
    async fn an_unread_listing_releases_the_mutation_lock() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let files = Files::new(dir.path());
        for i in 0..50 {
            fs::write(files.root().join(format!("note {i}")), "sample").unwrap();
        }
        let request = Request::builder()
            .method("PROPFIND")
            .uri("/dav/")
            .header("Depth", "1")
            .extension(super::ResponseLimit(Duration::from_millis(100)))
            .body(Body::empty())
            .unwrap();
        let listing = app.clone().oneshot(request).await.unwrap();
        assert_eq!(listing.status(), 207);
        let write = send(&app, "PUT", "/dav/another", &[], "new");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), write)
                .await
                .unwrap()
                .status(),
            201
        );
        assert!(to_bytes(listing.into_body(), 128 * 1024).await.is_err());
    }

    #[tokio::test]
    async fn an_unread_delete_multistatus_releases_the_mutation_lock() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let files = Files::new(dir.path());
        let locked = files.root().join("Album");
        fs::create_dir(&locked).unwrap();
        for i in 0..50 {
            fs::write(locked.join(format!("note {i}")), "sample").unwrap();
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::remove_file(locked.join("note 0")).is_ok() {
            // A privileged test process can delete these files anyway.
            return;
        }
        let request = Request::builder()
            .method("DELETE")
            .uri("/dav/Album")
            .extension(super::ResponseLimit(Duration::from_millis(150)))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), 207);
        assert!(locked.join("note 1").exists());
        let write = files.keep("owl.txt", Body::from("new"), 3);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), write)
                .await
                .unwrap()
                .unwrap(),
            "owl.txt"
        );
        assert!(to_bytes(response.into_body(), 128 * 1024).await.is_err());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn a_stalled_request_body_releases_the_mutation_lock() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let request = Request::builder()
            .method("LOCK")
            .uri("/dav/note")
            .extension(Duration::from_millis(100))
            .body(Body::from_stream(
                tokio_stream::pending::<io::Result<&str>>(),
            ))
            .unwrap();
        let (stalled, uploaded) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                app.clone().oneshot(request),
                send(&app, "PUT", "/dav/note", &[], "sample")
            )
        })
        .await
        .unwrap();
        assert_eq!(stalled.unwrap().status(), 408);
        assert_eq!(uploaded.status(), 201);
    }

    #[tokio::test]
    async fn uploads_time_out_waiting_for_a_dav_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let files = Files::new(dir.path());
        let note = files.root().join("note");
        fs::write(&note, "old file").unwrap();
        let held = super::MUTATIONS.write().await;
        let put = Request::builder()
            .method("PUT")
            .uri("/dav/note")
            .extension(Duration::from_millis(30))
            .body(Body::from("new"))
            .unwrap();
        let mut patch = Request::builder()
            .method("PATCH")
            .uri("/dav/note")
            .extension(Duration::from_millis(30));
        for &(name, value) in PATCH {
            patch = patch.header(name, value);
        }
        let patch = patch.body(Body::from("new")).unwrap();
        let (put, patch) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(app.clone().oneshot(put), app.clone().oneshot(patch))
        })
        .await
        .unwrap();
        assert_eq!(put.unwrap().status(), 408);
        assert_eq!(patch.unwrap().status(), 408);

        // A writer can acquire the lock between metadata and open.
        use super::DavFileSystem;
        let upload = super::Upload {
            live: super::LocalFs::new(files.root(), false, false, false),
            files: files.clone(),
            target: Default::default(),
            limit: Duration::from_millis(30),
            lock_timed_out: Default::default(),
        };
        let path = super::DavPath::new("/note").unwrap();
        let selected = super::Target::select(files.root(), &path).unwrap();
        assert!(upload.target.set(Ok(selected)).is_ok());
        let open = upload.open(&path, super::DavOptions::default());
        assert!(
            tokio::time::timeout(Duration::from_secs(3), open)
                .await
                .unwrap()
                .is_err()
        );
        assert!(
            upload
                .lock_timed_out
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        drop(held);

        assert_eq!(fs::read(note).unwrap(), b"old file");
        assert_eq!(fs::read_dir(&files.trash).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn uploads_cannot_publish_after_the_files_lock_deadline() {
        for (method, headers) in [("PUT", &[][..]), ("PATCH", PATCH)] {
            let dir = tempfile::tempdir().unwrap();
            let app = app(dir.path());
            let files = Files::new(dir.path());
            let note = files.root().join("note");
            fs::write(&note, "old file").unwrap();
            // Simulate CHANGES contention only for this publication. Holding
            // the global lock while also waiting for a DAV request would
            // invert lock order against concurrent mutations in other tests.
            static BUSY: std::sync::RwLock<()> = std::sync::RwLock::new(());
            let (locked, wait) = tokio::sync::oneshot::channel();
            let (release, held) = std::sync::mpsc::channel();
            let holder = tokio::task::spawn_blocking(move || {
                let _guard = BUSY.read().unwrap();
                locked.send(()).unwrap();
                let _ = held.recv_timeout(Duration::from_secs(5));
            });
            wait.await.unwrap();
            PUBLISH_WAIT.set(Some((&BUSY, Duration::from_millis(100))));
            let body = Body::from("new");
            let response = tokio::time::timeout(
                Duration::from_secs(3),
                send(&app, method, "/dav/note", headers, body),
            )
            .await;
            release.send(()).unwrap();
            holder.await.unwrap();
            assert_eq!(response.unwrap().status(), 408);
            assert!(PUBLISH_WAIT.take().is_none());

            // Wait for the timed-out worker to drop its private upload,
            // then check that releasing CHANGES did not publish anything.
            tokio::time::timeout(Duration::from_secs(3), async {
                while fs::read_dir(&files.trash).unwrap().next().is_some() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(fs::read(note).unwrap(), b"old file");
        }
    }

    type DeletePause = (
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    );

    #[derive(Clone)]
    struct PausedDelete {
        live: Box<super::LocalFs>,
        pause: std::sync::Arc<std::sync::Mutex<Option<DeletePause>>>,
        pause_before_listing: Option<&'static str>,
    }

    impl PausedDelete {
        async fn pause(&self) {
            let pause = self.pause.lock().unwrap().take();
            if let Some((started, resume)) = pause {
                started.send(()).unwrap();
                resume.await.unwrap();
            }
        }
    }

    impl super::DavFileSystem for PausedDelete {
        fn open<'a>(
            &'a self,
            path: &'a super::DavPath,
            options: super::DavOptions,
        ) -> super::FsFuture<'a, Box<dyn super::DavFile>> {
            self.live.open(path, options)
        }

        fn metadata<'a>(
            &'a self,
            path: &'a super::DavPath,
        ) -> super::FsFuture<'a, Box<dyn super::DavMetaData>> {
            self.live.metadata(path)
        }

        fn symlink_metadata<'a>(
            &'a self,
            path: &'a super::DavPath,
        ) -> super::FsFuture<'a, Box<dyn super::DavMetaData>> {
            self.live.symlink_metadata(path)
        }

        fn read_dir<'a>(
            &'a self,
            path: &'a super::DavPath,
            meta: super::ReadDirMeta,
        ) -> super::FsFuture<'a, super::FsStream<Box<dyn super::DavDirEntry>>> {
            Box::pin(async move {
                if self
                    .pause_before_listing
                    .is_some_and(|name| path.as_rel_ospath() == Path::new(name))
                {
                    self.pause().await;
                }
                self.live.read_dir(path, meta).await
            })
        }

        fn remove_dir<'a>(&'a self, path: &'a super::DavPath) -> super::FsFuture<'a, ()> {
            self.live.remove_dir(path)
        }

        fn remove_file<'a>(&'a self, path: &'a super::DavPath) -> super::FsFuture<'a, ()> {
            Box::pin(async move {
                if path
                    .as_rel_ospath()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("blocked")
                {
                    return Err(super::FsError::Forbidden);
                }
                self.live.remove_file(path).await?;
                if self.pause_before_listing.is_none() {
                    self.pause().await;
                }
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn recursive_delete_finishes_after_deadline_or_client_disconnect() {
        use std::sync::{Arc, Mutex};

        for (blocked, disconnect) in [(false, false), (true, true), (true, false)] {
            let dir = tempfile::tempdir().unwrap();
            let files = Files::new(dir.path());
            let album = files.root().join("Album");
            fs::create_dir(&album).unwrap();
            for i in 0..10 {
                fs::write(album.join(format!("note {i}")), "sample").unwrap();
                if blocked {
                    fs::write(album.join(format!("blocked {i}")), "kept").unwrap();
                }
            }
            let (started, wait) = tokio::sync::oneshot::channel();
            let (resume, next) = tokio::sync::oneshot::channel();
            let dav = super::DavHandler::builder()
                .strip_prefix("/dav")
                .filesystem(Box::new(PausedDelete {
                    live: super::LocalFs::new(files.root(), false, false, false),
                    pause: Arc::new(Mutex::new(Some((started, next)))),
                    pause_before_listing: None,
                }))
                .build_handler();
            let limit = Duration::from_millis(100);
            let request = Request::builder()
                .method("DELETE")
                .uri("/dav/Album")
                .extension(super::ResponseLimit(limit))
                .body(Body::empty())
                .unwrap();
            let task = tokio::spawn(super::handle(dav, files.clone(), request));
            tokio::time::timeout(Duration::from_secs(3), wait)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                fs::read_dir(&album).unwrap().count(),
                if blocked { 19 } else { 9 }
            );
            tokio::time::sleep(2 * limit).await;
            if blocked {
                let response = if disconnect {
                    task.abort();
                    if let Ok(response) = task.await {
                        drop(response);
                    }
                    resume.send(()).unwrap();
                    None
                } else {
                    resume.send(()).unwrap();
                    let response = tokio::time::timeout(Duration::from_secs(3), task)
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(response.status(), 207);
                    Some(response)
                };

                let _ = tokio::time::timeout(
                    Duration::from_secs(3),
                    files.keep("done", Body::from("ok"), 2),
                )
                .await
                .unwrap()
                .unwrap();
                let names: Vec<_> = fs::read_dir(&album)
                    .unwrap()
                    .map(|e| e.unwrap().file_name())
                    .collect();
                assert_eq!(names.len(), 10);
                assert!(
                    names
                        .iter()
                        .all(|n| n.to_string_lossy().starts_with("blocked"))
                );
                if let Some(response) = response {
                    assert!(to_bytes(response.into_body(), 128 * 1024).await.is_err());
                }
            } else {
                assert!(!task.is_finished());
                resume.send(()).unwrap();
                let result = tokio::time::timeout(Duration::from_secs(3), task)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(result.status(), 204);
                assert!(!album.exists());
            }
        }
    }

    #[tokio::test]
    async fn restore_waits_for_recursive_delete_before_consuming_trash() {
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let files = Files::new(dir.path());
        let album = files.root().join("Album");
        fs::create_dir_all(album.join("Day2")).unwrap();
        fs::write(album.join("Day2/notes.txt"), "keep this").unwrap();
        assert_eq!(
            send(
                &app,
                "DELETE",
                "/api/files?path=Album%2FDay2%2Fnotes.txt",
                &[],
                ""
            )
            .await
            .status(),
            204
        );
        let id = files.recent(20).unwrap()[0]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let (started, wait) = tokio::sync::oneshot::channel();
        let (resume, next) = tokio::sync::oneshot::channel();
        let dav = super::DavHandler::builder()
            .strip_prefix("/dav")
            .filesystem(Box::new(PausedDelete {
                live: super::LocalFs::new(files.root(), false, false, false),
                pause: Arc::new(Mutex::new(Some((started, next)))),
                pause_before_listing: Some("Album/Day2"),
            }))
            .build_handler();
        let req = Request::builder()
            .method("DELETE")
            .uri("/dav/Album")
            .body(Body::empty())
            .unwrap();
        let delete = tokio::spawn(super::handle(dav, files.clone(), req));
        tokio::time::timeout(Duration::from_secs(3), wait)
            .await
            .unwrap()
            .unwrap();

        let json = [("content-type", "application/json")];
        let body = serde_json::json!({"id": id}).to_string();
        let restore = send(&app, "POST", "/api/files/trash", &json, body);
        let mkdir = send(
            &app,
            "POST",
            "/api/files/folder",
            &json,
            r#"{"path":"Another"}"#,
        );
        tokio::pin!(restore, mkdir);
        tokio::select! {
            biased;
            _ = &mut restore => panic!("restore bypassed the DAV lock"),
            _ = &mut mkdir => panic!("mkdir bypassed the DAV lock"),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        assert!(files.trash.join(&id).join("item").exists());
        assert!(!files.root().join("Another").exists());
        resume.send(()).unwrap();
        let (deleted, restored, created) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(delete, restore, mkdir)
        })
        .await
        .unwrap();
        assert_eq!(deleted.unwrap().status(), 204);
        assert_eq!(restored.status(), 204);
        assert_eq!(created.status(), 204);
        assert_eq!(
            fs::read(album.join("Day2/notes.txt")).unwrap(),
            b"keep this"
        );
        assert!(!files.trash.join(id).exists());
    }

    #[tokio::test]
    async fn private_upload_writeback_does_not_block_dav_reads() {
        type Pause = (
            tokio::sync::oneshot::Sender<()>,
            std::sync::mpsc::Receiver<()>,
        );
        static PAUSE: std::sync::Mutex<Option<Pause>> = std::sync::Mutex::new(None);
        fn pause(file: &fs::File) -> io::Result<()> {
            let (started, resume) = PAUSE.lock().unwrap().take().unwrap();
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
            file.sync_all()
        }

        for dav in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let app = app(dir.path());
            let files = Files::new(dir.path());
            let note = files.root().join("note");
            fs::write(&note, "old").unwrap();
            fs::write(files.root().join("another"), "unrelated").unwrap();
            let (started, wait) = tokio::sync::oneshot::channel();
            let (resume, next) = std::sync::mpsc::channel();
            *PAUSE.lock().unwrap() = Some((started, next));
            let (client, writer) = (app.clone(), files.clone());
            let upload = tokio::spawn(async move {
                if dav {
                    NEXT_PART_SYNC.set(Some(pause));
                    send(&client, "PUT", "/dav/note", &[], "new").await.status()
                } else {
                    files::tests::NEXT_SYNC.set(Some(pause));
                    writer
                        .receive(
                            "note",
                            Body::from("new"),
                            Some(3),
                            files::tests::replace(&note),
                        )
                        .await
                        .unwrap()
                        .into_response()
                        .status()
                }
            });
            tokio::time::timeout(Duration::from_secs(3), wait)
                .await
                .unwrap()
                .unwrap();
            for (name, data) in [("another", "unrelated"), ("note", "old")] {
                let uri = format!("/dav/{name}");
                let read = send(&app, "GET", &uri, &[], "");
                let response = tokio::time::timeout(Duration::from_secs(2), read)
                    .await
                    .unwrap();
                assert_eq!(to_bytes(response.into_body(), 32).await.unwrap(), data);
            }
            resume.send(()).unwrap();
            assert!(upload.await.unwrap().is_success());
            assert_eq!(fs::read(files.root().join("note")).unwrap(), b"new");
        }
    }

    #[test]
    fn a_parent_moved_during_exchange_does_not_receive_a_successful_upload() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let parent = f.root().join("Album");
        fs::create_dir(&parent).unwrap();
        fs::write(parent.join("note"), "original").unwrap();
        let target =
            super::Target::select(f.root(), &super::DavPath::new("/Album/note").unwrap()).unwrap();
        target
            .stage(
                &f,
                &super::DavOptions {
                    truncate: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let archive = f.root().join("Archive");
        let (old_parent, moved) = (parent.clone(), archive.clone());
        BEFORE_EXCHANGE.set(Some(Box::new(move || {
            fs::rename(&old_parent, &moved).unwrap();
            fs::create_dir(&old_parent).unwrap();
        })));
        assert!(matches!(
            target.publish(
                &f,
                fs::File::sync_all,
                &target.prepare(fs::File::sync_all).unwrap(),
                super::CHANGES.write().unwrap(),
            ),
            Err(super::FsError::Exists)
        ));
        assert!(!parent.join("note").exists());
        assert_eq!(fs::read(archive.join("note")).unwrap(), b"original");
    }

    #[test]
    fn a_rename_after_the_final_check_keeps_the_competing_save() {
        competing_rename("/report", false);
        for name in ["/report", "/old%FF.txt", "/.stignore"] {
            competing_rename(name, true);
        }
    }

    fn competing_rename(name: &str, another_save: bool) {
        use super::{DavOptions, DavPath, FsError, Target};
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let dav_path = DavPath::new(name).unwrap();
        let path = f.root().join(dav_path.as_rel_ospath());
        let next = f.root().join("revised");
        fs::write(&path, "first").unwrap();
        fs::write(&next, "other").unwrap();
        let target = Target::select(f.root(), &dav_path).unwrap();
        target
            .stage(
                &f,
                &DavOptions {
                    truncate: true,
                    ..Default::default()
                },
            )
            .unwrap();
        (&target.part.get().unwrap().file)
            .write_all(b"upload")
            .unwrap();
        let to = path.clone();
        BEFORE_EXCHANGE.set(Some(Box::new(move || fs::rename(next, to).unwrap())));
        if another_save {
            let to = path.clone();
            let latest = f.root().join("latest");
            fs::write(&latest, "latest").unwrap();
            AFTER_EXCHANGE.set(Some(Box::new(move || fs::rename(latest, to).unwrap())));
        }
        let published = target.publish(
            &f,
            fs::File::sync_all,
            &target.prepare(fs::File::sync_all).unwrap(),
            super::CHANGES.write().unwrap(),
        );
        if another_save {
            assert!(matches!(published, Ok(super::Commit::Uncertain)));
        } else {
            assert!(matches!(published, Err(FsError::Exists)));
        }
        assert!(BEFORE_EXCHANGE.take().is_none());
        assert!(AFTER_EXCHANGE.take().is_none());
        drop(target);
        let f = Files::new(dir.path());
        files::clean_parts(&f).unwrap();
        if another_save {
            assert_eq!(fs::read(path).unwrap(), b"latest");
            let list = f.recent(20).unwrap();
            assert_eq!(list.len(), 1);
            let id = list[0]["id"].as_str().unwrap();
            let expected = if name == "/report" {
                "report"
            } else {
                "Recovered DAV file"
            };
            assert_eq!(list[0]["path"], expected);
            assert_eq!(
                fs::read_to_string(f.trash.join(id).join("path")).unwrap(),
                expected
            );
            f.restore(files::Restore {
                id: id.into(),
                to: Some("saved".into()),
            })
            .unwrap();
            assert_eq!(fs::read(f.root().join("saved")).unwrap(), b"other");
        } else {
            assert_eq!(fs::read(path).unwrap(), b"other");
        }
        assert_eq!(fs::read_dir(&f.trash).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_direct_writer_can_finish_after_a_dav_replacement() {
        use std::io::Write;
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let files = Files::new(dir.path());
        let path = files.root().join("story");
        fs::write(&path, "first").unwrap();
        let mut writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        assert_eq!(
            send(&app, "PUT", "/dav/story", &[], "second")
                .await
                .status(),
            204
        );
        writer.write_all(b"final").unwrap();
        writer.sync_all().unwrap();
        assert_eq!(writer.metadata().unwrap().nlink(), 1);
        drop(writer);
        let list = files.recent(20).unwrap();
        assert_eq!(list.len(), 1);
        files
            .restore(files::Restore {
                id: list[0]["id"].as_str().unwrap().into(),
                to: Some("saved".into()),
            })
            .unwrap();
        assert_eq!(fs::read(files.root().join("saved")).unwrap(), b"final");
        assert_eq!(fs::read(path).unwrap(), b"second");
    }

    #[tokio::test]
    async fn replacing_a_hard_link_does_not_split_the_names() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let f = Files::new(dir.path());
        let path = f.root().join("report");
        let alias = f.root().join("alias");
        fs::write(&path, "first").unwrap();
        fs::hard_link(&path, &alias).unwrap();
        for (method, headers) in [("PUT", &[][..]), ("PATCH", PATCH)] {
            assert_eq!(
                send(&app, method, "/dav/report", headers, "new")
                    .await
                    .status(),
                403
            );
        }
        assert_eq!(fs::read(&path).unwrap(), b"first");
        fs::write(alias, "still linked").unwrap();
        assert_eq!(fs::read(path).unwrap(), b"still linked");
    }

    #[tokio::test]
    async fn failed_transfers_never_publish() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let f = Files::new(dir.path());
        let path = f.root().join("note");
        for exists in [false, true] {
            if exists {
                fs::write(&path, "12345").unwrap();
            }
            let before = path.metadata().ok().as_ref().map(files::version);
            for (method, headers) in [
                ("PUT", &[("Content-Length", "3")][..]),
                ("PUT", &[("X-Expected-Entity-Length", "3")]),
                ("PUT", &[("Content-Range", "bytes 1-3/5")]),
                ("PATCH", PATCH),
            ] {
                for data in ["xy", "xyzw"] {
                    let res = send(&app, method, "/dav/note", headers, data).await;
                    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
                    assert_eq!(path.metadata().ok().as_ref().map(files::version), before);
                }
            }
            let stream = tokio_stream::iter([
                Ok("xy"),
                Err(io::Error::from(io::ErrorKind::ConnectionReset)),
            ]);
            let res = send(&app, "PUT", "/dav/note", &[], Body::from_stream(stream)).await;
            assert!(!res.status().is_success());
            assert_eq!(path.metadata().ok().as_ref().map(files::version), before);
            if exists {
                assert_eq!(fs::read(&path).unwrap(), b"12345");
            }
            assert_eq!(fs::read_dir(&f.trash).unwrap().count(), 0);
        }
    }

    #[tokio::test]
    async fn conditions_ranges_and_response_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let url = "/dav/a%20note";
        let create = &[("If-None-Match", "*"), ("X-OC-MTime", "1600000000")];
        let require = &[("If-Match", "*")];
        assert_eq!(send(&app, "PUT", url, require, "a").await.status(), 412);
        let new = send(&app, "PUT", url, create, "12345").await;
        assert_eq!(new.status(), 201);
        assert_eq!(new.headers()["x-oc-mtime"], "accepted");
        let tag = new.headers()[header::ETAG].to_str().unwrap();
        let get = send(&app, "GET", url, &[], "").await;
        assert_eq!(get.headers()[header::ETAG], tag);
        assert_eq!(
            get.headers()[header::LAST_MODIFIED],
            "Sun, 13 Sep 2020 12:26:40 GMT"
        );
        assert_eq!(send(&app, "PUT", url, create, "b").await.status(), 412);
        let range = &[("If-Match", tag), ("Content-Range", "bytes 2-3/5")];
        let changed = send(&app, "PUT", url, range, "xy").await;
        assert_eq!(changed.status(), 204);
        assert_ne!(changed.headers()[header::ETAG], tag);
        assert_eq!(send(&app, "PUT", url, range, "zz").await.status(), 412);
        let path = dir.path().join("files/a note");
        assert_eq!(fs::read(&path).unwrap(), b"12xy5");
        assert_eq!(send(&app, "PATCH", url, PATCH, "abc").await.status(), 204);
        let mut append = PATCH.to_vec();
        append[1].1 = "append";
        assert_eq!(send(&app, "PATCH", url, &append, "end").await.status(), 204);
        assert_eq!(fs::read(&path).unwrap(), b"1abc5end");
        assert_eq!(send(&app, "PUT", url, require, "").await.status(), 204);
        assert!(fs::read(path).unwrap().is_empty());
        assert_eq!(
            send(&app, "PUT", "/dav/missing/note", &[], "a")
                .await
                .status(),
            409
        );
    }

    // Reaching the second frame means dav-server has already written the first.
    async fn uploading(
        app: &Router,
        headers: &'static [(&'static str, &'static str)],
    ) -> (
        mpsc::Sender<io::Result<&'static str>>,
        tokio::task::JoinHandle<Response>,
    ) {
        let (tx, rx) = mpsc::channel(1);
        let app = app.clone();
        let task = tokio::spawn(async move {
            let stream = Body::from_stream(ReceiverStream::new(rx));
            send(&app, "PUT", "/dav/set/note", headers, stream).await
        });
        tx.send(Ok("part")).await.unwrap();
        tx.send(Ok("two")).await.unwrap();
        drop(tx.reserve().await.unwrap());
        (tx, task)
    }

    #[tokio::test]
    async fn a_move_queued_before_put_publication_wins() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let folder = dir.path().join("files/set");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("note"), "old").unwrap();
        fs::write(folder.join("revision"), "other").unwrap();
        let (tx, put) = uploading(&app, &[]).await;
        // Queue the MOVE while the upload is still streaming. Both commits
        // must wait for the same lock, in order of arrival.
        let held = super::MUTATIONS.write().await;
        let headers = &[("Destination", "/dav/set/note")];
        let moving = send(&app, "MOVE", "/dav/set/revision", headers, "");
        tokio::pin!(moving);
        tokio::select! {
            biased;
            _ = &mut moving => panic!("a publication is in progress"),
            _ = std::future::ready(()) => {}
        }
        drop(tx);
        drop(held);
        let (moved, put) = tokio::join!(moving, put);
        assert_eq!(moved.status(), 204);
        assert_eq!(put.unwrap().status(), 409);
        assert_eq!(fs::read(folder.join("note")).unwrap(), b"other");
    }

    #[tokio::test]
    async fn interrupted_and_competing_uploads() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let f = Files::new(dir.path());
        let parent = f.root().join("set");
        fs::create_dir(&parent).unwrap();
        let path = parent.join("note");
        let url = "/dav/set/note";
        let (tx, task) = uploading(&app, &[]).await;
        assert_eq!(send(&app, "GET", url, &[], "").await.status(), 404);
        assert_eq!(send(&app, "PUT", url, &[], "first").await.status(), 201);
        drop(tx);
        assert_eq!(task.await.unwrap().status(), 409);

        let (_tx, task) = uploading(&app, &[]).await;
        let get = send(&app, "GET", url, &[], "").await;
        assert_eq!(to_bytes(get.into_body(), 100).await.unwrap(), "first");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert_eq!(fs::read_dir(&f.trash).unwrap().count(), 0);

        let (tx, task) = uploading(&app, &[]).await;
        assert_eq!(send(&app, "PUT", url, &[], "next").await.status(), 204);
        drop(tx);
        assert_eq!(task.await.unwrap().status(), 409);
        assert_eq!(fs::read(&path).unwrap(), b"next");

        let (tx, task) = uploading(&app, &[("If-Match", "*")]).await;
        let moved_to = &[("Destination", "/dav/other")];
        assert_eq!(send(&app, "MOVE", url, moved_to, "").await.status(), 201);
        drop(tx);
        assert_eq!(task.await.unwrap().status(), 412);
        assert_eq!(fs::read(f.root().join("other")).unwrap(), b"next");
        assert!(!path.exists());

        let (tx, task) = uploading(&app, &[]).await;
        let moved = f.root().join("moved");
        fs::rename(&parent, &moved).unwrap();
        fs::create_dir(&parent).unwrap();
        drop(tx);
        assert_eq!(task.await.unwrap().status(), 409);
        assert!(!path.exists() && !moved.join("note").exists());
        assert_eq!(fs::read_dir(&f.trash).unwrap().count(), 0);
    }

    #[test]
    fn only_a_destination_within_files_can_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let f = Files::new(dir.path());
        let elsewhere = dir.path().join("files-old");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("note"), "original").unwrap();
        symlink(&elsewhere, f.root().join("archive")).unwrap();
        symlink(elsewhere.join("note"), f.root().join("shortcut")).unwrap();
        for name in ["/archive/new", "/shortcut"] {
            let path = super::DavPath::new(name).unwrap();
            assert!(matches!(
                super::Target::select(f.root(), &path),
                Err(super::FsError::Forbidden)
            ));
        }
    }

    #[tokio::test]
    async fn preserve_the_selected_file_on_retarget_or_failed_rename() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let f = Files::new(dir.path());
        let parent = f.root().join("set");
        fs::create_dir(&parent).unwrap();
        let (path, other, link) = (parent.join("one"), parent.join("two"), parent.join("note"));
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        fs::write(&other, "other").unwrap();
        symlink("one", &link).unwrap();
        assert_eq!(
            send(&app, "PUT", "/dav/set/note", &[], "new")
                .await
                .status(),
            204
        );
        assert!(link.is_symlink());
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);

        let (tx, task) = uploading(&app, &[]).await;
        fs::remove_file(&link).unwrap();
        symlink("two", &link).unwrap();
        drop(tx);
        assert_eq!(task.await.unwrap().status(), 409);

        // Simulate losing the private name before the final rename.
        let (tx, task) = uploading(&app, &[]).await;
        let staged = fs::read_dir(&f.trash).unwrap().next().unwrap().unwrap();
        fs::remove_file(staged.path()).unwrap();
        drop(tx);
        assert_eq!(task.await.unwrap().status(), 500);
        assert_eq!(fs::read(path).unwrap(), b"new");
        assert_eq!(fs::read(other).unwrap(), b"other");
    }
}
