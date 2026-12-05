//! Лимит трат ключа и лимит запросов аккаунта: настоящая программа против подложного OpenRouter.
use axum::{http::StatusCode, routing::{get, post}, Json, Router};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_steam-workers");

fn new_key() -> String {
    format!("sk-or-v1-{}", "n".repeat(64))
}

/// `limit` — лимит трат, который подложный OpenRouter сообщает о любом ключе;
/// `chat_status` — код ответа, с которым приходит отказ по лимиту аккаунта.
async fn fake_upstream(limit: Option<f64>) -> u16 {
    fake_upstream_with(limit, StatusCode::TOO_MANY_REQUESTS).await
}

async fn fake_upstream_with(limit: Option<f64>, chat_status: StatusCode) -> u16 {
    let app = Router::new()
        .route("/key", get(move || async move { Json(json!({"data": {"label": "t", "limit": limit, "usage": 0.0, "free_model_daily_requests": {"remaining": 50}}})) }))
        .route("/auth/keys", post(|| async { Json(json!({"key": new_key()})) }))
        .route("/models", get(|| async {
            let m = |id: &str| json!({"id": id, "pricing": {"prompt": "0", "completion": "0"}, "context_length": 100000,
                "architecture": {"output_modalities": ["text"]}, "supported_parameters": ["tools"]});
            Json(json!({"data": [m("test/model-a:free"), m("test/model-b:free")]}))
        }))
        .route("/chat/completions", post(move || async move {
            (chat_status, Json(json!({"error": {"code": 429, "message": "Rate limit exceeded: free-models-per-min. "}})))
        }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    port
}

fn cmd(home: &Path, port: u16) -> Command {
    let mut c = Command::new(BIN);
    c.env("STEAMWORKERS_HOME", home).env("STEAMWORKERS_KEYSTORE", "file").env("STEAMWORKERS_UPSTREAM", format!("http://127.0.0.1:{}", port))
        .env("STEAMWORKERS_PAUSE_MS", "0").env("STEAMWORKERS_ANTIGRAVITY_CFG", home.join("none.json"));
    c
}

/// Ждёт завершения не дольше `secs`; зависший процесс убивает и возвращает None.
fn finished(child: &mut Child, secs: u64) -> Option<ExitStatus> {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        if let Some(s) = child.try_wait().unwrap() {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// `router` — это режим телефона: он сам запускает OpenCode, значит ключ без лимита принимать нельзя.
async fn router_start(limit: Option<f64>) -> (Option<ExitStatus>, String, String) {
    let port = fake_upstream(limit).await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(home.path(), port).arg("router").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut first = String::new();
        out.read_line(&mut first).unwrap(); // строка с портом либо конец потока при отказе
        let status = if first.is_empty() { finished(&mut child, 10) } else { None };
        let _ = child.kill();
        let _ = child.wait();
        let mut err = String::new();
        child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        (status, first, err)
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn router_mode_refuses_a_key_without_spend_limit() {
    for limit in [None, Some(10.0)] {
        let (status, first, err) = router_start(limit).await;
        assert!(first.is_empty(), "роутер не должен стартовать с ключом с лимитом {:?}: {}", limit, first);
        assert_eq!(status.and_then(|s| s.code()), Some(2), "{}", err);
        assert!(err.contains("лимит"), "{}", err);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn router_mode_starts_with_a_capped_key() {
    let (_, first, err) = router_start(Some(0.5)).await;
    let v: Value = serde_json::from_str(&first).unwrap_or_else(|_| panic!("нет строки с портом: {} / {}", first, err));
    assert!(v["port"].as_u64().is_some() && v["token"].as_str().is_some());
}

/// Полный вход: программа печатает адрес, «браузер» возвращает код на её локальный порт.
/// Возвращает код выхода, весь вывод и содержимое файла ключа после входа.
async fn sign_in(limit: Option<f64>, old_key: Option<&'static str>) -> (Option<i32>, String, Option<String>) {
    let port = fake_upstream(limit).await;
    let home = tempfile::tempdir().unwrap();
    if let Some(k) = old_key {
        std::fs::write(home.path().join("key"), k).unwrap();
    }
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(home.path(), port).arg("sign-in").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let cb = line.split("callback_url=http%3A%2F%2Flocalhost%3A").nth(1).unwrap_or_else(|| panic!("нет адреса входа: {}", line));
        let cb_port: u16 = cb.split("%2F").next().unwrap().parse().unwrap();
        let mut s = std::net::TcpStream::connect(("127.0.0.1", cb_port)).unwrap();
        write!(s, "GET /callback?code=the-code HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
        let _ = s.read_to_string(&mut String::new());
        let status = finished(&mut child, 20).expect("вход должен завершиться");
        let mut all = String::new();
        out.read_to_string(&mut all).unwrap();
        child.stderr.take().unwrap().read_to_string(&mut all).unwrap();
        (status.code(), all, std::fs::read_to_string(home.path().join("key")).ok())
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_does_not_save_a_key_without_spend_limit() {
    for limit in [None, Some(10.0)] {
        let (code, out, saved) = sign_in(limit, None).await;
        assert_eq!(saved, None, "ключ без лимита не должен попасть на диск: {}", out);
        assert_eq!(code, Some(2), "{}", out);
        assert!(out.lines().any(|l| l.starts_with("NOLIMIT")), "приложению нужна строка NOLIMIT: {}", out);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_without_limit_keeps_the_previous_key() {
    let (code, out, saved) = sign_in(None, Some("sk-or-v1-previous")).await;
    assert_eq!(code, Some(2), "{}", out);
    assert_eq!(saved.as_deref(), Some("sk-or-v1-previous"), "{}", out);
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_saves_a_capped_key() {
    let (code, out, saved) = sign_in(Some(0.5), None).await;
    assert_eq!((code, saved), (Some(0), Some(new_key())), "{}", out);
    assert!(out.lines().any(|l| l.starts_with("OK ")), "{}", out);
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_does_not_pause_models_when_the_account_hits_its_limit() {
    for status in [StatusCode::TOO_MANY_REQUESTS, StatusCode::OK] {
        worker_hits_account_limit(status).await;
    }
}

async fn worker_hits_account_limit(chat_status: StatusCode) {
    let port = fake_upstream_with(Some(0.5), chat_status).await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    tokio::task::spawn_blocking(move || {
        let o = cmd(home.path(), port).args(["ask", "Сколько стоит?"]).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let st: Value = serde_json::from_str(&std::fs::read_to_string(home.path().join("state.json")).unwrap()).unwrap();
        assert!(st["cooldown"].as_object().map(|m| m.is_empty()).unwrap_or(true), "лимит аккаунта не вина модели: {}", st["cooldown"]);
        assert_eq!(st["count"], 1, "после лимита аккаунта другие модели не пробуем");
    })
    .await
    .unwrap();
}
