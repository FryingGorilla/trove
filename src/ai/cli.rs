//! Claude Code and Codex, run unmodified with tools switched off. They sign in
//! with your subscriptions; API keys are removed so nothing is billed per token.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::tools::{Access, Said};
use super::{Model, PDF, Turn, Words, files, transcript};

pub struct Cli {
    pub(super) claude: OsString,
    pub(super) codex: OsString,
    /// An empty directory: nothing there for a program to pick up.
    work: PathBuf,
    codex_models: Mutex<Vec<Model>>,
    claude_models: Mutex<Vec<Model>>,
}

pub(super) fn installed(program: &OsString) -> bool {
    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|all| std::env::split_paths(&all).any(|d| d.join(path).is_file()))
}

struct Run {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Run {
    async fn write(&mut self, text: &str) -> Result<(), String> {
        self.input
            .write_all(text.as_bytes())
            .await
            .map_err(|e| e.to_string())
    }

    /// The next JSON line, skipping anything else.
    async fn read(&mut self) -> Result<Option<Value>, String> {
        while let Some(line) = self.output.next_line().await.map_err(|e| e.to_string())? {
            if let Ok(value) = serde_json::from_str(&line) {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
}

/// Keys that would have a program bill per token instead of using the plan.
pub(super) const API_KEYS: [&str; 4] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
];

/// Claude Code as a program that reads and writes JSON, with nothing of the
/// machine's own settings.
const CLAUDE_STREAM: [&str; 12] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--tools",
    "",
    "--strict-mcp-config",
    "--setting-sources",
    "",
    "--no-session-persistence",
];
/// Where the list of built-in tools goes in the above.
const CLAUDE_TOOLS: usize = 7;

fn strings(list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect()
}

/// "claude-opus-5-6" reads "Claude Opus 5.6". Claude Code's own display names
/// sometimes leave the version out.
fn claude_name(model: &str) -> String {
    let id = model.split('[').next().unwrap_or(model);
    let mut words = Vec::new();
    let mut version = Vec::new();
    for part in id.split('-') {
        match part.parse::<u32>() {
            // Eight digits are a release date.
            Ok(_) if part.len() >= 8 => {}
            Ok(_) => version.push(part),
            Err(_) => {
                let mut letters = part.chars();
                let first = letters.next().map(|c| c.to_ascii_uppercase());
                words.push(first.into_iter().chain(letters).collect::<String>());
            }
        }
    }
    format!("{} {}", words.join(" "), version.join("."))
        .trim()
        .into()
}

/// Answers a question from Claude Code: may I use this, or a call to our tools.
async fn claude_asks(request: &Value, turn: &Turn<'_>) -> Value {
    let tools = turn.tools;
    match request["subtype"].as_str() {
        Some("can_use_tool") => {
            let name = request["tool_name"].as_str().unwrap_or_default();
            let input = &request["input"];
            let allow = match name {
                // Our own tools ask the person themselves.
                _ if name.starts_with("mcp__trove__") => true,
                "WebSearch" | "WebFetch" => match tools.internet {
                    Access::Allow => true,
                    Access::Auto | Access::Ask => {
                        let what = input["url"].as_str().or(input["query"].as_str());
                        let title = if name == "WebFetch" {
                            "Open a web page"
                        } else {
                            "Search the web"
                        };
                        tools.web(title, "", what.unwrap_or_default()).await
                    }
                    Access::Deny => false,
                },
                _ => false,
            };
            if allow {
                json!({ "behavior": "allow", "updatedInput": input })
            } else {
                json!({ "behavior": "deny", "message": "The user did not allow it." })
            }
        }
        Some("mcp_message") => {
            let message = &request["message"];
            let result =
                match message["method"].as_str() {
                    Some("initialize") => {
                        json!({ "protocolVersion": message["params"]["protocolVersion"],
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "trove", "version": "1" } })
                    }
                    Some("tools/list") => {
                        let ours: Vec<Value> = tools
                        .offered(false)
                        .into_iter()
                        .map(|(name, about, schema)| {
                            json!({ "name": name, "description": about, "inputSchema": schema })
                        })
                        .collect();
                        json!({ "tools": ours })
                    }
                    Some("tools/call") => {
                        let params = &message["params"];
                        let name = params["name"].as_str().unwrap_or_default();
                        let done = tools.run(name, &params["arguments"]).await;
                        let failed = done.is_err();
                        let said = done.unwrap_or_else(Said::from);
                        let mut content = vec![json!({ "type": "text", "text": said.text })];
                        content.extend(said.picture.map(
                            |p| json!({ "type": "image", "data": p.data, "mimeType": p.mime }),
                        ));
                        json!({ "isError": failed, "content": content })
                    }
                    _ => json!({}),
                };
            json!({ "mcp_response": { "jsonrpc": "2.0", "id": message["id"], "result": result } })
        }
        _ => json!({}),
    }
}

/// Codex features that would give the model something to act with.
const CODEX_OFF: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "apps",
    "plugins",
    "hooks",
    "multi_agent",
    "goals",
    "image_generation",
    "view_image",
    "sleep_tool",
    "collaboration_modes",
    "browser_use",
    "computer_use",
    "tool_suggest",
];

