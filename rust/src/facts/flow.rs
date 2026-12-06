//! Шаги «Бум Бум» для окна, без самого окна: строки для показа, запросы из отмеченных, проверка с отчётом
//! и после остановки, выбор файла в рабочей папке и состояния заявок помощника.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::chain::MEASURED_MODEL;
use crate::router::Inner;
use crate::secrets::{in_key_folder, secret_name};
use crate::state::now_secs;

use super::FactsError;
use super::env::Env;
use super::intake::{self, Candidate, MAX_FILE, Query};
use super::report::{Report, Source};
use super::request::{self, ALIVE_SECS, Request, State, WAIT_TTL_SECS};
use super::run;

/// Кому уходит текст: имя для согласия.
pub const PROVIDER: &str = "OpenRouter";
/// Файлов в списке выбора не больше этого.
const MAX_PROJECT_FILES: usize = 2000;
/// Глубина папок в списке выбора.
const MAX_DEPTH: usize = 6;

/// Строка для показа и правки: что искать, откуда в файле, отмечена ли для проверки, почему не отмечена.
#[derive(Clone, PartialEq, Debug)]
pub struct Line {
    pub text: String,
    pub line: Option<String>,
    pub checked: bool,
    pub note: Option<String>,
}

/// Своя фраза человека: те же правила, что для команды помощника.
pub fn phrase_line(env: &Env, text: &str) -> Result<Line, String> {
    intake::phrase(&env.scanner(), text).map(|text| Line { text, line: None, checked: true, note: None })
}

pub fn lines(c: Vec<Candidate>) -> Vec<Line> {
    c.into_iter().map(|c| Line { text: c.claim, line: Some(c.line), checked: c.checked, note: c.note }).collect()
}

/// Только отмеченные, текст как правил человек: проверку строк делает сама проверка.
pub fn queries(lines: &[Line]) -> Vec<Query> {
    lines.iter().filter(|l| l.checked).map(|l| Query { text: l.text.clone(), line: l.line.clone() }).collect()
}

/// Измеренная модель первой, дальше бесплатная цепочка без неё.
pub fn models(chain: &[String]) -> Vec<(String, bool)> {
    std::iter::once((MEASURED_MODEL.to_string(), true)).chain(chain.iter().filter(|m| *m != MEASURED_MODEL).map(|m| (m.clone(), false))).collect()
}

/// Файлы рабочей папки, которые можно показать для выбора: обычные, до 60 КБ, не секретные. По алфавиту.
pub fn project_files(env: &Env) -> Vec<PathBuf> {
    let scanner = env.scanner();
    let mut out = Vec::new();
    for e in intake::walker(&env.workspace).max_depth(Some(MAX_DEPTH)).build().flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let name = e.file_name().to_string_lossy();
        if secret_name(&name) || in_key_folder(e.path()) || scanner.has_secret(&name) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        if !meta.file_type().is_file() || intake::reparse_point(&meta) || meta.len() > MAX_FILE as u64 {
            continue;
        }
        out.push(e.into_path());
        if out.len() >= MAX_PROJECT_FILES {
            break;
        }
    }
    out.sort();
    out
}

/// Строка хода для человека; номер отчёта не показывается.
pub fn progress_text(line: &str) -> Option<String> {
    if line.starts_with("report ") {
        return None;
    }
    if let Some((i, n)) = line.strip_prefix("claim ").and_then(|r| r.split_once('/'))
        && i.parse::<u32>().is_ok()
        && n.parse::<u32>().is_ok()
    {
        return Some(format!("Утверждение {i} из {n}"));
    }
    Some(line.to_string())
}

