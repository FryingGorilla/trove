//! Where a model in a chat runs scripts and keeps files without asking each
//! time: a closed-off place on the server, made by `deploy/workspace.sh`.
//! Nothing of Trove's, the server's or the home network's is in reach there.
//!
//! The program inside (`inside`) has no network. It calls Trove over a socket in
//! a folder that it cannot change, and is handed its jobs there. A command gets
//! on the internet only while Trove lets it, and only through Trove
//! (`internet`). What comes from in there is never trusted.
mod files;
mod filter;
pub mod inside;
mod internet;
pub use files::routes;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

/// What the program inside is asked to do.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Order {
    Run {
        folder: String,
        command: String,
        seconds: u64,
        /// The pass with which it may use the internet.
        online: Option<String>,
    },
    Read {
        folder: String,
        path: String,
    },
    /// The bytes follow.
    Write {
        folder: String,
        path: String,
        size: u64,
    },
    List {
        folder: String,
    },
    /// One thing in a folder, or all of it if `path` is empty.
    Remove {
        folder: String,
        path: String,
    },
    Folders,
}

/// What it answers.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Answer {
    /// What a running command wrote last.
    Says(String),
    Ran(Ran),
    /// The bytes follow.
    File {
        size: u64,
        // Older workspaces only announce the size.
        version: Option<String>,
    },
    Files(Vec<Found>),
    Folders(Vec<Folder>),
    Done,
    No(String),
}

/// The first line of every connection from inside.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Hello {
    /// It waits for a job. `has` lists the programs that are there.
    Ready { has: String },
    /// A program in there wants out, with this pass.
    Online(String),
}

/// How a command went.
#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Ran {
    /// What it wrote, without the middle if that was a lot.
    pub output: String,
    pub code: Option<i32>,
    /// Why it was stopped, if it was.
    pub stopped: String,
    pub seconds: f64,
    /// The sites it reached. Trove's own word, never the program's.
    #[serde(skip)]
    pub went: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Found {
    pub path: String,
    pub size: u64,
    /// When it was last changed, in seconds since 1970.
    pub at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Folder {
    pub name: String,
    pub at: i64,
}

type Line = BufReader<UnixStream>;

/// The longest line either side takes.
const LINE: u64 = 4 << 20;
/// Connections from inside at one time, so that nothing in there can use up
/// what Trove needs itself.
const ROOM: usize = 64;

/// Reads one line. An empty one means that the other side is gone.
async fn hear<T: DeserializeOwned>(line: &mut Line) -> Result<T, String> {
    let mut text = Vec::new();
    (&mut *line)
        .take(LINE)
        .read_until(b'\n', &mut text)
        .await
        .map_err(|e| e.to_string())?;
    if text.is_empty() {
        return Err("the workspace stopped in the middle of it".into());
    }
    serde_json::from_slice(&text).map_err(|e| format!("the workspace answered oddly: {e}"))
}

async fn say(line: &mut Line, what: &impl Serialize) -> Result<(), String> {
    let mut text = serde_json::to_vec(what).map_err(|e| e.to_string())?;
    text.push(b'\n');
    line.write_all(&text).await.map_err(|e| e.to_string())
}

/// Names a chat's folder: made by the page, so nothing else is let through.
pub fn is_folder(name: &str) -> bool {
    (8..=32).contains(&name.len()) && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Someone inside, on the line.
struct Caller {
    line: Line,
    _room: OwnedSemaphorePermit,
}

impl Caller {
    /// It waits for a job and has nothing to say, so anything to read is the end.
    fn there(&self) -> bool {
        let read = self.line.get_ref().try_read(&mut [0; 1]);
        matches!(read, Err(e) if e.kind() == ErrorKind::WouldBlock)
    }
}

struct Outing {
    over: CancellationToken,
    went: BTreeSet<String>,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Caller>,
    seen: Option<Instant>,
    has: String,
    /// The commands that may use the internet now, by their pass.
    out: HashMap<String, Outing>,
}

struct Hub {
    dir: PathBuf,
    state: Mutex<State>,
    came: Notify,
    room: Arc<Semaphore>,
}

#[derive(Clone)]
pub struct Workspace(Arc<Hub>);

/// Lets one command onto the internet for as long as this is kept.
struct Pass {
    hub: Arc<Hub>,
    name: String,
}

impl Drop for Pass {
    fn drop(&mut self) {
        if let Some(outing) = self.hub.state().out.remove(&self.name) {
            outing.over.cancel();
        }
    }
}

impl Hub {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self) -> std::io::Result<UnixListener> {
        std::fs::create_dir_all(&self.dir)?;
        // The user inside is another one: it may reach the socket, and no more.
        std::fs::set_permissions(&self.dir, PermissionsExt::from_mode(0o711))?;
        let socket = self.dir.join("hub.sock");
        match std::fs::remove_file(&socket) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, PermissionsExt::from_mode(0o666))?;
        Ok(listener)
    }

    async fn meet(self: Arc<Self>, mut caller: Caller) {
        let hello = timeout(Duration::from_secs(10), hear::<Hello>(&mut caller.line)).await;
        match hello {
            Ok(Ok(Hello::Ready { has })) => {
                let mut state = self.state();
                state.seen = Some(Instant::now());
                state.has = has.chars().take(2000).collect();
                // The program inside has one line waiting. More are not from it.
                if state.waiting.len() >= 4 {
                    state.waiting.pop_front();
                }
                state.waiting.push_back(caller);
                drop(state);
                self.came.notify_waiters();
            }
            Ok(Ok(Hello::Online(pass))) => {
                let over = self.state().out.get(&pass).map(|o| o.over.clone());
                let Some(over) = over else { return };
                let went = |host: &str| {
                    if let Some(outing) = self.state().out.get_mut(&pass)
                        && outing.went.len() < 50
                    {
                        outing.went.insert(host.into());
                    }
                };
                tokio::select! {
                    _ = internet::serve(&mut caller.line, went) => {}
                    () = over.cancelled() => {}
                }
            }
            _ => {}
        }
    }
}

