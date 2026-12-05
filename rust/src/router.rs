//! Локальный роутер «free-auto»: принимает запросы OpenCode (chat/completions) и Claude Code (messages) на 127.0.0.1,
//! сам выбирает бесплатную модель и переключается на следующую при отказе до первого байта ответа.
//! Реальный ключ остаётся в этом процессе; клиент получает только локальный токен.
use crate::chain;
use crate::openrouter;
use crate::ratelimit::{self, Limit429};
use crate::state::{iso_utc, now_secs, Store};
use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, HeaderValue},
    response::Response,
    routing::{get, post},
    Router,
};
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::RwLock;

pub const VIRTUAL_MODEL: &str = "free-auto";
const OPENAI_ALLOW: &[&str] = &[
    "messages", "tools", "tool_choice", "stream", "stream_options", "temperature", "top_p", "max_tokens", "max_completion_tokens", "stop",
    "response_format", "reasoning_effort", "parallel_tool_calls",
];
const ANTHROPIC_ALLOW: &[&str] = &["messages", "system", "tools", "tool_choice", "stream", "max_tokens", "temperature", "top_p", "stop_sequences", "thinking", "metadata"];

#[derive(Clone)]
pub struct RouterConfig {
    pub upstream: String,
    pub key: String,
    pub token: String,
    pub store: Store,
    pub ledger: PathBuf,
    pub chain_file: Option<PathBuf>,
    pub check_quota: bool,
    pub attempts: usize,
    /// Сколько ждать заголовки ответа от модели.
    pub first_byte_timeout: Duration,
    /// Сколько всего ждать первое настоящее событие потока от одной модели (считается с начала попытки: пинги-комментарии срок не продлевают).
    pub first_event_timeout: Duration,
    /// Общий срок на весь запрос: после него новые модели не пробуем, клиент получает ошибку и повторяет сам.
    pub total_budget: Duration,
}

pub struct Inner {
    pub cfg: RouterConfig,
    pub client: reqwest::Client,
    pub chain: RwLock<Vec<String>>,
    pub port: AtomicU16,
    quota: Mutex<(Option<Instant>, Option<u64>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    OpenAi,
    Anthropic,
}

/// Движок роутера без порта: им пользуются и локальный порт, и «Бум Бум».
pub fn engine(cfg: RouterConfig, chain: Vec<String>) -> Arc<Inner> {
    Arc::new(Inner { cfg, client: openrouter::client(), chain: RwLock::new(chain), port: AtomicU16::new(0), quota: Mutex::new((None, None)) })
}

pub async fn bind(cfg: RouterConfig, chain: Vec<String>) -> anyhow::Result<(Arc<Inner>, TcpListener)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let inner = engine(cfg, chain);
    inner.port.store(port, Ordering::Relaxed);
    Ok((inner, listener))
}

pub fn app(inner: Arc<Inner>) -> Router {
    Router::new()
        .route("/v1/models", get(models_h))
        .route("/v1/chat/completions", post(chat_h))
        .route("/v1/messages", post(messages_h))
        .fallback(not_found)
        .with_state(inner)
}

pub async fn run(inner: Arc<Inner>, listener: TcpListener) -> anyhow::Result<()> {
    axum::serve(listener, app(inner)).await?;
    Ok(())
}

/// Обновляет цепочку из списка моделей OpenRouter; при сбое оставляет прежнюю (и кеш в chain.json).
pub async fn refresh_chain(s: &Arc<Inner>) -> usize {
    if let Ok(models) = openrouter::models(&s.client, &s.cfg.upstream, &s.cfg.key).await {
        let c = chain::build_chain(&models);
        if !c.is_empty() {
            if let Some(f) = &s.cfg.chain_file {
                let _ = std::fs::write(f, serde_json::to_string(&c).unwrap_or_default());
            }
            let n = c.len();
            *s.chain.write().await = c;
            return n;
        }
    }
    s.chain.read().await.len()
}

fn json_resp(code: u16, v: Value) -> Response {
    Response::builder().status(code).header(header::CONTENT_TYPE, "application/json").body(Body::from(v.to_string())).unwrap()
}

fn error_resp(kind: Kind, code: u16, msg: &str) -> Response {
    match kind {
        Kind::OpenAi => json_resp(code, json!({"error": {"message": msg, "type": "steam_workers_error", "code": code}})),
        Kind::Anthropic => json_resp(code, json!({"type": "error", "error": {"type": "api_error", "message": msg}})),
    }
}

const DAY_SPENT: &str = "Бесплатные запросы на сегодня закончились. Они обновятся завтра (счётчик по UTC).";

/// Лимит аккаунта: отдаём клиенту 429; короткий срок ожидания передаём, чтобы он повторил сам.
/// Счётчик дня спрашиваем заново: он надёжнее текста отказа и дальше останавливает запросы прямо здесь.
async fn account_limit_resp(s: &Arc<Inner>, kind: Kind, daily: bool, retry_after: Option<u64>) -> Response {
    *s.quota.lock().unwrap() = (None, None);
    if daily || quota(s).await == Some(0) {
        return error_resp(kind, 429, DAY_SPENT);
    }
    let mut r = error_resp(kind, 429, "OpenRouter ограничил число запросов вашего аккаунта (бесплатные: не больше 20 в минуту). Подождите минуту и повторите.");
    if let Some(s) = retry_after.filter(|s| *s <= 120) {
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(s));
    }
    r
}

async fn not_found() -> Response {
    json_resp(404, json!({"error": {"message": "not available"}}))
}

fn ct_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Защита локального порта: нет Origin (запросы из браузера отклоняются), Host только 127.0.0.1 или localhost, верный токен.
fn check(s: &Arc<Inner>, h: &HeaderMap, kind: Kind) -> Result<(), Response> {
    if h.contains_key(header::ORIGIN) {
        return Err(error_resp(kind, 403, "запросы из браузера не принимаются"));
    }
    let port = s.port.load(Ordering::Relaxed);
    let host_ok = h.get(header::HOST).and_then(|v| v.to_str().ok()).map(|v| v == format!("127.0.0.1:{}", port) || v == format!("localhost:{}", port)).unwrap_or(false);
    if !host_ok {
        return Err(error_resp(kind, 403, "неверный адрес обращения"));
    }
    let given = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
        .map(|s| s.to_string())
        .or_else(|| h.get("x-api-key").and_then(|v| v.to_str().ok()).map(|s| s.to_string()));
    match given {
        Some(g) if ct_eq(&g, &s.cfg.token) => Ok(()),
        _ => Err(error_resp(kind, 401, "нужен локальный токен")),
    }
}

async fn models_h(State(s): State<Arc<Inner>>, h: HeaderMap) -> Response {
    if let Err(r) = check(&s, &h, Kind::OpenAi) {
        return r;
    }
    json_resp(200, json!({"object": "list", "data": [{"id": VIRTUAL_MODEL, "object": "model"}]}))
}

async fn chat_h(State(s): State<Arc<Inner>>, h: HeaderMap, body: Bytes) -> Response {
    handle(s, h, body, Kind::OpenAi).await
}

async fn messages_h(State(s): State<Arc<Inner>>, h: HeaderMap, body: Bytes) -> Response {
    handle(s, h, body, Kind::Anthropic).await
}

/// Пересобирает тело запроса только из разрешённых полей и подставляет выбранную модель.
fn rebuild(kind: Kind, body: &Map<String, Value>, model: &str) -> Value {
    let allow = if kind == Kind::OpenAi { OPENAI_ALLOW } else { ANTHROPIC_ALLOW };
    let mut out = Map::new();
    for k in allow {
        if let Some(v) = body.get(*k) {
            out.insert((*k).to_string(), v.clone());
        }
    }
    if kind == Kind::Anthropic {
        if let Some(Value::Array(tools)) = out.get_mut("tools") {
            // серверные инструменты (например, веб-поиск) платные: остаются только обычные функции клиента
            tools.retain(|t| t.get("type").and_then(|x| x.as_str()).map(|s| s == "custom").unwrap_or(true));
            if tools.is_empty() {
                out.remove("tools");
                out.remove("tool_choice");
            }
        }
    }
    if kind == Kind::OpenAi {
        if let Some(Value::Array(tools)) = out.get_mut("tools") {
            // серверные инструменты провайдера (поиск, исполнение кода) могут тарифицироваться: остаются только функции клиента
            tools.retain(|t| t.get("type").and_then(|x| x.as_str()).map(|s| s == "function").unwrap_or(true));
            if tools.is_empty() {
                out.remove("tools");
                out.remove("tool_choice");
            }
        }
    }
    // приложенный файл OpenRouter без указания разбирает платным распознаванием, даже у бесплатной модели
    if out.get("messages").is_some_and(has_file) {
        out.insert("plugins".into(), json!([{"id": "file-parser", "pdf": {"engine": "cloudflare-ai"}}]));
    }
    out.insert("model".into(), Value::String(model.to_string()));
    Value::Object(out)
}

