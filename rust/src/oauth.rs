//! Вход через OpenRouter (OAuth PKCE): браузер открывает страницу авторизации, локальный порт принимает код, код обменивается на ключ.
//! Лимит трат 0.5 и название ключа подставляются заранее, но пользователь может их изменить, поэтому лимит проверяется после обмена.
use crate::errors::network;
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const AUTH_URL: &str = "https://openrouter.ai/auth";

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

pub fn challenge_for(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub fn new_pkce() -> Pkce {
    let bytes: [u8; 32] = rand::random();
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let challenge = challenge_for(&verifier);
    Pkce { verifier, challenge }
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{:02X}", b) })
        .collect()
}

pub fn auth_url(base: &str, callback: &str, challenge: &str, limit: f64, label: &str) -> String {
    format!("{}?callback_url={}&code_challenge={}&code_challenge_method=S256&limit={}&key_label={}", base, pct(callback), challenge, limit, pct(label))
}

/// Достаёт код из первой строки запроса вида `GET /callback?code=XYZ HTTP/1.1`.
pub fn parse_code(request: &str) -> Option<String> {
    let line = request.lines().next()?;
    let path = line.split_whitespace().nth(1)?;
    let query = path.strip_prefix("/callback?")?;
    query.split('&').find_map(|kv| kv.strip_prefix("code=")).filter(|c| !c.is_empty()).map(String::from)
}

const DONE_HTML: &str = "<!doctype html><meta charset=utf-8><title>Cosmo Coder</title><body style='font-family:system-ui;text-align:center;margin:0;padding-top:20vh;min-height:80vh;background:#0b0e1a;color:#f2f4ff'>\
<h2>Готово!</h2><p>Можно закрыть эту вкладку и вернуться в программу Cosmo Coder.</p></body>";

/// Ждёт код на локальном порту (блокирующе, с общим сроком) и возвращает его.
fn wait_for_code(listener: TcpListener, total: Duration, cancel: Arc<AtomicBool>) -> anyhow::Result<String> {
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((mut s, _)) => {
                s.set_nonblocking(false)?;
                s.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let code = parse_code(&req);
                let (status, body) = if code.is_some() { ("200 OK", DONE_HTML) } else { ("400 Bad Request", "нет кода") };
                let _ = write!(s, "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, body.len(), body);
                if let Some(c) = code {
                    return Ok(c);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if cancel.load(Ordering::Relaxed) {
                    return Err(network("Вход отменён."));
                }
                if start.elapsed() > total {
                    return Err(network("Вход не завершён вовремя. Нажмите кнопку входа ещё раз."));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Полный вход: открывает браузер, ждёт код, меняет его на ключ. `open` получает адрес для браузера.
pub async fn sign_in(open: impl FnOnce(String) + Send, api_base: &str, auth_base: &str, limit: f64, total: Duration, cancel: Arc<AtomicBool>) -> anyhow::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let pkce = new_pkce();
    let callback = format!("http://localhost:{}/callback", port);
    open(auth_url(auth_base, &callback, &pkce.challenge, limit, "Cosmo Coder"));
    let code = tokio::task::spawn_blocking(move || wait_for_code(listener, total, cancel)).await??;
    let c = crate::openrouter::client();
    // код действует 10 минут и расходуется только при успешном обмене: временный сбой сети можно повторить
    let mut last = String::new();
    let mut resp = None;
    for _ in 0..12u64 {
        match c
            .post(format!("{}/auth/keys", api_base))
            .json(&serde_json::json!({"code": code, "code_verifier": pkce.verifier, "code_challenge_method": "S256"}))
            .timeout(Duration::from_secs(30))
            .send()
            .await
        {
            Ok(r) => {
                resp = Some(r);
                break;
            }
            Err(e) => {
                let mut chain = String::new();
                let mut s: Option<&dyn std::error::Error> = std::error::Error::source(&e);
                while let Some(x) = s {
                    chain.push_str(&format!(" <- {}", x));
                    s = x.source();
                }
                last = format!("{}{}", e, chain);
                tokio::time::sleep(Duration::from_millis(3000)).await;
            }
        }
    }
    let r = resp.ok_or_else(|| network(format!("Не удалось получить ключ: {}", last)))?;
    if !r.status().is_success() {
        return Err(network(format!("OpenRouter не выдал ключ (ответ {}). Повторите вход.", r.status().as_u16())));
    }
    let v: Value = r.json().await.map_err(|e| network(e.to_string()))?;
    v["key"].as_str().map(String::from).ok_or_else(|| network("OpenRouter не вернул ключ. Повторите вход."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Json, Router};

    #[test]
    fn rfc7636_test_vector() {
        assert_eq!(challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn url_and_code_parsing() {
        let u = auth_url(AUTH_URL, "http://localhost:51423/callback", "CH", 0.5, "Cosmo Coder");
        assert!(u.contains("callback_url=http%3A%2F%2Flocalhost%3A51423%2Fcallback") && u.contains("limit=0.5") && u.contains("key_label=Cosmo%20Coder") && u.contains("code_challenge_method=S256"));
        assert_eq!(parse_code("GET /callback?code=abc123 HTTP/1.1\r\nHost: x\r\n"), Some("abc123".into()));
        assert_eq!(parse_code("GET /callback HTTP/1.1"), None);
        assert_eq!(parse_code("GET /callback?error=denied HTTP/1.1"), None);
        assert_eq!(parse_code("GET /?code=abc HTTP/1.1"), None, "код принимается только по адресу возврата");
        assert_eq!(parse_code("GET /callbackx?code=abc HTTP/1.1"), None);
    }

    #[test]
    fn cancel_stops_the_wait() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        let t0 = Instant::now();
        let r = wait_for_code(l, Duration::from_secs(30), cancel);
        assert!(r.is_err() && t0.elapsed() < Duration::from_secs(3), "отмена должна прервать ожидание сразу");
    }

    #[tokio::test]
    async fn full_flow_against_fake_openrouter() {
        let app = Router::new().route("/auth/keys", post(|Json(v): Json<Value>| async move {
            assert_eq!(v["code"], "the-code");
            assert_eq!(v["code_challenge_method"], "S256");
            assert!(v["code_verifier"].as_str().unwrap().len() >= 43);
            Json(serde_json::json!({"key": "sk-or-v1-fake"}))
        }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let key = sign_in(
            |url| {
                // имитация браузера: вытаскиваем callback_url и делаем запрос с кодом
                let cb = url.split("callback_url=").nth(1).unwrap().split('&').next().unwrap().replace("%3A", ":").replace("%2F", "/");
                assert!(url.contains("limit=0.5"));
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300));
                    let mut s = std::net::TcpStream::connect(cb.trim_start_matches("http://localhost:").split('/').next().map(|p| format!("127.0.0.1:{}", p)).unwrap()).unwrap();
                    write!(s, "GET /callback?code=the-code HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
                    let mut out = String::new();
                    let _ = s.read_to_string(&mut out);
                    assert!(out.contains("Готово"));
                });
            },
            &format!("http://127.0.0.1:{}", up),
            AUTH_URL,
            0.5,
            Duration::from_secs(10),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .unwrap();
        assert_eq!(key, "sk-or-v1-fake");
    }
}
