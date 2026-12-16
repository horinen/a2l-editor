#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use clap::Parser;
use commands::{AppState, AutoLoadFiles};
use std::sync::Mutex;

#[derive(Parser)]
#[command(name = "a2l-editor")]
struct Cli {
    /// 自动加载数据包路径
    #[arg(short, long)]
    package: Option<String>,
    /// 自动加载 A2L 文件路径
    #[arg(short, long)]
    a2l: Option<String>,
}

fn main() {
    let cli = Cli::parse();
    let mut package_path = cli.package;
    let mut a2l_path = cli.a2l;
    
    // 如果命令行参数为空，尝试从环境变量读取
    if package_path.is_none() {
        package_path = std::env::var("A2L_TEST_PACKAGE").ok();
    }
    if a2l_path.is_none() {
        a2l_path = std::env::var("A2L_TEST_A2L").ok();
    }
    
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(Mutex::new(AppState::default()))
        // 启动参数（或环境变量）指定的文件交给前端来取（take_auto_load_files）。
        // 不在这里发事件：setup 执行时页面还没开始监听，事件会丢
        .manage(Mutex::new(AutoLoadFiles {
            package: package_path,
            a2l: a2l_path,
        }))
        .setup(|app| {
            #[cfg(debug_assertions)]
            {
                use tauri::Manager;
                let window = app.get_webview_window("main").unwrap();
                window.open_devtools();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::load_elf,
            commands::load_package,
            commands::generate_package,
            commands::load_a2l,
            commands::take_auto_load_files,
            commands::search_elf_entries,
            commands::get_elf_count,
            commands::search_elf_count,
            commands::search_a2l_variables,
            commands::search_a2l_count,
            commands::get_a2l_names,
            commands::get_a2l_variables,
            commands::export_entries,
            commands::delete_variables,
            commands::save_a2l_changes,
            commands::update_a2l_addresses,
            commands::list_compu_methods,
            commands::get_compu_method,
            commands::save_compu_method_cmd,
            commands::delete_compu_method_cmd,
            commands::preview_compu_method_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
