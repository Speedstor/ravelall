mod control;
mod direct;
mod hooks;
mod pty;
mod target;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(pty::PtyState::default())
        .manage(control::ControlState::default())
        .invoke_handler(tauri::generate_handler![
            pty::pty_start,
            pty::pty_write,
            pty::pty_resize,
            pty::app_quit,
            pty::app_info,
            pty::ssh_key_install,
            target::ssh_hosts,
            hooks::hooks_status,
            hooks::hooks_install,
            control::tmux_select_window,
            control::tmux_new_window,
            control::tmux_name_bird,
            control::tmux_set_bird_state,
            control::tmux_watch_bird,
            control::tmux_ask_window
        ])
        .setup(|app| {
            use tauri::Manager;
            if let Ok(dir) = app.path().app_config_dir() {
                direct::set_store(dir);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                control::shutdown(app);
            }
        });
}
