//! Replies on their way. A reply belongs to the server, not to the page that
//! asked for it: the page may close, or the tablet go to sleep, and the reply
//! goes on and is kept in its chat. A page that comes back is told all there is
//! so far, and then what comes.
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, broadcast, mpsc};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use super::{Asked, Event, Message, Step};

/// How long one that is kept nowhere waits to be fetched once it is written.
const KEPT: Duration = Duration::from_secs(3600);
/// A sign of life, so that a page notices when the line is dead.
const PULSE: Duration = Duration::from_secs(15);

fn line(what: &impl Serialize) -> Bytes {
    let mut line = serde_json::to_vec(what).unwrap_or_default();
    line.push(b'\n');
    line.into()
}

/// All there is of a reply up to now.
#[derive(Serialize)]
struct Now {
    message: Message,
    /// What it is busy with.
    note: String,
    /// What it waits for a yes or a no to.
    asks: Vec<Asked>,
    #[serde(skip)]
    over: Option<Instant>,
}

pub struct Reply {
    pub id: String,
    /// The chat it is kept in, if it is.
    pub chat: Option<i64>,
    now: Mutex<Now>,
    /// Each new line, and whether it is the last.
    news: broadcast::Sender<(Bytes, bool)>,
    stop: Notify,
}

impl Reply {
    pub fn new(id: String, chat: Option<i64>) -> Self {
        Self {
            id,
            chat,
            now: Mutex::new(Now {
                message: Message::empty("assistant"),
                note: String::new(),
                asks: Vec::new(),
                over: None,
            }),
            news: broadcast::channel(256).0,
            stop: Notify::new(),
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes what has come, and passes it on to the pages that look.
    pub fn hear(&self, event: Event) {
        let mut now = self.now();
        let news = line(&event);
        match event {
            Event::Status(note) => now.note = note,
            Event::Delta(text) => {
                now.message.content.push_str(&text);
                now.note.clear();
            }
            Event::Step(step) => now.message.steps.push(step),
            Event::File(file) => {
                now.message.files.retain(|f| f.path != file.path);
                now.message.files.push(file);
            }
            Event::Ask(asked) => {
                now.note.clear();
                now.asks.push(asked);
            }
            Event::Answered(id) => now.asks.retain(|a| a.id != id),
            Event::Error(why) => now.message.error = why,
            Event::Done(_) => now.over = Some(Instant::now()),
        }
        // Still holding `now`: nobody who starts to look meanwhile misses it, or
        // gets it twice.
        let _ = self.news.send((news, now.over.is_some()));
    }

    pub fn message(&self) -> Message {
        self.now().message.clone()
    }

    /// Whether it waits for a yes or a no.
    pub fn asks(&self) -> bool {
        !self.now().asks.is_empty()
    }

    /// When it was finished.
    fn written(&self) -> Option<Instant> {
        self.now().over
    }

    /// Ends it where it is.
    pub fn stop(&self) {
        self.stop.notify_one();
    }

    pub async fn stopped(&self) {
        self.stop.notified().await;
    }

    fn so_far(&self) -> (Bytes, broadcast::Receiver<(Bytes, bool)>, bool) {
        let now = self.now();
        let so_far = line(&json!({ "so_far": { "chat": self.chat, "reply": *now } }));
        (so_far, self.news.subscribe(), now.over.is_some())
    }

    /// What there is so far and then what comes, a JSON object a line.
    pub fn follow(self: Arc<Self>) -> Response {
        let (lines, out) = mpsc::channel(16);
        tokio::spawn(async move {
            // Anew for a page that fell too far behind.
            loop {
                let (so_far, mut news, over) = self.so_far();
                if lines.send(so_far).await.is_err() {
                    return;
                }
                if over {
                    let _ = lines.send(line(&Event::Done(true))).await;
                    return;
                }
                loop {
                    let (line, last) = tokio::select! {
                        news = news.recv() => match news {
                            Ok(news) => news,
                            Err(RecvError::Lagged(_)) => break,
                            Err(RecvError::Closed) => return,
                        },
                        () = tokio::time::sleep(PULSE) => (Bytes::from_static(b"\n"), false),
                        () = lines.closed() => return,
                    };
                    if lines.send(line).await.is_err() || last {
                        return;
                    }
                }
            }
        });
        let lines = ReceiverStream::new(out).map(Ok::<_, Infallible>);
        let kind = [(header::CONTENT_TYPE, "application/x-ndjson")];
        (kind, Body::from_stream(lines)).into_response()
    }
}

/// Those being written, and those not yet fetched.
#[derive(Default)]
pub struct Replies(Mutex<Vec<Arc<Reply>>>);

impl Replies {
    fn all(&self) -> MutexGuard<'_, Vec<Arc<Reply>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new one. A chat has one at a time: an earlier one ends.
    pub fn begin(&self, id: String, chat: Option<i64>) -> Arc<Reply> {
        let reply = Arc::new(Reply::new(id, chat));
        let mut all = self.all();
        all.retain(|r| r.written().is_none_or(|at| at.elapsed() < KEPT));
        for old in all.iter() {
            if old.id == reply.id || (chat.is_some() && old.chat == chat) {
                old.stop();
            }
        }
        all.retain(|r| r.id != reply.id);
        all.push(reply.clone());
        reply
    }

    pub fn find(&self, id: &str) -> Option<Arc<Reply>> {
        self.all().iter().find(|r| r.id == id).cloned()
    }

    /// The one being written for a chat.
    pub fn of(&self, chat: i64) -> Option<Arc<Reply>> {
        let all = self.all();
        let found = all
            .iter()
            .rev()
            .find(|r| r.chat == Some(chat) && r.written().is_none());
        found.cloned()
    }

    /// Stops one, or forgets it if it is written.
    pub fn end(&self, reply: &Arc<Reply>) {
        reply.stop();
        if reply.written().is_some() {
            self.forget(reply);
        }
    }

    pub fn forget(&self, reply: &Arc<Reply>) {
        self.all().retain(|r| !Arc::ptr_eq(r, reply));
    }

    pub fn unfinished(&self) -> Vec<Arc<Reply>> {
        let all = self.all();
        all.iter()
            .filter(|r| r.written().is_none())
            .cloned()
            .collect()
    }
}

impl Event {
    /// Something that was done, with nothing more to see.
    pub fn did(title: impl Into<String>) -> Event {
        Event::Step(Step {
            title: title.into(),
            detail: String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use serde_json::Value;

    async fn lines(response: Response) -> Vec<Value> {
        let all = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        all.split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).unwrap())
            .collect()
    }

    fn asked(id: &str) -> Event {
        Event::Ask(Asked {
            id: id.into(),
            ..Asked::default()
        })
    }

    #[tokio::test]
    async fn a_page_that_comes_late_hears_all_of_it() {
        let reply = Arc::new(Reply::new("r".into(), Some(7)));
        reply.hear(Event::Delta("One".into()));
        reply.hear(Event::did("Looked"));
        reply.hear(asked("a"));
        reply.hear(asked("b"));
        reply.hear(Event::Answered("a".into()));
        let page = reply.clone().follow();
        // It looks once it is asked to, so let it.
        tokio::task::yield_now().await;
        reply.hear(Event::Delta(" two".into()));
        reply.hear(Event::Error("no more".into()));
        reply.hear(Event::Done(true));
        let heard = lines(page).await;
        let so_far = &heard[0]["so_far"];
        assert_eq!(so_far["chat"], 7);
        assert_eq!(so_far["reply"]["message"]["content"], "One");
        assert_eq!(so_far["reply"]["message"]["steps"][0]["title"], "Looked");
        assert_eq!(so_far["reply"]["asks"][0]["id"], "b");
        assert_eq!(so_far["reply"]["asks"].as_array().unwrap().len(), 1);
        assert_eq!(heard[1]["delta"], " two");
        assert_eq!(heard.last().unwrap()["done"], true);
        // And one that comes when it is over.
        let heard = lines(reply.clone().follow()).await;
        assert_eq!(heard[0]["so_far"]["reply"]["message"]["content"], "One two");
        assert_eq!(heard[0]["so_far"]["reply"]["message"]["error"], "no more");
        assert_eq!(heard.len(), 2);
    }

    #[tokio::test]
    async fn a_page_that_falls_behind_starts_anew() {
        let reply = Arc::new(Reply::new("r".into(), None));
        let page = reply.clone().follow();
        tokio::task::yield_now().await;
        for _ in 0..1000 {
            reply.hear(Event::Delta("x".into()));
        }
        reply.hear(Event::Done(true));
        let heard = lines(page).await;
        let mut text = String::new();
        for line in &heard {
            if let Some(so_far) = line["so_far"]["reply"]["message"]["content"].as_str() {
                text = so_far.into();
            }
            text.push_str(line["delta"].as_str().unwrap_or_default());
        }
        assert_eq!(text.len(), 1000);
        assert_eq!(heard.last().unwrap()["done"], true);
    }

    #[tokio::test]
    async fn a_chat_has_one_reply_at_a_time() {
        let all = Replies::default();
        let first = all.begin("a".into(), Some(1));
        let other = all.begin("b".into(), Some(2));
        let second = all.begin("c".into(), Some(1));
        let soon = Duration::from_millis(20);
        assert!(tokio::time::timeout(soon, first.stopped()).await.is_ok());
        assert!(tokio::time::timeout(soon, other.stopped()).await.is_err());
        assert_eq!(all.of(1).unwrap().id, "c");
        second.hear(Event::Done(true));
        assert!(all.find("c").is_some());
        all.forget(&first);
        assert!(all.of(1).is_none());
        assert_eq!(all.unfinished().len(), 1);
    }
}
