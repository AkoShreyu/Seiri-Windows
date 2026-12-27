//! Seiri for Windows. On Windows this opens the Fluent / MicaAlt GPUI shell.
//! On other operating systems it logs the version and exits so the workspace still builds.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod bridge_ui;
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod gpu_thumbs;
#[cfg(windows)]
mod lightbox;
#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod organize_cleanup;
#[cfg(windows)]
mod organize_smart_albums;
#[cfg(windows)]
mod organize_view;
#[cfg(windows)]
mod preview_pane;
#[cfg(windows)]
mod quick_actions;
#[cfg(windows)]
mod settings_view;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod shortcuts;
#[cfg(windows)]
mod tagging_view;
#[cfg(windows)]
mod tags_view;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod updater_ui;
#[cfg(windows)]
mod video_host;
#[cfg(windows)]
mod win_dialogs;

fn main() {
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == seiri_media::OPEN_WITH_FOLDER_ARG)
    {
        std::process::exit(seiri_media::open_with_folder_helper_main());
    }
    let guard = seiri_app::init_logging();
    seiri_app::sweep_stale_update_backups();
    let code = dispatch();
    tracing::info!("clean shutdown");
    drop(guard);
    if code != 0 {
        std::process::exit(code);
    }
}

#[cfg(windows)]
fn dispatch() -> i32 {
    let adapter = gpu::adapter_name();
    seiri_app::log_startup("d3d11", adapter.as_deref());
    let res = ui::run(adapter.unwrap_or_else(|| "Unknown GPU".to_string()));
    bridge_ui::shutdown();
    video_host::shutdown();
    match res {
        Ok(()) => 0,
        Err(err) => {
            tracing::error!(error = %err, "failed to open the Seiri window");
            1
        }
    }
}

#[cfg(not(windows))]
fn dispatch() -> i32 {
    seiri_app::log_startup("none", Some("unavailable"));
    eprintln!(
        "Seiri v{} targets Windows (GPUI + D3D11). No window is opened on this OS.",
        env!("CARGO_PKG_VERSION")
    );
    0
}
