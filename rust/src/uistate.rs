//! Что показывать в окне: чистые функции без самого окна, чтобы их можно было проверить тестами.
use crate::texts;

/// Где пользователь сейчас на пути «получить ключ → открыть программу для кода».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setup {
    NoKey,
    Checking,
    CheckFailed,
    NoLimit,
    Halted,
    Ready,
}

/// Отметка строки на странице «Состояние».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Ok,
    Bad,
    Unknown,
}

/// Предохранитель важнее всего; пока идёт первая проверка, программа не утверждает, что ключа нет.
pub fn setup(key_present: bool, checking: bool, limit_ok: Option<bool>, halted: bool) -> Setup {
    match limit_ok {
        _ if halted => Setup::Halted,
        None if checking => Setup::Checking,
        _ if !key_present => Setup::NoKey,
        Some(true) => Setup::Ready,
        Some(false) => Setup::NoLimit,
        None => Setup::CheckFailed,
    }
}

/// Три строки страницы «Состояние»: ключ, предел трат, предохранитель.
pub fn status_lines(key_present: bool, checking: bool, limit_ok: Option<bool>, halted: bool) -> Vec<(Mark, &'static str)> {
    let key = if key_present {
        (Mark::Ok, texts::STATUS_KEY_YES)
    } else if checking {
        (Mark::Unknown, texts::STATUS_KEY_CHECKING)
    } else {
        (Mark::Bad, texts::STATUS_KEY_NO)
    };
    let limit = match limit_ok {
        Some(true) => (Mark::Ok, texts::STATUS_LIMIT_YES),
        Some(false) => (Mark::Bad, texts::STATUS_LIMIT_NO),
        None if checking => (Mark::Unknown, texts::STATUS_LIMIT_CHECKING),
        None => (Mark::Unknown, texts::STATUS_LIMIT_UNKNOWN),
    };
    let guard = if halted { (Mark::Bad, texts::STATUS_HALT) } else { (Mark::Ok, texts::STATUS_GUARD_OK) };
    vec![key, limit, guard]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spend_guard_wins_over_everything() {
        assert_eq!(setup(true, false, Some(true), true), Setup::Halted);
        assert_eq!(setup(false, true, None, true), Setup::Halted);
    }

    #[test]
    fn before_the_first_check_ends_it_does_not_claim_there_is_no_key() {
        assert_eq!(setup(false, true, None, false), Setup::Checking);
        assert_eq!(setup(true, true, None, false), Setup::Checking);
    }

    #[test]
    fn a_repeated_check_keeps_what_is_already_known() {
        assert_eq!(setup(true, true, Some(true), false), Setup::Ready);
    }

    #[test]
    fn a_key_that_could_not_be_checked_is_not_ready_and_not_missing() {
        assert_eq!(setup(true, false, None, false), Setup::CheckFailed);
    }

    #[test]
    fn key_and_limit_decide_the_rest() {
        assert_eq!(setup(false, false, None, false), Setup::NoKey);
        assert_eq!(setup(true, false, Some(false), false), Setup::NoLimit);
        assert_eq!(setup(true, false, Some(true), false), Setup::Ready);
    }

    #[test]
    fn status_marks_what_is_fine_and_what_is_not() {
        let fine = status_lines(true, false, Some(true), false);
        assert_eq!(fine, vec![(Mark::Ok, texts::STATUS_KEY_YES), (Mark::Ok, texts::STATUS_LIMIT_YES), (Mark::Ok, texts::STATUS_GUARD_OK)]);
        let bad = status_lines(true, false, Some(false), true);
        assert_eq!(bad[1], (Mark::Bad, texts::STATUS_LIMIT_NO));
        assert_eq!(bad[2], (Mark::Bad, texts::STATUS_HALT));
    }

    #[test]
    fn status_does_not_mark_the_unchecked_as_bad_or_good() {
        let waiting = status_lines(true, true, None, false);
        assert_eq!(waiting[1], (Mark::Unknown, texts::STATUS_LIMIT_CHECKING));
        let failed = status_lines(true, false, None, false);
        assert_eq!(failed[1], (Mark::Unknown, texts::STATUS_LIMIT_UNKNOWN));
        let none = status_lines(false, false, None, false);
        assert_eq!(none[0], (Mark::Bad, texts::STATUS_KEY_NO));
        assert_eq!(none[1], (Mark::Unknown, texts::STATUS_LIMIT_UNKNOWN));
    }
}
