//! Разбор отказа 429 «слишком много запросов»: чей это лимит и сколько ждать.
use reqwest::header::HeaderMap;
use serde_json::Value;

/// Пауза модели, когда провайдер отказал, но не сказал, на сколько.
const MODEL_PAUSE: f64 = 5.0 * 60.0;
/// Пауза, когда непонятно, чей лимит.
const UNKNOWN_PAUSE: f64 = 60.0;
const MIN_PAUSE: f64 = 10.0;
const MAX_PAUSE: f64 = 30.0 * 60.0;

#[derive(Debug, PartialEq)]
pub enum Limit429 {
    /// Лимит всего аккаунта: другая модель не поможет, паузы моделям не нужны.
    Account { daily: bool, retry_after: Option<u64> },
    /// Отказ конкретной модели (или неизвестный): пауза в секундах только ей.
    Model { pause: f64 },
}

/// Провайдера модели OpenRouter называет в `error.metadata`; свой лимит бесплатных запросов отмечает
/// заголовками X-RateLimit-* и текстом `free-models-per-…`.
pub fn classify(headers: &HeaderMap, body: &str) -> Limit429 {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let meta = &v["error"]["metadata"];
    let message = v["error"]["message"].as_str().unwrap_or("");
    let retry_after = headers.get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
    let from_provider = !meta["provider_code"].is_null() || !meta["provider_name"].is_null();
    if !from_provider {
        // общий отказ самого OpenRouter (в том числе по адресу) помечен только типом ошибки
        let marked = headers.contains_key("x-ratelimit-remaining")
            || meta["error_type"].as_str() == Some("rate_limit_exceeded")
            || meta["headers"].as_object().map(|h| h.keys().any(|k| k.to_ascii_lowercase().starts_with("x-ratelimit"))).unwrap_or(false)
            || message.contains("free-models-per");
        if marked {
            return Limit429::Account { daily: message.contains("per-day"), retry_after };
        }
    }
    let fallback = if from_provider { MODEL_PAUSE } else { UNKNOWN_PAUSE };
    Limit429::Model { pause: retry_after.map(|s| (s as f64).clamp(MIN_PAUSE, MAX_PAUSE)).unwrap_or(fallback) }
}

/// Тот же отказ, пришедший внутри ответа 200 (в потоке или вместо тела). None, если это не 429.
pub fn classify_embedded(body: &str) -> Option<Limit429> {
    let v: Value = serde_json::from_str(body).ok()?;
    let e = &v["error"];
    let is_429 = e["code"].as_u64() == Some(429) || e["code"].as_str() == Some("429") || e["type"].as_str() == Some("rate_limit_error");
    // заголовки такого ответа относятся к успешному 200, поэтому судим только по телу
    is_429.then(|| classify(&HeaderMap::new(), body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_limit_is_recognised_from_the_body_alone() {
        let h = HeaderMap::new();
        let body = r#"{"error":{"code":429,"message":"Rate limit exceeded: free-models-per-day. "}}"#;
        assert_eq!(classify(&h, body), Limit429::Account { daily: true, retry_after: None });
        let body = r#"{"error":{"code":429,"message":"Rate limit exceeded","metadata":{"headers":{"X-RateLimit-Remaining":"0"}}}}"#;
        assert_eq!(classify(&h, body), Limit429::Account { daily: false, retry_after: None });
    }

    #[test]
    fn provider_wins_over_rate_limit_headers() {
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-remaining", "0".parse().unwrap());
        let body = r#"{"error":{"code":429,"message":"Provider returned error","metadata":{"provider_name":"X"}}}"#;
        assert_eq!(classify(&h, body), Limit429::Model { pause: 300.0 });
    }
}
