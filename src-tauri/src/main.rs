// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // WinV-plus：守护任务拉起时，若程序已在运行或用户刚主动退出，在加载任何界面前直接退出。
    if eco_paste_lib::watchdog::should_exit_early() {
        return;
    }
    eco_paste_lib::run()
}
