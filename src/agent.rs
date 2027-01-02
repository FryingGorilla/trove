//! `trove agent` runs on the PC. It lets the server use the PC's model server,
//! keeps the PC awake only while it answers, and puts it back to sleep if it was
//! woken just for that and nobody touched it. It starts at boot, so all of this
//! works before anyone has logged in.
use std::ffi::{OsStr, OsString};
use std::net::SocketAddr;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::time::Instant;
use tokio_stream::StreamExt;

/// How long a PC woken for a chat stays up after the last reply.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// A wake signal only counts as ours if the PC resumed or booted this recently.
const JUST_WOKE: Duration = Duration::from_secs(3 * 60);

/// How we learn that somebody has come to a PC that we woke.
enum Watcher {
    /// Someone is logged in to the desktop: swayidle reports their input.
    Input(Child),
    /// Nobody is yet: logging in is the sign.
    Login,
}

#[derive(Default)]
struct Power {
    answering: usize,
    /// Holds off sleep while `answering` is not zero.
    inhibitor: Option<Child>,
    last_use: Option<Instant>,
    resumed: Option<Instant>,
    /// Both clocks at the last look, to notice a resume.
    clock: Option<(f64, Instant)>,
    /// Set when we woke the PC.
    watcher: Option<Watcher>,
}

#[derive(Clone)]
struct Agent {
    token: Arc<str>,
    upstream: Arc<str>,
    http: reqwest::Client,
    power: Arc<Mutex<Power>>,
    /// The user's runtime directory, where the desktop puts its socket.
    runtime: Arc<Path>,
    /// Created when a person touches a PC that we woke.
    touched: Arc<PathBuf>,
}

/// Whether someone is logged in over SSH: a terminal counts as use of the PC.
fn ssh_in_use() -> bool {
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().any(|table| {
        std::fs::read_to_string(table).is_ok_and(|text| {
            text.lines().skip(1).any(|line| {
                let mut field = line.split_whitespace().skip(1);
                let ours = field.next().is_some_and(|local| local.ends_with(":0016"));
                // 01 is an established connection.
                ours && field.nth(1) == Some("01")
            })
        })
    })
}

/// Seconds since boot, including any spent asleep.
fn uptime() -> Option<f64> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    text.split_whitespace().next()?.parse().ok()
}

/// The desktop's Wayland socket, once somebody is logged in. We start before
/// that, so it is not in our environment.
fn desktop(runtime: &Path) -> Option<OsString> {
    std::fs::read_dir(runtime)
        .ok()?
        .flatten()
        .find(|entry| {
            entry.file_name().to_string_lossy().starts_with("wayland-")
                && entry.file_type().is_ok_and(|kind| kind.is_socket())
        })
        .map(|entry| entry.file_name())
}

fn helper(program: &str, args: &[&str], env: &[(&str, &OsStr)]) -> Option<Child> {
    Command::new(program)
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| eprintln!("{program}: {e}"))
        .ok()
}

impl Agent {
    fn power(&self) -> MutexGuard<'_, Power> {
        self.power.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notices resumes: the clock behind `Instant` stands still while asleep,
    /// the one behind /proc/uptime does not.
    fn look(&self) {
        let Some(uptime) = uptime() else {
            return;
        };
        let now = Instant::now();
        let mut power = self.power();
        if let Some((before, then)) = power.clock
            && uptime - before - (now - then).as_secs_f64() > 5.0
        {
            power.resumed = Some(now);
            power.watcher = None;
        }
        power.clock = Some((uptime, now));
    }

    /// The server says it has just woken us.
    fn woken(&self) {
        let mut power = self.power();
        // Woken from sleep, or switched on from off.
        let fresh = match power.resumed {
            Some(at) => at.elapsed() <= JUST_WOKE,
            None => uptime().is_some_and(|s| s <= JUST_WOKE.as_secs_f64()),
        };
        if power.watcher.is_some() || !fresh {
            return;
        }
        let _ = std::fs::remove_file(&*self.touched);
        power.watcher = match desktop(&self.runtime) {
            None => Some(Watcher::Login),
            Some(display) => {
                let touch = format!("touch '{}'", self.touched.display());
                // Without a watcher we cannot tell, and then we never suspend.
                helper(
                    "swayidle",
                    &["-w", "timeout", "1", "true", "resume", &touch],
                    &[("WAYLAND_DISPLAY", &display)],
                )
                .map(Watcher::Input)
            }
        };
        power.last_use = Some(Instant::now());
    }

    fn busy(&self) -> Busy {
        let mut power = self.power();
        power.answering += 1;
        if power.inhibitor.is_none() {
            power.inhibitor = helper(
                "systemd-inhibit",
                &[
                    "--what=sleep",
                    "--who=Trove",
                    "--why=Answering a chat",
                    "sleep",
                    "infinity",
                ],
                &[],
            );
        }
        Busy(self.clone())
    }

