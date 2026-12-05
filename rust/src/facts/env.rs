//! Окружение проверки «Бум Бум»: папки, известные секреты, ключ поиска, адреса служб и паузы.
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::openrouter::local_override;
use crate::secrets::Scanner;
use crate::{gitconnect, keystore, paths};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum SearchService {
    Parallel,
    Exa,
}

/// Без `Debug`: внутри ключ поиска и известные секреты.
#[derive(Clone)]
pub struct Env {
    pub data_dir: PathBuf,
    pub workspace: PathBuf,
    pub secrets: Vec<String>,
    pub search_key: Option<(SearchService, String)>,
    pub parallel_url: String,
    pub exa_url: String,
    pub search_pause: Duration,
    pub spend_pause: Duration,
}

pub const PARALLEL_URL: &str = "https://search.parallel.ai/mcp";
pub const EXA_URL: &str = "https://mcp.exa.ai/mcp";
const SEARCH_PAUSE: Duration = Duration::from_secs(10);
const SPEND_PAUSE: Duration = Duration::from_secs(45);

impl Env {
    /// Для окна: известные секреты (токены GitHub/GitLab, ключ OpenRouter, ключ поиска) и ключ поиска из хранилищ.
    pub fn from_process(openrouter_key: Option<&str>) -> Env {
        let search_key = keystore::get_search_key();
        let mut secrets = gitconnect::secrets();
        secrets.extend(openrouter_key.map(String::from));
        secrets.extend(search_key.as_ref().map(|(_, k)| k.clone()));
        Env { secrets, search_key, ..Env::for_cli() }
    }

    /// Для команд помощника: ни системное хранилище, ни файл токенов не открываются.
    pub fn for_cli() -> Env {
        let workspace = std::env::var("STEAMWORKERS_WORKSPACE").ok().filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(paths::sandbox_dir);
        let pause = std::env::var("STEAMWORKERS_PAUSE_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_millis);
        Env {
            data_dir: paths::data_dir(),
            workspace,
            secrets: Vec::new(),
            search_key: None,
            // подменить адрес службы можно только на 127.0.0.1 (подложная служба в тестах)
            parallel_url: local_override("STEAMWORKERS_SEARCH_PARALLEL").unwrap_or_else(|| PARALLEL_URL.to_string()),
            exa_url: local_override("STEAMWORKERS_SEARCH_EXA").unwrap_or_else(|| EXA_URL.to_string()),
            search_pause: pause.unwrap_or(SEARCH_PAUSE),
            spend_pause: pause.unwrap_or(SPEND_PAUSE),
        }
    }

    pub fn scanner(&self) -> Scanner {
        Scanner::new(&self.secrets)
    }
}
