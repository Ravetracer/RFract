// SPDX-License-Identifier: LGPL-3.0-or-later

//! The view: progressive GPU preview of the document (in the document's aspect ratio) and the
//! navigation. Drag pans, the wheel zooms around the cursor, Shift-drag or right-drag zooms into
//! a box, Ctrl-drag rotates, double-click zooms in, Alt-click picks a Julia seed. When the
//! selected layer is a 3D terrain, Ctrl-drag orbits its camera and Ctrl-wheel moves it closer
//! or farther; on a 3D object layer dragging and the wheel do that without Ctrl. In fly mode
//! holding the left button flies into the fractal toward the cursor, the right button flies
//! out and the wheel sets the speed, which ramps up and down smoothly; over a 3D terrain the
//! keys move the camera (W/A/S/D or the arrows, E/Q up and down) and dragging looks around.
//! While the user
//! navigates, the preview renders at a lower resolution. A flight recording samples the view
//! and the 3D cameras (timeline). The orbit display draws the orbit of the point under the
//! cursor; the Julia inset shows the Julia set of that point (a click on it opens it).

use std::time::{Duration, Instant};

use egui::{Color32, Pos2, Rect, Stroke, Ui, Vec2};
use rfr_core::animation::FlightSample;
use rfr_core::doc::{Document, View};
use rfr_core::render::{Plan, Precision};
use rfr_gpu::codegen::Mode;
use rfr_gpu::{GpuContext, GpuRenderer};

use crate::layers::{Selection, target, target_mut};
use crate::prefs::Prefs;
use crate::theme;

/// How long after the last navigation input the preview stays in the fast mode.
const NAVIGATE_HOLD: Duration = Duration::from_millis(250);
/// Fly mode: seconds to reach the set speed after pressing a button and to stop after letting
/// go (time constant).
const FLY_RAMP: f64 = 0.45;
/// Terrain fly mode: image heights per second at speed 1.
const FLY_TERRAIN: f64 = 0.4;
/// Flight recording: samples per second.
const RECORD_RATE: f64 = 30.0;
/// Orbit display: points drawn at most.
const ORBIT_POINTS: usize = 2000;
/// Julia inset: side in points, and at most in pixels.
const INSET_SIDE: f32 = 200.0;
const INSET_MAX_PX: u32 = 320;

/// A flight being recorded: the view and the 3D cameras over time.
pub struct Recording {
    pub start: Instant,
    pub samples: Vec<FlightSample>,
}

pub struct Viewport {
    /// The selected layer is a 3D terrain (Ctrl-drag orbits its camera) or a 3D object
    /// (dragging orbits its camera).
    pub terrain: bool,
    pub object: bool,
    /// An animation frame shown instead of the document (timeline preview): the document,
    /// its palette phase, fast quality (playback).
    pub preview: Option<(Document, f64, bool)>,
    preview_phase: f64,
    last_phase: f64,
    gpu: Option<GpuRenderer>,
    texture: Option<(egui::TextureId, u64)>,
    /// What the renderer currently has: document, size, fast mode.
    /// Document, size, fast mode and formula library generation of the current plan.
    last: Option<(Document, (u32, u32), bool, u64)>,
    plan_error: Option<String>,
    render_size: (u32, u32),
    pass_start: Instant,
    converged_after: Option<Duration>,
    navigating_until: Option<Instant>,
    box_start: Option<Pos2>,
    rotate_last: Option<f32>,
    /// Plane coordinate under the cursor.
    pub hover: Option<[f64; 2]>,
    /// The pointer is over the view (the status bar shows the navigation hint).
    pub hovered: bool,
    /// Pause rendering (exports run).
    pub paused: bool,
    /// The next click picks the Julia seed.
    pub picking_julia: bool,
    /// The view before switching to Julia mode (restored when switching back).
    mandel_view: Option<View>,
    precision: Option<Precision>,
    /// Deep views: the formulas of layers that cannot be perturbed (and show rounding steps),
    /// with the reason.
    pub unperturbed: Vec<String>,
    /// Color cycling: the gradients turn in the view (the document keeps its offsets).
    pub cycling: bool,
    /// Gradient turns per second.
    pub cycle_speed: f64,
    phase: f64,
    last_tick: Instant,
    /// Fly mode: on, set speed (zoom doublings per second), current speed (positive: in),
    /// the clock and the point the flight heads for.
    pub fly: bool,
    pub fly_speed: f64,
    fly_rate: f64,
    fly_tick: Option<Instant>,
    fly_at: Option<Pos2>,
    /// Terrain fly mode: the camera's velocity (forward, right, up; image heights per second).
    fly_vel: [f64; 3],
    /// The flight being recorded.
    pub recording: Option<Recording>,
    /// Gizmos of the light sources (drag to move); the light being dragged.
    pub show_lights: bool,
    /// The light being dragged, the point it is placed at and the pointer of the last frame.
    /// The point follows the pointer at a tenth of its movement while Ctrl or Alt is held.
    light_drag: Option<(usize, Pos2, Pos2)>,
    /// Orbit display: on, and the layer compiled for it (with what it was compiled from).
    pub show_orbit: bool,
    tracer: Option<(String, Result<rfr_core::render::orbit::Tracer, String>)>,
    /// Julia inset: on, its renderer and the seed it follows (the last point under the cursor
    /// outside the inset).
    pub show_inset: bool,
    inset: crate::inset::JuliaInset,
    inset_seed: Option<[f64; 2]>,
}

/// The largest rectangle with aspect `aspect` (width / height) centered in `avail`.
fn fit(avail: Rect, aspect: f32) -> Rect {
    let mut size = avail.size();
    if size.x / size.y.max(1.0) > aspect {
        size.x = size.y * aspect;
    } else {
        size.y = size.x / aspect;
    }
    Rect::from_center_size(avail.center(), size)
}

/// Plane coordinate of screen position `p` inside the image rectangle `rect`.
fn plane_at(view: &View, rect: Rect, p: Pos2) -> [f64; 2] {
    let c = view.center_f64();
    let r = view.radius.to_f64();
    let o = offset_at(view, rect, p);
    [c[0] + o[0] * r, c[1] + o[1] * r]
}

