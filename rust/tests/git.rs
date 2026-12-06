//! Вход в GitHub/GitLab по коду и отправка папки в репозиторий: настоящая программа против подложных сайтов.
use axum::{body::Bytes, extract::State, http::{Method, StatusCode, Uri}, response::IntoResponse, Json, Router};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

const BIN: &str = env!("CARGO_BIN_EXE_steam-workers");

#[derive(Default)]
struct Site {
    /// "МЕТОД путь?запрос" и тело
    seen: Mutex<Vec<(String, Value)>>,
    /// репозиторий уже есть
    repo_exists: bool,
    /// репозиторий без единого коммита
    empty: bool,
    /// что уже лежит в репозитории: (путь, вид "blob"|"tree", хеш, режим)
    remote: Vec<(&'static str, &'static str, &'static str, &'static str)>,
    /// ответ на отправку blob без поля sha (оборвалась связь)
    broken_blob: bool,
    /// сколько раз ответить на дерево «слишком часто»
    throttle: Mutex<u32>,
    polls: Mutex<u32>,
}

impl Site {
    fn calls(&self, prefix: &str) -> Vec<Value> {
        self.seen.lock().unwrap().iter().filter(|(k, _)| k.starts_with(prefix)).map(|(_, v)| v.clone()).collect()
    }
}

fn form(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(b).to_string()))
}

