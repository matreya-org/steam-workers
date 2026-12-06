//! Папка данных `~/.cosmo-coder` (или `COSMOCODER_HOME`). Перенос из прежней `~/.steam-workers` — в `legacy`.
use std::path::PathBuf;
use std::sync::OnceLock;

/// Папка, выбранная при запуске (`legacy::migrate_once`); без запуска (тесты библиотеки) — по умолчанию.
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn set_data_dir(dir: PathBuf) {
    let _ = DATA_DIR.set(dir);
}

pub fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(crate::legacy::default_data_dir)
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
    // внутри ключ, токены и пароль локального роутера
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(data_dir(), std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn settings_file() -> PathBuf {
    data_dir().join("gui-settings.json")
}

