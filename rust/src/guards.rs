//! Охраны: секреты, номера карт (по Луну), e-mail, слова из blocklist.txt. Охрана по шаблонам, это не гарантия.
use regex::Regex;
use std::sync::OnceLock;

fn secret_res() -> &'static Vec<Regex> {
    static R: OnceLock<Vec<Regex>> = OnceLock::new();
    R.get_or_init(|| {
        [
            r"sk-[A-Za-z0-9_\-]{16,}",
            r"(?i)bearer\s+[A-Za-z0-9._\-]{20,}",
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
            r"(?i)(password|пароль|passwd)\s*[:=]",
        ]
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    })
}

fn email_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\b[\w.+-]+@[\w-]+\.[\w.-]+\b").unwrap())
}

fn card_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\b(?:\d[ -]?){13,19}\b").unwrap())
}

pub fn luhn_card(text: &str) -> bool {
    card_re().find_iter(text).any(|m| {
        let digits: Vec<u32> = m.as_str().chars().filter_map(|c| c.to_digit(10)).collect();
        if digits.len() < 13 || digits.len() > 19 {
            return false;
        }
        let sum: u32 = digits
            .iter()
            .rev()
            .enumerate()
            .map(|(i, &d)| if i % 2 == 0 { d } else if d * 2 > 9 { d * 2 - 9 } else { d * 2 })
            .sum();
        sum % 10 == 0
    })
}

/// Проверяет текст; `Err` содержит причину отказа для показа пользователю.
pub fn guard_text(text: &str, label: &str, allow_email: bool, blocklist: &[String]) -> Result<(), String> {
    if luhn_card(text) {
        return Err(format!("{}: похоже на номер банковской карты", label));
    }
    for re in secret_res() {
        if re.is_match(text) {
            return Err(format!("{}: похоже на секрет или личные данные; воркер получает только публичное. Охрана по шаблонам, это не гарантия", label));
        }
    }
    if !allow_email && email_re().is_match(text) {
        return Err(format!("{}: похоже на секрет или личные данные; воркер получает только публичное. Охрана по шаблонам, это не гарантия", label));
    }
    let low = text.to_lowercase();
    for w in blocklist {
        if !w.is_empty() && low.contains(&w.to_lowercase()) {
            return Err(format!("{}: слово из blocklist.txt", label));
        }
    }
    Ok(())
}

pub fn load_blocklist() -> Vec<String> {
    std::fs::read_to_string(crate::paths::data_dir().join("blocklist.txt"))
        .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_secrets_cards_emails() {
        assert!(guard_text("мой ключ sk-or-v1-aaaaaaaaaaaaaaaaaaaaaaaa", "вопрос", false, &[]).is_err());
        assert!(guard_text("карта 4111 1111 1111 1111", "вопрос", false, &[]).is_err());
        assert!(guard_text("a.b@example.com", "вопрос", false, &[]).is_err());
        assert!(guard_text("support@example.com", "материал", true, &[]).is_ok());
    }

    #[test]
    fn timestamp_is_not_a_card() {
        assert!(!luhn_card("reset 1700000000000"));
    }

    #[test]
    fn blocklist_words() {
        assert!(guard_text("тут секретное-слово есть", "вопрос", false, &["секретное-слово".into()]).is_err());
    }
}
