//! Full-window DirectLook-style Lightbox (`M5-T04`): smooth zoom/pan, fit vs 1:1,
//! keyboard prev/next navigation, animated GIF/WebP, video overlay, and collapsible drawer.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, Context, FocusHandle, InteractiveElement, IntoElement as _, KeyBinding,
    MouseButton, ObjectFit, ParentElement, Pixels, Point, RenderImage, Role, ScrollEvent,
    StatefulInteractiveElement, Styled, StyledImage as _, Window, canvas, div, hsla, img, px,
};
use seiri_core::{MediaItem, MediaKind};
use seiri_ui::tokens::{BORDER, icon, radius, space};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::preview_pane::{render_tags_section, render_video_controls};
use crate::shell::SeiriShell;
use crate::video_host;
use seiri_app::library::abs_path_for;
use seiri_app::state::format_bytes;
use seiri_app::zoom::{clamp_offset, fit_zoom, step_zoom, zoom_offset};

gpui::actions!(
    seiri_lightbox,
    [
        LightboxPrev,
        LightboxNext,
        LightboxFit,
        LightboxActualSize,
        LightboxZoomIn,
        LightboxZoomOut,
        LightboxToggleDrawer,
        LightboxClose,
    ]
);

pub(crate) fn register_keybindings(cx: &mut gpui::App) {
    let ctx = Some("SeiriLightbox");
    cx.bind_keys([
        KeyBinding::new("left", LightboxPrev, ctx),
        KeyBinding::new("right", LightboxNext, ctx),
        KeyBinding::new("pageup", LightboxPrev, ctx),
        KeyBinding::new("pagedown", LightboxNext, ctx),
        KeyBinding::new("0", LightboxFit, ctx),
        KeyBinding::new("f", LightboxFit, ctx),
        KeyBinding::new("1", LightboxActualSize, ctx),
        KeyBinding::new("=", LightboxZoomIn, ctx),
        KeyBinding::new("+", LightboxZoomIn, ctx),
        KeyBinding::new("-", LightboxZoomOut, ctx),
        KeyBinding::new("i", LightboxToggleDrawer, ctx),
        KeyBinding::new("escape", LightboxClose, ctx),
    ]);
}

/// Pure helper that computes initial `(fit_zoom, centered_offset)` only once the Lightbox
/// stage has been measured with non-trivial bounds, preventing a flash at a fallback 320×240 size.
fn compute_fit_if_measured(dims: (f32, f32), stage_size: (f32, f32)) -> Option<(f32, (f32, f32))> {
    if stage_size.0 <= 1.0 || stage_size.1 <= 1.0 {
        return None;
    }
    let fit = fit_zoom(dims, stage_size);
    let offset = clamp_offset((0.0, 0.0), (dims.0 * fit, dims.1 * fit), stage_size);
    Some((fit, offset))
}

pub(crate) struct LightboxState {
    pub item_id: i64,
    pub item: MediaItem,
    pub path: Option<PathBuf>,
    pub image: Option<Arc<RenderImage>>,
    pub dims: (f32, f32),
    pub zoom: f32,
    pub fit: f32,
    pub offset: (f32, f32),
    pub zoom_initialized: bool,
    pub panning: Option<(Point<Pixels>, (f32, f32))>,
    pub drawer_open: bool,
    pub stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub video_bounds: Rc<Cell<video_host::VideoSlotBounds>>,
    pub focus: FocusHandle,
}

impl LightboxState {
    pub fn new(
        item: &MediaItem,
        path: Option<PathBuf>,
        focus: FocusHandle,
        prev_stage_bounds: Option<Bounds<Pixels>>,
        prev_drawer_open: Option<bool>,
    ) -> Self {
        let w = item.width.filter(|&v| v > 0).unwrap_or(1280) as f32;
        let h = item.height.filter(|&v| v > 0).unwrap_or(720) as f32;
        let stage_bounds = prev_stage_bounds
            .filter(|b| f32::from(b.size.width) > 1.0 && f32::from(b.size.height) > 1.0)
            .unwrap_or_default();
        let mut st = Self {
            item_id: item.id,
            item: item.clone(),
            path,
            image: None,
            dims: (w, h),
            zoom: 1.0,
            fit: 1.0,
            offset: (0.0, 0.0),
            zoom_initialized: false,
            panning: None,
            drawer_open: prev_drawer_open.unwrap_or(true),
            stage_bounds: Rc::new(Cell::new(stage_bounds)),
            video_bounds: Rc::new(Cell::new(video_host::VideoSlotBounds::default())),
            focus,
        };
        st.recompute_fit();
        st
    }

