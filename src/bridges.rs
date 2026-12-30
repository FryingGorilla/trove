//! Chats from Telegram, Messenger and Discord, brought in by the mautrix bridges
//! that deploy/bridges.sh sets up beside a small Matrix server. Trove reads them
//! there into the inbox and signs you in to each. It never sends a message or
//! marks one as read.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path as Segments, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use reqwest::{Method, Url};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::only_browser;
use crate::error::{Error, Result};
use crate::prefs::{keep_secret, secret};
use crate::store::{Db, Module};

pub const MODULE: Module = Module {
    name: "bridges",
    // What the Matrix server can say again: not exported.
    migrations: &["CREATE TABLE bridge_rooms (
            room TEXT PRIMARY KEY, name TEXT NOT NULL DEFAULT '',
            network TEXT NOT NULL DEFAULT '', bot TEXT NOT NULL DEFAULT '');
        CREATE TABLE bridge_people (user TEXT PRIMARY KEY, name TEXT NOT NULL)"],
    tables: &[],
    routes: Router::new,
};

/// Without typing, presence and the like; read receipts move the unread counts.
const FILTER: &str = r#"{"presence":{"not_types":["*"]},"account_data":{"not_types":["*"]},
"room":{"account_data":{"not_types":["*"]},"ephemeral":{"types":["m.receipt"]},
"state":{"lazy_load_members":true},"timeline":{"limit":60}}}"#;

/// Written by deploy/bridges.sh.
#[derive(Deserialize, Clone)]
struct Config {
    homeserver: String,
    user: String,
    token: String,
    bridges: Vec<Bridge>,
}

#[derive(Deserialize, Clone)]
struct Bridge {
    id: String,
    name: String,
    /// "v3" for today's bridges, "discord" for that older one.
    api: String,
    url: String,
    secret: String,
}

#[derive(Clone)]
pub struct Bridges {
    db: Db,
    file: Arc<Path>,
    http: reqwest::Client,
}

type Said<T> = std::result::Result<T, String>;

fn say(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// `base` with these path segments; a slash inside one stays inside it.
fn address(base: &str, path: &[&str]) -> Said<Url> {
    let mut url = Url::parse(base).map_err(say)?;
    url.path_segments_mut()
        .map_err(|()| "not a web address")?
        .pop_if_empty()
        .extend(path);
    Ok(url)
}

/// What the bridges call their things, and nothing that could leave the path.
fn plain(id: &str) -> Result<&str> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "_.:=@-".contains(c);
    match !id.is_empty() && id.len() <= 200 && id != "." && id != ".." && id.chars().all(allowed) {
        true => Ok(id),
        false => Err(Error::Bad("not an identifier".into())),
    }
}

/// A message as a line of text, and the picture that goes with it.
fn describe(kind: &str, content: &Value) -> (String, String) {
    let mut body = content["body"].as_str().unwrap_or_default().trim();
    // A reply quotes what it answers, for clients that cannot show that.
    if content["m.relates_to"]["m.in_reply_to"].is_object() && body.starts_with("> ") {
        body = body.split_once("\n\n").map_or(body, |(_, rest)| rest);
    }
    let file = content["filename"].as_str();
    let caption = match file.is_some_and(|f| f != body) {
        true => body,
        false => "",
    };
    let with = |what: &str, more: &str| match more.is_empty() {
        true => what.to_string(),
        false => format!("{what}: {more}"),
    };
    let msgtype = match kind {
        "m.sticker" => "m.sticker",
        _ => content["msgtype"].as_str().unwrap_or_default(),
    };
    let picture = content["url"]
        .as_str()
        .filter(|u| u.starts_with("mxc://"))
        .unwrap_or_default();
    match msgtype {
        "m.image" => (with("Photo", caption), picture.into()),
        "m.sticker" => (with("Sticker", body), picture.into()),
        "m.video" => (with("Video", caption), String::new()),
        "m.audio" => (with("Voice message", caption), String::new()),
        "m.file" => (with("File", file.unwrap_or(body)), String::new()),
        "m.location" => (with("Location", body), String::new()),
        _ => (body.chars().take(4000).collect(), String::new()),
    }
}

