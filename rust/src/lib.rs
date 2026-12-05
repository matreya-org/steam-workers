#![allow(dead_code)]
pub mod chain;
pub mod errors;
pub mod gitconnect;
#[cfg(not(target_os = "android"))]
pub mod gui;
pub mod guards;
pub mod keystore;
pub mod launch;
pub mod mcp;
pub mod oauth;
pub mod openrouter;
pub mod paths;
pub mod publish;
pub mod ratelimit;
pub mod research;
pub mod router;
pub mod state;
pub mod texts;
pub mod uistate;
pub mod workers;

use clap::{Parser, Subcommand};
use errors::SwError;

#[derive(Parser)]
#[command(name = "steam-workers", version, about = "Бесплатные нейросети с автопереключением моделей")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Запустить программу для кода (opencode или claude) через роутер free-auto
    Launch { target: String },
    /// Запустить только роутер (для проверки): печатает порт и токен и работает до Ctrl-C
    Router,
    /// Проверка сети по шагам (адрес, соединение, HTTPS) с полной цепочкой причин ошибок
    NetTest { #[arg(default_value = "openrouter.ai")] host: String },
    /// Войти через OpenRouter: печатает строку `AUTH_URL <адрес>` для браузера, ждёт ответа, сохраняет ключ и печатает `OK ...`
    SignIn,
    /// Состояние ключа, лимитов и цепочки моделей
    Status,
    /// Показать текущую цепочку бесплатных моделей
    Chain,
    /// Сохранить ключ OpenRouter (читается со стандартного ввода)
    KeySet,
    /// Задать вопрос воркеру-исследователю (без --worker: по памяти модели, без материалов)
    Ask {
        question: String,
        #[arg(long)]
        worker: Option<String>,
        #[arg(long)]
        cross: bool,
    },
    /// MCP-сервер воркера (его запускают программы для кода)
    Mcp { name: String },
    /// Подключить GitHub или GitLab входом по коду: печатает `CODE <код>`, `OPEN <адрес>`, затем `OK login=...`
    Connect { host: String },
    /// Кто подключён: по строке на сайт, `ready=yes` если вход настроен в этой сборке
    Connections,
    /// Забыть доступ к GitHub или GitLab
    Disconnect { host: String },
    /// Отправить папку проекта в репозиторий (новый создаётся приватным)
    Publish {
        dir: std::path::PathBuf,
        /// github или gitlab; по умолчанию тот, что подключён
        #[arg(long)]
        to: Option<String>,
        /// имя репозитория (или owner/repo); по умолчанию имя папки
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        message: Option<String>,
        /// создать новый репозиторий открытым
        #[arg(long)]
        public: bool,
        /// записать в уже существующий репозиторий, куда эта папка ещё не отправлялась
        #[arg(long)]
        existing: bool,
    },
    /// Помощник git для паролей (его вызывает сам git)
    #[command(hide = true)]
    GitCredential { op: String },
    /// Управление воркерами
    Worker {
        #[command(subcommand)]
        cmd: WorkerCmd,
    },
}

