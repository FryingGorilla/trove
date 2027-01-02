//! Each feature through its HTTP routes, against a fresh database.
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Server {
    router: Router,
    cookie: String,
    db: crate::store::Db,
    _dir: tempfile::TempDir,
}

fn server() -> Server {
    let dir = tempfile::tempdir().unwrap();
    let (router, db, _) = crate::app(dir.path()).unwrap();
    crate::auth::set_password(&db, "me", "correct horse").unwrap();
    let Ok(token) = crate::auth::start_session(&db, 1) else {
        panic!("no session");
    };
    Server {
        router,
        cookie: format!("trove_session={token}"),
        db,
        _dir: dir,
    }
}

impl Server {
    async fn send(
        &self,
        method: &str,
        url: &str,
        body: &str,
        want: u16,
        headers: &[(&str, &str)],
    ) -> String {
        let mut request = Request::builder().method(method).uri(url);
        if !headers.iter().any(|(name, _)| *name == "cookie") {
            request = request.header("cookie", &self.cookie);
        }
        if !body.is_empty() {
            request = request.header("content-type", "application/json");
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(Body::from(body.to_owned())).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let out = to_bytes(response.into_body(), 1 << 24).await.unwrap();
        let out = String::from_utf8_lossy(&out).into_owned();
        assert_eq!(status, want, "{method} {url} {body}: {out}");
        out
    }

    async fn call(&self, method: &str, url: &str, body: &str, want: u16) -> String {
        self.send(method, url, body, want, &[]).await
    }

    async fn get(&self, url: &str) -> Value {
        serde_json::from_str(&self.call("GET", url, "", 200).await).unwrap()
    }
}

#[tokio::test]
async fn todos() {
    let s = server();
    let u = "/api/todos";
    s.call("POST", u, r#"{"title":"  "}"#, 400).await;
    s.call("POST", u, r#"{"title":"x","due":"2026-1-5"}"#, 400)
        .await;
    s.call("POST", u, r#"{"title":"x","start":"9:00"}"#, 400)
        .await;
    s.call("POST", u, r#"{"title":"someday"}"#, 201).await;
    s.call(
        "POST",
        u,
        r#"{"title":"soon","due":"2026-12-29","start":"09:00","minutes":30}"#,
        201,
    )
    .await;
    s.call("PATCH", "/api/todos/2", r#"{"done":true}"#, 204)
        .await;
    s.call("PATCH", "/api/todos/2", r#"{"title":"sooner"}"#, 204)
        .await;
    assert_eq!(
        s.get(u).await[1],
        json!({"id": 2, "title": "sooner", "due": "2026-12-29", "start": "09:00",
            "minutes": 30, "done": true, "plan": true, "priority": 0, "repeat": "",
            "list": "", "notes": "", "steps": []}),
        "an edit must keep the other fields"
    );
    s.call("PATCH", "/api/todos/9", r#"{"done":true}"#, 404)
        .await;
    s.call("DELETE", "/api/todos/1", "", 204).await;
    s.call("DELETE", "/api/todos/1", "", 404).await;
    // Finishing a repeating task puts the next one on the list, once.
    s.call(
        "POST",
        u,
        r#"{"title":"water","due":"2099-01-01","repeat":"weekly","priority":2,
            "steps":[{"text":"fill the can","done":true}]}"#,
        201,
    )
    .await;
    s.call("PATCH", "/api/todos/3", r#"{"done":true}"#, 204)
        .await;
    s.call("PATCH", "/api/todos/3", r#"{"done":true}"#, 204)
        .await;
    let all = s.get(u).await;
    let next: Vec<&serde_json::Value> = all
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["title"] == "water" && t["done"] == false)
        .collect();
    assert_eq!(next.len(), 1);
    assert_eq!(
        (
            &next[0]["due"],
            &next[0]["priority"],
            &next[0]["steps"][0]["done"]
        ),
        (&json!("2099-01-08"), &json!(2), &json!(false))
    );
    s.call("POST", u, r#"{"title":"x","priority":9}"#, 400)
        .await;
}

#[tokio::test]
async fn notes() {
    let s = server();
    s.call(
        "POST",
        "/api/notes",
        r#"{"title":"list","body":"- [ ] milk","color":3}"#,
        201,
    )
    .await;
    s.call(
        "POST",
        "/api/notes/1/files",
        r#"{"mime":"text/html","data":"eA=="}"#,
        400,
    )
    .await;
    s.call(
        "POST",
        "/api/notes/1/files",
        r#"{"mime":"image/png","data":"eA=="}"#,
        201,
    )
    .await;
    s.call(
        "POST",
        "/api/notes/9/files",
        r#"{"mime":"image/png","data":"eA=="}"#,
        404,
    )
    .await;
    assert_eq!(s.call("GET", "/api/note-files/1", "", 200).await, "x");
    let note = s.get("/api/notes").await[0].clone();
    assert_eq!(
        (&note["body"], &note["files"][0]["id"]),
        (&json!("- [ ] milk"), &json!(1))
    );
    s.call(
        "PUT",
        "/api/notes/1",
        r#"{"body":"changed","pinned":true}"#,
        204,
    )
    .await;
    // The earlier text is kept, and can be brought back.
    let old = s.get("/api/notes/1/versions").await;
    assert_eq!(old[0]["body"], "- [ ] milk");
    let back = format!("/api/notes/1/versions/{}", old[0]["id"]);
    s.call("POST", &back, "", 204).await;
    assert_eq!(s.get("/api/notes").await[0]["body"], "- [ ] milk");
    // First to the trash, then for good.
    s.call("DELETE", "/api/notes/1", "", 204).await;
    assert_eq!(s.get("/api/notes").await[0]["deleted"], true);
    s.call("POST", "/api/notes/1/restore", "", 204).await;
    s.call("DELETE", "/api/notes/1", "", 204).await;
    s.call("DELETE", "/api/notes/1", "", 204).await;
    s.call("GET", "/api/note-files/1", "", 404).await;
}

#[tokio::test]
async fn habits() {
    let s = server();
    s.call(
        "POST",
        "/api/habits",
        r#"{"name":"run","times":3,"period":2}"#,
        400,
    )
    .await;
    s.call(
        "POST",
        "/api/habits",
        r#"{"name":"read","times":3,"period":7}"#,
        201,
    )
    .await;
    let day = "/api/habits/1/days/2026-12-25";
    s.call("PUT", day, r#"{"value":1}"#, 204).await;
    s.call("PUT", day, r#"{"value":-1}"#, 204).await;
    assert_eq!(
        s.get("/api/habits").await[0]["days"],
        json!({"2026-12-25": -1})
    );
    s.call("PUT", day, r#"{"value":null}"#, 204).await;
    assert_eq!(s.get("/api/habits").await[0]["days"], json!({}));
    s.call(
        "PUT",
        "/api/habits/9/days/2026-12-25",
        r#"{"value":1}"#,
        404,
    )
    .await;
    s.call("POST", "/api/import/loop", "not a database", 400)
        .await;
}

#[tokio::test]
async fn calendar() {
    let s = server();
    let u = "/api/events";
    s.call(
        "POST",
        u,
        r#"{"title":"x","day":"2026-12-29","start":"10:00","end":"09:00"}"#,
        400,
    )
    .await;
    s.call(
        "POST",
        u,
        r#"{"title":"dentist","day":"2026-12-29","start":"10:00","end":"11:00"}"#,
        201,
    )
    .await;
    assert_eq!(s.get(u).await[0]["title"], "dentist");
    s.call(
        "POST",
        "/api/feeds",
        r#"{"name":"g","url":"http://x"}"#,
        400,
    )
    .await;
    s.call(
        "POST",
        "/api/feeds",
        r#"{"name":"g","url":"https://127.0.0.1/x.ics"}"#,
        201,
    )
    .await;
    // The address is a secret, and a private one is never fetched.
    assert_eq!(s.get("/api/feeds").await, json!([{"id": 1, "name": "g"}]));
    s.call("GET", "/api/feeds/1/ics", "", 400).await;
}

#[tokio::test]
async fn error_log() {
    let s = server();
    s.call("POST", "/api/errors", r#"{"message":"boom"}"#, 204)
        .await;
    assert_eq!(s.get("/api/errors").await[0]["message"], "boom");
    s.call("DELETE", "/api/errors", "", 204).await;
    assert_eq!(s.get("/api/errors").await, json!([]));
    s.call("POST", "/api/ai/approve", r#"{"id":"x","allow":true}"#, 404)
        .await;
}

#[tokio::test]
async fn export_and_restore() {
    let s = server();
    s.call("POST", "/api/todos", r#"{"title":"keep"}"#, 201)
        .await;
    s.call("POST", "/api/habits", r#"{"name":"walk"}"#, 201)
        .await;
    s.call(
        "PUT",
        "/api/habits/1/days/2026-12-28",
        r#"{"value":1}"#,
        204,
    )
    .await;
    let saved = s.call("GET", "/api/export", "", 200).await;

    s.call("DELETE", "/api/todos/1", "", 204).await;
    s.call("DELETE", "/api/habits/1", "", 204).await;
    s.call("POST", "/api/restore", &saved, 204).await;
    assert_eq!(s.call("GET", "/api/export", "", 200).await, saved);

    // A bad file changes nothing.
    let mut bad: Value = serde_json::from_str(&saved).unwrap();
    bad["tables"]["notes"] = json!([{"body) VALUES ('x'); --": 1}]);
    s.call("POST", "/api/restore", &bad.to_string(), 400).await;
    s.call("POST", "/api/restore", r#"{"version":1,"tables":{}}"#, 400)
        .await;
    assert_eq!(s.call("GET", "/api/export", "", 200).await, saved);
}

#[tokio::test]
async fn restore_keeps_deleted_homework_unlinked() {
    let s = server();
    let mut old = s.get("/api/export").await;
    old["tables"]
        .as_object_mut()
        .unwrap()
        .remove("school_edits");
    old["tables"]["school_tasks"] = json!([{
        "subject": "Art", "due": "2030-10-12", "text": "Draw a bridge", "todo": 1
    }]);
    s.call("POST", "/api/restore", &old.to_string(), 204).await;
    s.call("POST", "/api/todos", r#"{"title":"Repair a kite"}"#, 201)
        .await;
    let tables = &s.get("/api/export").await["tables"];
    assert_eq!(tables["todos"][0]["id"], 1);
    assert_eq!(tables["school_tasks"][0]["todo"], 0);
    assert_eq!(tables["school_tasks"][0]["assigned"], "");
    assert_eq!(tables["school_edits"], json!([]));
}

#[tokio::test]
async fn other_sites_cannot_write() {
    let s = server();
    let body = r#"{"title":"x"}"#;
    s.send(
        "POST",
        "/api/todos",
        body,
        403,
        &[("sec-fetch-site", "cross-site")],
    )
    .await;
    s.send(
        "POST",
        "/api/todos",
        body,
        403,
        &[("origin", "https://evil.example"), ("host", "trove")],
    )
    .await;
    s.send(
        "POST",
        "/api/todos",
        body,
        201,
        &[("origin", "https://trove"), ("host", "trove")],
    )
    .await;
}

#[tokio::test]
async fn serves_the_interface() {
    let s = server();
    assert!(
        s.call("GET", "/", "", 200)
            .await
            .contains("<title>Trove</title>")
    );
    s.call("GET", "/api/nothing", "", 404).await;
    s.call("GET", "/../Cargo.toml", "", 404).await;
}

#[tokio::test]
async fn needs_signing_in() {
    let s = server();
    let none = [("cookie", "")];
    s.send("GET", "/api/todos", "", 401, &none).await;
    s.send("GET", "/api/export", "", 401, &none).await;
    s.send("POST", "/api/ai/chat", "{}", 401, &none).await;
    s.send("GET", "/", "", 200, &none).await;
    s.send("POST", "/api/login", r#"{"password":"wrong"}"#, 403, &none)
        .await;
    s.send(
        "POST",
        "/api/login",
        r#"{"password":"correct horse"}"#,
        204,
        &none,
    )
    .await;
    s.call("POST", "/api/logout", "", 204).await;
    s.call("GET", "/api/me", "", 401).await;
}

#[tokio::test]
async fn saved_chats() {
    let s = server();
    let chat = r#"{"model":"claude:sonnet","messages":[{"role":"user","content":"Hi\nthere"}]}"#;
    s.call("POST", "/api/chats", chat, 201).await;
    let listed = s.get("/api/chats").await;
    assert_eq!(listed[0]["title"], "Hi");
    assert_eq!(listed[0]["model"], "claude:sonnet");
    assert!(listed[0]["at"].as_i64().unwrap() > 0);
    assert_eq!(s.get("/api/chats/1").await["model"], "claude:sonnet");
    s.call("DELETE", "/api/chats/1", "", 204).await;
    s.call("GET", "/api/chats/1", "", 404).await;
    let flag =
        r#"{"provider":"claude","model":"--help","messages":[{"role":"user","content":"x"}]}"#;
    s.call("POST", "/api/ai/chat", flag, 400).await;
}

/// A Claude that says one thing, waits for the file `go`, and says another.
const SLOW: &str = r#"#!/bin/sh
read -r asked
echo '{"event":{"type":"message_start"}}'
echo '{"event":{"delta":{"text":"One."}}}'
while [ ! -e go ]; do sleep 0.02; done
echo '{"event":{"type":"message_start"}}'
echo '{"event":{"delta":{"text":"Two."}}}'
echo '{"type":"result","is_error":false}'
"#;

#[tokio::test]
async fn a_reply_goes_on_without_the_page() {
    use std::os::unix::fs::PermissionsExt;
    use tokio_stream::StreamExt;
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    std::fs::write(&claude, SLOW).unwrap();
    std::fs::set_permissions(&claude, PermissionsExt::from_mode(0o755)).unwrap();
    let (router, db, services) = crate::app(dir.path()).unwrap();
    crate::auth::set_password(&db, "me", "correct horse").unwrap();
    let Ok(token) = crate::auth::start_session(&db, 1) else {
        panic!("no session");
    };
    let cookie = format!("trove_session={token}");
    let go = dir.path().join("ai/go");
    let s = Server {
        router,
        cookie,
        db,
        _dir: dir,
    };
    // A page that asks, hears the beginning and is gone.
    let ask = async |body: Value| {
        let request = Request::post("/api/ai/chat")
            .header("cookie", &s.cookie)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = s.router.clone().oneshot(request).await.unwrap();
        assert_eq!(answer.status(), 200);
        let mut lines = answer.into_body().into_data_stream();
        let mut heard = String::new();
        while !heard.contains("One.") {
            heard.push_str(&String::from_utf8_lossy(
                &lines.next().await.unwrap().unwrap(),
            ));
        }
    };
    let until = async |url: &str, what: &str| {
        for _ in 0..500 {
            let found = s.call("GET", url, "", 200).await;
            if found.contains(what) {
                return serde_json::from_str::<Value>(&found).unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("{url} never had {what}");
    };
    let hi = json!({ "role": "user", "content": "Hi" });
    let (first, second, third) = ("aaaaaaaa", "bbbbbbbb", "cccccccc");
    // The page still thinks the workspace is there. Ordinary chat must work
    // even though no worker has connected.
    let asked = json!({ "provider": "claude", "model": "haiku", "reply": first, "messages": [hi],
        "scripts": true, "workspace": "abcdef12" });
    ask(asked).await;
    assert_eq!(s.get("/api/chats").await[0]["writing"], true);
    let chat = s.get("/api/chats/1").await;
    assert_eq!(chat["reply"], first);
    assert_eq!(chat["messages"].as_array().unwrap().len(), 1);
    std::fs::write(&go, "").unwrap();
    let chat = until("/api/chats/1", "Two.").await;
    assert_eq!(chat["messages"][1]["content"], "One.\n\nTwo.");
    assert!(chat["reply"].is_null());
    // It is found in its chat now, and waits there to be seen.
    s.call("GET", "/api/ai/replies/aaaaaaaa", "", 404).await;
    assert_eq!(s.get("/api/chats").await[0]["unseen"], 1);
    assert_eq!(
        s.get("/api/attention").await["chat"][0],
        "1 answer is ready"
    );
    s.call("POST", "/api/chats/1/seen", "", 204).await;
    assert!(s.get("/api/attention").await["chat"].is_null());

    // Stopped: what there is of it stays.
    std::fs::remove_file(&go).unwrap();
    let messages = json!([hi, chat["messages"][1], hi]);
    let asked = json!({ "provider": "claude", "model": "haiku", "reply": second, "chat": 1,
        "messages": messages });
    ask(asked.clone()).await;
    s.call("DELETE", "/api/ai/replies/bbbbbbbb", "", 204).await;
    let chat = until("/api/chats/1", "\"reply\":null").await;
    assert_eq!(chat["messages"][3]["content"], "One.");
    assert_eq!(s.get("/api/chats").await.as_array().unwrap().len(), 1);

    // Nothing of a temporary one is kept, but it can be fetched.
    let asked = json!({ "provider": "claude", "model": "haiku", "reply": third, "temporary": true,
        "messages": [hi] });
    ask(asked).await;
    std::fs::write(&go, "").unwrap();
    let heard = s.call("GET", "/api/ai/replies/cccccccc", "", 200).await;
    assert!(heard.starts_with(r#"{"so_far":"#) && heard.contains("Two."));
    assert!(heard.ends_with("{\"done\":true}\n"));
    assert_eq!(s.get("/api/chats").await.as_array().unwrap().len(), 1);

    // Trove itself ends in the middle of one.
    std::fs::remove_file(&go).unwrap();
    let asked = json!({ "provider": "claude", "model": "haiku", "reply": first, "chat": 1,
        "messages": messages });
    ask(asked).await;
    crate::ai::wrap_up(&services.ai, &s.db);
    let chat = s.get("/api/chats/1").await;
    assert_eq!(chat["messages"][3]["content"], "One.");
    assert!(
        chat["messages"][3]["error"]
            .as_str()
            .unwrap()
            .contains("restarted")
    );
}

#[tokio::test]
async fn browsers_keep_what_cannot_change() {
    let s = server();
    let kept = async |path: &str| {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let answer = s.router.clone().oneshot(request).await.unwrap();
        answer.headers()["cache-control"]
            .to_str()
            .unwrap()
            .to_string()
    };
    let page = s.call("GET", "/", "", 200).await;
    let (_, rest) = page.split_once("src=\"/assets/").unwrap();
    let script = rest.split('"').next().unwrap();
    assert!(
        kept(&format!("/assets/{script}"))
            .await
            .contains("immutable")
    );
    // The page itself may change with every update, and a missing file may come.
    assert_eq!(kept("/").await, "no-cache");
    assert_eq!(kept("/assets/none.js").await, "no-cache");
}

#[tokio::test]
async fn the_addon_opens_one_door() {
    let s = server();
    let (file, door) = (
        "/api/school/addon.xpi?at=https://trove",
        "/api/school/stuudium",
    );
    // It is made for the Trove that it comes from, and only for you.
    s.send("GET", file, "", 400, &[("host", "elsewhere")]).await;
    s.send("GET", file, "", 401, &[("host", "trove"), ("cookie", "")])
        .await;
    let token = async || {
        let made = s.send("GET", file, "", 200, &[("host", "trove")]).await;
        assert!(made.starts_with("PK") && made.contains(r#""https://trove/*""#));
        let (_, rest) = made.split_once(r#""token":""#).unwrap();
        format!("Bearer {}", rest.split('"').next().unwrap())
    };
    let first = token().await;
    let second = token().await;
    let with = |token: &'static str| [("cookie", ""), ("authorization", token)];
    // A browser asks twice: the one it did not use is gone.
    let (first, second) = (first.leak(), second.leak());
    s.send("GET", door, "", 401, &with(first)).await;
    let answer = s.send("GET", door, "", 200, &with(second)).await;
    assert_eq!(answer, r#"{"needed":true}"#);
    for other in ["/api/school", "/api/todos", "/api/devices", "/dav/", file] {
        s.send("GET", other, "", 401, &with(second)).await;
    }
    // Signing Trove out of Stuudium takes the token back.
    s.call("PUT", door, r#"{"cookie":""}"#, 200).await;
    s.send("GET", door, "", 401, &with(second)).await;
}

#[tokio::test]
async fn terminal_needs_our_page_and_a_session() {
    let s = server();
    s.send("GET", "/api/terminal", "", 401, &[("cookie", "")])
        .await;
    let other = [("origin", "https://evil.example"), ("host", "trove")];
    let upgrade = [
        ("connection", "upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-version", "13"),
        ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    // Without a real connection the upgrade itself cannot happen here.
    let answer = s
        .send(
            "GET",
            "/api/terminal",
            "",
            426,
            &[&other[..], &upgrade].concat(),
        )
        .await;
    assert!(!answer.is_empty());
}

#[tokio::test]
async fn saved_hosts() {
    let s = server();
    let u = "/api/hosts";
    for bad in [("-oProxyCommand=x", "pc"), ("me", "-v"), ("me", "a b")] {
        let body = json!({"name": "x", "user": bad.0, "address": bad.1});
        s.call("POST", u, &body.to_string(), 400).await;
    }
    // Two computers that can be woken, and one that is always on.
    let at = "http://127.0.0.1:9";
    let computers = json!([
        {"name": "shelf", "url": at, "token": "", "mac": ""},
        {"name": "desk", "url": at, "token": "", "mac": "0a:1b:2c:3d:4e:5f"},
        {"name": "attic", "url": at, "token": "", "mac": "0a:1b:2c:3d:4e:60"}]);
    s.call("PUT", "/api/ai/hosts", &computers.to_string(), 204)
        .await;
    let attic = r#"{"name":"Attic","user":"me","address":"100.1.2.3","computer":"attic"}"#;
    s.call("POST", u, attic, 201).await;
    // Saved when there was only one computer, which had no name here.
    s.db.lock()
        .execute_batch(
            "INSERT INTO hosts (name, user, address, wake) VALUES
             ('old', 'me', '100.1.2.4', 1), ('always on', 'me', '100.1.2.5', 0)",
        )
        .unwrap();
    let list = s.get("/api/terminal/hosts").await;
    assert_eq!(list["hosts"][0]["id"], 0);
    let wakes: Vec<_> = (0..4)
        .map(|i| list["hosts"][i]["computer"].clone())
        .collect();
    assert_eq!(wakes, ["", "attic", "desk", ""]);
    s.call("DELETE", "/api/hosts/1", "", 204).await;

    // Both can be restarted into other modes, when they have any.
    let found = s.get("/api/computers").await;
    assert_eq!(found[0]["name"], "desk");
    assert_eq!(
        found[1],
        json!({"name": "attic", "modes": [], "current": ""})
    );
    assert_eq!(found.as_array().unwrap().len(), 2);
    s.call("POST", "/api/computers/shelf/mode", r#"{"mode":"ai"}"#, 400)
        .await;
}

#[tokio::test]
async fn pairing_waits_for_your_yes() {
    let s = server();
    let none = [("cookie", "")];
    let ask =
        r#"{"name":"pc","url":"http://100.64.0.9:10533","token":"0123456789abcdef","mac":""}"#;
    // Asking needs no sign-in; looking and answering do.
    s.send("POST", "/api/pair", ask, 200, &none).await;
    s.send("GET", "/api/pair", "", 401, &none).await;
    s.send("POST", "/api/pair/1", r#"{"accept":true}"#, 401, &none)
        .await;
    let elsewhere = [("cookie", ""), ("sec-fetch-site", "cross-site")];
    s.send("POST", "/api/pair", ask, 403, &elsewhere).await;
    let waiting = s.get("/api/pair").await;
    assert_eq!(waiting[0]["replaces"], false);
    assert!(waiting[0].get("token").is_none());
    // Nothing is paired until you say so.
    assert_eq!(s.get("/api/ai/hosts").await.as_array().unwrap().len(), 0);
    let id = waiting[0]["id"].as_i64().unwrap();
    s.call(
        "POST",
        &format!("/api/pair/{id}"),
        r#"{"accept":true}"#,
        204,
    )
    .await;
    assert_eq!(s.get("/api/ai/hosts").await[0]["name"], "pc");
    assert_eq!(s.get("/api/pair").await, json!([]));
    let again = s.send("POST", "/api/pair", ask, 200, &none).await;
    assert!(again.contains("true"), "{again}");
    // A dismissed asking changes nothing.
    let other = ask.replace("100.64.0.9", "100.64.0.10");
    s.send("POST", "/api/pair", &other, 200, &none).await;
    assert_eq!(s.get("/api/pair").await[0]["replaces"], true);
    let id = s.get("/api/pair").await[0]["id"].as_i64().unwrap();
    s.call(
        "POST",
        &format!("/api/pair/{id}"),
        r#"{"accept":false}"#,
        204,
    )
    .await;
    assert_eq!(
        s.get("/api/ai/hosts").await[0]["url"],
        "http://100.64.0.9:10533"
    );
}

#[tokio::test]
async fn status() {
    let s = server();
    assert!(
        s.get("/api/status").await["now"]["memory"]
            .as_f64()
            .unwrap()
            > 0.0
    );
}

#[tokio::test]
async fn loop_backup() {
    let s = server();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loop.db");
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "CREATE TABLE Habits (Id INTEGER PRIMARY KEY, name TEXT, question TEXT, color INTEGER,
             type INTEGER, unit TEXT, target_value REAL, freq_num INTEGER, freq_den INTEGER,
             archived INTEGER, position INTEGER);
         CREATE TABLE Repetitions (habit INTEGER, timestamp INTEGER, value INTEGER);
         INSERT INTO Habits VALUES (7, 'Run', 'Did you?', 3, 0, '', 0, 3, 7, 0, 0);
         INSERT INTO Repetitions VALUES (7, 1798416000000, 2), (7, 1798329600000, 3);",
    )
    .unwrap();
    drop(old);
    let count = crate::habits::import_loop(&mut s.db.lock(), &path).ok();
    assert_eq!(count, Some(1));
    let habit = s.get("/api/habits").await[0].clone();
    assert_eq!(habit["days"], json!({"2026-12-27": -1, "2026-12-28": 1}));
    assert_eq!((&habit["times"], &habit["period"]), (&json!(3), &json!(7)));
}

#[tokio::test]
async fn memory() {
    let s = server();
    s.call("POST", "/api/memory/entries", r#"{"text":"  "}"#, 400)
        .await;
    s.call(
        "POST",
        "/api/memory/entries",
        r#"{"text":"mornings\nfor writing"}"#,
        201,
    )
    .await;
    assert_eq!(
        s.get("/api/memory").await,
        json!({"enabled": true, "change": "ask",
            "entries": [{"id": 1, "kind": "fact", "text": "mornings for writing",
                "updated": chrono::Utc::now().date_naive().to_string()}]})
    );
    s.call(
        "PUT",
        "/api/memory",
        r#"{"enabled":false,"change":"deny"}"#,
        204,
    )
    .await;
    assert_eq!(s.get("/api/memory").await["change"], "deny");
    s.call("DELETE", "/api/memory/entries/1", "", 204).await;
}

#[tokio::test]
async fn habit_times() {
    let s = server();
    s.call(
        "POST",
        "/api/habits",
        r#"{"name":"run","minutes":30,"plan":true}"#,
        201,
    )
    .await;
    let url = "/api/habits/1/slots/2026-12-29";
    s.call("PUT", url, r#"{"start":"07:00","minutes":30}"#, 204)
        .await;
    assert_eq!(
        s.get("/api/habits").await[0]["slots"]["2026-12-29"]["start"],
        "07:00"
    );
    s.call("PUT", url, r#"{"start":"","minutes":0}"#, 204).await;
    assert_eq!(s.get("/api/habits").await[0]["slots"], json!({}));
}

#[tokio::test]
async fn planner_settings_and_google_off() {
    let s = server();
    let mut settings = s.get("/api/planner").await;
    assert_eq!(settings["wake"], "07:00");
    settings["zone"] = "Europe/Tallinn".into();
    s.call("PUT", "/api/planner", &settings.to_string(), 204)
        .await;
    settings["wake"] = "7".into();
    s.call("PUT", "/api/planner", &settings.to_string(), 400)
        .await;
    assert_eq!(
        s.get("/api/google/events?from=2026-12-28&to=2026-12-29")
            .await["connected"],
        false
    );
    s.call("POST", "/api/google/sync", "", 204).await;
}

#[tokio::test]
async fn today_gathers_the_day() {
    let s = server();
    let day = s.get("/api/today").await["day"]
        .as_str()
        .unwrap()
        .to_string();
    let task = format!(r#"{{"title":"now","due":"{day}","start":"09:00"}}"#);
    s.call("POST", "/api/todos", &task, 201).await;
    s.call(
        "POST",
        "/api/todos",
        r#"{"title":"late","due":"2020-01-01"}"#,
        201,
    )
    .await;
    s.call(
        "POST",
        "/api/habits",
        r#"{"name":"read","times":1,"period":1}"#,
        201,
    )
    .await;
    s.call(
        "PUT",
        &format!("/api/habits/1/days/{day}"),
        r#"{"value":1}"#,
        204,
    )
    .await;
    let got = s.get("/api/today").await;
    assert_eq!(got["tasks"][0]["title"], "late");
    assert_eq!(got["tasks"][0]["overdue"], true);
    assert_eq!(got["tasks"][1]["overdue"], false);
    assert_eq!(got["habits"][0]["done"], true);
    assert_eq!(got["weather"], Value::Null);
}
