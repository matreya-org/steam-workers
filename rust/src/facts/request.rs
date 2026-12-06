//! Заявки «Бум Бум» из чата: помощник просит проверить файл, окно спрашивает человека, человек решает, что передать.
//! Здесь только файлы заявок; ни сеть, ни хранилища ключей не трогаются.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::env::Env;
use super::intake::{reparse_point, MAX_FILE};
use super::prompt::{nonce, Label};
use super::report::{valid_id, Report, DISCLAIMER};
use crate::secrets::{in_key_folder, secret_name};
use crate::state::now_secs;

/// Сколько заявка ждёт человека.
pub const WAIT_TTL_SECS: f64 = 1800.0;
/// Отметка «приложение запущено» моложе этого считается живой.
pub const ALIVE_SECS: f64 = 15.0;
/// Больше ждущих заявок не принимается: помощник в цикле не завалит окно.
pub const MAX_WAITING: usize = 10;

/// Утверждение в переданном тексте не длиннее этого (знаков Unicode).
const MAX_CLAIM: usize = 300;
const NO_ADDRESS: &str = "[адрес убран]";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Declined,
    Running,
    Interrupted,
    Failed,
    Done,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Request {
    /// 16 знаков `[0-9a-f]`, он же имя файла заявки.
    pub id: String,
    /// Канонический путь внутри рабочей папки.
    pub file: PathBuf,
    /// Секунды от 1970 года.
    pub created: f64,
    pub state: State,
    /// Какой запуск приложения взял заявку.
    pub owner: Option<String>,
    /// Номер отчёта.
    pub report: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Alive {
    instance: String,
    time: f64,
}

fn facts_dir(env: &Env) -> PathBuf {
    env.data_dir.join("facts")
}

fn requests_dir(env: &Env) -> PathBuf {
    facts_dir(env).join("requests")
}

fn shared_dir(env: &Env) -> PathBuf {
    facts_dir(env).join("shared")
}

fn alive_file(env: &Env) -> PathBuf {
    facts_dir(env).join("alive.json")
}

/// Во временный файл рядом (имя с номером процесса) и `rename`: читатель видит либо старое, либо новое целиком.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("нет папки"))?;
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Файл годится для заявки: обычный, не ссылка, до 60 КБ, не секретный, строго внутри рабочей папки.
/// Возвращает канонический путь. Содержимое не читается.
pub(super) fn check_file(env: &Env, file: &Path) -> Result<PathBuf, String> {
    const SECRET: &str = "файл похож на секретный";
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if secret_name(&name) || in_key_folder(file) || env.scanner().has_secret(&name) {
        return Err(SECRET.into());
    }
    let meta = std::fs::symlink_metadata(file).map_err(|_| "файла нет или он не открылся".to_string())?;
    if !meta.file_type().is_file() || reparse_point(&meta) {
        return Err("это ссылка или не обычный файл".into());
    }
    let real = file.canonicalize().map_err(|_| "файла нет или он не открылся".to_string())?;
    let ws = env.workspace.canonicalize().map_err(|_| "рабочей папки нет".to_string())?;
    if real == ws || !real.starts_with(&ws) {
        return Err("файл должен лежать внутри рабочей папки".into());
    }
    let real_name = real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if secret_name(&real_name) || in_key_folder(&real) {
        return Err(SECRET.into());
    }
    if meta.len() > MAX_FILE as u64 {
        return Err("файл больше 60 КБ".into());
    }
    Ok(real)
}

fn save(env: &Env, r: &Request) -> anyhow::Result<()> {
    anyhow::ensure!(valid_id(&r.id), "неверный номер заявки");
    write_atomic(&requests_dir(env).join(format!("{}.json", r.id)), &serde_json::to_vec_pretty(r)?)?;
    Ok(())
}

/// Заявка по номеру; номер внутри должен совпадать с именем файла, иначе её нет.
fn load(env: &Env, id: &str) -> Option<Request> {
    if !valid_id(id) {
        return None;
    }
    let raw = std::fs::read(requests_dir(env).join(format!("{id}.json"))).ok()?;
    let r: Request = serde_json::from_slice(&raw).ok()?;
    (r.id == id).then_some(r)
}

/// Все заявки, которые не выглядят подделкой: номер по правилам и равен имени файла, не «ждёт» — значит есть владелец.
/// Файл заявки здесь не проверяется.
fn all(env: &Env) -> Vec<Request> {
    let Ok(dir) = std::fs::read_dir(requests_dir(env)) else {
        return Vec::new();
    };
    let mut out: Vec<Request> = dir
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(String::from))
        .filter_map(|id| load(env, &id))
        .filter(|r| r.state == State::Waiting || r.owner.is_some())
        .collect();
    out.sort_by(|a, b| a.created.total_cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
    out
}

/// «Ждёт» и ещё не устарела (заявка из будущего тоже не годится: иначе она не устаревала бы никогда).
fn fresh_waiting(r: &Request, now: f64) -> bool {
    r.state == State::Waiting && r.created <= now + ALIVE_SECS && now - r.created <= WAIT_TTL_SECS
}

/// Заявка на проверку файла. Ничего никуда не отправляет.
pub fn create(env: &Env, file: &Path) -> anyhow::Result<Request> {
    let file = check_file(env, file).map_err(anyhow::Error::msg)?;
    let now = now_secs();
    if all(env).iter().filter(|r| fresh_waiting(r, now)).count() >= MAX_WAITING {
        anyhow::bail!("Заявок ждёт уже {MAX_WAITING}. Разберите их в окне Cosmo Coder");
    }
    let id = loop {
        let id = nonce();
        if !requests_dir(env).join(format!("{id}.json")).exists() {
            break id;
        }
    };
    let r = Request { id, file, created: now_secs(), state: State::Waiting, owner: None, report: None };
    save(env, &r)?;
    Ok(r)
}

/// Что показать человеку: «ждёт» не старше 30 минут и «идёт». Файл каждой заявки проверяется заново,
/// неподходящие и поддельные не показываются (и не удаляются).
pub fn pending(env: &Env) -> Vec<Request> {
    let now = now_secs();
    all(env)
        .into_iter()
        .filter(|r| fresh_waiting(r, now) || r.state == State::Running)
        .filter_map(|mut r| {
            r.file = check_file(env, &r.file).ok()?;
            Some(r)
        })
        .collect()
}

/// Заявка по номеру как записана: файл не проверяется (окно следит за своей идущей заявкой).
pub fn get(env: &Env, id: &str) -> Option<Request> {
    load(env, id)
}

/// Что окно показывает: `pending` и «прервана» с годным файлом, по времени создания.
pub fn open(env: &Env) -> Vec<Request> {
    let mut out = pending(env);
    out.extend(all(env).into_iter().filter(|r| r.state == State::Interrupted).filter_map(|mut r| {
        r.file = check_file(env, &r.file).ok()?;
        Some(r)
    }));
    out.sort_by(|a, b| a.created.total_cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
    out
}

/// Замок «Бум Бум открыт в этом окне»: держится, пока жив (`facts/window.lock`).
pub struct WindowLock {
    lock: std::fs::File,
}

impl Drop for WindowLock {
    // явно, как у run::Busy: копия дескриптора в дочернем процессе иначе держит замок дольше нас
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.lock);
    }
}