impl Cli {
    pub fn new(dir: &Path) -> Cli {
        let program = |var, name: &str| {
            // Tests bring their own.
            let own = dir.join(name);
            match cfg!(test) && own.is_file() {
                true => own.into(),
                false => std::env::var_os(var).unwrap_or_else(|| name.into()),
            }
        };
        Cli {
            claude: program("TROVE_CLAUDE", "claude"),
            codex: program("TROVE_CODEX", "codex"),
            work: dir.join("ai"),
            codex_models: Mutex::default(),
            claude_models: Mutex::default(),
        }
    }

    fn start(&self, program: &OsString, args: &[&str]) -> Result<Run, String> {
        let mut command = Command::new(program);
        for key in API_KEYS {
            command.env_remove(key);
        }
        let mut child = command
            .args(args)
            .current_dir(&self.work)
            .env("DISABLE_AUTOUPDATER", "1")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", program.to_string_lossy()))?;
        let input = child.stdin.take().ok_or("no stdin")?;
        let output = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
        Ok(Run {
            child,
            input,
            output,
        })
    }

    /// The lists depend on the account: asked again after signing in or out.
    pub fn forget_models(&self) {
        for cache in [&self.codex_models, &self.claude_models] {
            if let Ok(mut cache) = cache.lock() {
                cache.clear();
            }
        }
    }

    /// What Claude Code itself offers, with versions. Asking costs no tokens.
    pub async fn claude_models(&self) -> Result<Vec<Model>, String> {
        let cached = self
            .claude_models
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        if !cached.is_empty() {
            return Ok(cached);
        }
        if !installed(&self.claude) {
            return Err("not installed on the server".into());
        }
        let listing = async {
            let mut run = self.start(&self.claude, &CLAUDE_STREAM)?;
            let ask = json!({ "type": "control_request", "request_id": "models",
                "request": { "subtype": "initialize" } });
            run.write(&format!("{ask}\n")).await?;
            while let Some(mut message) = run.read().await? {
                if message["type"] == "control_response" {
                    return Ok(message["response"]["response"]["models"].take());
                }
            }
            Err("no list of models".to_string())
        };
        let list = tokio::time::timeout(Duration::from_secs(30), listing)
            .await
            .map_err(|_| "no answer".to_string())??;
        let found: Vec<Model> = list
            .as_array()
            .into_iter()
            .flatten()
            // "default" repeats one of the others.
            .filter(|m| m["value"] != "default")
            .filter_map(|m| {
                Some(Model {
                    provider: "claude".into(),
                    model: m["value"].as_str()?.into(),
                    name: claude_name(m["resolvedModel"].as_str()?),
                    detail: m["description"].as_str().unwrap_or_default().into(),
                    efforts: strings(&m["supportedEffortLevels"]),
                    images: true,
                    hears: false,
                    older: m["overflow"] == true,
                })
            })
            .collect();
        if let Ok(mut cache) = self.claude_models.lock() {
            cache.clone_from(&found);
        }
        Ok(found)
    }

