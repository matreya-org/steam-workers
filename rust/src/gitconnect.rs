//! Подключение GitHub и GitLab входом по коду (device flow): без паролей и ручного создания токенов.
//! Выбрано удобство: доступ ко всем репозиториям; токен лежит файлом в папке программы, и агент может его прочитать.
use crate::errors::{network, refused, SwError};
use crate::state::now_secs;
use crate::{openrouter, paths};
use serde_json::{json, Value};
use std::time::Duration;

/// Идентификаторы приложения Cosmo Coder на сайтах. Это не секреты. Если пусто, вход по кнопке скрыт.
const GITHUB_CLIENT_ID: &str = "Ov23lib72ryYmrXP8uUU";
const GITLAB_CLIENT_ID: &str = "ebd041da4e83c5ef2d5aea50919ea04ceb71e8b1d7be243b8d40917990b44de9";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Host {
    GitHub,
    GitLab,
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
}

impl Host {
    pub const ALL: [Host; 2] = [Host::GitHub, Host::GitLab];

    pub fn parse(s: &str) -> anyhow::Result<Host> {
        match s.to_ascii_lowercase().as_str() {
            "github" => Ok(Host::GitHub),
            "gitlab" => Ok(Host::GitLab),
            _ => refused("Нужно github или gitlab"),
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Host::GitHub => "github",
            Host::GitLab => "gitlab",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Host::GitHub => "GitHub",
            Host::GitLab => "GitLab",
        }
    }
    pub fn client_id(self) -> String {
        match self {
            Host::GitHub => env_or("STEAMWORKERS_GITHUB_CLIENT_ID", GITHUB_CLIENT_ID),
            Host::GitLab => env_or("STEAMWORKERS_GITLAB_CLIENT_ID", GITLAB_CLIENT_ID),
        }
    }
    /// Адрес сайта (вход и git по HTTPS).
    pub fn web(self) -> String {
        match self {
            Host::GitHub => crate::openrouter::local_override("STEAMWORKERS_GITHUB_WEB").unwrap_or_else(|| "https://github.com".into()),
            Host::GitLab => crate::openrouter::local_override("STEAMWORKERS_GITLAB").unwrap_or_else(|| "https://gitlab.com".into()),
        }
    }
    pub fn api(self) -> String {
        match self {
            Host::GitHub => crate::openrouter::local_override("STEAMWORKERS_GITHUB_API").unwrap_or_else(|| "https://api.github.com".into()),
            Host::GitLab => format!("{}/api/v4", self.web()),
        }
    }
    fn device_url(self) -> String {
        match self {
            Host::GitHub => format!("{}/login/device/code", self.web()),
            Host::GitLab => format!("{}/oauth/authorize_device", self.web()),
        }
    }
    fn token_url(self) -> String {
        match self {
            Host::GitHub => format!("{}/login/oauth/access_token", self.web()),
            Host::GitLab => format!("{}/oauth/token", self.web()),
        }
    }
    fn scope(self) -> &'static str {
        match self {
            Host::GitHub => "repo workflow", // workflow: без него нельзя отправить файлы сборки GitHub Actions
            Host::GitLab => "api",
        }
    }
}

fn file() -> std::path::PathBuf {
    paths::data_dir().join("git-tokens.json")
}