/// Есть ли где-то в сообщениях вложенный файл (в том числе внутри ответа инструмента).
fn has_file(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(has_file),
        Value::Object(o) => matches!(o.get("type").and_then(Value::as_str), Some("file" | "input_file" | "document")) || o.values().any(has_file),
        _ => false,
    }
}

async fn quota(s: &Arc<Inner>) -> Option<u64> {
    if !s.cfg.check_quota {
        return None;
    }
    {
        let g = s.quota.lock().unwrap();
        if let Some(t) = g.0 {
            if t.elapsed() < Duration::from_secs(60) {
                return g.1;
            }
        }
    }
    let q = openrouter::key_info(&s.client, &s.cfg.upstream, &s.cfg.key).await.ok().and_then(|i| i.free_remaining);
    *s.quota.lock().unwrap() = (Some(Instant::now()), q);
    q
}

fn ledger(s: &Arc<Inner>, model: &str, http: u16, ok: bool, secs: f64) {
    ledger_job(s, "router", model, http, ok, secs);
}

fn ledger_job(s: &Arc<Inner>, job: &str, model: &str, http: u16, ok: bool, secs: f64) {
    use std::io::Write;
    let line = json!({"ts": iso_utc(), "job": job, "model": model, "http": http, "ok": ok, "seconds": (secs * 10.0).round() / 10.0});
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&s.cfg.ledger) {
        let _ = writeln!(f, "{}", line);
    }
}

fn mark(s: &Arc<Inner>, model: &str, cooldown_secs: Option<f64>, success: bool) {
    let m = model.to_string();
    let _ = s.cfg.store.update(move |st| {
        if success {
            st.fails.insert(m, 0);
            return;
        }
        if let Some(c) = cooldown_secs {
            st.cooldown.insert(m.clone(), now_secs() + c);
        } else {
            let n = st.fails.get(&m).copied().unwrap_or(0) + 1;
            st.fails.insert(m.clone(), n);
            let c = if n >= 3 { 6.0 * 3600.0 } else { 60.0 };
            st.cooldown.insert(m, now_secs() + c);
        }
    });
}

/// Отказ в начале ответа 200: причина и, если это 429, чей он.
struct Refusal {
    reason: String,
    limit: Option<Limit429>,
}

impl Refusal {
    fn other(reason: impl Into<String>) -> Self {
        Refusal { reason: reason.into(), limit: None }
    }
}

/// Одно событие потока (текст между пустыми строками).
enum Event {
    /// Только комментарии-«пинги» (например, OPENROUTER PROCESSING) или нет строк `data:`.
    Skip,
    /// `data: [DONE]`.
    Done,
    /// Ошибка внутри потока: исходные данные события.
    Error(String),
    Data(Value),
    /// Данные есть, но это не JSON.
    Garbled,
}

fn parse_event(ev: &str) -> Event {
    let mut data = String::new();
    let mut has = false;
    for line in ev.lines() {
        if line.starts_with(':') {
            continue;
        }
        if let Some(d) = line.strip_prefix("data:") {
            has = true;
            data.push_str(d.trim_start());
        }
    }
    if !has {
        return Event::Skip;
    }
    if data.trim() == "[DONE]" {
        return Event::Done;
    }
    match serde_json::from_str::<Value>(&data) {
        Ok(v) if v.get("error").is_some() || v.get("type").and_then(|t| t.as_str()) == Some("error") => Event::Error(data),
        Ok(v) => Event::Data(v),
        Err(_) => Event::Garbled,
    }
}

/// Текст отказа для ошибки внутри потока.
fn stream_error(data: &str) -> String {
    format!("ошибка в потоке: {}", data.chars().take(120).collect::<String>())
}

/// Читает начало потока, пока не придёт первое настоящее событие. Ошибка внутри потока считается отказом модели.
fn verdict(buf: &[u8]) -> Option<Result<(), Refusal>> {
    let text = String::from_utf8_lossy(buf).replace("\r\n", "\n");
    let mut rest = text.as_str();
    while let Some(pos) = rest.find("\n\n") {
        let ev = &rest[..pos];
        rest = &rest[pos + 2..];
        return Some(match parse_event(ev) {
            Event::Skip => continue,
            Event::Error(data) => Err(Refusal { reason: stream_error(&data), limit: ratelimit::classify_embedded(&data) }),
            // неразборчивое событие здесь пропускается дальше, как и раньше
            Event::Done | Event::Data(_) | Event::Garbled => Ok(()),
        });
    }
    let t = text.trim_start();
    if t.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            return Some(if v.get("error").is_some() { Err(Refusal { reason: "ошибка вместо потока".into(), limit: ratelimit::classify_embedded(t) }) } else { Ok(()) });
        }
    }
    None
}

async fn first_event(resp: reqwest::Response, deadline: tokio::time::Instant) -> Result<Response, Refusal> {
    let ctype = resp.headers().get(header::CONTENT_TYPE).cloned();
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    loop {
        match verdict(&buf) {
            Some(Ok(())) => break,
            Some(Err(r)) => return Err(r),
            None => {}
        }
        if buf.len() > (1 << 20) {
            break;
        }
        // срок общий, а не на каждый кусок: бесплатные модели часто шлют только пинги OPENROUTER PROCESSING и ничего больше
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Err(_) => return Err(Refusal::other("нет первого события вовремя")),
            Ok(None) => {
                if buf.is_empty() {
                    return Err(Refusal::other("пустой ответ"));
                }
                break;
            }
            Ok(Some(Err(e))) => return Err(Refusal::other(e.to_string())),
            Ok(Some(Ok(chunk))) => buf.extend_from_slice(&chunk),
        }
    }
    let first = Bytes::from(buf);
    let rest = stream.map(|r| r.map_err(std::io::Error::other));
    let body = futures_util::stream::once(async move { Ok::<Bytes, std::io::Error>(first) }).chain(rest);
    let mut b = Response::builder().status(200).header(header::CACHE_CONTROL, "no-cache");
    b = match ctype {
        Some(c) => b.header(header::CONTENT_TYPE, c),
        None => b.header(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream")),
    };
    Ok(b.body(Body::from_stream(body)).unwrap())
}

