//! Component showcase view and smoke tests verifying `seiri-ui` primitives
//! build and compose cleanly together.

use gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, StatefulInteractiveElement, Styled, Window, div, hsla, rgb,
};

use crate::input::{Input, InputState};
use crate::look::Material;
use crate::scrollbar::{Scrollbar, ScrollbarMode};
use crate::selection::{SelectableText, Selection};
use crate::title_bar::{Labels, Surface, TitleBar};
use crate::toggle::{self, Colors as ToggleColors};
use crate::tokens::{self, radius, space, typography};
use crate::{Icon, IconName, Theme, h_flex, v_flex};

fn showcase_menu(
    _: &Entity<InputState>,
    _: gpui::Point<gpui::Pixels>,
    _: &mut Window,
    _: &mut App,
) {
}

/// Interactive showcase view exercising `seiri-ui` primitives.
pub struct ComponentShowcase {
    input: Entity<InputState>,
    scroll: ScrollHandle,
    toggled: bool,
}

impl ComponentShowcase {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search tags…"));
        Self {
            input,
            scroll: ScrollHandle::new(),
            toggled: true,
        }
    }
}

impl Render for ComponentShowcase {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        let accent = theme.accent;
        let card = theme.card;
        let text = theme.text;
        let text_secondary = theme.text_secondary;
        let border = theme.border;
        let toggles = ToggleColors {
            idle: text,
            disabled: text_secondary,
            accent,
            selection: hsla(accent.h, accent.s, accent.l, 0.18),
            selection_border: hsla(accent.h, accent.s, accent.l, 0.55),
            hover: hsla(0., 0., 1., 0.06),
            pressed: hsla(0., 0., 1., 0.10),
        };
        let toggled = self.toggled;
        let toggle_btn = toggle::labelled(
            toggles.button(
                "showcase-toggle",
                "Favorites",
                toggled,
                true,
                Some(
                    Icon::new(IconName::Heart)
                        .size(tokens::icon::SM)
                        .into_any_element(),
                ),
                cx.listener(|this, _, _, cx| {
                    this.toggled = !this.toggled;
                    cx.notify();
                }),
            ),
            "Favorites",
            text,
            window.rem_size(),
        );

        let title_bar = TitleBar {
            surface: Surface::Window {
                background: rgb(0x101418).into(),
                text,
                hover: hsla(0., 0., 1., 0.08),
                pressed: hsla(0., 0., 1., 0.14),
            },
            labels: Labels {
                minimize: "Minimize",
                maximize: "Maximize",
                restore: "Restore",
                close: "Close",
            },
            height: tokens::caption::HEIGHT,
            content: h_flex()
                .gap(space::SM)
                .child(Icon::new(IconName::Images).size(tokens::icon::MD))
                .child("Seiri UI Showcase")
                .into_any_element(),
        };

        let body = v_flex()
            .id("showcase-scroll")
            .flex_1()
            .min_h_0()
            .p(space::LG)
            .gap(space::MD)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(Selection::for_window(window, cx))
            .child(typography::TITLE.apply(div()).child("Components"))
            .child(
                Input::new(&self.input, showcase_menu)
                    .prefix(
                        Icon::new(IconName::Search)
                            .size(tokens::icon::SM)
                            .text_color(text_secondary),
                    )
                    .clear_button("Clear"),
            )
            .child(h_flex().gap(space::SM).child(toggle_btn))
            .child(
                div()
                    .p(space::MD)
                    .rounded(radius::MEDIUM)
                    .border(tokens::BORDER)
                    .border_color(border)
                    .bg(card)
                    .child(SelectableText::new(
                        "showcase-copy",
                        "Selectable description backed by Seiri Selection.",
                    )),
            );

        v_flex()
            .size_full()
            .bg(rgb(0x14181D))
            .text_color(text)
            .child(title_bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(Scrollbar::vertical(
                        "showcase-bar",
                        &self.scroll,
                        ScrollbarMode::Hover,
                    )),
            )
    }
}

/// Build the default `Theme` suitable for tests and component previews.
#[must_use]
pub fn default_dark_theme() -> Theme {
    Theme {
        dark: true,
        material: Material::MicaAlt,
        card: rgb(0x2C2C2C).into(),
        text: hsla(0., 0., 1., 0.94),
        text_secondary: hsla(0., 0., 1., 0.70),
        border: hsla(0., 0., 1., 0.08),
        accent: rgb(0x60CDFF).into(),
        font_family: crate::fonts::INAL_SANS.into(),
        animations: || true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IconAssets;
    use gpui::AssetSource;

    #[test]
    fn showcase_theme_and_assets_smoke_test() {
        let theme = default_dark_theme();
        assert!(theme.dark);
        assert_eq!(theme.material, Material::MicaAlt);
        assert_eq!(theme.font_family.as_str(), "Inal Sans");

        // Verify essential Seiri UI icons exist in embedded assets.
        for name in [
            IconName::Images,
            IconName::Heart,
            IconName::Folder,
            IconName::Tag,
            IconName::Sparkles,
            IconName::Settings,
            IconName::Grid2x2,
            IconName::SlidersHorizontal,
            IconName::PanelRight,
            IconName::Search,
        ] {
            let loaded = IconAssets
                .load(name.path())
                .expect("asset lookup")
                .expect("embedded svg");
            assert!(!loaded.is_empty(), "empty icon {}", name.path());
        }
    }
}
