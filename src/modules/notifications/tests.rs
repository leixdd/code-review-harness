//! The module as a whole. The channels against stand-ins on this machine;
//! what is told, when, and how often, against a real Postgres (only with
//! `REVIEWER_TEST_DATABASE_URL`, in a schema of its own, emptied first).

use super::channels::tests::env;
use super::channels::{Answer, Channel, Channels, Sending, Setup};
use super::model::{Kind, Pace};
use super::words::{self, Message};
use super::*;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::IntoResponse;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex as Held;

type Seen = Arc<Held<Vec<(Uri, HeaderMap, String)>>>;

/// A service that answers this to everything, and what it was asked.
async fn service(status: u16, headers: &'static [(&'static str, &'static str)], body: &'static str) -> (String, Seen) {
    let seen = Seen::default();
    let kept = seen.clone();
    let app = Router::new().fallback(move |uri: Uri, h: HeaderMap, b: Bytes| {
        kept.lock().unwrap().push((uri, h, String::from_utf8_lossy(&b).into_owned()));
        async move { (StatusCode::from_u16(status).unwrap(), headers.to_vec().try_into().map(|a: [(&str, &str); 1]| a).unwrap_or([("x-none", "1")]), body).into_response() }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (at, seen)
}

const SECRET: &str = "0123456789abcdef0123456789abcdef";
const GROUP: &str = "C0123456789abcdef0123456789abcdef";

fn all(at: &str) -> Channels {
    let slack = format!("{at}/services/SLACKSECRET");
    env(&[("REVIEWER_NOTIFY_SLACK_URL", &slack), ("REVIEWER_NOTIFY_LINE_TOKEN", "LINETOKEN"), ("REVIEWER_NOTIFY_LINE_TO", GROUP), ("REVIEWER_NOTIFY_LINE_API_URL", at), ("REVIEWER_NOTIFY_WEBHOOK_URL", &slack), ("REVIEWER_NOTIFY_WEBHOOK_SECRET", SECRET)])
}

async fn one(channels: &Channels, name: &str) -> Answer {
    channels.get(name).unwrap().send(Uuid::from_u128(9), &words::tests::hostile()).await
}

#[tokio::test]
async fn each_service_gets_its_own_form_with_nothing_that_works() {
    let (at, seen) = service(200, &[], "ok").await;
    let channels = all(&at);
    for c in ["slack", "line", "webhook"] {
        assert_eq!(one(&channels, c).await, Answer::Taken, "{c}");
    }
    let seen = seen.lock().unwrap();
    let body = |i: usize| serde_json::from_str::<Value>(&seen[i].2).unwrap();
    let slack = body(0);
    assert_eq!((seen[0].0.path(), slack["mrkdwn"].clone()), ("/services/SLACKSECRET", json!(false)));
    let text = slack["text"].as_str().unwrap();
    assert!(!text.contains(['<', '>', '@']) && text.contains("1 critical, 2 major findings"), "{text}");
    assert_eq!((seen[1].0.path(), seen[1].1["authorization"].to_str().unwrap(), seen[1].1["x-line-retry-key"].to_str().unwrap()), ("/v2/bot/message/push", "Bearer LINETOKEN", "00000000-0000-0000-0000-000000000009"));
    assert_eq!((body(1)["to"].as_str(), body(1)["messages"][0]["type"].as_str(), body(1)["messages"].as_array().map(Vec::len)), (Some(GROUP), Some("text"), Some(1)));
    // As a receiver checks it.
    use hmac::{Hmac, KeyInit, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{}.{}", seen[2].1["x-reviewer-timestamp"].to_str().unwrap(), seen[2].2).as_bytes());
    let hex: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(seen[2].1["x-reviewer-signature"].to_str().unwrap(), format!("sha256={hex}"));
    assert_eq!((body(2)["id"].as_str(), seen[2].1["x-reviewer-delivery"].to_str().ok()), (Some("00000000-0000-0000-0000-000000000009"), Some("00000000-0000-0000-0000-000000000009")));
}

#[tokio::test]
async fn each_answer_is_read_for_what_it_means_and_none_is_repeated() {
    let is = |a: &Answer| match a {
        Answer::Taken => "taken".to_string(),
        Answer::Refused(c, _) => format!("refused {}", c.unwrap_or(0)),
        Answer::Later(c, after, _) => format!("later {} {}", c.unwrap_or(0), after.unwrap_or(0)),
        Answer::Unknown(_) => "unknown".into(),
    };
    for (status, headers, body, slack, line) in [
        (429, &[("retry-after", "7")][..], "", "later 429 7", "later 429 7"),
        (429, &[][..], r#"{"message":"You have reached your monthly limit."}"#, "later 429 0", "refused 429"),
        (500, &[][..], "LINETOKEN", "later 500 0", "later 500 0"),
        (404, &[][..], "no_service LINETOKEN", "refused 404", "refused 404"),
        (409, &[][..], "", "refused 409", "taken"),
        // Not followed: nothing asks for the second address.
        (302, &[("location", "/elsewhere")][..], "", "refused 302", "refused 302"),
    ] {
        let (at, seen) = service(status, headers, body).await;
        let channels = all(&at);
        let (s, l) = (one(&channels, "slack").await, one(&channels, "line").await);
        assert_eq!((is(&s).as_str(), is(&l).as_str()), (slack, line), "{status}");
        assert!(!format!("{s:?}{l:?}").contains("TOKEN"));
        assert!(seen.lock().unwrap().iter().all(|(uri, ..)| uri.path() != "/elsewhere"));
    }
    let channels = all("http://127.0.0.1:1");
    assert!(matches!(one(&channels, "slack").await, Answer::Later(None, None, _)));
    assert!(!format!("{channels:?}").contains("SECRET"));
}

/// A mail server with no TLS, for this machine: what it got.
async fn mail_server(refuse: &'static str) -> (u16, Arc<Held<String>>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Arc::new(Held::new(String::new()));
    let kept = got.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (read, mut write) = socket.into_split();
            let mut lines = BufReader::new(read).lines();
            let _ = write.write_all(b"220 here\r\n").await;
            let mut data = false;
            while let Ok(Some(line)) = lines.next_line().await {
                kept.lock().unwrap().push_str(&format!("{line}\n"));
                let answer = match line.as_str() {
                    "." if data => {
                        data = false;
                        "250 ok\r\n"
                    }
                    _ if data => continue,
                    l if !refuse.is_empty() && l.starts_with("RCPT") => refuse,
                    "DATA" => {
                        data = true;
                        "354 go\r\n"
                    }
                    _ => "250 ok\r\n",
                };
                let _ = write.write_all(answer.as_bytes()).await;
            }
        }
    });
    (port, got)
}

#[tokio::test]
async fn a_mail_goes_to_each_receiver_and_a_refusal_is_told_from_a_wait() {
    let send = |port: u16| async move {
        let port = port.to_string();
        let c = env(&[("REVIEWER_NOTIFY_SMTP_HOST", "127.0.0.1"), ("REVIEWER_NOTIFY_SMTP_PORT", &port), ("REVIEWER_NOTIFY_SMTP_TLS", "off"), ("REVIEWER_NOTIFY_EMAIL_FROM", "r@example.com"), ("REVIEWER_NOTIFY_EMAIL_TO", "a@example.com, b@example.com")]);
        one(&c, "email").await
    };
    let (port, got) = mail_server("").await;
    assert_eq!(send(port).await, Answer::Taken);
    let text = got.lock().unwrap().clone();
    assert!(text.contains("RCPT TO:<a@example.com>") && text.contains("RCPT TO:<b@example.com>") && !text.contains("evil@") && text.contains("Subject: Reviewer: Ann/Shop #12: 1 critical, 2 major findings"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("Bcc:") || l.starts_with("X-Evil:")), "{text}");
    assert!(matches!(send(mail_server("550 no such user\r\n").await.0).await, Answer::Refused(Some(550), _)));
    assert!(matches!(send(mail_server("451 later\r\n").await.0).await, Answer::Later(Some(451), None, _)));
    assert!(matches!(send(1).await, Answer::Later(None, None, _)));
}

/// A channel that answers as told, and keeps what it was sent.
struct Fake {
    name: &'static str,
    repeats: bool,
    answers: Held<Vec<Answer>>,
    sent: Held<Vec<(Uuid, Message)>>,
}

impl Channel for Fake {
    fn name(&self) -> &'static str {
        self.name
    }
    fn label(&self) -> &'static str {
        "Fake"
    }
    fn setup(&self) -> Setup {
        Setup::Ready
    }
    fn knows_repeats(&self) -> bool {
        self.repeats
    }
    fn send<'a>(&'a self, id: Uuid, message: &'a Message) -> Sending<'a> {
        self.sent.lock().unwrap().push((id, message.clone()));
        let mut answers = self.answers.lock().unwrap();
        let answer = if answers.is_empty() { Answer::Taken } else { answers.remove(0) };
        Box::pin(async move { answer })
    }
}