async fn handle(s: Arc<Inner>, h: HeaderMap, body: Bytes, kind: Kind) -> Response {
    if let Err(r) = check(&s, &h, kind) {
        return r;
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return error_resp(kind, 400, "тело запроса не JSON"),
    };
    let obj = match parsed.as_object() {
        Some(o) => o.clone(),
        None => return error_resp(kind, 400, "тело запроса не объект"),
    };
    let stream = obj.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    if s.cfg.store.load().halt {
        return error_resp(kind, 503, "Предохранитель сработал: зафиксирован расход ключа. Запросы остановлены до ручного разбора.");
    }
    if quota(&s).await == Some(0) {
        return error_resp(kind, 429, DAY_SPENT);
    }
    let url = format!("{}/{}", s.cfg.upstream, if kind == Kind::OpenAi { "chat/completions" } else { "messages" });
    let candidates = {
        let st = s.cfg.store.load();
        let chain = s.chain.read().await.clone();
        chain::available(&chain, &st, now_secs())
    };
    if candidates.is_empty() {
        return error_resp(kind, 503, "Все бесплатные модели сейчас на паузе после сбоев. Подождите несколько минут и повторите.");
    }
    let mut tried = 0usize;
    let mut last_reason = String::new();
    let started = Instant::now();
    for model in candidates {
        if tried >= s.cfg.attempts {
            break;
        }
        if tried > 0 && started.elapsed() >= s.cfg.total_budget {
            last_reason = format!("{}; общий срок {} с вышел", last_reason, s.cfg.total_budget.as_secs());
            break;
        }
        tried += 1;
        if !chain::is_allowed_model(&model) {
            continue; // последняя защита: платная модель наружу не уходит
        }
        let up_body = rebuild(kind, &obj, &model);
        let t0 = Instant::now();
        let mut req = s.client.post(&url).bearer_auth(&s.cfg.key).header("X-Title", "Cosmo Coder").json(&up_body);
        if kind == Kind::Anthropic {
            let ver = h.get("anthropic-version").and_then(|v| v.to_str().ok()).unwrap_or("2023-06-01").to_string();
            req = req.header("anthropic-version", ver);
        }
        let sent = tokio::time::timeout(s.cfg.first_byte_timeout, req.send()).await;
        let resp = match sent {
            Err(_) => {
                last_reason = "таймаут".into();
                ledger(&s, &model, 0, false, t0.elapsed().as_secs_f64());
                mark(&s, &model, None, false);
                continue;
            }
            Ok(Err(e)) => {
                last_reason = e.to_string();
                ledger(&s, &model, 0, false, t0.elapsed().as_secs_f64());
                mark(&s, &model, None, false);
                continue;
            }
            Ok(Ok(r)) => r,
        };
        let status = resp.status();
        let code = status.as_u16();
        if code == 429 {
            let headers = resp.headers().clone();
            let text = tokio::time::timeout(s.cfg.first_byte_timeout, resp.text()).await.ok().and_then(Result::ok).unwrap_or_default();
            ledger(&s, &model, code, false, t0.elapsed().as_secs_f64());
            match ratelimit::classify(&headers, &text) {
                Limit429::Account { daily, retry_after } => return account_limit_resp(&s, kind, daily, retry_after).await,
                Limit429::Model { pause } => {
                    last_reason = "лимит модели".into();
                    mark(&s, &model, Some(pause), false);
                    continue;
                }
            }
        }
        if matches!(code, 401 | 402 | 403) {
            // проблема с самим ключом или счётом: перебор моделей не поможет
            let text = resp.text().await.unwrap_or_default();
            ledger(&s, &model, code, false, t0.elapsed().as_secs_f64());
            return error_resp(kind, code, &format!("OpenRouter отказал: {}", text.chars().take(200).collect::<String>()));
        }
        if !status.is_success() {
            last_reason = format!("ответ {}", code);
            ledger(&s, &model, code, false, t0.elapsed().as_secs_f64());
            mark(&s, &model, None, false);
            continue;
        }
        if stream {
            match first_event(resp, tokio::time::Instant::from_std(t0 + s.cfg.first_event_timeout)).await {
                Ok(r) => {
                    ledger(&s, &model, 200, true, t0.elapsed().as_secs_f64());
                    mark(&s, &model, None, true);
                    return r;
                }
                Err(refusal) => {
                    last_reason = refusal.reason;
                    ledger(&s, &model, 200, false, t0.elapsed().as_secs_f64());
                    match refusal.limit {
                        Some(Limit429::Account { daily, retry_after }) => return account_limit_resp(&s, kind, daily, retry_after).await,
                        Some(Limit429::Model { pause }) => mark(&s, &model, Some(pause), false),
                        None => mark(&s, &model, None, false),
                    }
                    continue;
                }
            }
        } else {
            let ctype = resp.headers().get(header::CONTENT_TYPE).cloned();
            let bytes = match tokio::time::timeout(s.cfg.first_event_timeout * 3, resp.bytes()).await {
                Ok(Ok(b)) => b,
                _ => {
                    last_reason = "не дочитан ответ".into();
                    ledger(&s, &model, 200, false, t0.elapsed().as_secs_f64());
                    mark(&s, &model, None, false);
                    continue;
                }
            };
            let good = !bytes.is_empty() && serde_json::from_slice::<Value>(&bytes).map(|v| v.get("error").is_none()).unwrap_or(false);
            if !good {
                last_reason = "пустой или ошибочный ответ".into();
                ledger(&s, &model, 200, false, t0.elapsed().as_secs_f64());
                match ratelimit::classify_embedded(&String::from_utf8_lossy(&bytes)) {
                    Some(Limit429::Account { daily, retry_after }) => return account_limit_resp(&s, kind, daily, retry_after).await,
                    Some(Limit429::Model { pause }) => mark(&s, &model, Some(pause), false),
                    None => mark(&s, &model, None, false),
                }
                continue;
            }
            ledger(&s, &model, 200, true, t0.elapsed().as_secs_f64());
            mark(&s, &model, None, true);
            let mut b = Response::builder().status(200);
            b = b.header(header::CONTENT_TYPE, ctype.unwrap_or(HeaderValue::from_static("application/json")));
            return b.body(Body::from(bytes)).unwrap();
        }
    }
    error_resp(kind, 502, &format!("Все бесплатные модели сейчас недоступны ({}). Подождите минуту и повторите.", last_reason))
}

/// Профиль вызова «Бум Бум»: одна модель, поток, без инструментов.
#[derive(Clone, Debug)]
pub struct FactsProfile {
    pub attempts: usize,
    /// Сколько ждать заголовки ответа.
    pub first_byte: Duration,
    /// Сколько ждать первое настоящее событие потока (с начала попытки).
    pub first_event: Duration,
    /// Общий срок на все попытки (с начала вызова).
    pub total: Duration,
    pub max_tokens: u32,
}

impl Default for FactsProfile {
    fn default() -> Self {
        FactsProfile { attempts: 2, first_byte: Duration::from_secs(180), first_event: Duration::from_secs(180), total: Duration::from_secs(600), max_tokens: 16_000 }
    }
}

/// Ответ модели целиком: склейка текста потока и последняя непустая причина остановки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    pub finish_reason: Option<String>,
    pub model: String,
}

/// Почему вызов «Бум Бум» не дал ответа.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallFail {
    /// Предохранитель расходов сработал.
    Halted,
    /// Бесплатные запросы на сегодня кончились.
    DaySpent,
    /// Лимит запросов аккаунта (не дневной).
    AccountLimit,
    /// Ключ или счёт отклонён: начало ответа OpenRouter.
    KeyRefused(String),
    /// Модель не бесплатная: запрос не отправлялся.
    NotFree,
    /// Модель не ответила: причина.
    Failed(String),
}

/// Потолок профиля: больше попыток и дольше общего срока не даёт никакой `FactsProfile`.
const FACTS_MAX_ATTEMPTS: usize = 2;
const FACTS_MAX_TOTAL: Duration = Duration::from_secs(600);
/// Поток длиннее этого считается оборванным (16 000 токенов ответа укладываются с огромным запасом).
const FACTS_MAX_STREAM: usize = 32 << 20;
const BROKEN: &str = "поток оборвался";

/// Чем кончилась одна попытка.
enum Try {
    Done(Answer),
    /// Можно ещё раз: причина.
    Retry(String),
    Stop(CallFail),
}

/// Один вызов одной модели для «Бум Бум». Другую модель не подставляет; пауза модели в `Store` не мешает.
/// Перед каждой попыткой: предохранитель, бесплатность модели (без сетевых обращений), дневной счётчик.
pub async fn facts_call(s: &Arc<Inner>, model: &str, p: &FactsProfile, system: &str, user: &str) -> Result<Answer, CallFail> {
    let started = Instant::now();
    let total = p.total.min(FACTS_MAX_TOTAL);
    let end = tokio::time::Instant::from_std(started + total);
    let url = format!("{}/chat/completions", s.cfg.upstream);
    let body = json!({
        "model": model,
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
        "stream": true,
        "max_tokens": p.max_tokens,
    });
    let mut last = "нет ответа".to_string();
    for n in 0..p.attempts.min(FACTS_MAX_ATTEMPTS) {
        if n > 0 && started.elapsed() >= total {
            break;
        }
        if s.cfg.store.load().halt {
            return Err(CallFail::Halted);
        }
        // только «:free»; `openrouter/free` сюда не годится, хотя is_allowed_model его пропускает
        if !(model.ends_with(":free") && chain::is_allowed_model(model)) {
            return Err(CallFail::NotFree);
        }
        if quota(s).await == Some(0) {
            return Err(CallFail::DaySpent);
        }
        if started.elapsed() >= total {
            break; // срок ушёл, пока спрашивали счётчик: запрос уже не отправляем
        }
        match facts_try(s, &url, model, &body, p, end).await {
            Try::Done(a) => return Ok(a),
            Try::Retry(why) => last = why,
            Try::Stop(f) => return Err(f),
        }
    }
    Err(CallFail::Failed(last))
}

/// Отказ 429 (в заголовке или внутри ответа 200): лимит аккаунта останавливает вызов, лимит модели — пауза ей.
fn facts_limit(s: &Arc<Inner>, model: &str, l: Limit429) -> Try {
    match l {
        Limit429::Account { daily, .. } => {
            *s.quota.lock().unwrap() = (None, None); // следующий вызов спросит счётчик заново
            Try::Stop(if daily { CallFail::DaySpent } else { CallFail::AccountLimit })
        }
        Limit429::Model { pause } => {
            mark(s, model, Some(pause), false);
            Try::Stop(CallFail::Failed("лимит модели".into()))
        }
    }
}

