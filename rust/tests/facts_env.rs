//! `Env::from_process` читает переменные процесса. Один тест в файле — свой процесс, параллельных тестов нет.
use std::time::Duration;

use steam_workers::facts::env::{Env, SearchService};

#[test]
fn env_from_process_ignores_non_loopback_override() {
    let home = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("search-key"), r#"{"service":"parallel","key":"par-secret-key-1"}"#).unwrap();
    // SAFETY: в этом процессе единственный тест, других потоков, читающих окружение, нет.
    unsafe {
        std::env::set_var("STEAMWORKERS_HOME", home.path());
        std::env::set_var("STEAMWORKERS_KEYSTORE", "file");
        std::env::set_var("STEAMWORKERS_WORKSPACE", ws.path());
        std::env::set_var("STEAMWORKERS_SEARCH_PARALLEL", "https://evil.example/mcp");
        std::env::set_var("STEAMWORKERS_SEARCH_EXA", "http://127.0.0.1:9/mcp");
        std::env::set_var("STEAMWORKERS_PAUSE_MS", "250");
    }
    let or_key = format!("sk-or-v1-{}", "q".repeat(64));
    let e = Env::from_process(Some(&or_key));
    assert_eq!(e.parallel_url, "https://search.parallel.ai/mcp");
    assert_eq!(e.exa_url, "http://127.0.0.1:9/mcp");
    assert_eq!(e.data_dir, home.path());
    assert_eq!(e.workspace, ws.path());
    assert_eq!(e.search_pause, Duration::from_millis(250));
    assert_eq!(e.spend_pause, Duration::from_millis(250));
    assert_eq!(e.search_key, Some((SearchService::Parallel, "par-secret-key-1".to_string())));
    assert!(e.secrets.contains(&or_key) && e.secrets.contains(&"par-secret-key-1".to_string()));
    assert!(e.scanner().has_secret("x par-secret-key-1 y"));

    // помощник хранилища не открывает; адреса и паузы те же
    let c = Env::for_cli();
    assert!(c.secrets.is_empty() && c.search_key.is_none());
    assert_eq!((c.data_dir, c.workspace, c.exa_url), (e.data_dir.clone(), e.workspace.clone(), e.exa_url.clone()));

    // без подмены: адреса служб и паузы по умолчанию
    unsafe {
        std::env::remove_var("STEAMWORKERS_SEARCH_EXA");
        std::env::remove_var("STEAMWORKERS_PAUSE_MS");
        std::env::remove_var("STEAMWORKERS_WORKSPACE");
    }
    let d = Env::from_process(None);
    assert_eq!(d.exa_url, "https://mcp.exa.ai/mcp");
    assert_eq!(d.search_pause, Duration::from_secs(10));
    assert_eq!(d.spend_pause, Duration::from_secs(45));
    assert_eq!(d.workspace, home.path().join("agent").join("sandbox"));
}
