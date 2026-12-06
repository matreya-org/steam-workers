//! Запуск программ для кода через локальный роутер: OpenCode Desktop (окно) и Claude Code (в терминале), в изолированной среде.
use crate::gitconnect::{self, Host};
use crate::errors::{refused, SwError};
use crate::router::{self, Inner, RouterConfig, VIRTUAL_MODEL};
use crate::state::Store;
use crate::{chain, keystore, openrouter, paths};
use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

/// Предельный расход ключа, при котором разрешено запускать агентов: агент работает от того же пользователя и мог бы прочитать ключ.
pub const MAX_AGENT_KEY_LIMIT: f64 = 0.5;

pub struct Running {
    pub inner: Arc<Inner>,
    pub port: u16,
    pub token: String,
}

pub fn random_token() -> String {
    let bytes: [u8; 32] = rand::random();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// У ключа есть лимит трат не выше $0.5.
pub fn has_spend_cap(info: &openrouter::KeyInfo) -> bool {
    matches!(info.limit, Some(l) if l <= MAX_AGENT_KEY_LIMIT)
}

/// Ключ есть, предохранитель не сработал, лимит ключа не больше $0.5.
pub async fn check_ready() -> anyhow::Result<(String, openrouter::KeyInfo)> {
    let key = match keystore::get_key() {
        Some(k) => k,
        None => return refused("Ключ OpenRouter не найден. Сохраните его: steam-workers key-set"),
    };
    if Store::new(paths::state_file()).load().halt {
        return Err(SwError::Halted("Предохранитель сработал: раньше зафиксирован расход ключа. Разбор в state.json.".into()).into());
    }
    let c = openrouter::client();
    let info = openrouter::key_info(&c, &openrouter::upstream_base(), &key).await?;
    if !has_spend_cap(&info) {
        return refused(format!(
            "У ключа нет лимита трат не выше ${}, а агент мог бы его прочитать. Войдите через OpenRouter ещё раз или сохраните ключ с Credit limit 0.5: steam-workers key-set",
            MAX_AGENT_KEY_LIMIT
        ));
    }
    Ok((key, info))
}

/// Один путь приёма ключа для всех входов: ключ без лимита не сохраняется вовсе (агент читает те же файлы),
/// новый ключ снимает прежнюю остановку.
pub fn accept_key(key: &str, info: &openrouter::KeyInfo) -> anyhow::Result<String> {
    if !has_spend_cap(info) {
        return refused(format!(
            "Ключ без лимита трат не выше ${} не сохранён. Войдите ещё раз и оставьте этот лимит на странице OpenRouter; лишний ключ можно удалить на openrouter.ai/settings/keys",
            MAX_AGENT_KEY_LIMIT
        ));
    }
    let place = keystore::set_key(key)?;
    clear_spend_stop(&Store::new(paths::state_file()))?;
    Ok(place)
}

/// Модели только бесплатные, значит расход ключа расти не должен. Базовое значение привязано к ключу:
/// у другого ключа свой счётчик. Любой рост ставит предохранитель.
pub fn note_usage(store: &Store, info: &openrouter::KeyInfo) -> anyhow::Result<()> {
    let label = info.label.clone().unwrap_or_default();
    let state = store.update(|s| {
        if s.extra.get("usage_key").and_then(Value::as_str).is_some_and(|k| k != label) {
            s.usage_baseline = None;
        }
        let base = *s.usage_baseline.get_or_insert(info.usage);
        s.extra.insert("usage_key".into(), label.clone().into());
        if info.usage - base > 1e-9 {
            s.halt = true;
        }
    })?;
    if state.halt {
        return Err(SwError::Halted("Расход ключа вырос. Всё остановлено ради вашей безопасности.".into()).into());
    }
    Ok(())
}

/// Следит за расходом, пока работает роутер. Возвращается только с остановкой; сбои сети пережидает.
/// `start` держится в памяти: правка state.json (агент до него дотягивается) эту проверку не отключает.
pub async fn watch_usage(store: &Store, key: &str, start: f64) -> anyhow::Error {
    let secs = std::env::var("STEAMWORKERS_GUARD_SECS").ok().and_then(|v| v.parse().ok()).filter(|s| *s > 0).unwrap_or(120);
    let client = openrouter::client();
    loop {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        if let Ok(info) = openrouter::key_info(&client, &openrouter::upstream_base(), key).await {
            if info.usage - start > 1e-9 {
                let _ = store.update(|s| s.halt = true);
                return SwError::Halted("Расход ключа вырос. Всё остановлено ради вашей безопасности.".into()).into();
            }
            if let Err(e) = note_usage(store, &info) {
                return e;
            }
        }
    }
}

/// Новый вход — это новый ключ и решение человека: прежняя остановка уходит в историю.
pub fn clear_spend_stop(store: &Store) -> anyhow::Result<()> {
    store.update(|s| {
        if s.halt {
            let record = json!({"at": crate::state::iso_utc(), "usage_baseline": s.usage_baseline});
            if let Some(list) = s.extra.entry("halt_history").or_insert_with(|| json!([])).as_array_mut() {
                list.push(record);
            }
        }
        s.halt = false;
        s.usage_baseline = None;
        s.extra.remove("usage_key");
    })?;
    Ok(())
}

/// Настройки роутера для окна и для проверки «Бум Бум»: одни и те же лимиты попыток и ожиданий.
pub fn router_config(key: String) -> RouterConfig {
    RouterConfig {
        upstream: openrouter::upstream_base(),
        key,
        token: random_token(),
        store: Store::new(paths::state_file()),
        ledger: paths::ledger_file(),
        chain_file: Some(paths::chain_file()),
        check_quota: true,
        attempts: 4,
        first_byte_timeout: Duration::from_secs(20),
        first_event_timeout: Duration::from_secs(20),
        total_budget: Duration::from_secs(70),
    }
}

pub async fn start_router(key: String) -> anyhow::Result<Running> {
    paths::ensure()?;
    let cfg = router_config(key);
    let cached: Vec<String> = std::fs::read_to_string(paths::chain_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| chain::PREFERRED.iter().map(|s| s.to_string()).collect());
    let token = cfg.token.clone();
    let (inner, listener) = router::bind(cfg, cached).await?;
    let port = inner.port.load(std::sync::atomic::Ordering::Relaxed);
    let n = router::refresh_chain(&inner).await;
    eprintln!("Роутер: 127.0.0.1:{} · бесплатных моделей в цепочке: {}", port, n);
    let i2 = inner.clone();
    tokio::spawn(async move {
        let _ = router::run(i2, listener).await;
    });
    let i3 = inner.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30 * 60)).await;
            router::refresh_chain(&i3).await;
        }
    });
    Ok(Running { inner, port, token })
}