/// Screen position of plane point `p` (the inverse of [`plane_at`]; f64 offsets from the
/// center, enough for orbits).
fn screen_at(view: &View, rect: Rect, p: [f64; 2]) -> Pos2 {
    let c = view.center_f64();
    let r = view.radius.to_f64();
    let (ox, oy) = ((p[0] - c[0]) / r, (p[1] - c[1]) / r);
    let (sin, cos) = view.rotation.to_radians().sin_cos();
    let (dx, dy) = (ox * cos + oy * sin, -ox * sin + oy * cos);
    let s = rect.height() as f64 / 2.0;
    // Far points stay far without overflowing the painter.
    let clamp = |v: f64| v.clamp(-1e5, 1e5) as f32;
    Pos2::new(rect.center().x + clamp(dx * s), rect.center().y - clamp(dy * s))
}

/// The 2D view's drag (in the preview's pixels, the ground's axes) that moves a terrain seen by
/// `cam` the way the mouse moved by `d` on screen: right moves the ground right, down pulls it
/// toward the camera, about as fast as the ground at the camera's target moves. Unit test:
/// `terrain_drag_follows_the_camera`.
fn terrain_drag(cam: &rfr_core::doc::Camera, d: Vec2) -> Vec2 {
    let yaw = cam.yaw.to_radians() as f32;
    let pitch = cam.pitch.clamp(1.0, 89.0).to_radians() as f32;
    // Preview pixels of the ground per screen pixel at the target (the ground spans the preview's
    // height in one image height).
    let s = 2.0 * cam.distance as f32 * (cam.fov.clamp(1.0, 170.0).to_radians() as f32 * 0.5).tan();
    // Screen right and the forward direction over the ground, in the ground's axes (y down).
    let right = Vec2::new(yaw.cos(), -yaw.sin());
    let forward = Vec2::new(-yaw.sin(), -yaw.cos());
    // The ground moves with the mouse (at yaw 0 the plain 2D drag, scaled).
    right * d.x * s - forward * d.y * s / pitch.sin().max(0.2)
}

/// From the point a terrain camera orbits toward the camera (unit vector: ground x right,
/// y down the image, z up) for `yaw` and `pitch` in degrees.
fn camera_dir(yaw: f64, pitch: f64) -> [f64; 3] {
    let (y, p) = (yaw.to_radians(), pitch.to_radians());
    [p.cos() * y.sin(), p.cos() * y.cos(), p.sin()]
}

/// Terrain fly mode: how far the camera's orbit point moves (ground x, y in image heights,
/// y down; height) when the camera turns to `yaw`, `pitch` about its own position. Unit test:
/// `looking_around_keeps_the_camera_in_place`.
fn look_shift(cam: &rfr_core::doc::Camera, yaw: f64, pitch: f64) -> ([f64; 2], f64) {
    let (a, b) = (camera_dir(cam.yaw, cam.pitch), camera_dir(yaw, pitch));
    let d = cam.distance;
    ([(a[0] - b[0]) * d, (a[1] - b[1]) * d], (a[2] - b[2]) * d)
}

/// Terrain fly mode: the camera's move over `dt` seconds at velocity `vel` (forward, right,
/// up) as the shift of its orbit point (ground x, y in image heights, y down; height).
fn fly_shift(cam: &rfr_core::doc::Camera, vel: [f64; 3], dt: f64) -> ([f64; 2], f64) {
    let y = cam.yaw.to_radians();
    // The direction the camera looks over the ground, and its right (as in `terrain_drag`).
    let (forward, right) = ([-y.sin(), -y.cos()], [y.cos(), -y.sin()]);
    ([(forward[0] * vel[0] + right[0] * vel[1]) * dt, (forward[1] * vel[0] + right[1] * vel[1]) * dt], vel[2] * dt)
}

/// Offset of screen position `p` from the view center in units of the radius (rotation
/// applied): exact at any depth when added to the center with `View::pan`.
fn offset_at(view: &View, rect: Rect, p: Pos2) -> [f64; 2] {
    let s = 2.0 / rect.height() as f64;
    let dx = (p.x - rect.center().x) as f64 * s;
    let dy = -((p.y - rect.center().y) as f64) * s;
    let (sin, cos) = view.rotation.to_radians().sin_cos();
    [dx * cos - dy * sin, dx * sin + dy * cos]
}

impl Viewport {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Viewport {
        let gpu = cc.wgpu_render_state.as_ref().map(|rs| {
            let ctx = GpuContext { device: rs.device.clone(), queue: rs.queue.clone(), adapter_name: rs.adapter.get_info().name };
            GpuRenderer::new(ctx)
        });
        Viewport {
            terrain: false,
            object: false,
            preview: None,
            preview_phase: 0.0,
            last_phase: 0.0,
            gpu,
            texture: None,
            last: None,
            plan_error: None,
            render_size: (0, 0),
            pass_start: Instant::now(),
            converged_after: None,
            navigating_until: None,
            box_start: None,
            rotate_last: None,
            hover: None,
            hovered: false,
            paused: false,
            picking_julia: false,
            mandel_view: None,
            precision: None,
            unperturbed: Vec::new(),
            cycling: false,
            cycle_speed: 0.1,
            phase: 0.0,
            last_tick: Instant::now(),
            fly: false,
            fly_speed: 1.0,
            fly_rate: 0.0,
            fly_tick: None,
            fly_at: None,
            fly_vel: [0.0; 3],
            recording: None,
            show_lights: true,
            light_drag: None,
            show_orbit: false,
            tracer: None,
            show_inset: false,
            inset: Default::default(),
            inset_seed: None,
        }
    }

    pub fn gpu_context(&self) -> Option<GpuContext> {
        self.gpu.as_ref().map(|g| g.context().clone())
    }

    pub fn adapter_name(&self) -> String {
        self.gpu.as_ref().map(|g| g.context().adapter_name.clone()).unwrap_or_else(|| "no GPU".into())
    }