fn load() -> Value {
    std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

/// Пишем во временный файл и переименовываем: читающий никогда не увидит половину файла.
fn save(v: &Value) -> anyhow::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(paths::data_dir())?;
    let tmp = file().with_extension(format!("tmp{}", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&tmp)?.write_all(v.to_string().as_bytes())?;
    std::fs::rename(&tmp, file())?;
    Ok(())
}

/// Замок на файл токенов между процессами (программа, помощник git, publish).
struct Lock(std::path::PathBuf);

impl Lock {
    fn take() -> anyhow::Result<Lock> {
        std::fs::create_dir_all(paths::data_dir())?;
        let path = file().with_extension("lock");
        for _ in 0..600 {
            if std::fs::OpenOptions::new().create_new(true).write(true).open(&path).is_ok() {
                return Ok(Lock(path));
            }
            // замок брошен убитым процессом
            let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.map(|a| a > Duration::from_secs(90)).unwrap_or(false) {
                let _ = std::fs::remove_file(&path);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        refused("Файл подключений занят другой программой. Повторите")
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn login(host: Host) -> Option<String> {
    load()[host.id()]["login"].as_str().map(String::from)
}

pub fn account_id(host: Host) -> Option<u64> {
    load()[host.id()]["id"].as_u64()
}

pub fn forget(host: Host) -> anyhow::Result<()> {
    let _lock = Lock::take()?;
    let mut v = load();
    if let Some(o) = v.as_object_mut() {
        o.remove(host.id());
    }
    save(&v)
}

/// Все сохранённые токены: чтобы не отправить их в репозиторий.
pub fn secrets() -> Vec<String> {
    let v = load();
    Host::ALL.iter().flat_map(|h| ["access", "refresh"].map(|k| v[h.id()][k].as_str().map(String::from))).flatten().filter(|s| s.len() >= 8).collect()
}

/// Запрос к странице входа. Отказы у обоих сайтов приходят полем `error` (у GitHub с кодом 200).
async fn form(url: &str, fields: &[(&str, &str)]) -> anyhow::Result<Value> {
    let mut last = String::new();
    for i in 0..4u64 {
        match openrouter::client().post(url).header("Accept", "application/json").form(fields).timeout(Duration::from_secs(30)).send().await {
            Ok(r) => {
                let code = r.status().as_u16();
                return r.json::<Value>().await.map_err(|_| network(format!("Сайт ответил непонятно (код {})", code)));
            }
            Err(e) if e.is_connect() && i < 3 => {
                last = e.to_string();
                tokio::time::sleep(Duration::from_millis(1500 * (i + 1))).await;
            }
            Err(e) => return Err(network(format!("Нет связи с сайтом: {}", e))),
        }
    }
    Err(network(format!("Нет связи с сайтом: {}", last)))
}

fn entry(token: &Value) -> Value {
    json!({
        "access": token["access_token"],
        "refresh": token["refresh_token"],
        "expires_at": token["expires_in"].as_f64().map(|s| now_secs() + s),
    })
}

/// Вход по коду. `show` получает код и адрес страницы, где его подтверждают. Возвращает имя пользователя.
pub async fn connect(host: Host, show: impl FnOnce(&str, &str) + Send) -> anyhow::Result<String> {
    let client_id = host.client_id();
    if client_id.is_empty() {
        return refused(format!("Вход в {} в этой сборке ещё не настроен", host.title()));
    }
    let start = form(&host.device_url(), &[("client_id", &client_id), ("scope", host.scope())]).await?;
    let (Some(device), Some(code)) = (start["device_code"].as_str(), start["user_code"].as_str()) else {
        return Err(network(format!("{} не выдал код входа: {}", host.title(), start["error"].as_str().unwrap_or("нет ответа"))));
    };
    let url = start["verification_uri_complete"].as_str().or_else(|| start["verification_uri"].as_str()).unwrap_or_default();
    show(code, url);
    let mut interval = start["interval"].as_u64().unwrap_or(5);
    let deadline = std::time::Instant::now() + Duration::from_secs(start["expires_in"].as_u64().unwrap_or(900));
    let token = loop {
        if std::time::Instant::now() >= deadline {
            return refused("Код входа устарел. Нажмите «Подключить» ещё раз");
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
        let grant = "urn:ietf:params:oauth:grant-type:device_code";
        // пока открыт браузер, связь у приложения на телефоне может пропадать: это не конец входа
        let answer = match form(&host.token_url(), &[("client_id", &client_id), ("device_code", device), ("grant_type", grant)]).await {
            Ok(a) => a,
            Err(_) => continue,
        };
        match answer["error"].as_str() {
            None if answer["access_token"].is_string() => break answer,
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            Some("access_denied") => return refused("Вход отклонён на сайте"),
            other => return refused(format!("Вход не удался: {}", other.unwrap_or("нет токена"))),
        }
    };
    let access = token["access_token"].as_str().unwrap_or_default();
    let me = crate::publish::api(host, reqwest::Method::GET, "/user", access, None).await?.ok()?;
    let name = me["login"].as_str().or_else(|| me["username"].as_str()).unwrap_or("?").to_string();
    let mut stored = entry(&token);
    stored["login"] = json!(name);
    stored["id"] = me["id"].clone();
    let _lock = Lock::take()?;
    let mut v = load();
    v[host.id()] = stored;
    save(&v)?;
    Ok(name)
}

/// Действующий токен; просроченный обновляется.
pub async fn access_token(host: Host) -> anyhow::Result<String> {
    let not_connected = || SwError::Refused(format!("{} не подключён. Подключите: кнопка «Подключить {}» или steam-workers connect {}", host.title(), host.title(), host.id()));
    let fresh = |e: &Value| e["expires_at"].as_f64().map(|t| t > now_secs() + 60.0).unwrap_or(true);
    let e = load()[host.id()].clone();
    let access = e["access"].as_str().ok_or_else(not_connected)?.to_string();
    if fresh(&e) {
        return Ok(access);
    }
    // обновляет только один процесс: старый refresh-токен после обмена не действует
    let _lock = Lock::take()?;
    let e = load()[host.id()].clone();
    let access = e["access"].as_str().ok_or_else(not_connected)?.to_string();
    if fresh(&e) {
        return Ok(access);
    }
    let refresh = e["refresh"].as_str().ok_or_else(not_connected)?;
    let answer = form(&host.token_url(), &[("client_id", &host.client_id()), ("grant_type", "refresh_token"), ("refresh_token", refresh)]).await?;
    let Some(new) = answer["access_token"].as_str().map(String::from) else {
        return refused(format!("Доступ к {} истёк. Подключите заново", host.title()));
    };
    let mut stored = entry(&answer);
    stored["login"] = e["login"].clone();
    stored["id"] = e["id"].clone();
    let mut v = load();
    v[host.id()] = stored;
    save(&v)?;
    Ok(new)
}

/// Ответ помощника git: логин и пароль только для подключённого сайта и только по его протоколу.
pub async fn credential(ask: &str) -> anyhow::Result<Option<String>> {
    let field = |name: &str| ask.lines().find_map(|l| l.strip_prefix(name).and_then(|l| l.strip_prefix('=')));
    let (Some(protocol), Some(wanted)) = (field("protocol"), field("host")) else { return Ok(None) };
    for host in Host::ALL {
        if host.web() == format!("{}://{}", protocol, wanted) && login(host).is_some() {
            let user = match host {
                Host::GitHub => "x-access-token",
                Host::GitLab => "oauth2",
            };
            return Ok(Some(format!("username={}\npassword={}\n", user, access_token(host).await?)));
        }
    }
    Ok(None)
}