fn fake(name: &'static str, repeats: bool, answers: Vec<Answer>) -> Arc<Fake> {
    Arc::new(Fake { name, repeats, answers: Held::new(answers), sent: Held::default() })
}

struct Stage {
    pool: PgPool,
    ended: Arc<Held<Vec<Ended>>>,
    held: Arc<Held<Option<DateTime<Utc>>>>,
    budget: Arc<Held<Option<BudgetNow>>>,
    waiting: Arc<Held<Vec<Waiting>>>,
    /// The sources that cannot be read now.
    broken: Arc<Held<Vec<&'static str>>>,
    n: AtomicU32,
}

impl Stage {
    /// `None`: no database to test on.
    async fn new(schema: &str) -> Option<Stage> {
        let url = std::env::var("REVIEWER_TEST_DATABASE_URL").ok()?;
        let one = PgPool::connect(&url).await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}"))).execute(&one).await.unwrap();
        let options = url.parse::<sqlx::postgres::PgConnectOptions>().unwrap().options([("search_path", schema)]);
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(8).connect_with(options).await.unwrap();
        MIGRATIONS.run(&pool).await.unwrap();
        Some(Stage { pool, ended: Arc::default(), held: Arc::default(), budget: Arc::default(), waiting: Arc::default(), broken: Arc::default(), n: AtomicU32::new(1) })
    }

    /// The module as after a start, with no task of its own running.
    async fn state(&self, channel: &Arc<Fake>, pace: Pace) -> Arc<NotificationsState> {
        let (ended, held, budget, waiting) = (self.ended.clone(), self.held.clone(), self.budget.clone(), self.waiting.clone());
        let up = |name: &'static str| {
            let broken = self.broken.clone();
            move || if broken.lock().unwrap().contains(&name) { Err(anyhow::anyhow!("away")) } else { Ok(()) }
        };
        let (a, b, c, d) = (up("ended"), up("waiting"), up("held"), up("budget"));
        let sources = Sources {
            ended: Some(Arc::new(move |since| {
                let list = a().map(|()| ended.lock().unwrap().iter().filter(|e| e.finished_at >= since).cloned().collect());
                Box::pin(async move { list })
            })),
            waiting: Some(Arc::new(move |since| {
                let list = b().map(|()| waiting.lock().unwrap().iter().filter(|w| w.at >= since).cloned().collect());
                Box::pin(async move { list })
            })),
            held: Some(Arc::new(move || {
                let now = c().map(|()| *held.lock().unwrap());
                Box::pin(async move { now })
            })),
            budget: Some(Arc::new(move || {
                let now = d().map(|()| budget.lock().unwrap().clone());
                Box::pin(async move { now })
            })),
            connected: Some(Arc::new(|| Box::pin(async { Ok(vec!["Ann/Shop".into()]) }))),
        };
        db::set_up(&self.pool, channel.name, true).await.unwrap();
        let channels = Channels(vec![channel.clone()]);
        state(self.pool.clone(), Events::new(), Given { channels, pace, sources, origin: Some("https://r.example".into()), counters: Counters::default(), redact: |_| 0 })
    }

    /// A review that ends now, of another commit each time.
    fn end(&self, change: impl FnOnce(&mut Ended)) {
        let n = self.n.fetch_add(1, Ordering::SeqCst);
        let mut e = Ended { id: Uuid::from_u128(n.into()), head: Some(format!("c{n}")), number: n as i32, ..model::tests::ended() };
        change(&mut e);
        self.ended.lock().unwrap().push(e);
    }

    async fn on(&self, kinds: &[Kind], channel: &str) {
        db::change(&self.pool, &db::Change { switches: kinds.iter().map(|k| (*k, channel.to_string(), true)).collect(), ..Default::default() }).await.unwrap();
    }

    async fn deliveries(&self) -> Vec<(String, i32, Option<String>)> {
        sqlx::query_as("SELECT status, tries, why FROM notify_deliveries ORDER BY created_at").fetch_all(&self.pool).await.unwrap()
    }

    /// The channel's steps until it has to wait.
    async fn run(&self, state: &NotificationsState, c: &Arc<Fake>) {
        while sender::step(state, c.as_ref()).await.unwrap().is_none() {}
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.pool).await.unwrap();
    }
}