// ---------- конфигурации ----------
/// Фильтр моделей OpenCode: плагин, оставляющий только модели без обучения на запросах.
pub const FREE_ALLOWLIST_JS: &str = include_str!("../assets/free-allowlist.js");
/// Папка плагина рядом с opencode.json (путь в настройках относительный, чтобы не зависеть от вида путей в ОС).
pub const FREE_ALLOWLIST_DIR: &str = "cosmocoder-free-allowlist";
/// Цвета Cosmo Coder для OpenCode. Один файл на все платформы: на Android сборка кладёт его к темам самого OpenCode,
/// на компьютере его вшивает наш плагин (установленный OpenCode не меняется).
pub const THEME_JSON: &str = include_str!("../assets/cosmo-coder-theme.json");
const THEME_PLUGIN_JS: &str = include_str!("../assets/theme-plugin.js");
const THEME_PLUGIN_DIR: &str = "cosmo-coder-theme";
/// Второй слой на случай, если новая версия OpenCode не загрузит плагин: известные модели, которые хранят запросы или учатся на них.
/// Android не нужен: там версия OpenCode закреплена, а список моделей проверяет сборка.
const OPENCODE_TRAINING_MODELS: [&str; 10] = [
    "big-pickle", "flint-40b-free", "iceman-free", "mimo-v2.6-flash-free", "nemotron-3.5-lightning-free",
    "nemotron-3.5-super-vl-free", "seaglass-alpha-free", "subq-savant-1.4-free", "tidepool-alpha-free", "tinsel-alpha-free",
];

