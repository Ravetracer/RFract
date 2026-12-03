// SPDX-License-Identifier: LGPL-3.0-or-later

//! Small reusable widgets. Every value control resets to its default on double-click.

use egui::{Color32, Response, RichText, Ui, vec2};

use crate::theme;

/// Two-column grid of label + control rows.
pub fn grid(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id).num_columns(2).spacing([10.0, 6.0]).min_col_width(96.0).show(ui, add);
}

pub fn label(ui: &mut Ui, text: &str, tip: &str) {
    let r = ui.label(RichText::new(text).color(theme::TEXT_MUTED));
    if !tip.is_empty() {
        r.on_hover_text(tip);
    }
}

/// A section header: open or closed, and whether its reset button was clicked.
pub struct Section {
    pub open: bool,
    pub reset: bool,
}

/// Keys of the closed sections (kept in the preferences, see [`set_closed_sections`]).
static CLOSED: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Sets the closed sections (from the preferences, at start).
pub fn set_closed_sections(keys: &[String]) {
    if let Ok(mut c) = CLOSED.lock() {
        *c = keys.iter().cloned().collect();
    }
}

/// The closed sections (to keep in the preferences).
pub fn closed_sections() -> Vec<String> {
    CLOSED.lock().map(|c| c.iter().cloned().collect()).unwrap_or_default()
}

/// Section header: a full-width bar with a bold title; a click opens or closes the section,
/// with an optional reset button at its right end. The caller draws the content only when
/// `open`.
pub fn section(ui: &mut Ui, text: &str, reset: bool) -> Section {
    let id = ui.id().with(("section", text));
    let key = format!("{:016x}", id.value());
    let mut open = CLOSED.lock().map(|c| !c.contains(&key)).unwrap_or(true);
    ui.add_space(10.0);
    let font = egui::FontId::proportional(theme::fs(13.5));
    let h = ui.fonts_mut(|f| f.row_height(&font)) + 10.0;
    let (rect, bar) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::click());
    let reset_rect = egui::Rect::from_min_max(egui::pos2(rect.right() - h, rect.top()), rect.max);
    let reset_r = (reset && open).then(|| ui.interact(reset_rect, id.with("reset"), egui::Sense::click()));
    let on_reset = reset_r.as_ref().is_some_and(|r| r.hovered());
    let bar = bar.on_hover_text(if open { "Click to close this section" } else { "Click to open this section" });
    if bar.clicked() && !reset_r.as_ref().is_some_and(|r| r.clicked()) {
        open = !open;
        if let Ok(mut c) = CLOSED.lock() {
            if open {
                c.remove(&key);
            } else {
                c.insert(key.clone());
            }
        }
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if bar.hovered() && !on_reset { theme::SURFACE_HOVER } else { theme::SURFACE };
        p.rect_filled(rect, egui::CornerRadius::same(4), fill);
        p.rect_filled(egui::Rect::from_min_size(rect.min, vec2(3.0, h)), egui::CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 }, theme::ACCENT);
        let arrow = if open { crate::icons::CARET_DOWN } else { crate::icons::CARET_RIGHT };
        p.text(
            egui::pos2(rect.left() + 10.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            arrow,
            egui::FontId::proportional(theme::fs(12.0)),
            theme::TEXT_MUTED,
        );
        bold_text(p, egui::pos2(rect.left() + 10.0 + theme::fs(18.0), rect.center().y), text, font, theme::TEXT);
        if let Some(r) = &reset_r {
            let c = if r.hovered() { theme::TEXT } else { theme::TEXT_MUTED };
            p.text(reset_rect.center(), egui::Align2::CENTER_CENTER, crate::icons::REFRESH, egui::FontId::proportional(theme::fs(12.0)), c);
        }
    }
    let clicked = reset_r.is_some_and(|r| r.on_hover_text(format!("Reset {} to the defaults", text.to_lowercase())).clicked());
    ui.add_space(4.0);
    Section { open, reset: clicked }
}

/// Text drawn twice, a fraction of a pixel apart: bold without a bold font.
fn bold_text(p: &egui::Painter, pos: egui::Pos2, text: &str, font: egui::FontId, color: Color32) {
    p.text(pos, egui::Align2::LEFT_CENTER, text, font.clone(), color);
    p.text(pos + vec2(0.7, 0.0), egui::Align2::LEFT_CENTER, text, font, color);
}

pub fn reset_on_double_click<T: Copy + PartialEq>(mut r: Response, v: &mut T, default: T) -> Response {
    let on_widget = r
        .ctx
        .input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary) && i.pointer.interact_pos().is_some_and(|p| r.rect.contains(p)));
    if (r.double_clicked() || on_widget) && *v != default {
        *v = default;
        r.mark_changed();
    }
    r
}

