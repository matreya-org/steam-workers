//! Всё, что программа знает о своём старом имени Steam Workers: перенос папки данных `~/.steam-workers`
//! в `~/.cosmo-coder` и записей системного хранилища ключей со службы `steam-workers` на `cosmo-coder`.
//! Остальной код пользуется только новыми именами (дизайн: research/cosmo-coder-review/RENAME-DESIGN.md).
use fs2::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

pub const NEW_DIR: &str = ".cosmo-coder";
pub const OLD_DIR: &str = ".steam-workers";
pub const NEW_SERVICE: &str = "cosmo-coder";
pub const OLD_SERVICE: &str = "steam-workers";
const NEW_ENV: &str = "COSMOCODER_";
const OLD_ENV: &str = "STEAMWORKERS_";
/// Пометки прежней версии в заметках нейросети и в её `.gitconfig`.
pub const OLD_NOTES: (&str, &str) = ("<!-- steam-workers git -->", "<!-- /steam-workers git -->");
pub const OLD_IDENTITY_MARK: &str = "# steam-workers\n";
/// Папка плагина-фильтра OpenCode у прежней версии (рядом с opencode.json).
pub const OLD_ALLOWLIST_DIR: &str = "steamworkers-free-allowlist";
/// Учётные записи хранилища ключей, которые переносятся.
const ACCOUNTS: [&str; 2] = ["openrouter", "search"];
/// Отметка в папке данных: записи хранилища уже перенесены, само хранилище больше не открывается ради переноса.
const KEYRING_DONE: &str = ".keyring-migrated";
const LOG: &str = "migrate.log";

/// Значение переменной: новое имя главнее старого, пустые значения не считаются.
pub fn pick(new: Option<String>, old: Option<String>) -> Option<String> {
    new.filter(|v| !v.is_empty()).or_else(|| old.filter(|v| !v.is_empty()))
}

/// `COSMOCODER_<name>`, иначе `STEAMWORKERS_<name>`.
pub fn env(name: &str) -> Option<String> {
    pick(std::env::var(format!("{NEW_ENV}{name}")).ok(), std::env::var(format!("{OLD_ENV}{name}")).ok())
}

fn home() -> Option<PathBuf> {
    directories::UserDirs::new().map(|u| u.home_dir().to_path_buf())
}

/// Папка данных прежней версии (может не существовать).
pub fn old_data_dir() -> Option<PathBuf> {
    home().map(|h| h.join(OLD_DIR))
}

/// Папка данных по умолчанию без переноса: переменная, иначе `~/.cosmo-coder`, без домашней папки — относительный путь.
pub fn default_data_dir() -> PathBuf {
    if let Some(p) = env("HOME") {
        return PathBuf::from(p);
    }
    home().map(|h| h.join(NEW_DIR)).unwrap_or_else(|| PathBuf::from(NEW_DIR))
}

#[derive(Debug, PartialEq)]
pub enum DirMove {
    Moved,
    AlreadyNew,
    BothExist,
    NothingToMove,
    Failed(String),
}

/// Переименовывает старую папку в новую, если новой ещё нет. Ничего не копирует и не удаляет.
pub fn migrate_dir(old: &Path, new: &Path) -> DirMove {
    // symlink_metadata: ссылка на месте папки тоже считается существующей и не переименовывается вслепую
    let exists = |p: &Path| std::fs::symlink_metadata(p).is_ok();
    match (exists(old), exists(new)) {
        (false, true) => DirMove::AlreadyNew,
        (false, false) => DirMove::NothingToMove,
        (true, true) => DirMove::BothExist,
        (true, false) => match std::fs::rename(old, new) {
            Ok(()) => DirMove::Moved,
            // одновременный запуск успел перенести папку раньше
            Err(_) if !exists(old) && exists(new) => DirMove::AlreadyNew,
            Err(e) => DirMove::Failed(e.to_string()),
        },
    }
}

/// В истории публикаций (`published.json`: полный путь папки → куда отправлялась) меняет начало путей со старой
/// папки данных на новую. Остальные записи и файл без таких путей не трогает.
pub fn rewrite_published(file: &Path, old: &Path, new: &Path) -> std::io::Result<()> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text) else { return Ok(()) };
    let mut changed = false;
    let moved: serde_json::Map<String, serde_json::Value> = map
        .into_iter()
        .map(|(k, v)| match Path::new(&k).strip_prefix(old) {
            Ok(rest) => {
                changed = true;
                (new.join(rest).display().to_string(), v)
            }
            Err(_) => (k, v),
        })
        .collect();
    if changed {
        std::fs::write(file, serde_json::Value::Object(moved).to_string())?;
    }
    Ok(())
}

