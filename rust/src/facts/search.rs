//! Поиск страниц для «Бум Бум»: Parallel или Exa через MCP (`tools/call`).
//! Со своим ключом — только его служба; без ключа — только в сборке с признаком `keyless-search`.
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, USER_AGENT};
use serde_json::{Value, json};

use super::env::{Env, SearchService};
use super::prompt::Page;
use super::text::{PAGES, select};

pub const NO_KEYLESS: &str = "Поиск без ключа в этой сборке выключен. Вставьте свой ключ Parallel или Exa в настройках";
const ATTEMPTS: usize = 2;
const TIMEOUT: Duration = Duration::from_secs(60);

static EXA_BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^---\s*$").unwrap());
static EXA_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^URL: (\S+)").unwrap());

/// Без ключей: `errors` — понятные человеку строки без ключа и без текста страниц.
#[derive(Clone, PartialEq, Debug)]
pub struct Found {
    pub service: Option<SearchService>,
    pub pages: Vec<Page>,
    pub errors: Vec<String>,
}

/// Свой ключ поиска; пустой ключ ключом не считается.
fn own_key(env: &Env) -> Option<(SearchService, &str)> {
    env.search_key.as_ref().map(|(s, k)| (*s, k.trim())).filter(|(_, k)| !k.is_empty())
}

/// Можно ли искать: свой ключ или сборка с признаком `keyless-search`. Без сети.
pub fn available(env: &Env) -> Result<(), String> {
    if own_key(env).is_some() || cfg!(feature = "keyless-search") { Ok(()) } else { Err(NO_KEYLESS.to_string()) }
}

/// Текст из ответа MCP `tools/call`: JSON целиком или первая строка `data:` потока SSE.
pub fn mcp_text(status: u16, raw: &str) -> Result<String, String> {
    if (300..400).contains(&status) {
        return Err("служба поиска ответила перенаправлением; по нему поиск не идёт".into());
    }
    if !(200..300).contains(&status) {
        return Err(format!("служба поиска ответила кодом {status}"));
    }
    let body = raw.trim_start();
    let json_text = if body.starts_with('{') {
        body
    } else {
        raw.lines().find_map(|l| l.strip_prefix("data:")).map(str::trim).ok_or("в ответе службы поиска нет данных")?
    };
    let msg: Value = serde_json::from_str(json_text).map_err(|_| "ответ службы поиска не разобран".to_string())?;
    if msg.get("error").is_some() {
        return Err("служба поиска вернула ошибку".into());
    }
    let result = msg.get("result").ok_or("в ответе службы поиска нет результата")?;
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err("служба поиска вернула ошибку".into());
    }
    result.pointer("/content/0/text").and_then(Value::as_str).map(String::from).ok_or_else(|| "в ответе службы поиска нет текста".into())
}

/// Управляющие символы (и символы направления текста) из адреса убираются; остаются только адреса `http://` и `https://`.
fn keep_web(pages: Vec<Page>) -> Vec<Page> {
    pages
        .into_iter()
        .filter_map(|p| {
            let url: String = p.url.chars().filter(|c| !c.is_control() && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect();
            (url.starts_with("http://") || url.starts_with("https://")).then_some(Page { url, excerpt: p.excerpt })
        })
        .collect()
}

/// Ответ Parallel: JSON со списком `results` (`url`, `excerpts`); первые 5 страниц.
pub fn parse_parallel(claim: &str, text: &str) -> Result<Vec<Page>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "ответ Parallel не разобран".to_string())?;
    let results = v.get("results").and_then(Value::as_array).ok_or("в ответе Parallel нет списка страниц")?;
    let pages = results
        .iter()
        .take(PAGES)
        .map(|r| {
            let excerpts: Vec<&str> = r.get("excerpts").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            Page { url: r.get("url").and_then(Value::as_str).unwrap_or_default().to_string(), excerpt: select(claim, &excerpts.join("\n")) }
        })
        .collect();
    Ok(keep_web(pages))
}

/// Ответ Exa: блоки через `---`, адрес из строки `URL:`, текст после первого `Highlights:`; первые 5 страниц.
pub fn parse_exa(claim: &str, text: &str) -> Vec<Page> {
    let pages = EXA_BLOCK
        .split(text)
        .filter_map(|blk| {
            let url = EXA_URL.captures(blk)?.get(1)?.as_str();
            let (_, body) = blk.split_once("Highlights:")?;
            Some(Page { url: url.to_string(), excerpt: select(claim, body.trim()) })
        })
        .take(PAGES)
        .collect();
    keep_web(pages)
}

