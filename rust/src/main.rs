#![allow(dead_code)]
mod chain;
mod errors;
mod gui;
mod guards;
mod keystore;
mod launch;
mod oauth;
mod openrouter;
mod paths;
mod router;
mod state;
mod texts;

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
    /// Состояние ключа, лимитов и цепочки моделей
    Status,
    /// Показать текущую цепочку бесплатных моделей
    Chain,
    /// Сохранить ключ OpenRouter (читается со стандартного ввода)
    KeySet,
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.cmd {
        None => {
            // окно открывается в main() на главном потоке (требование macOS)
            Ok(())
        }
        Some(Cmd::Launch { target }) => launch::launch(&target).await,
        Some(Cmd::Router) => {
            let (key, _) = launch::check_ready(false).await?;
            let r = launch::start_router(key).await?;
            println!("{}", serde_json::json!({"port": r.port, "token": r.token}));
            tokio::signal::ctrl_c().await?;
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

fn main() {
    let cli = Cli::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("не удалось запустить среду выполнения");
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
