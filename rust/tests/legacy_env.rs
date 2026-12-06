//! Старое имя переменной папки данных (из прежнего README) продолжает работать.
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_cosmo-coder");

#[test]
fn old_home_variable_still_works() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("state.json"), r#"{"halt":true}"#).unwrap();
    let o = Command::new(BIN)
        .arg("status")
        .env_remove("COSMOCODER_HOME")
        .env_remove("COSMOCODER_KEYSTORE")
        .env("STEAMWORKERS_HOME", t.path())
        .env("STEAMWORKERS_KEYSTORE", "file")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && out.contains("СРАБОТАЛ"), "{out}{}", String::from_utf8_lossy(&o.stderr));
}
