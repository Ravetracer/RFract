// SPDX-License-Identifier: LGPL-3.0-or-later

//! What a render needs, independent of CPU or GPU: the [`Plan`] (a tree of layers and groups
//! with their formulas, transformations, colorings, merge modes and masks), the sample
//! positions, the coloring math and the compositing. The GPU renderer (rfr-gpu) implements the
//! same functions; keep both in step.

pub mod composite;
pub mod cpu;
pub mod density;
pub mod histogram;
pub mod iterations;
pub mod light;
pub mod object;
pub mod oidn;
pub mod orbit;
pub mod post;
pub mod tiles;

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::doc::{Coloring, Document, InsideMethod, Layer, LayerKind, MaskSource, MergeMode, OutsideMethod, Transfer};
use crate::formula::ast::ProgramKind;
use crate::formula::ir::Program;
use crate::formula::library::library;
use crate::formula::{ParamKind, ParamValue};
use crate::math::complex::C64;

/// A library program with its parameter values in the program's order.
#[derive(Clone, Debug)]
pub struct Prog {
    pub id: String,
    pub program: Arc<Program>,
    pub values: Vec<ParamValue>,
    /// The values of the program's global section when it runs once per image (set by
    /// [`Plan`] for the image size and view).
    pub globals: Option<Arc<crate::formula::cpu::Globals>>,
}

impl Prog {
    /// Resolves library entry `id` of `kind` with the stored parameter values.
    pub fn resolve(id: &str, params: &BTreeMap<String, ParamValue>, kind: ProgramKind) -> Result<Prog, String> {
        let lib = library();
        let entry = lib.get(id).ok_or_else(|| format!("unknown formula '{id}'"))?;
        if entry.kind != kind {
            return Err(format!("'{}' is not a {}", entry.title, kind_name(kind)));
        }
        let program = entry.program_with(params).map_err(|e| format!("'{}' does not compile: {e}", entry.title))?;
        let values = program.params.iter().map(|p| resolve_value(p.kind, &p.default, params.get(&p.name))).collect();
        Ok(Prog { id: id.to_string(), program, values, globals: None })
    }

    /// The program for the CPU, reading its global values (native code for `f64`).
    pub fn compiled<S: crate::math::scalar::Scalar + Send + Sync + 'static>(&self) -> crate::formula::cpu::Compiled<S> {
        crate::formula::cpu::Compiled::new(&self.program, &self.values).native(&self.program, &self.values).with_globals(self.globals.clone())
    }

    /// Runs the program's global section for `env` when it runs once per image (cached: the
    /// same program, values and view give the same values). Inside
    /// [`with_background_globals`] a missing result is computed on another thread; the program
    /// then reads no values until it is done (and [`crate::formula::library::touch`] asks for a
    /// new plan).
    fn run_globals(&mut self, env: &crate::formula::cpu::GlobalEnv) -> Result<(), String> {
        if self.program.global.is_empty() {
            return Ok(());
        }
        // The program's content (an edited formula gives other values), not its allocation:
        // every plan compiles the formula again.
        let code = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            format!("{:?}{:?}", self.program.global, self.program.locals).hash(&mut h);
            h.finish()
        };
        let key = format!("{}|{code:x}|{:?}|{env:?}", self.id, self.values);
        let jobs = global_jobs();
        if let Some(r) = jobs.lock().ok().and_then(|j| j.done.iter().find(|(k, _)| *k == key).map(|(_, r)| r.clone())) {
            self.globals = Some(r?);
            return Ok(());
        }
        if BACKGROUND.with(|b| b.get()) {
            let job = (key.clone(), self.program.clone(), self.values.clone(), *env);
            if let Ok(mut j) = jobs.lock() {
                match j.running.get(&self.id) {
                    // The same computation is running already.
                    Some(k) if *k == key => {
                        j.next.remove(&self.id);
                    }
                    Some(_) => {
                        j.next.insert(self.id.clone(), job);
                    }
                    None => {
                        j.running.insert(self.id.clone(), key);
                        spawn_global_job(self.id.clone(), job);
                    }
                }
            }
            return Ok(());
        }
        let r = crate::formula::cpu::run_global(&self.program, &self.values, env).map(Arc::new).map_err(|e| format!("{}: {e}", self.id));
        if let Ok(mut j) = jobs.lock() {
            j.store(key, r.clone());
        }
        self.globals = Some(r?);
        Ok(())
    }
}

/// A global section to run: cache key, program, values and what it sees.
type GlobalJob = (String, Arc<Program>, Vec<ParamValue>, crate::formula::cpu::GlobalEnv);

/// Results of global sections (the latest few) and the background jobs.
#[derive(Default)]
struct GlobalJobs {
    done: Vec<(String, Result<Arc<crate::formula::cpu::Globals>, String>)>,
    /// Programs (by id) computing on another thread, and the newest request that came in
    /// meanwhile.
    running: std::collections::HashMap<String, String>,
    next: std::collections::HashMap<String, GlobalJob>,
}

impl GlobalJobs {
    fn store(&mut self, key: String, r: Result<Arc<crate::formula::cpu::Globals>, String>) {
        self.done.retain(|(k, _)| *k != key);
        self.done.push((key, r));
        let n = self.done.len();
        if n > 16 {
            self.done.drain(..n - 16);
        }
    }
}

fn global_jobs() -> &'static std::sync::Mutex<GlobalJobs> {
    static JOBS: std::sync::OnceLock<std::sync::Mutex<GlobalJobs>> = std::sync::OnceLock::new();
    JOBS.get_or_init(Default::default)
}

