//! Ход «Бум Бум»: выборщик и проверка по шагам. Единственное место модуля, которое ходит в сеть.
//! Перед шагом: одна проверка за раз, согласие, ключ с лимитом трат, предохранитель, дневной остаток.
//! После шага: `verify_spend`.
use std::path::Path;
use std::sync::Arc;

use super::env::Env;
use super::intake::{self, Candidate, Query};
use super::prompt::{self, Label, Why};
use super::report::{self, Fact, Report, Source};
use super::{FactsError, search};
use crate::chain::{self, MEASURED_MODEL};
use crate::errors::SwError;
use crate::launch;
use crate::openrouter::{self, KeyInfo};
use crate::router::{self, CallFail, FactsProfile, Inner};

/// Утверждений в одной проверке не больше.
const MAX_QUERIES: usize = 5;
/// Худший случай на один вызов модели: две попытки.
const PER_CALL: u64 = 2;

/// Замок «идёт проверка»: держится, пока жив (`facts/busy.lock`).
pub struct Busy {
    _lock: std::fs::File,
}

impl Drop for Busy {
    // Явно снимаем замок: копия дескриптора в только что запущенном дочернем процессе
    // иначе держит его после закрытия нашего файла, и следующая проверка видит «занято».
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self._lock);
    }
}

/// `Ok(None)` — замок держит другая проверка. Создаёт папки `facts/` и `facts/reports/`.
pub fn try_busy(env: &Env) -> Result<Option<Busy>, FactsError> {
    let io = |e: std::io::Error| FactsError::Io(format!("Папка проверки недоступна: {e}"));
    std::fs::create_dir_all(report::reports_dir(env)).map_err(io)?;
    let file = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(env.data_dir.join("facts").join("busy.lock")).map_err(io)?;
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(Some(Busy { _lock: file })),
        Err(e) if e.raw_os_error().is_some() && e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(io(e)),
    }
}

/// Отказ предохранителя — `Halted`, сеть — `Network`, прочее (запись состояния) — `Io`.
fn guard_error(e: anyhow::Error) -> FactsError {
    match e.downcast_ref::<SwError>() {
        Some(SwError::Halted(_)) => FactsError::Halted,
        Some(SwError::Network(why)) => FactsError::Network(why.clone()),
        _ => FactsError::Io(e.to_string()),
    }
}

/// Модель бесплатная по имени (то же правило, что у `facts_call`), иначе отказ без сети.
fn free_model(model: &str) -> Result<(), FactsError> {
    if model.ends_with(":free") && chain::is_allowed_model(model) { Ok(()) } else { Err(FactsError::Call(CallFail::NotFree)) }
}

/// Перед шагом с `calls` вызовами модели: ключ с лимитом трат, предохранитель, известный остаток не меньше `2 × calls`.
async fn before_step(inner: &Arc<Inner>, calls: u64) -> Result<KeyInfo, FactsError> {
    let info = openrouter::key_info(&inner.client, &inner.cfg.upstream, &inner.cfg.key).await.map_err(|e| FactsError::Network(e.to_string()))?;
    if !launch::has_spend_cap(&info) {
        return Err(FactsError::NoSpendCap);
    }
    // стоп расхода — `Halted`, прочее (запись состояния) — `Io`
    launch::note_usage(&inner.cfg.store, &info).map_err(guard_error)?;
    let need = PER_CALL * calls;
    if let Some(left) = info.free_remaining
        && left < need
    {
        return Err(FactsError::LowQuota { need, left });
    }
    Ok(info)
}

/// После шага: пауза `spend_pause`, расход ключа заново. Рост против `usage_before` (он в памяти, правка файла
/// состояния его не меняет) или против базы в `Store` ставит `halt`.
pub async fn verify_spend(inner: &Arc<Inner>, env: &Env, usage_before: f64) -> anyhow::Result<()> {
    tokio::time::sleep(env.spend_pause).await;
    let info = openrouter::key_info(&inner.client, &inner.cfg.upstream, &inner.cfg.key).await?;
    if info.usage - usage_before > 1e-9 {
        inner.cfg.store.update(|s| s.halt = true)?;
        return Err(SwError::Halted("Расход ключа вырос. Всё остановлено ради вашей безопасности.".into()).into());
    }
    launch::note_usage(&inner.cfg.store, &info)
}

/// Выборщик: утверждения из файла, который человек видел (тот же хеш согласия). Один вызов модели.
pub async fn extract(inner: &Arc<Inner>, env: &Env, file: &Path, consent: &str, model: &str) -> Result<Vec<Candidate>, FactsError> {
    let _busy = try_busy(env)?.ok_or(FactsError::Busy)?;
    // без поиска проверка всё равно не пойдёт: отказ до любого обращения наружу
    search::available(env).map_err(FactsError::SearchOff)?;
    let scanner = env.scanner();
    let prepared = intake::read_file(&scanner, file).map_err(FactsError::File)?;
    if intake::consent_hash(&prepared, model) != consent {
        return Err(FactsError::ConsentChanged);
    }
    free_model(model)?;
    let info = before_step(inner, 1).await?;
    // модели уходит только имя файла, без пути
    let (system, user) = prompt::extract_prompt(&prepared.name, &prepared.text, &prompt::nonce());
    let answer = router::facts_call(inner, model, &FactsProfile::default(), &system, &user).await;
    // расход проверяется при любом исходе вызова: запрос мог уйти
    verify_spend(inner, env, info.usage).await.map_err(guard_error)?;
    let answer = answer.map_err(FactsError::Call)?;
    let items = prompt::parse_extract(&answer.text, answer.finish_reason.as_deref()).ok_or(FactsError::ExtractorFailed)?;
    if items.is_empty() {
        return Err(FactsError::NothingToCheck);
    }
    let private = intake::private_names(&intake::project_of(env, file));
    let found = intake::candidates(&items, &prepared, &scanner, &private);
    if found.is_empty() {
        return Err(FactsError::NothingToCheck); // все утверждения оказались с секретом
    }
    Ok(found)
}

