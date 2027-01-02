//! `trove workspace`: the program inside. It runs what Trove asks for, as a user
//! who owns nothing but this place, and leaves nothing running afterwards.
//! `deploy/workspace.sh` closes the place off before this starts; on its own
//! this keeps nothing in.
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::{Error, Result as Io, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, copy_bidirectional};
use tokio::net::unix::pipe;
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time::{interval, sleep, timeout};

use super::{Answer, Folder, Found, Hello, Line, Order, Ran, filter, hear, is_folder, say};

/// Says that the calls were switched off already, by an earlier version.
const CLOSED: &str = "TROVE_CLOSED";
/// What the setup wrote down about the programs that are here.
const HAS: &str = "/etc/trove-workspace";
/// A mark on every process of a command.
const MARK: &str = "TROVE_RUN";

struct Inside {
    hub: PathBuf,
    work: PathBuf,
    has: String,
    shell: &'static str,
    /// The most memory that one command may use.
    memory: u64,
    /// The commands that run now: their mark, and their first process.
    running: Mutex<HashMap<String, i32>>,
    /// Jobs that were taken and are not done.
    busy: Arc<()>,
    /// This program, and the file it was when it started.
    program: Option<(PathBuf, (u64, u64))>,
}

fn identity(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

fn loaded_program(path: PathBuf) -> Option<(PathBuf, (u64, u64))> {
    // An update or rollback may have replaced the path since exec.
    let loaded = identity(Path::new("/proc/self/exe")).or_else(|| identity(&path))?;
    Some((path, loaded))
}

#[test]
fn rollback_before_the_worker_checks_its_version() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("trove");
    std::fs::write(&program, "replacement").unwrap();
    let (path, loaded) = loaded_program(program.clone()).unwrap();
    assert_eq!(path, program);
    assert_eq!(Some(loaded), identity(&std::env::current_exe().unwrap()));
    assert_ne!(Some(loaded), identity(&path));
}

/// Two fifths of all there is: the rest is for Trove and the server.
fn most_memory() -> u64 {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let total = info
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|l| l.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    total.map_or(1 << 30, |kb| kb * 1024 / 5 * 2)
}

/// OpenRC can see the name of the live worker in /proc, even on old kernels.
/// A line in the log would survive both a lost connection and a dead worker.
#[derive(Default)]
struct Connection {
    last: Option<Result<(), String>>,
}

impl Connection {
    fn report(&mut self, now: Result<(), String>) -> Result<(), String> {
        if std::process::id() != 1 || self.last.as_ref() == Some(&now) {
            return Ok(());
        }
        let name = match &now {
            Ok(()) => c"trove-ready",
            Err(_) => c"trove-waiting",
        };
        // SAFETY: the kernel copies the name of this thread from a C string.
        if unsafe { libc::prctl(libc::PR_SET_NAME, name.as_ptr()) } != 0 {
            return Err(Error::last_os_error().to_string());
        }
        // A full log must not interrupt reconnects.
        let _ = match &now {
            Ok(()) => writeln!(std::io::stderr(), "workspace ready"),
            Err(why) => writeln!(std::io::stderr(), "workspace waiting for Trove: {why}"),
        };
        self.last = Some(now);
        Ok(())
    }
}

