//! Клиент OpenRouter: информация о ключе, список моделей. Базовый адрес можно подменить (`STEAMWORKERS_UPSTREAM`) для тестов.
use crate::errors::network;
use serde_json::Value;
use std::time::Duration;

pub const DEFAULT_BASE: &str = "https://openrouter.ai/api/v1";

pub fn upstream_base() -> String {
    local_override("STEAMWORKERS_UPSTREAM").unwrap_or_else(|| DEFAULT_BASE.to_string())
}

/// Подмена адреса сервиса нужна только проверкам, поэтому принимается лишь этот компьютер:
/// иначе одна переменная окружения увела бы ключ или токен на чужой сайт.
pub fn local_override(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| is_loopback_url(v))
}

pub fn is_loopback_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|u| u.scheme() == "http" && u.host_str() == Some("127.0.0.1") && u.username().is_empty() && u.password().is_none())
}

pub fn client() -> reqwest::Client {
    let b = reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).user_agent("steam-workers");
    #[cfg(target_os = "android")]
    let b = b.tls_backend_preconfigured(android_tls());
    b.build().expect("http client")
}

/// Android: встроенные корневые сертификаты и ring, без проверки сертификатов через Java.
#[cfg(target_os = "android")]
pub(crate) fn android_tls() -> rustls::ClientConfig {
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("версии протоколов")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

#[derive(Debug, Clone, Default)]
pub struct KeyInfo {
    pub label: Option<String>,
    pub limit: Option<f64>,
    pub usage: f64,
    pub free_remaining: Option<u64>,
}

fn net_msg(e: &reqwest::Error) -> String {
    if e.is_connect() || e.is_timeout() {
        "Нет связи с сервером. Обычно это сбой интернета, VPN или DNS-фильтра: подождите минуту и повторите.".into()
    } else {
        format!("Ошибка сети: {}", e)
    }
}

async fn get_json(c: &reqwest::Client, url: &str, key: &str) -> anyhow::Result<Value> {
    let mut last = None;
    for i in 0..4u64 {
        match c.get(url).bearer_auth(key).timeout(Duration::from_secs(30)).send().await {
            Ok(r) => {
                let status = r.status();
                if !status.is_success() {
                    return Err(network(format!("OpenRouter ответил ошибкой {}", status.as_u16())));
                }
                return r.json::<Value>().await.map_err(|e| network(net_msg(&e)));
            }
            Err(e) => {
                // сбой DNS или соединения случается до отправки запроса: повтор безопасен
                let retry = e.is_connect() && i < 3;
                last = Some(e);
                if retry {
                    tokio::time::sleep(Duration::from_millis(1500 * (i + 1))).await;
                    continue;
                }
                break;
            }
        }
    }
    Err(network(net_msg(&last.expect("error"))))
}

pub async fn key_info(c: &reqwest::Client, base: &str, key: &str) -> anyhow::Result<KeyInfo> {
    let v = get_json(c, &format!("{}/key", base), key).await?;
    let d = &v["data"];
    Ok(KeyInfo {
        label: d["label"].as_str().map(String::from),
        limit: d["limit"].as_f64(),
        // без счётчика защита от трат слепа: молча считать расход нулевым нельзя
        usage: d["usage"].as_f64().ok_or_else(|| network("OpenRouter не сообщил расход ключа. Повторите позже."))?,
        free_remaining: d["free_model_daily_requests"]["remaining"].as_u64(),
    })
}

pub async fn models(c: &reqwest::Client, base: &str, key: &str) -> anyhow::Result<Value> {
    get_json(c, &format!("{}/models", base), key).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_this_computer_may_replace_a_service_address() {
        assert!(super::is_loopback_url("http://127.0.0.1:51000"));
        assert!(super::is_loopback_url("http://127.0.0.1:51000/gh"));
        for bad in ["https://evil.example", "http://127.0.0.1.evil.example/", "http://127.0.0.1@evil.example/", "http://evil.example/?x=http://127.0.0.1", "https://127.0.0.1:1", ""] {
            assert!(!super::is_loopback_url(bad), "{}", bad);
        }
    }
}
