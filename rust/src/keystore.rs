//! Хранилище ключа OpenRouter: системное (Связка ключей macOS, Диспетчер учётных данных Windows, Secret Service) с запасным файлом.
//! Имена совпадают с версией на Python (служба `steam-workers`, учётная запись `openrouter`), поэтому ключ, сохранённый там, читается здесь.
use crate::paths;

const SERVICE: &str = "steam-workers";
const ACCOUNT: &str = "openrouter";

fn file_only() -> bool {
    std::env::var("STEAMWORKERS_KEYSTORE").map(|v| v == "file").unwrap_or(false)
}

pub fn get_key() -> Option<String> {
    #[cfg(not(target_os = "android"))]
    if !file_only() {
        if let Ok(e) = keyring::Entry::new(SERVICE, ACCOUNT) {
            if let Ok(p) = e.get_password() {
                if !p.trim().is_empty() {
                    return Some(p.trim().to_string());
                }
            }
        }
    }
    std::fs::read_to_string(paths::key_file()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Сохраняет ключ в первое сработавшее хранилище и возвращает его описание для пользователя.
pub fn set_key(key: &str) -> anyhow::Result<String> {
    #[cfg(not(target_os = "android"))]
    if !file_only() {
        if let Ok(e) = keyring::Entry::new(SERVICE, ACCOUNT) {
            if e.set_password(key).is_ok() && e.get_password().map(|p| p == key).unwrap_or(false) {
                return Ok("системное хранилище".to_string());
            }
        }
    }
    paths::ensure()?;
    let f = paths::key_file();
    std::fs::write(&f, key)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600));
    }
    Ok(format!("файл {} (слабее системного хранилища)", f.display()))
}

pub fn delete_key() {
    #[cfg(not(target_os = "android"))]
    if !file_only() {
        if let Ok(e) = keyring::Entry::new(SERVICE, ACCOUNT) {
            let _ = e.delete_credential();
        }
    }
    let _ = std::fs::remove_file(paths::key_file());
}

/// Ключ OpenRouter: начинается с `sk-or-v1-`; пробелы и кавычки убираются.
pub fn clean_key(raw: &str) -> Result<String, String> {
    let k: String = raw.trim().trim_matches(|c| "\"'«»`".contains(c)).chars().filter(|c| !c.is_whitespace()).collect();
    if k.is_empty() {
        return Err("Вставьте ключ в поле и нажмите кнопку ещё раз.".into());
    }
    if k.starts_with("sk-") && !k.starts_with("sk-or-") {
        return Err("Это ключ другого сервиса. Нужен ключ с сайта OpenRouter: он начинается с sk-or-v1-.".into());
    }
    if !k.starts_with("sk-or-v1-") {
        return Err("Это не похоже на ключ OpenRouter. Он начинается с sk-or-v1-: скопируйте его целиком.".into());
    }
    if k.len() < 60 {
        return Err("Ключ скопирован не целиком: он заметно длиннее. Скопируйте его ещё раз.".into());
    }
    Ok(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_key_rules() {
        let good = format!("sk-or-v1-{}", "a".repeat(64));
        assert_eq!(clean_key(&format!("  \"{}\"\n", good)).unwrap(), good);
        assert!(clean_key("sk-proj-abc").unwrap_err().contains("другого сервиса"));
        assert!(clean_key("sk-or-v1-abc").unwrap_err().contains("не целиком"));
        assert!(clean_key("").is_err());
    }
}