pub async fn serve(hub: PathBuf, work: PathBuf) -> Result<(), String> {
    if std::env::var_os(CLOSED).is_none() {
        filter::close_off().map_err(|e| format!("cannot close the workspace off: {e}"))?;
    }
    if std::process::id() == 1 {
        // Check the signal after the last exec, before accepting any jobs.
        // Nothing in here may look into this process or change it.
        let mut signal: libc::c_int = 0;
        // SAFETY: writes one int to signal and changes one process flag.
        unsafe {
            if libc::prctl(libc::PR_GET_PDEATHSIG, &raw mut signal) != 0 || signal != libc::SIGKILL
            {
                return Err("the workspace would outlive its supervisor".into());
            }
            if libc::prctl(libc::PR_SET_DUMPABLE, 0) != 0 {
                return Err(Error::last_os_error().to_string());
            }
        }
    }
    for part in ["chats", "home", "tmp"] {
        std::fs::create_dir_all(work.join(part)).map_err(|e| format!("{part}: {e}"))?;
    }
    let bash = std::env::var_os("PATH")
        .is_some_and(|all| std::env::split_paths(&all).any(|d| d.join("bash").is_file()));
    let program = std::env::args_os().next().map(PathBuf::from);
    let inside = Arc::new(Inside {
        hub,
        work: work.canonicalize().map_err(|e| e.to_string())?,
        has: std::fs::read_to_string(HAS)
            .unwrap_or_default()
            .trim()
            .into(),
        shell: if bash { "bash" } else { "sh" },
        memory: most_memory(),
        running: Mutex::default(),
        busy: Arc::new(()),
        program: program.and_then(loaded_program),
    });
    inside.renew();
    let mut connection = Connection::default();
    loop {
        match inside.next(&mut connection).await {
            Ok((line, order)) => {
                let (here, busy) = (inside.clone(), inside.busy.clone());
                tokio::spawn(async move {
                    here.carry_out(line, order).await;
                    drop(busy);
                });
            }
            // Trove is not there, or has just started anew.
            Err(why) => {
                connection.report(Err(why))?;
                sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// The start and the end of what a command wrote.
#[derive(Default)]
struct Kept {
    first: Vec<u8>,
    last: VecDeque<u8>,
    left_out: usize,
    fresh: bool,
}

impl Kept {
    const FIRST: usize = 10_000;
    const LAST: usize = 20_000;

    fn add(&mut self, bytes: &[u8]) {
        self.fresh = true;
        let (first, rest) = bytes.split_at(bytes.len().min(Self::FIRST - self.first.len()));
        self.first.extend(first);
        self.last.extend(rest);
        let over = self.last.len().saturating_sub(Self::LAST);
        self.last.drain(..over);
        self.left_out += over;
    }

    /// A progress bar writes over its own line: only its last state counts.
    fn seen(line: &str) -> &str {
        let line = line.trim_end_matches('\r');
        line.rsplit('\r').next().unwrap_or(line)
    }

    fn text(&self) -> String {
        let mut all = self.first.clone();
        if self.left_out > 0 {
            all.extend(format!("\n[… {} bytes left out …]\n", self.left_out).bytes());
        }
        all.extend(&self.last);
        let text = String::from_utf8_lossy(&all);
        let lines: Vec<&str> = text.split('\n').map(Self::seen).collect();
        lines.join("\n").trim_end().to_string()
    }

    /// The line written last.
    fn now(&self) -> String {
        let end = match self.last.is_empty() {
            true => self.first.iter().rev().take(400).copied().collect(),
            false => self
                .last
                .iter()
                .rev()
                .take(400)
                .copied()
                .collect::<Vec<u8>>(),
        };
        let end: Vec<u8> = end.into_iter().rev().collect();
        let text = String::from_utf8_lossy(&end);
        let line = text.split(['\n', '\r']).rfind(|l| !l.trim().is_empty());
        line.unwrap_or_default().trim().chars().take(160).collect()
    }
}

/// The processes in here, without this one.
fn processes() -> impl Iterator<Item = i32> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .filter(|pid| *pid != std::process::id() as i32)
}

/// Its state, its parent, and how much memory it holds.
fn look(pid: i32) -> Option<(char, i32, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name before this may hold anything, also brackets.
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let parent = fields.next()?.parse().ok()?;
    // The 24th field of all: pages in memory.
    let pages: u64 = fields.nth(19)?.parse().ok()?;
    // SAFETY: asks for a constant.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some((state, parent, pages * page.max(0) as u64))
}

fn kill(pid: i32) {
    // SAFETY: a plain call.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

impl Inside {
    fn running(&self) -> MutexGuard<'_, HashMap<String, i32>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits on the line for a job.
    async fn next(&self, connection: &mut Connection) -> Result<(Line, Order), String> {
        let stream = UnixStream::connect(&self.hub).await;
        let mut line = BufReader::new(stream.map_err(|e| e.to_string())?);
        let has = self.has.clone();
        say(&mut line, &Hello::Ready { has }).await?;
        connection.report(Ok(()))?;
        let mut look = interval(Duration::from_secs(5));
        let order = {
            let order = hear::<Order>(&mut line);
            tokio::pin!(order);
            loop {
                tokio::select! {
                    order = &mut order => break order.map_err(|_| "Trove hung up")?,
                    _ = look.tick() => self.renew(),
                }
            }
        };
        Ok((line, order))
    }

    /// Trove updates itself by putting a new program in the place of this one:
    /// between two jobs, go on as that.
    fn renew(&self) {
        let Some((program, was)) = &self.program else {
            return;
        };
        if identity(program).is_none_or(|is| is == *was) || Arc::strong_count(&self.busy) > 1 {
            return;
        }
        if std::process::id() == 1 {
            // A rollback may start a version which reports only in the log.
            let _ = writeln!(std::io::stderr(), "workspace restarting");
        }
        let why = std::process::Command::new(program)
            .args(std::env::args_os().skip(1))
            .env(CLOSED, "1")
            .exec();
        let _ = writeln!(std::io::stderr(), "cannot start the new version: {why}");
    }

    async fn carry_out(&self, mut line: Line, order: Order) {
        let answer = match order {
            Order::Run {
                folder,
                command,
                seconds,
                online,
            } => {
                let limit = Duration::from_secs(seconds);
                let ran = self.command(&mut line, &folder, &command, limit, online);
                ran.await.map(Answer::Ran)
            }
            Order::Read { folder, path } => match self.read(&mut line, &folder, &path).await {
                Ok(()) => return,
                Err(why) => Err(why),
            },
            Order::Write { folder, path, size } => {
                let written = self.write(&mut line, &folder, &path, size).await;
                written.map(|()| Answer::Done)
            }
            Order::List { folder } => self.list(&folder).map(Answer::Files),
            Order::Remove { folder, path } => self.remove(&folder, &path).map(|()| Answer::Done),
            Order::Folders => self.folders().map(Answer::Folders),
        };
        let answer = answer.unwrap_or_else(|why| Answer::No(why.to_string()));
        let _ = say(&mut line, &answer).await;
    }

    fn folder(&self, name: &str) -> Io<PathBuf> {
        match is_folder(name) {
            true => Ok(self.work.join("chats").join(name)),
            false => Err(Error::other("no such folder")),
        }
    }

    /// The processes of a command: those with its mark, or while it is alone in
    /// here, every one. True if it is.
    fn its(&self, mark: &str) -> (bool, Vec<i32>) {
        if std::process::id() == 1 && self.running().len() == 1 {
            return (true, processes().collect());
        }
        let mark = format!("{MARK}={mark}\0").into_bytes();
        let marked = |pid: &i32| {
            let around = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
            around.windows(mark.len()).any(|w| w == mark)
        };
        (false, processes().filter(marked).collect())
    }

    /// Ends everything that a command started.
    async fn end(&self, mark: &str, first: i32) {
        // SAFETY: a plain call, for the group that the command began.
        unsafe { libc::killpg(first, libc::SIGKILL) };
        for _ in 0..200 {
            let (alone, left) = self.its(mark);
            let alive: Vec<i32> = left
                .into_iter()
                .filter(|pid| look(*pid).is_some_and(|(state, _, _)| state != 'Z'))
                .collect();
            if alive.is_empty() {
                break;
            }
            match alone {
                // From the first process in here, this reaches all the others
                // at once, and nothing outside.
                true => kill(-1),
                false => alive.into_iter().for_each(kill),
            }
            sleep(Duration::from_millis(10)).await;
        }
        self.bury(first);
    }

    /// The first process inherits those whose parent is gone, and has to take
    /// note of their end.
    fn bury(&self, first: i32) {
        let me = std::process::id() as i32;
        if me != 1 {
            return;
        }
        let known: Vec<i32> = self.running().values().copied().collect();
        for pid in processes().filter(|pid| *pid != first && !known.contains(pid)) {
            if look(pid).is_some_and(|(state, parent, _)| state == 'Z' && parent == me) {
                // SAFETY: waits for a process that has ended, without its status.
                unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
            }
        }
    }

    fn surroundings(&self, mark: &str, way_out: Option<u16>) -> Vec<(&'static str, OsString)> {
        let home = self.work.join("home");
        let (local, npm) = (home.join(".local"), home.join(".npm-global"));
        let before = std::env::var_os("PATH").unwrap_or_default();
        let path = [local.join("bin"), npm.join("bin")]
            .into_iter()
            .chain(std::env::split_paths(&before));
        let mut list: Vec<(&str, OsString)> = vec![
            ("PATH", std::env::join_paths(path).unwrap_or(before)),
            ("HOME", home.into()),
            ("TMPDIR", self.work.join("tmp").into()),
            ("USER", "work".into()),
            ("SHELL", self.shell.into()),
            ("LANG", "C.UTF-8".into()),
            ("TERM", "dumb".into()),
            ("NO_COLOR", "1".into()),
            (MARK, mark.into()),
            // What it installs stays in its own home.
            ("PIP_USER", "1".into()),
            ("PIP_BREAK_SYSTEM_PACKAGES", "1".into()),
            ("PIP_DISABLE_PIP_VERSION_CHECK", "1".into()),
            ("PIP_NO_CACHE_DIR", "1".into()),
            ("PIP_PROGRESS_BAR", "off".into()),
            ("NPM_CONFIG_PREFIX", npm.into()),
            ("PYTHONUNBUFFERED", "1".into()),
            ("PYTHONDONTWRITEBYTECODE", "1".into()),
            ("MPLBACKEND", "Agg".into()),
        ];
        if let Some(port) = way_out {
            let proxy = format!("http://127.0.0.1:{port}");
            for name in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"] {
                list.push((name, proxy.clone().into()));
            }
            list.push(("no_proxy", "localhost,127.0.0.1".into()));
            list.push(("NODE_USE_ENV_PROXY", "1".into()));
        }
        list
    }

    /// A web proxy for one command, which Trove answers. Gone when dropped.
    async fn way_out(&self, pass: String) -> Io<(u16, JoinSet<()>)> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let hub = self.hub.clone();
        let mut way = JoinSet::new();
        way.spawn(async move {
            let mut open = JoinSet::new();
            while let Ok((program, _)) = listener.accept().await {
                open.spawn(out(program, hub.clone(), pass.clone()));
                while open.try_join_next().is_some() {}
            }
        });
        Ok((port, way))
    }

    async fn command(
        &self,
        line: &mut Line,
        folder: &str,
        command: &str,
        limit: Duration,
        online: Option<String>,
    ) -> Io<Ran> {
        let folder = self.folder(folder)?;
        std::fs::create_dir_all(&folder)?;
        let mark = crate::auth::random_hex().map_err(Error::other)?;
        let way = match online {
            Some(pass) => Some(self.way_out(pass).await?),
            None => None,
        };
        let (reader, writer) = std::io::pipe()?;
        let mut output = pipe::Receiver::from_owned_fd(reader.into())?;
        let began = Instant::now();
        let mut child = Command::new(self.shell)
            .args(["-c", command])
            .current_dir(&folder)
            .env_clear()
            .envs(self.surroundings(&mark, way.as_ref().map(|w| w.0)))
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        let first = child.id().map_or(0, |id| id as i32);
        self.running().insert(mark.clone(), first);

        let mut kept = Kept::default();
        let mut buffer = vec![0; 16 << 10];
        let mut look_after = interval(Duration::from_millis(250));
        let mut told = Instant::now();
        let (mut open, mut stopped) = (true, String::new());
        let code = loop {
            tokio::select! {
                read = output.read(&mut buffer), if open => match read {
                    Ok(0) | Err(_) => open = false,
                    Ok(n) => kept.add(&buffer[..n]),
                },
                status = child.wait() => {
                    use std::os::unix::process::ExitStatusExt;
                    let status = status?;
                    if let Some(signal) = status.signal() {
                        stopped = format!("it was ended by signal {signal}");
                    }
                    break status.code();
                }
                _ = look_after.tick() => {
                    if began.elapsed() > limit {
                        stopped = format!("its time was up, {} seconds", limit.as_secs());
                        break None;
                    }
                    let (_, its) = self.its(&mark);
                    let used: u64 = its.into_iter().filter_map(look).map(|p| p.2).sum();
                    if used > self.memory {
                        let most = self.memory >> 20;
                        stopped = format!("it used too much memory, over {most} MB");
                        break None;
                    }
                    if kept.fresh && told.elapsed().as_millis() > 700 {
                        kept.fresh = false;
                        told = Instant::now();
                        let _ = say(line, &Answer::Says(kept.now())).await;
                    }
                }
                // Nothing more is said to a running command: this is Trove
                // hanging up, because the person pressed stop.
                _ = line.fill_buf() => {
                    stopped = "it was stopped".into();
                    break None;
                }
            }
        };
        self.end(&mark, first).await;
        let _ = child.wait().await;
        self.running().remove(&mark);
        let rest = async {
            while let Ok(n @ 1..) = output.read(&mut buffer).await {
                kept.add(&buffer[..n]);
            }
        };
        let _ = timeout(Duration::from_millis(500), rest).await;
        Ok(Ran {
            output: kept.text(),
            code,
            stopped,
            seconds: began.elapsed().as_secs_f64(),
            went: Vec::new(),
        })
    }

    async fn read(&self, line: &mut Line, folder: &str, path: &str) -> Io<()> {
        let root = self.folder(folder)?;
        let path = path.to_owned();
        let file = tokio::task::spawn_blocking(move || crate::files::open_below(&root, &path))
            .await?
            .map_err(|_| Error::other("that is not a file"))?;
        send_file(line, file).await
    }

    async fn write(&self, line: &mut Line, folder: &str, path: &str, size: u64) -> Io<()> {
        let path = self.folder(folder)?.join(path);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        receive_file(line, &self.work.join("tmp"), &path, size).await
    }

    fn list(&self, folder: &str) -> Io<Vec<Found>> {
        let top = self.folder(folder)?;
        let mut found = Vec::new();
        gather(&top, &top, &mut found);
        found.sort_by(|a: &Found, b: &Found| b.at.cmp(&a.at).then(a.path.cmp(&b.path)));
        Ok(found)
    }

    fn remove(&self, folder: &str, path: &str) -> Io<()> {
        let folder = self.folder(folder)?;
        let gone = match path {
            "" => std::fs::remove_dir_all(folder),
            path => std::fs::remove_file(folder.join(path)),
        };
        match gone {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    fn folders(&self) -> Io<Vec<Folder>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(self.work.join("chats"))?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let mut at = entry.metadata().map_or(0, |m| changed(&m));
            for inside in std::fs::read_dir(entry.path()).into_iter().flatten() {
                at = at.max(inside?.metadata().map_or(0, |m| changed(&m)));
            }
            found.push(Folder { name, at });
        }
        Ok(found)
    }
}

// The workspace's temporary directory is on the same disk, outside the
// chat folders. A disconnect or a cancelled job drops just this draft.
struct Draft {
    path: PathBuf,
    id: (u64, u64),
}

impl Drop for Draft {
    fn drop(&mut self) {
        if self
            .path
            .symlink_metadata()
            .is_ok_and(|m| (m.dev(), m.ino()) == self.id)
        {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

async fn receive_file(line: &mut Line, tmp: &Path, path: &Path, size: u64) -> Io<()> {
    use crate::files::{open_writer, rename, rename_new, same_after_rename, version};
    use std::fs::{OpenOptions, Permissions};
    use std::os::fd::AsRawFd;

    let parent = path
        .parent()
        .ok_or_else(|| Error::other("missing parent"))?;
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
        .open(parent)?;
    let dir_meta = dir.metadata()?;
    let pinned = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
    let to = pinned.join(
        path.file_name()
            .ok_or_else(|| Error::other("missing filename"))?,
    );
    let current = || identity(parent) == Some((dir_meta.dev(), dir_meta.ino()));
    let matches = |path: &Path, expected: &std::fs::Metadata| {
        path.symlink_metadata().is_ok_and(|m| {
            same_after_rename(expected, &m)
                && (
                    expected.nlink(),
                    expected.mode(),
                    expected.uid(),
                    expected.gid(),
                ) == (m.nlink(), m.mode(), m.uid(), m.gid())
        })
    };

    // Keep the old contents available to readers throughout the transfer.
    // Check write permission without truncating or splitting aliases.
    let old = match OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&to)
    {
        Ok(file) => {
            let m = file.metadata()?;
            if !m.is_file() || m.nlink() != 1 {
                return Err(Error::other("cannot replace this file"));
            }
            Some(m)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let name = tmp.join(crate::auth::random_hex().map_err(Error::other)?);
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&name)?;
    let m = file.metadata()?;
    let draft = Draft {
        path: name,
        id: (m.dev(), m.ino()),
    };
    let mut file = tokio::fs::File::from_std(file);
    if tokio::io::copy(&mut line.take(size), &mut file).await? != size {
        return Err(Error::other("the file came only in part"));
    }
    file.flush().await?;
    if let Some(m) = &old {
        file.set_permissions(Permissions::from_mode(m.mode() & 0o777))
            .await?;
    }
    file.sync_all().await?;
    let saved = file.metadata().await?;
    // Close our write handle before publishing the new inode to other writers.
    drop(file);
    if saved.len() != size
        || saved.nlink() != 1
        || crate::files::version(&draft.path.symlink_metadata()?) != crate::files::version(&saved)
    {
        return Err(Error::other("the draft changed during the transfer"));
    }
    if !current() {
        return Err(Error::other(
            "the destination folder changed during the transfer",
        ));
    }
    let Some(old) = old else {
        rename_new(&draft.path, &to)?;
        return if current() && matches(&to, &saved) {
            Ok(())
        } else {
            Err(Error::other(
                "the destination changed during the save. Check the original folder.",
            ))
        };
    };
    // A concurrent fork can briefly inherit the write handle used to check
    // permissions. Give it a chance to close before we touch either name.
    if open_writer(&to) == Some(true) {
        sleep(Duration::from_millis(12)).await;
    }
    match open_writer(&to) {
        Some(false) => {}
        Some(true) => return Err(Error::other("the file is still open for writing")),
        None => {
            return Err(Error::other(
                "cannot check for another writer. Save under a different name",
            ));
        }
    }
    if !current() || version(&to.symlink_metadata()?) != version(&old) {
        return Err(Error::other("the file changed during the transfer"));
    }
    #[cfg(test)]
    if let Some(action) = BEFORE_WORKSPACE_EXCHANGE.take() {
        action();
    }
    rename(&draft.path, &to, libc::RENAME_EXCHANGE)?;
    // A writer that already has the old file open can still finish after
    // exchange. Discard its inode only on a definite idle result.
    let displaced = draft.path.symlink_metadata();
    if matches(&draft.path, &old)
        && open_writer(&draft.path) == Some(false)
        && matches(&draft.path, &old)
        && current()
        && matches(&to, &saved)
        && std::fs::remove_file(&draft.path).is_ok()
    {
        return Ok(());
    }
    if let Ok(displaced) = displaced
        && matches(&to, &saved)
        && draft
            .path
            .symlink_metadata()
            .is_ok_and(|m| (m.dev(), m.ino()) == (displaced.dev(), displaced.ino()))
        && rename(&draft.path, &to, libc::RENAME_EXCHANGE).is_ok()
        && matches(&draft.path, &saved)
        && to
            .symlink_metadata()
            .is_ok_and(|m| (m.dev(), m.ino()) == (displaced.dev(), displaced.ino()))
    {
        return Err(Error::other(
            "the file or destination changed or is still open for writing",
        ));
    }

    // Only on a contested rollback, leave the displaced entry recoverable
    // alongside the selected destination. Draft::drop only unlinks our upload.
    let recovery = format!(
        "Recovered {}",
        draft.path.file_name().unwrap().to_string_lossy()
    );
    if draft
        .path
        .symlink_metadata()
        .is_ok_and(|m| (m.dev(), m.ino()) != draft.id)
        && rename_new(&draft.path, &pinned.join(&recovery)).is_ok()
    {
        return Err(Error::other(format!(
            "the save conflicted. Check {recovery} in the original folder"
        )));
    }
    Err(Error::other(
        "the save conflicted. Check the original folder and workspace temporary files",
    ))
}

async fn send_file(line: &mut Line, file: std::fs::File) -> Io<()> {
    // A generator may replace the name at any time. Announce the size of
    // the very file we will read, even if the name now refers to another.
    let before = file.metadata()?;
    let size = before.len();
    let mut file = tokio::fs::File::from_std(file);
    // Keep the byte framing. Withhold the last byte until we know
    // the whole read was stable. After the header, failure means hanging up.
    let version = Some(crate::files::version(&before));
    if say(line, &Answer::File { size, version }).await.is_err() || size == 0 {
        return Ok(());
    }
    let prefix = tokio::io::copy(&mut (&mut file).take(size - 1), line).await;
    let mut last = [0];
    if prefix.ok() == Some(size - 1)
        && file.read_exact(&mut last).await.is_ok()
        && let Ok(after) = file.metadata().await
        && crate::files::version(&before) == crate::files::version(&after)
    {
        let _ = line.write_all(&last).await;
    }
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn interrupted_writes_drop_only_the_private_draft() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("report.txt");
    let tmp = dir.path().join("tmp");
    std::fs::create_dir(&tmp).unwrap();
    for exists in [false, true] {
        if exists {
            std::fs::write(&path, "original report").unwrap();
        }
        let before = path.metadata().ok().as_ref().map(crate::files::version);
        for cancel in [false, true] {
            let (mut sender, receiver) = UnixStream::pair().unwrap();
            sender.write_all(b"half").await.unwrap();
            {
                let mut line = Line::new(receiver);
                let write = receive_file(&mut line, &tmp, &path, 12);
                tokio::pin!(write);
                tokio::select! {
                    biased;
                    _ = &mut write => panic!("missing bytes"),
                    _ = std::future::ready(()) => {}
                }
                assert_eq!(
                    path.metadata().ok().as_ref().map(crate::files::version),
                    before
                );
                assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 1);
                drop(sender);
                if !cancel {
                    assert!(write.await.is_err());
                }
            }
            assert_eq!(
                path.metadata().ok().as_ref().map(crate::files::version),
                before
            );
            assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
        }
    }
    assert_eq!(std::fs::read(path).unwrap(), b"original report");
}

#[cfg(test)]
thread_local! {
    static BEFORE_WORKSPACE_EXCHANGE: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
#[tokio::test]
async fn workspace_exchange_preserves_a_save_after_the_final_check() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().join("tmp");
    std::fs::create_dir(&tmp).unwrap();
    let path = dir.path().join("report");
    std::fs::write(&path, "original").unwrap();
    let next = dir.path().join("next");
    std::fs::write(&next, "competing").unwrap();
    let target = path.clone();
    BEFORE_WORKSPACE_EXCHANGE.set(Some(Box::new(move || {
        std::fs::rename(next, target).unwrap()
    })));
    let (mut sender, receiver) = UnixStream::pair().unwrap();
    sender.write_all(b"new").await.unwrap();
    assert!(
        receive_file(&mut Line::new(receiver), &tmp, &path, 3)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(path).unwrap(), b"competing");
    assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0);
}

#[cfg(test)]
#[tokio::test]
async fn workspace_upload_keeps_its_selected_parent_and_respects_an_open_writer() {
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().join("tmp");
    let album = dir.path().join("Album");
    let archive = dir.path().join("Archive");
    std::fs::create_dir(&tmp).unwrap();
    std::fs::create_dir(&album).unwrap();
    let path = album.join("report");
    for replace_parent in [true, false] {
        let mut writer = if replace_parent {
            None
        } else {
            std::fs::write(&path, "old").unwrap();
            Some(std::fs::OpenOptions::new().write(true).open(&path).unwrap())
        };
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        let mut line = Line::new(receiver);
        let write = receive_file(&mut line, &tmp, &path, 3);
        tokio::pin!(write);
        tokio::select! {
            biased;
            _ = &mut write => panic!("no bytes sent yet"),
            _ = std::future::ready(()) => {}
        }
        if replace_parent {
            std::fs::rename(&album, &archive).unwrap();
            std::fs::create_dir(&album).unwrap();
        } else if crate::files::open_writer(&path) != Some(true) {
            // Leases are optional on the host filesystem.
            return;
        }
        sender.write_all(b"new").await.unwrap();
        assert!(write.await.is_err());
        if let Some(writer) = writer.as_mut() {
            writer.write_all(b"edit").unwrap();
            writer.sync_all().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"edit");
        } else {
            assert!(!path.exists() && !archive.join("report").exists());
        }
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
    }
}

#[cfg(test)]
#[tokio::test]
async fn workspace_upload_keeps_an_open_write_only_file() {
    use std::{io::Write, os::unix::fs::PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().join("tmp");
    std::fs::create_dir(&tmp).unwrap();
    let path = dir.path().join("report");
    std::fs::write(&path, "original").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o200)).unwrap();
    let mut writer = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    let (mut sender, receiver) = UnixStream::pair().unwrap();
    sender.write_all(b"new").await.unwrap();
    let result = receive_file(&mut Line::new(receiver), &tmp, &path, 3).await;
    writer.write_all(b" edit").unwrap();
    writer.sync_all().unwrap();
    drop(writer);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"original edit");
    assert!(result.is_err());
    assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0);
}