/// `Ok(None)` — замок держит другое окно.
pub fn window_lock(env: &Env) -> std::io::Result<Option<WindowLock>> {
    std::fs::create_dir_all(facts_dir(env))?;
    let file = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(facts_dir(env).join("window.lock"))?;
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(Some(WindowLock { lock: file })),
        Err(e) if e.raw_os_error().is_some() && e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e),
    }
}

/// Новое состояние заявки. `owner` и `report` меняются, только если переданы. Без владельца пишется лишь «ждёт».
pub fn set_state(env: &Env, id: &str, state: State, owner: Option<&str>, report: Option<&str>) -> anyhow::Result<()> {
    let mut r = load(env, id).ok_or_else(|| anyhow::anyhow!("заявки нет"))?;
    if let Some(rep) = report {
        anyhow::ensure!(valid_id(rep), "неверный номер отчёта");
        r.report = Some(rep.to_string());
    }
    if let Some(o) = owner {
        r.owner = Some(o.to_string());
    }
    anyhow::ensure!(state == State::Waiting || r.owner.is_some(), "у заявки нет владельца");
    r.state = state;
    save(env, &r)
}

/// Отметка «приложение запущено»: окно ставит её регулярно.
pub fn heartbeat(env: &Env, instance: &str) -> std::io::Result<()> {
    let mark = serde_json::to_vec(&Alive { instance: instance.to_string(), time: now_secs() })?;
    write_atomic(&alive_file(env), &mark)
}

fn alive_mark(env: &Env) -> Option<Alive> {
    let mark: Alive = serde_json::from_slice(&std::fs::read(alive_file(env)).ok()?).ok()?;
    let age = now_secs() - mark.time;
    (age < ALIVE_SECS && age > -ALIVE_SECS).then_some(mark)
}