/// The networks that need you to sign in again. `signed` holds the ones you
/// were signed in to, so one you never set up is not complained about.
fn lapsed(found: &[Value], signed: &mut BTreeSet<String>) -> String {
    let mut wrong = Vec::new();
    // A bridge that does not answer says nothing either way.
    for bridge in found.iter().filter(|b| b.get("error").is_none()) {
        let id = bridge["id"].as_str().unwrap_or_default();
        let name = bridge["name"].as_str().unwrap_or(id);
        let logins = bridge["logins"].as_array();
        let logins = logins.map(Vec::as_slice).unwrap_or_default();
        if let Some(login) = logins.iter().find(|l| l["problem"] != "") {
            let problem = login["problem"].as_str().unwrap_or("signed out");
            wrong.push(format!("{name}: {problem}"));
        } else if !logins.is_empty() {
            signed.insert(id.into());
        } else if signed.contains(id) {
            wrong.push(format!("{name} signed you out"));
        }
    }
    wrong.join(", ")
}

fn person(conn: &Connection, user: &str) -> String {
    conn.query_row(
        "SELECT name FROM bridge_people WHERE user = ?1",
        [user],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_else(|| {
        user.trim_start_matches('@')
            .split(':')
            .next()
            .unwrap_or_default()
            .to_string()
    })
}

/// From a page of a room's history, newest first, what was sent since `since`,
/// oldest first, and whether that reached further back than wanted.
fn within(page: &[Value], since: i64) -> (Vec<Value>, bool) {
    let new = |e: &&Value| e["origin_server_ts"].as_i64().unwrap_or_default() / 1000 >= since;
    let mut found: Vec<Value> = page.iter().filter(new).cloned().collect();
    let done = found.len() < page.len();
    found.reverse();
    (found, done)
}

/// Puts what a sync brought into the inbox.
fn absorb(db: &Db, me: &str, sync: &Value) -> rusqlite::Result<()> {
    let conn = db.lock();
    let now = chrono::Utc::now().timestamp();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    for (room, data) in sync["rooms"]["join"].as_object().into_iter().flatten() {
        let timeline = list(&data["timeline"]["events"]);
        // What the room is and who is in it.
        for event in list(&data["state"]["events"]).iter().chain(&timeline) {
            let Some(about) = event["state_key"].as_str() else {
                continue;
            };
            let content = &event["content"];
            let keep = |column: &str, value: &str| {
                // The column is one of the three written here.
                conn.execute(
                    &format!(
                        "INSERT INTO bridge_rooms (room, {column}) VALUES (?1, ?2)
                         ON CONFLICT (room) DO UPDATE SET {column} = ?2"
                    ),
                    (room, value),
                )
            };
            match event["type"].as_str().unwrap_or_default() {
                "m.room.name" => {
                    keep("name", content["name"].as_str().unwrap_or_default())?;
                }
                // Only rooms that a bridge says are its chats have one of these.
                "m.bridge" | "uk.half-shot.bridge" => {
                    let protocol = &content["protocol"];
                    let network = protocol["displayname"]
                        .as_str()
                        .or_else(|| protocol["id"].as_str())
                        .unwrap_or_default();
                    let network = match network.contains("Messenger") || network == "Facebook" {
                        true => "Messenger",
                        false => network,
                    };
                    keep("network", network)?;
                    keep("bot", content["bridgebot"].as_str().unwrap_or_default())?;
                }
                "m.room.member" => {
                    if let Some(name) = content["displayname"].as_str() {
                        conn.execute(
                            "INSERT OR REPLACE INTO bridge_people VALUES (?1, ?2)",
                            (about, name),
                        )?;
                    }
                }
                _ => {}
            }
        }
        let Some((name, network, bot)) = conn
            .query_row(
                "SELECT name, network, bot FROM bridge_rooms WHERE room = ?1 AND network != ''",
                [room],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            continue;
        };
        for event in timeline.iter().filter(|e| e["state_key"].is_null()) {
            let sender = event["sender"].as_str().unwrap_or_default();
            if sender == bot {
                continue;
            }
            let kind = event["type"].as_str().unwrap_or_default();
            let content = &event["content"];
            if kind == "m.room.redaction" {
                let gone = event["redacts"].as_str().or(content["redacts"].as_str());
                if let Some(gone) = gone {
                    conn.execute("DELETE FROM inbox WHERE key = ?1", [format!("mx:{gone}")])?;
                }
                continue;
            }
            if kind != "m.room.message" && kind != "m.sticker" {
                continue;
            }
            let relation = &content["m.relates_to"];
            if relation["rel_type"] == "m.replace" {
                let (text, _) = describe(kind, &content["m.new_content"]);
                let was = relation["event_id"].as_str().unwrap_or_default();
                if !text.is_empty() {
                    conn.execute(
                        "UPDATE inbox SET text = ?1 WHERE key = ?2 AND thread = ?3",
                        (text, format!("mx:{was}"), room),
                    )?;
                }
                continue;
            }
            let (text, picture) = describe(kind, content);
            let Some(id) = event["event_id"].as_str() else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            let mine = sender == me;
            let who = match mine {
                true => "You".to_string(),
                false => person(&conn, sender),
            };
            // A chat with one person may have no name of its own.
            let title = match name.is_empty() {
                false => name.clone(),
                true => who.clone(),
            };
            let at = (event["origin_server_ts"].as_i64().unwrap_or_default() / 1000).clamp(0, now);
            conn.execute(
                "INSERT OR IGNORE INTO inbox (app, sender, title, text, at, key, seen, thread, mine, media)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?7, ?9)",
                (&network, who, title, text, at, format!("mx:{id}"), mine, room, picture),
            )?;
        }
        if !name.is_empty() {
            conn.execute(
                "UPDATE inbox SET title = ?1 WHERE thread = ?2 AND title != ?1",
                (&name, room),
            )?;
        }
        // Read where it lives, read here: only the newest the server still
        // counts stay new.
        if let Some(unread) = data["unread_notifications"]["notification_count"].as_i64() {
            conn.execute(
                "UPDATE inbox SET seen = 1 WHERE thread = ?1 AND seen = 0 AND id NOT IN (
                    SELECT id FROM inbox WHERE thread = ?1 AND mine = 0
                    ORDER BY at DESC, id DESC LIMIT ?2)",
                (room, unread.max(0)),
            )?;
        }
    }
    Ok(())
}