/// Системное хранилище ключей, сведённое к трём действиям (в тестах — память).
pub trait SecretStore {
    /// `Ok(None)` — записи нет; `Err` — хранилище не ответило (заперто, нет Secret Service): это не «пусто».
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String>;
    fn set(&self, service: &str, account: &str, value: &str) -> bool;
    fn delete(&self, service: &str, account: &str) -> bool;
}

#[derive(Debug, PartialEq)]
pub enum KeyMove {
    Nothing,
    Moved,
    KeepOld,
}

/// Переносит одну учётную запись со старой службы на новую. Новая версия в старую службу не пишет никогда, поэтому
/// если старая запись есть и отличается от новой, её записала старая версия позже (после отката) — она и побеждает.
/// Старая удаляется только после того, как новая записана и прочитана обратно. Вторая часть — строка для журнала.
pub fn migrate_entry(store: &impl SecretStore, account: &str) -> (KeyMove, Option<String>) {
    let unread = |e: String| (KeyMove::Nothing, Some(format!("{account}: хранилище не ответило ({e}), перенос при следующем запуске")));
    let old = match store.get(OLD_SERVICE, account) {
        Ok(Some(v)) => v,
        Ok(None) => return (KeyMove::Nothing, None),
        Err(e) => return unread(e),
    };
    let same = |v: Result<Option<String>, String>| v.ok().flatten().as_deref() == Some(old.as_str());
    if !same(store.get(NEW_SERVICE, account)) {
        let saved = store.set(NEW_SERVICE, account, &old) && same(store.get(NEW_SERVICE, account));
        if !saved {
            return (KeyMove::KeepOld, Some(format!("{account}: новая запись хранилища не сохранилась, ключ пока читается из старой")));
        }
    }
    if store.delete(OLD_SERVICE, account) {
        (KeyMove::Moved, None)
    } else {
        (KeyMove::Moved, Some(format!("{account}: старую запись хранилища удалить не удалось, повтор при следующем запуске")))
    }
}

/// Учётные записи, перенос которых в этом запуске не удался: их ключ пока читается из старой службы.
static KEEP_OLD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Служба хранилища, из которой читать учётную запись в этом запуске.
pub fn keyring_service(account: &str) -> &'static str {
    if KEEP_OLD.lock().map(|k| k.iter().any(|a| a == account)).unwrap_or(false) { OLD_SERVICE } else { NEW_SERVICE }
}

/// После сохранения ключа заново: старая запись больше не нужна и не должна перебивать новый ключ.
pub fn drop_old(account: &str) {
    if let Ok(mut k) = KEEP_OLD.lock() {
        k.retain(|a| a != account);
    }
    #[cfg(not(target_os = "android"))]
    if env("KEYSTORE").as_deref() != Some("file") {
        let _ = SystemStore.delete(OLD_SERVICE, account);
    }
}

#[cfg(not(target_os = "android"))]
pub struct SystemStore;

#[cfg(not(target_os = "android"))]
impl SecretStore for SystemStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        match keyring::Entry::new(service, account).and_then(|e| e.get_password()) {
            Ok(p) => Ok(Some(p).filter(|p| !p.trim().is_empty())),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&self, service: &str, account: &str, value: &str) -> bool {
        keyring::Entry::new(service, account).and_then(|e| e.set_password(value)).is_ok()
    }
    fn delete(&self, service: &str, account: &str) -> bool {
        match keyring::Entry::new(service, account).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => true,
            Err(_) => false,
        }
    }
}

/// Кто запустил программу: человек (окно и обычные команды) или нейросеть (помощник git, `facts`, `publish`).
/// Из процессов нейросети системное хранилище не открывается.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Full,
    DirOnly,
}

static ONCE: Once = Once::new();

/// Один раз за процесс: выбрать папку данных (и перенести её), затем — в режиме `Full` — записи хранилища.
/// Никогда не падает: что не получилось, записывается в `migrate.log` в папке данных.
pub fn migrate_once(mode: Mode) {
    ONCE.call_once(|| run(mode));
}