/// Отметка моложе 15 секунд.
pub fn app_alive(env: &Env) -> bool {
    alive_mark(env).is_some()
}

/// При запуске окна под его замком: «идёт» у любого другого запуска становится «прервана». Живая отметка
/// не учитывается: раз замок наш, другого живого окна нет (упавшее окно могло отметиться секунды назад).
pub fn recover(env: &Env, _lock: &WindowLock, instance: &str) {
    for r in all(env) {
        let Some(owner) = r.owner.as_deref() else { continue };
        if r.state == State::Running && owner != instance {
            if let Err(e) = set_state(env, &r.id, State::Interrupted, None, None) {
                eprintln!("Заявка {} не отмечена прерванной: {e}", r.id);
            }
        }
    }
}

/// Невидимые символы формата (категория Unicode Cf: направление текста, нулевой ширины, мягкий перенос и др.).
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}' | '\u{070f}' | '\u{0890}'..='\u{0891}' | '\u{08e2}'
        | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}')
}

/// Утверждение для чата: без управляющих и невидимых символов и обратных кавычек; кавычки «, » и " — это ';
/// адреса убраны, не длиннее 300 знаков (обрезанное кончается «…»).
fn clean(s: &str) -> String {
    let plain: String = s
        .chars()
        .filter(|c| *c != '`' && !invisible(*c))
        .map(|c| match c {
            '«' | '»' | '"' => '\'',
            // разделители строки и абзаца — как перевод строки
            '\u{2028}' | '\u{2029}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let words: Vec<&str> = plain
        .split_whitespace()
        .map(|w| {
            let low = w.to_lowercase();
            if low.contains("://") || low.contains("www.") { NO_ADDRESS } else { w }
        })
        .collect();
    let text = words.join(" ");
    if text.chars().count() <= MAX_CLAIM {
        return text;
    }
    let mut cut: String = text.chars().take(MAX_CLAIM - 1).collect();
    cut.push('…');
    cut
}

/// Домен для чата: только `[a-z0-9.-]` и `[`, `]`, `:` (адрес IPv6), строчными; иначе `None` («источник: —»).
fn plain_host(host: &str) -> Option<String> {
    let host = host.to_ascii_lowercase();
    (!host.is_empty() && host.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'[' | b']' | b':'))).then_some(host)
}

/// Текст для чата из выбранных человеком утверждений (номера с 1, как в отчёте): метка и домен источника,
/// без цитат и полных адресов. Сохраняется для `shared`.
pub fn share(env: &Env, id: &str, picked: &[usize]) -> anyhow::Result<String> {
    let r = load(env, id).ok_or_else(|| anyhow::anyhow!("заявки нет"))?;
    let report_id = r.report.as_deref().ok_or_else(|| anyhow::anyhow!("у заявки ещё нет отчёта"))?;
    let rep = Report::load(env, report_id)?;
    anyhow::ensure!(!picked.is_empty(), "ничего не выбрано");
    anyhow::ensure!(picked.iter().all(|n| (1..=rep.facts.len()).contains(n)), "в отчёте нет утверждения с таким номером");
    let mut text = String::new();
    let mut done: Vec<usize> = Vec::new();
    for &n in picked {
        if done.contains(&n) {
            continue;
        }
        done.push(n);
        let fact = &rep.facts[n - 1];
        let source = match &fact.label {
            Label::Agrees { url, .. } | Label::Contradicts { url, .. } => reqwest::Url::parse(url).ok().and_then(|u| u.host_str().and_then(plain_host)).map(|host| match rep.link_number(url) {
                Some(k) => format!("{host} [{k}]"),
                None => host,
            }),
            Label::NotFound | Label::Unchecked(_) => None,
        };
        let source = source.unwrap_or_else(|| "—".to_string());
        text.push_str(&format!("{n}. «{}» — {}; источник: {source}\n", clean(&fact.claim), clean(&fact.label.title())));
    }
    text.push('\n');
    text.push_str(DISCLAIMER);
    write_atomic(&shared_dir(env).join(format!("{id}.txt")), text.as_bytes())?;
    Ok(text)
}

/// Что человек разрешил передать по заявке.
pub fn shared(env: &Env, id: &str) -> Option<String> {
    if !valid_id(id) {
        return None;
    }
    std::fs::read_to_string(shared_dir(env).join(format!("{id}.txt"))).ok()
}
