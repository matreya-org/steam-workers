//! Переезд со старого имени Steam Workers на настоящей программе. Домашняя папка подменяется через HOME, поэтому
//! только на Unix: на Windows `directories` берёт настоящий профиль. Хранилище ключей — файловое.
#![cfg(unix)]
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_cosmo-coder");

fn run(home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(BIN)
        .args(args)
        .env_remove("COSMOCODER_HOME")
        .env_remove("STEAMWORKERS_HOME")
        .env("HOME", home)
        .env("COSMOCODER_KEYSTORE", "file")
        .output()
        .unwrap()
}

/// Старая папка с включённым предохранителем и историей публикаций из её рабочей папки.
fn old_install(home: &Path) -> std::path::PathBuf {
    let old = home.join(".steam-workers");
    std::fs::create_dir_all(old.join("agent/sandbox/site")).unwrap();
    std::fs::write(old.join("state.json"), r#"{"halt":true}"#).unwrap();
    let site = old.join("agent/sandbox/site").display().to_string();
    std::fs::write(old.join("published.json"), serde_json::json!({ site: ["github:me/site"] }).to_string()).unwrap();
    old
}

#[test]
fn status_moves_the_old_data_folder_and_fixes_publish_history() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let old = old_install(&home);
    let o = run(&home, &["status"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    assert!(out.contains("СРАБОТАЛ"), "предохранитель прочитан из перенесённой папки: {out}");
    let new = home.join(".cosmo-coder");
    assert!(!old.exists() && new.join("state.json").is_file());
    let history: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("published.json")).unwrap()).unwrap();
    assert_eq!(history[new.join("agent/sandbox/site").display().to_string()], serde_json::json!(["github:me/site"]));
    assert!(new.join("migrate.log").is_file());
}

#[test]
fn facts_request_does_not_migrate() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let old = old_install(&home);
    let file = old.join("agent/sandbox/site/notes.md");
    std::fs::write(&file, "Земля круглая.\n").unwrap();
    let o = run(&home, &["facts", "request", "--file", file.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("REQUEST "));
    assert!(old.join("state.json").is_file(), "процесс нейросети папку не переносит");
    assert!(!home.join(".cosmo-coder").exists());
    assert!(!old.join(".keyring-migrated").exists());
}

#[test]
fn simultaneous_first_launches_all_read_the_moved_folder() {
    // окно и командная строка могут стартовать одновременно: перенос делает один, остальные берут новую папку
    for _ in 0..5 {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().canonicalize().unwrap();
        let old = old_install(&home);
        let kids: Vec<_> = (0..6)
            .map(|_| {
                Command::new(BIN)
                    .arg("status")
                    .env_remove("COSMOCODER_HOME")
                    .env_remove("STEAMWORKERS_HOME")
                    .env("HOME", &home)
                    .env("COSMOCODER_KEYSTORE", "file")
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for k in kids {
            let out = String::from_utf8_lossy(&k.wait_with_output().unwrap().stdout).to_string();
            assert!(out.contains("СРАБОТАЛ"), "каждый запуск видит перенесённые данные: {out}");
        }
        assert!(!old.exists(), "пустая старая папка не должна появляться");
        assert!(home.join(".cosmo-coder/state.json").is_file());
    }
}

#[test]
fn moved_folder_forgets_the_keyring_marker() {
    // после отката папку переименовали обратно и вошли старой версией: ключ надо снова сверить
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let old = old_install(&home);
    std::fs::write(old.join(".keyring-migrated"), "1\n").unwrap();
    assert!(run(&home, &["status"]).status.success());
    assert!(home.join(".cosmo-coder/state.json").is_file());
    assert!(!home.join(".cosmo-coder/.keyring-migrated").exists());
}

#[test]
fn old_folder_in_use_by_a_running_launch_is_not_moved() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let old = old_install(&home);
    // запуск, оставшийся на старой папке, держит её общей блокировкой всё время работы
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(old.join(".in-use")).unwrap();
    held.lock_shared().unwrap();
    let o = run(&home, &["status"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("СРАБОТАЛ"), "данные читаются из старой папки");
    assert!(old.join("state.json").is_file() && !home.join(".cosmo-coder").exists(), "занятая папка не переносится");
    drop(held);
    assert!(String::from_utf8_lossy(&run(&home, &["status"]).stdout).contains("СРАБОТАЛ"));
    assert!(!old.exists() && home.join(".cosmo-coder/state.json").is_file(), "освободилась — переносится");
}