    pub fn recompute_fit(&mut self) {
        let b = self.stage_bounds.get();
        let area = (f32::from(b.size.width), f32::from(b.size.height));
        let Some((fit, offset)) = compute_fit_if_measured(self.dims, area) else {
            return;
        };
        self.fit = fit;
        if !self.zoom_initialized {
            self.zoom = fit;
            self.offset = offset;
            self.zoom_initialized = true;
        }
    }

    pub fn set_fit(&mut self) {
        self.recompute_fit();
        let b = self.stage_bounds.get();
        let area = (
            f32::from(b.size.width).max(320.0),
            f32::from(b.size.height).max(240.0),
        );
        self.zoom = self.fit;
        self.offset = clamp_offset(
            (0.0, 0.0),
            (self.dims.0 * self.zoom, self.dims.1 * self.zoom),
            area,
        );
    }

    pub fn set_actual_size(&mut self) {
        let b = self.stage_bounds.get();
        let area = (
            f32::from(b.size.width).max(320.0),
            f32::from(b.size.height).max(240.0),
        );
        self.zoom = 1.0;
        self.offset = clamp_offset((0.0, 0.0), self.dims, area);
    }

    pub fn step_center_zoom(&mut self, steps: f32) {
        let b = self.stage_bounds.get();
        let area = (
            f32::from(b.size.width).max(320.0),
            f32::from(b.size.height).max(240.0),
        );
        let center = (area.0 * 0.5, area.1 * 0.5);
        let next = step_zoom(self.zoom, self.fit, steps);
        let next_off = zoom_offset(self.offset, center, self.zoom, next);
        self.zoom = next;
        self.offset = clamp_offset(next_off, (self.dims.0 * next, self.dims.1 * next), area);
    }

    pub fn wheel_zoom(&mut self, ev: &ScrollEvent) {
        let b = self.stage_bounds.get();
        let area = (
            f32::from(b.size.width).max(320.0),
            f32::from(b.size.height).max(240.0),
        );
        let delta_y = match ev.delta {
            gpui::ScrollDelta::Lines(p) => p.y,
            gpui::ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
        };
        if delta_y.abs() < f32::EPSILON {
            return;
        }
        let cursor = (
            f32::from(ev.position.x - b.origin.x),
            f32::from(ev.position.y - b.origin.y),
        );
        let next = step_zoom(self.zoom, self.fit, delta_y);
        let next_off = zoom_offset(self.offset, cursor, self.zoom, next);
        self.zoom = next;
        self.offset = clamp_offset(next_off, (self.dims.0 * next, self.dims.1 * next), area);
    }
}

