//! Reusable Fluent popup menus for the command bar and item context menus.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Div, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, Role, SharedString, StatefulInteractiveElement, Styled, Window, anchored, div,
    point, px,
};
use seiri_ui::tokens::{BORDER, icon, radius, space};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

pub type MenuAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// Entry in a Fluent [`PopupMenu`].
#[derive(Clone)]
pub enum MenuItem {
    Action {
        label: SharedString,
        icon: Option<IconName>,
        hint: Option<SharedString>,
        checked: bool,
        enabled: bool,
        danger: bool,
        run: MenuAction,
    },
    Separator,
}

impl MenuItem {
    #[must_use]
    pub fn action(
        label: impl Into<SharedString>,
        icon: Option<IconName>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::Action {
            label: label.into(),
            icon,
            hint: None,
            checked: false,
            enabled: true,
            danger: false,
            run: Rc::new(run),
        }
    }

    #[must_use]
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        if let Self::Action { hint: slot, .. } = &mut self {
            *slot = Some(hint.into());
        }
        self
    }

    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        if let Self::Action { checked: slot, .. } = &mut self {
            *slot = checked;
        }
        self
    }

    #[must_use]
    pub fn danger(mut self) -> Self {
        if let Self::Action { danger: slot, .. } = &mut self {
            *slot = true;
        }
        self
    }
}

/// Active popup menu state hosted by the main shell window.
pub struct OpenMenu {
    pub position: Point<Pixels>,
    pub min_width: Pixels,
    pub items: Vec<MenuItem>,
}

impl OpenMenu {
    #[must_use]
    pub fn new(position: Point<Pixels>, items: Vec<MenuItem>) -> Self {
        Self {
            position,
            min_width: px(220.),
            items,
        }
    }

    #[must_use]
    pub fn with_width(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }
}

/// Render an active [`OpenMenu`] as an overlay with backdrop dismissal.
pub fn render_menu_overlay(
    menu: &OpenMenu,
    viewport: Bounds<Pixels>,
    p: &Palette,
    close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let estimated_h = menu
        .items
        .iter()
        .map(|item| match item {
            MenuItem::Action { .. } => 32.0,
            MenuItem::Separator => 9.0,
        })
        .sum::<f32>()
        + 12.0;
    let margin = 8.0_f32;
    let width = f32::from(menu.min_width).max(200.0);
    let max_x = (f32::from(viewport.size.width) - width - margin).max(margin);
    let max_y = (f32::from(viewport.size.height) - estimated_h - margin).max(margin);
    let origin = point(
        px(f32::from(menu.position.x).clamp(margin, max_x)),
        px(f32::from(menu.position.y).clamp(margin, max_y)),
    );

    let mut card: Div = v_flex()
        .min_w(menu.min_width)
        .max_w(px(320.))
        .p(px(5.))
        .gap(px(2.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .shadow_lg();

    for (idx, item) in menu.items.iter().enumerate() {
        match item {
            MenuItem::Separator => {
                card = card.child(div().h(px(1.)).mx(px(6.)).my(px(3.)).bg(p.divider));
            }
            MenuItem::Action {
                label,
                icon: item_icon,
                hint,
                checked,
                enabled,
                danger,
                run,
            } => {
                let ink = if !enabled {
                    p.text_tertiary
                } else if *danger {
                    p.danger
                } else {
                    p.text
                };
                let run = run.clone();
                let close = close.clone();
                let hover_bg = p.hover;
                let pressed_bg = p.pressed;
                let row = h_flex()
                    .id(("menu-item", idx))
                    .role(Role::MenuItem)
                    .h(px(30.))
                    .px(space::SM)
                    .gap(space::SM)
                    .rounded(radius::SMALL)
                    .text_sm()
                    .text_color(ink)
                    .when(*enabled, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(pressed_bg))
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                close(window, cx);
                                run(window, cx);
                            })
                    })
                    .child(
                        div()
                            .w(icon::MD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(if *checked {
                                Some(
                                    Icon::new(IconName::Check)
                                        .size(icon::SM)
                                        .text_color(p.accent),
                                )
                            } else {
                                item_icon.map(|name| {
                                    Icon::new(name).size(icon::SM).text_color(
                                        if *danger && *enabled {
                                            p.danger
                                        } else {
                                            p.text_secondary
                                        },
                                    )
                                })
                            }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .when_some(hint.clone(), |d, hint_text| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .pl(space::MD)
                                .child(hint_text),
                        )
                    });
                card = card.child(row);
            }
        }
    }

    let close_bg = close.clone();
    div()
        .id("menu-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            close_bg(window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            close(window, cx);
        })
        .child(anchored().position(origin).child(card.occlude()))
        .into_any_element()
}