async fn handler(State(s): State<Arc<Site>>, method: Method, uri: Uri, body: Bytes) -> axum::response::Response {
    let path = uri.path().to_string();
    let v = form(&body);
    s.seen.lock().unwrap().push((format!("{} {}", method, uri), v.clone()));
    let ok = |v: Value| Json(v).into_response();
    let missing = || (StatusCode::NOT_FOUND, Json(json!({"message": "Not Found"}))).into_response();
    let repo = json!({"default_branch": "main", "html_url": "https://github.example/octo/site", "full_name": "octo/site"});
    let project = json!({"id": 7, "default_branch": "main", "web_url": "https://gitlab.example/fox/site"});
    match (method.as_str(), path.as_str()) {
        // вход
        ("POST", "/login/device/code") => ok(json!({"device_code": "dc", "user_code": "ABCD-1234", "verification_uri": "https://github.example/login/device", "interval": 0, "expires_in": 900})),
        ("POST", "/oauth/authorize_device") => ok(json!({"device_code": "dc", "user_code": "FOX1", "verification_uri": "https://gitlab.example/oauth/device",
            "verification_uri_complete": "https://gitlab.example/oauth/device?user_code=FOX1", "interval": 0, "expires_in": 300})),
        ("POST", "/login/oauth/access_token") => {
            let mut n = s.polls.lock().unwrap();
            *n += 1;
            if *n < 3 { ok(json!({"error": "authorization_pending"})) } else { ok(json!({"access_token": "gho_secret_token_value", "token_type": "bearer"})) }
        }
        ("POST", "/oauth/token") => {
            let refresh = v.to_string().contains("refresh_token");
            let token = if refresh { "glpat_refreshed_token" } else { "glpat_first_token" };
            // первый токен сразу «просрочен», чтобы следующая команда его обновила
            ok(json!({"access_token": token, "refresh_token": "rt", "expires_in": if refresh { 7200 } else { 0 }}))
        }
        // GitHub
        ("GET", "/gh/user") => ok(json!({"login": "octo"})),
        ("GET", "/gh/repos/octo/site") => if s.repo_exists { ok(repo) } else { missing() },
        ("POST", "/gh/user/repos") => (StatusCode::CREATED, Json(json!({"default_branch": "main", "private": true, "html_url": "https://github.example/octo/site"}))).into_response(),
        ("GET", "/gh/repos/octo/Moy-sayt") => missing(),
        ("GET", "/gh/repos/octo/site/git/ref/heads/main") if s.empty && s.calls("PUT /gh/repos/octo/site/contents/README.md").is_empty() => (StatusCode::CONFLICT, Json(json!({"message": "Git Repository is empty."}))).into_response(),
        ("PUT", "/gh/repos/octo/site/contents/README.md") => (StatusCode::CREATED, Json(json!({}))).into_response(),
        ("GET", "/gh/repos/octo/site/git/ref/heads/main") => ok(json!({"object": {"sha": "head1"}})),
        ("GET", "/gh/repos/octo/site/git/commits/head1") => ok(json!({"tree": {"sha": "tree1"}})),
        ("POST", "/gh/repos/octo/site/git/blobs") if s.broken_blob => (StatusCode::CREATED, "oops").into_response(),
        ("GET", "/gh/repos/octo/site/git/trees/tree1") => ok(json!({"tree": s.remote.iter().map(|(p, t, sha, mode)| json!({"path": p, "type": t, "sha": sha, "mode": mode})).collect::<Vec<_>>()})),
        ("POST", "/gh/repos/octo/site/git/trees") if { let mut n = s.throttle.lock().unwrap(); let hit = *n > 0; *n = n.saturating_sub(1); hit } => (StatusCode::FORBIDDEN, [("retry-after", "0")], Json(json!({"message": "You have exceeded a secondary rate limit"}))).into_response(),
        ("POST", "/gh/repos/octo/site/git/blobs") => (StatusCode::CREATED, Json(json!({"sha": format!("blob{}", s.calls("POST /gh/repos/octo/site/git/blobs").len())}))).into_response(),
        ("POST", "/gh/repos/octo/site/git/trees") => (StatusCode::CREATED, Json(json!({"sha": "tree2"}))).into_response(),
        ("POST", "/gh/repos/octo/site/git/commits") => (StatusCode::CREATED, Json(json!({"sha": "commit2"}))).into_response(),
        ("PATCH", "/gh/repos/octo/site/git/refs/heads/main") => ok(json!({})),
        // GitLab
        ("GET", "/api/v4/user") => ok(json!({"username": "fox"})),
        ("GET", "/api/v4/projects/fox%2Fsite") => if s.repo_exists { ok(project) } else { missing() },
        ("POST", "/api/v4/projects") => (StatusCode::CREATED, Json(project)).into_response(),
        ("GET", "/api/v4/projects/7/repository/tree") => ok(json!([{"type": "blob", "path": "index.html", "id": "old1"}, {"type": "blob", "path": "old.txt", "id": "old2"}])),
        ("POST", "/api/v4/projects/7/repository/commits") => (StatusCode::CREATED, Json(json!({"id": "c"}))).into_response(),
        _ => missing(),
    }
}

async fn site(repo_exists: bool) -> (u16, Arc<Site>) {
    serve(Site { repo_exists, ..Default::default() }).await
}