pub(crate) fn render_lightbox(
    shell: &mut SeiriShell,
    p: &Palette,
    window: &Window,
    cx: &mut Context<SeiriShell>,
) -> Option<AnyElement> {
    let occluded = shell.is_ui_occluded();
    let lb = shell.lightbox.as_mut()?;
    lb.recompute_fit();

    let item_id = lb.item_id;
    let fallback_item = lb.item.clone();
    let zoom_initialized = lb.zoom_initialized;
    let zoom_pct = (lb.zoom * 100.0).round() as i32;
    let drawer_open = lb.drawer_open;
    let stage_bounds_cell = lb.stage_bounds.clone();
    let video_bounds_cell = lb.video_bounds.clone();
    let dims = lb.dims;
    let zoom = lb.zoom;
    let offset = lb.offset;
    let lb_image = lb.image.clone();
    let lb_focus = lb.focus.clone();

    let item = shell
        .visible_items
        .iter()
        .find(|i| i.id == item_id)
        .cloned()
        .unwrap_or(fallback_item);
    let index_opt = shell.visible_items.iter().position(|i| i.id == item_id);
    let total = shell.visible_items.len();
    let abs = abs_path_for(&item, &shell.snapshot.folder_roots);

    let fallback_thumb = lb_image
        .or_else(|| {
            shell
                .preview_image
                .as_ref()
                .filter(|(id, _)| *id == item_id)
                .map(|(_, im)| Arc::clone(im))
        })
        .or_else(|| {
            shell.thumb_cache.as_ref().and_then(|cache| {
                cache.update(cx, |c, cx| c.get_or_request(&item, abs.as_deref(), 512, cx))
            })
        });

    let stage_content: AnyElement = if item.kind == MediaKind::Video {
        let owner = video_host::owner_hwnd(window).unwrap_or(0);
        let path_opt = abs.clone();
        let snap = video_host::snapshot();
        let snap_path = snap.active_path.clone();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .py(px(16.))
            .px(px(64.))
            .gap(px(10.))
            .child(
                div()
                    .id("lb-video-slot")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded(radius::MEDIUM)
                    .overflow_hidden()
                    .bg(hsla(0., 0., 0., 0.92))
                    .on_click({
                        let slot_path = abs.clone();
                        let slot_owner = owner;
                        cx.listener(move |this, _, window, cx| {
                            let snap = video_host::snapshot();
                            let matches = slot_path
                                .as_ref()
                                .is_some_and(|path| snap.active_path.as_ref() == Some(path));
                            if matches && snap.converting {
                                this.ensure_video_poll(cx);
                                return;
                            }
                            if matches && snap.error.is_none() {
                                video_host::toggle();
                            } else if let Some(path) = slot_path.as_ref()
                                && slot_owner != 0
                                && let Some(lb) = this.lightbox.as_ref()
                                && let Some((rect, clip)) =
                                    video_host::clipped_screen_rects(lb.video_bounds.get(), window)
                            {
                                video_host::play_or_attach(slot_owner, path, rect, clip);
                            } else {
                                video_host::toggle();
                            }
                            this.ensure_video_poll(cx);
                        })
                    })
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let mask = window.content_mask().bounds;
                                let geom = video_host::VideoSlotBounds { slot: bounds, mask };
                                video_bounds_cell.set(geom);
                                if occluded || owner == 0 {
                                    return;
                                }
                                let matches = path_opt
                                    .as_ref()
                                    .is_some_and(|p| snap_path.as_ref() == Some(p));
                                if !matches {
                                    return;
                                }
                                if let Some((rect, clip)) =
                                    video_host::clipped_screen_rects(geom, window)
                                {
                                    video_host::reposition(owner, rect, clip);
                                } else {
                                    video_host::hide_immediate();
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .child(render_video_controls(
                &snap,
                abs.as_deref(),
                owner,
                lb_video_bounds(shell),
                window,
                p,
                cx,
            ))
            .into_any_element()
    } else {
        let shown_w = dims.0 * zoom;
        let shown_h = dims.1 * zoom;
        div()
            .id("lb-image-stage")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .cursor_grab()
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                if let Some(ref mut lb) = this.lightbox {
                    lb.wheel_zoom(ev);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    if let Some(ref mut lb) = this.lightbox {
                        if ev.click_count == 2 {
                            if (lb.zoom - lb.fit).abs() < 0.02 {
                                lb.set_actual_size();
                            } else {
                                lb.set_fit();
                            }
                        } else {
                            lb.panning = Some((ev.position, lb.offset));
                        }
                        cx.notify();
                    }
                }),
            )
            .when_some(fallback_thumb, |d, im| {
                if zoom_initialized {
                    d.child(
                        div()
                            .absolute()
                            .left(px(offset.0))
                            .top(px(offset.1))
                            .w(px(shown_w))
                            .h(px(shown_h))
                            .child(
                                img(im)
                                    .id(("lb-anim", item_id as u64))
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                } else {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                img(im)
                                    .id(("lb-anim", item_id as u64))
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                }
            })
            .child({
                let weak = cx.entity().downgrade();
                canvas(
                    move |bounds, window, _| {
                        let prev = stage_bounds_cell.replace(bounds);
                        let became_valid = (f32::from(prev.size.width) <= 1.0
                            || f32::from(prev.size.height) <= 1.0)
                            && f32::from(bounds.size.width) > 1.0
                            && f32::from(bounds.size.height) > 1.0;
                        let resized = (f32::from(prev.size.width) - f32::from(bounds.size.width))
                            .abs()
                            > 1.5
                            || (f32::from(prev.size.height) - f32::from(bounds.size.height)).abs()
                                > 1.5;
                        if became_valid || resized {
                            let weak = weak.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = weak.update(cx, |shell, cx| {
                                    if let Some(ref mut lb) = shell.lightbox {
                                        if became_valid {
                                            lb.zoom_initialized = false;
                                        }
                                        lb.recompute_fit();
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            })
            .into_any_element()
    };

    let nav_btn = |id: &'static str,
                   label: &'static str,
                   hint: &'static str,
                   icon_name: IconName,
                   delta: isize| {
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(label)
            .size(px(36.))
            .rounded_full()
            .bg(hsla(0., 0., 0., 0.56))
            .border(BORDER)
            .border_color(hsla(0., 0., 1., 0.14))
            .flex()
            .items_center()
            .justify_center()
            .when(total <= 1, |d| d.opacity(0.35))
            .when(total > 1, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(hsla(0., 0., 0., 0.78)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.step_lightbox(delta, window, cx);
                    }))
            })
            .tooltip(move |_, cx| seiri_ui::tooltip::label(hint, cx))
            .child(
                Icon::new(icon_name)
                    .size(icon::MD)
                    .text_color(hsla(0., 0., 1., 0.92)),
            )
    };

    let inspector = shell
        .preview_inspector
        .as_ref()
        .filter(|(id, _)| *id == item_id)
        .map(|(_, d)| d.clone())
        .unwrap_or_default();

    let overlay =
        v_flex()
            .id("seiri-lightbox")
            .absolute()
            .inset_0()
            .key_context("SeiriLightbox")
            .track_focus(&lb_focus)
            .bg(hsla(0., 0., 0.04, 0.94))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &LightboxPrev, window, cx| {
                this.step_lightbox(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &LightboxNext, window, cx| {
                this.step_lightbox(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &LightboxFit, _, cx| {
                if let Some(ref mut lb) = this.lightbox {
                    lb.set_fit();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &LightboxActualSize, _, cx| {
                if let Some(ref mut lb) = this.lightbox {
                    lb.set_actual_size();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &LightboxZoomIn, _, cx| {
                if let Some(ref mut lb) = this.lightbox {
                    lb.step_center_zoom(1.0);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &LightboxZoomOut, _, cx| {
                if let Some(ref mut lb) = this.lightbox {
                    lb.step_center_zoom(-1.0);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &LightboxToggleDrawer, _, cx| {
                if let Some(ref mut lb) = this.lightbox {
                    lb.drawer_open = !lb.drawer_open;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &LightboxClose, window, cx| {
                this.close_lightbox(window, cx);
            }))
            .child(
                // Minimal overlay top bar with icon-only actions
                {
                    type LbClick = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;
                    let lb_icon_btn = |id: &'static str,
                                       label: &'static str,
                                       icon_name: IconName,
                                       active: bool,
                                       on_click: LbClick| {
                        h_flex()
                            .id(id)
                            .role(Role::Button)
                            .aria_label(label)
                            .size(px(30.))
                            .justify_center()
                            .items_center()
                            .rounded(radius::SMALL)
                            .border(BORDER)
                            .border_color(if active {
                                p.selection_border
                            } else {
                                gpui::transparent_black()
                            })
                            .when(active, |d| d.bg(p.selection))
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .active(|s| s.bg(p.pressed))
                            .tooltip(move |_, cx| seiri_ui::tooltip::label(label, cx))
                            .child(Icon::new(icon_name).size(icon::SM).text_color(if active {
                                p.accent
                            } else {
                                p.text
                            }))
                            .on_click(move |ev, window, cx| on_click(ev, window, cx))
                    };

                    let fav = item.is_favorite;
                    let abs_open = abs.clone();
                    let abs_copy = abs.clone();

                    h_flex()
                        .h(px(46.))
                        .px(px(14.))
                        .gap(px(8.))
                        .items_center()
                        .bg(p.card_bg.opacity(0.92))
                        .border_b(BORDER)
                        .border_color(p.divider)
                        .child(
                            div()
                                .max_w(px(320.))
                                .truncate()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(item.file_name.clone()),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(
                            match index_opt {
                                Some(index) => format!(
                                    "{} / {} • {}×{} • {}%",
                                    index + 1,
                                    total,
                                    dims.0 as i32,
                                    dims.1 as i32,
                                    zoom_pct
                                ),
                                None => format!(
                                    "Reference • {}×{} • {}%",
                                    dims.0 as i32, dims.1 as i32, zoom_pct
                                ),
                            },
                        ))
                        .child(div().flex_1())
                        .when(item.kind != MediaKind::Video, |d| {
                            d.child(lb_icon_btn(
                                "lb-zoom-out",
                                "Zoom out (-)",
                                IconName::ZoomOut,
                                false,
                                Box::new(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut lb) = this.lightbox {
                                        lb.step_center_zoom(-1.0);
                                        cx.notify();
                                    }
                                })),
                            ))
                            .child(lb_icon_btn(
                                "lb-zoom-in",
                                "Zoom in (+)",
                                IconName::ZoomIn,
                                false,
                                Box::new(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut lb) = this.lightbox {
                                        lb.step_center_zoom(1.0);
                                        cx.notify();
                                    }
                                })),
                            ))
                            .child(lb_icon_btn(
                                "lb-fit",
                                "Fit to window (0 / F)",
                                IconName::Minimize2,
                                false,
                                Box::new(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut lb) = this.lightbox {
                                        lb.set_fit();
                                        cx.notify();
                                    }
                                })),
                            ))
                            .child(lb_icon_btn(
                                "lb-1x1",
                                "Actual size 1:1 (1)",
                                IconName::Maximize,
                                false,
                                Box::new(cx.listener(|this, _, _, cx| {
                                    if let Some(ref mut lb) = this.lightbox {
                                        lb.set_actual_size();
                                        cx.notify();
                                    }
                                })),
                            ))
                            .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(p.divider))
                        })
                        .child(lb_icon_btn(
                            "lb-fav-btn",
                            if fav { "Unfavorite" } else { "Favorite" },
                            IconName::Heart,
                            fav,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.toggle_favorite(item_id, !fav, cx);
                            })),
                        ))
                        .when_some(abs_copy, |d, copy_p| {
                            let copy_label = if item.kind == MediaKind::Image {
                                "Copy image"
                            } else {
                                "Copy file"
                            };
                            d.child(lb_icon_btn(
                                "lb-copy-btn",
                                copy_label,
                                IconName::Copy,
                                false,
                                Box::new(cx.listener(move |this, _, _, cx| {
                                    this.run_copy_paths(vec![copy_p.clone()], cx);
                                })),
                            ))
                        })
                        .when_some(abs_open, |d, open_p| {
                            d.child(lb_icon_btn(
                                "lb-open-btn",
                                "Open in default app",
                                IconName::ExternalLink,
                                false,
                                Box::new(cx.listener(move |this, _, _, cx| {
                                    this.run_open_path(open_p.clone(), cx);
                                })),
                            ))
                        })
                        .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(p.divider))
                        .child(lb_icon_btn(
                            "lb-drawer-btn",
                            if drawer_open {
                                "Hide info drawer (I)"
                            } else {
                                "Show info drawer (I)"
                            },
                            IconName::PanelRight,
                            drawer_open,
                            Box::new(cx.listener(|this, _, _, cx| {
                                if let Some(ref mut lb) = this.lightbox {
                                    lb.drawer_open = !lb.drawer_open;
                                    cx.notify();
                                }
                            })),
                        ))
                        .child(lb_icon_btn(
                            "lb-close-btn",
                            "Close (Esc)",
                            IconName::X,
                            false,
                            Box::new(cx.listener(|this, _, window, cx| {
                                this.close_lightbox(window, cx);
                            })),
                        ))
                },
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .child(stage_content)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(14.))
                                    .top(gpui::relative(0.5))
                                    .mt(px(-18.))
                                    .child(nav_btn(
                                        "lb-prev",
                                        "Previous item",
                                        "Previous item (Left / PageUp)",
                                        IconName::ChevronLeft,
                                        -1,
                                    )),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .right(px(14.))
                                    .top(gpui::relative(0.5))
                                    .mt(px(-18.))
                                    .child(nav_btn(
                                        "lb-next",
                                        "Next item",
                                        "Next item (Right / PageDown)",
                                        IconName::ChevronRight,
                                        1,
                                    )),
                            ),
                    )
                    .when(drawer_open, |d| {
                        d.child(
                            v_flex()
                                .id("lb-drawer-scroll")
                                .w(px(320.))
                                .h_full()
                                .min_h_0()
                                .p(px(12.))
                                .gap(space::SM)
                                .bg(p.card_bg.opacity(0.92))
                                .border_l(BORDER)
                                .border_color(p.divider)
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(p.text_secondary)
                                        .child(format!(
                                            "{} • {} • {}",
                                            item.ext.trim_start_matches('.').to_ascii_uppercase(),
                                            match (item.width, item.height) {
                                                (Some(w), Some(h)) => format!("{w}×{h}"),
                                                _ => "—".to_string(),
                                            },
                                            format_bytes(item.byte_size),
                                        )),
                                )
                                .child(render_tags_section(
                                    shell,
                                    vec![item_id],
                                    Some(item.rating.as_deref()),
                                    &inspector.tags,
                                    p,
                                    cx,
                                )),
                        )
                    }),
            );

    Some(overlay.into_any_element())
}

fn lb_video_bounds(shell: &SeiriShell) -> video_host::VideoSlotBounds {
    shell
        .lightbox
        .as_ref()
        .map_or_else(video_host::VideoSlotBounds::default, |lb| {
            lb.video_bounds.get()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_fit_waits_for_measured_stage_bounds() {
        assert_eq!(compute_fit_if_measured((1920.0, 1080.0), (0.0, 0.0)), None);
        assert_eq!(
            compute_fit_if_measured((1920.0, 1080.0), (1.0, 800.0)),
            None
        );

        let (fit, off) = compute_fit_if_measured((2000.0, 1000.0), (1000.0, 800.0)).unwrap();
        assert!((fit - 0.5).abs() < 1e-6);
        assert_eq!(off, (0.0, 150.0));
    }
}