const FAST: Pace = Pace { gather_secs: 0, hourly: 100, retry_secs: 1 };

async fn seen(state: &NotificationsState) {
    let read = look::look(state, chrono::Duration::hours(24)).await;
    assert_eq!(read, look::Read { reviews: true, waiting: true, held: true, budget: true });
}

#[tokio::test]
async fn it_tells_once_from_now_on_and_what_is_ticked() {
    let Some(s) = Stage::new("notify_once").await else { return };
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    // Nothing is on.
    s.end(|_| {});
    seen(&state).await;
    s.on(&[Kind::Findings, Kind::Failed], "slack").await;
    // From before the switch.
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(c.sent.lock().unwrap().len(), 0);
    s.end(|_| {});
    s.end(|e| e.incomplete = true); // its findings, not the kind that is off
    s.end(|e| e.counts = [0, 9, 0, 0, 0]);
    seen(&state).await;
    seen(&state).await;
    s.run(&state, &c).await;
    let text = {
        let sent = c.sent.lock().unwrap();
        assert_eq!((sent.len(), sent[0].1.items.len()), (1, 2));
        words::text(&sent[0].1, 4000, str::len)
    };
    assert!(text.contains("Ann/Shop #2: 1 critical, 2 major findings.\nhttps://r.example/reviews/") && !text.contains("Not all"), "{text}");
    // Run again for the same commit, by a new process.
    let again = s.state(&c, FAST).await;
    s.end(|e| e.head = Some("c2".into()));
    s.ended.lock().unwrap().last_mut().unwrap().number = 2;
    seen(&again).await;
    s.run(&again, &c).await;
    assert_eq!(c.sent.lock().unwrap().len(), 1);
    // Silenced, then followed again: what happened between is not told.
    db::silence(&s.pool, "ann/SHOP", true).await.unwrap();
    s.end(|_| {});
    seen(&state).await;
    db::silence(&s.pool, "Ann/Shop", false).await.unwrap();
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(c.sent.lock().unwrap().len(), 1);
    s.end(|e| e.failed = true);
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(c.sent.lock().unwrap().len(), 2);
    // A channel that was away tells nothing of that time.
    db::set_up(&s.pool, "slack", false).await.unwrap();
    s.end(|_| {});
    seen(&state).await;
    db::set_up(&s.pool, "slack", true).await.unwrap();
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(c.sent.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_hold_and_the_budget_are_told_when_they_turn() {
    let Some(s) = Stage::new("notify_turns").await else { return };
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    s.on(&[Kind::Held, Kind::Budget], "slack").await;
    let level = |level| Some(BudgetNow { month: "2026-12".into(), level, warn_at_percent: 80, pauses: true });
    *s.held.lock().unwrap() = Some(Utc::now());
    *s.budget.lock().unwrap() = level("warning");
    // As it was when first looked at: no news.
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(c.sent.lock().unwrap().len(), 0);
    *s.held.lock().unwrap() = None;
    *s.budget.lock().unwrap() = level("over");
    seen(&state).await;
    seen(&*s.state(&c, FAST).await).await;
    s.run(&state, &c).await;
    *s.held.lock().unwrap() = Some(Utc::now());
    seen(&state).await;
    s.run(&state, &c).await;
    let sent: Vec<String> = c.sent.lock().unwrap().iter().flat_map(|(_, m)| m.items.iter().map(words::Item::sentence)).collect();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[0].starts_with("Automatic reviews go on again") && sent[1].contains("used up. Automatic reviews are paused") && sent[2].contains("until 2"), "{sent:?}");
}

#[tokio::test]
async fn a_burst_is_one_message_an_hour_has_so_many_and_old_ones_expire() {
    let Some(s) = Stage::new("notify_burst").await else { return };
    let c = fake("slack", false, vec![]);
    let pace = Pace { gather_secs: 300, hourly: 2, retry_secs: 1 };
    let state = s.state(&c, pace).await;
    s.on(&[Kind::Findings], "slack").await;
    let count = || c.sent.lock().unwrap().len();
    s.end(|_| {});
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(count(), 1);
    (0..30).for_each(|_| s.end(|_| {}));
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(count(), 1);
    s.sql("UPDATE notify_deliveries SET created_at = created_at - interval '6 minutes', ended_at = ended_at - interval '6 minutes'").await;
    s.run(&state, &c).await;
    assert_eq!((count(), c.sent.lock().unwrap()[1].1.more), (2, 10));
    s.end(|_| {});
    seen(&state).await;
    s.sql("UPDATE notify_deliveries SET created_at = created_at - interval '6 minutes', ended_at = ended_at - interval '6 minutes'").await;
    // Two in this hour: the third waits, and is dropped after a day.
    s.run(&state, &c).await;
    assert_eq!(count(), 2);
    s.sql("UPDATE notify_notices SET created_at = created_at - interval '25 hours'").await;
    s.run(&state, &c).await;
    assert_eq!((count(), s.deliveries().await.last().unwrap().0.clone()), (2, "expired".into()));
    assert_eq!(state.given.counters.snapshot().notifications[&("slack", "expired")], 1);
}

#[tokio::test]
async fn tries_end_as_they_should_and_a_stop_while_sending_is_known() {
    let Some(s) = Stage::new("notify_tries").await else { return };
    let later = || Answer::Later(Some(500), None, "trouble");
    let unknown = || Answer::Unknown("no answer");
    let run = |c: Arc<Fake>| {
        let s = &s;
        async move {
            let state = s.state(&c, FAST).await;
            s.on(&[Kind::Findings], c.name).await;
            s.end(|_| {});
            seen(&state).await;
            for _ in 0..12 {
                s.run(&state, &c).await;
                s.sql("UPDATE notify_deliveries SET next_try_at = now()").await;
            }
            let last = s.deliveries().await.pop().unwrap();
            s.sql("DELETE FROM notify_deliveries").await;
            s.sql("DELETE FROM notify_routes").await;
            let sent = c.sent.lock().unwrap();
            assert!(sent.iter().all(|(id, m)| *id == sent[0].0 && *m == sent[0].1), "each try is the same");
            (last.0, last.1)
        }
    };
    let is = |status: &str, tries| (status.to_string(), tries);
    assert_eq!(run(fake("slack", false, vec![later(), later()])).await, is("sent", 3));
    assert_eq!(run(fake("slack", false, vec![later(); 9])).await, is("gave_up", 5));
    assert_eq!(run(fake("slack", false, vec![Answer::Refused(Some(404), "gone")])).await, is("refused", 1));
    // Not told from its repeat: once more only.
    assert_eq!(run(fake("slack", false, vec![unknown(); 9])).await, is("unsure", 2));
    assert_eq!(run(fake("line", true, vec![unknown(); 3])).await, is("sent", 4));
    assert_eq!(run(fake("line", true, vec![unknown(); 9])).await, is("unsure", 5));

    // Stopped between the send and writing it down: the next start sends it
    // once more, with the same id.
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    s.on(&[Kind::Findings], "slack").await;
    s.end(|_| {});
    seen(&state).await;
    s.run(&state, &c).await;
    s.sql("UPDATE notify_deliveries SET status = 'sending', ended_at = NULL, message = '{\"at\": \"2026-12-23T10:00:00Z\", \"test\": false, \"items\": [], \"more\": 1, \"all\": null}'").await;
    let task = tokio::spawn(sender::run(s.state(&c, FAST).await, c.clone()));
    for _ in 0..80 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if s.deliveries().await[0].0 == "sent" {
            break;
        }
    }
    task.abort();
    assert_eq!((s.deliveries().await[0].0.clone(), s.deliveries().await[0].1), is("sent", 2));
    let sent = c.sent.lock().unwrap();
    assert_eq!((sent.len(), sent[0].0), (2, sent[1].0));
}