    pub async fn claude(&self, turn: &Turn<'_>) -> Result<(), String> {
        let tools = turn.tools;
        let web = match tools.internet {
            Access::Deny => "",
            _ => "WebSearch,WebFetch",
        };
        let mut args = CLAUDE_STREAM.to_vec();
        args[CLAUDE_TOOLS] = web;
        args.extend([
            "--model",
            turn.model,
            "--include-partial-messages",
            "--system-prompt",
            turn.system,
            // Questions about permission come to us, over the same pipe.
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            "default",
        ]);
        if !turn.effort.is_empty() {
            args.extend(["--effort", turn.effort]);
        }
        if tools.internet == Access::Allow {
            args.extend(["--allowedTools", web]);
        }
        if !tools.offered(false).is_empty() {
            // A tool server that lives in this process.
            args.extend([
                "--mcp-config",
                r#"{"mcpServers":{"trove":{"type":"sdk","name":"trove"}}}"#,
            ]);
        }
        let mut run = self.start(&self.claude, &args)?;
        let mut content = Vec::new();
        for (kind, of) in [("document", PDF), ("image", "image/")] {
            content.extend(files(turn.messages, of).map(|f| {
                let mut block = json!({ "type": kind, "source":
                    { "type": "base64", "media_type": f.mime, "data": f.data } });
                if kind == "document" {
                    block["title"] = f.name.as_str().into();
                }
                block
            }));
        }
        content.push(json!({ "type": "text", "text": transcript(turn.messages, true) }));
        let message = json!({ "type": "user", "session_id": "", "parent_tool_use_id": null,
            "message": { "role": "user", "content": content } });
        run.write(&format!("{message}\n")).await?;
        let mut words = Words::new(turn.sink);
        while let Some(event) = run.read().await? {
            if event["event"]["type"] == "message_start" {
                words.anew();
            }
            if let Some(text) = event["event"]["delta"]["text"].as_str() {
                words.say(text).await;
            }
            match event["type"].as_str() {
                Some("control_request") => {
                    let response = claude_asks(&event["request"], turn).await;
                    let reply = json!({ "type": "control_response", "response": {
                        "subtype": "success", "request_id": event["request_id"],
                        "response": response } });
                    run.write(&format!("{reply}\n")).await?;
                }
                Some("result") => {
                    return if event["is_error"] == true {
                        Err(event["result"].as_str().unwrap_or("Claude failed").into())
                    } else {
                        Ok(())
                    };
                }
                _ => {}
            }
        }
        let status = run.child.wait().await.map_err(|e| e.to_string())?;
        Err(format!("Claude stopped without an answer ({status})"))
    }

