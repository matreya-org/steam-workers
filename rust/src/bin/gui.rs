// В выпуске под Windows у оконной программы нет чёрного окна консоли.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    steam_workers::gui_main();
}
