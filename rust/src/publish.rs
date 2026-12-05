//! Отправка папки проекта в репозиторий через API сайта: программа git не нужна (на телефоне её нет).
//! Файлы добавляются и обновляются; лишние в репозитории не удаляются.
use crate::errors::{network, refused};
use crate::gitconnect::{self, Host};
use crate::openrouter;
use base64::Engine as _;
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

const MAX_FILE: u64 = 5 * 1024 * 1024;
const MAX_TOTAL: u64 = 40 * 1024 * 1024;
const MAX_FILES: usize = 500;
/// Дольше этого ждать по просьбе сайта не будем.
const MAX_WAIT: u64 = 90;

pub struct Options {
    pub to: Option<Host>,
    pub name: Option<String>,
    pub message: Option<String>,
    pub public: bool,
    /// пользователь подтвердил запись в репозиторий, куда эта папка ещё не отправлялась
    pub existing: bool,
}

#[derive(Debug)]
pub struct Done {
    pub url: String,
    pub files: usize,
    pub skipped: Vec<String>,
    pub created: bool,
    pub private: bool,
}

pub struct Reply {
    host: Host,
    pub code: u16,
    pub body: Value,
    next_page: Option<String>,
}

impl Reply {
    /// Тело успешного ответа или понятный отказ.
    pub fn ok(self) -> anyhow::Result<Value> {
        if (200..300).contains(&self.code) {
            return Ok(self.body);
        }
        if self.code == 401 {
            return refused(format!("Доступ к {} отозван или истёк. Отключите его и подключите заново", self.host.title()));
        }
        let why = if self.body["message"].is_null() { &self.body["error"] } else { &self.body["message"] };
        let why = why.as_str().map(String::from).unwrap_or_else(|| why.to_string());
        Err(network(format!("{} ответил {}: {}", self.host.title(), self.code, why.chars().take(200).collect::<String>())))
    }
}

pub async fn api(host: Host, method: Method, path: &str, token: &str, body: Option<&Value>) -> anyhow::Result<Reply> {
    let url = format!("{}{}", host.api(), path);
    // отправка больших проектов по медленной связи долгая; чтение должно отвечать быстро
    let timeout = Duration::from_secs(if method == Method::GET { 60 } else { 600 });
    let mut last = String::new();
    for i in 0..4u64 {
        let mut r = openrouter::client().request(method.clone(), &url).bearer_auth(token).timeout(timeout);
        if host == Host::GitHub {
            r = r.header("Accept", "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28");
        }
        if let Some(b) = body {
            r = r.json(b);
        }
        match r.send().await {
            Ok(r) => {
                let code = r.status().as_u16();
                let header = |n: &str| r.headers().get(n).and_then(|v| v.to_str().ok()).filter(|v| !v.is_empty()).map(String::from);
                let next_page = header("x-next-page");
                // «слишком часто»: сайт сам говорит, сколько подождать
                if let Some(wait) = header("retry-after").and_then(|v| v.parse::<u64>().ok()).filter(|w| matches!(code, 403 | 429) && *w <= MAX_WAIT && i < 3) {
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    continue;
                }
                let lost = || network(format!("Ответ {} оборвался. Повторите отправку", host.title()));
                let bytes = r.bytes().await.map_err(|_| lost())?;
                let body = match serde_json::from_slice::<Value>(&bytes) {
                    Ok(v) => v,
                    // успех без читаемого ответа нельзя принимать: из пустого sha вышло бы удаление файла
                    Err(_) if (200..300).contains(&code) && !bytes.is_empty() => return Err(lost()),
                    Err(_) => Value::Null,
                };
                return Ok(Reply { host, code, body, next_page });
            }
            Err(e) if e.is_connect() && i < 3 => {
                last = e.to_string();
                tokio::time::sleep(Duration::from_millis(1500 * (i + 1))).await;
            }
            Err(e) => return Err(network(format!("Нет связи с {}: {}", host.title(), e))),
        }
    }
    Err(network(format!("{} не отвечает: {}", host.title(), last)))
}

struct File {
    path: String,
    bytes: Vec<u8>,
    executable: bool,
}

impl File {
    fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.bytes)
    }
    /// Хеш содержимого, каким его считает git.
    fn blob_sha(&self) -> String {
        use sha1::Digest as _;
        let mut h = sha1::Sha1::new();
        h.update(format!("blob {}\0", self.bytes.len()));
        h.update(&self.bytes);
        h.finalize().iter().map(|b| format!("{:02x}", b)).collect()
    }
}

fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with(".env.") && !n.ends_with(".example")
        || [".env", ".pem", ".key", ".p12", ".pfx", ".jks", ".keystore"].iter().any(|e| n.ends_with(e))
        || [".envrc", ".git-credentials", ".npmrc", ".netrc", ".pypirc", ".dev.vars", "secrets.toml", "secrets.json", "secrets.yaml", "secrets.yml", "keystore.properties", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "credentials.json", "git-tokens.json"].contains(&n.as_str())
        || n.ends_with(".json") && ["service-account", "service_account", "serviceaccount"].iter().any(|s| n.contains(s))
}

/// Папки, целиком состоящие из ключей и паролей.
const KEY_FOLDERS: [&str; 3] = [".ssh", ".aws", ".gnupg"];

/// Ключи узнаём по виду: наши, GitHub, GitLab и частых сервисов, к которым нейросеть могла писать код.
const KEY_PATTERNS: &str = concat!(
    r"sk-or-v1-[A-Za-z0-9]{20,}|gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,}|glpat-[A-Za-z0-9_\-]{20,}",
    r"|-----BEGIN [A-Z ]*PRIVATE KEY-----",
    r"|\bsk-(?:proj|svcacct|ant-api\d\d)-[A-Za-z0-9_\-]{32,}|\bsk-[A-Za-z0-9]{40,}",
    r"|\bAIza[A-Za-z0-9_\-]{35}|\bAKIA[A-Z0-9]{16}\b|\b[sr]k_live_[A-Za-z0-9]{20,}|\bxox[abprs]-[A-Za-z0-9\-]{20,}",
    r"|\b\d{8,10}:AA[A-Za-z0-9_\-]{32,}|\bhf_[A-Za-z0-9]{30,}|\bnvapi-[A-Za-z0-9_\-]{40,}",
);

/// Что нельзя отдавать целиком: всё, внутри чего лежат наши данные или домашняя папка, сами данные (кроме рабочей
/// папки нейросети) и папки с ключами.
fn forbidden(dir: &Path) -> bool {
    let real = |p: std::path::PathBuf| p.canonicalize().unwrap_or(p);
    let data = real(crate::paths::data_dir());
    let home = directories::UserDirs::new().map(|u| real(u.home_dir().to_path_buf()));
    data.starts_with(dir)
        || home.is_some_and(|h| h.starts_with(dir))
        || dir.starts_with(&data) && !dir.starts_with(data.join("agent").join("sandbox"))
        || dir.components().any(|c| KEY_FOLDERS.iter().any(|k| c.as_os_str() == *k))
}