#[tokio::test]
async fn switching_titles_or_a_kind_off_takes_them_from_what_waits() {
    let Some(s) = Stage::new("notify_change").await else { return };
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    s.on(&[Kind::Findings, Kind::Failed], "slack").await;
    let change = |c: db::Change| {
        let pool = s.pool.clone();
        async move { db::change(&pool, &c).await.unwrap() }
    };
    change(db::Change { include_titles: Some(true), ..Default::default() }).await;
    s.end(|_| {});
    s.end(|e| e.failed = true);
    seen(&state).await;
    let titles = || async { sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notify_notices WHERE facts ? 'titles'").fetch_one(&s.pool).await.unwrap() };
    assert_eq!(titles().await, 1);
    change(db::Change { include_titles: Some(false), switches: vec![(Kind::Failed, "slack".into(), false)], ..Default::default() }).await;
    assert_eq!((titles().await, db::waiting(&s.pool).await.unwrap()["slack"]), (0, 1));
    // A lower line tells from now on, not what it would have told before.
    s.end(|e| e.counts = [0, 1, 0, 0, 0]);
    change(db::Change { findings_at: Some(Severity::Major), ..Default::default() }).await;
    seen(&state).await;
    assert_eq!(db::waiting(&s.pool).await.unwrap()["slack"], 1);
}

/// A request as the page or a script makes it.
async fn call(state: &Arc<NotificationsState>, method: &str, path: &str, body: Value) -> (u16, Value) {
    use tower::ServiceExt;
    let body = if body.is_null() { String::new() } else { body.to_string() };
    let request = axum::http::Request::builder().method(method).uri(path).header("content-type", "application/json").body(axum::body::Body::from(body)).unwrap();
    let res = router(state.clone()).oneshot(request).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_repository_is_silenced_whatever_the_case_of_its_name() {
    let Some(s) = Stage::new("notify_case").await else { return };
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    s.on(&[Kind::Findings], "slack").await;
    for (asked, of_review) in [("Ann/Shop", "ann/shop"), ("ann/shop", "ANN/Shop"), ("ANN/SHOP", "Ann/Shop")] {
        let silent = |v: &Value| (v["repositories"][0]["repository"].as_str().unwrap().to_string(), v["repositories"][0]["silent"].as_bool().unwrap());
        // One that waits already goes too.
        s.end(|e| e.repository = of_review.into());
        seen(&state).await;
        assert!(db::any_waiting(&s.pool, "slack").await.unwrap());
        let path = format!("/notifications/repositories/{asked}");
        assert_eq!(call(&state, "PUT", &path, json!({ "silent": true })).await, (200, json!({ "repository": "Ann/Shop", "silent": true })));
        assert_eq!(silent(&call(&state, "GET", "/notifications/repositories", Value::Null).await.1), ("Ann/Shop".into(), true), "{asked}");
        s.end(|e| e.repository = of_review.into());
        seen(&state).await;
        assert!(!db::any_waiting(&s.pool, "slack").await.unwrap(), "{asked}, {of_review}");
        assert_eq!(call(&state, "PUT", &path, json!({ "silent": false })).await.0, 200);
        assert!(!silent(&call(&state, "GET", "/notifications/repositories", Value::Null).await.1).1);
    }
}

#[tokio::test]
async fn a_change_is_refused_when_what_came_before_it_could_be_told_wrongly() {
    let Some(s) = Stage::new("notify_unread").await else { return };
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    s.on(&[Kind::Findings], "slack").await;
    let put = |body: Value| {
        let state = state.clone();
        async move { call(&state, "PUT", "/notifications", body).await }
    };
    let kept = || async { (db::telling(&s.pool).await.unwrap(), db::switches(&s.pool).await.unwrap()) };
    let on = |kind: &str, is: bool| json!({ "switches": { kind: { "slack": is } } });
    let was = kept().await;
    // A critical finding nobody has seen yet, and the reviews cannot be read:
    // under another line, or with titles, it would be lost or told otherwise.
    s.end(|_| {});
    *s.broken.lock().unwrap() = vec!["ended"];
    for body in [json!({ "findings_at": "major" }), json!({ "include_titles": true }), json!({ "include_titles": true, "switches": { "failed": { "slack": true } } })] {
        let (status, answer) = put(body).await;
        assert!(status == 503 && answer["error"].as_str().unwrap().contains("nothing was changed"), "{answer}");
        assert_eq!(kept().await, was);
    }
    // What tells less always goes, and a switch tells only what comes.
    assert_eq!((put(json!({ "include_titles": false })).await.0, put(on("failed", true)).await.0, put(on("failed", false)).await.0), (200, 200, 200));
    // Read again: the change goes, and the finding is told as it was meant.
    s.broken.lock().unwrap().clear();
    assert_eq!(put(json!({ "findings_at": "major", "include_titles": true })).await.0, 200);
    s.run(&state, &c).await;
    {
        let sent = c.sent.lock().unwrap();
        assert_eq!((sent.len(), sent[0].1.items.len(), sent[0].1.items[0].facts.titles.len()), (1, 1, 0));
    }
    // A hold that began before its switch is no news, so it must be known.
    *s.held.lock().unwrap() = Some(Utc::now());
    *s.broken.lock().unwrap() = vec!["held", "budget"];
    for kind in ["held", "budget"] {
        assert_eq!(put(on(kind, true)).await.0, 503, "{kind}");
        assert_eq!(put(on(kind, false)).await.0, 200, "{kind}");
    }
    assert_eq!(put(json!({ "findings_at": "critical" })).await.0, 200);
    s.broken.lock().unwrap().clear();
    assert_eq!(put(on("held", true)).await.0, 200);
    seen(&state).await;
    assert!(!db::any_waiting(&s.pool, "slack").await.unwrap());
}

#[tokio::test]
async fn titles_switched_off_leave_a_message_that_is_tried_again() {
    let Some(s) = Stage::new("notify_titles").await else { return };
    let c = fake("slack", false, vec![Answer::Later(Some(500), None, "trouble"), Answer::Unknown("no answer")]);
    let state = s.state(&c, FAST).await;
    s.on(&[Kind::Findings], "slack").await;
    let titles = |on| db::Change { include_titles: Some(on), ..Default::default() };
    db::change(&s.pool, &titles(true)).await.unwrap();
    s.end(|_| {});
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(c.sent.lock().unwrap()[0].1.items[0].facts.titles, ["critical: SQL"]);
    db::change(&s.pool, &titles(false)).await.unwrap();
    s.sql("UPDATE notify_deliveries SET next_try_at = now()").await;
    s.run(&state, &c).await;
    // Also of one the server stopped while sending.
    s.sql("UPDATE notify_deliveries SET status = 'sending', next_try_at = now()").await;
    db::change(&s.pool, &titles(true)).await.unwrap();
    db::change(&s.pool, &titles(false)).await.unwrap();
    s.sql("UPDATE notify_deliveries SET status = 'waiting'").await;
    s.run(&state, &c).await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM notify_notices WHERE facts ? 'titles'").fetch_one(&s.pool).await.unwrap();
    assert_eq!(left, 0);
    let sent = c.sent.lock().unwrap();
    assert_eq!(sent.len(), 3);
    assert!(sent[1..].iter().all(|(id, m)| *id == sent[0].0 && m.items[0].facts.titles.is_empty() && m.items[0].facts.counts == sent[0].1.items[0].facts.counts));
}

#[tokio::test]
async fn one_source_or_one_row_that_cannot_be_read_stops_nothing_else() {
    let Some(s) = Stage::new("notify_odd").await else { return };
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    s.on(&Kind::ALL, "slack").await;
    seen(&state).await;
    let day = chrono::Duration::hours(24);
    let texts = || c.sent.lock().unwrap().iter().flat_map(|(_, m)| m.items.iter().map(words::Item::sentence)).collect::<Vec<_>>();
    // Each source away in turn: the other three are told.
    for (n, away) in ["ended", "waiting", "held", "budget"].into_iter().enumerate() {
        c.sent.lock().unwrap().clear();
        *s.broken.lock().unwrap() = vec![away];
        s.end(|_| {});
        s.waiting.lock().unwrap().push(Waiting { reply: Uuid::new_v4(), withdrawal: false, review: Uuid::new_v4(), repository: "Ann/Shop".into(), number: 1, at: Utc::now() });
        *s.held.lock().unwrap() = (n % 2 == 0).then(Utc::now);
        *s.budget.lock().unwrap() = Some(BudgetNow { month: format!("2026-0{}", n + 1), level: "over", warn_at_percent: 80, pauses: false });
        let read = look::look(&state, day).await;
        assert_eq!((read.reviews, read.waiting, read.held, read.budget), (away != "ended", away != "waiting", away != "held", away != "budget"));
        s.run(&state, &c).await;
        assert_eq!(texts().len(), 3, "{away}: {:?}", texts());
        s.broken.lock().unwrap().clear();
        look::look(&state, day).await;
        s.run(&state, &c).await;
        assert_eq!(texts().len(), 4, "{away}: {:?}", texts());
    }
    // Old rows go although a source stays away.
    s.sql("UPDATE notify_deliveries SET created_at = now() - interval '40 days'").await;
    *s.broken.lock().unwrap() = vec!["ended", "held"];
    let task = tokio::spawn(look::run(state.clone()));
    for _ in 0..80 {
        if s.deliveries().await.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    task.abort();
    assert_eq!(s.deliveries().await.len(), 0);
    s.broken.lock().unwrap().clear();
    s.sql("DELETE FROM notify_notices").await;
    s.ended.lock().unwrap().clear();
    s.waiting.lock().unwrap().clear();
    c.sent.lock().unwrap().clear();
    // A message that cannot be read, or is not there, ends at once and is
    // listed; so does a notice; the good ones are sent.
    s.sql("INSERT INTO notify_deliveries (id, channel, message, expires_at, created_at) VALUES (gen_random_uuid(), 'slack', '{\"odd\": 1}', now() + interval '1 day', now() - interval '3 minutes'), (gen_random_uuid(), 'slack', NULL, now() + interval '1 day', now() - interval '2 minutes')").await;
    s.sql("INSERT INTO notify_notices (id, channel, kind, subject, happened_at, facts) VALUES (gen_random_uuid(), 'slack', 'gone', 'x', now(), '{}'), (gen_random_uuid(), 'slack', 'findings', 'y', now(), '{\"number\": \"twelve\"}'), (gen_random_uuid(), 'slack', 'findings', 'z', now(), '[1]')").await;
    s.end(|_| {});
    seen(&state).await;
    s.run(&state, &c).await;
    assert_eq!(c.sent.lock().unwrap().len(), 1);
    assert_eq!(texts().len(), 1);
    let mut ends: Vec<_> = s.deliveries().await.into_iter().map(|(status, _, why)| (status, why.is_some_and(|w| w == db::UNREADABLE))).collect();
    ends.sort();
    assert_eq!(ends, [("gave_up".to_string(), true), ("gave_up".to_string(), true), ("gave_up".to_string(), true), ("sent".to_string(), false)]);
    assert_eq!(call(&state, "GET", "/notifications", Value::Null).await.0, 200);
    // Titles can still be switched off beside an odd message.
    s.sql("INSERT INTO notify_deliveries (id, channel, message, expires_at) VALUES (gen_random_uuid(), 'slack', '[\"odd\"]', now() + interval '1 day')").await;
    db::change(&s.pool, &db::Change { include_titles: Some(false), ..Default::default() }).await.unwrap();
}

#[tokio::test]
async fn a_review_the_limit_stopped_is_told_as_incomplete_and_one_that_waits_only_as_held() {
    let Some(s) = Stage::new("notify_limit").await else { return };
    let c = fake("slack", false, vec![]);
    let state = s.state(&c, FAST).await;
    s.on(&Kind::ALL, "slack").await;
    seen(&state).await;
    let reset = DateTime::from_timestamp(1_797_931_800, 0);
    // By hand: it ended with what it found, and its merge check is an error.
    s.end(|e| {
        (e.incomplete, e.limited, e.limit_until) = (true, true, reset);
        e.check = Some("error".into());
    });
    seen(&state).await;
    seen(&state).await;
    s.run(&state, &c).await;
    // Automatic: it is in the queue again, so no review ended; the hold is
    // seen by each look, and told once.
    *s.held.lock().unwrap() = reset;
    seen(&state).await;
    seen(&*s.state(&c, FAST).await).await;
    s.run(&state, &c).await;
    let said: Vec<String> = c.sent.lock().unwrap().iter().flat_map(|(_, m)| m.items.iter().map(words::Item::sentence)).collect();
    assert_eq!(said, ["Ann/Shop #1: 1 critical, 2 major findings. Not all of it was reviewed: the Claude subscription's limit was reached. It resets at 2026-12-22 09:30 UTC. The merge check does not pass: the review is not whole.", "Automatic reviews wait for the Claude subscription's limit, until 2026-12-22 09:30 UTC."]);
    assert!(!said.iter().any(|t| t.contains("failed")));
}

/// Nothing is waited for longer than a try may take, whatever the service does.
#[tokio::test]
async fn a_service_that_never_answers_is_left_after_a_while() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            open.push(socket);
        }
    });
    let started = std::time::Instant::now();
    let channels = all(&at);
    let (s, l, w) = tokio::join!(one(&channels, "slack"), one(&channels, "line"), one(&channels, "webhook"));
    assert!([s, l, w].iter().all(|a| matches!(a, Answer::Unknown(_))));
    let took = started.elapsed();
    assert!(took >= channels::SEND_WITHIN && took < channels::SEND_WITHIN + std::time::Duration::from_secs(3), "{took:?}");
}