/// Ссылку из отчёта можно открыть кликом, только если это страница в интернете (`http` или `https`).
pub fn web_link(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

/// Сработал предохранитель расходов: окно ставит общий флаг остановки.
pub fn is_halt(e: &FactsError) -> bool {
    matches!(e, FactsError::Halted | FactsError::Call(crate::router::CallFail::Halted))
}

/// Итог проверки: отчёт может быть и при ошибке (остановка после сохранения отчёта).
#[derive(Debug)]
pub struct Outcome {
    pub report: Option<Report>,
    pub error: Option<FactsError>,
}

pub async fn check(
    inner: &Arc<Inner>,
    env: &Env,
    source: Source,
    queries: &[Query],
    consent: &str,
    model: &str,
    progress: &(dyn Fn(&str) + Send + Sync),
) -> Outcome {
    let announced = Mutex::new(None::<String>);
    let relay = |s: &str| {
        if let Some(id) = s.strip_prefix("report ") {
            *announced.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_string());
        }
        progress(s);
    };
    match run::check(inner, env, source, queries, consent, model, &relay).await {
        Ok(report) => Outcome { report: Some(report), error: None },
        Err(error) => {
            let id = announced.into_inner().unwrap_or_else(|e| e.into_inner());
            Outcome { report: id.and_then(|id| Report::load(env, &id).ok()), error: Some(error) }
        }
    }
}

/// Окно берёт заявку помощника: «ждёт» (не устаревшая) или «прервана» становится «идёт» с этим владельцем.
pub fn take_request(env: &Env, id: &str, instance: &str) -> Result<Request, String> {
    const NONE: &str = "Заявки нет";
    let r = request::get(env, id).ok_or(NONE)?;
    match r.state {
        State::Waiting => {
            let now = now_secs();
            if r.created > now + ALIVE_SECS || now - r.created > WAIT_TTL_SECS {
                return Err("Заявка устарела: прошло больше 30 минут".into());
            }
        }
        // «прервана» без владельца — подделка; своя идущая — после «файл изменился» согласие показывается снова
        State::Interrupted if r.owner.is_some() => {}
        State::Running if r.owner.as_deref() == Some(instance) => {}
        State::Interrupted => return Err(NONE.into()),
        _ => return Err("Заявка уже не ждёт".into()),
    }
    request::check_file(env, &r.file)?;
    request::set_state(env, id, State::Running, Some(instance), None).map_err(|e| e.to_string())?;
    request::get(env, id).ok_or_else(|| NONE.to_string())
}

/// Номер отчёта — «готова», без номера — «ошибка». Только своя идущая заявка: если другое окно уже пометило её
/// «прервана», запоздалый итог её не трогает.
pub fn finish_request(env: &Env, id: &str, instance: &str, report: Option<&str>) -> anyhow::Result<()> {
    own_running(env, id, instance)?;
    match report {
        Some(rep) => request::set_state(env, id, State::Done, None, Some(rep)),
        None => request::set_state(env, id, State::Failed, None, None),
    }
}

/// Отклонить можно ждущую заявку или свою идущую.
pub fn decline_request(env: &Env, id: &str, instance: &str) -> anyhow::Result<()> {
    let r = request::get(env, id).ok_or_else(|| anyhow::anyhow!("Заявки нет"))?;
    if r.state != State::Waiting {
        own_running(env, id, instance)?;
    }
    request::set_state(env, id, State::Declined, Some(instance), None)
}

/// Итог проверки по заявке: с отчётом — «готова»; без отчёта наружу ничего не ушло, заявка остаётся «идёт»
/// (человек правит строки или отменяет).
pub fn settle_request(env: &Env, id: &str, instance: &str, out: &Outcome) -> anyhow::Result<()> {
    match &out.report {
        Some(r) => finish_request(env, id, instance, Some(&r.id)),
        None => Ok(()),
    }
}

fn own_running(env: &Env, id: &str, instance: &str) -> anyhow::Result<()> {
    let r = request::get(env, id).ok_or_else(|| anyhow::anyhow!("Заявки нет"))?;
    anyhow::ensure!(r.state == State::Running && r.owner.as_deref() == Some(instance), "Заявка уже не у этого окна");
    Ok(())
}
