//! Windows 11 Fluent / MicaAlt color palette and backdrop modes for Seiri.

use gpui::{
    AnyElement, App, Div, Global, Hsla, Pixels, SharedString, Styled, WindowAppearance,
    WindowBackgroundAppearance, div, px, rgb,
};

use crate::Theme;
use crate::accent;
use crate::dialog::Colors as DialogColors;
use crate::look::{Look, Material, Popup};
use crate::title_bar::{Labels, Surface, TitleBar};
use crate::toggle::Colors as ToggleColors;
use crate::tokens::popup as popup_colours;

/// Window backdrop material persisted in `Settings::appearance.backdrop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackdropMode {
    #[default]
    MicaAlt,
    Mica,
    Acrylic,
    Solid,
}

impl BackdropMode {
    pub const ALL: &[Self] = &[Self::MicaAlt, Self::Mica, Self::Acrylic, Self::Solid];

    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "mica" => Self::Mica,
            "acrylic" => Self::Acrylic,
            "solid" => Self::Solid,
            _ => Self::MicaAlt,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MicaAlt => "mica-alt",
            Self::Mica => "mica",
            Self::Acrylic => "acrylic",
            Self::Solid => "solid",
        }
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::MicaAlt => "Mica Alt",
            Self::Mica => "Mica",
            Self::Acrylic => "Acrylic",
            Self::Solid => "Solid",
        }
    }

    #[must_use]
    pub const fn to_material(self) -> Material {
        match self {
            Self::MicaAlt => Material::MicaAlt,
            Self::Mica => Material::Mica,
            Self::Acrylic => Material::Acrylic,
            Self::Solid => Material::Solid,
        }
    }

    #[must_use]
    pub const fn window_background(self) -> WindowBackgroundAppearance {
        match self {
            Self::MicaAlt => WindowBackgroundAppearance::MicaAltBackdrop,
            Self::Mica => WindowBackgroundAppearance::MicaBackdrop,
            Self::Acrylic => WindowBackgroundAppearance::Blurred,
            Self::Solid => WindowBackgroundAppearance::Opaque,
        }
    }

    #[must_use]
    pub const fn is_solid(self) -> bool {
        matches!(self, Self::Solid)
    }
}

/// Complete surface and ink palette for the Seiri shell and cards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub black: bool,
    pub window_bg: Hsla,
    pub titlebar_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub commandbar_bg: Hsla,
    pub content_bg: Hsla,
    pub card_bg: Hsla,
    pub bar_bg: Hsla,
    pub tile_bg: Hsla,
    pub tile_hover: Hsla,
    pub border: Hsla,
    pub divider: Hsla,
    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_tertiary: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub selection: Hsla,
    pub selection_border: Hsla,
    pub tab_active: Hsla,
    pub danger: Hsla,
}

impl Global for Palette {}

#[inline]
pub(crate) fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

#[inline]
pub(crate) fn hexa(c: u32, a: f32) -> Hsla {
    let mut h: Hsla = rgb(c).into();
    h.a = a;
    h
}

/// Layer `top` over `base` at `amount` (`0.0..=1.0`) of `top`'s opacity.
#[must_use]
pub fn wash(base: Hsla, top: Hsla, amount: f32) -> Hsla {
    let (b, t) = (base.to_rgb(), top.to_rgb());
    let a = amount.clamp(0., 1.) * t.a;
    let out = a + b.a * (1. - a);
    if out <= 0. {
        return base;
    }
    let ch = |tc: f32, bc: f32| (tc * a + bc * b.a * (1. - a)) / out;
    gpui::Rgba {
        r: ch(t.r, b.r),
        g: ch(t.g, b.g),
        b: ch(t.b, b.b),
        a: out,
    }
    .into()
}

impl Palette {
    /// Default Seiri Dark palette matching `rustyfiles` MicaAlt proportions:
    /// `#101418` title bar, `#0E1518` sidebar, accent-tinted `#192933` command bar.
    #[must_use]
    pub fn seiri_dark() -> Self {
        let accent = accent::active_palette()
            .map(|p| p.light2())
            .unwrap_or(0x60CDFF);
        let accent_hsla = hex(accent);
        // Keep the signature #192933 base and subtly bias toward the active Windows accent.
        let commandbar = if accent == 0x60CDFF {
            hexa(0x192933, 0.78)
        } else {
            wash(hexa(0x141D24, 0.78), accent_hsla, 0.14)
        };
        Self {
            dark: true,
            black: false,
            window_bg: hexa(0x101418, 0.36),
            titlebar_bg: hexa(0x101418, 0.0),
            sidebar_bg: hexa(0x0E1518, 0.0),
            commandbar_bg: commandbar,
            content_bg: hexa(0x14181D, 0.52),
            card_bg: hex(0x1C2229),
            bar_bg: hexa(0x101418, 0.0),
            tile_bg: hexa(0xFFFFFF, 0.055),
            tile_hover: hexa(0xFFFFFF, 0.095),
            border: hexa(0xFFFFFF, 0.09),
            divider: hexa(0xFFFFFF, 0.07),
            text: hexa(0xF3F6F8, 0.96),
            text_secondary: hexa(0xC8D2DC, 0.74),
            text_tertiary: hexa(0x8D99A6, 0.56),
            accent: accent_hsla,
            accent_text: hexa(0x000000, 0.90),
            hover: hexa(0xFFFFFF, 0.065),
            pressed: hexa(0xFFFFFF, 0.11),
            selection: hexa(accent, 0.16),
            selection_border: hexa(accent, 0.58),
            tab_active: hexa(0x1B222A, 0.72),
            danger: hex(0xFF7B89),
        }
    }