async fn facts_try(s: &Arc<Inner>, url: &str, model: &str, body: &Value, p: &FactsProfile, end: tokio::time::Instant) -> Try {
    let t0 = Instant::now();
    let led = |http: u16, ok: bool| ledger_job(s, "facts", model, http, ok, t0.elapsed().as_secs_f64());
    let req = s.client.post(url).bearer_auth(&s.cfg.key).header("X-Title", "Cosmo Coder").json(body);
    let resp = match tokio::time::timeout_at(end.min(tokio::time::Instant::now() + p.first_byte), req.send()).await {
        Ok(Ok(r)) => r,
        _ => {
            led(0, false);
            mark(s, model, None, false);
            return Try::Retry("нет ответа".into());
        }
    };
    let code = resp.status().as_u16();
    if code == 429 {
        let headers = resp.headers().clone();
        let text = tokio::time::timeout_at(end, resp.text()).await.ok().and_then(Result::ok).unwrap_or_default();
        led(code, false);
        return facts_limit(s, model, ratelimit::classify(&headers, &text));
    }
    if matches!(code, 401..=403) {
        let text = tokio::time::timeout_at(end, resp.text()).await.ok().and_then(Result::ok).unwrap_or_default();
        led(code, false);
        return Try::Stop(CallFail::KeyRefused(text.chars().take(200).collect()));
    }
    if !resp.status().is_success() {
        led(code, false);
        if code >= 500 {
            mark(s, model, None, false);
            return Try::Retry(format!("ответ {}", code));
        }
        // слишком большой или неверный запрос: повтор не поможет, модель не виновата
        return Try::Stop(CallFail::Failed(format!("ответ {}", code)));
    }
    let started = match first_event(resp, end.min(tokio::time::Instant::from_std(t0 + p.first_event))).await {
        Ok(r) => r,
        Err(refusal) => {
            led(200, false);
            return match refusal.limit {
                Some(l) => facts_limit(s, model, l),
                None => {
                    mark(s, model, None, false);
                    Try::Retry(refusal.reason)
                }
            };
        }
    };
    match read_stream(started, end).await {
        Ok((text, finish_reason)) => {
            led(200, true);
            mark(s, model, None, true);
            Try::Done(Answer { text, finish_reason, model: model.to_string() })
        }
        Err(Streamed::Limit(l)) => {
            led(200, false);
            facts_limit(s, model, l)
        }
        Err(Streamed::Broken(why)) => {
            led(200, false);
            mark(s, model, None, false);
            Try::Retry(why)
        }
    }
}

enum Streamed {
    Limit(Limit429),
    Broken(String),
}

/// Дочитывает поток до конца (не дольше общего срока): склейка `choices[0].delta.content` и последняя непустая
/// `finish_reason`. Без `[DONE]` и без `finish_reason` — оборван; ошибка внутри — отказ.
async fn read_stream(r: Response, end: tokio::time::Instant) -> Result<(String, Option<String>), Streamed> {
    let mut stream = r.into_body().into_data_stream();
    let mut buf: Vec<u8> = Vec::new();
    let mut size = 0usize;
    let mut text = String::new();
    let mut finish: Option<String> = None;
    loop {
        while let Some(pos) = buf.windows(2).position(|w| w == b"\n\n") {
            let ev: Vec<u8> = buf.drain(..pos + 2).collect();
            if stream_event(&ev[..pos], &mut text, &mut finish)? {
                return Ok((text, finish));
            }
        }
        match tokio::time::timeout_at(end, stream.next()).await {
            Ok(Some(Ok(chunk))) => {
                size += chunk.len();
                if size > FACTS_MAX_STREAM {
                    return Err(Streamed::Broken(BROKEN.into()));
                }
                buf.extend(chunk.iter().filter(|b| **b != b'\r'));
            }
            Ok(None) => break,
            Ok(Some(Err(_))) | Err(_) => return Err(Streamed::Broken(BROKEN.into())),
        }
    }
    // последнее событие могло прийти без пустой строки в конце
    let done = !buf.is_empty() && stream_event(&buf, &mut text, &mut finish)?;
    if done || finish.is_some() { Ok((text, finish)) } else { Err(Streamed::Broken(BROKEN.into())) }
}

