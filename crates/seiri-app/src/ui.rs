//! Desktop GPUI startup and Fluent shell window host.

use gpui::{App, AppContext, WindowBounds, WindowOptions, px, size};
use seiri_ui::title_bar::window_options;
use seiri_ui::{BackdropMode, IconAssets, Interface, accent, root, themes};

use crate::shell::{SeiriShell, register_keybindings};

pub fn run(gpu_adapter: String) -> Result<(), String> {
    let settings = seiri_app::load_settings();
    if let Some(hex) = settings.appearance.accent_override.as_deref()
        && let Some(rgb24) = accent::parse_hex_rgb(hex)
    {
        accent::set_override(Some(rgb24));
    }

    let db_path = seiri_app::database_path();
    let theme_id = settings.appearance.theme.clone();
    let backdrop = BackdropMode::parse(&settings.appearance.backdrop);

    gpui_platform::application()
        .with_assets(IconAssets)
        .run(move |cx: &mut App| {
            seiri_ui::init(cx, Interface::Workspace);
            register_keybindings(cx);

            let custom_dir = themes::default_themes_dir();
            themes::apply_live(&theme_id, backdrop, custom_dir.as_deref(), cx);

            let theme_watch = theme_id.clone();
            accent::follow_system_accent(cx, move |cx| {
                let live_settings = seiri_app::load_settings();
                let live_backdrop = BackdropMode::parse(&live_settings.appearance.backdrop);
                let live_theme = if live_settings.appearance.theme.is_empty() {
                    theme_watch.as_str()
                } else {
                    live_settings.appearance.theme.as_str()
                };
                let dir = themes::default_themes_dir();
                themes::apply_live(live_theme, live_backdrop, dir.as_deref(), cx);
            });

            let mut options: WindowOptions = window_options();
            options.window_bounds = Some(WindowBounds::centered(
                None,
                size(px(1240.0), px(780.0)),
                cx,
            ));
            options.window_background = backdrop.window_background();
            options.window_min_size = Some(size(px(760.0), px(500.0)));
            if let Some(titlebar) = options.titlebar.as_mut() {
                titlebar.title = Some(format!("Seiri v{}", seiri_core::VERSION).into());
            }

            let adapter = gpu_adapter.clone();
            let db = db_path.clone();
            let init_settings = settings.clone();
            if let Err(err) = root::open(options, cx, move |window, cx| {
                cx.new(|cx| SeiriShell::new(db, init_settings, adapter, window, cx))
            }) {
                tracing::error!(error = %err, "failed to open Seiri shell window");
                cx.quit();
            }
        });
    Ok(())
}
