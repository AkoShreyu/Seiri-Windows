//! Fluent / GPUI UI component kit, Lucide SVG icons, `Inal Sans` font,
//! and theme engine for Seiri for Windows.
//!
//! GPUI components are compiled on Windows (`cfg(windows)`), matching `seiri-app`
//! (ADR-009) so pure-Rust workspace tests continue to run on Linux.

#[cfg(windows)]
pub mod accent;
#[cfg(windows)]
mod assets;
#[cfg(windows)]
pub mod dialog;
#[cfg(windows)]
pub mod fonts;
#[cfg(windows)]
pub mod glass;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod init;
#[cfg(windows)]
pub mod input;
#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod layout;
#[cfg(windows)]
pub mod look;
#[cfg(windows)]
pub mod motion;
#[cfg(windows)]
pub mod palette;
#[cfg(windows)]
pub mod root;
#[cfg(windows)]
pub mod scrollable;
#[cfg(windows)]
pub mod scrollbar;
#[cfg(windows)]
pub mod selection;
#[cfg(windows)]
pub mod showcase;
#[cfg(windows)]
pub mod size;
#[cfg(windows)]
pub mod text;
#[cfg(windows)]
pub mod theme;
#[cfg(windows)]
pub mod themes;
#[cfg(windows)]
pub mod title_bar;
#[cfg(windows)]
pub mod toggle;
#[cfg(windows)]
pub mod tokens;
#[cfg(windows)]
pub mod tooltip;
#[cfg(windows)]
pub mod winapi;

#[cfg(windows)]
pub use assets::IconAssets;
#[cfg(windows)]
pub use gpui::prelude::FluentBuilder;
#[cfg(windows)]
pub use icons::{Icon, IconName, LoadingIcon};
#[cfg(windows)]
pub use init::{Interface, init};
#[cfg(windows)]
pub use layout::{h_flex, v_flex};
#[cfg(windows)]
pub use palette::{BackdropMode, Palette};
#[cfg(windows)]
pub use theme::Theme;
