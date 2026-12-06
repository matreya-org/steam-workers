//! Приём файла и строк для «Бум Бум»: здесь решается, что уходит с компьютера.
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::env::Env;
use super::prompt::ExtractItem;
use super::text::norm;
use crate::secrets::{in_key_folder, secret_name, Scanner};

pub const MAX_FILE: usize = 61_440;
pub const MAX_PHRASE: usize = 300;

#[derive(Clone, PartialEq, Debug)]
pub struct Prepared {
    pub name: String,
    pub text: String,
    pub hidden: usize,
    pub bytes: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Candidate {
    pub line: String,
    pub claim: String,
    pub checked: bool,
    pub note: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Query {
    pub text: String,
    pub line: Option<String>,
}

const SECRET_FILE: &str = "файл похож на секретный";
const NOT_PLAIN: &str = "это ссылка или не обычный файл";
const NOT_TEXT: &str = "это не текстовый файл";
const HIDDEN: &str = "[скрыто]";

/// Читает текстовый файл для отправки модели: строки с секретами и блоки закрытых ключей заменяются на «[скрыто]».
pub fn read_file(scanner: &Scanner, path: &Path) -> Result<Prepared, String> {
    use std::io::Read;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // настоящий путь тоже: папка по дороге может быть ссылкой на папку ключей
    let real = path.canonicalize().ok();
    if secret_name(&name) || in_key_folder(path) || real.as_deref().is_some_and(in_key_folder) || scanner.has_secret(&name) {
        return Err(SECRET_FILE.into());
    }
    let before = std::fs::symlink_metadata(path).map_err(|_| "файл не открылся".to_string())?;
    if !before.file_type().is_file() || reparse_point(&before) {
        return Err(NOT_PLAIN.into());
    }
    let file = std::fs::File::open(path).map_err(|_| "файл не открылся".to_string())?;
    let after = file.metadata().map_err(|_| "файл не открылся".to_string())?;
    if !after.is_file() || !same_file(&before, &after) {
        return Err("файл изменился во время открытия".into());
    }
    let mut buf = Vec::new();
    file.take(MAX_FILE as u64 + 1).read_to_end(&mut buf).map_err(|_| "файл не прочитался".to_string())?;
    if buf.len() > MAX_FILE {
        return Err("файл больше 60 КБ".into());
    }
    if buf.contains(&0) {
        return Err(NOT_TEXT.into());
    }
    let text = String::from_utf8(buf).map_err(|_| NOT_TEXT.to_string())?;
    let bytes = text.len();
    let (text, hidden) = hide_lines(scanner, &text);
    Ok(Prepared { name, text, hidden, bytes })
}

#[cfg(windows)]
pub(super) fn reparse_point(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT: ссылки, точки соединения и прочее
}

#[cfg(not(windows))]
pub(super) fn reparse_point(_: &std::fs::Metadata) -> bool {
    false
}

/// Открыт тот же файл, что проверен до открытия (его не подменили ссылкой между проверкой и открытием).
#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

/// Строки с секретом и все строки блока закрытого ключа (от BEGIN … PRIVATE KEY до END или до конца файла).
/// Концы строк (`\n`, `\r\n`) сохраняются.
fn hide_lines(scanner: &Scanner, text: &str) -> (String, usize) {
    let (mut out, mut hidden, mut in_key) = (String::with_capacity(text.len()), 0, false);
    for seg in text.split_inclusive('\n') {
        let body = seg.trim_end_matches(['\n', '\r']);
        // «PRIVATE KEY» без дефисов: так ловится и «PGP PRIVATE KEY BLOCK»
        if body.contains("-----BEGIN") && body.contains("PRIVATE KEY") {
            in_key = true;
        }
        if in_key || scanner.has_secret(body) {
            hidden += 1;
            out.push_str(HIDDEN);
            out.push_str(&seg[body.len()..]);
        } else {
            out.push_str(seg);
        }
        if in_key && body.contains("-----END") {
            in_key = false;
        }
    }
    (out, hidden)
}

pub fn phrase(scanner: &Scanner, text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("фраза пустая".into());
    }
    if t.chars().count() > MAX_PHRASE {
        return Err("фраза длиннее 300 знаков".into());
    }
    if scanner.has_secret(t) {
        return Err("во фразе похоже на ключ или токен".into());
    }
    Ok(t.to_string())
}

fn sha256_hex(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Хеш согласия: JSON-массив, поэтому границы между моделью, именем и текстом не размываются.
pub fn consent_hash(p: &Prepared, model: &str) -> String {
    sha256_hex(&serde_json::json!([model, p.name, p.text]).to_string())
}

pub fn consent_text(p: &Prepared, model: &str, provider: &str) -> String {
    let kb = format!("{:.1}", p.bytes as f64 / 1024.0).replace('.', ",");
    format!("файл {} ({} КБ, скрыто строк: {}) уйдёт модели {} у поставщика {}; поставщик может хранить его", p.name, kb, p.hidden, model, provider)
}

pub fn queries_hash(queries: &[Query], model: &str) -> String {
    let list: Vec<&str> = std::iter::once(model).chain(queries.iter().map(|q| q.text.as_str())).collect();
    sha256_hex(&serde_json::to_string(&list).expect("строки в JSON"))
}

/// Папка первого уровня внутри рабочей папки, где лежит файл; вне рабочей папки — папка самого файла.
pub fn project_of(env: &Env, file: &Path) -> PathBuf {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (file, ws) = (real(file), real(&env.workspace));
    if let Ok(rel) = file.strip_prefix(&ws) {
        let mut parts = rel.components();
        if let (Some(first), Some(_)) = (parts.next(), parts.next()) {
            return ws.join(first);
        }
    }
    file.parent().map(Path::to_path_buf).unwrap_or(file)
}

const MAX_NAMES: usize = 5000;

/// Обход папки проекта: без `.gitignore` и глобальных правил (скрытое и игнорируемое — самое личное), ссылки не
/// раскрываются, `.git`, `target` и `node_modules` пропускаются, порядок по именам.
pub(super) fn walker(project: &Path) -> ignore::WalkBuilder {
    let mut b = ignore::WalkBuilder::new(project);
    b.hidden(false)
        .parents(false)
        .ignore(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|e| e.depth() == 0 || !(e.file_name() == ".git" || e.file_type().map(|t| t.is_dir()).unwrap_or(false) && ["target", "node_modules"].iter().any(|d| e.file_name() == *d)));
    b
}

/// Имена папки проекта и всего внутри (от 4 знаков). Скрытые и игнорируемые git имена тоже: они самые личные.
pub fn private_names(project: &Path) -> Vec<String> {
    let walk = walker(project).build();
    let mut seen = std::collections::HashSet::new();
    let mut names = Vec::new();
    for e in walk.take(MAX_NAMES).flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.chars().count() >= 4 && seen.insert(name.clone()) {
            names.push(name);
        }
    }
    names
}

static PRIVATE_LOOKING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\w.+-]+@[\w-]+\.[\w.-]+|\b\d{1,3}(\.\d{1,3}){3}\b|\b[0-9a-f]{1,4}(:[0-9a-f]{0,4}){2,7}\b|://|\w[/\\]\w").expect("шаблон личного")
});