/// Строки для поиска: 1–5, каждая по правилам фразы. В тексте отказа строки нет (в ней мог быть секрет).
fn checked_texts(env: &Env, queries: &[Query]) -> Result<Vec<String>, FactsError> {
    if queries.is_empty() {
        return Err(FactsError::BadQuery("Нечего искать: строк нет".into()));
    }
    if queries.len() > MAX_QUERIES {
        return Err(FactsError::BadQuery(format!("Строк для поиска больше {MAX_QUERIES}")));
    }
    let scanner = env.scanner();
    queries.iter().enumerate().map(|(i, q)| intake::phrase(&scanner, &q.text).map_err(|why| FactsError::BadQuery(format!("Строка {}: {why}", i + 1)))).collect()
}

/// Проверка: на каждое утверждение поиск и один вызов проверяющего. Отчёт сохраняется и объявляется
/// `progress("report <id>")` до `verify_spend`; если она остановит работу, ошибка вернётся, а отчёт останется.
pub async fn check(
    inner: &Arc<Inner>,
    env: &Env,
    source: Source,
    queries: &[Query],
    consent: &str,
    model: &str,
    progress: &(dyn Fn(&str) + Send + Sync),
) -> Result<Report, FactsError> {
    let _busy = try_busy(env)?.ok_or(FactsError::Busy)?;
    search::available(env).map_err(FactsError::SearchOff)?;
    if intake::queries_hash(queries, model) != consent {
        return Err(FactsError::ConsentChanged);
    }
    let texts = checked_texts(env, queries)?;
    free_model(model)?;
    let info = before_step(inner, queries.len() as u64).await?;

    // только этот клиент: он не идёт за перенаправлением, ключ поиска не уходит на чужой адрес
    let client = search::client();
    let profile = FactsProfile::default();
    let (mut facts, mut requests, mut stopped) = (Vec::with_capacity(texts.len()), 0u32, None::<String>);
    for (i, (q, text)) in queries.iter().zip(texts).enumerate() {
        let fact = |label: Label, pages: Vec<String>| Fact { claim: text.clone(), line: q.line.clone(), label, pages, search_errors: Vec::new() };
        if stopped.is_none() && inner.cfg.store.load().halt {
            stopped = Some(FactsError::Halted.to_string());
        }
        if let Some(why) = &stopped {
            facts.push(fact(Label::Unchecked(Why::NotRun(why.clone())), Vec::new()));
            continue;
        }
        progress(&format!("claim {}/{}", i + 1, queries.len()));
        // причины неудачи поиска — строки без ключа и без адресов; одинаковые не повторяются
        let (pages, errors) = match search::search(&client, env, &text).await {
            Ok(f) => (f.pages, f.errors),
            Err(why) => (Vec::new(), vec![why]),
        };
        let urls: Vec<String> = pages.iter().map(|p| p.url.clone()).collect();
        if pages.is_empty() {
            let mut search_errors: Vec<String> = Vec::new();
            for e in errors {
                if !search_errors.contains(&e) {
                    search_errors.push(e);
                }
            }
            facts.push(Fact { search_errors, ..fact(Label::Unchecked(Why::SearchUnavailable), urls) });
            continue;
        }
        let (system, user) = prompt::check_prompt(&text, &pages, &prompt::nonce());
        requests += 1;
        let label = match router::facts_call(inner, model, &profile, &system, &user).await {
            Ok(a) => prompt::parse_check(&a.text, a.finish_reason.as_deref(), &pages),
            Err(CallFail::Failed(_) | CallFail::NotFree) => Label::Unchecked(Why::CheckerFailed),
            Err(fail) => {
                let why = FactsError::Call(fail).to_string();
                stopped = Some(why.clone());
                Label::Unchecked(Why::NotRun(why))
            }
        };
        facts.push(fact(label, urls));
    }

    let report = Report {
        id: prompt::nonce(),
        created: crate::state::iso_utc(),
        source,
        model: model.to_string(),
        measured: model == MEASURED_MODEL,
        facts,
        remaining_before: info.free_remaining,
        requests,
        stopped,
    };
    let saved = report.save(env).map_err(|e| FactsError::Io(format!("Отчёт не сохранился: {e}")));
    if saved.is_ok() {
        progress(&format!("report {}", report.id));
    }
    // расход проверяется и тогда, когда отчёт не сохранился: запросы уже ушли
    let spent = verify_spend(inner, env, info.usage).await.map_err(guard_error);
    match (saved, spent) {
        (_, Err(FactsError::Halted)) => Err(FactsError::Halted),
        (Err(e), _) | (_, Err(e)) => Err(e),
        (Ok(()), Ok(())) => Ok(report),
    }
}