thread_local! {
    static BACKGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn spawn_global_job(id: String, job: GlobalJob) {
    std::thread::spawn(move || {
        let mut job = Some(job);
        while let Some((key, program, values, env)) = job.take() {
            let r = crate::formula::cpu::run_global(&program, &values, &env).map(Arc::new).map_err(|e| format!("{id}: {e}"));
            if let Ok(mut j) = global_jobs().lock() {
                j.store(key, r);
                job = j.next.remove(&id);
                match &job {
                    Some(next) => {
                        j.running.insert(id.clone(), next.0.clone());
                    }
                    None => {
                        j.running.remove(&id);
                    }
                }
            }
            crate::formula::library::touch();
        }
    });
}

/// Builds plans in `f` without waiting for global sections that run once per image: they run
/// on another thread (the preview).
pub fn with_background_globals<T>(f: impl FnOnce() -> T) -> T {
    BACKGROUND.with(|b| b.set(true));
    let r = f();
    BACKGROUND.with(|b| b.set(false));
    r
}

/// Global sections still running on other threads.
pub fn globals_pending() -> usize {
    global_jobs().lock().map_or(0, |j| j.running.len())
}

fn kind_name(k: ProgramKind) -> &'static str {
    match k {
        ProgramKind::Fractal => "fractal formula",
        ProgramKind::Coloring => "coloring formula",
        ProgramKind::Transform => "transformation",
        ProgramKind::Object => "3D formula",
    }
}

/// How a region gets its gradient position.
#[derive(Clone, Debug)]
pub enum ColorMethod {
    Smooth,
    Iterations,
    Distance,
    Solid,
    Magnitude,
    Angle,
    /// A coloring formula: its `#index` and `#solid`.
    Formula(Prog),
}

/// Coloring of one region, resolved for rendering.
#[derive(Clone, Debug)]
pub struct ColorPlan {
    pub method: ColorMethod,
    pub lut: Vec<[f32; 4]>,
    pub transfer: Transfer,
    pub density: f64,
    pub offset: f64,
    /// Linear RGB and alpha.
    pub solid: [f32; 4],
    /// Histogram transfer: the quantiles of the values in the view (see [`histogram`]; empty
    /// leaves the values as they are).
    pub hist: Vec<f32>,
}

impl ColorPlan {
    fn new(method: ColorMethod, c: &Coloring) -> ColorPlan {
        ColorPlan {
            method,
            lut: c.gradient.lut(),
            transfer: c.transfer,
            density: c.density,
            offset: c.offset,
            solid: [c.solid[0], c.solid[1], c.solid[2], c.solid_alpha.clamp(0.0, 1.0)],
            hist: Vec::new(),
        }
    }

    fn outside(m: OutsideMethod, c: &Coloring) -> Result<ColorPlan, String> {
        let method = match m {
            OutsideMethod::Smooth => ColorMethod::Smooth,
            OutsideMethod::Iterations => ColorMethod::Iterations,
            OutsideMethod::Distance => ColorMethod::Distance,
            OutsideMethod::Solid => ColorMethod::Solid,
            OutsideMethod::Formula => ColorMethod::Formula(Prog::resolve(&c.formula, &c.params, ProgramKind::Coloring)?),
        };
        Ok(ColorPlan::new(method, c))
    }

    fn inside(m: InsideMethod, c: &Coloring) -> Result<ColorPlan, String> {
        let method = match m {
            InsideMethod::Solid => ColorMethod::Solid,
            InsideMethod::Magnitude => ColorMethod::Magnitude,
            InsideMethod::Angle => ColorMethod::Angle,
            InsideMethod::Formula => ColorMethod::Formula(Prog::resolve(&c.formula, &c.params, ProgramKind::Coloring)?),
        };
        Ok(ColorPlan::new(method, c))
    }

    /// The gradient position of a coloring value before the offset (lit layers' heights).
    pub fn position(&self, v: f64) -> f64 {
        let t = if self.transfer == Transfer::Histogram { histogram::cdf(&self.hist, v) } else { self.transfer.apply(v) };
        t * self.density
    }

    /// Gradient color (linear RGB, alpha) for a coloring value.
    pub fn color(&self, v: f64) -> [f32; 4] {
        crate::gradient::lut_sample(&self.lut, self.position(v) + self.offset)
    }

    pub fn formula(&self) -> Option<&Prog> {
        match &self.method {
            ColorMethod::Formula(p) => Some(p),
            _ => None,
        }
    }

    pub fn formula_mut(&mut self) -> Option<&mut Prog> {
        match &mut self.method {
            ColorMethod::Formula(p) => Some(p),
            _ => None,
        }
    }

    /// Index of the method in the shader's `switch` (formula methods share one value).
    pub fn method_index(&self) -> u32 {
        match self.method {
            ColorMethod::Iterations => 0,
            ColorMethod::Smooth => 1,
            ColorMethod::Distance => 2,
            ColorMethod::Solid => 3,
            ColorMethod::Magnitude => 4,
            ColorMethod::Angle => 5,
            ColorMethod::Formula(_) => 6,
        }
    }
}

/// Adaptive sampling: pixels take at least this many samples.
pub const ADAPTIVE_MIN_SAMPLES: u32 = 32;

/// Adaptive sampling: whether the statistics `st` (samples, Σ s, Σ s², done) of a pixel
/// say its noise is below `tolerance`: enough samples and a small standard error of s.
pub fn adaptive_settled(st: [f32; 4], tolerance: f32) -> bool {
    let n = st[0];
    if n < ADAPTIVE_MIN_SAMPLES as f32 {
        return false;
    }
    let m = st[1] / n;
    ((st[2] / n - m * m).max(0.0) / n).sqrt() < tolerance
}

