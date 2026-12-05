use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

pub const EXCERPT_LIMIT: usize = 4000;
pub const PAGES: usize = 5;

static LINK_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\]\([^()]*\)").unwrap());
static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z]{3,}|\d+").unwrap());

/// Пробельный символ как в Python `str.isspace`.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "shy" => '\u{ad}',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "minus" => '\u{2212}',
        "hellip" => '\u{2026}',
        "laquo" => '\u{ab}',
        "raquo" => '\u{bb}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "sbquo" => '\u{201a}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bdquo" => '\u{201e}',
        "prime" => '\u{2032}',
        "Prime" => '\u{2033}',
        _ => return None,
    })
}

/// Разбирает сущность в начале `s` (после `&`): возвращает символ и длину разобранного (включая `;`).
fn entity(s: &str) -> Option<(char, usize)> {
    let mut end = s.len().min(40);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let semi = s[..end].find(';')?;
    let body = &s[..semi];
    let ch = if let Some(num) = body.strip_prefix('#') {
        let (digits, radix) = match num.strip_prefix(['x', 'X']) {
            Some(h) => (h, 16),
            None => (num, 10),
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return None;
        }
        let code = u32::from_str_radix(digits, radix).unwrap_or(u32::MAX);
        if (128..=159).contains(&code) {
            return None; // cp1252: оставляем как есть
        }
        if code == 0 { '\u{fffd}' } else { char::from_u32(code).unwrap_or('\u{fffd}') }
    } else {
        named_entity(body)?
    };
    Some((ch, semi + 1))
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        match entity(rest) {
            Some((c, n)) => {
                out.push(c);
                rest = &rest[n..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

/// Выравнивание текста: семь шагов из PROTOCOL.md.
pub fn norm(s: &str) -> String {
    let s = unescape(s); // 1
    let mut t = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{ad}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' => {} // 2
            c if is_space(c) => t.push(' '), // 3
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' => t.push('\''), // 4
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' | '\u{2033}' | '\u{ab}' | '\u{bb}' => t.push('"'),
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' => t.push('-'),
            '\u{2026}' => t.push_str("..."),
            c => t.push(c),
        }
    }
    let t = LINK_TAIL.replace_all(&t, "]"); // 5
    let t: String = t.chars().filter(|c| !matches!(c, '*' | '_' | '`' | '\\' | '[' | ']')).collect(); // 6
    t.split(' ').filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ") // 7
}

pub fn quote_ok(quote: &str, excerpt: &str) -> bool {
    let q = norm(quote);
    q.replace(' ', "").chars().count() >= 20 && norm(excerpt).contains(&q)
}

pub fn words(s: &str) -> BTreeSet<String> {
    WORDS.find_iter(&norm(s).to_lowercase()).map(|m| m.as_str().to_string()).collect()
}

fn cut(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

pub fn select(claim: &str, text: &str) -> String {
    if text.chars().count() <= EXCERPT_LIMIT {
        return text.to_string();
    }
    let paras: Vec<&str> = text.split('\n').map(|p| cut(p, EXCERPT_LIMIT)).collect();
    let w = words(claim);
    let score: Vec<usize> = paras.iter().map(|p| w.intersection(&words(p)).count()).collect();
    let mut order: Vec<usize> = (0..paras.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(score[i]), i));
    let (mut chosen, mut total) = (Vec::new(), 0usize);
    for i in order {
        let add = paras[i].chars().count() + usize::from(!chosen.is_empty());
        if total + add > EXCERPT_LIMIT {
            continue;
        }
        chosen.push(i);
        total += add;
    }
    chosen.sort_unstable();
    chosen.iter().map(|&i| paras[i]).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases(raw: &str) -> Vec<Vec<String>> {
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn normalize_cases_match_measurement() {
        let all = cases(include_str!("../../tests/data/normalize-cases.json"));
        assert_eq!(all.len(), 16);
        for c in all {
            assert_eq!(norm(&c[0]), c[1], "вход: {:?}", c[0]);
        }
    }

    #[test]
    fn select_matches_measurement() {
        for c in cases(include_str!("../../tests/data/select-cases.json")) {
            assert_eq!(select(&c[0], &c[1]), c[2], "утверждение: {:?}", c[0]);
        }
    }

    #[test]
    fn quote_ok_rejects_short_and_filler() {
        let ex = "The quick brown fox jumps over the lazy dog near the river bank.";
        assert!(!quote_ok("The quick brown fox", ex)); // 19 знаков без пробелов -> 16
        assert!(!quote_ok(&"*".repeat(20), &"*".repeat(30)));
        assert!(!quote_ok(&" ".repeat(20), &" ".repeat(30)));
        assert!(quote_ok("quick brown fox jumps over", ex));
        assert!(!quote_ok("12345678901234567", "12345678901234567"));
        assert!(quote_ok("12345678901234567890", "x 12345678901234567890 y"));
        assert!(!quote_ok("1234567890123456789", "x 1234567890123456789 y"));
    }

    #[test]
    fn quote_survives_page_markup() {
        let ex = "Intro\r\nThe&nbsp;**library** supports [async runtime](https://x) and «безопасные» потоки\r\nend";
        assert!(quote_ok("The library supports async runtime and \"безопасные\" потоки", ex));
    }

    #[test]
    fn select_cuts_cyrillic_on_char_boundary() {
        let text = "я".repeat(5000);
        let out = select("python", &text);
        assert_eq!(out.chars().count(), 4000);
    }

    #[test]
    fn unknown_entities_stay_as_is() {
        assert_eq!(norm("a &amp b"), "a &amp b");
        assert_eq!(norm("a &#150; b"), "a &#150; b");
        assert_eq!(norm("a &amp; b"), "a & b");
    }

    #[test]
    fn ampersand_before_cyrillic_does_not_panic() {
        let t = "Ivan & привет мир и ещё много слов тут и там";
        assert_eq!(norm(t), t);
        assert!(quote_ok("привет мир и ещё много слов", t));
        let long = format!("{}\n{}", t.repeat(120), "& привет мир и ещё много слов тут");
        assert!(select("ivan", &long).chars().count() <= EXCERPT_LIMIT);
    }

    #[test]
    fn entity_window_is_forty_bytes() {
        let at39 = format!("a &#{}65; b", "0".repeat(36)); // ';' на байте 39 после '&'
        assert_eq!(norm(&at39), "a A b");
        let at40 = format!("a &#{}65; b", "0".repeat(37)); // ';' на байте 40: вне окна
        assert_eq!(norm(&at40), at40);
    }
}
