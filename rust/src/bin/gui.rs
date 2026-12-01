// В выпуске под Windows у оконной программы нет чёрного окна консоли.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() {
    steam_workers::gui_main();
}

// На Android окно рисует Kotlin-оболочка: этот файл пустой, чтобы пакет собирался.
#[cfg(target_os = "android")]
fn main() {}
