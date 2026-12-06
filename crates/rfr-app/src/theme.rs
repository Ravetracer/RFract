// SPDX-License-Identifier: LGPL-3.0-or-later

//! The shared flat, dark theme (`rtc_common::theme`) with RFract's blue accent.

use egui::Color32;

pub use rtc_common::theme::{BG, BORDER, CANVAS, PANEL, SURFACE, SURFACE_HOVER, TEXT, TEXT_MUTED, WARN, fs};

pub const ACCENT: Color32 = rtc_common::theme::BLUE.color;
pub const ACCENT_DIM: Color32 = rtc_common::theme::BLUE.dim;

/// Sets the theme; `font_percent` scales every font of the UI.
pub fn apply(ctx: &egui::Context, font_percent: u32) {
    rtc_common::theme::apply(ctx, font_percent, rtc_common::theme::BLUE);
}
