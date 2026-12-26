//! Minimal Windows 11 window. The client area is a translucent dark wash over MicaAlt
//! so the system backdrop stays visible.

use gpui::prelude::*;
use gpui::{
    App, Context, IntoElement, Render, SharedString, TitlebarOptions, Window, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, px, rgba, size,
};

struct Splash {
    label: SharedString,
}

impl Render for Splash {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(rgba(0x1014_18b0))
            .text_color(rgba(0xf3f6_f8ff))
            .text_size(px(28.0))
            .child(self.label.clone())
    }
}

pub fn run() -> Result<(), String> {
    gpui_platform::application().run(|cx: &mut App| {
        cx.set_window_appearance(Some(WindowAppearance::Dark));
        let label: SharedString = format!("Seiri v{}", env!("CARGO_PKG_VERSION")).into();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(960.0), px(640.0)), cx)),
            titlebar: Some(TitlebarOptions {
                title: Some("Seiri".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_background: WindowBackgroundAppearance::MicaAltBackdrop,
            window_min_size: Some(size(px(480.0), px(320.0))),
            ..Default::default()
        };
        if let Err(err) =
            cx.open_window_sync(options, move |_window, cx| cx.new(|_| Splash { label }))
        {
            tracing::error!(error = %err, "open window");
            cx.quit();
        }
    });
    Ok(())
}
