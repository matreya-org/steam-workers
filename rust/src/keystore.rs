//! Хранилище ключа OpenRouter: системное (Связка ключей macOS, Диспетчер учётных данных Windows, Secret Service) с запасным файлом.
//! Служба `cosmo-coder`, учётные записи `openrouter` и `search`; записи прежней службы `steam-workers` переносит `legacy`.
use crate::facts::env::SearchService;
use crate::paths;

use crate::legacy;
const ACCOUNT: &str = "openrouter";
const SEARCH_ACCOUNT: &str = "search";

fn file_only() -> bool {
    legacy::env("KEYSTORE").as_deref() == Some("file")
}

pub fn get_key() -> Option<String> {
    #[cfg(not(target_os = "android"))]
    if !file_only() {
        if let Ok(e) = keyring::Entry::new(legacy::keyring_service(ACCOUNT), ACCOUNT) {
            if let Ok(p) = e.get_password() {
                if !p.trim().is_empty() {
                    return Some(p.trim().to_string());
                }
            }
        }
    }
    std::fs::read_to_string(paths::key_file()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Файл с секретом: закрыт от других пользователей с самого создания.
pub fn write_private(file: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        let f = options.open(file)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?; // файл мог остаться с прежней версии
        return (&f).write_all(text.as_bytes());
    }
    #[cfg(not(unix))]
    options.open(file)?.write_all(text.as_bytes())
}

/// Сохраняет ключ в первое сработавшее хранилище и возвращает его описание для пользователя.
pub fn set_key(key: &str) -> anyhow::Result<String> {
    #[cfg(not(target_os = "android"))]
    if !file_only() {
        if let Ok(e) = keyring::Entry::new(legacy::NEW_SERVICE, ACCOUNT) {
            if e.set_password(key).is_ok() && e.get_password().map(|p| p == key).unwrap_or(false) {
                legacy::drop_old(ACCOUNT);
                return Ok("системное хранилище".to_string());
            }
        }
    }
    paths::ensure()?;
    let f = paths::key_file();
    write_private(&f, key)?;
    legacy::drop_old(ACCOUNT); // иначе старая запись хранилища перебивала бы файл
    Ok(format!("файл {} (слабее системного хранилища)", f.display()))
}

/// Ключ поиска (Parallel или Exa): то же хранилище, учётная запись `search`, запасной файл `search-key`.
/// В обоих местах JSON `{"service":"parallel"|"exa","key":"…"}`.
pub fn get_search_key() -> Option<(SearchService, String)> {
    #[cfg(not(target_os = "android"))]
    if !file_only() {
        if let Ok(e) = keyring::Entry::new(legacy::keyring_service(SEARCH_ACCOUNT), SEARCH_ACCOUNT) {
            if let Some(found) = e.get_password().ok().and_then(|p| parse_search(&p)) {
                return Some(found);
            }
        }
    }
    read_search_file(&paths::data_dir().join("search-key"))
}

/// Сохраняет ключ поиска так, чтобы действовала ровно одна копия: при записи в системное хранилище старый файл
/// удаляется, при записи в файл удаляется запись хранилища. В конце ключ читается обратно.
pub fn set_search_key(service: SearchService, key: &str) -> anyhow::Result<()> {
    let text = search_json(service, key)?;
    let saved = search_to_keyring(&text)?;
    legacy::drop_old(SEARCH_ACCOUNT);
    if !saved {
        paths::ensure()?;
        write_search_file(&paths::data_dir().join("search-key"), service, key)?;
    }
    if get_search_key() != Some((service, strip_key(key))) {
        anyhow::bail!("Ключ поиска не сохранился: старый ключ мешает. Перезапустите Cosmo Coder и сохраните ещё раз.");
    }
    Ok(())
}

/// `true` — ключ записан в системное хранилище и прочитан обратно (старый файл тогда удалён).
/// Иначе запись хранилища удаляется: старая копия там перебивала бы файл.
fn search_to_keyring(text: &str) -> anyhow::Result<bool> {
    #[cfg(not(target_os = "android"))]
    if !file_only() {
        if let Ok(e) = keyring::Entry::new(legacy::NEW_SERVICE, SEARCH_ACCOUNT) {
            if e.set_password(text).is_ok() && e.get_password().map(|p| p == text).unwrap_or(false) {
                drop_search_file(&paths::data_dir())?;
                return Ok(true);
            }
            // нет записи — не ошибка
            let _ = e.delete_credential();
        }
    }
    let _ = text;
    Ok(false)
}

/// Убирает запасной файл ключа поиска; файла нет — не ошибка.
fn drop_search_file(data_dir: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(data_dir.join("search-key")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SearchKey {
    service: SearchService,
    key: String,
}

fn search_json(service: SearchService, key: &str) -> anyhow::Result<String> {
    let key = strip_key(key);
    if key.is_empty() {
        anyhow::bail!("Вставьте ключ поиска в поле и нажмите кнопку ещё раз.");
    }
    Ok(serde_json::to_string(&SearchKey { service, key })?)
}

fn parse_search(text: &str) -> Option<(SearchService, String)> {
    let s: SearchKey = serde_json::from_str(text.trim()).ok()?;
    let key = strip_key(&s.key);
    (!key.is_empty()).then_some((s.service, key))
}

fn read_search_file(file: &std::path::Path) -> Option<(SearchService, String)> {
    parse_search(&std::fs::read_to_string(file).ok()?)
}

fn write_search_file(file: &std::path::Path, service: SearchService, key: &str) -> anyhow::Result<()> {
    Ok(write_private(file, &search_json(service, key)?)?)
}

/// Пробелы по краям и внутри и обрамляющие кавычки — следы копирования, в ключе их не бывает.
fn strip_key(raw: &str) -> String {
    raw.trim().trim_matches(|c| "\"'«»`".contains(c)).chars().filter(|c| !c.is_whitespace()).collect()
}

/// Ключ OpenRouter: начинается с `sk-or-v1-`; пробелы и кавычки убираются.
pub fn clean_key(raw: &str) -> Result<String, String> {
    let k = strip_key(raw);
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

    #[test]
    fn search_key_roundtrip_in_file_store() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("search-key");
        assert_eq!(read_search_file(&f), None);
        write_search_file(&f, SearchService::Exa, "  \"abc-123-def\"\n").unwrap();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(saved, serde_json::json!({"service": "exa", "key": "abc-123-def"}));
        assert_eq!(read_search_file(&f), Some((SearchService::Exa, "abc-123-def".to_string())));
        write_search_file(&f, SearchService::Parallel, "par key 9").unwrap();
        assert_eq!(read_search_file(&f), Some((SearchService::Parallel, "parkey9".to_string())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(write_search_file(&f, SearchService::Exa, "  ").is_err());
        std::fs::write(&f, "{\"service\":\"google\",\"key\":\"x\"}").unwrap();
        assert_eq!(read_search_file(&f), None);
        std::fs::write(&f, "{\"service\":\"exa\",\"key\":\"\"}").unwrap();
        assert_eq!(read_search_file(&f), None);
    }

    #[test]
    fn drop_search_file_removes_old_copy() {
        let d = tempfile::tempdir().unwrap();
        write_search_file(&d.path().join("search-key"), SearchService::Exa, "old").unwrap();
        drop_search_file(d.path()).unwrap();
        assert!(!d.path().join("search-key").exists());
        drop_search_file(d.path()).unwrap();
    }

    #[test]
    fn empty_search_key_is_refused() {
        assert!(search_json(SearchService::Parallel, "  «» ").is_err());
    }
}