fn run(mode: Mode) {
    let mut log = Vec::new();
    let dir = choose_dir(mode, &mut log);
    crate::paths::set_data_dir(dir.clone());
    #[cfg(not(target_os = "android"))]
    if mode == Mode::Full && env("KEYSTORE").as_deref() != Some("file") && !dir.join(KEYRING_DONE).exists() {
        let mut clean = true;
        for account in ACCOUNTS {
            let (result, note) = migrate_entry(&SystemStore, account);
            if let Some(n) = note {
                log.push(n);
                clean = false;
            }
            if result == KeyMove::KeepOld
                && let Ok(mut k) = KEEP_OLD.lock()
            {
                k.push(account.to_string());
            }
        }
        if clean && std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(dir.join(KEYRING_DONE), "1\n");
        }
    }
    #[cfg(target_os = "android")]
    let _ = mode;
    write_log(&dir, &log);
}

/// Папка данных этого запуска. Переменная окружения — выбор человека, тогда ничего не переносится.
/// Процессы нейросети (`DirOnly`) папку не переносят: берут новую, а пока её нет — старую.
fn choose_dir(mode: Mode, log: &mut Vec<String>) -> PathBuf {
    if env("HOME").is_some() {
        return default_data_dir();
    }
    let Some(home) = home() else { return PathBuf::from(NEW_DIR) };
    let (old, new) = (home.join(OLD_DIR), home.join(NEW_DIR));
    if mode == Mode::DirOnly {
        return if !new.exists() && old.exists() { old } else { new };
    }
    let moved = match open_in_use(&old) {
        // старой папки нет (или её уже перенёс соседний запуск) — блокировать нечего
        Err(_) => migrate_dir(&old, &new),
        Ok(lock) => {
            if lock.try_lock_exclusive().is_err() {
                return stay_on_old(&old, &new, log, "её занимает запущенная программа");
            }
            // Windows не переименует папку с открытым файлом внутри; на Unix блокировка держится до конца переименования
            #[cfg(windows)]
            drop(lock);
            let r = migrate_dir(&old, &new);
            #[cfg(not(windows))]
            drop(lock);
            r
        }
    };
    if matches!(moved, DirMove::Moved | DirMove::BothExist) {
        // отметка приехала вместе со старой папкой (откат и вход старой версией) — ключ надо сверить заново
        let _ = std::fs::remove_file(new.join(KEYRING_DONE));
    }
    if moved == DirMove::Moved {
        let _ = std::fs::remove_file(new.join(IN_USE));
    }
    match moved {
        DirMove::Moved => {
            // пути в истории записаны канонически (без ссылок), поэтому и сравниваются с канонической папкой
            let new_real = new.canonicalize().unwrap_or_else(|_| new.clone());
            let old_real = new_real.with_file_name(OLD_DIR);
            if let Err(e) = rewrite_published(&new.join("published.json"), &old_real, &new_real) {
                log.push(format!("история публикаций не обновлена: {e}"));
            }
            log.push(format!("папка данных перенесена: {} → {}", old.display(), new.display()));
            new
        }
        DirMove::Failed(e) => stay_on_old(&old, &new, log, &e),
        DirMove::AlreadyNew | DirMove::BothExist | DirMove::NothingToMove => new,
    }
}

/// Файл-замок в старой папке: запуск, оставшийся на ней, держит его общей блокировкой до выхода,
/// а перенос берёт исключительную и без ожидания — пока кто-то работает со старой папкой, она не переезжает.
const IN_USE: &str = ".in-use";
static HOLD: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

fn open_in_use(dir: &Path) -> std::io::Result<std::fs::File> {
    // родительскую папку не создаёт: если старой папки уже нет, открыть не получится
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(IN_USE))
}

/// Этот запуск работает со старой папкой и держит её от переезда. Если соседний запуск её уже перенёс — новая.
fn stay_on_old(old: &Path, new: &Path, log: &mut Vec<String>, why: &str) -> PathBuf {
    let Ok(lock) = open_in_use(old) else { return new.to_path_buf() };
    // ждём, пока соседний перенос закончит переименование, и смотрим, осталась ли старая папка
    if lock.lock_shared().is_err() || !old.is_dir() {
        return new.to_path_buf();
    }
    let _ = HOLD.set(lock);
    log.push(format!("папку данных перенести не удалось ({why}); в этот раз используется {}", old.display()));
    old.to_path_buf()
}

