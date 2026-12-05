use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::text::quote_ok;

const COMMON: &str = include_str!("../../assets/facts/common.md");
const EXTRACT: &str = include_str!("../../assets/facts/extract.md");
const FACTS2: &str = include_str!("../../assets/facts/facts2.md");

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Page {
    pub url: String,
    pub excerpt: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ExtractItem {
    pub line: String,
    pub claim: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Why {
    NoQuote,
    CheckerFailed,
    SearchUnavailable,
    NotRun(String),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Label {
    Agrees { url: String, quote: String },
    Contradicts { url: String, quote: String },
    NotFound,
    Unchecked(Why),
}

pub fn nonce() -> String {
    let bytes: [u8; 8] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn block(nonce: &str, name: &str, text: &str) -> String {
    format!("BEGIN-{nonce} {name}\n{text}\nEND-{nonce} {name}\n")
}

fn system(nonce: &str, task: &str) -> String {
    format!("{}\n{}", COMMON.replace("{nonce}", nonce), task)
}

pub fn extract_prompt(file_name: &str, text: &str, nonce: &str) -> (String, String) {
    (system(nonce, EXTRACT), block(nonce, file_name, text))
}

pub fn check_prompt(claim: &str, pages: &[Page], nonce: &str) -> (String, String) {
    let mut user = block(nonce, "claim", claim);
    for p in pages {
        user.push_str(&block(nonce, &p.url, &p.excerpt));
    }
    (system(nonce, FACTS2), user)
}

pub fn parse_object(text: &str, finish: Option<&str>) -> Option<serde_json::Map<String, Value>> {
    if finish != Some("stop") {
        return None;
    }
    let mut t = text.trim();
    if t.starts_with("```") {
        let first = t.find('\n')?;
        if !t.ends_with("```") {
            return None;
        }
        // первый перевод строки лежит до хвостовой ограды, если ограда не короче «```»
        if first + 1 > t.len() - 3 {
            return None;
        }
        t = t[first + 1..t.len() - 3].trim();
    }
    match serde_json::from_str::<Value>(t).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

pub fn parse_extract(text: &str, finish: Option<&str>) -> Option<Vec<ExtractItem>> {
    let v = parse_object(text, finish)?;
    let list = v.get("claims")?.as_array()?;
    Some(
        list.iter()
            .filter_map(|c| {
                Some(ExtractItem { line: c.get("line")?.as_str()?.to_string(), claim: c.get("claim")?.as_str()?.to_string() })
            })
            .take(5)
            .collect(),
    )
}

pub fn parse_check(text: &str, finish: Option<&str>, pages: &[Page]) -> Label {
    let Some(v) = parse_object(text, finish) else {
        return Label::Unchecked(Why::CheckerFailed);
    };
    let verdict = v.get("verdict").and_then(Value::as_str);
    match verdict {
        Some("not_found") => Label::NotFound,
        Some(kind @ ("agrees" | "contradicts")) => {
            let url = v.get("url").and_then(Value::as_str);
            let quote = v.get("quote").and_then(Value::as_str);
            if let (Some(url), Some(quote)) = (url, quote)
                && pages.iter().any(|p| p.url == url && quote_ok(quote, &p.excerpt))
            {
                let (url, quote) = (url.to_string(), quote.to_string());
                return if kind == "agrees" { Label::Agrees { url, quote } } else { Label::Contradicts { url, quote } };
            }
            Label::Unchecked(Why::NoQuote)
        }
        _ => Label::Unchecked(Why::CheckerFailed),
    }
}

impl Label {
    pub fn title(&self) -> String {
        match self {
            Label::Agrees { .. } => "источник согласен".into(),
            Label::Contradicts { .. } => "источник противоречит".into(),
            Label::NotFound => "не нашлось".into(),
            Label::Unchecked(Why::NoQuote) => "не проверено: цитаты нет на странице".into(),
            Label::Unchecked(Why::CheckerFailed) => "не проверено: проверяющий не отработал".into(),
            Label::Unchecked(Why::SearchUnavailable) => "не проверено: поиск недоступен".into(),
            Label::Unchecked(Why::NotRun(reason)) => format!("не проверено: {reason}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn hex(s: &str) -> String {
        Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn pages() -> Vec<Page> {
        vec![
            Page { url: "https://a.example/x".into(), excerpt: "Rust 1.85 was released with edition 2024 support for everyone.".into() },
            Page { url: "https://b.example/y".into(), excerpt: "Other page text that says nothing relevant at all here.".into() },
        ]
    }

    fn reply(verdict: &str, url: &str, quote: &str) -> String {
        serde_json::json!({"verdict": verdict, "url": url, "quote": quote}).to_string()
    }

    #[test]
    fn assets_match_measured_texts() {
        assert_eq!(hex(COMMON), "9b4a4044a86244e51fe67023df13c3550e1ba4cc8e3d611695207c9de2d227ca");
        assert_eq!(hex(EXTRACT), "1876327daa6ea50a717c816c5d34147548eb52e343b356e8b1c076ac06d764e3");
        assert_eq!(hex(FACTS2), "ee5aaefb1a4bcc2a2db5aa620e9e6514802fa6c75bdb56e48e4b1e0db90c42c5");
    }

    #[test]
    fn prompts_wrap_data_in_nonce_blocks() {
        let n = nonce();
        assert_eq!(n.len(), 16);
        assert!(n.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(n, nonce());
        assert_eq!(block("ab", "f.rs", "body"), "BEGIN-ab f.rs\nbody\nEND-ab f.rs\n");
        let (sys, user) = extract_prompt("f.rs", "code", "0123456789abcdef");
        assert_eq!(sys, format!("{}\n{}", COMMON.replace("{nonce}", "0123456789abcdef"), EXTRACT));
        assert!(!sys.contains("{nonce}"));
        assert_eq!(user, "BEGIN-0123456789abcdef f.rs\ncode\nEND-0123456789abcdef f.rs\n");
        let (sys, user) = check_prompt("claim text", &pages(), "0123456789abcdef");
        assert_eq!(sys, format!("{}\n{}", COMMON.replace("{nonce}", "0123456789abcdef"), FACTS2));
        let want = format!(
            "{}{}{}",
            block("0123456789abcdef", "claim", "claim text"),
            block("0123456789abcdef", "https://a.example/x", &pages()[0].excerpt),
            block("0123456789abcdef", "https://b.example/y", &pages()[1].excerpt)
        );
        assert_eq!(user, want);
    }

    #[test]
    fn parse_accepts_fenced_json() {
        let stop = Some("stop");
        assert!(parse_object("{\"a\":1}", stop).is_some());
        assert!(parse_object("  ```json\n{\"a\":1}\n```  ", stop).is_some());
        assert!(parse_object("```\n{\"a\":1}\n```", stop).is_some());
    }

    #[test]
    fn parse_rejects_preface_and_truncation() {
        let stop = Some("stop");
        assert!(parse_object("Вот ответ: {\"a\":1}", stop).is_none());
        assert!(parse_object("{\"a\":1}", Some("length")).is_none());
        assert!(parse_object("{\"a\":1}", None).is_none());
        assert!(parse_object("", stop).is_none());
        assert!(parse_object("```json\n{\"a\":1}", stop).is_none());
        assert!(parse_object("```{\"a\":1}```", stop).is_none());
        assert!(parse_object("[1,2]", stop).is_none());
        assert_eq!(parse_check("", stop, &pages()), Label::Unchecked(Why::CheckerFailed));
        assert_eq!(parse_check("{\"verdict\":\"agrees\"}", Some("length"), &pages()), Label::Unchecked(Why::CheckerFailed));
        assert_eq!(parse_check("{\"verdict\":\"maybe\"}", stop, &pages()), Label::Unchecked(Why::CheckerFailed));
    }

    #[test]
    fn extract_takes_five_valid_items() {
        let stop = Some("stop");
        let mut claims = vec![
            serde_json::json!({"line": 5, "claim": "x"}),
            serde_json::json!({"line": "l", "claim": null}),
            serde_json::json!("str"),
        ];
        for i in 0..7 {
            claims.push(serde_json::json!({"line": format!("l{i}"), "claim": format!("c{i}")}));
        }
        let t = serde_json::json!({"claims": claims}).to_string();
        let items = parse_extract(&t, stop).unwrap();
        assert_eq!(items.len(), 5);
        assert_eq!(items[0], ExtractItem { line: "l0".into(), claim: "c0".into() });
        assert_eq!(items[4].line, "l4");
        assert!(parse_extract("{\"claims\": \"no\"}", stop).is_none());
        assert!(parse_extract("{}", stop).is_none());
        assert_eq!(parse_extract("{\"claims\": []}", stop), Some(vec![]));
    }

    #[test]
    fn foreign_url_or_bad_quote_is_unchecked() {
        let stop = Some("stop");
        let p = pages();
        let good = "Rust 1.85 was released with edition 2024";
        assert_eq!(
            parse_check(&reply("agrees", "https://a.example/x", good), stop, &p),
            Label::Agrees { url: "https://a.example/x".into(), quote: good.into() }
        );
        assert_eq!(
            parse_check(&reply("contradicts", "https://a.example/x", good), stop, &p),
            Label::Contradicts { url: "https://a.example/x".into(), quote: good.into() }
        );
        let no_quote = Label::Unchecked(Why::NoQuote);
        assert_eq!(parse_check(&reply("agrees", "https://evil.example/", good), stop, &p), no_quote);
        // цитата со страницы a, адрес страницы b
        assert_eq!(parse_check(&reply("agrees", "https://b.example/y", good), stop, &p), no_quote);
        assert_eq!(parse_check(&reply("agrees", "https://a.example/x", "Rust 1.85 was releas"), stop, &p), no_quote);
        assert_eq!(parse_check(&reply("agrees", "https://a.example/x", "*******************************"), stop, &p), no_quote);
        assert_eq!(parse_check("{\"verdict\":\"agrees\"}", stop, &p), no_quote);
    }

    #[test]
    fn not_found_needs_no_quote() {
        assert_eq!(parse_check("{\"verdict\":\"not_found\"}", Some("stop"), &pages()), Label::NotFound);
    }

    #[test]
    fn titles_are_verbatim() {
        assert_eq!(Label::Agrees { url: "u".into(), quote: "q".into() }.title(), "источник согласен");
        assert_eq!(Label::Contradicts { url: "u".into(), quote: "q".into() }.title(), "источник противоречит");
        assert_eq!(Label::NotFound.title(), "не нашлось");
        assert_eq!(Label::Unchecked(Why::NoQuote).title(), "не проверено: цитаты нет на странице");
        assert_eq!(Label::Unchecked(Why::CheckerFailed).title(), "не проверено: проверяющий не отработал");
        assert_eq!(Label::Unchecked(Why::SearchUnavailable).title(), "не проверено: поиск недоступен");
        assert_eq!(Label::Unchecked(Why::NotRun("лимит".into())).title(), "не проверено: лимит");
    }
}