#[derive(Subcommand)]
enum WorkerCmd {
    /// Список воркеров
    List,
    /// Создать воркера: роль reader | critic | compare или свой текст
    Create {
        name: String,
        #[arg(long, default_value = "reader")]
        role: String,
        /// куда подключить: opencode, claude, antigravity (можно несколько)
        #[arg(long = "target")]
        targets: Vec<String>,
    },
    /// Удалить воркера
    Delete { name: String },
    /// Переписать записи Antigravity под текущий путь программы
    Repair,
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.cmd {
        None => {
            // окно открывается в main() на главном потоке (требование macOS); на Android окна в этой программе нет
            Ok(())
        }
        Some(Cmd::Launch { target }) => launch::launch(&target).await,
        Some(Cmd::Router) => {
            let (key, _) = launch::check_ready().await?;
            let r = launch::start_router(key).await?;
            println!("{}", serde_json::json!({"port": r.port, "token": r.token}));
            tokio::signal::ctrl_c().await?;
            Ok(())
        }
        Some(Cmd::NetTest { host }) => {
            use std::net::ToSocketAddrs;
            println!("1. поиск адреса {}:443", host);
            let addrs: Vec<_> = match format!("{}:443", host).to_socket_addrs() {
                Ok(a) => a.collect(),
                Err(e) => {
                    println!("   НЕТ: {}", e);
                    return Ok(());
                }
            };
            println!("   адреса: {:?}", addrs);
            for a in addrs.iter().take(4) {
                let t0 = std::time::Instant::now();
                match std::net::TcpStream::connect_timeout(a, std::time::Duration::from_secs(6)) {
                    Ok(_) => println!("2. соединение с {}: OK за {} мс", a, t0.elapsed().as_millis()),
                    Err(e) => println!("2. соединение с {}: НЕТ: {}", a, e),
                }
            }
            println!("3. HTTPS GET https://{}/api/v1/models", host);
            match openrouter::client().get(format!("https://{}/api/v1/models", host)).send().await {
                Ok(r) => println!("   OK: HTTP {}", r.status().as_u16()),
                Err(e) => {
                    println!("   НЕТ: {}", e);
                    let mut s: Option<&dyn std::error::Error> = std::error::Error::source(&e);
                    while let Some(x) = s {
                        println!("   причина: {}", x);
                        s = x.source();
                    }
                }
            }
            Ok(())
        }
        Some(Cmd::SignIn) => {
            let raw = oauth::sign_in(
                |url| {
                    println!("AUTH_URL {}", url);
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                },
                &openrouter::upstream_base(),
                oauth::AUTH_URL,
                launch::MAX_AGENT_KEY_LIMIT,
                std::time::Duration::from_secs(600),
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            )
            .await?;
            let key = keystore::clean_key(&raw).map_err(SwError::Refused)?;
            let info = openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &key).await?;
            if !launch::has_spend_cap(&info) {
                // не сохраняем вовсе: файл ключа читаем агентом, даже пока роутер работает со старым ключом
                println!("NOLIMIT usage={}", info.usage);
                return errors::refused(format!(
                    "Ключ без лимита трат не выше ${} не сохранён. Войдите ещё раз и оставьте этот лимит на странице OpenRouter; лишний ключ можно удалить на openrouter.ai/settings/keys",
                    launch::MAX_AGENT_KEY_LIMIT
                ));
            }
            keystore::set_key(&key)?;
            println!("OK limit={} usage={}", info.limit.unwrap_or_default(), info.usage);
            Ok(())
        }
        Some(Cmd::Status) => {
            let st = state::Store::new(paths::state_file()).load();
            match keystore::get_key() {
                None => println!("Ключ: нет"),
                Some(k) => {
                    let i = openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &k).await?;
                    println!("Ключ: есть · лимит: {} · расход: ${:.6} · бесплатных запросов осталось: {}", i.limit.map(|l| format!("${}", l)).unwrap_or("нет".into()), i.usage, i.free_remaining.map(|n| n.to_string()).unwrap_or("?".into()));
                }
            }
            println!("Предохранитель: {}", if st.halt { "СРАБОТАЛ" } else { "в норме" });
            Ok(())
        }
        Some(Cmd::Chain) => {
            let key = keystore::get_key().ok_or_else(|| SwError::Refused("Ключ не найден".into()))?;
            let m = openrouter::models(&openrouter::client(), &openrouter::upstream_base(), &key).await?;
            for (i, id) in chain::build_chain(&m).iter().enumerate() {
                println!("{:>2}. {}", i + 1, id);
            }
            Ok(())
        }
        Some(Cmd::Ask { question, worker, cross }) => {
            let (path, ok) = match worker {
                Some(w) => workers::ask_worker(&w, &question, cross).await?,
                None => research::ask(&research::Ctx::from_env()?, &question, &[], cross, None, None).await?,
            };
            println!("{}{}", if ok { "готово: " } else { "без ответа: " }, path.display());
            Ok(())
        }
        Some(Cmd::Mcp { name }) => mcp::run(&name).await,
        Some(Cmd::Connect { host }) => {
            let host = gitconnect::Host::parse(&host)?;
            let login = gitconnect::connect(host, |code, url| {
                println!("CODE {}", code);
                println!("OPEN {}", url);
                let _ = std::io::Write::flush(&mut std::io::stdout());
            })
            .await?;
            println!("OK login={}", login);
            Ok(())
        }
        Some(Cmd::Connections) => {
            for h in gitconnect::Host::ALL {
                println!("{} ready={} login={}", h.id(), if h.client_id().is_empty() { "no" } else { "yes" }, gitconnect::login(h).unwrap_or_else(|| "-".into()));
            }
            Ok(())
        }
        Some(Cmd::Disconnect { host }) => {
            let host = gitconnect::Host::parse(&host)?;
            gitconnect::forget(host)?;
            println!("{}: доступ забыт. Отозвать его полностью можно в настройках сайта.", host.title());
            Ok(())
        }
        Some(Cmd::Publish { dir, to, name, message, public, existing }) => {
            let to = to.map(|t| gitconnect::Host::parse(&t)).transpose()?;
            let done = publish::publish(&dir, publish::Options { to, name, message, public, existing }).await?;
            for s in &done.skipped {
                println!("Не отправлено (секрет, слишком большой файл или занятое место): {}", s);
            }
            let kind = if done.private { "закрытый" } else { "открытый" };
            println!("Отправлено изменённых файлов: {}. Репозиторий{} {}: {}", done.files, if done.created { " новый," } else { "," }, kind, done.url);
            Ok(())
        }
        Some(Cmd::GitCredential { op }) => {
            if op != "get" {
                return Ok(()); // store и erase: хранить за git нечего
            }
            let mut ask = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut ask)?;
            if let Some(answer) = gitconnect::credential(&ask).await? {
                print!("{}", answer);
            }
            Ok(())
        }
        Some(Cmd::Worker { cmd }) => {
            match cmd {
                WorkerCmd::List => {
                    for n in workers::list_workers() {
                        let w = workers::load(&n)?;
                        println!("{} · подключён: {}", n, if w.targets.is_empty() { "никуда".to_string() } else { w.targets.join(", ") });
                    }
                }
                WorkerCmd::Create { name, role, targets } => {
                    for note in workers::create_worker(&name, &workers::role_text(&role), &targets)? {
                        println!("{}", note);
                    }
                    println!("Воркер {} создан. Материалы кладите в {}", name, workers::materials_dir(&name).display());
                }
                WorkerCmd::Delete { name } => println!("{}", workers::delete_worker(&name)?),
                WorkerCmd::Repair => println!("переписаны записи Antigravity для воркеров: {}", workers::repair()?.join(", ")),
            }
            Ok(())
        }
        Some(Cmd::KeySet) => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let key = keystore::clean_key(&line).map_err(SwError::Refused)?;
            let info = openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &key).await.map_err(|_| SwError::Refused("OpenRouter не принял ключ. Скопируйте его целиком и повторите.".into()))?;
            let where_ = keystore::set_key(&key)?;
            println!("Ключ принят и сохранён: {}.", where_);
            match info.limit {
                Some(l) if l <= launch::MAX_AGENT_KEY_LIMIT => println!("Лимит трат ${}: агенты можно запускать.", l),
                _ => println!("Внимание: у ключа нет лимита трат не выше ${}. Агенты не запустятся, пока не создадите ключ с Credit limit 0.5.", launch::MAX_AGENT_KEY_LIMIT),
            }
            Ok(())
        }
    }
}

pub fn cli_main() {
    let cli = Cli::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("не удалось запустить среду выполнения");
    #[cfg(not(target_os = "android"))]
    if cli.cmd.is_none() {
        if let Err(e) = gui::run(rt.handle().clone()) {
            eprintln!("{}", e);
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = rt.block_on(run(cli)) {
        let code = e.downcast_ref::<SwError>().map(|s| s.code()).unwrap_or(1);
        eprintln!("{}", e);
        std::process::exit(code);
    }
}

#[cfg(not(target_os = "android"))]
/// Точка входа оконной программы: окно открывается на главном потоке (требование macOS).
pub fn gui_main() {
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => return report_gui_error(&e.to_string()),
    };
    if let Err(e) = gui::run(rt.handle().clone()) {
        report_gui_error(&e.to_string());
    }
}

#[cfg(not(target_os = "android"))]
/// У оконной программы Windows нет консоли: ошибка запуска сохраняется в файл рядом с данными.
fn report_gui_error(msg: &str) {
    eprintln!("{}", msg);
    let _ = std::fs::create_dir_all(paths::data_dir());
    let _ = std::fs::write(paths::data_dir().join("gui-error.log"), msg);
    std::process::exit(1);
}
