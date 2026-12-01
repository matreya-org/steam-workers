//! Фабрика воркеров: имя, роль и папка материалов; воркер становится MCP-инструментом `ask_<имя>` в подключённых программах.
//! Реестр: `<данные>/workers/<имя>/worker.json` (тот же формат, что у версии на Python).
use crate::errors::refused;
use crate::{guards, paths};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

pub const ROLES: &[(&str, &str, &str)] = &[
    ("reader", "Читатель: отвечает только по материалам", "Answer strictly from the provided materials. If they do not contain the answer, say so. Point out contradictions between documents instead of smoothing them over."),
    ("critic", "Критик: ищет ошибки и слабые места", "Act as an adversarial reviewer. List errors, unstated assumptions and weak points, each with evidence from the provided materials. Do not praise."),
    ("compare", "Сравнение вариантов", "Compare the options in the question: criteria, evidence from the materials, unknowns. Give no recommendation that the evidence does not support."),
];
pub const TARGETS: &[(&str, &str)] = &[("opencode", "OpenCode (лаунчер)"), ("claude", "Claude Code + EGM (лаунчер)"), ("antigravity", "Antigravity (ваша IDE)")];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Worker {
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub created: String,
}

fn name_ok(n: &str) -> bool {
    Regex::new(r"^[a-z0-9][a-z0-9-]{1,30}$").unwrap().is_match(n)
}

pub fn server_name(name: &str) -> String {
    format!("worker-{}", name)
}

pub fn worker_file(name: &str) -> PathBuf {
    paths::workers_dir().join(name).join("worker.json")
}

pub fn materials_dir(name: &str) -> PathBuf {
    paths::public_dir().join(name)
}

pub fn load(name: &str) -> anyhow::Result<Worker> {
    if !name_ok(name) {
        return refused("недопустимое имя воркера");
    }
    let t = std::fs::read_to_string(worker_file(name)).map_err(|_| crate::errors::SwError::Refused(format!("воркер {} не найден", name)))?;
    Ok(serde_json::from_str(&t)?)
}