/// Adaptive sampling, one sample of a pixel: the running mean of the premultiplied light
/// `mean` takes sample `c` (premultiplied) and the pixel's statistics `st` (samples, Σ s,
/// Σ s², done) take s = √luma(c). The pixel is done (no more samples) once it and its four
/// neighbours (`around`, their statistics) are settled ([`adaptive_settled`]); `tolerance`
/// 0 never stops. The GPU does the same in `composite.wgsl`.
pub fn adaptive_update(mean: &mut [f32; 4], st: &mut [f32; 4], c: [f32; 4], tolerance: f32, around: [[f32; 4]; 4]) {
    let n = st[0] + 1.0;
    for k in 0..4 {
        mean[k] += (c[k] - mean[k]) / n;
    }
    let s = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).max(0.0).sqrt();
    st[0] = n;
    st[1] += s;
    st[2] += s * s;
    if tolerance > 0.0 && adaptive_settled(*st, tolerance) && around.iter().all(|a| a[3] > 0.5 || adaptive_settled(*a, tolerance)) {
        st[3] = 1.0;
    }
}

/// Pixel → plane mapping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewFrame {
    pub width: u32,
    pub height: u32,
    pub center: [f64; 2],
    /// Half the height in plane units (`f64`; 0 below its range, see `radius_fx`).
    pub radius: f64,
    pub radius_fx: crate::math::fx::Fx,
    pub cos: f64,
    pub sin: f64,
}

impl ViewFrame {
    /// The document's view at `width` × `height`.
    pub fn of(doc: &Document, width: u32, height: u32) -> ViewFrame {
        let rot = doc.view.rotation.to_radians();
        ViewFrame {
            width: width.max(1),
            height: height.max(1),
            center: doc.view.center_f64(),
            radius: doc.view.radius.to_f64(),
            radius_fx: doc.view.radius,
            cos: rot.cos(),
            sin: rot.sin(),
        }
    }

    /// Size of one pixel in plane units at any depth.
    pub fn pixel_size_fx(&self) -> crate::math::fx::Fx {
        self.radius_fx * (2.0 / self.height as f64)
    }

    /// The largest offset of a pixel from the center (half the image diagonal), any depth.
    pub fn max_offset_fx(&self) -> crate::math::fx::Fx {
        let aspect = self.width as f64 / self.height as f64;
        self.radius_fx * (1.0 + aspect * aspect).sqrt()
    }

    /// Offset of image position (x, y) from the center in plane units, at any depth.
    pub fn offset_fx(&self, x: f64, y: f64) -> crate::math::fx::Cfx {
        let dx = x - self.width as f64 * 0.5;
        let dy = -(y - self.height as f64 * 0.5);
        let s = self.radius_fx / (self.height as f64 * 0.5);
        let (re, im) = (dx * self.cos - dy * self.sin, dx * self.sin + dy * self.cos);
        crate::math::fx::Cfx::from_fx(s * re, s * im)
    }

    /// Plane coordinate of image position (x, y) (pixels, y down, fractional).
    pub fn plane(&self, x: f64, y: f64) -> C64 {
        let s = self.radius / (self.height as f64 * 0.5);
        let dx = (x - self.width as f64 * 0.5) * s;
        let dy = -(y - self.height as f64 * 0.5) * s;
        C64::new(self.center[0] + dx * self.cos - dy * self.sin, self.center[1] + dx * self.sin + dy * self.cos)
    }
    /// Size of one pixel in plane units.
    pub fn pixel_size(&self) -> f64 {
        2.0 * self.radius / self.height as f64
    }
}

/// One fractal layer (or mask) resolved for rendering.
#[derive(Clone, Debug)]
pub struct LayerPlan {
    pub fractal: Prog,
    pub max_iter: u32,
    pub julia: bool,
    pub seed: [f64; 2],
    pub transforms: Vec<Prog>,
    /// Post-transformations of `z` for the coloring formulas (empty when no region uses a
    /// coloring formula).
    pub post_transforms: Vec<Prog>,
    pub outside: ColorPlan,
    pub inside: ColorPlan,
    /// Density layers: the orbits are counted per pixel instead of colored per pixel.
    pub density: Option<crate::doc::Density>,
    /// Density layers in a window of a poster: the largest counts of the whole image after
    /// every pass (else the window's own).
    pub density_max: Option<std::sync::Arc<Vec<[u32; 3]>>>,
    /// Lit layers: their colors are shaded as a height field (see [`light`]).
    pub light: Option<light::LightPlan>,
    /// 3D object layers: the raymarched shape with its own lighting (see [`object`]).
    pub object: Option<object::ObjectPlan>,
    /// Shortcuts for orbits that stay inside (only when the inside is one solid color, so the
    /// image is the same).
    pub early: EarlyInside,
}

/// Ways to know early that an orbit stays inside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EarlyInside {
    /// Periodicity checking ([`crate::formula::period`]): the loop is a map of z alone.
    pub periodicity: bool,
    /// The classic Mandelbrot set z² + c from 0: points of the main cardioid and the
    /// period-2 bulb are inside without iterating.
    pub bulbs: bool,
}