async fn serve(site: Site) -> (u16, Arc<Site>) {
    let s = Arc::new(site);
    let app = Router::new().fallback(handler).with_state(s.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (port, s)
}

fn cmd(home: &Path, port: u16) -> Command {
    let base = format!("http://127.0.0.1:{}", port);
    let mut c = Command::new(BIN);
    c.env("STEAMWORKERS_HOME", home)
        .env("STEAMWORKERS_KEYSTORE", "file")
        .env("STEAMWORKERS_GITHUB_WEB", &base)
        .env("STEAMWORKERS_GITHUB_API", format!("{}/gh", base))
        .env("STEAMWORKERS_GITLAB", &base)
        .env("STEAMWORKERS_GITHUB_CLIENT_ID", "gh-client")
        .env("STEAMWORKERS_GITLAB_CLIENT_ID", "gl-client");
    c
}

async fn run(home: &Path, port: u16, args: &[&str], stdin: &str) -> Output {
    let mut c = cmd(home, port);
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let stdin = stdin.to_string();
    tokio::task::spawn_blocking(move || {
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn project() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("site");
    for (name, body) in [
        ("index.html", "<h1>hi</h1>"),
        ("css/main.css", "h1{}"),
        (".env", "PASSWORD=1"),
        ("node_modules/x/index.js", "x"),
        (".git/config", "x"),
        ("build.log", "x"),
        (".gitignore", "*.log\n"),
    ] {
        let f = p.join(name);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, body).unwrap();
    }
    d
}

const SENT: [&str; 3] = [".gitignore", "css/main.css", "index.html"];

#[tokio::test(flavor = "multi_thread")]
async fn connect_github_shows_the_code_waits_and_remembers_the_login() {
    let (port, s) = site(false).await;
    let home = tempfile::tempdir().unwrap();
    let o = run(home.path(), port, &["connect", "github"], "").await;
    let out = text(&o);
    assert!(o.status.success(), "{}", out);
    assert!(out.contains("CODE ABCD-1234") && out.contains("OPEN https://github.example/login/device") && out.contains("OK login=octo"), "{}", out);
    assert!(!out.contains("gho_secret"), "токен не печатается: {}", out);
    let asked = s.calls("POST /login/device/code")[0].to_string();
    assert!(asked.contains("gh-client") && asked.contains("repo") && asked.contains("workflow"), "{}", asked);
    assert_eq!(s.calls("POST /login/oauth/access_token").len(), 3);
    let o = run(home.path(), port, &["connections"], "").await;
    assert!(text(&o).contains("github ready=yes login=octo") && text(&o).contains("gitlab ready=yes login=-"), "{}", text(&o));
    let o = run(home.path(), port, &["disconnect", "github"], "").await;
    assert!(o.status.success());
    let o = run(home.path(), port, &["connections"], "").await;
    assert!(text(&o).contains("github ready=yes login=-"), "{}", text(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_gitlab_opens_the_link_with_the_code_and_refreshes_an_expired_token() {
    let (port, _) = site(false).await;
    let home = tempfile::tempdir().unwrap();
    let o = run(home.path(), port, &["connect", "gitlab"], "").await;
    assert!(text(&o).contains("OPEN https://gitlab.example/oauth/device?user_code=FOX1"), "{}", text(&o));
    assert!(o.status.success(), "{}", text(&o));
    let o = run(home.path(), port, &["git-credential", "get"], &format!("protocol=http\nhost=127.0.0.1:{}\n\n", port)).await;
    // в тесте GitHub и GitLab на одном адресе, подключён только GitLab
    assert!(text(&o).contains("username=oauth2\npassword=glpat_refreshed_token"), "{}", text(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn git_credential_is_silent_for_other_hosts() {
    let (port, _) = site(false).await;
    let home = tempfile::tempdir().unwrap();
    run(home.path(), port, &["connect", "gitlab"], "").await;
    for ask in ["protocol=https\nhost=example.org\n\n", &format!("protocol=ftp\nhost=127.0.0.1:{}\n\n", port)] {
        let o = run(home.path(), port, &["git-credential", "get"], ask).await;
        assert!(o.status.success() && o.stdout.is_empty(), "{}", text(&o));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_to_github_creates_a_private_repo_and_skips_secrets_and_junk() {
    let (port, s) = site(false).await;
    let home = tempfile::tempdir().unwrap();
    run(home.path(), port, &["connect", "github"], "").await;
    let dir = project();
    let o = run(home.path(), port, &["publish", dir.path().join("site").to_str().unwrap()], "").await;
    let out = text(&o);
    assert!(o.status.success(), "{}", out);
    assert!(out.contains("https://github.example/octo/site"), "{}", out);
    assert!(out.contains(".env"), "о пропущенном секрете надо сказать: {}", out);
    let made = &s.calls("POST /gh/user/repos")[0];
    assert_eq!((made["name"].as_str(), made["private"].as_bool()), (Some("site"), Some(true)));
    let tree = &s.calls("POST /gh/repos/octo/site/git/trees")[0];
    assert_eq!(tree["base_tree"], "tree1", "без base_tree файлы репозитория были бы удалены");
    let mut paths: Vec<&str> = tree["tree"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap()).collect();
    paths.sort();
    assert_eq!(paths, SENT);
    assert!(s.calls("POST /gh/repos/octo/site/git/blobs").is_empty(), "текст уходит одним запросом, иначе GitHub быстро ограничит");
    let index = tree["tree"].as_array().unwrap().iter().find(|e| e["path"] == "index.html").unwrap();
    assert_eq!(index["content"], "<h1>hi</h1>");
    let commit = &s.calls("POST /gh/repos/octo/site/git/commits")[0];
    assert_eq!((commit["tree"].as_str(), commit["parents"][0].as_str()), (Some("tree2"), Some("head1")));
    let refs = &s.calls("PATCH /gh/repos/octo/site/git/refs/heads/main")[0];
    assert_eq!((refs["sha"].as_str(), refs["force"].as_bool()), (Some("commit2"), Some(false)));
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_to_an_empty_github_repo_makes_the_first_commit() {
    let (port, s) = serve(Site { repo_exists: true, empty: true, ..Default::default() }).await;
    let home = tempfile::tempdir().unwrap();
    run(home.path(), port, &["connect", "github"], "").await;
    let dir = project();
    let o = run(home.path(), port, &["publish", dir.path().join("site").to_str().unwrap(), "--existing"], "").await;
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(s.calls("PUT /gh/repos/octo/site/contents/README.md").len(), 1);
    assert_eq!(s.calls("PATCH /gh/repos/octo/site/git/refs/heads/main").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_never_uploads_our_own_keys() {
    let (port, s) = site(true).await;
    let home = tempfile::tempdir().unwrap();
    run(home.path(), port, &["connect", "github"], "").await;
    let key = format!("sk-or-v1-{}", "k".repeat(64));
    std::fs::write(home.path().join("key"), &key).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("site");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("ok.txt"), "ok").unwrap();
    std::fs::write(p.join("leak.js"), format!("const k = '{}'", key)).unwrap();
    std::fs::write(p.join("token.txt"), "gho_secret_token_value").unwrap();
    let o = run(home.path(), port, &["publish", p.to_str().unwrap(), "--existing"], "").await;
    assert!(o.status.success(), "{}", text(&o));
    assert!(s.calls("POST /gh/user/repos").is_empty(), "репозиторий уже есть");
    let tree = &s.calls("POST /gh/repos/octo/site/git/trees")[0];
    assert_eq!(tree["tree"].as_array().unwrap().len(), 1, "{}", tree);
    assert_eq!(tree["tree"][0]["path"], "ok.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_to_gitlab_updates_existing_files_and_creates_new_ones() {
    let (port, s) = site(true).await;
    let home = tempfile::tempdir().unwrap();
    run(home.path(), port, &["connect", "gitlab"], "").await;
    let dir = project();
    let o = run(home.path(), port, &["publish", dir.path().join("site").to_str().unwrap(), "--to", "gitlab", "--message", "первая версия", "--existing"], "").await;
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("https://gitlab.example/fox/site"), "{}", text(&o));
    let c = &s.calls("POST /api/v4/projects/7/repository/commits")[0];
    assert_eq!((c["branch"].as_str(), c["commit_message"].as_str()), (Some("main"), Some("первая версия")));
    let mut acts: Vec<String> = c["actions"].as_array().unwrap().iter().map(|a| format!("{} {}", a["action"].as_str().unwrap(), a["file_path"].as_str().unwrap())).collect();
    acts.sort();
    assert_eq!(acts, ["create .gitignore", "create css/main.css", "update index.html"], "old.txt не удаляется");
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_without_a_login_says_what_to_do() {
    let (port, s) = site(false).await;
    let home = tempfile::tempdir().unwrap();
    let dir = project();
    let o = run(home.path(), port, &["publish", dir.path().join("site").to_str().unwrap()], "").await;
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("Подключ"), "{}", text(&o));
    assert!(s.seen.lock().unwrap().is_empty(), "без входа никуда не ходим");
}

/// Настоящий git с настройками, которые получает нейросеть на компьютере, должен взять пароль у нашей программы.
#[tokio::test(flavor = "multi_thread")]
async fn real_git_gets_the_password_through_the_agent_environment() {
    let (port, _) = site(false).await;
    let home = tempfile::tempdir().unwrap();
    run(home.path(), port, &["connect", "gitlab"], "").await;
    let base = format!("http://127.0.0.1:{}", port);
    let env = steam_workers::launch::git_env(Path::new(BIN), home.path(), &[base.clone()]);
    let mut git = Command::new("git");
    git.args(["credential", "fill"])
        .envs(env)
        .env("HOME", home.path())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("STEAMWORKERS_GITLAB", &base)
        .env("STEAMWORKERS_GITLAB_CLIENT_ID", "gl-client")
        .current_dir(home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let ask = format!("protocol=http\nhost=127.0.0.1:{}\n\n", port);
    let o = tokio::task::spawn_blocking(move || {
        let mut child = git.spawn().unwrap();
        child.stdin.take().unwrap().write_all(ask.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    assert!(text(&o).contains("password=glpat_refreshed_token"), "{}", text(&o));
}

/// Подключает GitHub и отправляет папку `name` с файлами; возвращает вывод, дом и папку.
async fn publish_files(port: u16, home: &Path, root: &Path, name: &str, files: &[(&str, &[u8])], extra: &[&str]) -> Output {
    if !home.join("git-tokens.json").exists() {
        run(home, port, &["connect", "github"], "").await;
    }
    let p = root.join(name);
    for (f, body) in files {
        let f = p.join(f);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, body).unwrap();
    }
    std::fs::create_dir_all(&p).unwrap();
    let mut args = vec!["publish", p.to_str().unwrap()];
    args.extend_from_slice(extra);
    run(home, port, &args, "").await
}

fn sent_paths(s: &Site) -> Vec<String> {
    let trees = s.calls("POST /gh/repos/octo/site/git/trees");
    let mut v: Vec<String> = trees.last().expect("дерево не отправлено")["tree"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_string()).collect();
    v.sort();
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_does_not_write_into_a_repository_it_has_never_published_to() {
    let (port, s) = site(true).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let o = publish_files(port, home.path(), root.path(), "site", &[("a.txt", b"a")], &[]).await;
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("--existing") && text(&o).contains("открытый"), "{}", text(&o));
    assert!(s.calls("POST /gh").is_empty() && s.calls("PATCH").is_empty(), "ничего не записано");
    let o = publish_files(port, home.path(), root.path(), "site", &[], &["--existing"]).await;
    assert!(o.status.success(), "{}", text(&o));
    // та же папка в тот же репозиторий: второй раз согласие не спрашиваем
    let o = publish_files(port, home.path(), root.path(), "site", &[("b.txt", b"b")], &[]).await;
    assert!(o.status.success(), "{}", text(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn russian_folder_names_become_distinct_latin_names() {
    let (port, s) = site(false).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    publish_files(port, home.path(), root.path(), "Мой сайт", &[("a.txt", b"a")], &[]).await;
    assert_eq!(s.calls("POST /gh/user/repos")[0]["name"], "Moy-sayt");
    let o = publish_files(port, home.path(), root.path(), "サイト", &[("a.txt", b"a")], &[]).await;
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("--name"), "{}", text(&o));
    assert_eq!(s.calls("POST /gh/user/repos").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn unchanged_files_are_skipped_and_modes_and_folders_are_kept() {
    // хеш — git hash-object для "<h1>hi</h1>"
    let remote = vec![
        ("same.html", "blob", "67326d339c10c9316a877c8e84d4b1208a8a35ad", "100644"),
        ("run.sh", "blob", "other", "100755"),
        ("docs", "tree", "t", "040000"),
        ("lib", "blob", "f", "100644"),
    ];
    let (port, s) = serve(Site { repo_exists: true, remote, ..Default::default() }).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let files: &[(&str, &[u8])] = &[("same.html", b"<h1>hi</h1>"), ("run.sh", b"echo"), ("docs", b"x"), ("lib/a.js", b"a"), ("pic.bin", b"\xff\x00\x01")];
    let o = publish_files(port, home.path(), root.path(), "site", files, &["--existing"]).await;
    assert!(o.status.success(), "{}", text(&o));
    // docs в репозитории папка, а lib файл: заменять их нельзя, это удалило бы содержимое
    assert_eq!(sent_paths(&s), ["pic.bin", "run.sh"], "{}", text(&o));
    assert!(text(&o).contains("docs") && text(&o).contains("lib/a.js"), "{}", text(&o));
    assert_eq!(s.calls("POST /gh/repos/octo/site/git/blobs").len(), 1, "двоичный файл идёт отдельно");
    if cfg!(not(unix)) {
        let tree = s.calls("POST /gh/repos/octo/site/git/trees")[0].clone();
        assert!(tree["tree"].as_array().unwrap().iter().any(|e| e["path"] == "run.sh" && e["mode"] == "100755"), "{}", tree);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_upload_answer_never_deletes_a_file() {
    let (port, s) = serve(Site { repo_exists: true, broken_blob: true, ..Default::default() }).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let o = publish_files(port, home.path(), root.path(), "site", &[("pic.bin", b"\xff\x00")], &["--existing"]).await;
    assert!(!o.status.success(), "{}", text(&o));
    assert!(s.calls("POST /gh/repos/octo/site/git/trees").is_empty() && s.calls("PATCH").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn too_many_requests_are_waited_out() {
    let (port, s) = serve(Site { repo_exists: true, throttle: Mutex::new(1), ..Default::default() }).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let o = publish_files(port, home.path(), root.path(), "site", &[("a.txt", b"a")], &["--existing"]).await;
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(s.calls("POST /gh/repos/octo/site/git/trees").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn common_secret_files_and_keys_are_not_uploaded() {
    let (port, s) = site(false).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let token = format!("const t = 'ghp_{}'", "a".repeat(36));
    let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nabc";
    let files: &[(&str, &[u8])] = &[
        ("ok.txt", b"ok"), ("example.env.example", b"X="), (".git-credentials", b"x"), (".envrc", b"x"), ("prod.env", b"x"),
        ("id_ecdsa", b"x"), (".pypirc", b"x"), ("credentials.json", b"{}"), ("service-account-prod.json", b"{}"),
        ("t.js", token.as_bytes()), ("k.txt", pem.as_bytes()),
    ];
    let o = publish_files(port, home.path(), root.path(), "site", files, &[]).await;
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(sent_paths(&s), ["example.env.example", "ok.txt"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_wants_a_folder() {
    let (port, s) = site(false).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    run(home.path(), port, &["connect", "github"], "").await;
    let f = root.path().join("index.html");
    std::fs::write(&f, "x").unwrap();
    let o = run(home.path(), port, &["publish", f.to_str().unwrap()], "").await;
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(s.calls("POST /gh/user/repos").is_empty());
}

#[test]
fn agent_notes_are_added_updated_and_never_wipe_the_users_file() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("AGENTS.md");
    steam_workers::launch::write_git_notes(&f, Path::new("/old/steam-workers")).unwrap();
    std::fs::write(&f, format!("mine\n{}tail\n", std::fs::read_to_string(&f).unwrap())).unwrap();
    steam_workers::launch::write_git_notes(&f, Path::new("/new/steam-workers")).unwrap();
    let t = std::fs::read_to_string(&f).unwrap();
    assert!(t.starts_with("mine\n") && t.contains("tail") && t.contains("/new/steam-workers") && !t.contains("/old/"), "{}", t);
    assert_eq!(t.matches("## GitHub and GitLab").count(), 1, "{}", t);
    let cp1251: &[u8] = b"\xcf\xf0\xe0\xe2\xe8\xeb\xe0";
    std::fs::write(&f, cp1251).unwrap();
    steam_workers::launch::write_git_notes(&f, Path::new("/new/steam-workers")).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), cp1251, "непонятный файл не трогаем");
}

#[test]
fn agent_notes_replace_the_section_of_the_old_name() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("AGENTS.md");
    std::fs::write(&f, "mine\n<!-- steam-workers git -->\nold text /old/exe\n<!-- /steam-workers git -->\ntail\n").unwrap();
    steam_workers::launch::write_git_notes(&f, Path::new("/new/exe")).unwrap();
    let t = std::fs::read_to_string(&f).unwrap();
    assert!(t.starts_with("mine\n") && t.ends_with("tail\n") && t.contains("/new/exe"), "{}", t);
    assert!(!t.contains("steam-workers") && !t.contains("/old/exe"), "{}", t);
    assert_eq!(t.matches("<!-- cosmo-coder git -->").count(), 1, "{}", t);
}

#[test]
fn agent_notes_merge_old_and_new_sections_into_one() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("AGENTS.md");
    std::fs::write(&f, "<!-- cosmo-coder git -->\nnew /a\n<!-- /cosmo-coder git -->\nmid\n<!-- steam-workers git -->\nold /b\n<!-- /steam-workers git -->\nend\n").unwrap();
    steam_workers::launch::write_git_notes(&f, Path::new("/c/exe")).unwrap();
    let t = std::fs::read_to_string(&f).unwrap();
    assert_eq!(t.matches("## GitHub and GitLab").count(), 1, "{}", t);
    assert!(t.contains("mid\n") && t.contains("end\n") && t.contains("/c/exe") && !t.contains("steam-workers"), "{}", t);
}

#[test]
fn commit_signature_of_the_old_name_is_rewritten() {
    use steam_workers::{gitconnect::Host, launch::write_git_identity};
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join(".gitconfig");
    std::fs::write(&f, "# steam-workers\n[user]\n\tname = old\n").unwrap();
    write_git_identity(&f, Host::GitHub, "fresh", Some(7)).unwrap();
    let t = std::fs::read_to_string(&f).unwrap();
    assert!(t.starts_with("# cosmo-coder\n") && t.contains("name = fresh") && !t.contains("old"), "{}", t);
}

#[test]
fn commit_signature_follows_the_connected_account() {
    use steam_workers::{gitconnect::Host, launch::write_git_identity};
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join(".gitconfig");
    write_git_identity(&f, Host::GitHub, "first", Some(1)).unwrap();
    write_git_identity(&f, Host::GitHub, "second", Some(2)).unwrap();
    let t = std::fs::read_to_string(&f).unwrap();
    assert!(t.contains("name = second") && t.contains("2+second@users.noreply.github.com") && !t.contains("first"), "{}", t);
    std::fs::write(&f, "[user]\n\tname = Mine\n").unwrap();
    write_git_identity(&f, Host::GitLab, "third", Some(3)).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "[user]\n\tname = Mine\n", "подпись пользователя не трогаем");
}

#[tokio::test(flavor = "multi_thread")]
async fn publish_refuses_folders_holding_our_data_the_home_or_keys() {
    let (port, s) = site(false).await;
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("user/data");
    std::fs::create_dir_all(&data).unwrap();
    run(&data, port, &["connect", "github"], "").await;
    for (name, file) in [("user/page.html", "x"), ("user/data/agent/home/note.txt", "x"), ("user/.ssh/config", "x"), ("user/data/agent/sandbox/site/index.html", "x")] {
        let f = root.path().join(name);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, file).unwrap();
    }
    // всё, внутри чего лежат наши данные, сами данные вне рабочей папки и папки ключей
    for refused in ["", "user", "user/data", "user/data/agent/home", "user/.ssh"] {
        let o = run(&data, port, &["publish", root.path().join(refused).to_str().unwrap(), "--name", "x"], "").await;
        assert_eq!(o.status.code(), Some(2), "«{refused}»: {}", text(&o));
    }
    assert!(s.calls("POST /gh").is_empty(), "ничего не отправлено");
    // домашняя папка запрещена, даже если данные программы лежат в другом месте
    #[cfg(not(windows))]
    let house = {
        let house = root.path().join("house");
        std::fs::create_dir_all(&house).unwrap();
        std::fs::write(house.join("a.txt"), "x").unwrap();
        house
    };
    // Windows берёт профиль у системы, а не из HOME/USERPROFILE: проверяем настоящий,
    // отказ приходит до любой отправки (а отправка была бы только на тестовый сервер)
    #[cfg(windows)]
    let house = directories::UserDirs::new().unwrap().home_dir().to_path_buf();
    let mut c = cmd(&data, port);
    c.env("HOME", &house).env("USERPROFILE", &house).args(["publish", house.to_str().unwrap(), "--name", "x"]);
    let o = tokio::task::spawn_blocking(move || c.output().unwrap()).await.unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(s.calls("POST /gh").is_empty(), "домашняя папка не отправлена");
    let o = run(&data, port, &["publish", data.join("agent/sandbox/site").to_str().unwrap()], "").await;
    assert!(o.status.success(), "{}", text(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_of_other_services_are_not_uploaded() {
    let (port, s) = site(false).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // ключи собираются из частей, чтобы сам репозиторий не выглядел утечкой
    let keys = [
        format!("sk-proj-{}", "a1_-".repeat(12)),
        format!("sk-ant-api03-{}", "a1".repeat(24)),
        format!("sk-{}", "a1".repeat(24)),
        format!("AIza{}", "b".repeat(35)),
        format!("AKIA{}", "ABCD".repeat(4)),
        format!("sk_live_{}", "c".repeat(24)),
        format!("xoxb-{}-{}", "1".repeat(12), "d".repeat(24)),
        format!("123456789:AA{}", "e".repeat(33)),
        format!("hf_{}", "f".repeat(34)),
        format!("nvapi-{}", "g".repeat(48)),
    ];
    let named: Vec<(String, String)> = keys.iter().enumerate().map(|(i, k)| (format!("k{i}.js"), format!("const k = \"{k}\";"))).collect();
    let mut files: Vec<(&str, &[u8])> = named.iter().map(|(n, b)| (n.as_str(), b.as_bytes())).collect();
    files.extend_from_slice(&[
        (".dev.vars", b"x".as_slice()), (".streamlit/secrets.toml", b"x"), (".aws/credentials", b"x"), (".ssh/config", b"x"), ("keystore.properties", b"x"),
        // похожее на ключ, но не ключ
        ("spin.css", b".sk-fading-circle-dot-container-with-a-long-name{}"), ("time.txt", b"at 123456789:30 today"),
    ]);
    let o = publish_files(port, home.path(), root.path(), "site", &files, &[]).await;
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(sent_paths(&s), ["spin.css", "time.txt"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn consent_for_a_closed_repository_does_not_cover_it_once_it_is_open() {
    let (port, s) = site(true).await;
    let (home, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let folder = root.path().join("site");
    std::fs::create_dir_all(&folder).unwrap();
    // так запомнилось, пока репозиторий был закрытым; сейчас он открытый
    let key = folder.canonicalize().unwrap().display().to_string();
    std::fs::write(home.path().join("published.json"), serde_json::json!({key: ["github:octo/site:closed", "github:octo/site"]}).to_string()).unwrap();
    let o = publish_files(port, home.path(), root.path(), "site", &[("a.txt", b"a")], &[]).await;
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(s.calls("POST /gh").is_empty() && s.calls("PATCH").is_empty());
}