    /// Starts `codex app-server`, the interface that streams, and greets it.
    async fn app_server(&self, search: bool, tools: bool) -> Result<Run, String> {
        if !installed(&self.codex) {
            return Err("not installed on the server".into());
        }
        let mut args = vec![
            "app-server".to_string(),
            "-c".into(),
            format!(
                "web_search=\"{}\"",
                if search { "live" } else { "disabled" }
            ),
            "-c".into(),
            "mcp_servers={}".into(),
        ];
        // Codex reaches our tools through this; without any, it stays off.
        let host = (!tools).then_some(&"code_mode_host");
        for feature in CODEX_OFF.iter().chain(host) {
            args.extend(["-c".into(), format!("features.{feature}=false")]);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut run = self.start(&self.codex, &args)?;
        request(
            &mut run,
            1,
            "initialize",
            json!({
                "clientInfo": { "name": "trove", "title": "Trove", "version": env!("CARGO_PKG_VERSION") },
                // Needed for `environments` below.
                "capabilities": { "experimentalApi": true },
            }),
        )
        .await?;
        run.write("{\"method\":\"initialized\"}\n").await?;
        Ok(run)
    }

    pub async fn codex_models(&self) -> Result<Vec<Model>, String> {
        let cached = self
            .codex_models
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        if !cached.is_empty() {
            return Ok(cached);
        }
        let listing = async {
            let mut run = self.app_server(false, false).await?;
            let result = request(&mut run, 2, "model/list", json!({})).await?;
            Ok::<_, String>(
                result["data"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|m| m["hidden"] != true)
                    .filter_map(|m| {
                        let takes = strings(&m["inputModalities"]);
                        Some(Model {
                            provider: "codex".into(),
                            model: m["model"].as_str()?.into(),
                            name: m["displayName"].as_str()?.into(),
                            detail: m["description"].as_str().unwrap_or_default().into(),
                            efforts: m["supportedReasoningEfforts"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|e| e["reasoningEffort"].as_str())
                                // These two work on their own for a long time.
                                .filter(|e| !["ultra", "persistent"].contains(e))
                                .map(String::from)
                                .collect(),
                            images: takes.contains(&"image".into()),
                            hears: takes.contains(&"audio".into()),
                            older: false,
                        })
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let found = tokio::time::timeout(Duration::from_secs(20), listing)
            .await
            .map_err(|_| "no answer".to_string())??;
        if let Ok(mut cache) = self.codex_models.lock() {
            cache.clone_from(&found);
        }
        Ok(found)
    }

    pub async fn codex(&self, turn: &Turn<'_>) -> Result<(), String> {
        let (tools, sink) = (turn.tools, turn.sink);
        // Allowed: Codex's own search. Asking: a page fetcher of ours that asks.
        let search = tools.internet == Access::Allow;
        let offered = tools.offered(matches!(tools.internet, Access::Ask | Access::Auto));
        let mut run = self.app_server(search, !offered.is_empty()).await?;
        let ours: Vec<Value> = offered
            .into_iter()
            .map(|(name, about, schema)| {
                json!({ "type": "function", "name": name,
                    "description": about, "inputSchema": schema })
            })
            .collect();
        let thread = request(
            &mut run,
            2,
            "thread/start",
            json!({
                "model": turn.model,
                "cwd": self.work,
                "dynamicTools": ours,
                // No environment: no files to read, nothing to run commands in.
                "environments": [],
                "sandbox": "read-only",
                "approvalPolicy": "never",
                "ephemeral": true,
                "baseInstructions": turn.system,
            }),
        )
        .await?;
        let mut input = vec![json!({ "type": "text", "text": transcript(turn.messages, false) })];
        for kind in ["image", "audio"] {
            let of = format!("{kind}/");
            input
                .extend(files(turn.messages, &of).map(|f| json!({ "type": kind, "url": f.url() })));
        }
        let mut params = json!({ "threadId": thread["thread"]["id"], "input": input });
        if !turn.effort.is_empty() {
            params["effort"] = turn.effort.into();
        }
        let start = json!({ "id": 3, "method": "turn/start", "params": params });
        run.write(&format!("{start}\n")).await?;
        let mut failure = None;
        let mut words = Words::new(sink);
        while let Some(message) = run.read().await? {
            let params = &message["params"];
            match message["method"].as_str() {
                Some("item/tool/call") if !message["id"].is_null() => {
                    let name = params["tool"].as_str().unwrap_or_default();
                    let done = tools.run(name, &params["arguments"]).await;
                    let success = done.is_ok();
                    let said = done.unwrap_or_else(Said::from);
                    let mut items = vec![json!({ "type": "inputText", "text": said.text })];
                    items.extend(
                        said.picture
                            .map(|p| json!({ "type": "inputImage", "imageUrl": p.url() })),
                    );
                    let reply = json!({ "id": message["id"],
                        "result": { "success": success, "contentItems": items } });
                    run.write(&format!("{reply}\n")).await?;
                }
                // Any other request, such as for an approval: always no.
                Some(_) if !message["id"].is_null() => {
                    let no = json!({ "id": message["id"],
                        "error": { "code": -32601, "message": "not available" } });
                    run.write(&format!("{no}\n")).await?;
                }
                Some("item/started") if params["item"]["type"] == "agentMessage" => words.anew(),
                Some("item/agentMessage/delta") => {
                    if let Some(text) = params["delta"].as_str() {
                        words.say(text).await;
                    }
                }
                Some("error") => failure = params["error"]["message"].as_str().map(String::from),
                Some("turn/completed") => {
                    return if params["turn"]["status"] == "completed" {
                        Ok(())
                    } else {
                        Err(params["turn"]["error"]["message"]
                            .as_str()
                            .map(String::from)
                            .or(failure)
                            .unwrap_or_else(|| "Codex failed".into()))
                    };
                }
                None if message["id"] == 3 && !message["error"].is_null() => {
                    return Err(message["error"]["message"].to_string());
                }
                _ => {}
            }
        }
        let status = run.child.wait().await.map_err(|e| e.to_string())?;
        Err(failure.unwrap_or_else(|| format!("Codex stopped without an answer ({status})")))
    }
}

/// Sends one request and waits for its answer.
async fn request(run: &mut Run, id: u32, method: &str, params: Value) -> Result<Value, String> {
    let message = json!({ "id": id, "method": method, "params": params });
    run.write(&format!("{message}\n")).await?;
    while let Some(mut reply) = run.read().await? {
        if reply["id"] == id && reply["method"].is_null() {
            return match reply["error"]["message"].as_str() {
                Some(why) => Err(why.into()),
                None => Ok(reply["result"].take()),
            };
        }
    }
    Err("Codex closed the connection".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn claude_names() {
        for (id, name) in [
            ("claude-opus-5-6", "Claude Opus 5.6"),
            ("claude-haiku-4-5-20251001", "Claude Haiku 4.5"),
            ("claude-sonnet-5", "Claude Sonnet 5"),
            ("claude-opus-5-6[1m]", "Claude Opus 5.6"),
        ] {
            assert_eq!(super::claude_name(id), name);
        }
    }
}