/// Файлы проекта: без служебных папок и того, что в .gitignore. Секреты и крупные файлы называются в `skipped`.
fn collect(dir: &Path) -> anyhow::Result<(Vec<File>, Vec<String>)> {
    let ours = gitconnect::secrets();
    // к связке ключей из окружения нейросети не обращаемся: ключи узнаём по виду
    let looks_secret = regex::bytes::Regex::new(KEY_PATTERNS).expect("шаблон ключей");
    let (mut files, mut skipped, mut total) = (Vec::new(), Vec::new(), 0u64);
    let walk = ignore::WalkBuilder::new(dir)
        .hidden(false)
        .parents(false)
        .ignore(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        // `.git` бывает и файлом (дополнительная рабочая копия)
        .filter_entry(|e| e.depth() == 0 || !(e.file_name() == ".git" || e.file_type().map(|t| t.is_dir()).unwrap_or(false) && ["target", "node_modules"].iter().any(|d| e.file_name() == *d)))
        .build();
    for e in walk {
        let e = e?;
        // ссылки не разворачиваем: они могут вести за пределы проекта
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let rel = e.path().strip_prefix(dir)?.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/");
        let meta = e.metadata()?;
        let in_key_folder = rel.split('/').any(|p| KEY_FOLDERS.contains(&p));
        if in_key_folder || secret_name(&e.file_name().to_string_lossy()) || meta.len() > MAX_FILE {
            skipped.push(rel);
            continue;
        }
        let bytes = std::fs::read(e.path())?;
        if looks_secret.is_match(&bytes) || ours.iter().any(|s| bytes.windows(s.len()).any(|w| w == s.as_bytes())) {
            skipped.push(rel);
            continue;
        }
        total += bytes.len() as u64;
        if files.len() >= MAX_FILES || total > MAX_TOTAL {
            return refused(format!("В папке слишком много файлов (больше {} штук или {} МБ). Укажите папку самого проекта или добавьте лишнее в .gitignore", MAX_FILES, MAX_TOTAL >> 20));
        }
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        files.push(File { path: rel, bytes, executable });
    }
    if files.is_empty() {
        return refused("В папке нет файлов для отправки");
    }
    Ok((files, skipped))
}

/// Имя репозитория из имени папки: русские буквы переводятся латиницей. None, если имя так не составить.
fn repo_name(raw: &str) -> Option<String> {
    const RU: [&str; 32] = ["a", "b", "v", "g", "d", "e", "zh", "z", "i", "y", "k", "l", "m", "n", "o", "p", "r", "s", "t", "u", "f", "h", "ts", "ch", "sh", "sch", "", "y", "", "e", "yu", "ya"];
    let mut s = String::new();
    for c in raw.chars() {
        let low = c.to_lowercase().next().unwrap_or(c);
        let latin = match low {
            'а'..='я' => RU[low as usize - 'а' as usize],
            'ё' => "e",
            'і' => "i",
            'ў' => "u",
            _ if allowed(c) => {
                s.push(c);
                continue;
            }
            // другая письменность: одинаковые прочерки смешали бы разные проекты
            _ if c.is_alphanumeric() => return None,
            _ => "-",
        };
        if c.is_uppercase() {
            let mut it = latin.chars();
            s.extend(it.next().map(|f| f.to_ascii_uppercase()));
            s.extend(it);
        } else {
            s.push_str(latin);
        }
    }
    let s = s.trim_matches(|c| c == '-' || c == '.').to_string();
    (!s.is_empty()).then_some(s)
}

fn allowed(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._-".contains(c)
}

fn history() -> std::path::PathBuf {
    crate::paths::data_dir().join("published.json")
}

fn published(dir: &str, target: &str) -> bool {
    let v: Value = std::fs::read_to_string(history()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    v[dir].as_array().map(|a| a.iter().any(|x| x == target)).unwrap_or(false)
}

fn remember(dir: &str, target: &str) -> anyhow::Result<()> {
    if published(dir, target) {
        return Ok(());
    }
    let mut v: Value = std::fs::read_to_string(history()).ok().and_then(|t| serde_json::from_str(&t).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    match v[dir].as_array_mut() {
        Some(a) => a.push(json!(target)),
        None => v[dir] = json!([target]),
    }
    std::fs::write(history(), v.to_string())?;
    Ok(())
}

pub async fn publish(dir: &Path, opt: Options) -> anyhow::Result<Done> {
    let host = match opt.to.or_else(|| Host::ALL.into_iter().find(|h| gitconnect::login(*h).is_some())) {
        Some(h) => h,
        None => return refused("Подключите GitHub или GitLab: кнопка «Подключить» в программе или steam-workers connect github"),
    };
    let dir = dir.canonicalize().map_err(|_| crate::errors::SwError::Refused(format!("Папка не найдена: {}", dir.display())))?;
    if !dir.is_dir() {
        return refused("Нужна папка проекта, а не файл");
    }
    if forbidden(&dir) {
        return refused("Эту папку отправлять нельзя: внутри личные файлы, ключи или данные программы. Укажите папку самого проекта");
    }
    let token = gitconnect::access_token(host).await?;
    let (files, mut skipped) = collect(&dir)?;
    let me = gitconnect::login(host).unwrap_or_default();
    let folder = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let Some(wanted) = opt.name.clone().or_else(|| repo_name(&folder)) else {
        return refused(format!("Из имени папки «{}» не получается имя репозитория. Задайте его: --name латиницей", folder));
    };
    let (owner, name) = match wanted.rsplit_once('/') {
        Some((o, n)) => (o.to_string(), n.to_string()),
        None => (me.clone(), wanted.clone()),
    };
    let clean = |s: &str| s.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && p.chars().all(allowed));
    if !clean(&owner) || !clean(&name) {
        return refused("Имя репозитория: латинские буквы, цифры, точка, минус, подчёркивание");
    }
    let message = opt.message.clone().unwrap_or_else(|| "Обновление из Cosmo Coder".into());
    let dir_key = dir.display().to_string();
    let target_key = format!("{}:{}/{}", host.id(), owner, name).to_lowercase();
    let target = Target { host, token: &token, own: owner.eq_ignore_ascii_case(&me), owner, name, public: opt.public, message, confirmed: opt.existing, dir_key, target_key };
    let sent = match host {
        Host::GitHub => target.github(files).await?,
        Host::GitLab => target.gitlab(files).await?,
    };
    skipped.extend(sent.clashes);
    Ok(Done { url: sent.url, files: sent.files, skipped, created: sent.created, private: sent.private })
}

struct Sent {
    url: String,
    files: usize,
    clashes: Vec<String>,
    created: bool,
    private: bool,
}

/// Файл нельзя положить туда, где в репозитории папка, и наоборот: это удалило бы прежнее содержимое.
fn clashes(path: &str, files: &HashMap<String, Remote>, folders: &HashSet<String>) -> bool {
    folders.contains(path) || path.match_indices('/').any(|(i, _)| files.contains_key(&path[..i]))
}

struct Remote {
    sha: String,
    mode: String,
}

struct Target<'a> {
    host: Host,
    token: &'a str,
    owner: String,
    name: String,
    /// владелец — сам пользователь: только тогда можно создать репозиторий
    own: bool,
    public: bool,
    message: String,
    /// пользователь сейчас сам разрешил писать в уже существующий репозиторий
    confirmed: bool,
    dir_key: String,
    target_key: String,
}

impl Target<'_> {
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> anyhow::Result<Reply> {
        api(self.host, method, path, self.token, body.as_ref()).await
    }
    async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.call(Method::GET, path, None).await?.ok()
    }
    async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.call(Method::POST, path, Some(body)).await?.ok()
    }
    fn must_exist(&self) -> anyhow::Result<()> {
        if self.own {
            return Ok(());
        }
        refused(format!("Репозиторий {}/{} не найден. В чужой группе создайте его сначала на сайте", self.owner, self.name))
    }
    /// Согласие на запись в существующий репозиторий; запоминается для этой папки и того, открыт он или закрыт:
    /// если закрытый репозиторий стал открытым, спрашиваем заново.
    fn allow(&self, created: bool, private: bool) -> anyhow::Result<()> {
        let key = format!("{}:{}", self.target_key, if private { "closed" } else { "open" });
        if !created && !self.confirmed && !published(&self.dir_key, &key) {
            return refused(format!(
                "Репозиторий {}/{} уже есть ({}), и эта папка в него в таком виде ещё не отправлялась. Если это он, добавьте --existing, иначе задайте другое имя: --name",
                self.owner,
                self.name,
                if private { "закрытый" } else { "открытый" }
            ));
        }
        remember(&self.dir_key, &key)
    }

    async fn github(&self, files: Vec<File>) -> anyhow::Result<Sent> {
        let repo = format!("/repos/{}/{}", self.owner, self.name);
        let found = self.call(Method::GET, &repo, None).await?;
        let created = found.code == 404;
        let info = if created {
            self.must_exist()?;
            self.post("/user/repos", json!({"name": self.name, "private": !self.public, "auto_init": true})).await?
        } else {
            found.ok()?
        };
        let private = info["private"].as_bool().unwrap_or(false);
        self.allow(created, private)?;
        let branch = info["default_branch"].as_str().unwrap_or("main").to_string();
        let ref_path = format!("{}/git/ref/heads/{}", repo, branch);
        let mut head = self.call(Method::GET, &ref_path, None).await?;
        if matches!(head.code, 404 | 409) {
            // пустой репозиторий: первую ветку через git-данные создать нельзя, создаём первым файлом
            let readme = base64::engine::general_purpose::STANDARD.encode(format!("# {}\n", self.name));
            self.call(Method::PUT, &format!("{}/contents/README.md", repo), Some(json!({"message": "README", "content": readme}))).await?.ok()?;
            head = self.call(Method::GET, &ref_path, None).await?;
        }
        let head = sha_of(&head.ok()?["object"])?;
        let base = sha_of(&self.get(&format!("{}/git/commits/{}", repo, head)).await?["tree"])?;
        let listed = self.call(Method::GET, &format!("{}/git/trees/{}?recursive=1", repo, base), None).await?;
        let listed = if listed.code == 404 { Value::Null } else { listed.ok()? };
        let (mut present, mut folders) = (HashMap::new(), HashSet::new());
        for e in listed["tree"].as_array().into_iter().flatten() {
            let path = e["path"].as_str().unwrap_or_default().to_string();
            if e["type"] == "tree" {
                folders.insert(path);
            } else {
                present.insert(path, Remote { sha: e["sha"].as_str().unwrap_or_default().to_string(), mode: e["mode"].as_str().unwrap_or("100644").to_string() });
            }
        }
        let url = info["html_url"].as_str().unwrap_or_default().to_string();
        let (mut entries, mut skipped) = (Vec::new(), Vec::new());
        for f in files {
            if clashes(&f.path, &present, &folders) {
                skipped.push(format!("{} (в репозитории на этом месте папка или файл)", f.path));
                continue;
            }
            let old = present.get(&f.path);
            // на Windows права запуска не видны: сохраняем те, что уже в репозитории
            let mode = match old {
                Some(o) if cfg!(not(unix)) => o.mode.clone(),
                _ => if f.executable { "100755" } else { "100644" }.to_string(),
            };
            if old.map(|o| o.sha == f.blob_sha() && o.mode == mode).unwrap_or(false) {
                continue;
            }
            // текст кладём прямо в дерево (один запрос на всё), двоичное загружаем по одному
            let entry = match std::str::from_utf8(&f.bytes) {
                Ok(text) if !text.contains('\0') => json!({"path": f.path, "mode": mode, "type": "blob", "content": text}),
                _ => {
                    let blob = self.post(&format!("{}/git/blobs", repo), json!({"content": f.base64(), "encoding": "base64"})).await?;
                    json!({"path": f.path, "mode": mode, "type": "blob", "sha": sha_of(&blob)?})
                }
            };
            entries.push(entry);
        }
        let mut sent = Sent { url, files: entries.len(), clashes: skipped, created, private };
        if entries.is_empty() {
            return Ok(sent); // всё уже отправлено
        }
        let tree = sha_of(&self.post(&format!("{}/git/trees", repo), json!({"base_tree": base, "tree": entries})).await?)?;
        if tree == base {
            sent.files = 0;
            return Ok(sent);
        }
        let commit = sha_of(&self.post(&format!("{}/git/commits", repo), json!({"message": self.message, "tree": tree, "parents": [head]})).await?)?;
        self.call(Method::PATCH, &format!("{}/git/refs/heads/{}", repo, branch), Some(json!({"sha": commit, "force": false}))).await?.ok()?;
        Ok(sent)
    }

    async fn gitlab(&self, files: Vec<File>) -> anyhow::Result<Sent> {
        let found = self.call(Method::GET, &format!("/projects/{}%2F{}", self.owner.replace('/', "%2F"), self.name), None).await?;
        let created = found.code == 404;
        let info = if created {
            self.must_exist()?;
            let visibility = if self.public { "public" } else { "private" };
            self.post("/projects", json!({"name": self.name, "path": self.name, "visibility": visibility, "initialize_with_readme": true})).await?
        } else {
            found.ok()?
        };
        let private = if created { !self.public } else { info["visibility"] == "private" };
        self.allow(created, private)?;
        let id = info["id"].as_u64().ok_or_else(|| network("GitLab не вернул номер проекта"))?;
        let branch = info["default_branch"].as_str().unwrap_or("main").to_string();
        let (mut present, mut folders) = (HashMap::new(), HashSet::new());
        let mut page = Some("1".to_string());
        while let Some(p) = page {
            let r = self.call(Method::GET, &format!("/projects/{}/repository/tree?recursive=true&per_page=100&page={}", id, p), None).await?;
            if r.code == 404 {
                break; // пустой репозиторий
            }
            page = r.next_page.clone();
            for e in r.ok()?.as_array().into_iter().flatten() {
                let path = e["path"].as_str().unwrap_or_default().to_string();
                if e["type"] == "tree" {
                    folders.insert(path);
                } else {
                    present.insert(path, Remote { sha: e["id"].as_str().unwrap_or_default().to_string(), mode: String::new() });
                }
            }
        }
        let (mut actions, mut skipped) = (Vec::new(), Vec::new());
        for f in files {
            if clashes(&f.path, &present, &folders) {
                skipped.push(format!("{} (в репозитории на этом месте папка или файл)", f.path));
                continue;
            }
            let action = match present.get(&f.path) {
                Some(o) if o.sha == f.blob_sha() => continue,
                Some(_) => "update",
                None => "create",
            };
            actions.push(json!({"action": action, "file_path": f.path, "content": f.base64(), "encoding": "base64", "execute_filemode": f.executable}));
        }
        let sent = Sent { url: info["web_url"].as_str().unwrap_or_default().to_string(), files: actions.len(), clashes: skipped, created, private };
        if !actions.is_empty() {
            self.post(&format!("/projects/{}/repository/commits", id), json!({"branch": branch, "commit_message": self.message, "actions": actions})).await?;
        }
        Ok(sent)
    }
}

/// Хеш из ответа сайта; без него продолжать нельзя.
fn sha_of(v: &Value) -> anyhow::Result<String> {
    v["sha"].as_str().filter(|s| !s.is_empty()).map(String::from).ok_or_else(|| network("Сайт ответил без хеша. Повторите отправку"))
}