fn name(service: SearchService) -> &'static str {
    match service {
        SearchService::Parallel => "Parallel",
        SearchService::Exa => "Exa",
    }
}

/// Один вызов `tools/call` у службы; ключ (если есть) — в заголовке этой службы.
async fn fetch(client: &reqwest::Client, env: &Env, service: SearchService, key: Option<&str>, claim: &str) -> Result<Vec<Page>, String> {
    let (url, tool, arguments) = match service {
        SearchService::Parallel => (&env.parallel_url, "web_search", json!({"objective": claim, "search_queries": [claim]})),
        SearchService::Exa => (&env.exa_url, "web_search_exa", json!({"query": claim, "numResults": PAGES})),
    };
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
    let mut req = client
        .post(url.as_str())
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(USER_AGENT, "cosmo-coder")
        .timeout(TIMEOUT)
        .body(body.to_string());
    if let Some(key) = key {
        // Заголовки ключа по документации служб: Parallel — Authorization: Bearer (docs.parallel.ai/integrations/mcp/search-mcp), Exa — x-api-key (docs.exa.ai/reference/exa-mcp).
        let (header, value) = match service {
            SearchService::Parallel => (AUTHORIZATION.as_str(), format!("Bearer {key}")),
            SearchService::Exa => ("x-api-key", key.to_string()),
        };
        let mut value = HeaderValue::from_str(&value).map_err(|_| "в ключе поиска недопустимые символы".to_string())?;
        value.set_sensitive(true);
        req = req.header(header, value);
    }
    let resp = req.send().await.map_err(|e| if e.is_timeout() { "служба поиска не ответила за 60 с".to_string() } else { "служба поиска недоступна".to_string() })?;
    let status = resp.status().as_u16();
    let raw = resp.text().await.map_err(|_| "ответ службы поиска не дочитан".to_string())?;
    let text = mcp_text(status, &raw)?;
    match service {
        SearchService::Parallel => parse_parallel(claim, &text),
        SearchService::Exa => Ok(parse_exa(claim, &text)),
    }
}

/// До двух попыток у одной службы, пауза `search_pause` между ними. Неудача — ошибка или пустой список.
async fn try_service(client: &reqwest::Client, env: &Env, service: SearchService, key: Option<&str>, claim: &str, errors: &mut Vec<String>) -> Vec<Page> {
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(env.search_pause).await;
        }
        match fetch(client, env, service, key, claim).await {
            Ok(pages) if !pages.is_empty() => return pages,
            Ok(_) => errors.push(format!("{}: страниц не найдено", name(service))),
            Err(e) => errors.push(format!("{}: {e}", name(service))),
        }
    }
    Vec::new()
}

/// Клиент для `search`: не идёт за перенаправлением. reqwest при переходе на другой адрес снимает только
/// `Authorization`, а `x-api-key` унёс бы ключ Exa на чужой адрес.
pub fn client() -> reqwest::Client {
    let b = reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).redirect(reqwest::redirect::Policy::none());
    #[cfg(target_os = "android")]
    let b = b.tls_backend_preconfigured(crate::openrouter::android_tls());
    b.build().expect("http client")
}

