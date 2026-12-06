pub mod chain;
pub mod errors;
pub mod facts;
pub mod gitconnect;
#[cfg(not(target_os = "android"))]
pub mod gui;
#[cfg(not(target_os = "android"))]
mod gui_facts;
pub mod keystore;
pub mod launch;
pub mod legacy;
pub mod oauth;
pub mod openrouter;
pub mod paths;
pub mod project;
pub mod publish;
pub mod ratelimit;
pub mod router;
pub mod secrets;
#[cfg(not(target_os = "android"))]
pub mod space;
pub mod state;
pub mod texts;
pub mod uistate;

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
    /// Создать папку проекта внутри рабочей папки и напечатать её путь
    NewProject { root: std::path::PathBuf, name: String },
    /// Войти через OpenRouter: печатает строку `AUTH_URL <адрес>` для браузера, ждёт ответа, сохраняет ключ и печатает `OK ...`
    SignIn,
    /// Состояние ключа, лимитов и цепочки моделей
    Status,
    /// Показать текущую цепочку бесплатных моделей
    Chain,
    /// Сохранить ключ OpenRouter (читается со стандартного ввода)
    KeySet,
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
    /// Бум Бум из чата: заявка на проверку файла и то, что человек разрешил передать
    #[command(disable_help_subcommand = true)]
    Facts {
        #[command(subcommand)]
        cmd: FactsCmd,
    },
}

#[derive(Subcommand)]
enum FactsCmd {
    /// Попросить проверить файл из рабочей папки: печатает `REQUEST <номер>`; проверку запускает человек в Cosmo Coder
    Request {
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// Что человек разрешил передать по заявке
    Result { id: String },
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.cmd {
        None => {
            // окно открывается в main() на главном потоке (требование macOS); на Android окна в этой программе нет
            Ok(())
        }
        Some(Cmd::Launch { target }) => launch::launch(&target).await,
        Some(Cmd::Router) => {
            let (key, info) = launch::check_ready().await?;
            let store = state::Store::new(paths::state_file());
            launch::note_usage(&store, &info)?;
            let r = launch::start_router(key.clone()).await?;
            println!("{}", serde_json::json!({"port": r.port, "token": r.token}));
            tokio::select! {
                stopped = tokio::signal::ctrl_c() => Ok(stopped?),
                halted = launch::watch_usage(&store, &key, info.usage) => Err(halted),
            }
        }
        Some(Cmd::NewProject { root, name }) => {
            let path = project::create(&root, &name).map_err(SwError::Refused)?;
            println!("{}", path.display());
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
                println!("NOLIMIT usage={}", info.usage); // строка для приложения на телефоне
            }
            launch::accept_key(&key, &info)?;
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
        Some(Cmd::Facts { cmd }) => {
            // хранилища ключей не открываются, наружу ничего не уходит
            let env = facts::env::Env::for_cli();
            match cmd {
                FactsCmd::Request { file } => {
                    let r = facts::request::create(&env, &file).map_err(|e| SwError::Refused(e.to_string()))?;
                    println!("REQUEST {}", r.id);
                    if !facts::request::app_alive(&env) {
                        println!("Откройте Cosmo Coder: заявка ждёт 30 минут");
                    }
                }
                FactsCmd::Result { id } => match facts::request::shared(&env, &id) {
                    Some(text) => println!("{text}"),
                    None => println!("Пока нечего передать"),
                },
            }
            Ok(())
        }
        Some(Cmd::KeySet) => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let key = keystore::clean_key(&line).map_err(SwError::Refused)?;
            let info = openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &key).await.map_err(|_| SwError::Refused("OpenRouter не принял ключ. Скопируйте его целиком и повторите.".into()))?;
            let where_ = launch::accept_key(&key, &info)?;
            println!("Ключ принят и сохранён: {}.", where_);
            Ok(())
        }
    }
}

pub fn cli_main() {
    let cli = Cli::parse();
    // команды, которые запускает нейросеть, системное хранилище ключей не открывают и папку данных не переносят
    let mode = match &cli.cmd {
        Some(Cmd::GitCredential { .. } | Cmd::Facts { .. } | Cmd::Publish { .. }) => legacy::Mode::DirOnly,
        _ => legacy::Mode::Full,
    };
    legacy::migrate_once(mode);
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
    legacy::migrate_once(legacy::Mode::Full);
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
