// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // 在线更新后由旧版本拉起：先等旧进程完全退出，再走后面的单实例 / 守护逻辑。
    eco_paste_lib::self_update::wait_for_previous_instance();
    // WinV-plus：守护任务拉起时，若程序已在运行或用户刚主动退出，在加载任何界面前直接退出。
    if eco_paste_lib::watchdog::should_exit_early() {
        return;
    }
    eco_paste_lib::run()
}