    /// Suspends a PC that we woke, once it has been left alone.
    async fn settle(&self) {
        {
            let mut power = self.power();
            let someone = match power.watcher.as_mut() {
                None => return,
                // If swayidle has stopped we can no longer tell: leave it on.
                Some(Watcher::Input(idle)) => {
                    !matches!(idle.try_wait(), Ok(None)) || self.touched.exists()
                }
                Some(Watcher::Login) => desktop(&self.runtime).is_some(),
            };
            if someone {
                // Someone is there: it is theirs now.
                power.watcher = None;
                return;
            }
            if ssh_in_use() {
                power.last_use = Some(Instant::now());
            }
            if power.answering > 0 || power.last_use.is_none_or(|t| t.elapsed() < IDLE) {
                return;
            }
        }
        // Refused while another program holds off sleep: tried again later.
        let done = Command::new("systemctl")
            .args(["suspend", "--check-inhibitors=yes"])
            .status()
            .await;
        if done.is_ok_and(|s| s.success()) {
            self.power().watcher = None;
        }
    }

    async fn watch(self) {
        loop {
            self.look();
            self.settle().await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
}

/// The system profile's other boot entries, and the one that is running.
#[derive(Serialize)]
struct Boot {
    modes: Vec<String>,
    current: String,
}

/// NixOS specialisations are the other modes. Which one is running shows in its
/// kernel command line, which outlasts rebuilds better than its store path.
fn boot_modes(profile: &Path, booted: &Path) -> Boot {
    let params = |dir: &Path| std::fs::read_to_string(dir.join("kernel-params")).ok();
    let running = params(booted);
    let mut modes = vec!["normal".to_string()];
    let mut current = "normal".to_string();
    for entry in std::fs::read_dir(profile.join("specialisation"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if running.is_some() && params(&entry.path()) == running && params(profile) != running {
            current.clone_from(&name);
        }
        modes.push(name);
    }
    modes[1..].sort();
    Boot { modes, current }
}

fn this_boot() -> Boot {
    boot_modes(
        Path::new("/nix/var/nix/profiles/system"),
        Path::new("/run/booted-system"),
    )
}

async fn boot() -> Json<Boot> {
    Json(this_boot())
}

#[derive(Deserialize)]
struct Switch {
    mode: String,
}

#[derive(Deserialize)]
struct LoginSession {
    class: String,
}

/// logind includes desktop, console and PAM SSH logins for every account.
fn login_present(output: &[u8]) -> Result<bool, ()> {
    let sessions: Vec<LoginSession> = serde_json::from_slice(output).map_err(|_| ())?;
    let mut present = false;
    for session in sessions {
        match session.class.as_str() {
            // The login screen and per-user service managers can run before login.
            "greeter" | "manager" | "manager-early" => {}
            // A closing login can still have running programs.
            "user" | "user-early" | "user-light" | "user-early-light" | "lock-screen"
            | "background" | "background-light" => present = true,
            _ => return Err(()),
        }
    }
    Ok(present)
}

async fn login_status() -> Result<bool, ()> {
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        Command::new("loginctl")
            .args(["--no-pager", "--json=short", "list-sessions"])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    login_present(&output.stdout)
}

/// Restarts the PC into another mode only when it is safe to do so.
async fn switch(State(agent): State<Agent>, Json(to): Json<Switch>) -> Response {
    let now = this_boot();
    if !now.modes.contains(&to.mode) {
        return (StatusCode::NOT_FOUND, "the PC has no such mode").into_response();
    }
    if now.current == to.mode {
        return StatusCode::NO_CONTENT.into_response();
    }
    let presence = login_status().await;
    if presence == Ok(true) || desktop(&agent.runtime).is_some() || ssh_in_use() {
        return (
            StatusCode::CONFLICT,
            "A login or session is still present. Close terminal tabs to this computer and sign out. Programs left running can also block restart.",
        )
            .into_response();
    }
    if presence.is_err() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Could not check who is logged in on the computer. Restart was refused.",
        )
            .into_response();
    }
    // A root service of the NixOS module, which this account may only start.
    let unit = format!("trove-boot@{}.service", to.mode);
    let started = Command::new("systemctl")
        .args(["start", "--no-block", &unit])
        .status()
        .await;
    match started {
        Ok(status) if status.success() => StatusCode::ACCEPTED.into_response(),
        _ => (StatusCode::BAD_GATEWAY, "the PC could not restart").into_response(),
    }
}

/// One reply in progress.
struct Busy(Agent);

impl Drop for Busy {
    fn drop(&mut self) {
        let mut power = self.0.power();
        power.answering -= 1;
        power.last_use = Some(Instant::now());
        if power.answering == 0 {
            power.inhibitor = None;
        }
    }
}

async fn check(State(agent): State<Agent>, request: Request, next: Next) -> Response {
    let given = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    // Compared in constant time.
    let right = given.is_some_and(|g| {
        g.len() == agent.token.len()
            && g.bytes()
                .zip(agent.token.bytes())
                .fold(0, |d, (a, b)| d | (a ^ b))
                == 0
    });
    if !right {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if request
        .headers()
        .get("x-trove-woke")
        .is_some_and(|v| v == "1")
    {
        // The resume may not have been noticed yet.
        agent.look();
        agent.woken();
    }
    next.run(request).await
}

fn pass(response: reqwest::Result<reqwest::Response>, busy: Option<Busy>) -> Response {
    let response = match response {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("model server: {e}")).into_response(),
    };
    let status = response.status();
    // `busy` lives as long as the reply is being sent.
    let body = response
        .bytes_stream()
        .map(move |chunk: reqwest::Result<Bytes>| {
            let _ = &busy;
            chunk
        });
    (status, Body::from_stream(body)).into_response()
}

async fn models(State(agent): State<Agent>) -> Response {
    let url = format!("{}/v1/models", agent.upstream);
    pass(agent.http.get(url).send().await, None)
}

async fn chat(State(agent): State<Agent>, headers: HeaderMap, body: Bytes) -> Response {
    let busy = agent.busy();
    let url = format!("{}/v1/chat/completions", agent.upstream);
    let mut request = agent.http.post(url).body(body);
    if let Some(kind) = headers.get(header::CONTENT_TYPE) {
        request = request.header(header::CONTENT_TYPE, kind);
    }
    pass(request.send().await, Some(busy))
}

/// Reads the shared secret, making it on first use.
fn token(path: &std::path::Path) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => return Ok(text.trim().to_string()),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(fail(e)),
    }
    let token = crate::auth::random_hex()?;
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(fail)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(fail)?;
    writeln!(file, "{token}").map_err(fail)?;
    Ok(token)
}