impl Workspace {
    pub fn new(dir: &Path) -> Workspace {
        Workspace(Arc::new(Hub {
            dir: dir.join("workspace"),
            state: Mutex::default(),
            came: Notify::new(),
            room: Arc::new(Semaphore::new(ROOM)),
        }))
    }

    /// Takes calls from inside, for as long as Trove runs.
    pub async fn run(self) {
        let listener = match self.0.open() {
            Ok(listener) => listener,
            Err(e) => return crate::log::error("workspace", &e.to_string()),
        };
        while let Ok(room) = self.0.room.clone().acquire_owned().await {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let line = BufReader::new(stream);
                    let caller = Caller { line, _room: room };
                    tokio::spawn(self.0.clone().meet(caller));
                }
                Err(_) => sleep(Duration::from_secs(1)).await,
            }
        }
    }

    /// Whether this server has a workspace, and what is installed in it.
    pub fn there(&self) -> Option<String> {
        let mut state = self.0.state();
        state.waiting.retain(Caller::there);
        // While it takes one job, its next line is on the way.
        let lately = state.seen.is_some_and(|s| s.elapsed().as_secs() < 5);
        (lately || !state.waiting.is_empty()).then(|| state.has.clone())
    }

    async fn caller(&self) -> Result<Caller, String> {
        let waiting = async {
            loop {
                let came = self.0.came.notified();
                while let Some(caller) = {
                    let mut state = self.0.state();
                    state.waiting.pop_front()
                } {
                    if caller.there() {
                        return caller;
                    }
                }
                came.await;
            }
        };
        timeout(Duration::from_secs(10), waiting)
            .await
            .map_err(|_| "the workspace does not answer".into())
    }

    /// Hands a job to the program inside.
    async fn order(&self, order: &Order) -> Result<Caller, String> {
        let mut problem = String::new();
        for _ in 0..3 {
            let mut caller = self.caller().await?;
            match say(&mut caller.line, order).await {
                Ok(()) => return Ok(caller),
                // It hung up just before: it never got the job.
                Err(why) => problem = why,
            }
        }
        Err(problem)
    }

    async fn answer(&self, order: &Order) -> Result<(Caller, Answer), String> {
        let mut caller = self.order(order).await?;
        match timeout(Duration::from_secs(60), hear(&mut caller.line)).await {
            Ok(Ok(Answer::No(why))) => Err(why),
            Ok(Ok(answer)) => Ok((caller, answer)),
            Ok(Err(why)) => Err(why),
            Err(_) => Err("the workspace took too long".into()),
        }
    }

    /// Runs a command in a chat's folder. Dropping this stops it. `says` hears
    /// what it writes meanwhile, a line now and then.
    pub async fn command(
        &self,
        folder: &str,
        command: &str,
        seconds: u64,
        online: bool,
        mut says: impl FnMut(String),
    ) -> Result<Ran, String> {
        let pass = match online {
            true => {
                let name = crate::auth::random_hex()?;
                let outing = Outing {
                    over: CancellationToken::new(),
                    went: BTreeSet::new(),
                };
                self.0.state().out.insert(name.clone(), outing);
                let hub = self.0.clone();
                Some(Pass { hub, name })
            }
            false => None,
        };
        let order = Order::Run {
            folder: folder.into(),
            command: command.into(),
            seconds,
            online: pass.as_ref().map(|p| p.name.clone()),
        };
        let mut caller = self.order(&order).await?;
        let ran = async {
            loop {
                match hear(&mut caller.line).await? {
                    Answer::Says(line) => says(line),
                    Answer::Ran(ran) => return Ok(ran),
                    Answer::No(why) => return Err(why),
                    _ => return Err("the workspace answered oddly".to_string()),
                }
            }
        };
        // It keeps the time itself; this is for when it does not.
        let mut ran = timeout(Duration::from_secs(seconds + 30), ran)
            .await
            .map_err(|_| "the workspace took too long")??;
        if let Some(pass) = &pass
            && let Some(outing) = self.0.state().out.get(&pass.name)
        {
            ran.went = outing.went.iter().cloned().collect();
        }
        Ok(ran)
    }

    /// A file's size, and its bytes to read.
    pub async fn read(
        &self,
        folder: &str,
        path: &str,
    ) -> Result<(u64, impl AsyncRead + Send + Unpin + use<>), String> {
        let (size, _, bytes) = self.read_version(folder, path).await?;
        Ok((size, bytes))
    }

    pub(crate) async fn read_version(
        &self,
        folder: &str,
        path: &str,
    ) -> Result<(u64, Option<String>, impl AsyncRead + Send + Unpin + use<>), String> {
        let (folder, path) = (folder.into(), path.into());
        let (caller, answer) = self.answer(&Order::Read { folder, path }).await?;
        match answer {
            Answer::File { size, version } => Ok((size, version, Bytes(caller).take(size))),
            _ => Err("the workspace answered oddly".into()),
        }
    }

    pub async fn write(
        &self,
        folder: &str,
        path: &str,
        size: u64,
        bytes: &mut (impl AsyncRead + Unpin),
    ) -> Result<(), String> {
        let (folder, path) = (folder.into(), path.into());
        let order = Order::Write { folder, path, size };
        let mut caller = self.order(&order).await?;
        // Drop the socket on a failed or short send. The receiver is still
        // waiting for the missing bytes and cannot send a reply yet.
        let sent = tokio::io::copy(&mut bytes.take(size), &mut caller.line)
            .await
            .map_err(|e| e.to_string())?;
        if sent != size {
            return Err("the file came only in part".into());
        }
        match hear(&mut caller.line).await {
            Ok(Answer::Done) => Ok(()),
            Ok(Answer::No(why)) | Err(why) => Err(why),
            Ok(_) => Err("the workspace answered oddly".into()),
        }
    }

    pub async fn list(&self, folder: &str) -> Result<Vec<Found>, String> {
        let folder = folder.into();
        match self.answer(&Order::List { folder }).await?.1 {
            Answer::Files(found) => Ok(found),
            _ => Err("the workspace answered oddly".into()),
        }
    }

    /// Removes one file, or with an empty path everything in the folder.
    pub async fn remove(&self, folder: &str, path: &str) -> Result<(), String> {
        let (folder, path) = (folder.into(), path.into());
        let order = Order::Remove { folder, path };
        self.answer(&order).await.map(|_| ())
    }

    pub async fn folders(&self) -> Result<Vec<Folder>, String> {
        match self.answer(&Order::Folders).await?.1 {
            Answer::Folders(found) => Ok(found),
            _ => Err("the workspace answered oddly".into()),
        }
    }
}

