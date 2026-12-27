//! Each feature through its HTTP routes, against a fresh database.
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Server {
    router: Router,
    _dir: tempfile::TempDir,
}

fn server() -> Server {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = crate::app(dir.path()).unwrap();
    Server { router, _dir: dir }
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
    s.call("POST", u, r#"{"title":"  ","due":""}"#, 400).await;
    s.call("POST", u, r#"{"title":"x","due":"tomorrow"}"#, 400)
        .await;
    s.call("POST", u, r#"{"title":"x","due":"2026-1-5"}"#, 400)
        .await;
    s.call("POST", u, r#"{"title":"someday"}"#, 201).await;
    s.call("POST", u, r#"{"title":"soon","due":"2026-12-29"}"#, 201)
        .await;
    assert_eq!(
        s.get(u).await,
        json!([
            {"id": 2, "title": "soon", "due": "2026-12-29", "done": false},
            {"id": 1, "title": "someday", "due": "", "done": false},
        ])
    );
    s.call("PATCH", "/api/todos/2", r#"{"done":true}"#, 204)
        .await;
    s.call("PATCH", "/api/todos/2", r#"{"title":"sooner"}"#, 204)
        .await;
    assert_eq!(
        s.get(u).await[1],
        json!({"id": 2, "title": "sooner", "due": "2026-12-29", "done": true}),
        "an edit must keep the other fields"
    );
    s.call("PATCH", "/api/todos/9", r#"{"done":true}"#, 404)
        .await;
    s.call("DELETE", "/api/todos/1", "", 204).await;
    s.call("DELETE", "/api/todos/1", "", 404).await;
}

#[tokio::test]
async fn notes() {
    let s = server();
    s.call("POST", "/api/notes", r#"{"body":""}"#, 400).await;
    s.call("POST", "/api/notes", r#"{"body":"first"}"#, 201)
        .await;
    s.call("PUT", "/api/notes/1", r#"{"body":"changed"}"#, 204)
        .await;
    assert_eq!(s.get("/api/notes").await[0]["body"], "changed");
    s.call("DELETE", "/api/notes/1", "", 204).await;
}

#[tokio::test]
async fn habit_streak() {
    let s = server();
    s.call("POST", "/api/habits", r#"{"name":"read"}"#, 201)
        .await;
    for day in ["2026-12-25", "2026-12-26", "2026-12-27", "2026-12-20"] {
        s.call(
            "PUT",
            &format!("/api/habits/1/days/{day}"),
            r#"{"done":true}"#,
            204,
        )
        .await;
    }
    // Today not ticked yet: the streak still stands.
    assert_eq!(
        s.get("/api/habits?today=2026-12-28").await,
        json!([{"id": 1, "name": "read", "streak": 3,
            "week": [false, false, false, true, true, true, false]}])
    );
    // A whole day missed: it is over.
    assert_eq!(s.get("/api/habits?today=2026-12-29").await[0]["streak"], 0);
    s.call(
        "PUT",
        "/api/habits/9/days/2026-12-25",
        r#"{"done":true}"#,
        404,
    )
    .await;
    s.call("GET", "/api/habits", "", 400).await;
}

#[tokio::test]
async fn machines() {
    let s = server();
    s.call(
        "POST",
        "/api/machines",
        r#"{"name":"pc","mac":"nonsense"}"#,
        400,
    )
    .await;
    s.call(
        "POST",
        "/api/machines",
        r#"{"name":"pc","mac":"AA-BB-CC-DD-EE-FF"}"#,
        201,
    )
    .await;
    assert_eq!(s.get("/api/machines").await[0]["mac"], "aa:bb:cc:dd:ee:ff");
    s.call("POST", "/api/machines/9/wake", "", 404).await;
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
        r#"{"done":true}"#,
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