pub async fn run(addr: SocketAddr, upstream: String, token_file: PathBuf) -> Result<(), String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into());
    let runtime = PathBuf::from(runtime);
    let agent = Agent {
        token: token(&token_file)?.into(),
        upstream: upstream.into(),
        http: reqwest::Client::new(),
        power: Default::default(),
        touched: Arc::new(runtime.join("trove-agent-touched")),
        runtime: runtime.into(),
    };
    tokio::spawn(agent.clone().watch());
    let router = Router::new()
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat))
        .route("/v1/boot", get(boot).post(switch))
        // Room for attached images.
        .layer(axum::extract::DefaultBodyLimit::max(32 << 20))
        .layer(from_fn_with_state(agent.clone(), check))
        .with_state(agent);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("{addr}: {e}"))?;
    eprintln!("agent listening on {addr}");
    axum::serve(listener, router)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn restart_requires_a_known_empty_login_list() {
        assert_eq!(login_present(b"[]"), Ok(false));
        assert_eq!(
            login_present(
                br#"[{"class":"greeter"},{"class":"manager"},{"class":"manager-early"}]"#
            ),
            Ok(false)
        );
        for interactive in [
            br#"[{"class":"user","tty":"tty2","idle":true}]"#.as_slice(),
            br#"[{"class":"manager"},{"class":"user-light","tty":"pts/4"}]"#,
            br#"[{"class":"user-early","seat":"seat0"}]"#,
            br#"[{"class":"lock-screen"}]"#,
            br#"[{"class":"user","state":"closing"}]"#,
            br#"[{"class":"background"}]"#,
            br#"[{"class":"background-light"}]"#,
        ] {
            assert_eq!(login_present(interactive), Ok(true));
        }
        for unknown in [
            b"".as_slice(),
            b"null",
            b"{}",
            br#"[{}]"#,
            br#"[{"class":null}]"#,
            br#"[{"class":"unknown"}]"#,
        ] {
            assert_eq!(login_present(unknown), Err(()));
        }
    }

    #[test]
    fn the_running_mode_is_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let system = |path: &str, params: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("kernel-params"), params).unwrap();
            path
        };
        let profile = system("profile", "quiet");
        let ai = system("profile/specialisation/ai", "quiet extra");
        let now = boot_modes(&profile, &ai);
        assert_eq!(
            (now.modes.as_slice(), now.current.as_str()),
            (&["normal".to_string(), "ai".to_string()][..], "ai")
        );
        assert_eq!(boot_modes(&profile, &profile).current, "normal");
    }

    #[tokio::test]
    async fn woken_for_nobody_it_waits_for_a_login() {
        let dir = tempfile::tempdir().unwrap();
        let agent = Agent {
            token: "".into(),
            upstream: "".into(),
            http: reqwest::Client::new(),
            power: Default::default(),
            runtime: dir.path().into(),
            touched: Arc::new(dir.path().join("touched")),
        };
        agent.power().resumed = Some(Instant::now());
        agent.woken();
        // Just used, so this does not suspend.
        agent.settle().await;
        assert!(matches!(agent.power().watcher, Some(Watcher::Login)));
        // A lock file is not the desktop; its socket is.
        std::fs::write(dir.path().join("wayland-1.lock"), "").unwrap();
        assert!(desktop(dir.path()).is_none());
        let _socket = UnixListener::bind(dir.path().join("wayland-1")).unwrap();
        agent.settle().await;
        assert!(agent.power().watcher.is_none());
    }
}
