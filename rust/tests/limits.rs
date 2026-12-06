//! Лимит трат ключа и лимит запросов аккаунта: настоящая программа против подложного OpenRouter.
use axum::{http::StatusCode, routing::{get, post}, Json, Router};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_cosmo-coder");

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
    c.env("COSMOCODER_HOME", home).env("COSMOCODER_KEYSTORE", "file").env("COSMOCODER_UPSTREAM", format!("http://127.0.0.1:{}", port))
        .env("COSMOCODER_PAUSE_MS", "0");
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
    let home = tempfile::tempdir().unwrap();
    if let Some(k) = old_key {
        std::fs::write(home.path().join("key"), k).unwrap();
    }
    sign_in_at(home.path(), limit).await
}

async fn sign_in_at(home: &Path, limit: Option<f64>) -> (Option<i32>, String, Option<String>) {
    let port = fake_upstream(limit).await;
    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(&home, port).arg("sign-in").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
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
        (status.code(), all, std::fs::read_to_string(home.join("key")).ok())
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

// ---------- предохранитель расходов в режиме телефона ----------

/// Подложный OpenRouter, расход ключа которого меняется по ходу проверки (в миллионных долях доллара).
async fn spending_upstream(micro: std::sync::Arc<std::sync::atomic::AtomicU64>) -> u16 {
    let app = Router::new()
        .route("/key", get(move || {
            let usage = micro.load(std::sync::atomic::Ordering::SeqCst) as f64 / 1e6;
            async move { Json(json!({"data": {"label": "t", "limit": 0.5, "usage": usage}})) }
        }))
        .route("/models", get(|| async { Json(json!({"data": []})) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    port
}

fn state_of(home: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(home.join("state.json")).unwrap_or_else(|_| "{}".into())).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn router_mode_stops_when_key_usage_grows() {
    let micro = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let port = spending_upstream(micro.clone()).await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    let h = home.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(&h, port).arg("router").env("COSMOCODER_GUARD_SECS", "1").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut first = String::new();
        out.read_line(&mut first).unwrap();
        assert!(first.contains("port"), "роутер должен сначала запуститься: {}", first);
        micro.store(10_000, std::sync::atomic::Ordering::SeqCst);
        let status = finished(&mut child, 20).expect("роутер должен остановиться сам");
        assert_eq!(status.code(), Some(5));
        assert_eq!(state_of(&h)["halt"], true);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn router_mode_notices_spending_made_while_it_was_off() {
    let port = spending_upstream(std::sync::Arc::new(std::sync::atomic::AtomicU64::new(10_000))).await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    std::fs::write(home.path().join("state.json"), r#"{"usage_baseline":0.0,"usage_key":"t"}"#).unwrap();
    let h = home.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(&h, port).arg("router").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        assert_eq!(finished(&mut child, 20).and_then(|s| s.code()), Some(5));
        assert_eq!(state_of(&h)["halt"], true);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn router_mode_does_not_compare_usage_of_a_different_key() {
    let port = spending_upstream(std::sync::Arc::new(std::sync::atomic::AtomicU64::new(7_000_000))).await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    std::fs::write(home.path().join("state.json"), r#"{"usage_baseline":0.0,"usage_key":"old"}"#).unwrap();
    let h = home.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(&h, port).arg("router").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut first = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert!(first.contains("port"), "{}", first);
        assert_eq!(state_of(&h)["usage_baseline"], 7.0);
        assert_ne!(state_of(&h)["halt"], true);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn new_sign_in_clears_the_spending_stop() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("state.json"), r#"{"halt":true,"usage_baseline":0.2,"usage_key":"old"}"#).unwrap();
    let (code, out, saved) = sign_in_at(home.path(), Some(0.5)).await;
    assert_eq!((code, saved), (Some(0), Some(new_key())), "{}", out);
    let st = state_of(home.path());
    assert_eq!(st["halt"], false, "{}", st);
    assert!(st["usage_baseline"].is_null(), "{}", st);
    assert_eq!(st["halt_history"][0]["usage_baseline"], 0.2, "прежняя остановка остаётся в истории: {}", st);
}

// ---------- новая папка проекта ----------

fn new_project(root: &Path, name: &str) -> (Option<i32>, String, String) {
    // Своя папка данных и файловое хранилище: иначе запуск переносит настоящие ~/.steam-workers и связку ключей.
    let o = Command::new(BIN)
        .env("COSMOCODER_HOME", root.join(".data"))
        .env("COSMOCODER_KEYSTORE", "file")
        .arg("new-project").arg(root).arg("--").arg(name)
        .output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&o.stdout).trim().to_string(), String::from_utf8_lossy(&o.stderr).trim().to_string())
}

#[test]
fn new_project_creates_the_folder_and_prints_its_path() {
    let root = tempfile::tempdir().unwrap();
    let (code, out, err) = new_project(root.path(), "  Мой сайт ");
    assert_eq!(code, Some(0), "{}", err);
    assert_eq!(Path::new(&out).file_name().unwrap(), "Мой сайт");
    assert!(Path::new(&out).is_dir());
    assert_eq!(new_project(root.path(), "Мой сайт").1, out, "существующая папка открывается, а не ломается");
}

#[test]
fn new_project_rejects_bad_names() {
    let root = tempfile::tempdir().unwrap();
    let long = "a".repeat(61);
    for bad in ["", "   ", ".", "..", ".git", "a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a|b", "a\nb", "con", "NUL", "com1.txt", "site.", &long] {
        let (code, out, err) = new_project(root.path(), bad);
        assert_eq!(code, Some(2), "имя {:?} должно быть отклонено: {} {}", bad, out, err);
        assert!(err.contains("Имя"), "причина словами для человека: {:?} → {}", bad, err);
    }
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn new_project_does_not_use_a_file_or_a_link_leading_outside() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("busy"), "x").unwrap();
    let (code, _, err) = new_project(root.path(), "busy");
    assert_eq!(code, Some(2));
    assert!(err.contains("занято"), "{}", err);
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("out")).unwrap();
        let (code, _, err) = new_project(root.path(), "out");
        assert_eq!(code, Some(2));
        assert!(err.contains("занято"), "{}", err);
    }
}

// ---------- ревью 05.12.2026: ключ и расход на компьютере ----------

async fn key_set(home: &Path, limit: Option<f64>) -> (Option<i32>, Option<String>) {
    let port = fake_upstream(limit).await;
    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(&home, port).arg("key-set").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        writeln!(child.stdin.take().unwrap(), "{}", new_key()).unwrap();
        let status = finished(&mut child, 20).expect("key-set должен завершиться");
        (status.code(), std::fs::read_to_string(home.join("key")).ok())
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn key_set_does_not_save_a_key_without_spend_limit() {
    for limit in [None, Some(10.0)] {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(key_set(home.path(), limit).await, (Some(2), None));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn key_set_clears_the_spending_stop() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("state.json"), r#"{"halt":true,"usage_baseline":0.2,"usage_key":"old"}"#).unwrap();
    assert_eq!(key_set(home.path(), Some(0.5)).await, (Some(0), Some(new_key())));
    assert_eq!(state_of(home.path())["halt"], false);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn saved_key_and_data_folder_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let parent = tempfile::tempdir().unwrap();
    let home = parent.path().join("data");
    assert_eq!(key_set(&home, Some(0.5)).await.0, Some(0));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&home.join("key")), 0o600);
    assert_eq!(mode(&home), 0o700);
}

/// Команда `launch claude` без настоящих программ пользователя: своя домашняя папка и свой PATH.
fn launch_claude(home: &Path, port: u16, bin_dir: &Path) -> Child {
    cmd(home, port).args(["launch", "claude"]).env("HOME", bin_dir).env("PATH", format!("{}:/bin:/usr/bin", bin_dir.display()))
        .env("COSMOCODER_GUARD_SECS", "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn desktop_launch_notices_spending_made_while_it_was_off() {
    let port = spending_upstream(std::sync::Arc::new(std::sync::atomic::AtomicU64::new(10_000))).await;
    let home = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    std::fs::write(home.path().join("state.json"), r#"{"usage_baseline":0.0,"usage_key":"t"}"#).unwrap();
    let (h, b) = (home.path().to_path_buf(), bin.path().to_path_buf());
    tokio::task::spawn_blocking(move || {
        let mut child = launch_claude(&h, port, &b);
        assert_eq!(finished(&mut child, 20).and_then(|s| s.code()), Some(5));
        assert_eq!(state_of(&h)["halt"], true);
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn desktop_launch_closes_the_program_when_spending_grows() {
    use std::os::unix::fs::PermissionsExt;
    let micro = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let port = spending_upstream(micro.clone()).await;
    let home = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    let pid_file = bin.path().join("pid");
    let fake = bin.path().join("claude");
    std::fs::write(&fake, format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 60\n", pid_file.display())).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (h, b) = (home.path().to_path_buf(), bin.path().to_path_buf());
    tokio::task::spawn_blocking(move || {
        let mut child = launch_claude(&h, port, &b);
        let t0 = Instant::now();
        while std::fs::read_to_string(&pid_file).map(|s| s.trim().is_empty()).unwrap_or(true) {
            assert!(t0.elapsed() < Duration::from_secs(20), "программа не запустилась");
            std::thread::sleep(Duration::from_millis(50));
        }
        micro.store(10_000, std::sync::atomic::Ordering::SeqCst);
        let status = finished(&mut child, 20).expect("запуск должен остановиться сам");
        assert_eq!(status.code(), Some(5));
        let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
        assert!(!Command::new("kill").args(["-0", &pid]).stderr(Stdio::null()).status().unwrap().success(), "программа для кода должна быть закрыта");
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn answer_without_usage_is_not_read_as_zero_spending() {
    let app = Router::new().route("/key", get(|| async { Json(json!({"data": {"label": "t", "limit": 0.5}})) }))
        .route("/models", get(|| async { Json(json!({"data": []})) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), new_key()).unwrap();
    let h = home.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut child = cmd(&h, port).arg("router").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let status = finished(&mut child, 20).expect("роутер не должен работать без счётчика расхода");
        assert!(!status.success());
    })
    .await
    .unwrap();
}
