//! `state.json`: тот же формат, что у Python-версии. Запись под блокировкой файла, неизвестные поля сохраняются, копия повреждённого файла кладётся в `.bad`, а работа остаётся остановленной.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct State {
    #[serde(default)]
    pub day: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub cooldown: HashMap<String, f64>,
    #[serde(default)]
    pub fails: HashMap<String, u64>,
    #[serde(default)]
    pub usage_baseline: Option<f64>,
    #[serde(default)]
    pub halt: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

pub fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Дата по календарю UTC из числа дней от 1970-01-01 (алгоритм Говарда Хиннанта).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn today_utc() -> String {
    let (y, m, d) = civil_from_days((now_secs() / 86400.0).floor() as i64);
    format!("{:04}{:02}{:02}", y, m, d)
}

pub fn iso_utc() -> String {
    let secs = now_secs();
    let (y, mo, d) = civil_from_days((secs / 86400.0).floor() as i64);
    let rem = (secs % 86400.0) as u64;
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}+00:00", y, mo, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Store { path: path.into() }
    }

    fn read(path: &Path) -> State {
        match std::fs::read_to_string(path) {
            Ok(t) => match serde_json::from_str::<State>(&t) {
                Ok(s) => s,
                Err(_) => {
                    // что было в файле, неизвестно — возможно, остановка: держим её до нового входа
                    let _ = std::fs::copy(path, path.with_extension("json.bad"));
                    State { halt: true, ..State::default() }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(_) => State { halt: true, ..State::default() },
        }
    }

    pub fn load(&self) -> State {
        let mut s = Self::read(&self.path);
        let today = today_utc();
        if s.day != today {
            s.day = today;
            s.count = 0;
        }
        s
    }

    /// Читает, меняет и записывает состояние под блокировкой; возвращает новое состояние.
    pub fn update<F: FnOnce(&mut State)>(&self, f: F) -> anyhow::Result<State> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(self.path.with_extension("lock"))?;
        lock.lock_exclusive()?;
        let mut s = self.load();
        f(&mut s);
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&s)?)?;
        std::fs::rename(&tmp, &self.path)?;
        let _ = FileExt::unlock(&lock);
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_423), (2025, 12, 1)); // 2025-12-01
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn preserves_unknown_keys_and_python_format() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("state.json");
        std::fs::write(&p, r#"{"day":"20200101","count":5,"cooldown":{"a:free":1.5},"fails":{"a:free":2},"usage_baseline":135.026,"halt":false,"halt_history":[{"x":1}]}"#).unwrap();
        let st = Store::new(&p);
        let s = st.update(|s| s.count += 1).unwrap();
        assert_eq!(s.count, 1, "новый день обнуляет счётчик");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("halt_history"), "неизвестные поля сохраняются");
        assert!(t.contains("usage_baseline"));
    }

    #[test]
    fn corrupt_file_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("state.json");
        std::fs::write(&p, "{ not json").unwrap();
        let s = Store::new(&p).load();
        assert_eq!(s.count, 0);
        assert!(dir.path().join("state.json.bad").exists());
    }

    #[test]
    fn damaged_state_keeps_the_agents_stopped_until_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        std::fs::write(&path, "").unwrap();
        let store = Store::new(&path);
        assert!(store.load().halt, "пустой файл после сбоя не должен снимать остановку");
        assert!(store.load().halt, "и при втором чтении тоже");
        store.update(|s| s.count += 1).unwrap();
        assert!(store.load().halt);
        store.update(|s| s.halt = false).unwrap();
        assert!(!store.load().halt);
    }
}
