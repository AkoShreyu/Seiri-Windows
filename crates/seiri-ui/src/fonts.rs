//! Bundled `Inal Sans` UI font (Cal Sans UI 1.500, SIL OFL 1.1) and Windows
//! system UI font resolution with `Segoe UI Variable Text` fallback.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, SharedString, font};

/// Family name for the bundled hinted TrueType UI font.
pub const INAL_SANS: &str = "Inal Sans";

static FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/InalSans-Regular.ttf"),
    include_bytes!("../assets/fonts/InalSans-Medium.ttf"),
    include_bytes!("../assets/fonts/InalSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/InalSans-Bold.ttf"),
];

static REGISTERED: AtomicBool = AtomicBool::new(false);

/// Register `Inal Sans` with GPUI's text system once. Failures are logged and
/// the UI falls back to the system font.
pub fn register(cx: &App) {
    if REGISTERED.swap(true, Ordering::Relaxed) {
        return;
    }
    let fonts = FONTS
        .iter()
        .map(|bytes| std::borrow::Cow::Borrowed(*bytes))
        .collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        tracing::warn!(error = %err, "could not load built-in font Inal Sans");
        REGISTERED.store(false, Ordering::Relaxed);
    }
}

/// Register `Inal Sans` when `family` selects it.
pub fn prepare(family: &str, cx: &App) {
    if family.trim().eq_ignore_ascii_case(INAL_SANS) {
        register(cx);
    }
}

/// Resolve the active UI font family, preferring `Inal Sans` and falling back
/// to `Segoe UI Variable Text`, `Segoe UI`, or `.SystemUIFont`.
#[must_use]
pub fn resolve_ui_font(cx: &App, preferred: Option<&str>) -> SharedString {
    if let Some(name) = preferred.map(str::trim).filter(|name| !name.is_empty()) {
        prepare(name, cx);
        if is_font_available(cx, name) {
            return name.to_string().into();
        }
    }
    register(cx);
    for candidate in [INAL_SANS, "Segoe UI Variable Text", "Segoe UI"] {
        if is_font_available(cx, candidate) {
            return SharedString::new_static(candidate);
        }
    }
    SharedString::new_static(".SystemUIFont")
}

fn is_font_available(cx: &App, name: &str) -> bool {
    let system = cx.text_system();
    let id = system.resolve_font(&font(name.to_string()));
    system
        .get_font_for_id(id)
        .is_some_and(|face| face.family.as_str().eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_inal_sans_faces_are_non_empty_truetype_fonts() {
        assert_eq!(FONTS.len(), 4);
        for bytes in FONTS {
            assert!(bytes.len() > 10_000, "unexpectedly small font blob");
            // TrueType sfnt version tag 0x00010000
            assert_eq!(&bytes[..4], &[0x00, 0x01, 0x00, 0x00]);
        }
    }
}
