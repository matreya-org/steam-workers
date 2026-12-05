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

pub async fn bind(cfg: RouterConfig, chain: Vec<String>) -> anyhow::Result<(Arc<Inner>, TcpListener)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let inner = Arc::new(Inner { cfg, client: openrouter::client(), chain: RwLock::new(chain), port: AtomicU16::new(port), quota: Mutex::new((None, None)) });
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
    use std::io::Write;
    let line = json!({"ts": iso_utc(), "job": "router", "model": model, "http": http, "ok": ok, "seconds": (secs * 10.0).round() / 10.0});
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

/// Читает начало потока, пока не придёт первое настоящее событие. Ошибка внутри потока считается отказом модели.
fn verdict(buf: &[u8]) -> Option<Result<(), Refusal>> {
    let text = String::from_utf8_lossy(buf).replace("\r\n", "\n");
    let mut rest = text.as_str();
    while let Some(pos) = rest.find("\n\n") {
        let ev = &rest[..pos];
        rest = &rest[pos + 2..];
        let mut data = String::new();
        let mut has = false;
        for line in ev.lines() {
            if line.starts_with(':') {
                continue; // комментарий-«пинг» (например, OPENROUTER PROCESSING)
            }
            if let Some(d) = line.strip_prefix("data:") {
                has = true;
                data.push_str(d.trim_start());
            }
        }
        if !has {
            continue;
        }
        if data.trim() == "[DONE]" {
            return Some(Ok(()));
        }
        return Some(match serde_json::from_str::<Value>(&data) {
            Ok(v) if v.get("error").is_some() || v.get("type").and_then(|t| t.as_str()) == Some("error") => {
                Err(Refusal { reason: format!("ошибка в потоке: {}", data.chars().take(120).collect::<String>()), limit: ratelimit::classify_embedded(&data) })
            }
            _ => Ok(()),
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
    }

    struct Fake {
        key_calls: std::sync::atomic::AtomicUsize,
        beh: Mutex<HashMap<String, B>>,
        seen: Mutex<Vec<(String, Value)>>,
    }

    async fn fake_h(AState(f): AState<Arc<Fake>>, uri: axum::http::Uri, body: Bytes) -> Response {
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let model = v["model"].as_str().unwrap_or("").to_string();
        f.seen.lock().unwrap().push((uri.path().to_string(), v.clone()));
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
        let fake = Arc::new(Fake { key_calls: Default::default(), beh: Mutex::new(beh.into_iter().map(|(k, v)| (k.to_string(), v)).collect()), seen: Mutex::new(vec![]) });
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
}