/// Keeps the caller's place while its bytes are read. The outer take(size)
/// supplies EOF at the announced length. An earlier hangup means the file
/// changed or the transfer failed, even if the prefix was valid text.
struct Bytes(Caller);

impl AsyncRead for Bytes {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let room = buf.remaining();
        std::task::ready!(std::pin::Pin::new(&mut self.0.line).poll_read(cx, buf))?;
        if room != 0 && buf.remaining() == room {
            return std::task::Poll::Ready(Err(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "the file came only in part",
            )));
        }
        std::task::Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
impl Workspace {
    pub(crate) async fn answer_read(&self, size: u64, bytes: &[u8]) {
        let (a, b) = UnixStream::pair().unwrap();
        self.0.state().waiting.push_back(Caller {
            line: Line::new(a),
            _room: self.0.room.clone().try_acquire_owned().unwrap(),
        });
        self.0.came.notify_waiters();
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
        line.write_all(bytes).await.unwrap();
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpStream;

    use super::*;

    const CHAT: &str = "0123456789ab";

    /// Trove's side and the inside, which here is not closed off.
    pub(super) fn open() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path());
        tokio::spawn(workspace.clone().run());
        let (hub, work) = (dir.path().join("workspace/hub.sock"), dir.path().into());
        tokio::spawn(async move { inside::serve(hub, work).await.unwrap() });
        (dir, workspace)
    }

    async fn quick(workspace: &Workspace, command: &str) -> Ran {
        let ran = workspace.command(CHAT, command, 20, false, |_| {}).await;
        ran.unwrap()
    }

    #[tokio::test]
    async fn without_pidfds_or_other_recent_calls() {
        filter::old_kernel();
        let (_dir, workspace) = open();
        // Spawn and wait, open the proxy, and pick up the file without statx.
        let command = "test -n \"$http_proxy\" && (echo hello > greeting)";
        let ran = workspace
            .command(CHAT, command, 10, true, |_| {})
            .await
            .unwrap();
        assert_eq!(ran.code, Some(0), "{}", ran.output);
        let found = workspace.list(CHAT).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((&*found[0].path, found[0].size), ("greeting", 6));
    }

    /// All commands in this test stay in their chat directory. Another test
    /// runner can issue identical commands in its own temporary directory.
    fn alive(dir: &tempfile::TempDir) -> usize {
        use std::os::unix::fs::MetadataExt;
        let here = dir.path().join("chats").join(CHAT).metadata().unwrap();
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .join("cwd")
                    .metadata()
                    .is_ok_and(|cwd| cwd.dev() == here.dev() && cwd.ino() == here.ino())
            })
            .count()
    }

    #[tokio::test]
    async fn commands_run_and_leave_nothing_behind() {
        let (dir, workspace) = open();
        let ran = quick(
            &workspace,
            "echo hi; echo oops >&2; echo kept > a.txt; exit 3",
        )
        .await;
        assert_eq!((ran.output.as_str(), ran.code), ("hi\noops", Some(3)));
        assert_eq!(ran.stopped, "");
        assert!(workspace.there().is_some());
        // The next one starts in the same place.
        assert_eq!(quick(&workspace, "cat a.txt").await.output, "kept");

        // What it leaves running ends with it, also what hides in a session of
        // its own.
        let left = "setsid sleep 987.25 & sleep 987.5 & echo started";
        let ran = quick(&workspace, left).await;
        assert_eq!((ran.output.as_str(), ran.code), ("started", Some(0)));
        assert_eq!(alive(&dir), 0);

        // Its time.
        let slow = workspace.command(CHAT, "echo one; sleep 986.5; echo two", 1, false, |_| {});
        let ran = slow.await.unwrap();
        assert_eq!((ran.output.as_str(), ran.code), ("one", None));
        assert!(ran.stopped.contains("time"), "{}", ran.stopped);
        assert_eq!(alive(&dir), 0);

        // Two at once do not end each other.
        let (first, second) = tokio::join!(
            quick(&workspace, "sleep 1; echo first"),
            quick(&workspace, "echo second")
        );
        assert_eq!((&*first.output, &*second.output), ("first", "second"));

        // Nobody waits for it any more.
        let hung = workspace.command(CHAT, "sleep 985.5", 60, false, |_| {});
        assert!(timeout(Duration::from_millis(700), hung).await.is_err());
        sleep(Duration::from_millis(500)).await;
        assert_eq!(alive(&dir), 0);
    }

    #[tokio::test]
    async fn long_output_loses_its_middle() {
        let (_dir, workspace) = open();
        let ran = quick(&workspace, "seq 1 20000; printf 'bar 1\\rbar 2\\rbar 3\\n'").await;
        assert!(ran.output.starts_with("1\n2\n3\n"));
        assert!(
            ran.output.ends_with("19999\n20000\nbar 3"),
            "{}",
            ran.output
        );
        assert!(ran.output.contains("bytes left out"));
        assert!(ran.output.len() < 31_000);

        let mut heard = Vec::new();
        let says = |line| heard.push(line);
        let talks = "echo step 1; sleep 1.2; echo step 2; sleep 1.2";
        workspace
            .command(CHAT, talks, 9, false, says)
            .await
            .unwrap();
        assert_eq!(heard, ["step 1", "step 2"]);
    }

    #[tokio::test]
    async fn an_interrupted_sender_does_not_wait_for_the_receiver() {
        let (_dir, workspace) = open();
        let chunks = tokio_stream::iter([
            Ok(&b"part"[..]),
            Err(std::io::Error::from(ErrorKind::ConnectionReset)),
        ]);
        let mut bytes = tokio_util::io::StreamReader::new(chunks);
        let write = workspace.write(CHAT, "report", 12, &mut bytes);
        assert!(
            timeout(Duration::from_secs(3), write)
                .await
                .unwrap()
                .is_err()
        );
        assert!(workspace.list(CHAT).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn file_eof_must_match_the_announced_size() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path());
        for size in [0, 5, 6, 7] {
            let (read, ()) = tokio::join!(
                workspace.read(CHAT, "picture.png"),
                workspace.answer_read(size, b"123456"),
            );
            let (length, mut file) = read.unwrap();
            assert_eq!(length, size);
            let mut bytes = Vec::new();
            let result = file.read_to_end(&mut bytes).await;
            if size > 6 {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::UnexpectedEof);
            } else {
                assert_eq!(result.unwrap(), size as usize);
                assert_eq!(bytes, &b"123456"[..size as usize]);
            }
        }
    }

    #[tokio::test]
    async fn files_go_in_and_out() {
        let (_dir, workspace) = open();
        let text = b"a line\n".repeat(20_000);
        let mut bytes = &text[..];
        let size = text.len() as u64;
        workspace
            .write(CHAT, "deep/er/a.txt", size, &mut bytes)
            .await
            .unwrap();
        assert!(
            quick(&workspace, "wc -c < deep/er/a.txt")
                .await
                .output
                .trim()
                == "140000"
        );
        let (found, mut file) = workspace.read(CHAT, "deep/er/a.txt").await.unwrap();
        let mut back = Vec::new();
        file.read_to_end(&mut back).await.unwrap();
        assert_eq!((found, back), (size, text));

        quick(
            &workspace,
            "mkdir .git node_modules; touch .git/x node_modules/y; mkfifo pipe",
        )
        .await;
        let list = workspace.list(CHAT).await.unwrap();
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!((&*list[0].path, list[0].size), ("deep/er/a.txt", size));

        // Things that are no files do not hold it up.
        for path in ["pipe", "deep", "/dev/zero", "nothing"] {
            assert!(workspace.read(CHAT, path).await.is_err(), "{path}");
        }
        assert!(workspace.list("../../etc").await.is_err());
        assert_eq!(workspace.folders().await.unwrap()[0].name, CHAT);
        workspace.remove(CHAT, "deep/er/a.txt").await.unwrap();
        assert!(workspace.list(CHAT).await.unwrap().is_empty());
        workspace.remove(CHAT, "").await.unwrap();
        assert!(workspace.folders().await.unwrap().is_empty());
        workspace.remove(CHAT, "").await.unwrap();
    }

    #[tokio::test]
    async fn only_a_pass_opens_the_internet() {
        let (dir, workspace) = open();
        assert_eq!(
            quick(&workspace, "echo ${http_proxy:-none}").await.output,
            "none"
        );

        let port = Arc::new(Mutex::new(0));
        let heard = port.clone();
        let says = move |line: String| {
            *heard.lock().unwrap() = line.rsplit(':').next().unwrap().parse().unwrap();
        };
        let command = workspace.command(CHAT, "echo $http_proxy; sleep 3", 9, true, says);
        let asking = async {
            sleep(Duration::from_millis(1500)).await;
            let port = *port.lock().unwrap();
            for asked in [
                "CONNECT 127.0.0.1:443 HTTP/1.1\r\n\r\n",
                "CONNECT 192.168.1.1:443 HTTP/1.1\r\n\r\n",
                "CONNECT 100.100.100.100:80 HTTP/1.1\r\n\r\n",
                "CONNECT 1.1.1.1:22 HTTP/1.1\r\n\r\n",
                "GET http://localhost/x HTTP/1.1\r\nHost: localhost\r\n\r\n",
            ] {
                let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                stream.write_all(asked.as_bytes()).await.unwrap();
                let mut answer = String::new();
                stream.read_to_string(&mut answer).await.unwrap();
                assert!(answer.starts_with("HTTP/1.1 403"), "{asked} {answer}");
            }
            port
        };
        let (ran, port) = tokio::join!(command, asking);
        assert!(ran.unwrap().went.is_empty());
        // Once it has ended, its way out is gone.
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());

        // Without a pass that counts, Trove hangs up.
        let hub = UnixStream::connect(dir.path().join("workspace/hub.sock"));
        let mut line = BufReader::new(hub.await.unwrap());
        say(&mut line, &Hello::Online("guess".into()))
            .await
            .unwrap();
        let _ = line
            .write_all(b"CONNECT example.org:443 HTTP/1.1\r\n\r\n")
            .await;
        let mut answer = String::new();
        let _ = line.read_to_string(&mut answer).await;
        assert_eq!(answer, "");
    }
}
