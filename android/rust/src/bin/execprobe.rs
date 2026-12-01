//! Крошечный исполняемый файл для проверки: может ли приложение запустить собственный бинарник из nativeLibraryDir.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!(
        "execprobe: запущен · аргументы={:?} · exe={:?} · cwd={:?}",
        args,
        std::env::current_exe().ok(),
        std::env::current_dir().ok()
    );
}