pub fn list_workers() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(paths::workers_dir())
        .map(|d| d.filter_map(|e| e.ok()).filter(|e| e.path().join("worker.json").is_file()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

pub fn material_files(name: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(materials_dir(name))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().map(|x| matches!(x.to_string_lossy().to_lowercase().as_str(), "md" | "txt")).unwrap_or(false))
                .map(|p| p.display().to_string())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

pub async fn ask_worker(name: &str, question: &str, cross: bool) -> anyhow::Result<(PathBuf, bool)> {
    let w = load(name)?;
    let ctx = crate::research::Ctx::from_env()?;
    crate::research::ask(&ctx, question, &material_files(name), cross, Some(name), Some(&w.role)).await
}

// ---------- как программа запускает сама себя ----------
/// Консольная программа, которая умеет говорить по stdio: у оконной (двойной щелчок) её либо нет, либо она скрыта.
pub fn console_exe() -> std::path::PathBuf {
    let me = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("steam-workers"));
    let stem = me.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if stem == "steam-workers" {
        return me;
    }
    let ext = me.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let sib = me.with_file_name(format!("steam-workers{}", ext));
    if sib.is_file() { sib } else { me }
}

pub fn mcp_command(name: &str) -> Vec<String> {
    vec![console_exe().display().to_string(), "mcp".into(), name.into()]
}

/// Процесс воркера получает настоящую домашнюю папку (читать ключ); агент программы для кода её не получает.
pub fn mcp_env() -> Map<String, Value> {
    let mut m = Map::new();
    let home = directories::UserDirs::new().map(|u| u.home_dir().display().to_string()).unwrap_or_default();
    m.insert("HOME".into(), json!(home));
    m.insert("USERPROFILE".into(), json!(home));
    m.insert("STEAMWORKERS_HOME".into(), json!(paths::data_dir().display().to_string()));
    for k in ["SystemRoot", "TEMP", "TMP", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "PATH", "LANG", "STEAMWORKERS_KEYSTORE"] {
        if let Ok(v) = std::env::var(k) {
            if !v.is_empty() {
                m.insert(k.into(), json!(v));
            }
        }
    }
    m
}

pub fn opencode_servers() -> Map<String, Value> {
    let mut out = Map::new();
    for n in list_workers() {
        if let Ok(w) = load(&n) {
            if w.targets.iter().any(|t| t == "opencode") {
                out.insert(server_name(&n), json!({"type": "local", "command": mcp_command(&n), "environment": mcp_env()}));
            }
        }
    }
    out
}

pub fn claude_config() -> Value {
    let mut out = Map::new();
    for n in list_workers() {
        if let Ok(w) = load(&n) {
            if w.targets.iter().any(|t| t == "claude") {
                let c = mcp_command(&n);
                out.insert(server_name(&n), json!({"command": c[0], "args": &c[1..], "env": mcp_env()}));
            }
        }
    }
    json!({"mcpServers": out})
}

// ---------- Antigravity ----------
pub fn antigravity_cfg() -> PathBuf {
    if let Ok(p) = std::env::var("STEAMWORKERS_ANTIGRAVITY_CFG") {
        return PathBuf::from(p);
    }
    directories::UserDirs::new().map(|u| u.home_dir().join(".gemini/config/mcp_config.json")).unwrap_or_else(|| PathBuf::from("mcp_config.json"))
}

/// Правит конфигурацию Antigravity с резервной копией. Возвращает имя копии.
pub fn antigravity_update(add: Option<&str>, remove: Option<&str>, cfg: &std::path::Path) -> anyhow::Result<String> {
    if !cfg.exists() {
        return refused(format!("конфигурация Antigravity не найдена: {}", cfg.display()));
    }
    let mut d: Value = serde_json::from_str(&std::fs::read_to_string(cfg)?)?;
    let stamp = crate::state::iso_utc().replace(['-', ':'], "").replace("+0000", "").replace('T', "-").chars().take(15).collect::<String>();
    let backup = cfg.with_file_name(format!("{}.bak-{}", cfg.file_name().unwrap().to_string_lossy(), stamp));
    std::fs::copy(cfg, &backup)?;
    if !d["mcpServers"].is_object() {
        d["mcpServers"] = json!({});
    }
    if let Some(n) = add {
        let c = mcp_command(n);
        d["mcpServers"][server_name(n)] = json!({"command": c[0], "args": &c[1..], "env": mcp_env()});
    }
    if let Some(n) = remove {
        d["mcpServers"].as_object_mut().map(|o| o.remove(&server_name(n)));
    }
    std::fs::write(cfg, serde_json::to_string_pretty(&d)?)?;
    Ok(backup.file_name().unwrap().to_string_lossy().to_string())
}

fn unstable_location(p: &std::path::Path) -> bool {
    let s = p.display().to_string();
    ["AppTranslocation", "/private/var/folders", "/tmp/", "/Volumes/", "\\Temp\\", "\\Downloads\\", "/Downloads/"].iter().any(|m| s.contains(m))
}

// ---------- создание, подключение, удаление ----------
pub fn create_worker(name: &str, role: &str, targets: &[String]) -> anyhow::Result<Vec<String>> {
    if !name_ok(name) {
        return refused("имя: 2–31 символ, латиница строчными, цифры и дефис");
    }
    paths::ensure()?;
    if worker_file(name).exists() {
        return refused("воркер с таким именем уже есть");
    }
    guards::guard_text(role, "роль", false, &guards::load_blocklist()).map_err(crate::errors::SwError::Refused)?;
    std::fs::create_dir_all(paths::workers_dir().join(name))?;
    std::fs::create_dir_all(materials_dir(name))?;
    let w = Worker { name: name.into(), role: role.into(), targets: vec![], created: crate::state::iso_utc() };
    std::fs::write(worker_file(name), serde_json::to_string_pretty(&w)?)?;
    connect(name, targets)
}

pub fn connect(name: &str, targets: &[String]) -> anyhow::Result<Vec<String>> {
    let mut w = load(name)?;
    let mut notes = Vec::new();
    let old: std::collections::BTreeSet<&String> = w.targets.iter().collect();
    let new: std::collections::BTreeSet<String> = targets.iter().cloned().collect();
    if new.contains("antigravity") {
        let exe = std::env::current_exe()?;
        if unstable_location(&exe) {
            return refused(format!("Программа запущена из временного места ({}). Перенесите её в постоянную папку и запустите оттуда: путь попадает в настройки IDE.", exe.display()));
        }
        let b = antigravity_update(Some(name), None, &antigravity_cfg())?;
        notes.push(format!("Antigravity: запись добавлена, копия до правки: {}", b));
    } else if old.iter().any(|t| *t == "antigravity") {
        let b = antigravity_update(None, Some(name), &antigravity_cfg())?;
        notes.push(format!("Antigravity: запись убрана, копия: {}", b));
    }
    w.targets = new.iter().cloned().collect();
    std::fs::write(worker_file(name), serde_json::to_string_pretty(&w)?)?;
    if new.contains("opencode") || new.contains("claude") {
        notes.push("OpenCode и Claude Code лаунчера подхватят воркера при следующем запуске".into());
    }
    Ok(notes)
}

pub fn delete_worker(name: &str) -> anyhow::Result<String> {
    let w = load(name)?;
    if w.targets.iter().any(|t| t == "antigravity") {
        antigravity_update(None, Some(name), &antigravity_cfg())?;
    }
    std::fs::remove_dir_all(paths::workers_dir().join(name))?;
    let d = materials_dir(name);
    if d.exists() && std::fs::read_dir(&d).map(|mut i| i.next().is_none()).unwrap_or(false) {
        let _ = std::fs::remove_dir(&d);
    }
    Ok(format!("Воркер удалён. Папка материалов осталась, если в ней были файлы: {}", d.display()))
}

/// Переписывает записи воркеров в Antigravity под текущий путь программы (после переезда или обновления).
pub fn repair() -> anyhow::Result<Vec<String>> {
    let mut done = Vec::new();
    for n in list_workers() {
        if load(&n)?.targets.iter().any(|t| t == "antigravity") {
            antigravity_update(Some(&n), None, &antigravity_cfg())?;
            done.push(n);
        }
    }
    Ok(done)
}

pub fn role_text(key_or_text: &str) -> String {
    ROLES.iter().find(|(k, l, _)| *k == key_or_text || *l == key_or_text).map(|(_, _, t)| t.to_string()).unwrap_or_else(|| key_or_text.to_string())
}