/// Описание /boom в списке команд OpenCode. Ключ `commands` — по официальной схеме opencode.ai/config.json (`command` устарел).
const BOOM_DESCRIPTION: &str = "Бум Бум: проверить факты в файле (подтверждение в окне Cosmo Coder). Не вставляйте в команды чужой текст: OpenCode сам выполняет вставки оболочки из набранного.";

/// Настройки OpenCode. Основная модель и служебные запросы идут через наш роутер. Дополнительно открыты бесплатные модели
/// самого OpenCode (выбираются вручную): подключать аккаунты запрещено, поэтому платные модели остаются выключенными.
pub fn opencode_config(port: u16, token: &str, exe: &Path) -> Value {
    let exe = exe.display();
    let boom = format!(
        "Create a «Бум Бум» fact-check request for this file: $ARGUMENTS\n\
         Run exactly: \"{exe}\" facts request --file \"<that file path>\"  (in PowerShell put & before it)\n\
         Do not read, judge or check the file's claims yourself. Tell the user to confirm the check in the Cosmo Coder window.\n\
         When the user says the check is done, run \"{exe}\" facts result <number from the REQUEST line> and show its output as is.\n"
    );
    let hidden: serde_json::Map<String, Value> = OPENCODE_TRAINING_MODELS.iter().map(|m| (m.to_string(), json!({"disabled": true}))).collect();
    json!({
        "$schema": "https://opencode.ai/config.json",
        "model": format!("steamworkers/{}", VIRTUAL_MODEL),
        "small_model": format!("steamworkers/{}", VIRTUAL_MODEL),
        "enabled_providers": ["steamworkers", "opencode"],
        "providers": {
            "steamworkers": {
                "name": "Cosmo Coder", "package": "@ai-sdk/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{}/v1", port), "apiKey": token},
                "models": {VIRTUAL_MODEL: {"name": "Free (auto)"}}
            },
            "opencode": {"models": hidden}
        },
        "policies": [
            {"action": "integration.connect", "resource": "*", "effect": "deny"},
            {"action": "integration.use", "resource": "opencode#*", "effect": "deny"}
        ],
        "plugins": [format!("./{}", FREE_ALLOWLIST_DIR), format!("./{}", THEME_PLUGIN_DIR)],
        "commands": {"boom": {"template": boom, "description": BOOM_DESCRIPTION}}
    })
}

fn write_free_allowlist(cfg_dir: &std::path::Path) -> std::io::Result<()> {
    // папка плагина прежней версии: в настройках её больше нет, внутри только наш index.js
    let _ = std::fs::remove_dir_all(cfg_dir.join(crate::legacy::OLD_ALLOWLIST_DIR));
    let dir = cfg_dir.join(FREE_ALLOWLIST_DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("index.js"), FREE_ALLOWLIST_JS)
}

fn write_theme_plugin(cfg_dir: &std::path::Path) -> std::io::Result<()> {
    let dir = cfg_dir.join(THEME_PLUGIN_DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("gui-experimental.js"), THEME_PLUGIN_JS.replace("__THEME__", THEME_JSON.trim()))
}

pub fn claude_env(port: u16, token: &str) -> Vec<(String, String)> {
    let m = VIRTUAL_MODEL.to_string();
    let mut v = vec![
        ("CLAUDE_CONFIG_DIR".to_string(), paths::cc_config().display().to_string()),
        ("ANTHROPIC_BASE_URL".to_string(), format!("http://127.0.0.1:{}", port)),
        ("ANTHROPIC_AUTH_TOKEN".to_string(), token.to_string()),
        ("ANTHROPIC_API_KEY".to_string(), String::new()),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".to_string(), "1".to_string()),
        ("DISABLE_AUTOUPDATER".to_string(), "1".to_string()),
    ];
    for k in ["ANTHROPIC_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_SMALL_FAST_MODEL", "CLAUDE_CODE_SUBAGENT_MODEL"] {
        v.push((k.to_string(), m.clone()));
    }
    v
}