    /// Windows 11 Fluent Light palette.
    #[must_use]
    pub fn light() -> Self {
        let accent = accent::active_palette()
            .map(|p| p.dark1())
            .unwrap_or(0x005FB8);
        let accent_hsla = hex(accent);
        Self {
            dark: false,
            black: false,
            window_bg: hexa(0xF3F3F3, 0.30),
            titlebar_bg: hexa(0xEBEBEB, 0.0),
            sidebar_bg: hexa(0xFFFFFF, 0.0),
            commandbar_bg: wash(hexa(0xF4F6F9, 0.76), accent_hsla, 0.08),
            content_bg: hexa(0xFFFFFF, 0.56),
            card_bg: popup_colours::LIGHT,
            bar_bg: hexa(0xF9F9F9, 0.0),
            tile_bg: hexa(0xFFFFFF, 0.78),
            tile_hover: hexa(0xF9FAFC, 0.92),
            border: hexa(0x000000, 0.08),
            divider: hexa(0x000000, 0.07),
            text: hexa(0x000000, 0.90),
            text_secondary: hexa(0x000000, 0.62),
            text_tertiary: hexa(0x000000, 0.45),
            accent: accent_hsla,
            accent_text: hex(0xFFFFFF),
            hover: hexa(0x000000, 0.045),
            pressed: hexa(0x000000, 0.08),
            selection: hexa(accent, 0.14),
            selection_border: hexa(accent, 0.55),
            tab_active: hexa(0xFFFFFF, 0.92),
            danger: hex(0xC42B1C),
        }
    }

    /// Pure OLED black palette.
    #[must_use]
    pub fn black() -> Self {
        let base = Self::seiri_dark();
        Self {
            dark: true,
            black: true,
            window_bg: hex(0x000000),
            titlebar_bg: hex(0x000000),
            sidebar_bg: hex(0x050505),
            commandbar_bg: hex(0x0C1014),
            content_bg: hex(0x000000),
            card_bg: popup_colours::BLACK,
            bar_bg: hex(0x000000),
            tile_bg: hexa(0xFFFFFF, 0.04),
            tile_hover: hexa(0xFFFFFF, 0.08),
            border: hexa(0xFFFFFF, 0.14),
            divider: hexa(0xFFFFFF, 0.12),
            text: hex(0xFFFFFF),
            text_secondary: hexa(0xFFFFFF, 0.72),
            text_tertiary: hexa(0xFFFFFF, 0.50),
            hover: hexa(0xFFFFFF, 0.08),
            pressed: hexa(0xFFFFFF, 0.12),
            tab_active: hex(0x141414),
            ..base
        }
    }

    /// Apply backdrop opacity rules (solid backdrop makes window surfaces opaque;
    /// material backdrops keep the outer frame, titlebar, sidebar, and footer translucent
    /// so Windows DWM Mica / Mica Alt / Acrylic shine through cleanly).
    #[must_use]
    pub fn with_backdrop(mut self, backdrop: BackdropMode) -> Self {
        if backdrop.is_solid() || self.black {
            self.window_bg.a = 1.0;
            self.titlebar_bg.a = 1.0;
            self.sidebar_bg.a = 1.0;
            self.commandbar_bg.a = 1.0;
            self.content_bg.a = 1.0;
            self.bar_bg.a = 1.0;
            self.tab_active.a = 1.0;
        } else {
            let max_win_alpha = match backdrop {
                BackdropMode::Mica => 0.42,
                BackdropMode::MicaAlt => 0.38,
                BackdropMode::Acrylic => 0.32,
                BackdropMode::Solid => 1.0,
            };
            self.window_bg.a = self.window_bg.a.min(max_win_alpha);
            self.titlebar_bg.a = 0.0;
            self.sidebar_bg.a = 0.0;
            self.commandbar_bg.a = self.commandbar_bg.a.min(0.80);
            self.content_bg.a = self.content_bg.a.min(0.56);
            self.bar_bg.a = 0.0;
        }
        self
    }

    /// Build a `seiri-ui` [`Theme`] global from this palette.
    #[must_use]
    pub fn to_ui_theme(&self, font_family: SharedString, backdrop: BackdropMode) -> Theme {
        Theme {
            dark: self.dark,
            material: backdrop.to_material(),
            card: self.popup_fill(Popup::Card),
            text: self.text,
            text_secondary: self.text_secondary,
            border: self.border,
            accent: self.accent,
            font_family,
            animations: || true,
        }
    }

