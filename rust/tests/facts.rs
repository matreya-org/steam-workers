//! «Бум Бум» целиком: подложные OpenRouter и служба поиска на 127.0.0.1 записывают всё, что к ним пришло.
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use steam_workers::chain::MEASURED_MODEL;
use steam_workers::facts::FactsError;
use steam_workers::facts::env::{Env, SearchService};
use steam_workers::facts::intake::{self, Query};
use steam_workers::facts::prompt::{Label, Why};
use steam_workers::facts::report::{self, DISCLAIMER, Fact, Report, Source};
use steam_workers::facts::run;
use steam_workers::router::{self, CallFail, Inner, RouterConfig};
use steam_workers::state::Store;

const STORED: &str = "stored-secret-token-1";
const OR_KEY: &str = "sk-or-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LINE: &str = "The tide clock rewinds itself every twelve hours and a bit.";
const CLAIM: &str = "The tide clock rewinds itself every twelve hours";

// ----- подложный OpenRouter -----

type ChatFn = Box<dyn Fn(usize, &Value) -> Response + Send + Sync>;

struct KeyBeh {
    limit: Option<f64>,
    remaining: Option<u64>,
    /// расход по номеру обращения к `/key`; последний повторяется
    usage: Vec<f64>,
}

fn capped() -> KeyBeh {
    KeyBeh { limit: Some(0.5), remaining: Some(50), usage: vec![0.0] }
}

struct Or {
    key: KeyBeh,
    key_calls: AtomicUsize,
    chats: Mutex<Vec<Value>>,
    chat: ChatFn,
}

async fn or_key(State(f): State<Arc<Or>>) -> Response {
    let n = f.key_calls.fetch_add(1, Ordering::SeqCst);
    let usage = f.key.usage[n.min(f.key.usage.len() - 1)];
    let mut data = json!({"label": "test", "limit": f.key.limit, "usage": usage});
    if let Some(left) = f.key.remaining {
        data["free_model_daily_requests"] = json!({"remaining": left});
    }
    axum::Json(json!({"data": data})).into_response()
}

async fn or_chat(State(f): State<Arc<Or>>, body: String) -> Response {
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let n = {
        let mut chats = f.chats.lock().unwrap();
        chats.push(v.clone());
        chats.len() - 1
    };
    (f.chat)(n, &v)
}

/// Ответ модели потоком: весь текст одним событием, причина остановки stop, [DONE].
fn sse(text: &str) -> Response {
    let ev1 = json!({"choices": [{"delta": {"content": text}}]});
    let ev2 = json!({"choices": [{"delta": {}, "finish_reason": "stop"}]});
    Response::builder()
        .status(200)
        .header("content-type", "text/event-stream")
        .body(Body::from(format!("data: {ev1}\n\ndata: {ev2}\n\ndata: [DONE]\n\n")))
        .unwrap()
}

fn status(code: u16, text: &str) -> Response {
    Response::builder().status(code).header("content-type", "application/json").body(Body::from(text.to_string())).unwrap()
}

fn user_of(body: &Value) -> String {
    body["messages"][1]["content"].as_str().unwrap().to_string()
}

/// Утверждение из запроса проверяющему: первый блок `claim`.
fn claim_of(body: &Value) -> String {
    let user = user_of(body);
    let (_, rest) = user.split_once(" claim\n").unwrap();
    rest.split_once("\nEND-").unwrap().0.to_string()
}

fn url_for(claim: &str) -> String {
    let slug: Vec<String> = claim.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).map(String::from).collect();
    format!("https://pages.example/{}", slug.join("-"))
}

fn agrees(body: &Value) -> Response {
    let claim = claim_of(body);
    sse(&json!({"verdict": "agrees", "url": url_for(&claim), "quote": claim}).to_string())
}

fn agree() -> ChatFn {
    Box::new(|_, body| agrees(body))
}

fn extractor_reply() -> Response {
    sse(&json!({"claims": [{"line": LINE, "claim": CLAIM}]}).to_string())
}

// ----- подложная служба поиска -----

type SearchFn = Box<dyn Fn(usize, &str) -> (u16, String) + Send + Sync>;

struct Search {
    seen: Mutex<Vec<Value>>,
    reply: SearchFn,
}

