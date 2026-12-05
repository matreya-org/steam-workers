//! Новая папка проекта внутри рабочей папки: веб-окно OpenCode само создавать папки не умеет.
use std::path::{Path, PathBuf};

const FORBIDDEN: &str = "/\\:*?\"<>|";

/// Имя должно годиться и на телефоне, и в Windows: проект могут перенести.
fn check_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Имя папки пустое.".into());
    }
    if name.chars().count() > 60 {
        return Err("Имя длиннее 60 знаков.".into());
    }
    if name.starts_with('.') || name.ends_with('.') {
        return Err("Имя не может начинаться или заканчиваться точкой.".into());
    }
    if name.chars().any(|c| c.is_control() || FORBIDDEN.contains(c)) {
        return Err("Имя не может содержать / \\ : * ? \" < > | и переносы строк.".into());
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    let numbered = stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.ends_with(|c: char| c.is_ascii_digit() && c != '0');
    if numbered || ["con", "prn", "aux", "nul"].contains(&stem.as_str()) {
        return Err("Имя занято системой Windows, возьмите другое.".into());
    }
    Ok(name)
}

/// Создаёт папку `root/name` или возвращает уже существующую. Файл и ссылку с таким именем не трогает.
pub fn create(root: &Path, name: &str) -> Result<PathBuf, String> {
    let path = root.join(check_name(name)?);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_dir() => Ok(path),
        Ok(_) => Err("Это имя уже занято файлом или ссылкой.".into()),
        Err(_) => std::fs::create_dir_all(&path).map(|_| path).map_err(|e| format!("Имя не подходит, папку создать не удалось: {}", e)),
    }
}
