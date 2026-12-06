//! Общий отбор секретов: имена файлов, папки с ключами, ключи по виду и сохранённые значения.
use std::path::Path;

pub fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with(".env.") && !n.ends_with(".example")
        || [".env", ".pem", ".key", ".p12", ".pfx", ".jks", ".keystore"].iter().any(|e| n.ends_with(e))
        || [".envrc", ".git-credentials", ".npmrc", ".netrc", ".pypirc", ".dev.vars", "secrets.toml", "secrets.json", "secrets.yaml", "secrets.yml", "keystore.properties", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "credentials.json", "git-tokens.json"].contains(&n.as_str())
        || n.ends_with(".json") && ["service-account", "service_account", "serviceaccount"].iter().any(|s| n.contains(s))
}

/// Папки, целиком состоящие из ключей и паролей.
pub const KEY_FOLDERS: [&str; 3] = [".ssh", ".aws", ".gnupg"];

/// Лежит ли путь внутри папки с ключами (любой компонент пути). Без учёта регистра букв: на macOS и Windows
/// `.SSH` — та же папка, что `.ssh`.
pub fn in_key_folder(path: &Path) -> bool {
    path.components().any(|c| {
        let name = c.as_os_str().to_string_lossy();
        KEY_FOLDERS.iter().any(|k| name.eq_ignore_ascii_case(k))
    })
}

/// Ключи узнаём по виду: наши, GitHub, GitLab и частых сервисов, к которым нейросеть могла писать код.
const KEY_PATTERNS: &str = concat!(
    r"sk-or-v1-[A-Za-z0-9]{20,}|gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,}|glpat-[A-Za-z0-9_\-]{20,}",
    r"|-----BEGIN [A-Z ]*PRIVATE KEY-----",
    r"|\bsk-(?:proj|svcacct|ant-api\d\d)-[A-Za-z0-9_\-]{32,}|\bsk-[A-Za-z0-9]{40,}",
    r"|\bAIza[A-Za-z0-9_\-]{35}|\bAKIA[A-Z0-9]{16}\b|\b[sr]k_live_[A-Za-z0-9]{20,}|\bxox[abprs]-[A-Za-z0-9\-]{20,}",
    r"|\b\d{8,10}:AA[A-Za-z0-9_\-]{32,}|\bhf_[A-Za-z0-9]{30,}|\bnvapi-[A-Za-z0-9_\-]{40,}",
);

/// Что нельзя отдавать целиком: всё, внутри чего лежат наши данные или домашняя папка, сами данные (кроме рабочей
/// папки нейросети) и папки с ключами.
pub fn forbidden(dir: &Path, data_dir: &Path) -> bool {
    let old = crate::legacy::old_data_dir().filter(|o| o.exists());
    forbidden_with(dir, data_dir, old.as_deref())
}

/// То же с явной папкой прежней версии: если после переезда рядом осталась `~/.steam-workers`, её не отдаём целиком
/// и по частям, включая её старую рабочую папку.
fn forbidden_with(dir: &Path, data_dir: &Path, old_data_dir: Option<&Path>) -> bool {
    let real = |p: std::path::PathBuf| p.canonicalize().unwrap_or(p);
    let data = real(data_dir.to_path_buf());
    let home = directories::UserDirs::new().map(|u| real(u.home_dir().to_path_buf()));
    let old = old_data_dir.map(|o| real(o.to_path_buf())).filter(|o| *o != data);
    data.starts_with(dir)
        || home.is_some_and(|h| h.starts_with(dir))
        || dir.starts_with(&data) && !dir.starts_with(data.join("agent").join("sandbox"))
        || old.is_some_and(|o| o.starts_with(dir) || dir.starts_with(&o))
        || in_key_folder(dir)
}

/// Ищет ключи по виду и заданные значения (например, сохранённые токены). Хранилищ сам не читает.
pub struct Scanner {
    shapes: regex::bytes::Regex,
    values: Vec<String>,
}

impl Scanner {
    /// Значения короче 8 символов пропускаются: на них было бы слишком много ложных срабатываний.
    pub fn new(values: &[String]) -> Scanner {
        Scanner { shapes: regex::bytes::Regex::new(KEY_PATTERNS).expect("шаблон ключей"), values: values.iter().filter(|v| v.len() >= 8).cloned().collect() }
    }

    pub fn has_secret_bytes(&self, bytes: &[u8]) -> bool {
        self.shapes.is_match(bytes) || self.values.iter().any(|s| bytes.windows(s.len()).any(|w| w == s.as_bytes()))
    }

    pub fn has_secret(&self, text: &str) -> bool {
        self.has_secret_bytes(text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn forbidden_covers_old_data_dir() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap(); // как у publish: путь папки уже канонический
        let (data, old) = (root.join(".cosmo-coder"), root.join(".steam-workers"));
        std::fs::create_dir_all(data.join("agent/sandbox/site")).unwrap();
        std::fs::create_dir_all(old.join("agent/sandbox/site")).unwrap();
        assert!(forbidden_with(&old, &data, Some(&old)));
        assert!(forbidden_with(&old.join("agent/sandbox/site"), &data, Some(&old)));
        assert!(!forbidden_with(&data.join("agent/sandbox/site"), &data, Some(&old)));
        assert!(!forbidden_with(&old, &data, None), "без старой папки правило не действует");
    }

    #[test]
    fn scanner_finds_key_shapes_and_given_values() {
        let s = Scanner::new(&["my-stored-token-123".to_string()]);
        assert!(s.has_secret(&format!("key = \"sk-or-v1-{}\"", "a".repeat(64))));
        assert!(s.has_secret(&format!("nvapi-{}", "B".repeat(64))));
        assert!(s.has_secret("-----BEGIN OPENSSH PRIVATE KEY-----\nabc"));
        assert!(s.has_secret("token=my-stored-token-123;"));
        assert!(!s.has_secret("fn main() { println!(\"hello\"); }"));
        let short = Scanner::new(&["abc".to_string()]);
        assert!(!short.has_secret("abc abc abc"));
        let mut raw = vec![0xff, 0xfe, 0x00];
        raw.extend_from_slice(format!("sk-or-v1-{}", "c".repeat(64)).as_bytes());
        raw.push(0xff);
        assert!(s.has_secret_bytes(&raw));
    }

    #[test]
    fn secret_names_stay_excluded() {
        assert!(secret_name(".env"));
        assert!(secret_name("a.pem"));
        assert!(secret_name("id_rsa"));
        assert!(!secret_name(".env.example"));
    }

    #[test]
    fn key_folder_anywhere_in_path() {
        assert!(in_key_folder(Path::new("a/.ssh/config")));
        assert!(!in_key_folder(Path::new("a/ssh/config")));
    }

    #[test]
    fn key_folder_ignores_letter_case() {
        // на macOS и Windows `.SSH` — та же папка, что `.ssh`
        assert!(in_key_folder(Path::new(".SSH/id_rsa")));
        assert!(in_key_folder(Path::new("home/.Aws/credentials")));
        assert!(in_key_folder(Path::new("x/.GnuPG/key")));
        assert!(!in_key_folder(Path::new("x/.sshd/config")));
    }
}