    /// Status line facts: samples, size, arithmetic, time to finish.
    pub fn status(&self) -> String {
        let Some(g) = &self.gpu else { return "No GPU: the preview needs a graphics card (Vulkan, DirectX 12 or Metal)".into() };
        let mode = match g.mode() {
            Some(Mode::Plain) => "f32",
            Some(Mode::Dual) => "f32 + derivatives",
            Some(Mode::Df64) => "double-float",
            Some(Mode::DualDf64) => "double-float + derivatives",
            Some(Mode::Pert) => "perturbation",
            None => "",
        };
        let done = self.converged_after.map(|d| format!(" · done in {:.1} s", d.as_secs_f64())).unwrap_or_default();
        let compiling = if g.compiling() { " · compiling shader…" } else { "" };
        let orbit = if g.orbit_pending() { " · reference orbit…" } else { "" };
        let global = if rfr_core::render::globals_pending() > 0 { " · global section running…" } else { "" };
        format!("{} × {} · {} spp · {mode}{done}{compiling}{orbit}{global}", self.render_size.0, self.render_size.1, g.samples())
    }

    /// The view is deeper than double precision reaches.
    pub fn beyond_precision(&self) -> bool {
        self.precision == Some(Precision::Beyond)
    }

    pub fn error(&self) -> Option<String> {
        self.plan_error.clone().or_else(|| self.gpu.as_ref().and_then(|g| g.error().map(str::to_string)))
    }

    fn navigating(&self) -> bool {
        self.cycling || self.fly_rate.abs() > 1e-3 || self.navigating_until.is_some_and(|t| Instant::now() < t)
    }

    /// Fly mode: the speed follows the buttons smoothly and the view zooms around the point
    /// the flight heads for. True when the view moved.
    fn fly_step(&mut self, ui: &Ui, resp: &egui::Response, doc: &mut Document, rect: Rect, pointer: Option<Pos2>, scroll: f32) -> bool {
        let now = Instant::now();
        let dt = self.fly_tick.map_or(0.0, |t| now.duration_since(t).as_secs_f64().min(0.1));
        self.fly_tick = Some(now);
        if resp.hovered() && scroll != 0.0 {
            self.fly_speed = (self.fly_speed * (scroll as f64 * 0.002).exp()).clamp(0.05, 20.0);
        }
        let (left, right) = ui.input(|i| (i.pointer.primary_down(), i.pointer.secondary_down()));
        let held = resp.is_pointer_button_down_on();
        let target = if held && left {
            self.fly_speed
        } else if held && right {
            -self.fly_speed
        } else {
            0.0
        };
        if held && let Some(p) = pointer.filter(|p| rect.contains(*p)) {
            self.fly_at = Some(p);
        }
        self.fly_rate += (target - self.fly_rate) * (1.0 - (-dt / FLY_RAMP).exp());
        if target == 0.0 && self.fly_rate.abs() < 1e-3 {
            self.fly_rate = 0.0;
            self.fly_tick = None;
            return false;
        }
        ui.ctx().request_repaint();
        let at = offset_at(&doc.view, rect, self.fly_at.unwrap_or(rect.center()));
        doc.view.zoom_at(at, (-self.fly_rate * dt).exp2());
        dt > 0.0
    }

    /// Terrain fly mode: the keys move the camera (W/S or the up and down arrows forward and
    /// back, A/D or left and right sideways, E/Q or Page Up/Down up and down, Shift faster) with
    /// smooth ramps, dragging turns it about its own position, the wheel sets the speed. True
    /// when the view or the camera moved.
    fn terrain_fly(&mut self, ui: &Ui, resp: &egui::Response, doc: &mut Document, sel: &Selection, rect: Rect, scroll: f32) -> bool {
        use egui::Key;
        let now = Instant::now();
        let dt = self.fly_tick.map_or(0.0, |t| now.duration_since(t).as_secs_f64().min(0.1));
        if resp.hovered() && scroll != 0.0 {
            self.fly_speed = (self.fly_speed * (scroll as f64 * 0.002).exp()).clamp(0.05, 20.0);
        }
        let typing = ui.ctx().egui_wants_keyboard_input();
        let (keys, fast) = ui.input(|i| {
            let k = |a: Key, b: Key| (i.key_down(a) || i.key_down(b)) as i32 as f64;
            (
                [
                    k(Key::W, Key::ArrowUp) - k(Key::S, Key::ArrowDown),
                    k(Key::D, Key::ArrowRight) - k(Key::A, Key::ArrowLeft),
                    k(Key::E, Key::PageUp) - k(Key::Q, Key::PageDown),
                ],
                i.modifiers.shift,
            )
        });
        let keys = if typing { [0.0; 3] } else { keys };
        let speed = FLY_TERRAIN * self.fly_speed * if fast { 4.0 } else { 1.0 };
        let a = 1.0 - (-dt / FLY_RAMP).exp();
        for (v, k) in self.fly_vel.iter_mut().zip(keys) {
            *v += (k * speed - *v) * a;
        }
        let held = keys.iter().any(|k| *k != 0.0);
        let moving = self.fly_vel.iter().any(|v| v.abs() > 1e-4);
        if held || moving {
            self.fly_tick = Some(now);
            ui.ctx().request_repaint();
        } else {
            self.fly_vel = [0.0; 3];
            self.fly_tick = None;
        }
        let Some(l) = target_mut(doc, sel) else { return false };
        let cam = &mut l.light.camera;
        let (mut ground, mut up) = ([0.0f64; 2], 0.0f64);
        // Looking around: the camera turns about its own position (its orbit point moves).
        if resp.dragged_by(egui::PointerButton::Primary) {
            let d = resp.drag_delta();
            if d != Vec2::ZERO {
                let yaw = (cam.yaw - d.x as f64 * 0.3 + 180.0).rem_euclid(360.0) - 180.0;
                let pitch = (cam.pitch + d.y as f64 * 0.2).clamp(1.0, 89.0);
                let (g, h) = look_shift(cam, yaw, pitch);
                (ground, up) = (g, h);
                cam.yaw = yaw;
                cam.pitch = pitch;
            }
        }
        if moving && dt > 0.0 {
            let (g, h) = fly_shift(cam, self.fly_vel, dt);
            ground = [ground[0] + g[0], ground[1] + g[1]];
            up += h;
        }
        if ground == [0.0, 0.0] && up == 0.0 {
            return false;
        }
        cam.target = (cam.target + up).clamp(-5.0, 5.0);
        // The orbit point is the middle of the view: move the view (one image height is the
        // preview's height).
        let m = Vec2::new(ground[0] as f32, ground[1] as f32) * rect.height();
        let b = offset_at(&doc.view, rect, rect.center() + m);
        doc.view.pan(b);
        true
    }

