//! Models on your computers, reached through `trove agent` there. One is woken
//! when you send a message, never just to show the page.
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::tools::{Access, Said};
use super::{Event, Model, Sink, Turn, Words};
use crate::wake;

fn said(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// One computer that runs models behind an OpenAI style API: `trove agent`,
/// llama.cpp, Ollama, LM Studio.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Host {
    pub name: String,
    pub url: String,
    pub token: String,
    /// To wake it, or empty if it is never asleep.
    pub mac: String,
}

impl Host {
    pub fn check(&self) -> Result<(), String> {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
        if self.name.is_empty() || self.name.len() > 30 || !self.name.chars().all(plain) {
            return Err("a name is 1 to 30 letters, digits, - or _".into());
        }
        let url = reqwest::Url::parse(&self.url).map_err(|_| "not an address")?;
        if !["http", "https"].contains(&url.scheme())
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("an address starts with http:// or https://".into());
        }
        if !self.mac.is_empty() && wake::parse_mac(&self.mac).is_none() {
            return Err("a MAC address looks like 0a:1b:2c:3d:4e:5f".into());
        }
        Ok(())
    }
}

/// `ai.json` in the data directory, written by Settings and by accepting a
/// pairing request.
#[derive(Deserialize)]
#[serde(untagged)]
enum Config {
    Many {
        hosts: Vec<Host>,
    },
    One {
        url: String,
        token: String,
        mac: String,
    },
}

pub struct Local {
    config: PathBuf,
    /// The models the computers had when they were last awake.
    cache: PathBuf,
    http: reqwest::Client,
}

/// A computer that can restart into other modes, such as one for large models.
#[derive(Serialize, Deserialize)]
pub struct Computer {
    #[serde(default)]
    pub name: String,
    pub modes: Vec<String>,
    pub current: String,
}

pub struct Listing {
    pub models: Vec<Model>,
    pub note: Option<String>,
}

/// The chat's name for a host's models: the first is plain "local".
fn provider(index: usize, host: &Host) -> String {
    match index {
        0 => "local".into(),
        _ => format!("local~{}", host.name),
    }
}

impl Local {
    pub fn new(dir: &Path) -> Local {
        Local {
            config: dir.join("ai.json"),
            cache: dir.join("local-models.json"),
            http: reqwest::Client::new(),
        }
    }

    pub fn hosts(&self) -> Vec<Host> {
        let config = std::fs::read(&self.config)
            .ok()
            .and_then(|t| serde_json::from_slice::<Config>(&t).ok());
        match config {
            Some(Config::Many { hosts }) => hosts,
            Some(Config::One { url, token, mac }) => vec![Host {
                name: "pc".into(),
                url,
                token,
                mac,
            }],
            None => Vec::new(),
        }
    }