#[cfg(test)]
#[tokio::test]
async fn a_workspace_upload_does_not_replace_a_save_during_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note");
    let tmp = dir.path().join("tmp");
    std::fs::create_dir(&tmp).unwrap();
    for exists in [false, true] {
        if exists {
            std::fs::write(&path, "original").unwrap();
        }
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        let mut line = Line::new(receiver);
        let write = receive_file(&mut line, &tmp, &path, 3);
        tokio::pin!(write);
        tokio::select! {
            biased;
            _ = &mut write => panic!("no bytes sent yet"),
            _ = std::future::ready(()) => {}
        }
        std::fs::write(&path, "other save").unwrap();
        sender.write_all(b"new").await.unwrap();
        assert!(write.await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"other save");
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
    }
}

#[cfg(test)]
#[tokio::test]
async fn reads_the_size_of_the_open_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("draft");
    let next = dir.path().join("ready");
    for data in [b"new-result".as_slice(), b"\xff", b""] {
        std::fs::write(&path, "old").unwrap();
        assert_eq!(path.metadata().unwrap().len(), 3);
        std::fs::write(&next, data).unwrap();
        std::fs::rename(&next, &path).unwrap();
        let file = crate::files::open_below(dir.path(), "draft").unwrap();
        std::fs::write(&next, "last").unwrap();
        std::fs::rename(&next, &path).unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        send_file(&mut Line::new(a), file).await.unwrap();
        let mut receiver = Line::new(b);
        assert!(matches!(
            hear(&mut receiver).await,
            Ok(Answer::File { size, .. }) if size == data.len() as u64
        ));
        let mut bytes = Vec::new();
        receiver.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes, data);
    }
}