/// Минимальная среда агента с чужой домашней папкой: личные файлы и правила пользователя не подхватываются.
pub fn isolated_env(gui: bool) -> Vec<(String, String)> {
    let home = paths::agent_home().display().to_string();
    let get = |k: &str| std::env::var(k).unwrap_or_default();
    let mut v = vec![
        ("HOME".to_string(), home.clone()),
        ("PATH".to_string(), get("PATH")),
        ("LANG".to_string(), std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into())),
        ("TERM".to_string(), std::env::var("TERM").unwrap_or_else(|_| "xterm-256color".into())),
    ];
    if cfg!(windows) {
        v.push(("USERPROFILE".into(), home.clone()));
        v.push(("APPDATA".into(), format!("{}\\AppData\\Roaming", home)));
        v.push(("LOCALAPPDATA".into(), format!("{}\\AppData\\Local", home)));
        for k in ["SystemRoot", "COMSPEC", "PATHEXT", "TEMP", "TMP", "ProgramFiles", "ProgramData", "windir"] {
            if let Ok(val) = std::env::var(k) {
                v.push((k.into(), val));
            }
        }
    }
    if gui && cfg!(target_os = "linux") {
        for k in ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
            if let Ok(val) = std::env::var(k) {
                v.push((k.into(), val));
            }
        }
    }
    v
}