    pub fn save(&self, hosts: &[Host]) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(&json!({ "hosts": hosts })).map_err(said)?;
        // The token is in it: nobody else may read it.
        let tmp = self.config.with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| f.write_all(&text))
            .and_then(|()| std::fs::rename(&tmp, &self.config))
            .map_err(said)
    }

    fn host(&self, name: &str) -> Option<Host> {
        self.hosts()
            .into_iter()
            .enumerate()
            .find(|(i, h)| provider(*i, h) == name)
            .map(|(_, h)| h)
    }

    /// What the PC says about its models, if it answers quickly.
    async fn listed(&self, pc: &Host, woke: bool) -> Result<Value, String> {
        let response = self
            .http
            .get(format!("{}/v1/models", pc.url))
            .bearer_auth(&pc.token)
            .header("x-trove-woke", if woke { "1" } else { "0" })
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .map_err(|_| format!("{} does not answer", pc.name))?;
        if !response.status().is_success() {
            return Err(format!("{} said {}", pc.name, response.status()));
        }
        response.json().await.map_err(|e| e.to_string())
    }

    async fn ask_models(&self, pc: &Host, woke: bool) -> Result<Vec<Model>, String> {
        let body = self.listed(pc, woke).await?;
        Ok(body["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m["id"].as_str()?;
                Some(Model {
                    provider: "local".into(),
                    model: id.into(),
                    name: id.rsplit('/').next().unwrap_or(id).into(),
                    detail: format!("On {}", pc.name),
                    efforts: vec!["off".into(), "on".into()],
                    images: sees(m),
                    ..Model::default()
                })
            })
            .collect())
    }

    pub async fn models(&self) -> Listing {
        let kept: Vec<Model> = std::fs::read(&self.cache)
            .ok()
            .and_then(|t| serde_json::from_slice(&t).ok())
            .unwrap_or_default();
        let hosts = self.hosts();
        let mut models = Vec::new();
        let mut notes = Vec::new();
        for (i, host) in hosts.iter().enumerate() {
            let provider = provider(i, host);
            match self.ask_models(host, false).await {
                Ok(found) => models.extend(found.into_iter().map(|mut m| {
                    m.provider.clone_from(&provider);
                    m
                })),
                Err(why) => {
                    let had: Vec<Model> = kept
                        .iter()
                        .filter(|m| m.provider == provider)
                        .cloned()
                        .collect();
                    notes.push(if had.is_empty() {
                        format!("{why}.")
                    } else if host.mac.is_empty() {
                        format!("{} does not answer.", host.name)
                    } else {
                        format!("{} is asleep. It wakes when you send to it.", host.name)
                    });
                    models.extend(had);
                }
            }
        }
        if let Ok(text) = serde_json::to_vec(&models) {
            let _ = std::fs::write(&self.cache, text);
        }
        Listing {
            models,
            note: (!notes.is_empty()).then(|| notes.join(" ")),
        }
    }

    /// Whether a host answers without being woken.
    pub async fn awake(&self, name: &str) -> bool {
        match self.host(name) {
            Some(host) => self.ask_models(&host, false).await.is_ok(),
            None => false,
        }
    }

    /// Wakes a computer if needed. Says whether it had to.
    async fn wake(&self, pc: &Host, sink: &Sink) -> Result<bool, String> {
        if self.ask_models(pc, false).await.is_ok() {
            return Ok(false);
        }
        let mac = wake::parse_mac(&pc.mac).ok_or(format!("{} does not answer", pc.name))?;
        let waking = format!("Waking {}…", pc.name);
        let _ = sink.send(Event::Status(waking)).await;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(90) {
            wake::send(mac).map_err(|_| "could not send the wake signal")?;
            tokio::time::sleep(Duration::from_secs(3)).await;
            if self.ask_models(pc, true).await.is_ok() {
                return Ok(true);
            }
        }
        Err(format!(
            "{} did not wake, or its model server did not start.",
            pc.name
        ))
    }

    /// The computers that can be woken.
    pub fn sleepers(&self) -> Vec<Host> {
        let mut hosts = self.hosts();
        hosts.retain(|h| !h.mac.is_empty());
        hosts
    }

    /// Tells a computer's agent that we woke it, so that it may put it back to sleep.
    /// After a start from off it can take a moment to come up.
    pub async fn woke(&self, pc: &Host) {
        for _ in 0..10 {
            if self.ask_models(pc, true).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    /// The modes of each computer that can be woken, and the one it is in: empty
    /// while it is off, when its modes are those it had last.
    pub async fn computers(&self) -> Vec<Computer> {
        let kept = self.cache.with_file_name("computers.json");
        let mut known: HashMap<String, Vec<String>> = std::fs::read(&kept)
            .ok()
            .and_then(|t| serde_json::from_slice(&t).ok())
            .unwrap_or_default();
        let mut asked = tokio::task::JoinSet::new();
        for (at, pc) in self.sleepers().into_iter().enumerate() {
            let request = self
                .http
                .get(format!("{}/v1/boot", pc.url))
                .bearer_auth(&pc.token)
                .timeout(Duration::from_secs(2));
            asked.spawn(async move {
                let found = async {
                    let response = request.send().await.ok()?.error_for_status().ok()?;
                    response.json::<Computer>().await.ok()
                };
                (at, pc.name, found.await)
            });
        }
        let mut found = asked.join_all().await;
        found.sort_by_key(|(at, ..)| *at);
        let computers = found.into_iter().map(|(_, name, found)| match found {
            Some(found) => Computer { name, ..found },
            None => Computer {
                modes: known.get(&name).cloned().unwrap_or_default(),
                current: String::new(),
                name,
            },
        });
        let computers: Vec<Computer> = computers.collect();
        known = computers
            .iter()
            .map(|c| (c.name.clone(), c.modes.clone()))
            .collect();
        if let Ok(text) = serde_json::to_vec(&known) {
            let _ = std::fs::write(&kept, text);
        }
        computers
    }

    /// Restarts a computer into `mode`, waking it first if need be.
    pub async fn boot(&self, name: &str, mode: &str) -> Result<(), String> {
        let pc = self
            .sleepers()
            .into_iter()
            .find(|h| h.name == name)
            .ok_or(format!("Trove knows no computer called {name}"))?;
        // Nobody listens to the progress.
        let (sink, _) = tokio::sync::mpsc::channel(1);
        let woke = self.wake(&pc, &sink).await?;
        let response = self
            .http
            .post(format!("{}/v1/boot", pc.url))
            .bearer_auth(&pc.token)
            .header("x-trove-woke", if woke { "1" } else { "0" })
            .json(&json!({ "mode": mode }))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| format!("{} does not answer", pc.name))?;
        if response.status().is_success() {
            // 202: it is restarting. If we woke it, the system that comes up
            // must hear that too, or it never goes back to sleep.
            if woke && response.status() == 202 {
                let http = self.http.clone();
                let mode = mode.to_string();
                tokio::spawn(async move {
                    for _ in 0..60 {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let asked = http
                            .get(format!("{}/v1/boot", pc.url))
                            .bearer_auth(&pc.token)
                            .header("x-trove-woke", "1")
                            .timeout(Duration::from_secs(3))
                            .send()
                            .await;
                        if let Ok(response) = asked
                            && let Ok(boot) = response.json::<Value>().await
                            && boot["current"] == mode.as_str()
                        {
                            break;
                        }
                    }
                });
            }
            return Ok(());
        }
        let status = response.status();
        let why = response.text().await.unwrap_or_default();
        Err(match why.is_empty() {
            true => format!("{name} said {status}: is its Trove up to date?"),
            false => why,
        })
    }

    pub async fn chat(&self, turn: &Turn<'_>) -> Result<(), String> {
        let (tools, sink) = (turn.tools, turn.sink);
        let pc = self
            .host(turn.provider)
            .ok_or("that computer is not set up any more")?;
        let woke = self.wake(&pc, sink).await?;
        let listed = self.listed(&pc, woke).await.unwrap_or_default();
        let status = waiting_for(&listed, turn.model);
        let _ = sink.send(Event::Status(status.into())).await;
        let sees = listed["data"]
            .as_array()
            .and_then(|all| all.iter().find(|m| m["id"] == turn.model))
            .is_some_and(sees);
        let mut all = vec![json!({ "role": "system", "content": turn.system })];
        all.extend(turn.messages.iter().enumerate().map(|(i, m)| {
            let mut text = m.text(false);
            if i + 1 == turn.messages.len() && !turn.now.is_empty() {
                text.push('\n');
                text.push_str(turn.now);
            }
            let mut content = vec![json!({ "type": "text", "text": text })];
            content.extend(
                m.files
                    .iter()
                    .filter(|f| f.is("image/") && !f.data.is_empty())
                    .map(|f| json!({ "type": "image_url", "image_url": { "url": f.url() } })),
            );
            if content.len() == 1 {
                json!({ "role": m.role, "content": text })
            } else {
                json!({ "role": m.role, "content": content })
            }
        }));
        let offered: Vec<Value> = tools
            .offered(tools.internet != Access::Deny)
            .into_iter()
            .map(|(name, about, schema)| {
                json!({ "type": "function", "function":
                    { "name": name, "description": about, "parameters": schema } })
            })
            .collect();
        // A few rounds of tool use, then it has to answer. Work takes more.
        let rounds = if tools.work.is_some() { 40 } else { 6 };
        let mut words = Words::new(sink);
        for _ in 0..rounds {
            words.anew();
            let mut body = json!({ "model": turn.model, "messages": all, "stream": true });
            if !offered.is_empty() {
                body["tools"] = offered.clone().into();
            }
            if !turn.effort.is_empty() {
                body["chat_template_kwargs"] = json!({ "enable_thinking": turn.effort == "on" });
            }
            let (said, calls) = self.stream(&pc, woke, &body, sink, &mut words).await?;
            if calls.is_empty() {
                return Ok(());
            }
            let asked: Vec<Value> = calls
                .iter()
                .map(|c| {
                    json!({ "id": c.id, "type": "function",
                        "function": { "name": c.name, "arguments": c.arguments } })
                })
                .collect();
            all.push(json!({ "role": "assistant", "content": said, "tool_calls": asked }));
            let mut shown = Vec::new();
            for call in calls {
                let input = serde_json::from_str(&call.arguments).unwrap_or_default();
                let said = tools.run(&call.name, &input).await;
                let said = said.unwrap_or_else(Said::from);
                all.push(json!({ "role": "tool", "tool_call_id": call.id, "content": said.text }));
                shown.extend(said.picture.filter(|_| sees));
            }
            // Only the person can show it pictures, so this is how it sees its own.
            if !shown.is_empty() {
                let pictures = shown
                    .drain(..)
                    .map(|p| json!({ "type": "image_url", "image_url": { "url": p.url() } }));
                let pictures: Vec<Value> = pictures.collect();
                all.push(json!({ "role": "user", "content": pictures }));
            }
        }
        Err("the model kept calling tools".into())
    }

    /// Sends one request, passes the words on, and returns any tool calls.
    async fn stream(
        &self,
        pc: &Host,
        woke: bool,
        body: &Value,
        sink: &Sink,
        words: &mut Words<'_>,
    ) -> Result<(String, Vec<Call>), String> {
        let mut response = self
            .http
            .post(format!("{}/v1/chat/completions", pc.url))
            .bearer_auth(&pc.token)
            .header("x-trove-woke", if woke { "1" } else { "0" })
            .json(body)
            .send()
            .await
            .map_err(|e| format!("{}: {e}", pc.name))?;
        if !response.status().is_success() {
            return Err(format!("{} said {}", pc.name, response.status()));
        }
        // Server-sent events, which may be cut anywhere.
        let mut pending = Vec::new();
        let mut thinking = false;
        let mut calls: Vec<Call> = Vec::new();
        let mut said = String::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            pending.extend_from_slice(&chunk);
            while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                let Some(data) = line.strip_prefix(b"data:") else {
                    continue;
                };
                if data.trim_ascii() == b"[DONE]" {
                    return Ok((said, calls));
                }
                let Ok(event) = serde_json::from_slice::<Value>(data) else {
                    continue;
                };
                if let Some(why) = event["error"]["message"].as_str() {
                    return Err(why.into());
                }
                let delta = &event["choices"][0]["delta"];
                for part in delta["tool_calls"].as_array().into_iter().flatten() {
                    let index = part["index"].as_u64().unwrap_or(0) as usize;
                    if index > 16 {
                        continue;
                    }
                    if calls.len() <= index {
                        calls.resize_with(index + 1, Call::default);
                    }
                    let call = &mut calls[index];
                    call.id.push_str(part["id"].as_str().unwrap_or_default());
                    let function = &part["function"];
                    call.name
                        .push_str(function["name"].as_str().unwrap_or_default());
                    call.arguments
                        .push_str(function["arguments"].as_str().unwrap_or_default());
                }
                if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                    said.push_str(text);
                    words.say(text).await;
                } else if delta["reasoning_content"].is_string() && !thinking {
                    thinking = true;
                    let _ = sink.send(Event::Status("Thinking…".into())).await;
                }
            }
        }
        Err(format!("{} closed the connection early", pc.name))
    }
}

/// Whether a listed model takes pictures.
fn sees(listed: &Value) -> bool {
    let takes = listed["architecture"]["input_modalities"].as_array();
    takes.is_some_and(|t| t.iter().any(|v| v == "image"))
}

/// What a reply is waiting for. Only llama.cpp's router says which models are
/// in memory.
fn waiting_for(listed: &Value, model: &str) -> &'static str {
    let found = listed["data"]
        .as_array()
        .and_then(|all| all.iter().find(|m| m["id"] == model));
    match found.and_then(|m| m["status"]["value"].as_str()) {
        Some("loaded") => "Reading…",
        Some(_) => "Loading the model…",
        None => "Waiting for the model…",
    }
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_loading_only_when_it_is() {
        let listed = json!({ "data": [
            { "id": "a", "status": { "value": "loaded" } },
            { "id": "b", "status": { "value": "unloaded" } },
            { "id": "c" },
        ] });
        assert_eq!(waiting_for(&listed, "a"), "Reading…");
        assert_eq!(waiting_for(&listed, "b"), "Loading the model…");
        assert_eq!(waiting_for(&listed, "c"), "Waiting for the model…");
    }
}