    /// Install both `Palette` and `seiri_ui::Theme` globals into `cx`.
    pub fn install(&self, font_family: SharedString, backdrop: BackdropMode, cx: &mut App) {
        let ui = self.to_ui_theme(font_family, backdrop);
        let changed = cx.try_global::<Palette>().is_none_or(|old| old != self)
            || cx
                .try_global::<Theme>()
                .is_none_or(|old| !old.same_appearance(&ui));
        cx.set_global(*self);
        cx.set_global(ui);
        cx.set_window_appearance(Some(if self.dark {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        }));
        if changed {
            cx.refresh_windows();
        }
    }

    #[must_use]
    pub fn popup_fill(&self, surface: Popup) -> Hsla {
        let look = Look {
            dark: self.dark,
            card: self.card_bg,
            tint_glass: true,
            black_ground: self.black.then_some(self.window_bg),
        };
        look.fill(surface, true)
    }

    #[must_use]
    pub fn title_bar(&self, height: Pixels, content: AnyElement) -> TitleBar {
        TitleBar {
            surface: Surface::Window {
                background: self.titlebar_bg,
                text: self.text,
                hover: self.hover,
                pressed: self.pressed,
            },
            labels: Labels {
                minimize: "Minimize",
                maximize: "Maximize",
                restore: "Restore",
                close: "Close",
            },
            height,
            content,
        }
    }

    #[must_use]
    pub fn toggle_colors(&self, idle: Hsla) -> ToggleColors {
        ToggleColors {
            idle,
            disabled: self.text_tertiary,
            accent: self.accent,
            selection: self.selection,
            selection_border: self.selection_border,
            hover: self.hover,
            pressed: self.pressed,
        }
    }

    #[must_use]
    pub fn dialog_colors(&self) -> DialogColors {
        DialogColors {
            card: self.card_bg,
            text: self.text,
            border: self.border,
            danger: self.danger,
            normal: [
                self.hover,
                self.dialog_button_hover(),
                self.dialog_button_pressed(),
            ],
            accent: [
                self.accent,
                self.dialog_colored_button(self.accent, false),
                self.dialog_colored_button(self.accent, true),
            ],
            accent_text: self.accent_text,
        }
    }

    #[must_use]
    pub fn dialog_button_hover(&self) -> Hsla {
        Hsla {
            a: 0.18,
            ..self.text
        }
    }

    #[must_use]
    pub fn dialog_button_pressed(&self) -> Hsla {
        Hsla {
            a: 0.28,
            ..self.text
        }
    }

    #[must_use]
    pub fn dialog_colored_button(&self, background: Hsla, pressed: bool) -> Hsla {
        let tint = Hsla {
            h: 0.,
            s: 0.,
            l: if self.accent_text.l > 0.5 { 0. } else { 1. },
            a: if pressed { 0.42 } else { 0.28 },
        };
        let base: gpui::Rgba = background.into();
        base.blend(tint.into()).into()
    }

    /// Rounded accent selection pill on the left edge of a selected sidebar row.
    #[must_use]
    pub fn selection_pill(&self) -> Div {
        div()
            .absolute()
            .left(px(0.))
            .top(px(7.))
            .bottom(px(7.))
            .w(px(3.))
            .rounded(px(1.5))
            .bg(self.accent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seiri_dark_keeps_signature_shell_colors() {
        let p = Palette::seiri_dark();
        assert!(p.dark);
        assert_eq!(p.titlebar_bg, hexa(0x101418, 0.0));
        assert_eq!(p.sidebar_bg, hexa(0x0E1518, 0.0));
        assert!(p.window_bg.a < 0.5);
        assert!(p.content_bg.a < 0.7);
    }

    #[test]
    fn material_backdrops_keep_chrome_translucent_and_inset() {
        for mode in [
            BackdropMode::Mica,
            BackdropMode::MicaAlt,
            BackdropMode::Acrylic,
        ] {
            let p = Palette::seiri_dark().with_backdrop(mode);
            assert_eq!(p.titlebar_bg.a, 0.0);
            assert_eq!(p.sidebar_bg.a, 0.0);
            assert_eq!(p.bar_bg.a, 0.0);
            assert!(p.window_bg.a > 0.0 && p.window_bg.a < 0.5);
            assert!(p.content_bg.a > 0.0 && p.content_bg.a < 0.7);
        }
    }

    #[test]
    fn solid_backdrop_makes_all_chrome_layers_opaque() {
        let p = Palette::seiri_dark().with_backdrop(BackdropMode::Solid);
        assert_eq!(p.window_bg.a, 1.0);
        assert_eq!(p.titlebar_bg.a, 1.0);
        assert_eq!(p.sidebar_bg.a, 1.0);
        assert_eq!(p.commandbar_bg.a, 1.0);
        assert_eq!(p.content_bg.a, 1.0);
        assert_eq!(p.bar_bg.a, 1.0);
    }

    #[test]
    fn backdrop_round_trip_parses_known_values() {
        for mode in BackdropMode::ALL {
            assert_eq!(BackdropMode::parse(mode.as_str()), *mode);
        }
        assert_eq!(BackdropMode::parse("unknown"), BackdropMode::MicaAlt);
    }
}