/// Одно событие потока «Бум Бум». `Ok(true)` — пришёл `[DONE]`.
fn stream_event(ev: &[u8], text: &mut String, finish: &mut Option<String>) -> Result<bool, Streamed> {
    let v = match parse_event(&String::from_utf8_lossy(ev)) {
        Event::Skip => return Ok(false),
        Event::Done => return Ok(true),
        Event::Garbled => return Err(Streamed::Broken("неразборчивый поток".into())),
        Event::Error(data) => {
            return Err(match ratelimit::classify_embedded(&data) {
                Some(l) => Streamed::Limit(l),
                None => Streamed::Broken(stream_error(&data)),
            });
        }
        Event::Data(v) => v,
    };
    let c = &v["choices"][0];
    if let Some(t) = c["delta"]["content"].as_str() {
        text.push_str(t);
    }
    if let Some(f) = c["finish_reason"].as_str().filter(|f| !f.is_empty()) {
        *finish = Some(f.to_string());
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State as AState;
    use std::collections::HashMap;

    #[derive(Clone, Copy)]
    enum B {
        Ok,
        /// 429 без каких-либо подробностей
        Err429,
        /// отказ провайдера конкретной модели; число — Retry-After в секундах
        Err429Upstream(Option<u32>),
        /// лимит всего аккаунта: запросов в минуту
        Err429Account,
        /// лимит всего аккаунта: запросов в сутки
        Err429Daily,
        /// лимит аккаунта без поясняющего текста, только заголовок
        Err429HeaderOnly,
        /// документированный общий отказ OpenRouter без заголовков и без провайдера
        Err429Generic,
        /// ответ 200, а отказ 429 лежит внутри: лимит аккаунта
        Embedded429Account,
        /// ответ 200, а отказ 429 лежит внутри: отказал провайдер
        Embedded429Upstream,
        Err500,
        Empty,
        ErrEvent,
        /// только пинги-комментарии, ни одного настоящего события (так виснут перегруженные бесплатные модели)
        Pings,
        /// заголовки пришли, дальше тишина
        Silent,
        /// ответ с этим кодом и длинным текстом ошибки
        Status(u16),
        /// «Бум Бум»: поток кусками по 5 байт (рвёт буквы и события), текст «Привет», причина stop, [DONE]
        FactsOk,
        /// «Бум Бум»: кусок текста, и поток кончается без [DONE] и без finish_reason
        FactsBroken,
        /// первая попытка — как FactsBroken, следующие — как FactsOk
        FactsBrokenOnce,
        /// одно событие, потом тишина
        FactsHang,
        /// хорошее событие, потом отказ 429 аккаунта внутри потока
        FactsThenAccount429,
        /// хорошее событие, потом обычная ошибка внутри потока
        FactsThenError,
        /// хорошее событие, потом событие с данными не в JSON
        FactsThenGarbled,
    }

    struct Fake {
        key_calls: std::sync::atomic::AtomicUsize,
        beh: Mutex<HashMap<String, B>>,
        seen: Mutex<Vec<(String, Value)>>,
        headers: Mutex<Vec<HeaderMap>>,
    }

    const FACTS_SSE: &str = ": OPENROUTER PROCESSING\n\n\
        data: {\"choices\":[{\"delta\":{\"content\":\"При\"},\"finish_reason\":null}]}\n\n\
        data: {\"choices\":[{\"delta\":{\"content\":\"вет\"},\"finish_reason\":null}]}\r\n\r\n\
        data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
        data: {\"choices\":[{\"delta\":{\"content\":\"\"},\"finish_reason\":\"\"}]}\n\n\
        data: [DONE]\n\n";

    fn chunked(t: &str, n: usize) -> Response {
        let parts: Vec<Result<Bytes, std::io::Error>> = t.as_bytes().chunks(n).map(|c| Ok(Bytes::copy_from_slice(c))).collect();
        Response::builder().status(200).header(header::CONTENT_TYPE, "text/event-stream").body(Body::from_stream(futures_util::stream::iter(parts))).unwrap()
    }

    async fn fake_h(AState(f): AState<Arc<Fake>>, uri: axum::http::Uri, h: HeaderMap, body: Bytes) -> Response {
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let model = v["model"].as_str().unwrap_or("").to_string();
        let calls = {
            let mut seen = f.seen.lock().unwrap();
            seen.push((uri.path().to_string(), v.clone()));
            seen.iter().filter(|(_, x)| x["model"] == v["model"]).count()
        };
        f.headers.lock().unwrap().push(h);
        let b = f.beh.lock().unwrap().get(&model).copied().unwrap_or(B::Ok);
        let stream = v["stream"].as_bool().unwrap_or(false);
        let sse = |t: String| Response::builder().status(200).header(header::CONTENT_TYPE, "text/event-stream").body(Body::from(t)).unwrap();
        match b {
            B::Err429 => json_resp(429, json!({"error": {"message": "rate"}})),
            B::Err429Upstream(after) => {
                let mut r = json_resp(429, json!({"error": {"code": 429, "message": "Provider returned error", "metadata": {"provider_code": "rate_limited"}}}));
                if let Some(a) = after {
                    r.headers_mut().insert("retry-after", HeaderValue::from(a));
                }
                r
            }
            B::Err429Account | B::Err429Daily => {
                let (msg, after) = if matches!(b, B::Err429Daily) { ("Rate limit exceeded: free-models-per-day. ", 40000u32) } else { ("Rate limit exceeded: free-models-per-min. ", 30) };
                let mut r = json_resp(429, json!({"error": {"code": 429, "message": msg}}));
                r.headers_mut().insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
                r.headers_mut().insert("retry-after", HeaderValue::from(after));
                r
            }
            B::Err429HeaderOnly => {
                let mut r = json_resp(429, json!({"error": {"code": 429, "message": "Rate limit exceeded"}}));
                r.headers_mut().insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
                r
            }
            B::Err429Generic => json_resp(429, json!({"error": {"code": 429, "message": "Rate limit exceeded", "metadata": {"error_type": "rate_limit_exceeded"}}})),
            B::Embedded429Account | B::Embedded429Upstream => {
                let err = if matches!(b, B::Embedded429Account) {
                    json!({"error": {"code": 429, "message": "Rate limit exceeded: free-models-per-min. "}})
                } else {
                    json!({"error": {"code": 429, "message": "Provider returned error", "metadata": {"provider_code": "rate_limited"}}})
                };
                if stream { sse(format!("data: {}\n\n", err)) } else { json_resp(200, err) }
            }
            B::Err500 => json_resp(500, json!({"error": {"message": "boom"}})),
            B::Empty => Response::builder().status(200).body(Body::empty()).unwrap(),
            B::ErrEvent => sse("data: {\"error\":{\"message\":\"x\"}}\n\n".into()),
            B::Pings => {
                let st = futures_util::stream::unfold((), |_| async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Some((Ok::<Bytes, std::io::Error>(Bytes::from_static(b": OPENROUTER PROCESSING\n\n")), ()))
                });
                Response::builder().status(200).header(header::CONTENT_TYPE, "text/event-stream").body(Body::from_stream(st)).unwrap()
            }
            B::Silent => {
                let st = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
                Response::builder().status(200).header(header::CONTENT_TYPE, "text/event-stream").body(Body::from_stream(st)).unwrap()
            }
            B::Status(code) => json_resp(code, json!({"error": {"message": "x".repeat(300)}})),
            B::FactsOk => chunked(FACTS_SSE, 5),
            B::FactsBroken => sse("data: {\"choices\":[{\"delta\":{\"content\":\"обры\"}}]}\n\n".into()),
            B::FactsBrokenOnce => {
                if calls == 1 {
                    sse("data: {\"choices\":[{\"delta\":{\"content\":\"обры\"}}]}\n\n".into())
                } else {
                    chunked(FACTS_SSE, 5)
                }
            }
            B::FactsThenAccount429 | B::FactsThenError | B::FactsThenGarbled => {
                let tail = match b {
                    B::FactsThenAccount429 => r#"{"error":{"code":429,"message":"Rate limit exceeded: free-models-per-min. "}}"#,
                    B::FactsThenError => r#"{"error":{"code":502,"message":"upstream died"}}"#,
                    _ => "{\"choices\":[{\"delta\":{\"content\":\"сло",
                };
                sse(format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"начало\"}}}}]}}\n\ndata: {}\n\ndata: [DONE]\n\n", tail))
            }
            B::FactsHang => {
                let first = futures_util::stream::iter(vec![Ok::<Bytes, std::io::Error>(Bytes::from_static(b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n"))]);
                Response::builder().status(200).header(header::CONTENT_TYPE, "text/event-stream").body(Body::from_stream(first.chain(futures_util::stream::pending()))).unwrap()
            }
            B::Ok => {
                if stream {
                    sse(format!(": OPENROUTER PROCESSING\n\ndata: {{\"model\":\"{}\",\"choices\":[{{\"delta\":{{\"content\":\"hi\"}}}}]}}\n\ndata: [DONE]\n\n", model))
                } else {
                    json_resp(200, json!({"id": "1", "model": model, "choices": [{"message": {"content": "hi"}}]}))
                }
            }
        }
    }

    /// Первый опрос счётчика: осталось 5 запросов, дальше 0.
    async fn fake_key(AState(f): AState<Arc<Fake>>) -> Response {
        let left = if f.key_calls.fetch_add(1, Ordering::Relaxed) == 0 { 5 } else { 0 };
        json_resp(200, json!({"data": {"usage": 0.0, "free_model_daily_requests": {"remaining": left}}}))
    }

    async fn spawn_fake(beh: Vec<(&str, B)>) -> (u16, Arc<Fake>) {
        let fake = Arc::new(Fake {
            key_calls: Default::default(),
            beh: Mutex::new(beh.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
            seen: Mutex::new(vec![]),
            headers: Mutex::new(vec![]),
        });
        let app = Router::new().route("/chat/completions", post(fake_h)).route("/messages", post(fake_h)).route("/key", get(fake_key)).with_state(fake.clone());
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (port, fake)
    }

    struct Env {
        port: u16,
        token: String,
        store: Store,
        _dir: tempfile::TempDir,
        fake: Arc<Fake>,
    }

    async fn setup(beh: Vec<(&str, B)>, chain: Vec<&str>) -> Env {
        setup_quota(beh, chain, false).await
    }

    async fn setup_quota(beh: Vec<(&str, B)>, chain: Vec<&str>, check_quota: bool) -> Env {
        let (up, fake) = spawn_fake(beh).await;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("state.json"));
        let cfg = RouterConfig {
            upstream: format!("http://127.0.0.1:{}", up),
            key: "real-key".into(),
            token: "local-token".into(),
            store: store.clone(),
            ledger: dir.path().join("ledger.jsonl"),
            chain_file: None,
            check_quota,
            attempts: 4,
            first_byte_timeout: Duration::from_secs(5),
            first_event_timeout: Duration::from_secs(1),
            total_budget: Duration::from_millis(2500),
        };
        let (inner, listener) = bind(cfg, chain.into_iter().map(String::from).collect()).await.unwrap();
        let port = inner.port.load(Ordering::Relaxed);
        tokio::spawn(async move { run(inner, listener).await.unwrap() });
        Env { port, token: "local-token".into(), store, _dir: dir, fake }
    }

    async fn post_chat(e: &Env, stream: bool) -> (u16, String) {
        let c = reqwest::Client::new();
        let r = c
            .post(format!("http://127.0.0.1:{}/v1/chat/completions", e.port))
            .bearer_auth(&e.token)
            .json(&json!({"model": "free-auto", "messages": [{"role": "user", "content": "x"}], "stream": stream,
                          "plugins": [{"id": "web"}], "models": ["paid/model"], "provider": {"order": ["x"]}, "transforms": ["middle-out"]}))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }

    /// Модель a отвечает отказом `bad`; ответить должна b. Возвращает длину паузы для a в секундах.
    async fn pause_after(bad: B) -> f64 {
        let e = setup(vec![("a:free", bad)], vec!["a:free", "b:free"]).await;
        let (code, body) = post_chat(&e, false).await;
        assert_eq!((code, body.contains("b:free")), (200, true), "{}", body);
        let st = e.store.load();
        assert!(!st.cooldown.contains_key("b:free"));
        st.cooldown.get("a:free").map(|t| t - now_secs()).unwrap_or(0.0)
    }

    #[tokio::test]
    async fn model_429_pauses_that_model_for_as_long_as_the_provider_asks() {
        let p = pause_after(B::Err429Upstream(Some(20))).await;
        assert!(p > 10.0 && p <= 20.0, "Retry-After 20: {}", p);
        let p = pause_after(B::Err429Upstream(Some(1))).await;
        assert!(p > 5.0 && p <= 10.0, "не меньше 10 секунд: {}", p);
        let p = pause_after(B::Err429Upstream(Some(999999))).await;
        assert!(p > 1700.0 && p <= 1800.0, "не больше 30 минут: {}", p);
        let p = pause_after(B::Err429Upstream(None)).await;
        assert!(p > 290.0 && p <= 300.0, "без Retry-After 5 минут: {}", p);
    }

    #[tokio::test]
    async fn unexplained_429_pauses_the_model_for_a_minute_only() {
        let p = pause_after(B::Err429).await;
        assert!(p > 50.0 && p <= 60.0, "{}", p);
    }

    async fn post_raw(e: &Env) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}/v1/chat/completions", e.port))
            .bearer_auth(&e.token)
            .json(&json!({"model": "free-auto", "messages": [{"role": "user", "content": "x"}]}))
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn account_429_pauses_nothing_and_tells_the_client_to_wait() {
        let e = setup(vec![("a:free", B::Err429Account)], vec!["a:free", "b:free"]).await;
        let r = post_raw(&e).await;
        assert_eq!(r.status().as_u16(), 429);
        assert_eq!(r.headers().get("retry-after").and_then(|v| v.to_str().ok()), Some("30"));
        let body = r.text().await.unwrap();
        assert!(body.contains("в минуту"), "{}", body);
        assert!(e.store.load().cooldown.is_empty(), "модели не виноваты: {:?}", e.store.load().cooldown);
        assert_eq!(e.fake.seen.lock().unwrap().len(), 1, "перебор моделей только тратит запросы");
    }

    #[tokio::test]
    async fn daily_429_says_so_and_does_not_ask_to_retry_soon() {
        let e = setup(vec![("a:free", B::Err429Daily)], vec!["a:free", "b:free"]).await;
        let r = post_raw(&e).await;
        assert_eq!(r.status().as_u16(), 429);
        assert!(r.headers().get("retry-after").is_none(), "ждать до завтра клиенту незачем");
        let body = r.text().await.unwrap();
        assert!(body.contains("на сегодня"), "{}", body);
        assert!(e.store.load().cooldown.is_empty());
    }

    #[tokio::test]
    async fn account_429_is_recognised_without_the_message_text() {
        for bad in [B::Err429HeaderOnly, B::Err429Generic] {
            let e = setup(vec![("a:free", bad)], vec!["a:free", "b:free"]).await;
            let (code, body) = post_chat(&e, false).await;
            assert_eq!(code, 429, "{}", body);
            assert!(e.store.load().cooldown.is_empty());
            assert_eq!(e.fake.seen.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn account_429_inside_a_200_answer_pauses_nothing() {
        for stream in [true, false] {
            let e = setup(vec![("a:free", B::Embedded429Account)], vec!["a:free", "b:free"]).await;
            let (code, body) = post_chat(&e, stream).await;
            assert_eq!(code, 429, "stream={}: {}", stream, body);
            let st = e.store.load();
            assert!(st.cooldown.is_empty() && st.fails.get("a:free").copied().unwrap_or(0) == 0, "{:?} {:?}", st.cooldown, st.fails);
            assert_eq!(e.fake.seen.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn provider_429_inside_a_200_answer_pauses_only_that_model_without_a_strike() {
        for stream in [true, false] {
            let e = setup(vec![("a:free", B::Embedded429Upstream)], vec!["a:free", "b:free"]).await;
            let (code, body) = post_chat(&e, stream).await;
            assert_eq!((code, body.contains("b:free")), (200, true), "stream={}: {}", stream, body);
            let st = e.store.load();
            let p = st.cooldown.get("a:free").map(|t| t - now_secs()).unwrap_or(0.0);
            assert!(p > 290.0 && p <= 300.0, "stream={}: {}", stream, p);
            assert_eq!(st.fails.get("a:free").copied().unwrap_or(0), 0, "три таких отказа не должны давать паузу на 6 часов");
        }
    }

    #[tokio::test]
    async fn account_429_asks_the_counter_whether_the_day_is_spent() {
        let e = setup_quota(vec![("a:free", B::Err429HeaderOnly)], vec!["a:free"], true).await;
        let (code, body) = post_chat(&e, false).await;
        assert_eq!(code, 429);
        assert!(body.contains("на сегодня"), "{}", body);
    }

    #[tokio::test]
    async fn falls_back_on_500_empty_and_error_event() {
        for bad in [B::Err500, B::Empty] {
            let e = setup(vec![("a:free", bad)], vec!["a:free", "b:free"]).await;
            let (code, body) = post_chat(&e, false).await;
            assert_eq!((code, body.contains("b:free")), (200, true));
        }
        let e = setup(vec![("a:free", B::ErrEvent)], vec!["a:free", "b:free"]).await;
        let (code, body) = post_chat(&e, true).await;
        assert_eq!(code, 200);
        assert!(body.contains("b:free") && !body.contains("\"error\""), "ошибка в потоке не доходит до клиента: {}", body);
    }

    #[tokio::test]
    async fn pings_only_or_silent_stream_fails_over_in_bounded_time() {
        for bad in [B::Pings, B::Silent] {
            let e = setup(vec![("a:free", bad)], vec!["a:free", "b:free"]).await;
            let t0 = Instant::now();
            let (code, body) = post_chat(&e, true).await;
            assert_eq!(code, 200);
            assert!(body.contains("b:free"), "ответила следующая модель: {}", body);
            assert!(t0.elapsed() < Duration::from_secs(4), "пинги не должны продлевать ожидание: {:?}", t0.elapsed());
            assert!(e.store.load().cooldown.contains_key("a:free"), "зависшая модель уходит на паузу");
        }
    }

    #[tokio::test]
    async fn total_budget_stops_the_search_and_answers_with_an_error() {
        let e = setup(vec![("a:free", B::Pings), ("b:free", B::Pings), ("c:free", B::Pings), ("d:free", B::Pings)], vec!["a:free", "b:free", "c:free", "d:free"]).await;
        let t0 = Instant::now();
        let (code, body) = post_chat(&e, true).await;
        assert_eq!(code, 502, "{}", body);
        assert!(t0.elapsed() < Duration::from_secs(5), "ответ ошибкой в пределах общего срока: {:?}", t0.elapsed());
        assert!(e.fake.seen.lock().unwrap().len() < 4, "после общего срока новые модели не пробуем");
    }

    #[tokio::test]
    async fn stream_passthrough_skips_keepalive_comment() {
        let e = setup(vec![], vec!["a:free"]).await;
        let (code, body) = post_chat(&e, true).await;
        assert_eq!(code, 200);
        assert!(body.contains("OPENROUTER PROCESSING") && body.contains("[DONE]"));
    }

    #[tokio::test]
    async fn all_models_fail_gives_502_with_cap() {
        let e = setup(vec![("a:free", B::Err500), ("b:free", B::Err500), ("c:free", B::Err500), ("d:free", B::Err500), ("e:free", B::Err500)], vec!["a:free", "b:free", "c:free", "d:free", "e:free"]).await;
        let (code, body) = post_chat(&e, false).await;
        assert_eq!(code, 502);
        assert!(body.contains("недоступны"));
        assert_eq!(e.fake.seen.lock().unwrap().len(), 4, "не больше 4 попыток");
    }

    #[tokio::test]
    async fn paid_fields_are_stripped_and_model_rewritten() {
        let e = setup(vec![], vec!["a:free"]).await;
        let _ = post_chat(&e, false).await;
        let seen = e.fake.seen.lock().unwrap();
        let (path, v) = &seen[0];
        assert_eq!(path, "/chat/completions");
        assert_eq!(v["model"], "a:free");
        for k in ["plugins", "models", "provider", "transforms"] {
            assert!(v.get(k).is_none(), "{} должно быть вырезано", k);
        }
    }

    // без своего выбора OpenRouter разбирает PDF платным распознаванием даже у бесплатной модели
    #[tokio::test]
    async fn attached_files_are_parsed_by_the_free_engine_only() {
        let e = setup(vec![], vec!["a:free"]).await;
        let c = reqwest::Client::new();
        let paid = json!([{"id": "file-parser", "pdf": {"engine": "mistral-ocr"}}, {"id": "web"}]);
        let chat = json!({"model": "free-auto", "stream": false, "plugins": paid, "messages": [{"role": "user", "content": [
            {"type": "text", "text": "x"}, {"type": "file", "file": {"filename": "a.pdf", "file_data": "data:application/pdf;base64,AA=="}}]}]});
        let anthropic = json!({"model": "free-auto", "max_tokens": 10, "stream": false, "plugins": paid, "messages": [{"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t", "content": [{"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": "AA=="}}]}]}]});
        for (path, body) in [("chat/completions", chat), ("messages", anthropic)] {
            let r = c.post(format!("http://127.0.0.1:{}/v1/{}", e.port, path)).bearer_auth(&e.token).json(&body).send().await.unwrap();
            assert_eq!(r.status().as_u16(), 200, "{path}");
        }
        let seen = e.fake.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        for (path, v) in seen.iter() {
            assert_eq!(v["plugins"], json!([{"id": "file-parser", "pdf": {"engine": "cloudflare-ai"}}]), "{path}");
        }
    }

    #[tokio::test]
    async fn anthropic_route_drops_server_tools_and_forwards() {
        let e = setup(vec![], vec!["a:free"]).await;
        let c = reqwest::Client::new();
        let r = c
            .post(format!("http://127.0.0.1:{}/v1/messages?beta=true", e.port))
            .header("x-api-key", &e.token)
            .json(&json!({"model": "free-auto", "max_tokens": 10, "messages": [{"role": "user", "content": "x"}], "stream": false,
                          "tools": [{"type": "web_search_20250305", "name": "web_search"}, {"name": "f", "input_schema": {"type": "object"}}],
                          "context_management": {"edits": []}, "output_config": {}}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        let seen = e.fake.seen.lock().unwrap();
        let (path, v) = &seen[0];
        assert_eq!(path, "/messages");
        assert_eq!(v["tools"].as_array().unwrap().len(), 1);
        assert!(v.get("context_management").is_none() && v.get("output_config").is_none());
    }

    #[tokio::test]
    async fn openai_route_drops_server_tools_and_keeps_functions() {
        let e = setup(vec![], vec!["a:free"]).await;
        let c = reqwest::Client::new();
        let r = c
            .post(format!("http://127.0.0.1:{}/v1/chat/completions", e.port))
            .bearer_auth(&e.token)
            .json(&json!({"model": "free-auto", "messages": [{"role": "user", "content": "x"}], "stream": false,
                          "tools": [{"type": "web_search_preview"}, {"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}]}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        {
            let seen = e.fake.seen.lock().unwrap();
            assert_eq!(seen[0].1["tools"].as_array().unwrap().len(), 1);
            assert_eq!(seen[0].1["tools"][0]["type"], "function");
        }
        // только серверный инструмент: поле tools и tool_choice убираются целиком
        let r = c
            .post(format!("http://127.0.0.1:{}/v1/chat/completions", e.port))
            .bearer_auth(&e.token)
            .json(&json!({"model": "free-auto", "messages": [{"role": "user", "content": "x"}], "stream": false,
                          "tools": [{"type": "web_search_preview"}], "tool_choice": "auto"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        let seen = e.fake.seen.lock().unwrap();
        assert!(seen[1].1.get("tools").is_none() && seen[1].1.get("tool_choice").is_none());
    }

    #[tokio::test]
    async fn halted_router_refuses_requests() {
        let e = setup(vec![], vec!["a:free"]).await;
        e.store.update(|s| s.halt = true).unwrap();
        let c = reqwest::Client::new();
        let r = c
            .post(format!("http://127.0.0.1:{}/v1/chat/completions", e.port))
            .bearer_auth(&e.token)
            .json(&json!({"model": "free-auto", "messages": [{"role": "user", "content": "x"}], "stream": false}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 503);
        assert!(e.fake.seen.lock().unwrap().is_empty(), "при сработавшем предохранителе наружу ничего не уходит");
    }

    #[tokio::test]
    async fn rejects_missing_wrong_token_origin_and_bad_host() {
        let e = setup(vec![], vec!["a:free"]).await;
        let url = format!("http://127.0.0.1:{}/v1/chat/completions", e.port);
        let body = json!({"model": "free-auto", "messages": []});
        let c = reqwest::Client::new();
        assert_eq!(c.post(&url).json(&body).send().await.unwrap().status(), 401);
        assert_eq!(c.post(&url).bearer_auth("wrong").json(&body).send().await.unwrap().status(), 401);
        assert_eq!(c.post(&url).bearer_auth(&e.token).header("Origin", "http://evil.example").json(&body).send().await.unwrap().status(), 403);
        assert_eq!(c.post(&url).bearer_auth(&e.token).header("Host", "evil.example").json(&body).send().await.unwrap().status(), 403);
        assert_eq!(c.get(format!("http://127.0.0.1:{}/v1/models", e.port)).bearer_auth(&e.token).send().await.unwrap().status(), 200);
        assert_eq!(c.get(format!("http://127.0.0.1:{}/other", e.port)).bearer_auth(&e.token).send().await.unwrap().status(), 404);
    }

    #[tokio::test]
    async fn expired_cooldown_makes_model_usable_again() {
        let e = setup(vec![], vec!["a:free", "b:free"]).await;
        e.store.update(|st| { st.cooldown.insert("a:free".into(), now_secs() + 1000.0); }).unwrap();
        let (_, body) = post_chat(&e, false).await;
        assert!(body.contains("b:free"));
        e.store.update(|st| { st.cooldown.insert("a:free".into(), now_secs() - 1.0); }).unwrap();
        let (_, body) = post_chat(&e, false).await;
        assert!(body.contains("a:free"));
    }

    // ----- «Бум Бум» -----

    struct FactsEnv {
        inner: Arc<Inner>,
        fake: Arc<Fake>,
        dir: tempfile::TempDir,
    }

    async fn facts_env(beh: Vec<(&str, B)>, check_quota: bool) -> FactsEnv {
        let (up, fake) = spawn_fake(beh).await;
        let dir = tempfile::tempdir().unwrap();
        let cfg = RouterConfig {
            upstream: format!("http://127.0.0.1:{}", up),
            key: "real-key".into(),
            token: "local-token".into(),
            store: Store::new(dir.path().join("state.json")),
            ledger: dir.path().join("ledger.jsonl"),
            chain_file: None,
            check_quota,
            attempts: 4,
            first_byte_timeout: Duration::from_secs(5),
            first_event_timeout: Duration::from_secs(1),
            total_budget: Duration::from_millis(2500),
        };
        FactsEnv { inner: engine(cfg, vec![]), fake, dir }
    }

    fn quick() -> FactsProfile {
        FactsProfile { attempts: 2, first_byte: Duration::from_secs(5), first_event: Duration::from_secs(1), total: Duration::from_secs(10), max_tokens: 16_000 }
    }

    async fn ask(e: &FactsEnv, model: &str, p: &FactsProfile) -> Result<Answer, CallFail> {
        facts_call(&e.inner, model, p, "SYS", "USR").await
    }

    fn sent(e: &FactsEnv) -> usize {
        e.fake.seen.lock().unwrap().len()
    }

    fn ledger_lines(dir: &std::path::Path) -> Vec<Value> {
        std::fs::read_to_string(dir.join("ledger.jsonl")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn failed(r: &Result<Answer, CallFail>) -> String {
        match r {
            Err(CallFail::Failed(t)) => t.clone(),
            other => panic!("ждали Failed: {:?}", other),
        }
    }

    #[test]
    fn facts_chain_needs_free_big_text_models() {
        let m = |id: &str, free: bool, ctx: u64, out: &str| {
            json!({"id": id, "pricing": {"prompt": if free {"0"} else {"0.000001"}, "completion": if free {"0"} else {"0.000002"}},
                   "context_length": ctx, "architecture": {"output_modalities": [out]}, "supported_parameters": ["max_tokens"]})
        };
        let models = json!({"data": [
            m("b/big:free", true, 200_000, "text"), m("a/big:free", true, 200_000, "text"), m("c/edge:free", true, 64_000, "text"),
            m(chain::MEASURED_MODEL, true, 100_000, "text"), m("small/ctx:free", true, 63_999, "text"), m("paid/x", false, 1_000_000, "text"),
            m("paid/x:free", false, 1_000_000, "text"), m("openrouter/free", true, 1_000_000, "text"), m("zero/no-suffix", true, 1_000_000, "text"),
            m("google/lyria-3:free", true, 200_000, "text"), m("pic/gen:free", true, 200_000, "image"), m("huge/one:free", true, 2_000_000, "text")]});
        let c = chain::facts_chain(&models);
        assert_eq!(c, vec![chain::MEASURED_MODEL, "huge/one:free", "a/big:free", "b/big:free", "c/edge:free"]);
        assert!(c.iter().all(|i| i.ends_with(":free")));
        assert_eq!(chain::FACTS_MIN_CONTEXT, 64_000);
        // без измеренной модели порядок тот же, просто без неё
        let models = json!({"data": [m("a/x:free", true, 70_000, "text"), m("b/x:free", true, 90_000, "text")]});
        assert_eq!(chain::facts_chain(&models), vec!["b/x:free", "a/x:free"]);
    }

    #[tokio::test]
    async fn facts_call_collects_stream_and_finish_reason() {
        let p = FactsProfile::default();
        assert_eq!((p.attempts, p.first_byte, p.first_event, p.total, p.max_tokens), (2, Duration::from_secs(180), Duration::from_secs(180), Duration::from_secs(600), 16_000));
        let e = facts_env(vec![("m:free", B::FactsOk)], false).await;
        // пауза модели в Store вызову не мешает: модель выбрал человек
        e.inner.cfg.store.update(|st| { st.cooldown.insert("m:free".into(), now_secs() + 1000.0); st.fails.insert("m:free".into(), 2); }).unwrap();
        let r = ask(&e, "m:free", &p).await;
        assert_eq!(r, Ok(Answer { text: "Привет".into(), finish_reason: Some("stop".into()), model: "m:free".into() }));
        let seen = e.fake.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (path, v) = &seen[0];
        assert_eq!(path, "/chat/completions");
        assert_eq!(v, &json!({"model": "m:free", "stream": true, "max_tokens": 16000,
                              "messages": [{"role": "system", "content": "SYS"}, {"role": "user", "content": "USR"}]}));
        let h = &e.fake.headers.lock().unwrap()[0];
        assert_eq!(h.get(header::AUTHORIZATION).unwrap(), "Bearer real-key");
        assert_eq!(h.get("x-title").unwrap(), "Cosmo Coder");
        assert_eq!(e.inner.cfg.store.load().fails.get("m:free").copied(), Some(0), "успех отмечен");
    }

    #[tokio::test]
    async fn facts_call_never_sends_paid_or_router_model() {
        let e = facts_env(vec![], true).await;
        for m in ["paid/x", "openrouter/free", "", "x:free/paid", "m:FREE"] {
            assert_eq!(ask(&e, m, &quick()).await, Err(CallFail::NotFree), "{m}");
        }
        assert_eq!(sent(&e), 0, "наружу ничего не ушло");
        assert_eq!(e.fake.key_calls.load(Ordering::Relaxed), 0, "даже счётчик не спрашивали");
        assert!(ledger_lines(e.dir.path()).is_empty());
    }

    #[tokio::test]
    async fn facts_halt_stops_before_any_request() {
        let e = facts_env(vec![], true).await;
        e.inner.cfg.store.update(|st| st.halt = true).unwrap();
        assert_eq!(ask(&e, "m:free", &quick()).await, Err(CallFail::Halted));
        assert_eq!((sent(&e), e.fake.key_calls.load(Ordering::Relaxed)), (0, 0));
        e.inner.cfg.store.update(|st| st.halt = false).unwrap();
        *e.inner.quota.lock().unwrap() = (Some(Instant::now()), Some(0));
        assert_eq!(ask(&e, "m:free", &quick()).await, Err(CallFail::DaySpent));
        assert_eq!(sent(&e), 0, "дневной лимит исчерпан — запроса нет");
        assert!(ledger_lines(e.dir.path()).is_empty());
    }

    #[tokio::test]
    async fn facts_account_429_returns_at_once() {
        for (bad, want) in [(B::Err429Account, CallFail::AccountLimit), (B::Err429Daily, CallFail::DaySpent), (B::Embedded429Account, CallFail::AccountLimit)] {
            let e = facts_env(vec![("m:free", bad)], false).await;
            assert_eq!(ask(&e, "m:free", &quick()).await, Err(want.clone()));
            assert_eq!(sent(&e), 1, "{:?}: второй попытки нет", want);
            let st = e.inner.cfg.store.load();
            assert!(st.cooldown.is_empty() && st.fails.is_empty(), "модель не виновата: {:?} {:?}", st.cooldown, st.fails);
        }
        // отказ самой модели: пауза ей, вторая попытка не нужна
        let e = facts_env(vec![("m:free", B::Err429Upstream(None))], false).await;
        assert_eq!(failed(&ask(&e, "m:free", &quick()).await), "лимит модели");
        assert_eq!(sent(&e), 1);
        let p = e.inner.cfg.store.load().cooldown.get("m:free").map(|t| t - now_secs()).unwrap_or(0.0);
        assert!(p > 290.0 && p <= 300.0, "{}", p);
    }

    #[tokio::test]
    async fn facts_size_error_leaves_no_cooldown() {
        for code in [413u16, 400, 404] {
            let e = facts_env(vec![("m:free", B::Status(code))], false).await;
            assert_eq!(failed(&ask(&e, "m:free", &quick()).await), format!("ответ {}", code));
            assert_eq!(sent(&e), 1, "{code}: повтор того же запроса не поможет");
            let st = e.inner.cfg.store.load();
            assert!(st.cooldown.is_empty() && st.fails.is_empty(), "{code}: {:?} {:?}", st.cooldown, st.fails);
        }
    }

    #[tokio::test]
    async fn facts_key_refused_stops_at_once() {
        for code in [401u16, 402, 403] {
            let e = facts_env(vec![("m:free", B::Status(code))], false).await;
            match ask(&e, "m:free", &quick()).await {
                Err(CallFail::KeyRefused(t)) => {
                    assert_eq!(t.chars().count(), 200, "{code}");
                    assert!(t.starts_with("{\"error\""), "{t}");
                }
                other => panic!("{code}: {:?}", other),
            }
            assert_eq!(sent(&e), 1);
            assert!(e.inner.cfg.store.load().cooldown.is_empty());
        }
    }

    #[tokio::test]
    async fn facts_broken_stream_is_retried_once() {
        let e = facts_env(vec![("m:free", B::FactsBrokenOnce)], false).await;
        let r = ask(&e, "m:free", &quick()).await;
        assert_eq!(r.map(|a| a.text), Ok("Привет".to_string()), "оборванный кусок не склеивается с ответом");
        assert_eq!(sent(&e), 2);
        let e = facts_env(vec![("m:free", B::FactsBroken)], false).await;
        assert_eq!(failed(&ask(&e, "m:free", &quick()).await), "поток оборвался");
        assert_eq!(sent(&e), 2);
        assert!(e.inner.cfg.store.load().cooldown.contains_key("m:free"), "неудача отмечена");
        let e = facts_env(vec![("m:free", B::ErrEvent)], false).await;
        let why = failed(&ask(&e, "m:free", &quick()).await);
        assert!(why.starts_with("ошибка в потоке") && why.contains("\"x\""), "{why}");
        assert_eq!(sent(&e), 2);
    }

    #[tokio::test]
    async fn facts_two_attempts_at_most() {
        let mut p = quick();
        p.attempts = 5;
        let e = facts_env(vec![("m:free", B::Err500)], false).await;
        assert_eq!(failed(&ask(&e, "m:free", &p).await), "ответ 500");
        assert_eq!(sent(&e), 2, "больше двух попыток профиль не даёт");
        // общий срок: вторая попытка обрывается вместе с ним
        let mut p = quick();
        p.total = Duration::from_millis(1500);
        let e = facts_env(vec![("m:free", B::Silent)], false).await;
        let t0 = Instant::now();
        let _ = failed(&ask(&e, "m:free", &p).await);
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(1400) && took < Duration::from_millis(2500), "{:?}", took);
        assert_eq!(sent(&e), 2);
        // общий срок вышел в первой попытке — второй нет
        p.total = Duration::from_millis(900);
        let e = facts_env(vec![("m:free", B::Silent)], false).await;
        let _ = failed(&ask(&e, "m:free", &p).await);
        assert_eq!(sent(&e), 1);
        // поток начался и завис: общий срок обрывает и его
        let e = facts_env(vec![("m:free", B::FactsHang)], false).await;
        let t0 = Instant::now();
        assert_eq!(failed(&ask(&e, "m:free", &p).await), "поток оборвался");
        assert!(t0.elapsed() < Duration::from_millis(1800), "{:?}", t0.elapsed());
        assert_eq!(sent(&e), 1);
    }

    #[tokio::test]
    async fn facts_ledger_marks_job() {
        let e = facts_env(vec![("m:free", B::FactsBrokenOnce)], false).await;
        ask(&e, "m:free", &quick()).await.unwrap();
        let l = ledger_lines(e.dir.path());
        assert_eq!(l.len(), 2, "строка на каждую попытку: {:?}", l);
        assert!(l.iter().all(|x| x["job"] == "facts" && x["model"] == "m:free" && x["http"] == 200), "{:?}", l);
        assert_eq!((l[0]["ok"].clone(), l[1]["ok"].clone()), (json!(false), json!(true)));
        // у старых вызовов роутера — по-прежнему "router"
        let r = setup(vec![], vec!["a:free"]).await;
        let _ = post_chat(&r, false).await;
        let l = ledger_lines(r._dir.path());
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["job"], "router");
    }

    // отказы посреди потока, после первого хорошего события
    #[tokio::test]
    async fn facts_mid_stream_refusals() {
        // лимит аккаунта: сразу стоп, без второй попытки и без паузы модели
        let e = facts_env(vec![("m:free", B::FactsThenAccount429)], false).await;
        assert_eq!(ask(&e, "m:free", &quick()).await, Err(CallFail::AccountLimit));
        assert_eq!(sent(&e), 1);
        let st = e.inner.cfg.store.load();
        assert!(st.cooldown.is_empty() && st.fails.is_empty(), "{:?} {:?}", st.cooldown, st.fails);
        assert_eq!(ledger_lines(e.dir.path())[0]["ok"], json!(false));
        // обычная ошибка: ещё одна попытка, неудача отмечена, начало ответа не выдаётся
        let e = facts_env(vec![("m:free", B::FactsThenError)], false).await;
        let why = failed(&ask(&e, "m:free", &quick()).await);
        assert!(why.starts_with("ошибка в потоке") && why.contains("upstream died"), "{why}");
        assert_eq!(sent(&e), 2);
        assert!(e.inner.cfg.store.load().cooldown.contains_key("m:free"));
        // неразборчивое событие: молча не пропускается, ещё одна попытка
        let e = facts_env(vec![("m:free", B::FactsThenGarbled)], false).await;
        assert_eq!(failed(&ask(&e, "m:free", &quick()).await), "неразборчивый поток");
        assert_eq!(sent(&e), 2);
        assert!(e.inner.cfg.store.load().cooldown.contains_key("m:free"));
    }

    #[test]
    fn verdict_still_lets_a_garbled_first_event_through() {
        assert!(matches!(verdict(b"data: {oops\n\n"), Some(Ok(()))), "поведение handle не меняется");
        assert!(verdict(b": ping\n\n").is_none());
        assert!(matches!(verdict(b"data: [DONE]\n\n"), Some(Ok(()))));
        let r = verdict(b"data: {\"error\":{\"message\":\"x\"}}\n\n");
        assert!(matches!(&r, Some(Err(f)) if f.reason == "ошибка в потоке: {\"error\":{\"message\":\"x\"}}" && f.limit.is_none()));
    }
}