fn opencode_env() -> Vec<(String, String)> {
    let mut v = isolated_env(true);
    for (k, p) in [("XDG_CONFIG_HOME", paths::oc_config()), ("XDG_DATA_HOME", paths::oc_data()), ("XDG_STATE_HOME", paths::oc_data()), ("XDG_CACHE_HOME", paths::oc_data())] {
        v.push((k.to_string(), p.display().to_string()));
    }
    if cfg!(target_os = "macos") {
        // без этого Electron берёт настоящую папку пользователя (~/Library/Application Support) в обход HOME: проекты, вкладки, выбранная модель
        v.push(("CFFIXED_USER_HOME".into(), paths::agent_home().display().to_string()));
    }
    v.push(("OPENCODE_DISABLE_CLAUDE_CODE".into(), "1".into()));
    v.push(("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into()));
    // иначе opencode.json и плагины из скачанного проекта подменяют наши настройки и выполняются сами
    v.push(("OPENCODE_DISABLE_PROJECT_CONFIG".into(), "1".into()));
    v
}

// ---------- GitHub и GitLab для нейросети ----------
/// Настройки git для окружения нейросети: пароль для подключённых сайтов даёт наша программа.
/// Пустое значение отменяет системные помощники паролей (у чужой домашней папки они только мешают).
pub fn git_env(exe: &Path, data_dir: &Path, sites: &[String]) -> Vec<(String, String)> {
    let exe = exe.display().to_string().replace('\\', "/");
    let mut v = vec![("STEAMWORKERS_HOME".to_string(), data_dir.display().to_string())];
    let mut n = 0;
    for site in sites {
        for value in [String::new(), format!("!\"{}\" git-credential", exe)] {
            v.push((format!("GIT_CONFIG_KEY_{}", n), format!("credential.{}.helper", site)));
            v.push((format!("GIT_CONFIG_VALUE_{}", n), value));
            n += 1;
        }
    }
    v.push(("GIT_CONFIG_COUNT".to_string(), n.to_string()));
    v
}

const NOTES_START: &str = "<!-- cosmo-coder git -->";
const NOTES_END: &str = "<!-- /cosmo-coder git -->";

/// Подсказка нейросети в её заметках: наш раздел обновляется, остальной текст не трогаем.
pub fn write_git_notes(file: &Path, exe: &Path) -> std::io::Result<()> {
    let old = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Ok(()), // не читается как текст: лучше без подсказки, чем затереть чужое
    };
    let section = format!(
        "{}\n## GitHub and GitLab\nSigned-in sites work with `git clone`, `pull` and `push` over HTTPS, no password needed.\n\
         To create a repository from a folder or upload it run `\"{}\" publish <folder>` (in PowerShell put `&` before it).\n\
         Options: --to github|gitlab, --name, --message, --public, --existing.\n\
         A new repository is private. Use --public or --existing only after the user agreed to that. Never ask for passwords or tokens.\n\
         If a site is not signed in, ask the user to press its «Подключить» button in Cosmo Coder.\n{}\n",
        NOTES_START,
        exe.display(),
        NOTES_END
    );
    // все наши разделы (и с пометками прежнего имени) убираются, один новый встаёт на место первого
    let mut rest = old.as_str();
    let mut kept = String::new();
    let mut at = None;
    loop {
        let found = [(NOTES_START, NOTES_END), crate::legacy::OLD_NOTES]
            .into_iter()
            .filter_map(|(s, e)| rest.find(s).and_then(|a| rest[a..].find(e).map(|b| (a, a + b + e.len()))))
            .min();
        let Some((a, b)) = found else { break };
        kept.push_str(&rest[..a]);
        at.get_or_insert(kept.len());
        rest = rest[b..].strip_prefix('\n').unwrap_or(&rest[b..]);
    }
    kept.push_str(rest);
    let new = match at {
        Some(i) => format!("{}{}{}", &kept[..i], section, &kept[i..]),
        None => format!("{}{}{}", kept, if kept.is_empty() { "" } else { "\n" }, section),
    };
    std::fs::write(file, new)
}

/// Сайты, с которыми нейросеть может работать: вход настроен в этой сборке или уже выполнен.
fn git_hosts() -> Vec<Host> {
    Host::ALL.into_iter().filter(|h| !h.client_id().is_empty() || gitconnect::login(*h).is_some()).collect()
}

const IDENTITY_MARK: &str = "# cosmo-coder\n";

/// Подпись коммитов от имени подключённого аккаунта. Файл без нашей пометки не трогаем.
pub fn write_git_identity(file: &Path, host: Host, login: &str, id: Option<u64>) -> std::io::Result<()> {
    match std::fs::read(file) {
        Ok(old) if !old.starts_with(IDENTITY_MARK.as_bytes()) && !old.starts_with(crate::legacy::OLD_IDENTITY_MARK.as_bytes()) => return Ok(()),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Ok(()),
        _ => {}
    }
    let id = id.map(|i| format!("{}{}", i, if host == Host::GitHub { "+" } else { "-" })).unwrap_or_default();
    std::fs::write(file, format!("{}[user]\n\tname = {}\n\temail = {}{}@users.noreply.{}.com\n", IDENTITY_MARK, login, id, login, host.id()))
}

/// Перед запуском: подсказка нейросети и подпись коммитов.
fn prepare_git(exe: &Path, notes: &str) -> std::io::Result<()> {
    if git_hosts().is_empty() {
        return Ok(());
    }
    if let Some((host, login)) = Host::ALL.into_iter().find_map(|h| gitconnect::login(h).map(|l| (h, l))) {
        write_git_identity(&paths::agent_home().join(".gitconfig"), host, &login, gitconnect::account_id(host))?;
    }
    write_git_notes(&paths::sandbox_dir().join(notes), exe)
}

// ---------- поиск программ ----------
pub fn opencode_desktop() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("OPENCODE_DESKTOP_PATH") {
        if std::path::Path::new(&p).exists() {
            return Some(PathBuf::from(p));
        }
    }
    let home = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf());
    let mut c: Vec<PathBuf> = vec![PathBuf::from("/Applications/OpenCode.app/Contents/MacOS/OpenCode")];
    if let Some(h) = &home {
        c.push(h.join("Applications/OpenCode.app/Contents/MacOS/OpenCode"));
    }
    if let Ok(l) = std::env::var("LOCALAPPDATA") {
        c.push(PathBuf::from(l).join("Programs/OpenCode/OpenCode.exe"));
    }
    if let Ok(p) = std::env::var("ProgramFiles") {
        c.push(PathBuf::from(p).join("OpenCode/OpenCode.exe"));
    }
    c.push(PathBuf::from("/opt/OpenCode/opencode-desktop"));
    c.push(PathBuf::from("/usr/bin/opencode-desktop"));
    c.into_iter().find(|p| p.exists())
}