/// Имя целым словом без учёта регистра: по краям не буква, не цифра и не `_`.
fn has_word(hay: &str, word: &str) -> bool {
    let (h, w) = (hay.to_lowercase(), word.to_lowercase());
    let Some(first) = w.chars().next() else { return false };
    let inner = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(pos) = h[from..].find(&w) {
        let i = from + pos;
        if !h[..i].chars().next_back().is_some_and(inner) && !h[i + w.len()..].chars().next().is_some_and(inner) {
            return true;
        }
        from = i + first.len_utf8();
    }
    false
}

/// Утверждения для показа: с секретом не показываются; не найденные в файле, длинные и похожие на личное
/// показываются, но по умолчанию не отмечены для проверки.
pub fn candidates(items: &[ExtractItem], p: &Prepared, scanner: &Scanner, private: &[String]) -> Vec<Candidate> {
    let lines: Vec<String> = p.text.lines().map(norm).collect();
    let mut out = Vec::new();
    for it in items {
        if scanner.has_secret(&it.line) || scanner.has_secret(&it.claim) {
            continue;
        }
        let line = norm(&it.line);
        let found = line.chars().filter(|c| *c != ' ').count() >= 15 && lines.iter().any(|l| l.contains(&line));
        let note = if !found {
            Some("строка не найдена")
        } else if it.claim.chars().count() > MAX_PHRASE {
            Some("длиннее 300 знаков")
        } else if PRIVATE_LOOKING.is_match(&it.claim) || private.iter().any(|n| has_word(&it.claim, n)) {
            Some("похоже на личное")
        } else {
            None
        };
        out.push(Candidate { line: it.line.clone(), claim: it.claim.clone(), checked: note.is_none(), note: note.map(String::from) });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-or-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn scanner() -> Scanner {
        Scanner::new(&["stored-token-12345".to_string()])
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn prepared(text: &str) -> Prepared {
        Prepared { name: "notes.md".into(), text: text.into(), hidden: 0, bytes: text.len() }
    }

    fn item(line: &str, claim: &str) -> ExtractItem {
        ExtractItem { line: line.into(), claim: claim.into() }
    }

    const LINE: &str = "Rust 1.85 shipped the 2024 edition for everyone.";

    #[test]
    fn file_secrets_are_hidden_and_counted() {
        let d = tempfile::tempdir().unwrap();
        let text = format!("first line\nkey = \"{KEY}\"\nmiddle\ntoken: stored-token-12345\r\nlast\n");
        let p = read_file(&scanner(), &write(d.path(), "sub/notes.md", text.as_bytes())).unwrap();
        assert_eq!(p.name, "notes.md");
        assert_eq!(p.hidden, 2);
        assert_eq!(p.bytes, text.len());
        assert!(!p.text.contains("sk-or-v1-") && !p.text.contains("stored-token"));
        assert_eq!(p.text, "first line\n[скрыто]\nmiddle\n[скрыто]\r\nlast\n");
    }

    #[test]
    fn pem_block_is_hidden_whole() {
        let d = tempfile::tempdir().unwrap();
        let text = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAx1\nQWERTYUIOPASDFGH2\nZXCVBNMLKJHGFDS3\n-----END RSA PRIVATE KEY-----\nafter\n";
        let p = read_file(&scanner(), &write(d.path(), "notes.txt", text.as_bytes())).unwrap();
        assert_eq!(p.hidden, 5);
        assert_eq!(p.text, "before\n[скрыто]\n[скрыто]\n[скрыто]\n[скрыто]\n[скрыто]\nafter\n");
        // без строки END скрывается всё до конца файла; блок PGP тоже считается ключом
        let open = "a\n-----BEGIN PGP PRIVATE KEY BLOCK-----\nbody1\nbody2";
        let p = read_file(&scanner(), &write(d.path(), "open.txt", open.as_bytes())).unwrap();
        assert_eq!(p.text, "a\n[скрыто]\n[скрыто]\n[скрыто]");
        assert_eq!(p.hidden, 3);
    }

    #[test]
    fn file_limits_and_kinds() {
        let d = tempfile::tempdir().unwrap();
        let s = scanner();
        assert!(read_file(&s, &write(d.path(), "ok.txt", &vec![b'a'; MAX_FILE])).is_ok());
        assert_eq!(read_file(&s, &write(d.path(), "big.txt", &vec![b'a'; MAX_FILE + 1])).unwrap_err(), "файл больше 60 КБ");
        assert_eq!(read_file(&s, &write(d.path(), "bin.dat", b"abc\0def")).unwrap_err(), "это не текстовый файл");
        assert_eq!(read_file(&s, &write(d.path(), "latin.txt", &[0x61, 0xff, 0xfe, 0x62])).unwrap_err(), "это не текстовый файл");
        assert_eq!(read_file(&s, &write(d.path(), ".env", b"A=1")).unwrap_err(), "файл похож на секретный");
        assert_eq!(read_file(&s, &write(d.path(), ".ssh/x", b"hello")).unwrap_err(), "файл похож на секретный");
        assert_eq!(read_file(&s, d.path()).unwrap_err(), "это ссылка или не обычный файл");
        assert!(read_file(&s, &d.path().join("missing.txt")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_file_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let target = write(d.path(), "real.txt", b"plain text");
        let link = d.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(read_file(&scanner(), &link).unwrap_err(), "это ссылка или не обычный файл");
        // папка-ссылка на папку ключей: путь не похож на секретный, настоящий — похож
        write(d.path(), ".ssh/config", b"Host x");
        std::os::unix::fs::symlink(d.path().join(".ssh"), d.path().join("keys")).unwrap();
        assert_eq!(read_file(&scanner(), &d.path().join("keys/config")).unwrap_err(), "файл похож на секретный");
    }

    #[test]
    fn consent_hash_changes_with_text_and_model() {
        let a = prepared("hello");
        let h = consent_hash(&a, "m:free");
        assert_eq!(h.len(), 64);
        assert_eq!(h, consent_hash(&a.clone(), "m:free"));
        assert_ne!(h, consent_hash(&prepared("hello!"), "m:free"));
        assert_ne!(h, consent_hash(&a, "n:free"));
        assert_ne!(h, consent_hash(&Prepared { name: "other.md".into(), ..a.clone() }, "m:free"));
        // склейка не путается: модель «ab» + имя «c» не равно модели «a» + имени «bc»
        let x = Prepared { name: "c".into(), ..a.clone() };
        let y = Prepared { name: "bc".into(), ..a.clone() };
        assert_ne!(consent_hash(&x, "ab"), consent_hash(&y, "a"));
        let q = |t: &str| Query { text: t.into(), line: None };
        assert_ne!(queries_hash(&[q("ab"), q("c")], "m"), queries_hash(&[q("a"), q("bc")], "m"));
        assert_ne!(queries_hash(&[q("a")], "m"), queries_hash(&[q("a")], "n"));
        assert_eq!(queries_hash(&[q("a")], "m"), queries_hash(&[Query { text: "a".into(), line: Some("x".into()) }], "m"));
    }

    #[test]
    fn consent_text_names_size_hidden_model_provider() {
        let p = Prepared { name: "plan.md".into(), text: String::new(), hidden: 2, bytes: 1536 };
        assert_eq!(
            consent_text(&p, "nvidia/x:free", "OpenRouter"),
            "файл plan.md (1,5 КБ, скрыто строк: 2) уйдёт модели nvidia/x:free у поставщика OpenRouter; поставщик может хранить его"
        );
    }

    #[test]
    fn phrase_limits() {
        let s = scanner();
        assert_eq!(phrase(&s, "  Земля круглая \n").unwrap(), "Земля круглая");
        assert!(phrase(&s, "   ").is_err());
        assert!(phrase(&s, &"я".repeat(300)).is_ok());
        assert!(phrase(&s, &"я".repeat(301)).is_err());
        assert_eq!(phrase(&s, &format!("ключ {KEY}")).unwrap_err(), "во фразе похоже на ключ или токен");
    }

    #[test]
    fn private_looking_claims_are_unchecked() {
        let s = scanner();
        let p = prepared(&format!("intro\n{LINE}\n"));
        let private = vec!["main".to_string(), "MyProject".to_string()];
        let claims = [
            "Write to ivan.petrov+x@mail.example.com for details",
            "The server at 192.168.10.20 is used",
            "Node fe80::1:2 answers",
            "The docs live at https://example.org",
            "The entry point is src/main.rs",
            "The myproject tool does this",
            "Main is a word too",
        ];
        for c in claims {
            let got = candidates(&[item(LINE, c)], &p, &s, &private);
            assert_eq!(got, vec![Candidate { line: LINE.into(), claim: c.into(), checked: false, note: Some("похоже на личное".into()) }], "{c}");
        }
        for c in ["The domain name system is old", "Rust 1.85 shipped the 2024 edition"] {
            let got = candidates(&[item(LINE, c)], &p, &s, &private);
            assert_eq!(got, vec![Candidate { line: LINE.into(), claim: c.into(), checked: true, note: None }], "{c}");
        }
        let long = "a".repeat(301);
        let got = candidates(&[item(LINE, &long)], &p, &s, &private);
        assert_eq!(got[0].note.as_deref(), Some("длиннее 300 знаков"));
        assert!(!got[0].checked);
    }

    #[test]
    fn missing_line_is_unchecked() {
        let s = scanner();
        let p = prepared("intro\n“Rust” 1.85  shipped the 2024 edition — for everyone.\n[скрыто]\n");
        // выровненная строка находится, хотя кавычки, тире и пробелы другие
        let ok = candidates(&[item("\"Rust\" 1.85 shipped the 2024 edition - for everyone.", "Rust 1.85 shipped edition 2024")], &p, &s, &[]);
        assert!(ok[0].checked, "{ok:?}");
        for line in ["Nothing like this is in the file at all", "intro", "[скрыто]", "shipped the"] {
            let got = candidates(&[item(line, "Rust 1.85 shipped edition 2024")], &p, &s, &[]);
            assert_eq!(got[0].note.as_deref(), Some("строка не найдена"), "{line}");
            assert!(!got[0].checked);
        }
    }

    #[test]
    fn secret_candidate_is_not_shown() {
        let s = scanner();
        let p = prepared(&format!("{LINE}\n"));
        let got = candidates(&[item(LINE, &format!("key {KEY}")), item(&format!("{LINE} stored-token-12345"), "x claim"), item(LINE, "fine claim")], &p, &s, &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].claim, "fine claim");
    }

    #[test]
    fn project_of_and_private_names() {
        let ws = tempfile::tempdir().unwrap();
        let file = write(ws.path(), "Alpha-Project/src/deep/notes.md", b"x");
        write(ws.path(), "Alpha-Project/.secret-plans/idea.txt", b"x");
        write(ws.path(), "Alpha-Project/ignored-stuff/a.txt", b"x");
        write(ws.path(), "Alpha-Project/.gitignore", b"ignored-stuff/\n");
        write(ws.path(), "Alpha-Project/node_modules/leftpad/i.js", b"x");
        let env = Env { workspace: ws.path().to_path_buf(), ..Env::for_cli() };
        let project = project_of(&env, &file);
        assert_eq!(project.file_name().unwrap(), "Alpha-Project");
        let names = private_names(&project);
        for n in ["Alpha-Project", "notes.md", "deep", ".secret-plans", "idea.txt", "ignored-stuff", ".gitignore"] {
            assert!(names.contains(&n.to_string()), "{n}: {names:?}");
        }
        assert!(!names.contains(&"src".to_string()), "короче 4 знаков");
        assert!(!names.contains(&"leftpad".to_string()), "внутрь node_modules не заходим");
        let outside = tempfile::tempdir().unwrap();
        let f = write(outside.path(), "dir/x.md", b"x");
        assert_eq!(project_of(&env, &f).canonicalize().unwrap(), outside.path().join("dir").canonicalize().unwrap());
    }

    #[test]
    fn for_cli_reads_no_keys() {
        let e = Env::for_cli();
        assert!(e.secrets.is_empty());
        assert!(e.search_key.is_none());
        assert_eq!(e.parallel_url, "https://search.parallel.ai/mcp");
        assert_eq!(e.exa_url, "https://mcp.exa.ai/mcp");
    }
}
