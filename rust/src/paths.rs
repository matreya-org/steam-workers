//! Папка данных `~/.steam-workers` (или `STEAMWORKERS_HOME`): та же раскладка, что у версии на Python.
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    if let Ok(p) = std::env::var("STEAMWORKERS_HOME") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    directories::UserDirs::new()
        .map(|u| u.home_dir().join(".steam-workers"))
        .unwrap_or_else(|| PathBuf::from(".steam-workers"))
}

pub fn state_file() -> PathBuf {
    data_dir().join("state.json")
}
pub fn ledger_file() -> PathBuf {
    data_dir().join("ledger.jsonl")
}
pub fn chain_file() -> PathBuf {
    data_dir().join("chain.json")
}
pub fn key_file() -> PathBuf {
    data_dir().join("key")
}
pub fn agent_dir() -> PathBuf {
    data_dir().join("agent")
}
pub fn agent_home() -> PathBuf {
    agent_dir().join("home")
}
pub fn sandbox_dir() -> PathBuf {
    agent_dir().join("sandbox")
}
pub fn oc_config() -> PathBuf {
    agent_dir().join("oc-config")
}
pub fn oc_data() -> PathBuf {
    agent_dir().join("oc-data")
}
pub fn cc_config() -> PathBuf {
    agent_dir().join("cc-config")
}

pub fn ensure() -> std::io::Result<()> {
    for d in [data_dir(), agent_home(), sandbox_dir(), oc_config(), oc_data(), cc_config()] {
        std::fs::create_dir_all(d)?;
    }
    Ok(())
}

pub fn settings_file() -> PathBuf {
    data_dir().join("gui-settings.json")
}

pub fn workers_dir() -> PathBuf {
    data_dir().join("workers")
}
pub fn public_dir() -> PathBuf {
    data_dir().join("public_materials")
}
pub fn reports_dir() -> PathBuf {
    data_dir().join("reports")
}