fn write_log(dir: &Path, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let text: String = lines.iter().map(|l| format!("{stamp} {l}\n")).collect();
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(LOG)).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn s(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    #[test]
    fn pick_prefers_new() {
        assert_eq!(pick(s("new"), s("old")), s("new"));
    }

    #[test]
    fn pick_falls_back_to_old() {
        assert_eq!(pick(None, s("old")), s("old"));
    }

    #[test]
    fn pick_skips_empty() {
        assert_eq!(pick(s(""), s("old")), s("old"));
        assert_eq!(pick(s(""), s("")), None);
    }

    fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join(OLD_DIR), t.path().join(NEW_DIR));
        (t, old, new)
    }

    #[test]
    fn migrate_dir_moves_old_when_new_missing() {
        let (_t, old, new) = dirs();
        std::fs::create_dir_all(old.join("agent")).unwrap();
        std::fs::write(old.join("state.json"), "{}").unwrap();
        assert_eq!(migrate_dir(&old, &new), DirMove::Moved);
        assert!(!old.exists());
        assert_eq!(std::fs::read_to_string(new.join("state.json")).unwrap(), "{}");
        assert!(new.join("agent").is_dir());
    }

    #[test]
    fn migrate_dir_both_exist_touches_nothing() {
        let (_t, old, new) = dirs();
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("state.json"), "old").unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("state.json"), "new").unwrap();
        assert_eq!(migrate_dir(&old, &new), DirMove::BothExist);
        assert_eq!(std::fs::read_to_string(old.join("state.json")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(new.join("state.json")).unwrap(), "new");
    }

    #[test]
    fn migrate_dir_nothing_when_no_old() {
        let (_t, old, new) = dirs();
        assert_eq!(migrate_dir(&old, &new), DirMove::NothingToMove);
        assert!(!new.exists(), "новую папку перенос не создаёт");
    }

    #[test]
    fn migrate_dir_is_idempotent() {
        let (_t, old, new) = dirs();
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(migrate_dir(&old, &new), DirMove::Moved);
        assert_eq!(migrate_dir(&old, &new), DirMove::AlreadyNew);
        assert!(new.is_dir() && !old.exists());
    }

    #[test]
    fn failed_move_reports_and_creates_no_new() {
        let (t, old, _) = dirs();
        std::fs::create_dir_all(&old).unwrap();
        // новая папка внутри несуществующего родителя: переименование не может получиться
        let new = t.path().join("missing").join(NEW_DIR);
        assert!(matches!(migrate_dir(&old, &new), DirMove::Failed(_)));
        assert!(old.is_dir());
        assert!(!new.exists());
    }

    #[test]
    fn rewrite_published_replaces_prefix_only() {
        let (t, old, new) = dirs();
        let file = t.path().join("published.json");
        let inside = old.join("agent").join("sandbox").join("site");
        let lookalike = t.path().join(format!("{OLD_DIR}-other")).join("x");
        let outside = t.path().join("elsewhere");
        let v = serde_json::json!({
            inside.display().to_string(): ["github:me/site"],
            lookalike.display().to_string(): ["github:me/x"],
            outside.display().to_string(): ["gitlab:me/e"],
        });
        std::fs::write(&file, v.to_string()).unwrap();
        rewrite_published(&file, &old, &new).unwrap();
        let got: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let moved = new.join("agent").join("sandbox").join("site").display().to_string();
        assert_eq!(got[&moved], serde_json::json!(["github:me/site"]));
        assert!(got.get(inside.display().to_string()).is_none());
        assert_eq!(got[lookalike.display().to_string()], serde_json::json!(["github:me/x"]));
        assert_eq!(got[outside.display().to_string()], serde_json::json!(["gitlab:me/e"]));
    }

    #[test]
    fn rewrite_published_without_file_is_ok() {
        let (t, old, new) = dirs();
        rewrite_published(&t.path().join("published.json"), &old, &new).unwrap();
        assert!(!t.path().join("published.json").exists());
    }

    /// Хранилище в памяти: можно заставить запись или удаление не сработать, или «прочитать обратно» другое.
    #[derive(Default)]
    struct MemStore {
        items: RefCell<HashMap<(String, String), String>>,
        fail_set: bool,
        garble_set: bool,
        fail_delete: bool,
        fail_get: bool,
    }

    impl MemStore {
        fn with(items: &[(&str, &str, &str)]) -> Self {
            let m = MemStore::default();
            for (svc, acc, v) in items {
                m.items.borrow_mut().insert((svc.to_string(), acc.to_string()), v.to_string());
            }
            m
        }
        fn has(&self, svc: &str, acc: &str) -> Option<String> {
            self.items.borrow().get(&(svc.to_string(), acc.to_string())).cloned()
        }
    }

    impl SecretStore for MemStore {
        fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
            if self.fail_get {
                return Err("заперто".into());
            }
            Ok(self.has(service, account))
        }
        fn set(&self, service: &str, account: &str, value: &str) -> bool {
            if self.fail_set {
                return false;
            }
            let v = if self.garble_set { format!("{value}x") } else { value.to_string() };
            self.items.borrow_mut().insert((service.to_string(), account.to_string()), v);
            true
        }
        fn delete(&self, service: &str, account: &str) -> bool {
            if self.fail_delete {
                return false;
            }
            self.items.borrow_mut().remove(&(service.to_string(), account.to_string()));
            true
        }
    }

    #[test]
    fn keyring_unreadable_store_is_reported_not_treated_as_empty() {
        // хранилище недоступно (нет Secret Service, заперто): это не «записи нет», отметку «перенесено» ставить нельзя
        let m = MemStore { fail_get: true, ..MemStore::with(&[(OLD_SERVICE, "openrouter", "k1")]) };
        let (_, note) = migrate_entry(&m, "openrouter");
        assert!(note.is_some());
        assert_eq!(m.has(OLD_SERVICE, "openrouter"), s("k1"), "старая запись цела");
    }

    #[test]
    fn keyring_nothing_when_no_old() {
        let m = MemStore::with(&[(NEW_SERVICE, "openrouter", "k1")]);
        assert_eq!(migrate_entry(&m, "openrouter"), (KeyMove::Nothing, None));
        assert_eq!(m.has(NEW_SERVICE, "openrouter"), s("k1"));
    }

    #[test]
    fn keyring_moves_old_to_new() {
        let m = MemStore::with(&[(OLD_SERVICE, "openrouter", "k1")]);
        assert_eq!(migrate_entry(&m, "openrouter"), (KeyMove::Moved, None));
        assert_eq!(m.has(NEW_SERVICE, "openrouter"), s("k1"));
        assert_eq!(m.has(OLD_SERVICE, "openrouter"), None);
    }

    #[test]
    fn keyring_deletes_old_when_equal() {
        let m = MemStore::with(&[(OLD_SERVICE, "search", "k1"), (NEW_SERVICE, "search", "k1")]);
        assert_eq!(migrate_entry(&m, "search"), (KeyMove::Moved, None));
        assert_eq!(m.has(NEW_SERVICE, "search"), s("k1"));
        assert_eq!(m.has(OLD_SERVICE, "search"), None);
    }

    #[test]
    fn keyring_old_wins_when_different() {
        let m = MemStore::with(&[(OLD_SERVICE, "openrouter", "k2-after-rollback"), (NEW_SERVICE, "openrouter", "k1")]);
        assert_eq!(migrate_entry(&m, "openrouter"), (KeyMove::Moved, None));
        assert_eq!(m.has(NEW_SERVICE, "openrouter"), s("k2-after-rollback"));
        assert_eq!(m.has(OLD_SERVICE, "openrouter"), None);
    }

    #[test]
    fn keyring_keeps_old_when_write_fails() {
        let m = MemStore { fail_set: true, ..MemStore::with(&[(OLD_SERVICE, "openrouter", "k1")]) };
        let (r, note) = migrate_entry(&m, "openrouter");
        assert_eq!(r, KeyMove::KeepOld);
        assert!(note.is_some());
        assert_eq!(m.has(OLD_SERVICE, "openrouter"), s("k1"));
    }

    #[test]
    fn keyring_keeps_old_when_readback_differs() {
        let m = MemStore { garble_set: true, ..MemStore::with(&[(OLD_SERVICE, "openrouter", "k1")]) };
        assert_eq!(migrate_entry(&m, "openrouter").0, KeyMove::KeepOld);
        assert_eq!(m.has(OLD_SERVICE, "openrouter"), s("k1"));
    }

    #[test]
    fn keyring_delete_failure_is_logged_and_moved() {
        let m = MemStore { fail_delete: true, ..MemStore::with(&[(OLD_SERVICE, "openrouter", "k1")]) };
        let (r, note) = migrate_entry(&m, "openrouter");
        assert_eq!(r, KeyMove::Moved);
        assert!(note.is_some());
        assert_eq!(m.has(NEW_SERVICE, "openrouter"), s("k1"));
    }
}