impl Bridges {
    pub fn new(db: Db, dir: &Path) -> Bridges {
        Bridges {
            db,
            file: PathBuf::from(dir).join("bridges.json").into(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
        }
    }

    fn config(&self) -> Option<Config> {
        serde_json::from_slice(&std::fs::read(&self.file).ok()?).ok()
    }

    async fn call(
        &self,
        method: Method,
        url: Url,
        token: &str,
        body: Option<&Value>,
        wait: u64,
    ) -> Said<Value> {
        let mut request = self
            .http
            .request(method, url)
            .bearer_auth(token)
            .timeout(Duration::from_secs(wait));
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|e| match e.is_connect() {
            true => "not running".to_string(),
            false => say(e.without_url()),
        })?;
        let status = response.status();
        let answer: Value = response.json().await.unwrap_or_default();
        if !status.is_success() {
            let why = answer["error"].as_str().map(str::to_string);
            return Err(why.unwrap_or_else(|| format!("it said {status}")));
        }
        Ok(answer)
    }

    /// The Matrix server, as you.
    async fn matrix(
        &self,
        config: &Config,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Said<Value> {
        let mut url = address(&config.homeserver, path)?;
        url.query_pairs_mut()
            .append_pair("user_id", &config.user)
            .extend_pairs(query);
        let body = (method == Method::POST).then(|| json!({}));
        self.call(method, url, &config.token, body.as_ref(), 90)
            .await
    }

    /// Waits for news from the Matrix server and takes it in.
    async fn sync(&self, config: &Config) -> Said<()> {
        let since = {
            let conn = self.db.lock();
            // A server set up anew counts from the start again.
            match secret(&conn, "bridges.for") == config.token {
                true => secret(&conn, "bridges.since"),
                false => String::new(),
            }
        };
        let mut query = vec![("filter", FILTER)];
        if !since.is_empty() {
            query.extend([("since", since.as_str()), ("timeout", "30000")]);
        }
        let path = ["_matrix", "client", "v3", "sync"];
        let mut news = self.matrix(config, Method::GET, &path, &query).await?;
        // The bridges invite you to your own chats.
        for room in news["rooms"]["invite"].as_object().into_iter().flatten() {
            let path = ["_matrix", "client", "v3", "join", room.0];
            if let Err(why) = self.matrix(config, Method::POST, &path, &[]).await {
                crate::log::error("bridges", &format!("cannot join a chat: {why}"));
            }
        }
        self.fill_gaps(config, &mut news).await;
        absorb(&self.db, &config.user, &news).map_err(say)?;
        let next = news["next_batch"]
            .as_str()
            .ok_or("no place to go on from")?;
        let conn = self.db.lock();
        keep_secret(&conn, "bridges.since", next).map_err(|e| format!("{e:?}"))?;
        keep_secret(&conn, "bridges.for", &config.token).map_err(|e| format!("{e:?}"))
    }

    /// A sync brings only the last of a busy room. The rest of the inbox's
    /// window is read back from its history.
    async fn fill_gaps(&self, config: &Config, news: &mut Value) {
        let since = chrono::Utc::now().timestamp() - crate::inbox::window(&self.db.lock());
        let Some(rooms) = news["rooms"]["join"].as_object_mut() else {
            return;
        };
        for (room, data) in rooms {
            if data["timeline"]["limited"] != true {
                continue;
            }
            let Some(mut from) = data["timeline"]["prev_batch"].as_str().map(String::from) else {
                continue;
            };
            let path = ["_matrix", "client", "v3", "rooms", room, "messages"];
            let (mut events, mut state) = (Vec::new(), Vec::new());
            // A bound of five thousand messages a room.
            for _ in 0..50 {
                let query = [
                    ("dir", "b"),
                    ("from", from.as_str()),
                    ("limit", "100"),
                    ("filter", r#"{"lazy_load_members":true}"#),
                ];
                let page = match self.matrix(config, Method::GET, &path, &query).await {
                    Ok(page) => page,
                    Err(why) => {
                        crate::log::error("bridges", &format!("cannot read back a chat: {why}"));
                        break;
                    }
                };
                let chunk = page["chunk"].as_array().cloned().unwrap_or_default();
                let (mut older, done) = within(&chunk, since);
                older.append(&mut events);
                events = older;
                state.extend(page["state"].as_array().cloned().unwrap_or_default());
                match page["end"].as_str() {
                    Some(end) if !done && !chunk.is_empty() => from = end.into(),
                    _ => break,
                }
            }
            for (part, mut found) in [("timeline", events), ("state", state)] {
                let had = data[part]["events"].as_array().cloned().unwrap_or_default();
                found.extend(had);
                data[part]["events"] = found.into();
            }
        }
    }

    /// Keeps the inbox up with the chats. It never returns.
    pub async fn run(self) {
        let mut last = String::new();
        // Not at once: a bridge that has just started is not connected yet.
        let mut look = Instant::now() + Duration::from_secs(120);
        loop {
            if Instant::now() >= look {
                self.state().await;
                look = Instant::now() + Duration::from_secs(300);
            }
            let Some(config) = self.config() else {
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            };
            match self.sync(&config).await {
                Ok(()) => last.clear(),
                Err(why) => {
                    if why != last {
                        crate::log::error("bridges", &why);
                    }
                    last = why;
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// A bridge's sign-in interface.
    async fn bridge(
        &self,
        config: &Config,
        bridge: &Bridge,
        method: Method,
        path: &[&str],
        body: Option<&Value>,
    ) -> Said<Value> {
        let version = match bridge.api.as_str() {
            "discord" => "v1",
            _ => "v3",
        };
        let mut all = vec!["_matrix", "provision", version];
        all.extend(path);
        let mut url = address(&bridge.url, &all)?;
        url.query_pairs_mut().append_pair("user_id", &config.user);
        self.call(method, url, &bridge.secret, body, 90).await
    }

    fn find(&self, id: &str) -> Result<(Config, Bridge)> {
        let config = self.config().ok_or(Error::NotFound)?;
        let bridge = config.bridges.iter().find(|b| b.id == id).cloned();
        Ok((config, bridge.ok_or(Error::NotFound)?))
    }

    /// Each network, whether you are signed in, and how you can be.
    async fn state(&self) -> Value {
        let Some(config) = self.config() else {
            return json!({ "setup": false, "bridges": [] });
        };
        let mut found = Vec::new();
        for bridge in &config.bridges {
            let mut shown =
                json!({ "id": bridge.id, "name": bridge.name, "logins": [], "flows": [] });
            let discord = bridge.api == "discord";
            let ask = [if discord { "ping" } else { "whoami" }];
            match self.bridge(&config, bridge, Method::GET, &ask, None).await {
                Err(why) => shown["error"] = why.into(),
                Ok(answer) if discord => {
                    let account = &answer["Discord"];
                    shown["flows"] = json!([{ "id": "token", "name": "Account token" }]);
                    if account["logged_in"] == true {
                        let problem = match account["connected"] == true {
                            true => "",
                            false => "not connected",
                        };
                        shown["logins"] =
                            json!([{ "id": "discord", "name": "Signed in", "problem": problem }]);
                    }
                }
                Ok(answer) => {
                    shown["flows"] = answer["login_flows"].clone();
                    shown["logins"] = answer["logins"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|l| {
                            let state = &l["state"];
                            let bad = ["BAD_CREDENTIALS", "LOGGED_OUT", "UNKNOWN_ERROR"]
                                .iter()
                                .any(|s| state["state_event"] == *s);
                            let why = state["message"].as_str().or(state["error"].as_str());
                            json!({ "id": l["id"], "name": l["name"],
                                "problem": if bad { why.unwrap_or("signed out") } else { "" } })
                        })
                        .collect();
                }
            }
            found.push(shown);
        }
        self.note(&found);
        json!({ "setup": true, "bridges": found })
    }

    /// Keeps what the inbox's dot says about signing in again.
    fn note(&self, found: &[Value]) {
        let conn = self.db.lock();
        let mut signed: BTreeSet<String> =
            serde_json::from_str(&secret(&conn, "bridges.signed")).unwrap_or_default();
        let problem = lapsed(found, &mut signed);
        let _ = keep_secret(&conn, "bridges.signed", &json!(signed).to_string());
        let _ = keep_secret(&conn, "bridges.problem", &problem);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    flow: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    login_id: String,
    step_id: String,
    r#type: String,
    #[serde(default)]
    values: BTreeMap<String, String>,
}

async fn start(bridges: &Bridges, id: &str, flow: &str) -> Result<Value> {
    let (config, bridge) = bridges.find(id)?;
    if bridge.api == "discord" {
        // Its one way in, described as today's bridges describe theirs.
        return Ok(
            json!({ "login_id": "discord", "step_id": "token", "type": "user_input",
            "user_input": { "fields": [{ "id": "token", "type": "password", "name": "Account token" }] } }),
        );
    }
    bridges
        .bridge(
            &config,
            &bridge,
            Method::POST,
            &["login", "start", plain(flow)?],
            Some(&json!({})),
        )
        .await
        .map_err(Error::Bad)
}

async fn step(bridges: &Bridges, id: &str, step: Step) -> Result<Value> {
    let (config, bridge) = bridges.find(id)?;
    if step.values.len() > 40 || step.values.values().any(|v| v.len() > 20_000) {
        return Err(Error::Bad("that is too much".into()));
    }
    let answer = if bridge.api == "discord" {
        let token = step.values.get("token").map_or("", |t| t.trim());
        let token = json!({ "token": token.trim_matches('"') });
        bridges
            .bridge(
                &config,
                &bridge,
                Method::POST,
                &["login", "token"],
                Some(&token),
            )
            .await
            .map(|_| json!({ "type": "complete" }))
    } else {
        let kind = step.r#type.as_str();
        if !["user_input", "cookies", "display_and_wait"].contains(&kind) {
            return Err(Error::Bad("this kind of step is not supported here".into()));
        }
        let body = json!(step.values);
        let path = [
            "login",
            "step",
            plain(&step.login_id)?,
            plain(&step.step_id)?,
            kind,
        ];
        bridges
            .bridge(&config, &bridge, Method::POST, &path, Some(&body))
            .await
    };
    answer.map_err(Error::Bad)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Out {
    login_id: String,
}

async fn sign_out(bridges: &Bridges, id: &str, login: &str) -> Result<StatusCode> {
    let (config, bridge) = bridges.find(id)?;
    let path = match bridge.api.as_str() {
        "discord" => vec!["logout"],
        _ => vec!["logout", plain(login)?],
    };
    bridges
        .bridge(&config, &bridge, Method::POST, &path, Some(&json!({})))
        .await
        .map_err(Error::Bad)?;
    // You asked for it: nothing to remind you of.
    let conn = bridges.db.lock();
    let mut signed: BTreeSet<String> =
        serde_json::from_str(&secret(&conn, "bridges.signed")).unwrap_or_default();
    signed.remove(id);
    keep_secret(&conn, "bridges.signed", &json!(signed).to_string())?;
    keep_secret(&conn, "bridges.problem", "")?;
    Ok(StatusCode::NO_CONTENT)
}

/// Discord's servers, and whether each one's channels come in too.
async fn servers(bridges: &Bridges) -> Result<Value> {
    let (config, bridge) = bridges.find("discord")?;
    let answer = bridges
        .bridge(&config, &bridge, Method::GET, &["guilds"], None)
        .await
        .map_err(Error::Bad)?;
    Ok(answer["guilds"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| {
            json!({ "id": g["id"], "name": g["name"],
                "on": g["mxid"].as_str().is_some_and(|m| !m.is_empty()) })
        })
        .collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    id: String,
    on: bool,
}

async fn set_server(bridges: &Bridges, server: &Server) -> Result<StatusCode> {
    let (config, bridge) = bridges.find("discord")?;
    let path = ["guilds", plain(&server.id)?];
    let (method, body) = match server.on {
        true => (Method::POST, Some(json!({ "auto_create_channels": true }))),
        false => (Method::DELETE, None),
    };
    bridges
        .bridge(&config, &bridge, method, &path, body.as_ref())
        .await
        .map_err(Error::Bad)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A picture from a chat.
async fn picture(bridges: &Bridges, id: i64) -> Result<Response> {
    let config = bridges.config().ok_or(Error::NotFound)?;
    let media: String = {
        let conn = bridges.db.lock();
        conn.query_row("SELECT media FROM inbox WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound)?
    };
    let (server, file) = media
        .strip_prefix("mxc://")
        .and_then(|m| m.split_once('/'))
        .ok_or(Error::NotFound)?;
    let path = ["_matrix", "client", "v1", "media", "download", server, file];
    let mut url = address(&config.homeserver, &path).map_err(Error::Internal)?;
    url.query_pairs_mut().append_pair("user_id", &config.user);
    let mut response = bridges
        .http
        .get(url)
        .bearer_auth(&config.token)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|_| Error::NotFound)?;
    let kind = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    // Pictures only, and none that can run anything.
    if !response.status().is_success() || !kind.starts_with("image/") || kind.contains("svg") {
        return Err(Error::NotFound);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::NotFound)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > 15 << 20 {
            return Err(Error::NotFound);
        }
    }
    // web::wrap sandboxes it and lets the browser keep it.
    Ok(([(header::CONTENT_TYPE, kind)], bytes).into_response())
}

pub fn routes(bridges: &Bridges) -> Router<Db> {
    // Signing in to your accounts takes your password's session, not a device's.
    let b = || bridges.clone();
    let (list, begin, next, out, guilds, guild, image) = (b(), b(), b(), b(), b(), b(), b());
    Router::new()
        .route(
            "/api/bridges",
            get(move |State(db): State<Db>, headers: HeaderMap| async move {
                only_browser(&db, &headers)?;
                Ok::<_, Error>(Json(list.state().await))
            }),
        )
        .route(
            "/api/bridges/{id}/login",
            post(
                move |State(db): State<Db>,
                      headers: HeaderMap,
                      Segments(id): Segments<String>,
                      Json(body): Json<Start>| async move {
                    only_browser(&db, &headers)?;
                    start(&begin, &id, &body.flow).await.map(Json)
                },
            ),
        )
        .route(
            "/api/bridges/{id}/step",
            post(
                move |State(db): State<Db>,
                      headers: HeaderMap,
                      Segments(id): Segments<String>,
                      Json(body): Json<Step>| async move {
                    only_browser(&db, &headers)?;
                    step(&next, &id, body).await.map(Json)
                },
            ),
        )
        .route(
            "/api/bridges/{id}/logout",
            post(
                move |State(db): State<Db>,
                      headers: HeaderMap,
                      Segments(id): Segments<String>,
                      Json(body): Json<Out>| async move {
                    only_browser(&db, &headers)?;
                    sign_out(&out, &id, &body.login_id).await
                },
            ),
        )
        .route(
            "/api/bridges/discord/servers",
            get(move |State(db): State<Db>, headers: HeaderMap| async move {
                only_browser(&db, &headers)?;
                servers(&guilds).await.map(Json)
            })
            .post(
                move |State(db): State<Db>, headers: HeaderMap, Json(body): Json<Server>| async move {
                    only_browser(&db, &headers)?;
                    set_server(&guild, &body).await
                },
            ),
        )
        .route(
            "/api/inbox/media/{id}",
            get(move |Segments(id): Segments<i64>| async move { picture(&image, id).await }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_network_you_were_in_can_sign_you_out() {
        let mut signed = BTreeSet::new();
        let seen =
            |logins: Value| vec![json!({ "id": "discord", "name": "Discord", "logins": logins })];
        assert_eq!(lapsed(&seen(json!([])), &mut signed), "");
        assert_eq!(lapsed(&seen(json!([{ "problem": "" }])), &mut signed), "");
        assert_eq!(
            lapsed(&seen(json!([])), &mut signed),
            "Discord signed you out"
        );
        let down = seen(json!([{ "problem": "not connected" }]));
        assert_eq!(lapsed(&down, &mut signed), "Discord: not connected");
        let silent = vec![json!({ "id": "discord", "error": "no answer", "logins": [] })];
        assert_eq!(lapsed(&silent, &mut signed), "");
    }

    fn database() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::open(
            &dir.path().join("t.db"),
            &[crate::prefs::MODULE, crate::inbox::MODULE, MODULE],
        )
        .unwrap();
        (dir, db)
    }

    fn rows(db: &Db) -> Vec<(String, String, String, String, bool)> {
        let conn = db.lock();
        let mut query = conn
            .prepare("SELECT app, sender, title, text, seen FROM inbox ORDER BY at, id")
            .unwrap();
        query
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn a_chat_comes_into_the_inbox() {
        let (_dir, db) = database();
        let me = "@me:trove.local";
        let mari = "@telegram_1:trove.local";
        let message = |id: &str, sender: &str, content: Value| {
            json!({ "type": "m.room.message", "event_id": id, "sender": sender,
                "origin_server_ts": 1_000_000, "content": content })
        };
        let text = |t: &str| json!({ "msgtype": "m.text", "body": t });
        let sync = json!({ "rooms": { "join": { "!a:trove.local": {
            "state": { "events": [
                { "type": "m.bridge", "state_key": "x", "content": {
                    "bridgebot": "@telegrambot:trove.local",
                    "protocol": { "id": "telegram", "displayname": "Telegram" } } },
                { "type": "m.room.name", "state_key": "", "content": { "name": "Poster group" } },
                { "type": "m.room.member", "state_key": mari, "content": { "displayname": "Mari" } },
            ] },
            "timeline": { "events": [
                message("$1", mari, text("meet at 4?")),
                message("$2", me, text("sure")),
                message("$3", "@telegrambot:trove.local", text("bridge notice")),
                message("$4", mari, json!({ "msgtype": "m.image", "body": "IMG.jpg", "url": "mxc://trove.local/abc" })),
                message("$5", mari, text("typo")),
                message("$6", mari, json!({ "msgtype": "m.text", "body": "* fixed",
                    "m.new_content": { "msgtype": "m.text", "body": "fixed" },
                    "m.relates_to": { "rel_type": "m.replace", "event_id": "$5" } })),
                message("$7", mari, text("deleted")),
                { "type": "m.room.redaction", "event_id": "$8", "sender": mari, "redacts": "$7", "content": {} },
            ] },
            "unread_notifications": { "notification_count": 1 },
        },
        // Not a chat: no bridge claims it.
        "!b:trove.local": { "timeline": { "events": [message("$9", mari, text("hello"))] } } } } });
        absorb(&db, me, &sync).unwrap();
        // Heard twice, kept once.
        absorb(&db, me, &sync).unwrap();
        let row = |sender: &str, text: &str, seen: bool| {
            (
                "Telegram".to_string(),
                sender.to_string(),
                "Poster group".to_string(),
                text.to_string(),
                seen,
            )
        };
        assert_eq!(
            rows(&db),
            [
                // Only the newest is still unread on the phone.
                row("Mari", "meet at 4?", true),
                row("You", "sure", true),
                row("Mari", "Photo", true),
                row("Mari", "fixed", false),
            ]
        );
    }

    #[test]
    fn messages_become_lines() {
        let reply = json!({ "msgtype": "m.text", "body": "> <@a:b> before\n\nyes",
            "m.relates_to": { "m.in_reply_to": { "event_id": "$1" } } });
        assert_eq!(describe("m.room.message", &reply).0, "yes");
        let captioned = json!({ "msgtype": "m.image", "body": "look", "filename": "a.jpg", "url": "mxc://s/1" });
        assert_eq!(
            describe("m.room.message", &captioned),
            ("Photo: look".into(), "mxc://s/1".into())
        );
        let file = json!({ "msgtype": "m.file", "body": "essay.pdf" });
        assert_eq!(describe("m.room.message", &file).0, "File: essay.pdf");
    }

    #[test]
    fn bridge_addresses_stay_put() {
        assert!(plain("fi.mau.meta.cookies").is_ok());
        for bad in ["..", "a/b", "", "a?b"] {
            assert!(plain(bad).is_err(), "{bad}");
        }
        let url = address("http://127.0.0.1:1/", &["join", "!x/../y:z"]).unwrap();
        assert_eq!(url.path(), "/join/!x%2F..%2Fy:z");
    }

    #[test]
    fn history_is_read_back_to_the_window() {
        let at = |seconds: i64| json!({ "origin_server_ts": seconds * 1000 });
        let (found, done) = within(&[at(30), at(20), at(10)], 15);
        assert_eq!((found, done), (vec![at(20), at(30)], true));
        assert!(!within(&[at(30)], 15).1);
    }
}