/// Страницы по утверждению. Сначала `available` (иначе `Err` без запросов). Со своим ключом — только его служба;
/// без ключа (только с признаком `keyless-search`) — Parallel, затем Exa. Ни одна не дала страниц → `service: None`.
/// Вызывать только с клиентом из [`client`]: он не идёт за перенаправлением, и ключ не уходит с адреса своей службы.
pub async fn search(client: &reqwest::Client, env: &Env, claim: &str) -> Result<Found, String> {
    available(env)?;
    let mut errors = Vec::new();
    if let Some((service, key)) = own_key(env) {
        let pages = try_service(client, env, service, Some(key), claim, &mut errors).await;
        return Ok(Found { service: (!pages.is_empty()).then_some(service), pages, errors });
    }
    #[cfg(feature = "keyless-search")]
    for service in [SearchService::Parallel, SearchService::Exa] {
        let pages = try_service(client, env, service, None, claim, &mut errors).await;
        if !pages.is_empty() {
            return Ok(Found { service: Some(service), pages, errors });
        }
    }
    Ok(Found { service: None, pages: Vec::new(), errors })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use axum::Router;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    use super::*;

    const PARALLEL: &str = include_str!("../../tests/data/parallel.json");
    const EXA: &str = include_str!("../../tests/data/exa.sse");
    const CLAIM: &str = "The tide clock rewinds itself every twelve hours";

    /// Подложная служба поиска: считает обращения, запоминает заголовки и тело, отвечает по списку (последний ответ повторяется).
    struct Fake {
        calls: AtomicUsize,
        replies: Vec<(u16, String)>,
        seen: Mutex<Vec<(HeaderMap, Value)>>,
    }

    async fn fake_h(State(f): State<Arc<Fake>>, headers: HeaderMap, body: String) -> Response {
        let n = f.calls.fetch_add(1, Ordering::SeqCst);
        f.seen.lock().unwrap().push((headers, serde_json::from_str(&body).unwrap_or(Value::Null)));
        let (status, reply) = f.replies[n.min(f.replies.len() - 1)].clone();
        (StatusCode::from_u16(status).unwrap(), reply).into_response()
    }

    async fn spawn(replies: Vec<(u16, &str)>) -> (String, Arc<Fake>) {
        let fake = Arc::new(Fake {
            calls: AtomicUsize::new(0),
            replies: replies.into_iter().map(|(s, r)| (s, r.to_string())).collect(),
            seen: Mutex::new(Vec::new()),
        });
        let app = Router::new().fallback(fake_h).with_state(fake.clone());
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://127.0.0.1:{port}/mcp"), fake)
    }

    fn env(parallel_url: String, exa_url: String, key: Option<(SearchService, &str)>) -> Env {
        Env {
            data_dir: PathBuf::from("unused-data"),
            workspace: PathBuf::from("unused-workspace"),
            secrets: Vec::new(),
            search_key: key.map(|(s, k)| (s, k.to_string())),
            parallel_url,
            exa_url,
            search_pause: Duration::from_millis(5),
            spend_pause: Duration::from_millis(5),
        }
    }

    fn calls(f: &Fake) -> usize {
        f.calls.load(Ordering::SeqCst)
    }

    fn header(f: &Fake, i: usize, name: &str) -> Option<String> {
        f.seen.lock().unwrap()[i].0.get(name).map(|v| v.to_str().unwrap().to_string())
    }

    fn reply(text: &str) -> String {
        json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text}]}}).to_string()
    }

    #[test]
    fn parsers_read_sample_replies() {
        let text = mcp_text(200, PARALLEL).unwrap();
        let pages = parse_parallel(CLAIM, &text).unwrap();
        assert_eq!(pages.len(), 5, "из шести страниц берутся первые пять");
        assert_eq!(pages[0].url, "https://docs.example.org/tide-clock/page-1");
        assert_eq!(
            pages[0].excerpt,
            "The tide clock model 1 rewinds itself every twelve hours and twenty-five minutes.\nSection 1: the brass hand of the tide clock points at the moon, not at the sun."
        );
        assert_eq!(pages[4].url, "https://docs.example.org/tide-clock/page-5");

        let text = mcp_text(200, EXA).unwrap();
        let pages = parse_exa(CLAIM, &text);
        assert_eq!(pages.len(), 2, "блок без Highlights пропускается");
        assert_eq!(pages[0].url, "https://handbook.example.net/tide-clock");
        assert_eq!(pages[0].excerpt, "The tide clock rewinds itself every twelve hours and twenty-five minutes.\nIts brass hand follows the moon.");
        assert_eq!(pages[1], Page { url: "http://forum.example.com/t/42".into(), excerpt: "A keeper says the tide clock needs oil once a year.".into() });

        // JSON с пробелами в начале и поток SSE с переводами строк \r\n читаются одинаково
        assert_eq!(mcp_text(200, &format!("\n  {}", reply("x"))).unwrap(), "x");
        assert_eq!(mcp_text(200, &format!("event: message\r\ndata: {}\r\n\r\n", reply("y"))).unwrap(), "y");
        // длинный текст страницы урезается до отрывка
        let long: Vec<String> = (0..200).map(|i| format!("filler paragraph number {i} about nothing in particular")).collect();
        let raw = json!({"results": [{"url": "https://x.example/", "excerpts": long}]}).to_string();
        assert!(parse_parallel(CLAIM, &raw).unwrap()[0].excerpt.chars().count() <= super::super::text::EXCERPT_LIMIT);
        assert!(parse_parallel(CLAIM, "not json").is_err());
        assert!(parse_parallel(CLAIM, "{}").is_err());
    }

    #[test]
    fn mcp_error_is_err() {
        assert!(mcp_text(500, &reply("x")).is_err());
        assert!(mcp_text(404, "").is_err());
        assert!(mcp_text(307, &reply("x")).unwrap_err().contains("перенаправлени"));
        assert!(mcp_text(200, r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"rate limited"}}"#).is_err());
        let is_error = json!({"jsonrpc": "2.0", "id": 1, "result": {"isError": true, "content": [{"type": "text", "text": "bad"}]}});
        assert!(mcp_text(200, &is_error.to_string()).is_err());
        assert!(mcp_text(200, r#"{"jsonrpc":"2.0","id":1}"#).is_err(), "нет result");
        assert!(mcp_text(200, r#"{"jsonrpc":"2.0","id":1,"result":{"content":[]}}"#).is_err(), "нет текста");
        assert!(mcp_text(200, "event: message\n\n").is_err(), "нет строки data:");
        assert!(mcp_text(200, "<html>oops</html>").is_err());
        assert_eq!(mcp_text(200, &reply("ok")).unwrap(), "ok");
    }

    #[test]
    fn page_urls_must_be_http() {
        let raw = json!({"results": [
            {"url": "javascript:alert(1)", "excerpts": ["a"]},
            {"url": "ftp://files.example/", "excerpts": ["b"]},
            {"url": "https://a.example/\u{7}pa\u{202e}th\nx", "excerpts": ["c"]},
            {"url": "http://b.example/", "excerpts": ["d"]},
            {"excerpts": ["нет адреса"]},
        ]})
        .to_string();
        let pages = parse_parallel(CLAIM, &raw).unwrap();
        let urls: Vec<&str> = pages.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(urls, ["https://a.example/pathx", "http://b.example/"]);

        let text = "URL: data:text/html,hi\nHighlights:\none\n---\nURL: https://ok.example/\u{1b}[31m\nHighlights:\ntwo\n---\nURL: file:///etc/passwd\nHighlights:\nthree";
        let pages = parse_exa(CLAIM, text);
        assert_eq!(pages, [Page { url: "https://ok.example/[31m".into(), excerpt: "two".into() }]);
    }

    #[cfg(not(feature = "keyless-search"))]
    #[tokio::test]
    async fn without_permission_and_key_nothing_is_sent() {
        let (pu, pf) = spawn(vec![(200, PARALLEL)]).await;
        let (eu, ef) = spawn(vec![(200, EXA)]).await;
        let e = env(pu, eu, None);
        assert_eq!(available(&e), Err(NO_KEYLESS.to_string()));
        let got = search(&client(), &e, CLAIM).await;
        assert_eq!(got, Err(NO_KEYLESS.to_string()));
        assert_eq!((calls(&pf), calls(&ef)), (0, 0));
        // пустой ключ — не ключ
        let (pu, pf) = spawn(vec![(200, PARALLEL)]).await;
        let e = env(pu, "http://127.0.0.1:9/mcp".into(), Some((SearchService::Parallel, "  ")));
        assert!(search(&client(), &e, CLAIM).await.is_err());
        assert_eq!(calls(&pf), 0);
    }

    #[cfg(feature = "keyless-search")]
    #[tokio::test]
    async fn exa_is_used_when_parallel_fails() {
        let (pu, pf) = spawn(vec![(500, "boom")]).await;
        let (eu, ef) = spawn(vec![(200, EXA)]).await;
        let e = env(pu, eu, None);
        assert_eq!(available(&e), Ok(()));
        let found = search(&client(), &e, CLAIM).await.unwrap();
        assert_eq!(found.service, Some(SearchService::Exa));
        assert_eq!(found.pages.len(), 2);
        assert_eq!(found.errors.len(), 2, "две неудачные попытки Parallel: {:?}", found.errors);
        assert_eq!((calls(&pf), calls(&ef)), (2, 1));

        for (f, tool, args) in [
            (&pf, "web_search", json!({"objective": CLAIM, "search_queries": [CLAIM]})),
            (&ef, "web_search_exa", json!({"query": CLAIM, "numResults": 5})),
        ] {
            let (h, body) = f.seen.lock().unwrap()[0].clone();
            assert_eq!(body["jsonrpc"], "2.0");
            assert_eq!(body["method"], "tools/call");
            assert_eq!(body["params"]["name"], tool);
            assert_eq!(body["params"]["arguments"], args);
            assert_eq!(h.get("content-type").unwrap(), "application/json");
            assert_eq!(h.get("accept").unwrap(), "application/json, text/event-stream");
            assert_eq!(h.get("user-agent").unwrap(), "cosmo-coder");
            assert!(h.get("authorization").is_none() && h.get("x-api-key").is_none(), "без ключа заголовков ключа нет");
        }
    }

    #[cfg(feature = "keyless-search")]
    #[tokio::test]
    async fn both_empty_is_unavailable() {
        let empty_parallel = reply(&json!({"search_id": "s", "results": []}).to_string());
        let (pu, pf) = spawn(vec![(200, &empty_parallel)]).await;
        let (eu, ef) = spawn(vec![(200, &reply("")), (503, "busy")]).await;
        let found = search(&client(), &env(pu, eu, None), CLAIM).await.unwrap();
        assert_eq!(found.service, None);
        assert!(found.pages.is_empty());
        assert_eq!(found.errors.len(), 4, "{:?}", found.errors);
        assert_eq!((calls(&pf), calls(&ef)), (2, 2));
    }

    #[tokio::test]
    async fn own_key_goes_only_to_its_service() {
        let client = client();

        // свой ключ Parallel: служба отказывает дважды, Exa не трогаем
        let (pu, pf) = spawn(vec![(500, "boom")]).await;
        let (eu, ef) = spawn(vec![(200, EXA)]).await;
        let found = search(&client, &env(pu, eu, Some((SearchService::Parallel, "k"))), CLAIM).await.unwrap();
        assert_eq!((found.service, found.pages.len()), (None, 0));
        assert_eq!((calls(&pf), calls(&ef)), (2, 0));
        assert_eq!(header(&pf, 0, "authorization").as_deref(), Some("Bearer k"));
        assert_eq!(header(&pf, 1, "x-api-key"), None);
        assert!(found.errors.iter().all(|m| !m.contains("Bearer")), "{:?}", found.errors);

        // свой ключ Exa: служба отказывает дважды, Parallel не трогаем
        let (pu, pf) = spawn(vec![(200, PARALLEL)]).await;
        let (eu, ef) = spawn(vec![(500, "boom")]).await;
        let found = search(&client, &env(pu, eu, Some((SearchService::Exa, "k"))), CLAIM).await.unwrap();
        assert_eq!((found.service, found.pages.len()), (None, 0));
        assert_eq!((calls(&pf), calls(&ef)), (0, 2));
        assert_eq!(header(&ef, 0, "x-api-key").as_deref(), Some("k"));
        assert_eq!(header(&ef, 1, "authorization"), None);

        // свой ключ и рабочая служба: первая же попытка даёт страницы
        let (pu, pf) = spawn(vec![(200, PARALLEL)]).await;
        let (eu, ef) = spawn(vec![(200, EXA)]).await;
        let found = search(&client, &env(pu, eu, Some((SearchService::Parallel, "k"))), CLAIM).await.unwrap();
        assert_eq!((found.service, found.pages.len(), found.errors.len()), (Some(SearchService::Parallel), 5, 0));
        assert_eq!((calls(&pf), calls(&ef)), (1, 0));
    }

    /// Отвечает 307 на адрес `target`, считает обращения.
    async fn spawn_redirect(target: String) -> (String, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        let app = Router::new().fallback(move || {
            let (c, target) = (c.clone(), target.clone());
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                (StatusCode::TEMPORARY_REDIRECT, [(axum::http::header::LOCATION, target)]).into_response()
            }
        });
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://127.0.0.1:{port}/mcp"), n)
    }

    #[tokio::test]
    async fn own_key_does_not_follow_redirect() {
        const KEY: &str = "own-search-key-42";
        for service in [SearchService::Parallel, SearchService::Exa] {
            let (target_url, target) = spawn(vec![(200, PARALLEL)]).await;
            let (redirect_url, redirects) = spawn_redirect(target_url).await;
            let (other_url, other) = spawn(vec![(200, EXA)]).await;
            let e = match service {
                SearchService::Parallel => env(redirect_url, other_url, Some((service, KEY))),
                SearchService::Exa => env(other_url, redirect_url, Some((service, KEY))),
            };
            let found = search(&client(), &e, CLAIM).await.unwrap();
            assert_eq!(calls(&target), 0, "{service:?}: по перенаправлению запрос не идёт");
            assert_eq!(calls(&other), 0, "{service:?}: другая служба не трогается");
            assert_eq!(redirects.load(Ordering::SeqCst), 2, "{service:?}: две попытки у своей службы");
            assert_eq!((found.service, found.pages.len(), found.errors.len()), (None, 0, 2));
            for m in &found.errors {
                assert!(m.contains("перенаправлени"), "{m}");
                assert!(!m.contains(KEY) && !m.contains("127.0.0.1") && !m.contains("http"), "{m}");
            }
        }
    }
}