#[cfg(test)]
#[tokio::test]
async fn same_length_rewrite_during_keep_is_incomplete() {
    change_during_keep(4 << 20).await;
}

#[cfg(test)]
#[tokio::test]
async fn shrinking_during_keep_is_incomplete() {
    change_during_keep(3).await;
}

#[cfg(test)]
async fn change_during_keep(new_length: usize) {
    use std::io::Write;
    use tokio_util::io::ReaderStream;

    let dir = tempfile::tempdir().unwrap();
    let files = crate::files::Files::new(dir.path());
    let path = dir.path().join("draft");
    // More than the socket can buffer. Rewrite in place after bytes arrive.
    let bytes = 4 << 20;
    std::fs::write(&path, vec![b'a'; bytes]).unwrap();
    let file = crate::files::open_below(dir.path(), "draft").unwrap();
    let (a, b) = UnixStream::pair().unwrap();
    let sending = async move { send_file(&mut Line::new(a), file).await.unwrap() };
    let keeping = async {
        let mut line = Line::new(b);
        let Answer::File { size, .. } = hear(&mut line).await.unwrap() else {
            panic!()
        };
        assert_eq!(size, bytes as u64);
        assert!(!line.fill_buf().await.unwrap().is_empty());
        let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        writer.write_all(&vec![b'b'; new_length]).unwrap();
        writer.set_len(new_length as u64).unwrap();
        writer.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        let body = axum::body::Body::from_stream(ReaderStream::new(line.take(size)));
        assert!(files.keep("From chats/draft", body, size).await.is_err());
    };
    tokio::join!(sending, keeping);
    assert!(!files.root().join("From chats/draft").exists());
    assert_eq!(std::fs::read(path).unwrap(), vec![b'b'; new_length]);
}

fn changed(meta: &std::fs::Metadata) -> i64 {
    let at = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The files that someone would want to see: no hidden ones, and nothing out of
/// folders full of other people's code.
fn gather(top: &Path, folder: &Path, found: &mut Vec<Found>) {
    const SKIP: [&str; 4] = ["node_modules", "__pycache__", "venv", "target"];
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if found.len() >= 500 || name.starts_with('.') || SKIP.contains(&&*name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let path = entry.path();
        if meta.is_dir() {
            gather(top, &path, found);
        } else if let (true, Ok(path)) = (meta.is_file(), path.strip_prefix(top)) {
            found.push(Found {
                path: path.to_string_lossy().into_owned(),
                size: meta.len(),
                at: changed(&meta),
                version: Some(crate::files::version(&meta)),
            });
        }
    }
}

/// One connection of a program's, handed on to Trove.
async fn out(mut program: TcpStream, hub: PathBuf, pass: String) {
    let Ok(stream) = UnixStream::connect(hub).await else {
        return;
    };
    let mut line = BufReader::new(stream);
    if say(&mut line, &Hello::Online(pass)).await.is_ok() {
        let _ = copy_bidirectional(&mut program, &mut line).await;
    }
}