impl EarlyInside {
    fn new(fractal: &Prog, julia: bool, inside: &ColorPlan) -> EarlyInside {
        if !matches!(inside.method, ColorMethod::Solid) {
            return EarlyInside::default();
        }
        let p = &fractal.program;
        let value = |name: &str| p.param(name).and_then(|i| fractal.values.get(i));
        let bulbs = fractal.id == "rfract:Mandelbrot"
            && !julia
            && value("power") == Some(&ParamValue::Int(2))
            && value("start") == Some(&ParamValue::Complex([0.0, 0.0]))
            && matches!(value("bailout"), Some(ParamValue::Float(b)) if *b >= 4.0);
        EarlyInside { periodicity: crate::formula::period::z_only_state(p), bulbs }
    }
}

/// Periodicity tolerance (plane units) for pixels of `pixel_size`: well below a pixel, but not
/// below what the arithmetic can resolve (`floor`).
pub fn period_tolerance(pixel_size: f64, floor: f64) -> f64 {
    (pixel_size / 65536.0).max(floor)
}

impl LayerPlan {
    /// A coloring formula runs code after every iteration (orbit traps and the like), or
    /// post-transformations follow every iteration: deep zooms cannot skip iterations for it.
    pub fn coloring_loops(&self) -> bool {
        !self.post_transforms.is_empty() || [&self.outside, &self.inside].iter().any(|c| c.formula().is_some_and(|p| !p.program.body.is_empty()))
    }

    /// Deep zooms must run every iteration (no linear steps): for colorings that loop, for
    /// post-transformations and for derivatives.
    pub fn every_iteration(&self) -> bool {
        self.coloring_loops() || self.needs_derivative()
    }

    pub fn new(l: &Layer) -> Result<LayerPlan, String> {
        let fractal = Prog::resolve(&l.formula, &l.params, ProgramKind::Fractal).map_err(|e| format!("{}: {e}", l.name))?;
        let resolve = |list: &[crate::doc::TransformRef]| {
            list.iter()
                .filter(|t| t.enabled)
                .map(|t| Prog::resolve(&t.formula, &t.params, ProgramKind::Transform))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("{}: {e}", l.name))
        };
        let transforms = resolve(&l.transforms)?;
        let outside = ColorPlan::outside(l.outside_method, &l.outside).map_err(|e| format!("{}: {e}", l.name))?;
        let inside = ColorPlan::inside(l.inside_method, &l.inside).map_err(|e| format!("{}: {e}", l.name))?;
        // Post-transformations only change what coloring formulas see.
        let post_transforms = if outside.formula().is_some() || inside.formula().is_some() { resolve(&l.post_transforms)? } else { Vec::new() };
        Ok(LayerPlan {
            max_iter: l.max_iter.max(1),
            julia: l.julia && fractal.program.has_julia,
            seed: l.seed,
            transforms,
            post_transforms,
            outside,
            inside,
            density: (l.kind == LayerKind::Density).then(|| l.density.clone()),
            density_max: None,
            // A layer gets a field when it is lit or has effects (effects only in 2D).
            light: (l.kind == LayerKind::Fractal && (l.light.enabled || l.effects.active())).then(|| {
                let mut p = light::LightPlan::new(&l.light);
                p.shading = l.light.enabled;
                if !l.light.enabled {
                    p.camera = None;
                }
                p.fx = (l.effects.active() && p.camera.is_none()).then(|| light::FxPlan::new(&l.effects));
                p.set_height_range(l.max_iter);
                p
            }),
            object: match l.kind {
                LayerKind::Object => {
                    let mut o = object::ObjectPlan::new(&l.object, &l.light);
                    if l.object.shape == crate::doc::ObjectShape::Formula {
                        let prog = Prog::resolve(&l.object.formula, &l.object.params, ProgramKind::Object).map_err(|e| format!("{}: {e}", l.name))?;
                        o.formula = Some(std::sync::Arc::new(object::ObjectFormula::new(prog)));
                    }
                    Some(o)
                }
                _ => None,
            },
            early: EarlyInside::default(),
            fractal,
        })
        .map(|mut lp| {
            if lp.density.is_none() && lp.object.is_none() {
                lp.early = EarlyInside::new(&lp.fractal, lp.julia, &lp.inside);
            }
            lp
        })
    }

    /// The outside coloring or the lighting needs the orbit's derivative (distance estimation).
    pub fn needs_derivative(&self) -> bool {
        matches!(self.outside.method, ColorMethod::Distance)
            || self
                .light
                .as_ref()
                .is_some_and(|l| (l.shading && l.source == crate::doc::HeightSource::Distance) || l.fx.as_ref().is_some_and(|f| f.neon > 0.0))
    }
}