async fn search_h(State(f): State<Arc<Search>>, body: String) -> Response {
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let objective = v["params"]["arguments"]["objective"].as_str().unwrap_or_default().to_string();
    let n = {
        let mut seen = f.seen.lock().unwrap();
        seen.push(v);
        seen.len() - 1
    };
    let (code, text) = (f.reply)(n, &objective);
    status(code, &text)
}

/// Ответ Parallel через MCP: одна страница, в отрывке есть само утверждение.
fn page_reply(claim: &str) -> (u16, String) {
    let results = json!({"results": [{"url": url_for(claim), "excerpts": [format!("Field notes. {claim}, as the keepers measured twice.")]}]});
    (200, json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": results.to_string()}]}}).to_string())
}

fn pages_ok() -> SearchFn {
    Box::new(|_, claim| page_reply(claim))
}

// ----- мир теста -----

struct World {
    _tmp: tempfile::TempDir,
    env: Env,
    inner: Arc<Inner>,
    or: Arc<Or>,
    search: Arc<Search>,
    file: PathBuf,
    store: PathBuf,
}

async fn serve(app: Router) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    port
}

async fn world_with(key: KeyBeh, chat: ChatFn, reply: SearchFn, search_key: bool) -> World {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let ws = tmp.path().join("ws");
    let file = ws.join("Tide-Project").join("notes.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, format!("# Notes\n{LINE}\napi_key = \"{OR_KEY}\"\nThe end.\n")).unwrap();

    let or = Arc::new(Or { key, key_calls: AtomicUsize::new(0), chats: Mutex::new(Vec::new()), chat });
    let or_port = serve(Router::new().route("/key", get(or_key)).route("/chat/completions", post(or_chat)).with_state(or.clone())).await;
    let search = Arc::new(Search { seen: Mutex::new(Vec::new()), reply });
    let search_port = serve(Router::new().fallback(search_h).with_state(search.clone())).await;

    let store = data.join("state.json");
    let cfg = RouterConfig {
        upstream: format!("http://127.0.0.1:{or_port}"),
        key: "real-key".into(),
        token: "local-token".into(),
        store: Store::new(&store),
        ledger: data.join("ledger.jsonl"),
        chain_file: None,
        check_quota: false,
        attempts: 4,
        first_byte_timeout: Duration::from_secs(5),
        first_event_timeout: Duration::from_secs(1),
        total_budget: Duration::from_millis(2500),
    };
    let env = Env {
        data_dir: data,
        workspace: ws,
        secrets: vec![STORED.to_string()],
        search_key: search_key.then(|| (SearchService::Parallel, "test-key".to_string())),
        parallel_url: format!("http://127.0.0.1:{search_port}/mcp"),
        // Exa не нужна: со своим ключом Parallel она не трогается, без ключа поиск отказывает раньше
        exa_url: format!("http://127.0.0.1:{search_port}/exa"),
        search_pause: Duration::from_millis(5),
        spend_pause: Duration::from_millis(5),
    };
    World { _tmp: tmp, env, inner: router::engine(cfg, vec![]), or, search, file, store }
}

async fn world(chat: ChatFn) -> World {
    world_with(capped(), chat, pages_ok(), true).await
}

impl World {
    fn key_calls(&self) -> usize {
        self.or.key_calls.load(Ordering::SeqCst)
    }
    fn chats(&self) -> Vec<Value> {
        self.or.chats.lock().unwrap().clone()
    }
    fn searches(&self) -> Vec<String> {
        self.search.seen.lock().unwrap().iter().map(|v| v["params"]["arguments"]["objective"].as_str().unwrap_or_default().to_string()).collect()
    }
    /// Ни одного обращения наружу.
    fn silent(&self) {
        assert_eq!((self.key_calls(), self.chats().len(), self.searches().len()), (0, 0, 0));
    }
    fn halted(&self) -> bool {
        Store::new(&self.store).load().halt
    }
    fn consent(&self) -> String {
        intake::consent_hash(&intake::read_file(&self.env.scanner(), &self.file).unwrap(), MEASURED_MODEL)
    }
    async fn extract(&self, consent: &str) -> Result<Vec<intake::Candidate>, FactsError> {
        run::extract(&self.inner, &self.env, &self.file, consent, MEASURED_MODEL).await
    }
    /// Проверка с согласием на эти же строки; возвращает итог и всё объявленное `progress`.
    async fn check(&self, queries: &[Query]) -> (Result<Report, FactsError>, Vec<String>) {
        let said = Mutex::new(Vec::new());
        let progress = |s: &str| said.lock().unwrap().push(s.to_string());
        let consent = intake::queries_hash(queries, MEASURED_MODEL);
        let r = run::check(&self.inner, &self.env, Source::File { name: "notes.md".into() }, queries, &consent, MEASURED_MODEL, &progress).await;
        (r, said.into_inner().unwrap())
    }
}

fn q(text: &str) -> Query {
    Query { text: text.into(), line: Some(LINE.into()) }
}

fn claims3() -> Vec<Query> {
    vec![q("Copper wire conducts electricity very well"), q("Granite is an igneous rock formed from magma"), q("Penguins live mostly in the southern hemisphere")]
}

fn report_id(said: &[String]) -> String {
    said.iter().find_map(|s| s.strip_prefix("report ")).expect("объявлен отчёт").to_string()
}

// ----- тесты -----

#[tokio::test]
async fn extractor_gets_exactly_the_shown_file() {
    let w = world(Box::new(|_, _| extractor_reply())).await;
    let shown = intake::read_file(&w.env.scanner(), &w.file).unwrap();
    let got = w.extract(&w.consent()).await.unwrap();
    assert_eq!(got, vec![intake::Candidate { line: LINE.into(), claim: CLAIM.into(), checked: true, note: None }]);

    let chats = w.chats();
    assert_eq!(chats.len(), 1);
    let body = &chats[0];
    assert_eq!(body["model"], MEASURED_MODEL);
    assert_eq!(body["stream"], true);
    assert_eq!(body["max_tokens"], 16000);
    assert!(body.get("tools").is_none());
    let user = user_of(body);
    let nonce = user.strip_prefix("BEGIN-").unwrap().split(' ').next().unwrap();
    assert_eq!(user, format!("BEGIN-{nonce} notes.md\n{}\nEND-{nonce} notes.md\n", shown.text));
    assert!(!user.contains("sk-or-v1-") && user.contains("[скрыто]"), "секрет скрыт");
    let all = body.to_string();
    assert!(!all.contains(w.env.workspace.to_str().unwrap()) && !all.contains("Tide-Project"), "путь не уходит");
    assert!(w.searches().is_empty(), "выборщик не ищет");
    assert_eq!(w.key_calls(), 2, "до шага и после шага");
    assert!(!w.halted());
}

#[tokio::test]
async fn changed_after_consent_sends_nothing() {
    // файл изменили после согласия
    let w = world(Box::new(|_, _| extractor_reply())).await;
    let consent = w.consent();
    std::fs::write(&w.file, format!("# Notes\n{LINE}\nOne more line.\n")).unwrap();
    assert_eq!(w.extract(&consent).await.unwrap_err(), FactsError::ConsentChanged);
    // другая модель — тоже другое согласие
    let r = run::extract(&w.inner, &w.env, &w.file, &w.consent(), "other/model:free").await;
    assert_eq!(r.unwrap_err(), FactsError::ConsentChanged);
    w.silent();

    // строки поправили после согласия
    let shown = vec![q(CLAIM)];
    let consent = intake::queries_hash(&shown, MEASURED_MODEL);
    let edited = vec![q("The tide clock rewinds itself every six hours")];
    let r = run::check(&w.inner, &w.env, Source::Phrase, &edited, &consent, MEASURED_MODEL, &|_| {}).await;
    assert_eq!(r.unwrap_err(), FactsError::ConsentChanged);
    w.silent();
    assert!(std::fs::read_dir(report::reports_dir(&w.env)).unwrap().next().is_none(), "отчёта нет");
}

#[cfg(not(feature = "keyless-search"))]
#[tokio::test]
async fn search_off_sends_nothing() {
    let w = world_with(capped(), agree(), pages_ok(), false).await;
    let (r, said) = w.check(&[q(CLAIM)]).await;
    let err = r.unwrap_err();
    assert_eq!(err, FactsError::SearchOff(steam_workers::facts::search::NO_KEYLESS.to_string()));
    assert_eq!(err.to_string(), steam_workers::facts::search::NO_KEYLESS);
    assert!(said.is_empty());
    w.silent();
}

#[tokio::test]
async fn search_gets_exactly_checked_queries() {
    let w = world(agree()).await;
    let queries = vec![q("Copper wire conducts electricity very well"), Query { text: "Granite is an igneous rock formed from magma".into(), line: None }];
    let (r, said) = w.check(&queries).await;
    let rep = r.unwrap();
    assert_eq!(w.searches(), ["Copper wire conducts electricity very well", "Granite is an igneous rock formed from magma"]);
    for v in w.search.seen.lock().unwrap().iter() {
        let objective = v["params"]["arguments"]["objective"].clone();
        assert_eq!(v["params"]["arguments"]["search_queries"], json!([objective]));
    }
    assert_eq!(rep.facts.len(), 2);
    assert_eq!(rep.facts[0].line.as_deref(), Some(LINE));
    assert_eq!(rep.facts[1].line, None);
    assert_eq!(rep.facts[1].pages, vec![url_for("Granite is an igneous rock formed from magma")]);
    assert_eq!(rep.source, Source::File { name: "notes.md".into() });
    assert!(rep.measured);
    assert_eq!(rep.remaining_before, Some(50));
    assert_eq!(said.last().unwrap(), &format!("report {}", rep.id));
    assert_eq!(Report::load(&w.env, &rep.id).unwrap(), rep, "отчёт сохранён");
}

#[tokio::test]
async fn edited_query_with_secret_is_refused() {
    let w = world(agree()).await;
    for bad in [format!("The key {OR_KEY} works"), format!("Token {STORED} is old")] {
        let (r, _) = w.check(&[q(CLAIM), q(&bad)]).await;
        let err = r.unwrap_err();
        assert!(matches!(err, FactsError::BadQuery(_)), "{err:?}");
        assert!(!err.to_string().contains(STORED) && !err.to_string().contains("sk-or-v1-"), "{err}");
    }
    let six: Vec<Query> = (0..6).map(|i| q(&format!("Claim number {i} about tides"))).collect();
    for queries in [vec![], six, vec![q("   ")], vec![q(&"я".repeat(301))]] {
        let (r, _) = w.check(&queries).await;
        assert!(matches!(r, Err(FactsError::BadQuery(_))), "{r:?}");
    }
    // 300 знаков ровно — можно
    let (r, _) = w.check(&[q(&"я".repeat(300))]).await;
    assert!(r.is_ok());
    assert_eq!(w.searches().len(), 1, "отказанные строки не искались");
}

#[tokio::test]
async fn one_request_per_claim() {
    let w = world(agree()).await;
    let queries = claims3();
    let (r, _) = w.check(&queries).await;
    let rep = r.unwrap();
    let chats = w.chats();
    assert_eq!(chats.len(), 3);
    assert_eq!(rep.requests, 3);
    for (body, query) in chats.iter().zip(&queries) {
        let user = user_of(body);
        assert_eq!(claim_of(body), query.text);
        assert_eq!(user.matches(" claim\n").count(), 2, "один блок утверждения (BEGIN и END)");
        for other in queries.iter().filter(|o| o.text != query.text) {
            assert!(!user.contains(&other.text), "соседнее утверждение не уходит");
        }
    }
    for (fact, query) in rep.facts.iter().zip(&queries) {
        assert_eq!(fact.label, Label::Agrees { url: url_for(&query.text), quote: query.text.clone() });
    }
    assert_eq!(rep.stopped, None);
}

#[tokio::test]
async fn broken_checker_reply_is_unchecked() {
    let w = world(Box::new(|n, body| match n {
        0 => sse(&format!("Вот ответ: {}", json!({"verdict": "agrees", "url": url_for(&claim_of(body)), "quote": claim_of(body)}))),
        1 => sse(&json!({"verdict": "agrees", "url": url_for(&claim_of(body)), "quote": "words that are nowhere on that page at all"}).to_string()),
        _ => status(500, r#"{"error":{"message":"boom"}}"#),
    }))
    .await;
    let (r, _) = w.check(&claims3()).await;
    let rep = r.unwrap();
    let labels: Vec<Label> = rep.facts.iter().map(|f| f.label.clone()).collect();
    assert_eq!(labels, [Label::Unchecked(Why::CheckerFailed), Label::Unchecked(Why::NoQuote), Label::Unchecked(Why::CheckerFailed)]);
    assert_eq!(w.chats().len(), 4, "третье утверждение: две попытки");
    assert_eq!(rep.requests, 3);
    assert_eq!(rep.stopped, None, "сбой проверяющего ход не останавливает");
}

#[tokio::test]
async fn search_down_skips_model_call() {
    let w = world_with(capped(), agree(), Box::new(|n, claim| if n < 2 { (500, "down".into()) } else { page_reply(claim) }), true).await;
    let (r, _) = w.check(&[q(CLAIM), q("Copper wire conducts electricity very well")]).await;
    let rep = r.unwrap();
    assert_eq!(rep.facts[0].label, Label::Unchecked(Why::SearchUnavailable));
    assert!(rep.facts[0].pages.is_empty());
    assert_eq!(rep.facts[1].label, Label::Agrees { url: url_for("Copper wire conducts electricity very well"), quote: "Copper wire conducts electricity very well".into() });
    assert_eq!(w.searches().len(), 3, "две попытки у упавшей службы, одна у второго утверждения");
    assert_eq!(w.chats().len(), 1, "без страниц модель не зовётся");
    assert_eq!(rep.requests, 1);
}

#[tokio::test]
async fn low_quota_does_not_start() {
    let key = KeyBeh { remaining: Some(5), ..capped() };
    let w = world_with(key, agree(), pages_ok(), true).await;
    let (r, _) = w.check(&claims3()).await;
    let err = r.unwrap_err();
    assert_eq!(err, FactsError::LowQuota { need: 6, left: 5 });
    assert_eq!(err.to_string(), "Бесплатных запросов на сегодня 5, а нужно до 6");
    assert_eq!((w.chats().len(), w.searches().len()), (0, 0));

    let key = KeyBeh { remaining: Some(1), ..capped() };
    let w = world_with(key, Box::new(|_, _| extractor_reply()), pages_ok(), true).await;
    assert_eq!(w.extract(&w.consent()).await.unwrap_err(), FactsError::LowQuota { need: 2, left: 1 });
    assert_eq!(w.chats().len(), 0);

    // остаток неизвестен — не отказ, в отчёте так и записано
    let key = KeyBeh { remaining: None, ..capped() };
    let w = world_with(key, agree(), pages_ok(), true).await;
    let (r, _) = w.check(&[q(CLAIM)]).await;
    let rep = r.unwrap();
    assert_eq!(rep.remaining_before, None);
    assert!(rep.markdown().contains("остаток бесплатных запросов неизвестен"));
}

#[tokio::test]
async fn uncapped_key_does_not_start() {
    for limit in [None, Some(5.0)] {
        let w = world_with(KeyBeh { limit, ..capped() }, agree(), pages_ok(), true).await;
        let (r, _) = w.check(&[q(CLAIM)]).await;
        let err = r.unwrap_err();
        assert_eq!(err, FactsError::NoSpendCap);
        assert_eq!(err.to_string(), "У ключа нет лимита трат, проверка не запускается");
        assert_eq!(w.extract(&w.consent()).await.unwrap_err(), FactsError::NoSpendCap);
        assert_eq!((w.chats().len(), w.searches().len()), (0, 0));
    }
    // OpenRouter отвечает ошибкой
    let w = world(agree()).await;
    let down = serve(Router::new().fallback(|| async { status(503, "{}") })).await;
    let mut cfg = w.inner.cfg.clone();
    cfg.upstream = format!("http://127.0.0.1:{down}");
    let inner = router::engine(cfg, vec![]);
    let consent = intake::queries_hash(&[q(CLAIM)], MEASURED_MODEL);
    let r = run::check(&inner, &w.env, Source::Phrase, &[q(CLAIM)], &consent, MEASURED_MODEL, &|_| {}).await;
    let err = r.unwrap_err();
    assert!(matches!(err, FactsError::Network(_)), "{err:?}");
    assert!(err.to_string().starts_with("Нет связи с OpenRouter: "), "{err}");
    assert!(w.searches().is_empty());
}

#[tokio::test]
async fn halt_stops_with_partial_report() {
    // после первого ответа срабатывает предохранитель: второе и третье утверждения не проверяются и не ищутся
    let store = Arc::new(Mutex::new(PathBuf::new()));
    let s = store.clone();
    let w = world(Box::new(move |_, body| {
        Store::new(s.lock().unwrap().as_path()).update(|st| st.halt = true).unwrap();
        agrees(body)
    }))
    .await;
    *store.lock().unwrap() = w.store.clone();
    let (r, said) = w.check(&claims3()).await;
    assert_eq!(r.unwrap_err(), FactsError::Halted, "предохранитель сообщается");
    let rep = Report::load(&w.env, &report_id(&said)).unwrap();
    let why = FactsError::Halted.to_string();
    assert_eq!(rep.stopped.as_deref(), Some(why.as_str()));
    assert!(matches!(rep.facts[0].label, Label::Agrees { .. }));
    for f in &rep.facts[1..] {
        assert_eq!(f.label, Label::Unchecked(Why::NotRun(why.clone())));
    }
    assert_eq!((w.chats().len(), w.searches().len(), rep.requests), (1, 1, 1));
    assert!(rep.markdown().contains(&format!("остановлено: {why}")));

    // OpenRouter отказал ключу на втором утверждении: ход останавливается, отчёт частичный
    let w = world(Box::new(|n, body| if n == 0 { agrees(body) } else { status(401, r#"{"error":{"message":"User not found."}}"#) })).await;
    let (r, said) = w.check(&claims3()).await;
    let rep = r.unwrap();
    assert_eq!(said.last().unwrap(), &format!("report {}", rep.id));
    let why = FactsError::Call(CallFail::KeyRefused(r#"{"error":{"message":"User not found."}}"#.into())).to_string();
    assert!(why.starts_with("OpenRouter отказал: "));
    assert_eq!(rep.stopped.as_deref(), Some(why.as_str()));
    assert!(matches!(rep.facts[0].label, Label::Agrees { .. }));
    assert_eq!(rep.facts[1].label, Label::Unchecked(Why::NotRun(why.clone())));
    assert_eq!(rep.facts[1].pages.len(), 1, "второе искалось");
    assert_eq!(rep.facts[2].label, Label::Unchecked(Why::NotRun(why.clone())));
    assert!(rep.facts[2].pages.is_empty(), "третье не искалось");
    assert_eq!((w.chats().len(), w.searches().len(), rep.requests), (2, 2, 2));
}

#[tokio::test]
async fn extract_and_check_both_verify_spend() {
    let grows = || KeyBeh { usage: vec![0.0, 0.01], ..capped() };
    let w = world_with(grows(), Box::new(|_, _| extractor_reply()), pages_ok(), true).await;
    assert_eq!(w.extract(&w.consent()).await.unwrap_err(), FactsError::Halted);
    assert!(w.halted(), "рост расхода после выборщика ставит halt");
    assert_eq!(w.key_calls(), 2);

    let w = world_with(grows(), agree(), pages_ok(), true).await;
    let (r, said) = w.check(&[q(CLAIM)]).await;
    assert_eq!(r.unwrap_err(), FactsError::Halted);
    assert!(w.halted(), "рост расхода после проверки ставит halt");
    assert_eq!(w.key_calls(), 2);
    assert_eq!(said.last().unwrap(), &format!("report {}", report_id(&said)), "отчёт объявлен до проверки расхода");
    assert!(Report::load(&w.env, &report_id(&said)).is_ok());

    // после halt следующий шаг не начинается
    let (r, _) = w.check(&[q(CLAIM)]).await;
    assert_eq!(r.unwrap_err(), FactsError::Halted);
    assert_eq!(w.chats().len(), 1);
}

#[tokio::test]
async fn second_check_gets_busy() {
    let w = world(agree()).await;
    let busy = run::try_busy(&w.env).unwrap().expect("замок свободен");
    assert!(run::try_busy(&w.env).unwrap().is_none());
    let (r, _) = w.check(&[q(CLAIM)]).await;
    assert_eq!(r.unwrap_err(), FactsError::Busy);
    assert_eq!(FactsError::Busy.to_string(), "Уже идёт другая проверка, эта подождёт");
    assert_eq!(w.extract(&w.consent()).await.unwrap_err(), FactsError::Busy);
    w.silent();
    drop(busy);
    assert!(run::try_busy(&w.env).unwrap().is_some(), "замок отпущен");
    assert!(w.check(&[q(CLAIM)]).await.0.is_ok());
}

fn sample() -> Report {
    let page = |n: u32| format!("https://pages.example/{n}");
    Report {
        id: "0123456789abcdef".into(),
        created: "2026-12-05T10:00:00+00:00".into(),
        source: Source::File { name: "notes.md".into() },
        model: "other/model:free".into(),
        measured: false,
        facts: vec![
            Fact { claim: "First claim".into(), line: Some("line one\nwith break".into()), label: Label::Agrees { url: page(2), quote: "quote from page two".into() }, pages: vec![page(1), page(2)] },
            Fact { claim: "Second claim".into(), line: None, label: Label::Contradicts { url: page(3), quote: "quote from page three".into() }, pages: vec![page(2), page(3)] },
            Fact { claim: "Third claim".into(), line: None, label: Label::NotFound, pages: vec![page(1)] },
            Fact { claim: "Fourth claim".into(), line: None, label: Label::Unchecked(Why::NotRun("Лимит запросов аккаунта, попробуйте позже".into())), pages: vec![] },
        ],
        remaining_before: None,
        requests: 3,
        stopped: Some("Лимит запросов аккаунта, попробуйте позже".into()),
    }
}

#[tokio::test]
async fn report_markdown_has_quote_numbers_and_disclaimer_no_proof_word() {
    let rep = sample();
    let md = rep.markdown();
    let lines: Vec<&str> = md.lines().collect();
    let line = |prefix: &str| *lines.iter().find(|l| l.starts_with(prefix)).unwrap_or_else(|| panic!("{prefix}: {md}"));
    let first = line("1. ");
    assert!(first.contains("First claim") && first.contains("источник согласен") && first.contains("«quote from page two» [2]"), "{first}");
    assert!(first.contains("line one with break"), "строка файла в той же строке: {first}");
    let second = line("2. ");
    assert!(second.contains("источник противоречит") && second.contains("«quote from page three» [3]"), "{second}");
    assert!(line("3. ").contains("не нашлось"));
    assert!(line("4. ").contains("не проверено: Лимит запросов аккаунта, попробуйте позже"));
    for (k, n) in [(1, 1), (2, 2), (3, 3)] {
        assert!(lines.contains(&format!("[{k}] https://pages.example/{n}").as_str()), "{md}");
    }
    assert!(md.contains("модель не измерена"));
    assert!(md.contains("остаток бесплатных запросов неизвестен"));
    assert!(md.contains("остановлено: Лимит запросов аккаунта, попробуйте позже"));
    assert_eq!(*lines.last().unwrap(), DISCLAIMER);
    assert_eq!(DISCLAIMER, "Метка значит „так написано на найденной странице“, а не „это правда“; страница могла быть написана, чтобы обмануть проверку.");
    assert!(!md.to_lowercase().contains("доказ"));

    let measured = Report { model: MEASURED_MODEL.into(), measured: true, remaining_before: Some(40), stopped: None, ..sample() };
    let md = measured.markdown();
    assert!(!md.contains("модель не измерена") && !md.contains("неизвестен") && !md.contains("остановлено"));
    assert!(md.contains("40"));
    assert_eq!(*md.lines().collect::<Vec<_>>().last().unwrap(), DISCLAIMER);
}

#[tokio::test]
async fn report_id_cannot_escape_folder() {
    let w = world(agree()).await;
    run::try_busy(&w.env).unwrap();
    assert!(report::valid_id("0123456789abcdef"));
    for bad in ["", "0123456789abcde", "0123456789abcdef0", "0123456789ABCDEF", "0123456789abcdeg", "../../../etc/pas", "..\\..\\x\\abcdef", "01234567/9abcdef"] {
        assert!(!report::valid_id(bad), "{bad}");
    }
    // подложенный отчёт рядом с папкой отчётов по такому номеру не читается
    let rep = sample();
    let outside = w.env.data_dir.join("facts").join("escape.json");
    std::fs::write(&outside, serde_json::to_string(&Report { id: "../escape".into(), ..rep.clone() }).unwrap()).unwrap();
    assert!(Report::load(&w.env, "../escape").is_err());
    assert!(Report::load(&w.env, "..").is_err());
    // сохранить с неверным номером нельзя, ничего не пишется
    assert!(Report { id: "../../owned".into(), ..rep.clone() }.save(&w.env).is_err());
    assert!(!w.env.data_dir.join("owned.json").exists());
    // верный номер: запись и чтение; номер внутри файла должен совпадать с именем
    rep.save(&w.env).unwrap();
    assert_eq!(Report::load(&w.env, &rep.id).unwrap(), rep);
    let dir = report::reports_dir(&w.env);
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["0123456789abcdef.json"], "временного файла не осталось");
    std::fs::write(dir.join("fedcba9876543210.json"), serde_json::to_string(&rep).unwrap()).unwrap();
    assert!(Report::load(&w.env, "fedcba9876543210").is_err());
}