pub fn opencode_cli() -> Option<PathBuf> {
    which("opencode").or_else(|| which("opencode-cli")).or_else(|| {
        let p = PathBuf::from("/Applications/OpenCode.app/Contents/Resources/opencode-cli");
        p.exists().then_some(p)
    })
}

pub fn which(name: &str) -> Option<PathBuf> {
    let exts: Vec<&str> = if cfg!(windows) { vec![".exe", ".cmd", ".bat", ""] } else { vec![""] };
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|d| exts.iter().map(|e| d.join(format!("{}{}", name, e))).find(|p| p.is_file()))
    })
}

pub fn claude_bin() -> Option<PathBuf> {
    which("claude").or_else(|| {
        let p = directories::UserDirs::new()?.home_dir().join(".local/bin/claude");
        p.exists().then_some(p)
    })
}

/// OpenCode 2.4 держит фоновую службу на фиксированном порту, и она переживает закрытие окна со старыми настройками.
/// Поэтому на каждый запуск у нас своя служба: старую нашу (в изолированной среде) останавливаем, порт берём свободный.
fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

fn stop_opencode_service() {
    if let Some(cli) = opencode_cli() {
        let _ = Command::new(cli).args(["service", "stop"]).env_clear().envs(opencode_env()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

fn desktop_running(exe: &std::path::Path) -> bool {
    if cfg!(windows) {
        let name = exe.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        Command::new("tasklist").args(["/FI", &format!("IMAGENAME eq {}", name)]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains(&name.to_lowercase())).unwrap_or(false)
    } else {
        Command::new("pgrep").arg("-f").arg(exe).output().map(|o| o.status.success()).unwrap_or(false)
    }
}

/// Ждёт закрытия программы для кода и следит за расходом; при росте расхода закрывает её.
async fn guarded_wait(mut child: std::process::Child, store: &Store, key: &str, start: f64) -> anyhow::Result<std::process::ExitStatus> {
    let watch = watch_usage(store, key, start);
    tokio::pin!(watch);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        tokio::select! {
            stopped = &mut watch => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(stopped);
            }
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
        }
    }
}

/// Консольная программа рядом: пароль git и publish должна давать она, у оконной (двойной щелчок) вывода нет.
fn console_exe() -> PathBuf {
    let me = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("steam-workers"));
    if me.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("steam-workers")) {
        return me;
    }
    let ext = me.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let sibling = me.with_file_name(format!("steam-workers{ext}"));
    if sibling.is_file() { sibling } else { me }
}

/// Запускает программу для кода и держит роутер, пока она работает. После закрытия сверяет расход ключа.
pub async fn launch(target: &str) -> anyhow::Result<()> {
    launch_with(target, &|m: String| eprintln!("{}", m)).await
}