    /// Switches the active layer to Julia mode with `seed` (remembering the view) or back.
    pub fn set_julia(&mut self, doc: &mut Document, sel: &Selection, seed: Option<[f64; 2]>) -> Option<String> {
        let view = doc.view.clone();
        let layer = target_mut(doc, sel)?;
        let has_julia =
            rfr_core::formula::library::library().get(&layer.formula).and_then(|e| e.program_with(&layer.params).ok()).is_some_and(|p| p.has_julia);
        if !has_julia {
            return Some("This formula has no Julia mode".into());
        }
        match seed {
            Some(s) => {
                if !layer.julia {
                    self.mandel_view = Some(view);
                }
                layer.julia = true;
                layer.seed = s;
                doc.view = crate::inset::julia_view();
                Some(format!("Julia set of ({:.6}, {:.6}) (J or Alt-click again goes back)", s[0], s[1]))
            }
            None => {
                layer.julia = false;
                if let Some(v) = self.mandel_view.take() {
                    doc.view = v;
                }
                Some("Back to the Mandelbrot mode".into())
            }
        }
    }

    /// Shows an animation frame (no navigation): see [`Viewport::preview`].
    fn show_preview(&mut self, ui: &mut Ui, frame: &eframe::Frame, doc: &Document, phase: f64, fast: bool, prefs: &Prefs) {
        let avail = ui.available_rect_before_wrap();
        let aspect = doc.image.width.max(1) as f32 / doc.image.height.max(1) as f32;
        let rect = fit(avail.shrink(4.0), aspect);
        ui.allocate_rect(avail, egui::Sense::hover());
        let ppp = ui.ctx().pixels_per_point();
        let scale =
            prefs.preview_percent.clamp(10, 100) as f32 / 100.0 * if fast { prefs.navigate_percent.clamp(10, 100) as f32 / 100.0 } else { 1.0 };
        let window = window_size(ui.ctx()).map(|w| w * ui.ctx().input(|i| i.viewport().native_pixels_per_point.unwrap_or(1.0)));
        let side = |v: f32, max: f32| ((v * ppp * scale).round().min((max * scale).ceil()) as u32).max(16);
        let Some(w) = window else {
            ui.ctx().request_repaint();
            return;
        };
        let size = (side(rect.width(), w.x), side(rect.height(), w.y));
        self.preview_phase = phase;
        let tex = self.update_gpu(frame, doc, size, fast, prefs);
        if rfr_core::render::globals_pending() > 0 {
            // Look again when the global section is done (it bumps the library generation).
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        let painter = ui.painter_at(avail);
        painter.rect_filled(rect, 0.0, theme::CANVAS);
        if let Some(id) = tex {
            painter.image(id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        if let Some(e) = self.error() {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, e, egui::FontId::proportional(theme::fs(13.0)), theme::WARN);
        }
        self.hovered = false;
    }

    /// Light gizmos: a click on a light's circle selects it, a drag from it moves the light
    /// (exactly, at any depth). True while the pointer works on a light.
    fn light_gizmos(&mut self, ui: &Ui, resp: &egui::Response, doc: &mut Document, rect: Rect) -> bool {
        let ctx = ui.ctx();
        let hit = |doc: &Document, p: Pos2| {
            doc.lights
                .iter()
                .enumerate()
                .filter_map(|(i, l)| crate::lights::screen_of(doc, rect, l).map(|s| (i, s.distance(p))))
                .filter(|(_, d)| *d <= 11.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        let origin = ui.input(|i| i.pointer.press_origin());
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(o) = origin
            && let Some(i) = hit(doc, o)
        {
            let at = crate::lights::screen_of(doc, rect, &doc.lights[i]).unwrap_or(o);
            self.light_drag = Some((i, at, o));
            crate::lights::select(ctx, i);
        }
        if let Some((i, at, last)) = self.light_drag.as_mut() {
            let i = *i;
            if let Some(p) = resp.interact_pointer_pos()
                && i < doc.lights.len()
            {
                let fine = ui.input(|inp| inp.modifiers.command || inp.modifiers.alt);
                *at += (p - *last) * if fine { 0.1 } else { 1.0 };
                *last = p;
                let p = *at;
                let (w, h) = (doc.image.width.max(1), doc.image.height.max(1));
                let x = ((p.x - rect.min.x) / rect.width()) as f64 * w as f64;
                let y = ((p.y - rect.min.y) / rect.height()) as f64 * h as f64;
                if let Some(pos) = rfr_core::flare::position_at(doc, &doc.lights[i], x, y, w, h) {
                    doc.lights[i].position = pos;
                }
            }
            if !resp.dragged() {
                self.light_drag = None;
            }
            return true;
        }
        if (resp.clicked() || resp.double_clicked())
            && let Some(i) = origin.and_then(|p| hit(doc, p))
        {
            crate::lights::select(ctx, i);
            return true;
        }
        false
    }

    pub fn show(&mut self, ui: &mut Ui, frame: &eframe::Frame, doc: &mut Document, sel: &Selection, prefs: &Prefs) -> Option<String> {
        if let Some((pdoc, phase, fast)) = self.preview.clone() {
            self.show_preview(ui, frame, &pdoc, phase, fast, prefs);
            return None;
        }
        self.preview_phase = 0.0;
        let mut message = None;
        let avail = ui.available_rect_before_wrap();
        let aspect = doc.image.width.max(1) as f32 / doc.image.height.max(1) as f32;
        let rect = fit(avail.shrink(4.0), aspect);
        let resp = ui.allocate_rect(avail, egui::Sense::click_and_drag());
        let (mods, scroll, pointer) = ui.input(|i| (i.modifiers, i.smooth_scroll_delta.y, i.pointer.hover_pos()));
        self.hover = pointer.filter(|p| rect.contains(*p)).map(|p| plane_at(&doc.view, rect, p));
        let mut touched = false;
        self.object = target(doc, sel).is_some_and(|l| l.kind == rfr_core::doc::LayerKind::Object);
        self.terrain = !self.object && target(doc, sel).is_some_and(|l| l.light.enabled && l.light.terrain);

        // Julia inset: in the lower right corner of the image; the view does not navigate
        // under it.
        let inset = (self.show_inset && target(doc, sel).is_some_and(crate::inset::applies)).then(|| {
            let side = INSET_SIDE.min(rect.width() * 0.4).min(rect.height() * 0.6);
            Rect::from_min_size(rect.right_bottom() - Vec2::splat(side + 10.0), Vec2::splat(side))
        });
        let over_inset = inset.is_some_and(|r| pointer.is_some_and(|p| r.contains(p)));
        if !over_inset && let Some(h) = self.hover {
            self.inset_seed = Some(h);
        }
        if over_inset {
            self.hover = None;
        }

        // Light gizmos: a press on a light's circle drags the light instead of the view.
        let gizmo = (self.show_lights && self.light_gizmos(ui, &resp, doc, rect)) || over_inset;

        // 3D terrain: Ctrl-drag orbits the camera, Ctrl-wheel changes its distance; 3D objects
        // also without Ctrl.
        let orbit = !gizmo && (self.object || (self.terrain && mods.command));
        if orbit && let Some(l) = target_mut(doc, sel) {
            let object = self.object;
            let (cam, (near, far), (low, high)) =
                if object { (&mut l.object.camera, (0.1, 100.0), (-89.0, 89.0)) } else { (&mut l.light.camera, (0.05, 10.0), (1.0, 89.0)) };
            // egui turns Ctrl-wheel into a zoom gesture.
            let zoom = ui.input(|i| i.zoom_delta());
            if resp.hovered() && (zoom != 1.0 || scroll != 0.0) {
                let f = (-scroll as f64 * 0.003).exp() / zoom as f64;
                cam.distance = (cam.distance * f).clamp(near, far);
                touched = true;
            }
            if resp.dragged() {
                let d = resp.drag_delta();
                if d != Vec2::ZERO && !object && mods.shift {
                    // Shift+Ctrl-drag on a terrain: the point the camera orbits up and down
                    // (image heights, about as fast as the ground moves at that distance).
                    let per_px = 2.0 * cam.distance * (cam.fov.clamp(1.0, 170.0).to_radians() * 0.5).tan() / rect.height().max(1.0) as f64;
                    cam.target = (cam.target - d.y as f64 * per_px).clamp(-5.0, 5.0);
                    touched = true;
                } else if d != Vec2::ZERO {
                    cam.yaw = (cam.yaw - d.x as f64 * 0.3 + 180.0).rem_euclid(360.0) - 180.0;
                    cam.pitch = (cam.pitch + d.y as f64 * 0.2).clamp(low, high);
                    touched = true;
                }
            }
        }

        // Fly mode: the buttons fly in and out, the wheel sets the speed.
        // Over a 3D terrain the keys move its camera instead.
        let flying = self.fly && !orbit && !gizmo;
        if flying && self.terrain {
            touched |= self.terrain_fly(ui, &resp, doc, sel, rect, scroll);
        } else if flying {
            touched |= self.fly_step(ui, &resp, doc, rect, pointer, scroll);
        } else {
            self.fly_rate = 0.0;
            self.fly_vel = [0.0; 3];
            self.fly_tick = None;
        }

        // Wheel: zoom around the cursor.
        if !orbit
            && !flying
            && !over_inset
            && resp.hovered()
            && scroll != 0.0
            && let Some(p) = pointer
        {
            let f = (-scroll as f64 * 0.003).exp();
            let at = offset_at(&doc.view, rect, p);
            doc.view.zoom_at(at, f);
            touched = true;
        }
        let boxing = !flying && !orbit && (mods.shift || resp.dragged_by(egui::PointerButton::Secondary));
        if resp.drag_started() {
            self.box_start = if boxing && !gizmo { resp.interact_pointer_pos() } else { None };
            self.rotate_last = None;
        }
        if resp.dragged() && self.box_start.is_none() && !orbit && !flying && !gizmo {
            if mods.command {
                // Rotate around the image center.
                if let Some(p) = resp.interact_pointer_pos() {
                    let a = (p - rect.center()).angle();
                    if let Some(last) = self.rotate_last {
                        let mut d = (a - last).to_degrees() as f64;
                        if d > 180.0 {
                            d -= 360.0;
                        }
                        if d < -180.0 {
                            d += 360.0;
                        }
                        doc.view.rotation = (doc.view.rotation - d).rem_euclid(360.0);
                        touched = true;
                    }
                    self.rotate_last = Some(a);
                }
            } else if resp.dragged_by(egui::PointerButton::Primary) {
                let d = resp.drag_delta();
                if d != Vec2::ZERO {
                    // A terrain: the camera moves along its own axes (sideways, and forward or
                    // back over the ground), so the ground follows the mouse in the 3D view.
                    let d = match target(doc, sel).filter(|_| self.terrain) {
                        Some(l) => terrain_drag(&l.light.camera, d),
                        None => d,
                    };
                    let b = offset_at(&doc.view, rect, rect.center() + d);
                    doc.view.pan([-b[0], -b[1]]);
                    touched = true;
                }
            }
        }
        if resp.drag_stopped() {
            if let (Some(s), Some(e)) = (self.box_start.take(), resp.interact_pointer_pos()) {
                let b = Rect::from_two_pos(s, e);
                if b.width() > 4.0 && b.height() > 4.0 {
                    let c = offset_at(&doc.view, rect, b.center());
                    let h = (b.width() * rect.height() / rect.width()).max(b.height());
                    doc.view.pan(c);
                    doc.view.radius *= (h / rect.height()) as f64;
                    touched = true;
                }
            }
            self.rotate_last = None;
        }
        // A click on the Julia inset opens its Julia set.
        if over_inset
            && resp.clicked()
            && let Some(seed) = self.inset.shown_seed()
        {
            message = self.set_julia(doc, sel, Some(seed));
            touched = true;
        }
        // Clicks: Julia pick (Alt or the pick mode), zoom in (double-click), out (right click).
        if let Some(p) = resp.interact_pointer_pos().filter(|p| rect.contains(*p) && !gizmo) {
            let at = plane_at(&doc.view, rect, p);
            if resp.clicked() && (mods.alt || self.picking_julia) {
                let picking = std::mem::replace(&mut self.picking_julia, false);
                let julia_on = target(doc, sel).is_some_and(|l| l.julia);
                // Alt-click in Julia mode goes back; the pick mode always picks a new seed.
                message = if julia_on && !picking { self.set_julia(doc, sel, None) } else { self.set_julia(doc, sel, Some(at)) };
                touched = true;
            } else if flying {
            } else if resp.double_clicked() {
                doc.view.pan(offset_at(&doc.view, rect, p));
                doc.view.radius *= 0.5;
                touched = true;
            } else if resp.secondary_clicked() {
                doc.view.radius *= 2.0;
                touched = true;
            }
        }
        if touched {
            self.navigating_until = Some(Instant::now() + NAVIGATE_HOLD);
        }
        if self.picking_julia || flying {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        // Flight recording: the view and the cameras a few dozen times per second.
        if let Some(rec) = &mut self.recording {
            let t = rec.start.elapsed().as_secs_f64();
            if rec.samples.last().is_none_or(|s| t - s.t >= 1.0 / RECORD_RATE) {
                rec.samples.push(FlightSample::of(doc, t));
            }
            ui.ctx().request_repaint();
        }

        // Render.
        let fast = self.navigating();
        let ppp = ui.ctx().pixels_per_point();
        let scale =
            prefs.preview_percent.clamp(10, 100) as f32 / 100.0 * if fast { prefs.navigate_percent.clamp(10, 100) as f32 / 100.0 } else { 1.0 };
        // The preview is never larger than the window. Right after start (or a change of the
        // interface scale) egui may lay out for a huge default screen; the window's own size
        // bounds the render then, and nothing renders before it is known.
        let window = window_size(ui.ctx()).map(|w| w * ui.ctx().input(|i| i.viewport().native_pixels_per_point.unwrap_or(1.0)));
        let side = |v: f32, max: f32| ((v * ppp * scale).round().min((max * scale).ceil()) as u32).max(16);
        let size = window.map_or((16, 16), |w| (side(rect.width(), w.x), side(rect.height(), w.y)));
        let window_known = window.is_some();
        let tex = if window_known {
            self.update_gpu(frame, doc, size, fast, prefs)
        } else {
            ui.ctx().request_repaint();
            None
        };
        if rfr_core::render::globals_pending() > 0 {
            // Look again when the global section is done (it bumps the library generation).
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }

        let painter = ui.painter_at(avail);
        painter.rect_filled(rect, 0.0, theme::CANVAS);
        if let Some(id) = tex {
            painter.image(id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        if let Some(e) = self.error() {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, e, egui::FontId::proportional(theme::fs(13.0)), theme::WARN);
        }
        if let (Some(s), Some(p)) = (self.box_start, resp.interact_pointer_pos()) {
            painter.rect_stroke(Rect::from_two_pos(s, p), 0.0, Stroke::new(1.5, theme::ACCENT), egui::StrokeKind::Middle);
        }
        let mut info_y = 10.0;
        if self.show_orbit
            && let Some(at) = self.hover
            && !flying
        {
            let text = self.draw_orbit(&painter.with_clip_rect(rect), doc, sel, rect, at);
            // On a dark backing: the image behind can be any color.
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(theme::fs(12.5)), Color32::WHITE);
            let at = rect.left_top() + Vec2::new(10.0, info_y);
            painter.rect_filled(Rect::from_min_size(at, galley.size()).expand2(Vec2::new(6.0, 3.0)), 4.0, Color32::from_black_alpha(170));
            info_y += galley.size().y + 12.0;
            painter.galley(at, galley, Color32::WHITE);
        }
        if let Some(r) = inset {
            self.draw_inset(ui, &painter, doc, sel, r, over_inset);
        }
        if self.show_lights {
            let sel = crate::lights::selected(ui.ctx());
            for (i, l) in doc.lights.iter().enumerate() {
                let Some(p) = crate::lights::screen_of(doc, rect, l).filter(|p| avail.expand(12.0).contains(*p)) else { continue };
                let c = crate::widgets::to_color32(l.color);
                let (ring, dim) = if l.enabled { (Color32::WHITE, 1.0) } else { (theme::TEXT_MUTED, 0.5) };
                painter.circle_stroke(p, 8.0, Stroke::new(3.0, Color32::from_black_alpha(140)));
                painter.circle_stroke(p, 8.0, Stroke::new(1.5, ring.gamma_multiply(dim)));
                painter.circle_filled(p, 3.5, c.gamma_multiply(dim));
                if i == sel {
                    painter.circle_stroke(p, 12.0, Stroke::new(1.5, theme::ACCENT));
                    painter.text(
                        p + Vec2::new(16.0, -10.0),
                        egui::Align2::LEFT_BOTTOM,
                        &l.name,
                        egui::FontId::proportional(theme::fs(11.5)),
                        theme::ACCENT,
                    );
                }
            }
        }
        let font = egui::FontId::proportional(theme::fs(13.0));
        if let Some(rec) = &self.recording {
            let at = rect.right_top() + Vec2::new(-12.0, 12.0);
            painter.circle_filled(at + Vec2::new(-6.0, 8.0), 6.0, Color32::from_rgb(230, 60, 50));
            painter.text(
                at + Vec2::new(-18.0, 8.0),
                egui::Align2::RIGHT_CENTER,
                format!("REC {:.1} s", rec.start.elapsed().as_secs_f64()),
                font.clone(),
                Color32::from_rgb(255, 120, 110),
            );
        }
        if flying && self.terrain {
            painter.text(
                rect.left_bottom() + Vec2::new(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                format!(
                    "Fly: W/A/S/D or arrows move, E/Q up and down, Shift faster, drag looks around · {:.2} image heights per second (wheel)",
                    FLY_TERRAIN * self.fly_speed
                ),
                font.clone(),
                theme::ACCENT,
            );
        } else if flying {
            painter.text(
                rect.left_bottom() + Vec2::new(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                format!("Fly: {:.2} zoom steps per second (wheel) · now {:+.2}", self.fly_speed, self.fly_rate),
                font.clone(),
                theme::ACCENT,
            );
            if let Some(p) = self.fly_at.filter(|_| self.fly_rate.abs() > 1e-3) {
                painter.circle_stroke(p, 6.0, Stroke::new(1.5, theme::ACCENT));
            }
        }
        if self.picking_julia {
            painter.text(
                rect.left_top() + Vec2::new(10.0, info_y),
                egui::Align2::LEFT_TOP,
                "Click a point: its Julia set (Esc cancels)",
                egui::FontId::proportional(theme::fs(13.0)),
                theme::ACCENT,
            );
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.picking_julia = false;
            }
        }
        self.hovered = resp.hovered();
        message
    }

    /// Draws the orbit of plane point `at` for the selected layer; returns the line that
    /// describes it.
    fn draw_orbit(&mut self, painter: &egui::Painter, doc: &Document, sel: &Selection, rect: Rect, at: [f64; 2]) -> String {
        let Some(layer) = target(doc, sel) else { return "Orbit: select a layer".into() };
        let key = format!("{:?}|{:?}", layer, doc.view);
        if self.tracer.as_ref().is_none_or(|(k, _)| *k != key) {
            self.tracer = Some((key, rfr_core::render::orbit::Tracer::new(doc, layer)));
        }
        let tracer = match &self.tracer {
            Some((_, Ok(t))) => t,
            Some((_, Err(e))) => return format!("Orbit: {e}"),
            None => return String::new(),
        };
        let t = tracer.trace(at, ORBIT_POINTS);
        if t.solid {
            return format!("Orbit of ({:.6}, {:.6}): a transformation leaves this point transparent", at[0], at[1]);
        }
        let pts: Vec<Pos2> = t.points.iter().map(|p| screen_at(&doc.view, rect, *p)).collect();
        painter.add(egui::Shape::line(pts.clone(), Stroke::new(3.0, Color32::from_black_alpha(120))));
        painter.add(egui::Shape::line(pts.clone(), Stroke::new(1.2, theme::ACCENT.gamma_multiply(0.85))));
        for p in pts.iter().skip(1).take(400) {
            painter.circle_filled(*p, 2.2, Color32::WHITE);
        }
        if let Some(p) = pts.first() {
            painter.circle_stroke(*p, 5.0, Stroke::new(1.5, Color32::WHITE));
        }
        let what = if t.escaped {
            format!("escapes after {} iterations", t.iter)
        } else {
            match t.period {
                Some(p) => format!("stays inside ({} iterations), period {p}", t.iter),
                None => format!("stays inside ({} iterations)", t.iter),
            }
        };
        let shown = if t.points.len() < t.iter as usize + 2 { format!(", first {} points shown", t.points.len()) } else { String::new() };
        format!("Orbit of ({:.6}, {:.6}): {what}{shown}", at[0], at[1])
    }

    /// Draws the Julia inset in `r` (asks for a new image when the seed changed).
    fn draw_inset(&mut self, ui: &Ui, painter: &egui::Painter, doc: &Document, sel: &Selection, r: Rect, hovered: bool) {
        let (Some(layer), Some(seed)) = (target(doc, sel), self.inset_seed) else { return };
        let px = ((r.width() * ui.ctx().pixels_per_point()).round() as u32).clamp(32, INSET_MAX_PX);
        painter.rect_filled(r, 4.0, theme::CANVAS);
        if let Some(tex) = self.inset.update(ui.ctx(), doc, layer, seed, px) {
            painter.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        let stroke = if hovered { Stroke::new(2.0, theme::ACCENT) } else { Stroke::new(1.0, theme::BORDER) };
        painter.rect_stroke(r, 4.0, stroke, egui::StrokeKind::Outside);
        let font = egui::FontId::proportional(theme::fs(11.0));
        let label = match (&self.inset.error, self.inset.shown_seed()) {
            (Some(e), _) => e.clone(),
            (None, Some(s)) if hovered => format!("Click: open the Julia set of ({:.5}, {:.5})", s[0], s[1]),
            (None, Some(s)) => format!("Julia ({:.5}, {:.5})", s[0], s[1]),
            (None, None) => "Julia preview…".into(),
        };
        let at = r.left_top() + Vec2::new(0.0, -4.0);
        painter.text(at + Vec2::new(1.0, 1.0), egui::Align2::LEFT_BOTTOM, &label, font.clone(), Color32::from_black_alpha(200));
        painter.text(at, egui::Align2::LEFT_BOTTOM, &label, font, Color32::WHITE);
    }

    fn update_gpu(&mut self, frame: &eframe::Frame, doc: &Document, size: (u32, u32), fast: bool, prefs: &Prefs) -> Option<egui::TextureId> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(0.1);
        self.last_tick = now;
        if self.cycling {
            self.phase = (self.phase + dt * self.cycle_speed).rem_euclid(1.0);
        }
        let gpu = self.gpu.as_mut()?;
        let generation = rfr_core::formula::library::generation();
        let changed = self.cycling
            || self.preview_phase != self.last_phase
            || self.last.as_ref().is_none_or(|(d, s, f, g)| d != doc || *s != size || *f != fast || *g != generation);
        if changed {
            self.last_phase = self.preview_phase;
            match rfr_core::render::with_background_globals(|| Plan::sized(doc, size.0, size.1)) {
                Ok(mut plan) => {
                    if self.cycling || self.preview_phase != 0.0 {
                        plan.shift_colors(if self.cycling { self.phase } else { 0.0 } + self.preview_phase);
                    }
                    self.precision = Some(plan.precision());
                    self.unperturbed = if plan.precision() == Precision::Beyond {
                        plan.layers()
                            .iter()
                            .filter_map(|lp| {
                                if !lp.transforms.is_empty() {
                                    return Some(format!("{}: has transformations", lp.fractal.id));
                                }
                                rfr_core::formula::perturb::Perturbation::new(&lp.fractal.program, &lp.fractal.values, !lp.julia, lp.seed)
                                    .err()
                                    .map(|e| format!("{}: {e}", lp.fractal.id))
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    gpu.set_plan(&plan);
                    self.plan_error = None;
                }
                Err(e) => self.plan_error = Some(e),
            }
            self.last = Some((doc.clone(), size, fast, generation));
            self.render_size = size;
            self.pass_start = Instant::now();
            self.converged_after = None;
        }
        let max = if self.paused {
            0
        } else if fast {
            1
        } else {
            prefs.preview_samples.max(1)
        };
        gpu.work(if fast { Duration::from_millis(35) } else { Duration::from_millis(25) }, max);
        if !fast && gpu.samples() >= max && self.converged_after.is_none() && max > 0 {
            self.converged_after = Some(self.pass_start.elapsed());
        }
        gpu.set_post(&doc.post);
        gpu.set_lights(doc);
        gpu.display();
        let (view, generation) = (gpu.output_view()?.clone(), gpu.generation());
        let rs = frame.wgpu_render_state()?;
        let mut renderer = rs.renderer.write();
        match self.texture {
            Some((_, g)) if g == generation => {}
            Some((id, _)) => {
                renderer.update_egui_texture_from_wgpu_texture(&rs.device, &view, wgpu::FilterMode::Linear, id);
                self.texture = Some((id, generation));
            }
            None => {
                let id = renderer.register_native_texture(&rs.device, &view, wgpu::FilterMode::Linear);
                self.texture = Some((id, generation));
            }
        }
        self.texture.map(|t| t.0)
    }

    /// More frames are needed (refining, compiling or navigating).
    pub fn busy(&self, prefs: &Prefs) -> bool {
        self.gpu.as_ref().is_some_and(|g| !self.paused && (g.compiling() || g.samples() < prefs.preview_samples.max(1))) || self.navigating()
    }
}

/// The window size in points, or `None` while egui does not know it reliably. `inner_rect` is
/// exact but stays empty on Wayland, which never reports the window position; the raw screen
/// rect is the fallback there. On the first pass, and on each pass in which the zoom factor
/// changed, egui fills the raw screen rect from the previous layout (a 10000 x 10000 point
/// placeholder at start), so those passes report `None`.
fn window_size(ctx: &egui::Context) -> Option<egui::Vec2> {
    let zoom = ctx.zoom_factor();
    let pass = ctx.cumulative_pass_nr();
    // (zoom of the previous pass, zoom of this pass, this pass)
    let previous = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or_insert_with(egui::Id::new("viewport_window_zoom"), || (f32::NAN, zoom, pass));
        if e.2 != pass {
            *e = (e.1, zoom, pass);
        }
        e.0
    });
    if previous != zoom {
        return None;
    }
    ctx.input(|i| i.viewport().inner_rect.or(i.raw.screen_rect).map(|r| r.size()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looking_around_keeps_the_camera_in_place() {
        let cam = rfr_core::doc::Camera { yaw: 30.0, pitch: 40.0, distance: 1.5, fov: 40.0, target: 0.1 };
        let pos = |c: &rfr_core::doc::Camera, t: [f64; 3]| {
            let u = camera_dir(c.yaw, c.pitch);
            [t[0] + c.distance * u[0], t[1] + c.distance * u[1], t[2] + c.distance * u[2]]
        };
        let before = pos(&cam, [0.0, 0.0, cam.target]);
        let (g, h) = look_shift(&cam, -20.0, 15.0);
        let turned = rfr_core::doc::Camera { yaw: -20.0, pitch: 15.0, ..cam.clone() };
        let after = pos(&turned, [g[0], g[1], cam.target + h]);
        for k in 0..3 {
            assert!((before[k] - after[k]).abs() < 1e-12, "{before:?} {after:?}");
        }
        // Forward moves the orbit point the way the camera looks (away from the camera).
        let (g, h) = fly_shift(&cam, [1.0, 0.0, 0.0], 0.5);
        let u = camera_dir(cam.yaw, cam.pitch);
        assert!(g[0] * u[0] + g[1] * u[1] < 0.0 && h == 0.0);
        assert!(((g[0] * g[0] + g[1] * g[1]).sqrt() - 0.5).abs() < 1e-12);
        // Right is the screen's right: a quarter turn clockwise from forward (y down).
        let (r, _) = fly_shift(&cam, [0.0, 1.0, 0.0], 1.0);
        let (f, _) = fly_shift(&cam, [1.0, 0.0, 0.0], 1.0);
        assert!((r[0] + f[1]).abs() < 1e-12 && (r[1] - f[0]).abs() < 1e-12);
    }

    #[test]
    fn terrain_drag_follows_the_camera() {
        let cam = |yaw: f64| rfr_core::doc::Camera { yaw, pitch: 90.0, distance: 1.0, fov: 2.0 * 26.565_05, target: 0.0 };
        // From the bottom edge, looking straight down with s = 1: the plain 2D drag.
        let d = terrain_drag(&cam(0.0), Vec2::new(3.0, 2.0));
        assert!((d - Vec2::new(3.0, 2.0)).length() < 1e-3, "{d:?}");
        // From the right edge (yaw 90°): screen right is the ground's −y (up the image).
        let d = terrain_drag(&cam(90.0), Vec2::new(1.0, 0.0));
        assert!((d - Vec2::new(0.0, -1.0)).length() < 1e-3, "{d:?}");
    }
}
