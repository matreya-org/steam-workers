//! Цепочка бесплатных моделей: только цена ноль, текст, поддержка инструментов, контекст от 32768; порядок: предпочтительные, потом по размеру контекста.
use crate::state::State;
use serde_json::Value;

pub const PREFERRED: &[&str] = &[
    "nvidia/nemotron-3-ultra-550b-a55b:free",
    "particle-ai/particle-1:free",
    "nvidia/nemotron-3.5-super-vl:free",
    "baidu/ernie-5.5-flash-preview:free",
    "google/gemma-4-31b-it:free",
];
const EXCLUDE: &[&str] = &["lyria", "lfm-3-1.7b"];
pub const MIN_CONTEXT: u64 = 32_768;
pub const ROUTER_MODEL: &str = "openrouter/free";

fn price_zero(m: &Value) -> bool {
    let p = &m["pricing"];
    let z = |v: &Value| match v {
        Value::String(s) => s.parse::<f64>().map(|x| x == 0.0).unwrap_or(false),
        Value::Number(n) => n.as_f64() == Some(0.0),
        _ => false,
    };
    z(&p["prompt"]) && z(&p["completion"])
}

/// Строит цепочку из ответа `/models`. Платные модели сюда не попадают никогда.
pub fn build_chain(models: &Value) -> Vec<String> {
    let empty = vec![];
    let data = models["data"].as_array().unwrap_or(&empty);
    let mut ok: Vec<(String, u64)> = Vec::new();
    let mut has_router = false;
    for m in data {
        let id = match m["id"].as_str() {
            Some(i) => i,
            None => continue,
        };
        if id == ROUTER_MODEL {
            has_router = price_zero(m);
            continue;
        }
        if !price_zero(m) || EXCLUDE.iter().any(|x| id.contains(x)) {
            continue;
        }
        let text_out = m["architecture"]["output_modalities"].as_array().map(|a| a.iter().any(|x| x == "text")).unwrap_or(true);
        let tools = m["supported_parameters"].as_array().map(|a| a.iter().any(|x| x == "tools")).unwrap_or(false);
        let ctx = m["context_length"].as_u64().unwrap_or(0);
        if text_out && tools && ctx >= MIN_CONTEXT {
            ok.push((id.to_string(), ctx));
        }
    }
    let mut chain: Vec<String> = PREFERRED.iter().filter(|p| ok.iter().any(|(i, _)| i == *p)).map(|s| s.to_string()).collect();
    let mut rest: Vec<(String, u64)> = ok.into_iter().filter(|(i, _)| !PREFERRED.contains(&i.as_str())).collect();
    rest.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    chain.extend(rest.into_iter().map(|(i, _)| i));
    if has_router {
        chain.push(ROUTER_MODEL.to_string());
    }
    chain
}

/// «Бум Бум»: окно модели не меньше этого.
pub const FACTS_MIN_CONTEXT: u64 = 64_000;
/// Модель, на которой «Бум Бум» измерен; остальные — «не измерено».
pub const MEASURED_MODEL: &str = "nvidia/nemotron-3-ultra-550b-a55b:free";

/// Модели для «Бум Бум»: цена ноль, выход текст, окно от 64 000, id на «:free» (не `openrouter/free`), без EXCLUDE.
/// Измеренная модель первой, остальные — по окну по убыванию, затем по id.
pub fn facts_chain(models: &Value) -> Vec<String> {
    let empty = vec![];
    let data = models["data"].as_array().unwrap_or(&empty);
    let mut ok: Vec<(String, u64)> = Vec::new();
    for m in data {
        let id = match m["id"].as_str() {
            Some(i) => i,
            None => continue,
        };
        if !id.ends_with(":free") || !price_zero(m) || EXCLUDE.iter().any(|x| id.contains(x)) {
            continue;
        }
        let text_out = m["architecture"]["output_modalities"].as_array().map(|a| a.iter().any(|x| x == "text")).unwrap_or(true);
        let ctx = m["context_length"].as_u64().unwrap_or(0);
        if text_out && ctx >= FACTS_MIN_CONTEXT && !ok.iter().any(|(i, _)| i == id) {
            ok.push((id.to_string(), ctx));
        }
    }
    ok.sort_by(|a, b| (b.0 == MEASURED_MODEL).cmp(&(a.0 == MEASURED_MODEL)).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0)));
    ok.into_iter().map(|(i, _)| i).collect()
}

/// Модели, которые сейчас не на паузе.
pub fn available(chain: &[String], st: &State, now: f64) -> Vec<String> {
    chain.iter().filter(|m| st.cooldown.get(*m).copied().unwrap_or(0.0) <= now).cloned().collect()
}

/// Модель-«бесплатная» ли по самому имени (последняя защита перед отправкой наружу).
pub fn is_allowed_model(id: &str) -> bool {
    id.ends_with(":free") || id == ROUTER_MODEL
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(id: &str, free: bool, ctx: u64, tools: bool) -> Value {
        json!({"id": id, "pricing": {"prompt": if free {"0"} else {"0.000001"}, "completion": if free {"0"} else {"0.000002"}},
               "context_length": ctx, "architecture": {"output_modalities": ["text"]},
               "supported_parameters": if tools {json!(["tools","max_tokens"])} else {json!(["max_tokens"])}})
    }

    #[test]
    fn chain_filters_and_orders() {
        let models = json!({"data": [
            m("zzz/big:free", true, 500_000, true), m("google/gemma-4-31b-it:free", true, 262_144, true),
            m("nvidia/nemotron-3-ultra-550b-a55b:free", true, 1_000_000, true), m("paid/model", false, 1_000_000, true),
            m("small/ctx:free", true, 8_000, true), m("notools/x:free", true, 200_000, false), m("google/lyria-3:free", true, 200_000, true),
            m("openrouter/free", true, 200_000, true)]});
        let c = build_chain(&models);
        assert_eq!(c, vec!["nvidia/nemotron-3-ultra-550b-a55b:free", "google/gemma-4-31b-it:free", "zzz/big:free", "openrouter/free"]);
        assert!(c.iter().all(|i| is_allowed_model(i)));
    }

    #[test]
    fn cooldown_skips_model() {
        let mut st = State::default();
        st.cooldown.insert("a:free".into(), 100.0);
        let c = vec!["a:free".to_string(), "b:free".to_string()];
        assert_eq!(available(&c, &st, 50.0), vec!["b:free"]);
        assert_eq!(available(&c, &st, 150.0), vec!["a:free", "b:free"]);
    }
}