/// Every layer plan of `nodes` in render order (masks before their layer), mutable.
fn layers_mut(nodes: &mut [Node]) -> Vec<&mut LayerPlan> {
    fn walk<'a>(list: &'a mut [Node], out: &mut Vec<&'a mut LayerPlan>) {
        for n in list {
            match n {
                Node::Layer { layer, mask, .. } => {
                    if let Some(m) = mask {
                        out.push(&mut m.layer);
                    }
                    out.push(layer);
                }
                Node::Group { children, mask, .. } => {
                    if let Some(m) = mask {
                        out.push(&mut m.layer);
                    }
                    walk(children, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(nodes, &mut out);
    out
}

/// 3D objects placed into a terrain's scene (`doc::Placement`): the nearest 3D terrain below
/// each one in render order takes it (one object per terrain, the first above it), and the
/// object's own layer leaves the stack. Objects without a free terrain below render alone.
fn attach_scene_objects(nodes: &mut Vec<Node>) {
    let mut host: Option<usize> = None;
    let mut taken: Vec<usize> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (i, lp) in layers_mut(nodes).iter().enumerate() {
        if lp.light.as_ref().is_some_and(|l| l.camera.is_some()) {
            host = Some(i);
        } else if lp.object.as_ref().is_some_and(|o| o.place.is_some())
            && let Some(hi) = host.filter(|h| !taken.contains(h))
        {
            taken.push(hi);
            pairs.push((hi, i));
        }
    }
    if pairs.is_empty() {
        return;
    }
    let mut scenes: Vec<(usize, light::SceneObject)> = Vec::new();
    {
        let layers = layers_mut(nodes);
        for &(hi, oi) in &pairs {
            let o = &layers[oi];
            let Some(plan) = o.object.clone() else { continue };
            let mut color = o.outside.clone();
            if color.transfer == crate::doc::Transfer::Histogram {
                color.transfer = crate::doc::Transfer::Linear;
            }
            scenes.push((hi, light::SceneObject { plan, color }));
        }
    }
    let placed: Vec<usize> = pairs.iter().map(|p| p.1).collect();
    {
        let mut layers = layers_mut(nodes);
        for (hi, sc) in scenes {
            if let Some(l) = layers[hi].light.as_mut() {
                l.scene = Some(std::sync::Arc::new(sc));
            }
        }
        // Mark the placed objects' layers to leave the stack.
        for &oi in &placed {
            layers[oi].object = None;
            layers[oi].max_iter = 0;
        }
    }
    fn prune(list: &mut Vec<Node>) {
        list.retain_mut(|n| match n {
            Node::Layer { layer, .. } => !(layer.max_iter == 0 && layer.object.is_none() && layer.density.is_none() && layer.light.is_none()),
            Node::Group { children, .. } => {
                prune(children);
                true
            }
        });
    }
    prune(nodes);
}

/// Merge mode and opacity of a layer or group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blend {
    pub mode: MergeMode,
    pub opacity: f32,
}

#[derive(Clone, Debug)]
pub struct MaskPlan {
    pub layer: LayerPlan,
    pub invert: bool,
    pub source: MaskSource,
}

#[derive(Clone, Debug)]
pub enum Node {
    Layer { layer: Box<LayerPlan>, blend: Blend, mask: Option<MaskPlan> },
    Group { children: Vec<Node>, blend: Blend, mask: Option<MaskPlan> },
}

#[derive(Clone, Debug)]
pub struct Plan {
    /// The whole image: every position, length and random stream refers to it.
    pub frame: ViewFrame,
    /// The part of the image the renderers compute (the whole image unless a poster renders
    /// in tiles).
    pub window: Window,
    /// The view center as exact decimal text (reference orbits for deep zooms).
    pub center_text: [String; 2],
    /// Linear RGB and alpha below all layers.
    pub background: [f32; 4],
    /// Adaptive sampling: noise tolerance (0: every pixel takes every sample).
    pub adaptive: f32,
    /// Bottom first.
    pub nodes: Vec<Node>,
}

/// A rectangle of the whole image in pixels: what a render computes. Pixel (x, y) of the
/// render is pixel (x + `x`, y + `y`) of the image, so the pixels of a window are the pixels of
/// the whole image there (same sample positions, same random streams).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Window {
    /// The whole `width` × `height` image.
    pub fn whole(width: u32, height: u32) -> Window {
        Window { x: 0, y: 0, width: width.max(1), height: height.max(1) }
    }

    /// The window `[x, y, width, height]`.
    pub fn of(r: [u32; 4]) -> Window {
        Window { x: r[0], y: r[1], width: r[2].max(1), height: r[3].max(1) }
    }

    /// Number of pixels.
    pub fn pixels(&self) -> usize {
        self.width as usize * self.height as usize
    }
}

/// The document and image size the histogram tables of a plan come from (none: no tables).
type Probe<'a> = Option<(&'a Document, u32, u32)>;

/// The plan of layer `l` with its histogram tables.
fn layer_plan(l: &Layer, probe: Probe) -> Result<LayerPlan, String> {
    let mut lp = LayerPlan::new(l)?;
    if let Some((doc, w, h)) = probe
        && histogram::used(l)
    {
        let t = histogram::tables(doc, l, w, h);
        lp.outside.hist = t.outside.clone();
        lp.inside.hist = t.inside.clone();
    }
    Ok(lp)
}

fn mask_plan(l: &Layer, probe: Probe) -> Result<Option<MaskPlan>, String> {
    match &l.mask {
        Some(m) if m.enabled => {
            Ok(Some(MaskPlan { layer: layer_plan(&m.layer, probe).map_err(|e| format!("mask of {e}"))?, invert: m.invert, source: m.source }))
        }
        _ => Ok(None),
    }
}

fn nodes(list: &[Layer], probe: Probe) -> Result<Vec<Node>, String> {
    let mut out = Vec::new();
    for l in list.iter().filter(|l| l.visible && l.opacity > 0.0) {
        let blend = Blend { mode: l.merge, opacity: l.opacity.clamp(0.0, 1.0) as f32 };
        match l.kind {
            LayerKind::Fractal | LayerKind::Density | LayerKind::Object => {
                out.push(Node::Layer { layer: Box::new(layer_plan(l, probe)?), blend, mask: mask_plan(l, probe)? })
            }
            LayerKind::Group => {
                let children = nodes(&l.children, probe)?;
                if !children.is_empty() {
                    out.push(Node::Group { children, blend, mask: mask_plan(l, probe)? });
                }
            }
        }
    }
    Ok(out)
}

impl Plan {
    /// The render plan of the document at its image size.
    pub fn new(doc: &Document) -> Result<Plan, String> {
        Plan::sized(doc, doc.image.width, doc.image.height)
    }

    pub fn sized(doc: &Document, width: u32, height: u32) -> Result<Plan, String> {
        Plan::build(doc, width, height, Some((doc, width, height)))
    }

    fn build(doc: &Document, width: u32, height: u32, probe: Probe) -> Result<Plan, String> {
        let mut plan = Plan {
            frame: ViewFrame::of(doc, width, height),
            window: Window::whole(width, height),
            center_text: doc.view.center.clone(),
            background: doc.image.background,
            adaptive: 0.0,
            nodes: nodes(&doc.layers, probe)?,
        }
        .with_adaptive(doc.image.adaptive as f32);
        // Lit layers lit by the document's light sources.
        fn walk(list: &mut [Node], doc: &Document, w: u32, h: u32) {
            for n in list {
                let (layer, mask) = match n {
                    Node::Layer { layer, mask, .. } => (Some(layer.as_mut()), mask),
                    Node::Group { children, mask, .. } => {
                        walk(children, doc, w, h);
                        (None, mask)
                    }
                };
                let mask = mask.as_mut().map(|m| &mut m.layer);
                for lp in layer.into_iter().chain(mask) {
                    if let Some(l) = lp.light.as_mut() {
                        l.set_points(doc, w, h);
                    }
                    if let Some(o) = lp.object.as_mut() {
                        let b = o.bound();
                        o.light.set_object_points(doc, w, h, b);
                    }
                }
            }
        }
        let (w, h) = (plan.frame.width, plan.frame.height);
        walk(&mut plan.nodes, doc, w, h);
        attach_scene_objects(&mut plan.nodes);
        // Global sections that run once per image.
        let (center, magn, angle) = (plan.frame.center, plan.magn(), plan.frame.sin.atan2(plan.frame.cos));
        fn each(list: &mut [Node], f: &mut dyn FnMut(&mut LayerPlan) -> Result<(), String>) -> Result<(), String> {
            for n in list {
                match n {
                    Node::Layer { layer, mask, .. } => {
                        if let Some(m) = mask {
                            f(&mut m.layer)?;
                        }
                        f(layer)?;
                    }
                    Node::Group { children, mask, .. } => {
                        if let Some(m) = mask {
                            f(&mut m.layer)?;
                        }
                        each(children, f)?;
                    }
                }
            }
            Ok(())
        }
        each(&mut plan.nodes, &mut |lp| {
            let env =
                crate::formula::cpu::GlobalEnv { width: w, height: h, center, magn, angle, maxit: lp.max_iter, ismand: !lp.julia, seed: lp.seed };
            lp.fractal.run_globals(&env)?;
            for p in lp.transforms.iter_mut().chain(lp.post_transforms.iter_mut()) {
                p.run_globals(&env)?;
            }
            for p in [lp.outside.formula_mut(), lp.inside.formula_mut()].into_iter().flatten() {
                p.run_globals(&env)?;
            }
            Ok(())
        })?;
        Ok(plan)
    }

    /// The plan rendering only `window` (`[x, y, width, height]`, inside the image) of the
    /// image.
    pub fn with_window(mut self, window: [u32; 4]) -> Plan {
        let w = Window::of(window);
        debug_assert!(w.x + w.width <= self.frame.width && w.y + w.height <= self.frame.height, "window outside the image");
        self.window = w;
        self
    }

    /// The plan with the largest density counts of the whole image (per density layer in
    /// `layers()` order, per pass), for windows of a poster.
    pub fn with_density_max(mut self, maxima: &[Vec<[u32; 3]>]) -> Plan {
        fn walk<'a>(list: &'a mut [Node], out: &mut Vec<&'a mut LayerPlan>) {
            for n in list {
                match n {
                    Node::Layer { layer, mask, .. } => {
                        if let Some(m) = mask {
                            out.push(&mut m.layer);
                        }
                        out.push(layer);
                    }
                    Node::Group { children, mask, .. } => {
                        if let Some(m) = mask {
                            out.push(&mut m.layer);
                        }
                        walk(children, out);
                    }
                }
            }
        }
        let mut layers = Vec::new();
        walk(&mut self.nodes, &mut layers);
        for (lp, m) in layers.into_iter().filter(|l| l.density.is_some()).zip(maxima) {
            lp.density_max = Some(std::sync::Arc::new(m.clone()));
        }
        self
    }

    /// The plan with adaptive sampling at noise tolerance `tolerance` (0: off; never with
    /// density layers, whose image restarts while their counts fill).
    pub fn with_adaptive(mut self, tolerance: f32) -> Plan {
        self.adaptive = if self.layers().iter().any(|l| l.density.is_some()) { 0.0 } else { tolerance.max(0.0) };
        self
    }

    /// Every layer of the plan (masks included), in render order.
    pub fn layers(&self) -> Vec<&LayerPlan> {
        fn walk<'a>(list: &'a [Node], out: &mut Vec<&'a LayerPlan>) {
            for n in list {
                match n {
                    Node::Layer { layer, mask, .. } => {
                        if let Some(m) = mask {
                            out.push(&m.layer);
                        }
                        out.push(layer);
                    }
                    Node::Group { children, mask, .. } => {
                        if let Some(m) = mask {
                            out.push(&m.layer);
                        }
                        walk(children, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.nodes, &mut out);
        out
    }

    /// Some layer's coloring needs derivatives.
    pub fn needs_derivative(&self) -> bool {
        self.layers().iter().any(|l| l.needs_derivative())
    }

    /// Arithmetic the view needs: pixels must stay well above the rounding step of the
    /// coordinates (their magnitude, at least 1).
    pub fn precision(&self) -> Precision {
        let f = &self.frame;
        let scale = f.center[0].abs().max(f.center[1].abs()).max(1.0);
        let ratio = (f.pixel_size_fx() / scale).to_f64();
        if ratio > SINGLE_LIMIT {
            Precision::Single
        } else if ratio > DOUBLE_LIMIT {
            Precision::Double
        } else {
            Precision::Beyond
        }
    }

    /// Shifts every layer's gradients by `by` (one is a full turn): color cycling. Masks keep
    /// their colors.
    pub fn shift_colors(&mut self, by: f64) {
        fn walk(nodes: &mut [Node], by: f64) {
            for n in nodes {
                match n {
                    Node::Layer { layer, .. } => {
                        layer.outside.offset += by;
                        layer.inside.offset += by;
                    }
                    Node::Group { children, .. } => walk(children, by),
                }
            }
        }
        walk(&mut self.nodes, by);
    }

    /// Magnification for `#magn` (1.5 / radius).
    pub fn magn(&self) -> f64 {
        1.5 / self.frame.radius
    }
}

/// Pixel size relative to the coordinates below which f32 (24-bit mantissa, about 6e-8 per
/// unit) shows rounding steps: about 16 rounding steps per pixel (measured: identical to the
/// f64 renderer at 16, slight staircases at 1.5).
pub const SINGLE_LIMIT: f64 = 1e-6;
/// The same for double-float (about 48 bits; the pixel offset is added exactly, so about half
/// a rounding step per pixel still renders cleanly).
pub const DOUBLE_LIMIT: f64 = 2e-15;

/// Precision a view needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precision {
    /// f32 is enough.
    Single,
    /// Double precision (GPU double-float, CPU f64).
    Double,
    /// Deeper than double precision reaches (perturbation, a later stage): rendered with
    /// double precision, which shows rounding steps.
    Beyond,
}

/// A stored value of the right kind for a parameter, else the default.
pub fn resolve_value(kind: ParamKind, default: &ParamValue, v: Option<&ParamValue>) -> ParamValue {
    let Some(v) = v else { return default.clone() };
    match (kind, v) {
        (ParamKind::Func, ParamValue::Func(f))
            if crate::formula::ir::Func::by_name(f).is_some() || crate::formula::color::merge_mode(f).is_some() =>
        {
            v.clone()
        }
        (ParamKind::Func, _) => default.clone(),
        (ParamKind::Bool, ParamValue::Bool(_))
        | (ParamKind::Int, ParamValue::Int(_))
        | (ParamKind::Float, ParamValue::Float(_))
        | (ParamKind::Complex, ParamValue::Complex(_))
        | (ParamKind::Color, ParamValue::Color(_)) => v.clone(),
        (ParamKind::Bool, other) => ParamValue::Bool(other.as_f64() != 0.0),
        (ParamKind::Int, other) => ParamValue::Int(other.as_f64().round() as i64),
        (ParamKind::Float, other) => ParamValue::Float(other.as_f64()),
        (ParamKind::Complex, other) => ParamValue::Complex(other.as_complex()),
        (ParamKind::Color, other) => ParamValue::Color(other.as_color()),
        (ParamKind::Class, ParamValue::Class { .. }) | (ParamKind::Image, ParamValue::Image { .. }) => v.clone(),
        (ParamKind::Class | ParamKind::Image, _) => default.clone(),
    }
}

// ---- sample positions (identical on the GPU: u32 arithmetic) ----

/// PCG hash.
pub fn hash(v: u32) -> u32 {
    let state = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

/// R2 sequence steps (plastic number) and the golden ratio, as 32-bit fixed point.
const R2_A: u32 = 0xC13F_A9A9;
const R2_B: u32 = 0x91E1_0DA6;
const GOLDEN: u32 = 0x9E37_79B9;

/// Position of sample `s` inside pixel (x, y), both in 0..1, and the direction angle (0..1 of
/// a turn) of the derivative for distance estimation.
pub fn sample_offset(x: u32, y: u32, s: u32) -> (f64, f64, f64) {
    let a = hash(x ^ hash(y.wrapping_add(0x68E3_1DA4)));
    let b = hash(a);
    let c = hash(b);
    let u = |base: u32, step: u32| base.wrapping_add(s.wrapping_mul(step)) as f64 / 4_294_967_296.0;
    (u(a, R2_A), u(b, R2_B), u(c, GOLDEN))
}

// ---- coloring values ----

/// The orbit data a coloring needs.
#[derive(Clone, Copy, Debug)]
pub struct OrbitResult {
    pub z: C64,
    pub zprev: C64,
    /// `z` two iterations before the end.
    pub zprev2: C64,
    pub iter: u32,
    pub escaped: bool,
    /// |dz/dpixel| along the sample's direction, per pixel (0 without derivatives): the
    /// derivatives are seeded with the pixel size, so deep zooms stay in range.
    pub dz: f64,
}

/// Coloring value of an escaped (or converged) orbit.
pub fn outside_value(method: OutsideMethod, o: &OrbitResult) -> f64 {
    let n = o.iter as f64;
    match method {
        OutsideMethod::Iterations | OutsideMethod::Solid | OutsideMethod::Formula => n,
        OutsideMethod::Smooth => smooth_iter(o),
        OutsideMethod::Distance => {
            let r2 = o.z.norm();
            if r2 > 4.0 && o.dz > 0.0 && o.dz.is_finite() {
                let r = r2.sqrt();
                // Distance in pixels.
                let de = r * r.ln() / o.dz;
                de.max(0.0).ln_1p()
            } else {
                smooth_iter(o)
            }
        }
    }
}

/// Continuous iteration count: divergent orbits by how far beyond the bailout they ended (with
/// the growth rate estimated from the last two radii), convergent ones by their last step.
pub fn smooth_iter(o: &OrbitResult) -> f64 {
    let n = o.iter as f64;
    let r2 = o.z.norm();
    let p2 = o.zprev.norm();
    let v = if r2 > 4.0 && r2 > p2 {
        let lz = 0.5 * r2.ln();
        let lp = 0.5 * p2.ln();
        let p = if lp > 1e-3 { (lz / lp).clamp(1.01, 64.0) } else { 2.0 };
        // The estimate is off by the constant's share; polynomial formulas grow by integer
        // powers, and an exact power keeps neighboring bands seamless.
        let p = if (p - p.round()).abs() < 0.1 { p.round() } else { p };
        n - lz.max(1e-300).ln() / p.ln()
    } else if o.iter >= 2 {
        // Convergent: the step before the last one. The last step is about its square and
        // often below the floating-point resolution; this one is above the threshold.
        let d2 = (o.zprev - o.zprev2).norm().max(1e-30);
        let l = (-0.5 * d2.ln()).max(1e-30);
        n - 1.0 - l.log2()
    } else {
        let d2 = (o.z - o.zprev).norm().max(1e-30);
        let l = (-0.5 * d2.ln()).max(1e-30);
        n - l.log2()
    };
    if v.is_finite() { (v + 2.0).max(0.0) } else { n }
}

/// Coloring value of an orbit that stayed bounded.
pub fn inside_value(method: InsideMethod, o: &OrbitResult) -> f64 {
    match method {
        InsideMethod::Solid | InsideMethod::Formula => 0.0,
        InsideMethod::Magnitude => o.z.cabs(),
        InsideMethod::Angle => o.z.arg() / std::f64::consts::TAU + 0.5,
    }
}

/// The coloring value of a region by its native method (`None` for solid and formula colors).
pub fn native_value(c: &ColorPlan, o: &OrbitResult) -> Option<f64> {
    Some(match &c.method {
        ColorMethod::Solid | ColorMethod::Formula(_) => return None,
        ColorMethod::Smooth => smooth_iter(o),
        ColorMethod::Iterations => o.iter as f64,
        ColorMethod::Distance => outside_value(OutsideMethod::Distance, o),
        ColorMethod::Magnitude => inside_value(InsideMethod::Magnitude, o),
        ColorMethod::Angle => inside_value(InsideMethod::Angle, o),
    })
}

/// Color (linear RGB, straight alpha) of one region by its native method (not Formula).
pub fn shade_native(c: &ColorPlan, o: &OrbitResult) -> [f32; 4] {
    match native_value(c, o) {
        Some(v) => finite(c.color(v)),
        None => c.solid,
    }
}

/// Color of a region colored by a formula's `#index` / `#solid`, or by its `#color`
/// (`direct`, sRGB-encoded RGBA) when it sets one.
pub fn shade_formula(c: &ColorPlan, index: f64, solid: bool, direct: Option<[f64; 4]>) -> [f32; 4] {
    if solid {
        return c.solid;
    }
    match direct {
        Some(k) => {
            let d = |v: f64| composite::srgb_decode(v.clamp(0.0, 1.0) as f32);
            finite([d(k[0]), d(k[1]), d(k[2]), k[3].clamp(0.0, 1.0) as f32])
        }
        None => finite(c.color(index)),
    }
}

fn finite(c: [f32; 4]) -> [f32; 4] {
    if c.iter().all(|v| v.is_finite()) { c } else { [0.0, 0.0, 0.0, 1.0] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_iteration_is_continuous_across_bands() {
        // z -> z² + c: where the escape count changes, the smooth value must not jump.
        let run = |c: C64| {
            let mut z = C64::new(0.0, 0.0);
            let mut zp = z;
            let mut n = 0;
            while n < 1000 && z.norm() <= 1e8 {
                zp = z;
                z = z.sqr() + c;
                n += 1;
            }
            (n, smooth_iter(&OrbitResult { z, zprev: zp, zprev2: zp, iter: n, escaped: true, dz: 0.0 }))
        };
        let mut edges = 0;
        for k in 0..400 {
            let (mut a, mut b) = (0.3 + k as f64 * 1e-4, 0.3 + (k + 1) as f64 * 1e-4);
            let (na, nb) = (run(C64::new(a, 0.6)).0, run(C64::new(b, 0.6)).0);
            if na == nb || na.abs_diff(nb) > 1 {
                continue;
            }
            for _ in 0..60 {
                let m = 0.5 * (a + b);
                if run(C64::new(m, 0.6)).0 == na { a = m } else { b = m }
            }
            let (va, vb) = (run(C64::new(a, 0.6)).1, run(C64::new(b, 0.6)).1);
            assert!((va - vb).abs() < 1e-3, "seam at {a}: {va} vs {vb}");
            edges += 1;
        }
        assert!(edges > 5, "only {edges} band edges tested");
    }

    #[test]
    fn sample_offsets_stay_in_the_pixel() {
        for s in 0..64 {
            let (u, v, w) = sample_offset(17, 4, s);
            assert!((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) && (0.0..1.0).contains(&w));
        }
        assert_ne!(sample_offset(1, 2, 0), sample_offset(2, 1, 0));
    }
}