/// Labeled slider row (soft range: typed values may leave it).
pub fn slider(ui: &mut Ui, text: &str, tip: &str, v: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64) -> Response {
    label(ui, text, tip);
    let r = ui.add(egui::Slider::new(v, range).clamping(egui::SliderClamping::Never).max_decimals(4));
    ui.end_row();
    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
    reset_on_double_click(r, v, default)
}

/// Labeled number row without a range (drag or type).
pub fn drag(ui: &mut Ui, text: &str, tip: &str, v: &mut f64, speed: f64, default: f64) -> Response {
    label(ui, text, tip);
    let r = ui.add(egui::DragValue::new(v).speed(speed).max_decimals(3));
    ui.end_row();
    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
    reset_on_double_click(r, v, default)
}

pub fn slider_log(ui: &mut Ui, text: &str, tip: &str, v: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64) -> Response {
    label(ui, text, tip);
    let r = ui.add(egui::Slider::new(v, range).logarithmic(true).clamping(egui::SliderClamping::Never).max_decimals(5));
    ui.end_row();
    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
    reset_on_double_click(r, v, default)
}

pub fn slider_u32(ui: &mut Ui, text: &str, tip: &str, v: &mut u32, range: std::ops::RangeInclusive<u32>, default: u32) -> Response {
    label(ui, text, tip);
    let r = ui.add(egui::Slider::new(v, range).clamping(egui::SliderClamping::Never));
    ui.end_row();
    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
    reset_on_double_click(r, v, default)
}

pub fn checkbox(ui: &mut Ui, text: &str, tip: &str, v: &mut bool) -> Response {
    label(ui, text, tip);
    let r = ui.checkbox(v, "");
    ui.end_row();
    if tip.is_empty() { r } else { r.on_hover_text(tip) }
}

/// Linear RGB color swatch with picker.
pub fn color(ui: &mut Ui, text: &str, tip: &str, c: &mut [f32; 3]) -> Response {
    label(ui, text, tip);
    let r = color_button(ui, c);
    ui.end_row();
    if tip.is_empty() { r } else { r.on_hover_text(tip) }
}

pub fn color_button(ui: &mut Ui, c: &mut [f32; 3]) -> Response {
    let mut rgb = *c;
    let r = egui::widgets::color_picker::color_edit_button_rgb(ui, &mut rgb);
    // The picker converts through HSV every frame, which changes the last bits: only real
    // edits count (else showing a color would mark the scene as modified).
    if (0..3).any(|k| (rgb[k] - c[k]).abs() > 1e-5) {
        *c = rgb;
    }
    r
}

/// Pill-shaped segmented selector.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str, &str)]) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(theme::BG).corner_radius(8).inner_margin(3).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let w = (ui.available_width() - 2.0 * (options.len() as f32 - 1.0)) / options.len() as f32;
            for (opt, text, tip) in options {
                let selected = *value == *opt;
                let fill = if selected { theme::SURFACE_HOVER } else { Color32::TRANSPARENT };
                let txt = RichText::new(*text).color(if selected { theme::TEXT } else { theme::TEXT_MUTED });
                let mut r = ui.add_sized([w, 26.0], egui::Button::new(txt).fill(fill).corner_radius(6));
                if !tip.is_empty() {
                    r = r.on_hover_text(*tip);
                }
                if r.clicked() && !selected {
                    *value = *opt;
                    changed = true;
                }
            }
        });
    });
    changed
}

pub fn icon_button(ui: &mut Ui, icon: &str, tip: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(icon).size(theme::fs(15.0))).frame(false).min_size(vec2(26.0, 26.0))).on_hover_text(tip)
}

/// egui color of a linear RGB color.
pub fn to_color32(c: [f32; 3]) -> Color32 {
    let s = rfr_core::gradient::linear_to_srgb;
    Color32::from_rgb(s(c[0]), s(c[1]), s(c[2]))
}

/// A gradient strip of a fixed size.
pub fn gradient_strip(ui: &mut Ui, g: &rfr_core::gradient::Gradient, width: f32, height: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
    let lut = g.lut();
    let mut mesh = egui::Mesh::default();
    let n = 256;
    let w = rect.width() / n as f32;
    for i in 0..n {
        let c = lut[i * lut.len() / n];
        let r = egui::Rect::from_min_max(
            egui::pos2(rect.left() + i as f32 * w, rect.top()),
            egui::pos2(rect.left() + (i + 1) as f32 * w + 0.5, rect.bottom()),
        );
        mesh.add_colored_rect(r, to_color32([c[0], c[1], c[2]]));
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().rect_stroke(rect, egui::CornerRadius::same(4), egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Outside);
    resp
}