pub async fn launch_with(target: &str, say: &(dyn Fn(String) + Send + Sync)) -> anyhow::Result<()> {
    paths::ensure()?;
    let (key, info) = check_ready().await?;
    let store = Store::new(paths::state_file());
    note_usage(&store, &info)?;
    let run = start_router(key.clone()).await?;
    // не current_exe: у оконной программы пароль git и publish должна давать консольная рядом с ней
    let me = console_exe();
    let sites: Vec<String> = git_hosts().into_iter().map(Host::web).collect();
    let git = git_env(&me, &paths::data_dir(), &sites);
    prepare_git(&me, if target == "claude" { "CLAUDE.md" } else { "AGENTS.md" })?;
    let status = match target {
        "opencode" => {
            let exe = opencode_desktop().ok_or_else(|| SwError::Missing("OpenCode Desktop не найден. Установите его с https://opencode.ai и повторите.".into()))?;
            if desktop_running(&exe) {
                return refused("OpenCode уже запущен. Закройте его полностью (Cmd+Q на Mac, Alt+F4 в Windows) и запустите снова: иначе второй запуск отдаст управление первому и наши настройки не подхватятся.");
            }
            let cfg_dir = paths::oc_config().join("opencode");
            std::fs::create_dir_all(&cfg_dir)?;
            stop_opencode_service();
            std::fs::write(cfg_dir.join("service.json"), json!({"port": free_port()?}).to_string())?;
            let conf = opencode_config(run.port, &run.token, &console_exe());
            write_free_allowlist(&cfg_dir)?;
            write_theme_plugin(&cfg_dir)?;
            std::fs::write(cfg_dir.join("opencode.json"), serde_json::to_string_pretty(&conf)?)?;
            let mut cmd = Command::new(&exe);
            // изолированная домашняя папка без системной связки ключей: Electron иначе просит «связку ключей» (macOS) или хранилище паролей (Linux)
            if cfg!(target_os = "macos") {
                cmd.arg("--use-mock-keychain");
            } else if cfg!(target_os = "linux") {
                cmd.arg("--password-store=basic");
            }
            // свои данные Electron (последний проект, выбранная модель, сессии): на macOS без этого он читает настоящую папку пользователя
            let electron_dir = paths::agent_dir().join("electron");
            std::fs::create_dir_all(&electron_dir)?;
            cmd.arg(format!("--user-data-dir={}", electron_dir.display()));
            let child = cmd
                .arg(paths::sandbox_dir())
                .env_clear()
                .envs(opencode_env())
                .envs(git.clone())
                .current_dir(paths::sandbox_dir())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            say("OpenCode запущен. Роутер работает, пока окно открыто. Закройте OpenCode, чтобы завершить.".to_string());
            let st = guarded_wait(child, &store, &key, info.usage).await;
            tokio::task::spawn_blocking(stop_opencode_service).await?;
            st?
        }
        "claude" => {
            let exe = claude_bin().ok_or_else(|| SwError::Missing("Claude Code не найден. Установите: https://claude.com/claude-code".into()))?;
            std::fs::create_dir_all(paths::cc_config())?;
            let mut cmd = Command::new(&exe);
            cmd.env_clear().envs(isolated_env(false)).envs(claude_env(run.port, &run.token)).envs(git.clone()).current_dir(paths::sandbox_dir());
            guarded_wait(cmd.spawn()?, &store, &key, info.usage).await?
        }
        other => return refused(format!("Неизвестная программа: {} (допустимо: opencode, claude)", other)),
    };
    say(format!("Программа закрыта ({}). Жду 45 секунд: счётчик расхода обновляется с задержкой.", status));
    tokio::time::sleep(Duration::from_secs(45)).await;
    let after = openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &key).await?;
    if after.usage - info.usage > 1e-9 {
        store.update(|s| s.halt = true)?;
    }
    note_usage(&store, &after)?;
    say("Расход за сессию: 0.".to_string());
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn theme_uses_app_colours_and_desktop_plugin_registers_it() {
        let t: serde_json::Value = serde_json::from_str(super::THEME_JSON).unwrap();
        assert_eq!(t["id"], "cosmo-coder");
        assert_eq!(t["name"], "Cosmo Coder");
        assert_eq!(t["dark"]["v2Overrides"]["v2-background-bg-base"], "#0b0e1a");
        assert_eq!(t["dark"]["v2Overrides"]["v2-background-bg-layer-01"], "#141931");
        assert_eq!(t["dark"]["v2Overrides"]["v2-background-bg-contrast"], "#5b45e0");
        assert_eq!(t["dark"]["v2Overrides"]["v2-text-text-accent"], "#8fd8ff");
        assert!(t["light"]["palette"].is_object());

        let dir = std::env::temp_dir().join(format!("sw-theme-{}", std::process::id()));
        super::write_theme_plugin(&dir).unwrap();
        let js = std::fs::read_to_string(dir.join("cosmo-coder-theme").join("gui-experimental.js")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(js.contains("ctx.add(Theme, theme)"));
        assert!(js.contains("#5b45e0"), "тема вшита в плагин");
        assert!(!js.contains("__THEME__"));
    }

    use super::*;

    #[test]
    fn old_allowlist_dir_removed() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join(crate::legacy::OLD_ALLOWLIST_DIR);
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("index.js"), "old").unwrap();
        write_free_allowlist(t.path()).unwrap();
        assert!(!old.exists());
        assert!(t.path().join(FREE_ALLOWLIST_DIR).join("index.js").is_file());
    }

    #[test]
    fn opencode_config_keeps_paid_and_training_models_closed() {
        let c = opencode_config(1234, "t", Path::new("/opt/cc/steam-workers"));
        assert_eq!(c["model"], "steamworkers/free-auto");
        assert_eq!(c["small_model"], "steamworkers/free-auto");
        assert_eq!(c["enabled_providers"], json!(["steamworkers", "opencode"]));
        // своего ключа и платных настроек у провайдера opencode нет
        assert!(c["providers"]["opencode"].get("settings").is_none());
        let hidden = c["providers"]["opencode"]["models"].as_object().unwrap();
        assert!(hidden.values().all(|m| m == &json!({"disabled": true})));
        let rules = c["policies"].as_array().unwrap();
        assert!(rules.contains(&json!({"action": "integration.connect", "resource": "*", "effect": "deny"})));
        assert!(rules.contains(&json!({"action": "integration.use", "resource": "opencode#*", "effect": "deny"})));
        assert_eq!(c["plugins"], json!(["./cosmocoder-free-allowlist", "./cosmo-coder-theme"]));
    }

    #[test]
    fn boom_command_has_no_shell_insertion() {
        let exe = Path::new("/opt/cc/steam-workers");
        let c = opencode_config(1234, "t", exe);
        let boom = &c["commands"]["boom"];
        let t = boom["template"].as_str().unwrap();
        let d = boom["description"].as_str().unwrap();
        assert!(t.contains("$ARGUMENTS"));
        assert!(t.contains("\"/opt/cc/steam-workers\""));
        assert!(!t.contains("!`") && !d.contains("!`"));
    }

    #[test]
    fn boom_template_only_requests() {
        let c = opencode_config(1234, "t", Path::new("/opt/cc/steam-workers"));
        let t = c["commands"]["boom"]["template"].as_str().unwrap();
        assert!(t.contains("facts request --file"));
        assert!(t.contains("facts result"));
        assert!(!t.contains("publish"));
    }

    #[test]
    fn router_config_keeps_start_router_limits() {
        let c = router_config("k".into());
        assert_eq!(c.key, "k");
        assert_eq!(c.attempts, 4);
        assert!(c.check_quota);
        assert_eq!(c.first_byte_timeout, Duration::from_secs(20));
        assert_eq!(c.first_event_timeout, Duration::from_secs(20));
        assert_eq!(c.total_budget, Duration::from_secs(70));
        assert_eq!(c.chain_file, Some(paths::chain_file()));
    }

    #[test]
    fn downloaded_project_cannot_change_the_agent_config() {
        // проверено на OpenCode 2.4.3: без этого конфиг и плагины из папки проекта загружаются и выполняются
        assert!(opencode_env().contains(&("OPENCODE_DISABLE_PROJECT_CONFIG".to_string(), "1".to_string())));
    }

    #[test]
    fn allowlist_plugin_and_hidden_list_do_not_overlap() {
        for m in ["deepseek-v4.1-flash-free", "hy4-flash-free"] {
            assert!(FREE_ALLOWLIST_JS.contains(m));
            assert!(!OPENCODE_TRAINING_MODELS.contains(&m));
        }
        for m in OPENCODE_TRAINING_MODELS {
            assert!(!FREE_ALLOWLIST_JS.contains(m));
        }
    }
}
