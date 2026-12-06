pub mod env;
pub mod flow;
pub mod intake;
pub mod prompt;
pub mod report;
pub mod request;
pub mod run;
pub mod search;
pub mod text;

use crate::router::CallFail;

/// Почему проверка «Бум Бум» не началась или не дошла до отчёта. Тексты — для человека.
#[derive(Clone, Debug, PartialEq)]
pub enum FactsError {
    Busy,
    Io(String),
    ConsentChanged,
    File(String),
    SearchOff(String),
    NoSpendCap,
    Network(String),
    Halted,
    LowQuota { need: u64, left: u64 },
    Call(CallFail),
    ExtractorFailed,
    NothingToCheck,
    BadQuery(String),
}

const HALTED: &str = "Предохранитель расходов сработал, проверка остановлена";

impl std::fmt::Display for FactsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FactsError::Busy => f.write_str("Уже идёт другая проверка, эта подождёт"),
            FactsError::Io(why) | FactsError::File(why) | FactsError::SearchOff(why) | FactsError::BadQuery(why) => f.write_str(why),
            FactsError::ConsentChanged => f.write_str("Файл или строки изменились после согласия. Посмотрите ещё раз"),
            FactsError::NoSpendCap => f.write_str("У ключа нет лимита трат, проверка не запускается"),
            FactsError::Network(why) => write!(f, "Нет связи с OpenRouter: {why}"),
            FactsError::Halted | FactsError::Call(CallFail::Halted) => f.write_str(HALTED),
            FactsError::LowQuota { need, left } => write!(f, "Бесплатных запросов на сегодня {left}, а нужно до {need}"),
            FactsError::Call(CallFail::DaySpent) => f.write_str("Бесплатные запросы на сегодня кончились"),
            FactsError::Call(CallFail::AccountLimit) => f.write_str("Лимит запросов аккаунта, попробуйте позже"),
            FactsError::Call(CallFail::KeyRefused(why)) => write!(f, "OpenRouter отказал: {why}"),
            FactsError::Call(CallFail::NotFree) => f.write_str("Модель не бесплатная"),
            FactsError::Call(CallFail::Failed(why)) => write!(f, "Модель не ответила: {why}"),
            FactsError::ExtractorFailed => f.write_str("Выборщик не отработал. Впишите фразу сами"),
            FactsError::NothingToCheck => f.write_str("Нечего проверять, впишите фразу сами"),
        }
    }
}

impl std::error::Error for FactsError {}
