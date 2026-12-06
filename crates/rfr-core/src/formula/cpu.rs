// SPDX-License-Identifier: LGPL-3.0-or-later

//! CPU back end: compiles the typed IR into closures over a per-sample [`Frame`]. Generic over
//! the scalar: `f64` for plain renders, [`Dual`](crate::math::scalar::Dual) when the coloring
//! needs the derivative (distance estimation). The GPU shader generator mirrors every rule here.

use crate::math::complex::Cx;
use crate::math::scalar::Scalar;

use super::ast::ParamValue;
use super::ir::*;

/// Per-sample state.
#[derive(Clone, Debug)]
pub struct Frame<S> {
    pub bools: Vec<bool>,
    pub ints: Vec<i64>,
    pub reals: Vec<S>,
    pub cx: Vec<Cx<S>>,
    /// Colors (sRGB-encoded RGBA).
    pub colors: Vec<[f64; 4]>,
    pub pixel: Cx<S>,
    pub c: Cx<S>,
    pub zprev: Cx<S>,
    pub lastsqr: S,
    pub numiter: i64,
    pub maxit: i64,
    pub ismand: bool,
    pub center: Cx<S>,
    pub magn: S,
    /// The fractal's current `z` (read by colorings as `#z`).
    pub zcur: Cx<S>,
    /// Image position of the pixel and image size.
    pub px: i64,
    pub py: i64,
    pub width: i64,
    pub height: i64,
    /// View rotation in radians.
    pub angle: f64,
    /// State of `#random` (the same generator as the GPU's).
    pub rng: RngState,
    /// Periodicity checking (fractals whose loop is a map of z alone, see
    /// [`super::period`]): an orbit that comes back within this distance (per part) of the
    /// `z` saved at the last power-of-two iteration (from 8 on; checked every 8th iteration)
    /// ends as inside at the iteration limit; 0: off.
    pub period: f64,
    /// 3D objects: the point (`#px`, `#py`, `#pz`) and the constant (`#cx`, `#cy`, `#cz`).
    pub p3: [S; 3],
    pub c3: [S; 3],
    /// The values a `global:` section left that runs once per image ([`Program::global`]).
    pub globals: Option<std::sync::Arc<Globals>>,
}

/// The values a `global:` section left (see [`Program::global`]), per global slot (order of
/// [`Program::global_slots`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Globals {
    pub slots: Vec<GlobalValues>,
}

/// The elements of one global slot (one for plain values).
#[derive(Clone, Debug, PartialEq)]
pub enum GlobalValues {
    Bool(Vec<bool>),
    Int(Vec<i64>),
    Real(Vec<f64>),
    Complex(Vec<[f64; 2]>),
    Color(Vec<[f64; 4]>),
}

impl GlobalValues {
    pub fn len(&self) -> usize {
        match self {
            GlobalValues::Bool(v) => v.len(),
            GlobalValues::Int(v) => v.len(),
            GlobalValues::Real(v) => v.len(),
            GlobalValues::Complex(v) => v.len(),
            GlobalValues::Color(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The time of a global section is up (then every loop of it stops).
fn timed_out(deadline: &Option<(std::time::Instant, std::sync::Arc<std::sync::atomic::AtomicBool>)>) -> bool {
    use std::sync::atomic::Ordering;
    let Some((at, flag)) = deadline else { return false };
    if flag.load(Ordering::Relaxed) || std::time::Instant::now() > *at {
        flag.store(true, Ordering::Relaxed);
        return true;
    }
    false
}

/// The longest a `global:` section may run.
pub const GLOBAL_TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// What a `global:` section sees: the image, the view and the iteration limit.
#[derive(Clone, Copy, Debug)]
pub struct GlobalEnv {
    pub width: u32,
    pub height: u32,
    pub center: [f64; 2],
    pub magn: f64,
    pub angle: f64,
    pub maxit: u32,
    pub ismand: bool,
    pub seed: [f64; 2],
}

/// Runs the `global:` section of `prog` once (f64) and keeps the values it leaves.
pub fn run_global(prog: &Program, values: &[ParamValue], env: &GlobalEnv) -> Result<Globals, String> {
    let setup = |f: &mut Frame<f64>| {
        f.width = env.width as i64;
        f.height = env.height as i64;
        f.center = Cx::from_f64(env.center[0], env.center[1]);
        f.magn = env.magn;
        f.angle = env.angle;
        f.maxit = env.maxit as i64;
        f.ismand = env.ismand;
        f.c = Cx::from_f64(env.seed[0], env.seed[1]);
    };
    // Array sizes first (image size, parameters and constants).
    let mut sized = prog.clone();
    sized.global_slots.clear();
    sized.init = Vec::new();
    sized.body = Vec::new();
    sized.fin = Vec::new();
    let mut total = 0usize;
    let mut caps = Vec::new();
    {
        let probe = Compiled::<f64>::new(&sized, values);
        let mut f = probe.frame();
        setup(&mut f);
        let cc = Cc::<f64> {
            prog: &sized,
            layout: &probe.layout,
            values,
            lut: std::sync::Arc::new(Vec::new()),
            global: vec![None; sized.locals.len()],
            loop_limit: MAX_INNER_LOOP,
            deadline: None,
            _s: std::marker::PhantomData,
        };
        for (slot, dims) in &prog.global_arrays {
            let n = dims.iter().map(|d| cc.i(d)(&f).max(1) as usize).fold(1usize, |a, b| a.saturating_mul(b));
            total = total.saturating_add(n);
            if total > GLOBAL_ELEMENTS_MAX {
                return Err(format!("the global arrays need more than {GLOBAL_ELEMENTS_MAX} elements"));
            }
            caps.push((*slot, n));
        }
    }
    for (slot, n) in caps {
        sized.locals[slot].cap = Some(n);
    }
    sized.init = prog.global.clone();
    let timeout = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let run =
        Compiled::<f64>::build(&sized, values, Vec::new(), MAX_GLOBAL_LOOP, Some((std::time::Instant::now() + GLOBAL_TIME_LIMIT, timeout.clone())));
    let mut f = run.frame();
    setup(&mut f);
    f.rng.set(crate::render::hash(0x0061_0BA1));
    run.init.iter().for_each(|st| st(&mut f));
    if timeout.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(format!("the global section ran longer than {} s and was stopped", GLOBAL_TIME_LIMIT.as_secs()));
    }
    let slots = prog
        .global_slots
        .iter()
        .map(|&slot| {
            let (ty, k) = run.layout.slot[slot];
            let n = run.layout.cap[slot];
            match ty {
                Ty::Bool => GlobalValues::Bool(f.bools[k..k + n].to_vec()),
                Ty::Int => GlobalValues::Int(f.ints[k..k + n].to_vec()),
                Ty::Real => GlobalValues::Real(f.reals[k..k + n].to_vec()),
                Ty::Complex => GlobalValues::Complex(f.cx[k..k + n].iter().map(|c| [c.re, c.im]).collect()),
                Ty::Color => GlobalValues::Color(f.colors[k..k + n].to_vec()),
            }
        })
        .collect();
    Ok(Globals { slots })
}

/// Generator state of `#random`; an atomic so frames can be shared with worker threads (each
/// thread uses its own frame).
#[derive(Debug, Default)]
pub struct RngState(pub std::sync::atomic::AtomicU32);

impl Clone for RngState {
    fn clone(&self) -> Self {
        RngState(std::sync::atomic::AtomicU32::new(self.get()))
    }
}

impl RngState {
    pub fn get(&self) -> u32 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn set(&self, v: u32) {
        self.0.store(v, std::sync::atomic::Ordering::Relaxed)
    }
}

/// Mixed into the seed of `srand` (kernel.wgsl `rnd_seed`).
pub const SRAND_TAG: u32 = 0x5EED_0001;

/// One step of the random generator behind `#random`: returns a value in -1..1 (mirrored by
/// `rnd_next` in kernel.wgsl).
pub fn rnd_next(state: &RngState) -> f64 {
    let s = state.get().wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    state.set(s);
    let word = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
    let v = (word >> 22) ^ word;
    (v >> 8) as f64 / 8_388_608.0 - 1.0
}

type BFn<S> = Box<dyn Fn(&Frame<S>) -> bool + Send + Sync>;
type IFn<S> = Box<dyn Fn(&Frame<S>) -> i64 + Send + Sync>;
type RFn<S> = Box<dyn Fn(&Frame<S>) -> S + Send + Sync>;
type CFn<S> = Box<dyn Fn(&Frame<S>) -> Cx<S> + Send + Sync>;
type KFn<S> = Box<dyn Fn(&Frame<S>) -> [f64; 4] + Send + Sync>;
type SFn<S> = Box<dyn Fn(&mut Frame<S>) + Send + Sync>;

enum E<S> {
    B(BFn<S>),
    I(IFn<S>),
    R(RFn<S>),
    C(CFn<S>),
    K(KFn<S>),
}

/// How the program's locals map onto the frame's typed vectors.
#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub(super) slot: Vec<(Ty, usize)>,
    /// Element count per local (1 for scalars).
    pub(super) cap: Vec<usize>,
    counts: [usize; 5],
}

/// Outcome of iterating one sample.
#[derive(Clone, Copy, Debug)]
pub struct Orbit<S> {
    pub z: Cx<S>,
    pub zprev: Cx<S>,
    /// `z` two iterations before the end (convergent smoothing).
    pub zprev2: Cx<S>,
    /// Completed iterations.
    pub iter: u32,
    /// The bailout condition ended the orbit (or a value stopped being finite).
    pub escaped: bool,
}

/// Events of [`Compiled::run_with`].
pub enum Hook<S> {
    /// After the fractal's `init`, with `z`.
    Init(Cx<S>),
    /// After an iteration that continues: iteration count, `z`, `z` before the iteration.
    Iter(u32, Cx<S>, Cx<S>),
}

/// A program with its parameter values and function choices baked in.
pub struct Compiled<S> {
    layout: Layout,
    init: Vec<SFn<S>>,
    body: Vec<SFn<S>>,
    bailout: BFn<S>,
    fin: Vec<SFn<S>>,
    index_slot: Option<usize>,
    solid_slot: Option<usize>,
    /// `#color` when the program assigns it.
    color_slot: Option<usize>,
    /// The values of the program's global section (set on every frame it makes).
    globals: Option<std::sync::Arc<Globals>>,
    /// Native code of the sections (`f64` only, see [`Compiled::native`]).
    jit: Option<super::jit::Code>,
}

/// Real `x^y`: positive bases through exp/log, zero gives zero, negative bases use the real
/// part of the principal complex power.
pub fn real_pow<S: Scalar>(x: S, y: S) -> S {
    if x.v() > 0.0 {
        (y * x.ln()).exp()
    } else if x.v() == 0.0 {
        if y.v() == 0.0 { S::one() } else { S::zero() }
    } else {
        Cx::real(x).pow(Cx::real(y)).re
    }
}

pub fn real_powi<S: Scalar>(x: S, n: i32) -> S {
    let mut r = S::one();
    let mut b = x;
    let mut e = n.unsigned_abs();
    while e > 0 {
        if e & 1 == 1 {
            r = r * b;
        }
        b = b * b;
        e >>= 1;
    }
    if n < 0 { S::one() / r } else { r }
}

/// Real overload of a real-closed library function.
pub fn real_fn<S: Scalar>(f: Func, x: S) -> S {
    match f {
        Func::Abs => x.abs(),
        Func::Sqr => x * x,
        Func::Exp => x.exp(),
        Func::Recip => S::one() / x,
        Func::Conj | Func::Ident => x,
        Func::Round => x.round(),
        Func::Floor => x.floor(),
        Func::Ceil => x.ceil(),
        Func::Trunc => x.trunc(),
        Func::Sin => x.sin(),
        Func::Cos | Func::Cosxx => x.cos(),
        Func::Tan => x.sin() / x.cos(),
        Func::Cotan => x.cos() / x.sin(),
        Func::Atan => x.atan2(S::one()),
        Func::Sinh => x.sinh(),
        Func::Cosh => x.cosh(),
        Func::Tanh => x.sinh() / x.cosh(),
        Func::Cotanh => x.cosh() / x.sinh(),
        Func::Asinh => (x + (x * x + S::one()).sqrt()).ln(),
        Func::Zero => S::zero(),
        other => complex_fn(other, Cx::real(x)).re,
    }
}

/// A unary library function on a complex value; complex → real functions return (value, 0).
pub fn complex_fn<S: Scalar>(f: Func, z: Cx<S>) -> Cx<S> {
    match f {
        Func::Abs => z.abs(),
        Func::Sqr => z.sqr(),
        Func::Sqrt => z.sqrt(),
        Func::Exp => z.exp(),
        Func::Log => z.log(),
        Func::Recip => z.recip(),
        Func::Conj => z.conj(),
        Func::Flip => z.flip(),
        Func::Round => z.round(),
        Func::Floor => z.floor(),
        Func::Ceil => z.ceil(),
        Func::Trunc => z.trunc(),
        Func::Sin => z.sin(),
        Func::Cos => z.cos(),
        Func::Tan => z.tan(),
        Func::Cotan => z.cotan(),
        Func::Asin => z.asin(),
        Func::Acos => z.acos(),
        Func::Atan => z.atan(),
        Func::Sinh => z.sinh(),
        Func::Cosh => z.cosh(),
        Func::Tanh => z.tanh(),
        Func::Cotanh => z.cotanh(),
        Func::Asinh => z.asinh(),
        Func::Acosh => z.acosh(),
        Func::Atanh => z.atanh(),
        Func::Cosxx => z.cosxx(),
        Func::Ident => z,
        Func::Zero => Cx::zero(),
        Func::Real => Cx::real(z.re),
        Func::Imag => Cx::real(z.im),
        Func::Cabs => Cx::real(z.cabs()),
        Func::Noise | Func::Perlin | Func::Voronoi => Cx::real(S::from_f64(noise_fn(f, z.re.v(), z.im.v()))),
        Func::Norm => Cx::real(z.norm()),
        Func::Arg => Cx::real(z.arg()),
        Func::Atan2 | Func::Min | Func::Max => Cx::real(z.re),
    }
}

/// The noise functions of the formula language at (x, y).
pub fn noise_fn(f: Func, x: f64, y: f64) -> f64 {
    match f {
        Func::Perlin => crate::math::noise::perlin(x, y),
        Func::Voronoi => crate::math::noise::voronoi(x, y),
        _ => crate::math::noise::value(x, y),
    }
}

fn fmod<S: Scalar>(a: S, b: S) -> S {
    if b.v() == 0.0 { S::zero() } else { a - b * (a / b).trunc() }
}

/// Parameter values and function choices for one compilation.
pub struct Values<'a> {
    pub params: &'a [ParamValue],
}

struct Cc<'a, S> {
    prog: &'a Program,
    layout: &'a Layout,
    values: &'a [ParamValue],
    /// The coloring's gradient for `gradient(t)` (linear RGB, alpha).
    lut: std::sync::Arc<Vec<[f32; 4]>>,
    /// Global index of each local (values of a global section that ran once), else None.
    global: Vec<Option<usize>>,
    /// Rounds an inner loop may run.
    loop_limit: u32,
    /// Global sections: loops stop when this time is up (the flag tells).
    deadline: Option<(std::time::Instant, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    _s: std::marker::PhantomData<S>,
}

impl<'a, S: Scalar + Send + Sync + 'static> Cc<'a, S> {
    /// A value or element of a global slot (from `Frame::globals`; zero without them).
    fn global_read(&self, slot: usize, idx: Option<&Expr>) -> E<S> {
        let g = self.global[slot].unwrap();
        let i: IFn<S> = match idx {
            Some(e) => self.i(e),
            None => Box::new(|_| 0),
        };
        fn at<T: Copy>(v: &[T], i: i64) -> Option<T> {
            if v.is_empty() { None } else { Some(v[i.clamp(0, v.len() as i64 - 1) as usize]) }
        }
        match self.prog.locals[slot].ty {
            Ty::Bool => E::B(Box::new(move |f| {
                let k = i(f);
                match f.globals.as_ref().and_then(|gl| gl.slots.get(g)) {
                    Some(GlobalValues::Bool(v)) => at(v, k).unwrap_or(false),
                    _ => false,
                }
            })),
            Ty::Int => E::I(Box::new(move |f| {
                let k = i(f);
                match f.globals.as_ref().and_then(|gl| gl.slots.get(g)) {
                    Some(GlobalValues::Int(v)) => at(v, k).unwrap_or(0),
                    _ => 0,
                }
            })),
            Ty::Real => E::R(Box::new(move |f| {
                let k = i(f);
                match f.globals.as_ref().and_then(|gl| gl.slots.get(g)) {
                    Some(GlobalValues::Real(v)) => S::from_f64(at(v, k).unwrap_or(0.0)),
                    _ => S::zero(),
                }
            })),
            Ty::Complex => E::C(Box::new(move |f| {
                let k = i(f);
                match f.globals.as_ref().and_then(|gl| gl.slots.get(g)) {
                    Some(GlobalValues::Complex(v)) => {
                        let c = at(v, k).unwrap_or([0.0; 2]);
                        Cx::from_f64(c[0], c[1])
                    }
                    _ => Cx::zero(),
                }
            })),
            Ty::Color => E::K(Box::new(move |f| {
                let k = i(f);
                match f.globals.as_ref().and_then(|gl| gl.slots.get(g)) {
                    Some(GlobalValues::Color(v)) => at(v, k).unwrap_or([0.0; 4]),
                    _ => [0.0; 4],
                }
            })),
        }
    }

    fn func_choice(&self, i: usize) -> Func {
        match self.values.get(i) {
            Some(ParamValue::Func(name)) => Func::by_name(name),
            _ => None,
        }
        .or_else(|| match &self.prog.params[i].default {
            ParamValue::Func(name) => Func::by_name(name),
            _ => None,
        })
        .unwrap_or(Func::Ident)
    }

    fn value(&self, i: usize) -> ParamValue {
        self.values.get(i).cloned().unwrap_or_else(|| self.prog.params[i].default.clone())
    }

    fn b(&self, e: &Expr) -> BFn<S> {
        match self.expr(e) {
            E::B(f) => f,
            _ => unreachable!("expected bool: {e:?}"),
        }
    }
    fn i(&self, e: &Expr) -> IFn<S> {
        match self.expr(e) {
            E::I(f) => f,
            _ => unreachable!("expected int: {e:?}"),
        }
    }
    fn r(&self, e: &Expr) -> RFn<S> {
        match self.expr(e) {
            E::R(f) => f,
            _ => unreachable!("expected real: {e:?}"),
        }
    }
    fn c(&self, e: &Expr) -> CFn<S> {
        match self.expr(e) {
            E::C(f) => f,
            _ => unreachable!("expected complex: {e:?}"),
        }
    }
    fn k(&self, e: &Expr) -> KFn<S> {
        match self.expr(e) {
            E::K(f) => f,
            _ => unreachable!("expected color: {e:?}"),
        }
    }

    fn color_op(&self, op: ColorOp, a: &[Expr]) -> E<S> {
        use super::color;
        match op {
            ColorOp::Rgba | ColorOp::Hsla => {
                let (x, y, z, w) = (self.r(&a[0]), self.r(&a[1]), self.r(&a[2]), self.r(&a[3]));
                if op == ColorOp::Rgba {
                    E::K(Box::new(move |f| [x(f).v(), y(f).v(), z(f).v(), w(f).v()]))
                } else {
                    E::K(Box::new(move |f| {
                        let [r, g, b] = color::hsl_to_rgb(x(f).v(), y(f).v(), z(f).v());
                        [r, g, b, w(f).v()]
                    }))
                }
            }
            ColorOp::Red | ColorOp::Green | ColorOp::Blue | ColorOp::Alpha => {
                let c = self.k(&a[0]);
                let i = match op {
                    ColorOp::Red => 0,
                    ColorOp::Green => 1,
                    ColorOp::Blue => 2,
                    _ => 3,
                };
                E::R(Box::new(move |f| S::from_f64(c(f)[i])))
            }
            ColorOp::Hue | ColorOp::Sat | ColorOp::Lum => {
                let c = self.k(&a[0]);
                let i = match op {
                    ColorOp::Hue => 0,
                    ColorOp::Sat => 1,
                    _ => 2,
                };
                E::R(Box::new(move |f| S::from_f64(color::rgb_to_hsl(c(f))[i])))
            }
            ColorOp::Blend | ColorOp::Compose => {
                let (x, y, t) = (self.k(&a[0]), self.k(&a[1]), self.r(&a[2]));
                if op == ColorOp::Blend {
                    E::K(Box::new(move |f| color::blend(x(f), y(f), t(f).v())))
                } else {
                    E::K(Box::new(move |f| color::compose(x(f), y(f), t(f).v())))
                }
            }
            ColorOp::Merge(m) => {
                let (x, y) = (self.k(&a[0]), self.k(&a[1]));
                E::K(Box::new(move |f| color::merge(m, x(f), y(f))))
            }
            ColorOp::Gradient => {
                let t = self.r(&a[0]);
                let lut = self.lut.clone();
                E::K(Box::new(move |f| {
                    let t = t(f).v();
                    if lut.is_empty() {
                        let g = t.rem_euclid(1.0);
                        return [g, g, g, 1.0];
                    }
                    let c = crate::gradient::lut_sample(&lut, t);
                    let e = crate::render::composite::srgb_encode;
                    [e(c[0]) as f64, e(c[1]) as f64, e(c[2]) as f64, c[3] as f64]
                }))
            }
            ColorOp::Arith(k) => {
                let (x, y) = (self.k(&a[0]), self.k(&a[1]));
                E::K(Box::new(move |f| {
                    let (p, q) = (x(f), y(f));
                    std::array::from_fn(|i| match k {
                        Arith::Add => p[i] + q[i],
                        Arith::Sub => p[i] - q[i],
                        Arith::Mul => p[i] * q[i],
                        _ => p[i] / q[i],
                    })
                }))
            }
            ColorOp::Splat => {
                let x = self.r(&a[0]);
                E::K(Box::new(move |f| [x(f).v(); 4]))
            }
            ColorOp::ImageColor(p) | ColorOp::ImagePixel(p) | ColorOp::ImageWidth(p) | ColorOp::ImageHeight(p) | ColorOp::ImageEmpty(p) => {
                let img = match self.values.get(p) {
                    Some(ParamValue::Image { path }) => crate::images::get(path),
                    _ => None,
                };
                match op {
                    ColorOp::ImageColor(_) => {
                        let z = self.c(&a[0]);
                        E::K(Box::new(move |f| {
                            let z = z(f);
                            crate::images::color(img.as_deref(), z.re.v(), z.im.v())
                        }))
                    }
                    ColorOp::ImagePixel(_) => {
                        let (x, y) = (self.i(&a[0]), self.i(&a[1]));
                        E::K(Box::new(move |f| crate::images::pixel(img.as_deref(), x(f), y(f))))
                    }
                    ColorOp::ImageEmpty(_) => {
                        let empty = img.is_none();
                        E::B(Box::new(move |_| empty))
                    }
                    _ => {
                        let n = img.map_or(0, |i| i64::from(if op == ColorOp::ImageWidth(p) { i.orig_width } else { i.orig_height }));
                        E::I(Box::new(move |_| n))
                    }
                }
            }
        }
    }

    fn expr(&self, e: &Expr) -> E<S> {
        match &e.kind {
            Kind::Bool(b) => {
                let b = *b;
                E::B(Box::new(move |_| b))
            }
            Kind::Int(i) => {
                let i = *i;
                E::I(Box::new(move |_| i))
            }
            Kind::Real(v) => {
                let v = S::from_f64(*v);
                E::R(Box::new(move |_| v))
            }
            Kind::Complex(a, b) => {
                let (a, b) = (self.r(a), self.r(b));
                E::C(Box::new(move |f| Cx::new(a(f), b(f))))
            }
            Kind::Local(slot) if self.global[*slot].is_some() => self.global_read(*slot, None),
            Kind::Index(slot, idx) if self.global[*slot].is_some() => self.global_read(*slot, Some(idx)),
            Kind::Local(slot) => {
                let (ty, k) = self.layout.slot[*slot];
                match ty {
                    Ty::Bool => E::B(Box::new(move |f| f.bools[k])),
                    Ty::Int => E::I(Box::new(move |f| f.ints[k])),
                    Ty::Real => E::R(Box::new(move |f| f.reals[k])),
                    Ty::Complex => E::C(Box::new(move |f| f.cx[k])),
                    Ty::Color => E::K(Box::new(move |f| f.colors[k])),
                }
            }
            Kind::Index(slot, idx) => {
                let (ty, k) = self.layout.slot[*slot];
                let last = self.layout.cap[*slot] as i64 - 1;
                let i = self.i(idx);
                match ty {
                    Ty::Bool => E::B(Box::new(move |f| f.bools[k + i(f).clamp(0, last) as usize])),
                    Ty::Int => E::I(Box::new(move |f| f.ints[k + i(f).clamp(0, last) as usize])),
                    Ty::Real => E::R(Box::new(move |f| f.reals[k + i(f).clamp(0, last) as usize])),
                    Ty::Complex => E::C(Box::new(move |f| f.cx[k + i(f).clamp(0, last) as usize])),
                    Ty::Color => E::K(Box::new(move |f| f.colors[k + i(f).clamp(0, last) as usize])),
                }
            }
            Kind::Param(i) => {
                let v = self.value(*i);
                match self.prog.params[*i].ty {
                    Ty::Bool => {
                        let b = v.as_f64() != 0.0;
                        E::B(Box::new(move |_| b))
                    }
                    Ty::Int => {
                        let x = v.as_f64() as i64;
                        E::I(Box::new(move |_| x))
                    }
                    Ty::Real => {
                        let x = S::from_f64(v.as_f64());
                        E::R(Box::new(move |_| x))
                    }
                    Ty::Complex => {
                        let c = v.as_complex();
                        let z = Cx::from_f64(c[0], c[1]);
                        E::C(Box::new(move |_| z))
                    }
                    Ty::Color => {
                        let c = v.as_color();
                        E::K(Box::new(move |_| c))
                    }
                }
            }
            Kind::Sys(s) => match s {
                Sys::Pixel => E::C(Box::new(|f| f.pixel)),
                Sys::C => E::C(Box::new(|f| f.c)),
                Sys::ZPrev => E::C(Box::new(|f| f.zprev)),
                Sys::Center => E::C(Box::new(|f| f.center)),
                Sys::LastSqr => E::R(Box::new(|f| f.lastsqr)),
                Sys::Magn => E::R(Box::new(|f| f.magn)),
                Sys::Z => E::C(Box::new(|f| f.zcur)),
                Sys::X => E::I(Box::new(|f| f.px)),
                Sys::Y => E::I(Box::new(|f| f.py)),
                Sys::Width => E::I(Box::new(|f| f.width)),
                Sys::Height => E::I(Box::new(|f| f.height)),
                Sys::ScreenPixel => E::C(Box::new(|f| Cx::from_f64(f.px as f64, f.py as f64))),
                Sys::ScreenMax => E::C(Box::new(|f| Cx::from_f64(f.width as f64, f.height as f64))),
                Sys::Angle => E::R(Box::new(|f| S::from_f64(f.angle))),
                Sys::Random => E::C(Box::new(|f| {
                    let re = rnd_next(&f.rng);
                    let im = rnd_next(&f.rng);
                    Cx::from_f64(re, im)
                })),
                Sys::MaxIt => E::I(Box::new(|f| f.maxit)),
                Sys::NumIter => E::I(Box::new(|f| f.numiter)),
                Sys::IsMand => E::B(Box::new(|f| f.ismand)),
                Sys::P3(a) => {
                    let a = *a as usize;
                    E::R(Box::new(move |f| f.p3[a]))
                }
                Sys::C3(a) => {
                    let a = *a as usize;
                    E::R(Box::new(move |f| f.c3[a]))
                }
            },
            Kind::Conv(inner) => self.conv(inner, e.ty),
            Kind::Neg(a) => match self.expr(a) {
                E::I(a) => E::I(Box::new(move |f| a(f).wrapping_neg())),
                E::R(a) => E::R(Box::new(move |f| -a(f))),
                E::C(a) => E::C(Box::new(move |f| -a(f))),
                E::B(_) | E::K(_) => unreachable!(),
            },
            Kind::Not(a) => {
                let a = self.b(a);
                E::B(Box::new(move |f| !a(f)))
            }
            Kind::Arith(op, a, b) => self.arith(*op, a, b, e.ty),
            Kind::Pow(a, b) => match e.ty {
                Ty::Real => {
                    let (a, b) = (self.r(a), self.r(b));
                    E::R(Box::new(move |f| real_pow(a(f), b(f))))
                }
                _ => {
                    let (a, b) = (self.c(a), self.c(b));
                    E::C(Box::new(move |f| a(f).pow(b(f))))
                }
            },
            Kind::PowI(a, n) => {
                let n = *n;
                match e.ty {
                    Ty::Real => {
                        let a = self.r(a);
                        E::R(Box::new(move |f| real_powi(a(f), n)))
                    }
                    _ => {
                        let a = self.c(a);
                        if n == 2 { E::C(Box::new(move |f| a(f).sqr())) } else { E::C(Box::new(move |f| a(f).powi(n))) }
                    }
                }
            }
            Kind::PowN(a, n) => {
                let n = self.i(n);
                match e.ty {
                    Ty::Real => {
                        let a = self.r(a);
                        E::R(Box::new(move |f| real_powi(a(f), n(f).clamp(-64, 64) as i32)))
                    }
                    _ => {
                        let a = self.c(a);
                        E::C(Box::new(move |f| a(f).powi(n(f).clamp(-64, 64) as i32)))
                    }
                }
            }
            Kind::Cmp(op, a, b) => {
                let op = *op;
                match a.ty {
                    Ty::Int => {
                        let (a, b) = (self.i(a), self.i(b));
                        E::B(Box::new(move |f| cmp_ord(op, a(f).cmp(&b(f)))))
                    }
                    Ty::Real => {
                        let (a, b) = (self.r(a), self.r(b));
                        E::B(Box::new(move |f| cmp_f(op, a(f).v(), b(f).v())))
                    }
                    Ty::Complex => {
                        let (a, b) = (self.c(a), self.c(b));
                        E::B(Box::new(move |f| {
                            let (x, y) = (a(f).v(), b(f).v());
                            let eq = x.re == y.re && x.im == y.im;
                            if op == Cmp::Ne { !eq } else { eq }
                        }))
                    }
                    Ty::Bool | Ty::Color => unreachable!(),
                }
            }
            Kind::And(a, b) => {
                let (a, b) = (self.b(a), self.b(b));
                E::B(Box::new(move |f| a(f) && b(f)))
            }
            Kind::Or(a, b) => {
                let (a, b) = (self.b(a), self.b(b));
                E::B(Box::new(move |f| a(f) || b(f)))
            }
            Kind::Call(func, args) => self.call(*func, args, e.ty),
            Kind::ColorOp(op, args) => self.color_op(*op, args),
            Kind::RandomInt(a) => {
                let a = self.i(a);
                E::I(Box::new(move |f| crate::render::hash(a(f) as u32) as i32 as i64))
            }
            Kind::Srand(a) => {
                let a = self.i(a);
                E::C(Box::new(move |f| {
                    f.rng.set(crate::render::hash(a(f) as u32 ^ SRAND_TAG));
                    let re = rnd_next(&f.rng);
                    let im = rnd_next(&f.rng);
                    Cx::from_f64(re, im)
                }))
            }
            Kind::MergeParam(i, a, b) => {
                let mode = merge_choices(self.prog, self.values).get(*i).copied().flatten().unwrap_or_default();
                let (a, b) = (self.k(a), self.k(b));
                E::K(Box::new(move |f| super::color::merge(mode, a(f), b(f))))
            }
            Kind::Deriv(a, v) => self.expr(&super::deriv::derivative(a, *v, &|i| self.func_choice(i))),
            Kind::CallParam(i, a) => {
                let func = self.func_choice(*i);
                let a = self.c(a);
                E::C(Box::new(move |f| complex_fn(func, a(f))))
            }
        }
    }

    fn conv(&self, inner: &Expr, to: Ty) -> E<S> {
        let from = self.expr(inner);
        match (from, to) {
            (E::B(a), Ty::Int) => E::I(Box::new(move |f| a(f) as i64)),
            (E::B(a), Ty::Real) => E::R(Box::new(move |f| S::from_f64(a(f) as i64 as f64))),
            (E::B(a), Ty::Complex) => E::C(Box::new(move |f| Cx::from_f64(a(f) as i64 as f64, 0.0))),
            (E::I(a), Ty::Bool) => E::B(Box::new(move |f| a(f) != 0)),
            (E::I(a), Ty::Real) => E::R(Box::new(move |f| S::from_f64(a(f) as f64))),
            (E::I(a), Ty::Complex) => E::C(Box::new(move |f| Cx::from_f64(a(f) as f64, 0.0))),
            (E::R(a), Ty::Bool) => E::B(Box::new(move |f| a(f).v() != 0.0)),
            (E::R(a), Ty::Int) => E::I(Box::new(move |f| a(f).v().trunc() as i64)),
            (E::R(a), Ty::Complex) => E::C(Box::new(move |f| Cx::real(a(f)))),
            (E::C(a), Ty::Bool) => E::B(Box::new(move |f| a(f).re.v() != 0.0)),
            (E::C(a), Ty::Int) => E::I(Box::new(move |f| a(f).re.v().trunc() as i64)),
            (E::C(a), Ty::Real) => E::R(Box::new(move |f| a(f).re)),
            (same, _) => same,
        }
    }

    fn arith(&self, op: Arith, a: &Expr, b: &Expr, ty: Ty) -> E<S> {
        match ty {
            Ty::Int => {
                let (a, b) = (self.i(a), self.i(b));
                E::I(match op {
                    Arith::Add => Box::new(move |f| a(f).wrapping_add(b(f))),
                    Arith::Sub => Box::new(move |f| a(f).wrapping_sub(b(f))),
                    Arith::Mul => Box::new(move |f| a(f).wrapping_mul(b(f))),
                    Arith::Div => Box::new(move |f| {
                        let d = b(f);
                        if d == 0 { 0 } else { a(f).wrapping_div(d) }
                    }),
                    Arith::Mod => Box::new(move |f| {
                        let d = b(f);
                        if d == 0 { 0 } else { a(f).wrapping_rem(d) }
                    }),
                })
            }
            Ty::Real => {
                let (a, b) = (self.r(a), self.r(b));
                E::R(match op {
                    Arith::Add => Box::new(move |f| a(f) + b(f)),
                    Arith::Sub => Box::new(move |f| a(f) - b(f)),
                    Arith::Mul => Box::new(move |f| a(f) * b(f)),
                    Arith::Div => Box::new(move |f| a(f) / b(f)),
                    Arith::Mod => Box::new(move |f| fmod(a(f), b(f))),
                })
            }
            _ => {
                let (a, b) = (self.c(a), self.c(b));
                E::C(match op {
                    Arith::Add => Box::new(move |f| a(f) + b(f)),
                    Arith::Sub => Box::new(move |f| a(f) - b(f)),
                    Arith::Mul => Box::new(move |f| a(f) * b(f)),
                    Arith::Div | Arith::Mod => Box::new(move |f| a(f) / b(f)),
                })
            }
        }
    }

    fn call(&self, func: Func, args: &[Expr], ty: Ty) -> E<S> {
        match func {
            Func::Atan2 | Func::Min | Func::Max => {
                let (a, b) = (self.r(&args[0]), self.r(&args[1]));
                E::R(match func {
                    Func::Atan2 => Box::new(move |f| a(f).atan2(b(f))),
                    Func::Min => Box::new(move |f| {
                        let (x, y) = (a(f), b(f));
                        if y.v() < x.v() { y } else { x }
                    }),
                    _ => Box::new(move |f| {
                        let (x, y) = (a(f), b(f));
                        if y.v() > x.v() { y } else { x }
                    }),
                })
            }
            Func::Noise | Func::Perlin | Func::Voronoi => {
                let a = self.c(&args[0]);
                E::R(Box::new(move |f| {
                    let z = a(f);
                    S::from_f64(noise_fn(func, z.re.v(), z.im.v()))
                }))
            }
            Func::Real | Func::Imag | Func::Cabs | Func::Norm | Func::Arg => {
                let a = self.c(&args[0]);
                E::R(match func {
                    Func::Real => Box::new(move |f| a(f).re),
                    Func::Imag => Box::new(move |f| a(f).im),
                    Func::Cabs => Box::new(move |f| a(f).cabs()),
                    Func::Norm => Box::new(move |f| a(f).norm()),
                    _ => Box::new(move |f| a(f).arg()),
                })
            }
            _ if ty == Ty::Real => {
                let a = self.r(&args[0]);
                E::R(Box::new(move |f| real_fn(func, a(f))))
            }
            _ => {
                let a = self.c(&args[0]);
                E::C(Box::new(move |f| complex_fn(func, a(f))))
            }
        }
    }

    fn stmts(&self, list: &[Stmt]) -> Vec<SFn<S>> {
        list.iter().map(|s| self.stmt(s)).collect()
    }

    fn stmt(&self, s: &Stmt) -> SFn<S> {
        match s {
            Stmt::Assign(slot, e) => {
                let (ty, k) = self.layout.slot[*slot];
                match (ty, self.expr(e)) {
                    (Ty::Bool, E::B(v)) => Box::new(move |f| f.bools[k] = v(f)),
                    (Ty::Int, E::I(v)) => Box::new(move |f| f.ints[k] = v(f)),
                    (Ty::Real, E::R(v)) => Box::new(move |f| f.reals[k] = v(f)),
                    (Ty::Complex, E::C(v)) => Box::new(move |f| f.cx[k] = v(f)),
                    (Ty::Color, E::K(v)) => Box::new(move |f| f.colors[k] = v(f)),
                    _ => unreachable!("assignment type mismatch"),
                }
            }
            Stmt::SetIndex(slot, idx, e) => {
                let (ty, k) = self.layout.slot[*slot];
                let last = self.layout.cap[*slot] as i64 - 1;
                let i = self.i(idx);
                match (ty, self.expr(e)) {
                    (Ty::Bool, E::B(v)) => Box::new(move |f| {
                        let j = k + i(f).clamp(0, last) as usize;
                        f.bools[j] = v(f)
                    }),
                    (Ty::Int, E::I(v)) => Box::new(move |f| {
                        let j = k + i(f).clamp(0, last) as usize;
                        f.ints[j] = v(f)
                    }),
                    (Ty::Real, E::R(v)) => Box::new(move |f| {
                        let j = k + i(f).clamp(0, last) as usize;
                        f.reals[j] = v(f)
                    }),
                    (Ty::Complex, E::C(v)) => Box::new(move |f| {
                        let j = k + i(f).clamp(0, last) as usize;
                        f.cx[j] = v(f)
                    }),
                    (Ty::Color, E::K(v)) => Box::new(move |f| {
                        let j = k + i(f).clamp(0, last) as usize;
                        f.colors[j] = v(f)
                    }),
                    _ => unreachable!("assignment type mismatch"),
                }
            }
            Stmt::SetPart { local, re, value } => {
                let (_, k) = self.layout.slot[*local];
                let v = self.r(value);
                if *re { Box::new(move |f| f.cx[k].re = v(f)) } else { Box::new(move |f| f.cx[k].im = v(f)) }
            }
            Stmt::If(arms, els) => {
                let arms: Vec<(BFn<S>, Vec<SFn<S>>)> = arms.iter().map(|(c, b)| (self.b(c), self.stmts(b))).collect();
                let els = self.stmts(els);
                Box::new(move |f| {
                    for (c, b) in &arms {
                        if c(f) {
                            b.iter().for_each(|s| s(f));
                            return;
                        }
                    }
                    els.iter().for_each(|s| s(f));
                })
            }
            Stmt::While(c, body) => {
                let c = self.b(c);
                let body = self.stmts(body);
                let limit = self.loop_limit;
                let deadline = self.deadline.clone();
                Box::new(move |f| {
                    let mut n = 0;
                    while n < limit && c(f) {
                        body.iter().for_each(|s| s(f));
                        n += 1;
                        if n % 4096 == 0 && timed_out(&deadline) {
                            break;
                        }
                    }
                })
            }
            Stmt::Repeat(body, c) => {
                let c = self.b(c);
                let body = self.stmts(body);
                let limit = self.loop_limit;
                let deadline = self.deadline.clone();
                Box::new(move |f| {
                    let mut n = 0;
                    loop {
                        body.iter().for_each(|s| s(f));
                        n += 1;
                        if n >= limit || c(f) || (n % 4096 == 0 && timed_out(&deadline)) {
                            break;
                        }
                    }
                })
            }
        }
    }
}

pub(super) fn cmp_ord(op: Cmp, o: std::cmp::Ordering) -> bool {
    use std::cmp::Ordering::*;
    match op {
        Cmp::Lt => o == Less,
        Cmp::Gt => o == Greater,
        Cmp::Le => o != Greater,
        Cmp::Ge => o != Less,
        Cmp::Eq => o == Equal,
        Cmp::Ne => o != Equal,
    }
}

pub(super) fn cmp_f(op: Cmp, a: f64, b: f64) -> bool {
    match op {
        Cmp::Lt => a < b,
        Cmp::Gt => a > b,
        Cmp::Le => a <= b,
        Cmp::Ge => a >= b,
        Cmp::Eq => a == b,
        Cmp::Ne => a != b,
    }
}

impl<S: Scalar + Send + Sync + 'static> Compiled<S> {
    /// Compiles `prog` with the parameter values `values` (missing ones use the defaults).
    pub fn new(prog: &Program, values: &[ParamValue]) -> Self {
        Self::with_gradient(prog, values, Vec::new())
    }

    /// [`Compiled::new`] for colorings: `lut` is the gradient `gradient(t)` reads.
    pub fn with_gradient(prog: &Program, values: &[ParamValue], lut: Vec<[f32; 4]>) -> Self {
        Self::build(prog, values, lut, MAX_INNER_LOOP, None)
    }

    /// The values of the program's global section that ran once ([`run_global`]): frames made
    /// from now on read them.
    pub fn with_globals(mut self, globals: Option<std::sync::Arc<Globals>>) -> Self {
        self.globals = globals;
        self
    }

    fn build(
        prog: &Program,
        values: &[ParamValue],
        lut: Vec<[f32; 4]>,
        loop_limit: u32,
        deadline: Option<(std::time::Instant, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    ) -> Self {
        let mut counts = [0usize; 5];
        let slot = prog
            .locals
            .iter()
            .map(|l| {
                let k = match l.ty {
                    Ty::Bool => 0,
                    Ty::Int => 1,
                    Ty::Real => 2,
                    Ty::Complex => 3,
                    Ty::Color => 4,
                };
                let n = l.cap.unwrap_or(1);
                counts[k] += n;
                (l.ty, counts[k] - n)
            })
            .collect();
        let cap = prog.locals.iter().map(|l| l.cap.unwrap_or(1)).collect();
        let layout = Layout { slot, cap, counts };
        let mut global = vec![None; prog.locals.len()];
        for (g, &slot) in prog.global_slots.iter().enumerate() {
            global[slot] = Some(g);
        }
        let cc = Cc::<S> { prog, layout: &layout, values, lut: std::sync::Arc::new(lut), global, loop_limit, deadline, _s: std::marker::PhantomData };
        let init = cc.stmts(&prog.init);
        let body = cc.stmts(&prog.body);
        let bailout = cc.b(&prog.bailout);
        let fin = cc.stmts(&prog.fin);
        let color_slot = prog.color_slot.filter(|_| prog.direct);
        Compiled { layout, init, body, bailout, fin, index_slot: prog.index_slot, solid_slot: prog.solid_slot, color_slot, globals: None, jit: None }
    }

    /// Also compiles `prog` (with the same `values`) to native code when `S` is `f64` and
    /// [`super::jit::enabled`]; programs the native code does not cover keep the closures.
    pub fn native(mut self, prog: &Program, values: &[ParamValue]) -> Self {
        if std::any::TypeId::of::<S>() == std::any::TypeId::of::<f64>() && super::jit::enabled() {
            // A failure in the code generator leaves the closures in charge.
            let layout = &self.layout;
            self.jit =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::jit::compile(prog, values, layout, MAX_INNER_LOOP))).ok().flatten();
        }
        self
    }

    /// Whether the sections run as native code.
    pub fn is_native(&self) -> bool {
        self.jit.is_some()
    }

    /// Whether the whole iteration loop runs as native code.
    pub fn has_orbit_code(&self) -> bool {
        self.jit.as_ref().is_some_and(|j| j.has_orbit())
    }

    /// The frame as `f64` frame (only with native code, which exists only for `f64`).
    fn f64_frame(f: &mut Frame<S>) -> &mut Frame<f64> {
        debug_assert_eq!(std::any::TypeId::of::<S>(), std::any::TypeId::of::<f64>());
        // SAFETY: `S` is `f64` whenever there is native code (see `native`).
        unsafe { &mut *(f as *mut Frame<S> as *mut Frame<f64>) }
    }

    fn run_init(&self, f: &mut Frame<S>) {
        match &self.jit {
            Some(j) => j.init(Self::f64_frame(f)),
            None => self.init.iter().for_each(|s| s(f)),
        }
    }

    fn run_body(&self, f: &mut Frame<S>) {
        match &self.jit {
            Some(j) => j.body(Self::f64_frame(f)),
            None => self.body.iter().for_each(|s| s(f)),
        }
    }

    fn run_fin(&self, f: &mut Frame<S>) {
        match &self.jit {
            Some(j) => j.fin(Self::f64_frame(f)),
            None => self.fin.iter().for_each(|s| s(f)),
        }
    }

    fn holds(&self, f: &mut Frame<S>) -> bool {
        match &self.jit {
            Some(j) => j.bailout(Self::f64_frame(f)),
            None => (self.bailout)(f),
        }
    }

    /// A frame for this program (reuse it for many samples; [`Compiled::run`] resets it).
    pub fn frame(&self) -> Frame<S> {
        let c = &self.layout.counts;
        Frame {
            bools: vec![false; c[0]],
            ints: vec![0; c[1]],
            reals: vec![S::zero(); c[2]],
            cx: vec![Cx::zero(); c[3]],
            colors: vec![[0.0; 4]; c[4]],
            pixel: Cx::zero(),
            c: Cx::zero(),
            zprev: Cx::zero(),
            lastsqr: S::zero(),
            numiter: 0,
            maxit: 0,
            ismand: true,
            center: Cx::zero(),
            magn: S::one(),
            zcur: Cx::zero(),
            px: 0,
            py: 0,
            width: 1,
            height: 1,
            angle: 0.0,
            rng: RngState::default(),
            period: 0.0,
            p3: [S::zero(); 3],
            c3: [S::zero(); 3],
            globals: self.globals.clone(),
        }
    }

    fn reset(&self, f: &mut Frame<S>, maxit: u32) {
        f.bools.iter_mut().for_each(|v| *v = false);
        f.ints.iter_mut().for_each(|v| *v = 0);
        f.reals.iter_mut().for_each(|v| *v = S::zero());
        f.cx.iter_mut().for_each(|v| *v = Cx::zero());
        f.colors.iter_mut().for_each(|v| *v = [0.0; 4]);
        f.zprev = Cx::zero();
        f.lastsqr = S::zero();
        f.numiter = 0;
        f.maxit = maxit as i64;
    }

    /// Transformation: runs `global` and `transform` on `pixel`; returns the new pixel and
    /// whether the point is solid (left transparent).
    pub fn transform(&self, f: &mut Frame<S>, pixel: Cx<S>) -> (Cx<S>, bool) {
        self.reset(f, 0);
        let z = self.layout.slot[Z].1;
        f.cx[z] = pixel;
        f.pixel = pixel;
        self.run_init(f);
        self.run_body(f);
        (f.cx[z], self.solid(f))
    }

    /// Coloring: `#color` after [`Compiled::color_final`] when the program sets it (direct
    /// coloring), sRGB-encoded RGBA.
    pub fn direct_color(&self, f: &Frame<S>) -> Option<[f64; 4]> {
        self.color_slot.map(|s| f.colors[self.layout.slot[s].1])
    }

    fn solid(&self, f: &Frame<S>) -> bool {
        self.solid_slot.is_some_and(|s| f.bools[self.layout.slot[s].1])
    }

    /// Coloring: starts a sample (the caller sets `pixel`, `c`, `ismand`, `center`, `magn` and
    /// `zcur` to the fractal's `z` after its `init`).
    pub fn color_init(&self, f: &mut Frame<S>, maxit: u32) {
        self.reset(f, maxit);
        self.run_init(f);
    }

    /// Coloring: one iteration (after every fractal iteration that continues).
    pub fn color_loop(&self, f: &mut Frame<S>, numiter: u32, zprev: Cx<S>) {
        f.numiter = numiter as i64;
        f.zprev = zprev;
        self.run_body(f);
    }

    /// Coloring: the end of the orbit; returns `#index` and `#solid`.
    pub fn color_final(&self, f: &mut Frame<S>, numiter: u32, zprev: Cx<S>) -> (S, bool) {
        f.numiter = numiter as i64;
        f.zprev = zprev;
        self.run_fin(f);
        let index = self.index_slot.map_or(S::zero(), |s| f.reals[self.layout.slot[s].1]);
        (index, self.solid(f))
    }

    /// Writes the real or complex local `slot` (`f64` value).
    fn set_local(&self, f: &mut Frame<S>, slot: usize, v: crate::math::complex::C64) {
        self.set_local_d(f, slot, v, crate::math::complex::C64::new(0.0, 0.0));
    }

    /// Writes the real or complex local `slot` with derivative `d` (kept by dual numbers).
    fn set_local_d(&self, f: &mut Frame<S>, slot: usize, v: crate::math::complex::C64, d: crate::math::complex::C64) {
        let (ty, k) = self.layout.slot[slot];
        match ty {
            Ty::Complex => f.cx[k] = Cx::new(S::with_d(v.re, d.re), S::with_d(v.im, d.im)),
            Ty::Real => f.reals[k] = S::with_d(v.re, d.re),
            _ => {}
        }
    }

    /// The reference orbit of a deep zoom at `center`: the formula's own bailout decides when
    /// it ends.
    pub fn reference_orbit(&self, pert: &super::perturb::Perturbation, center: &[String; 2], bits: usize, maxit: u32) -> super::perturb::RefOrbit {
        let mut f = self.frame();
        self.reset(&mut f, maxit);
        pert.reference(center, bits, maxit, |full| {
            for &s in &pert.state {
                self.set_local(&mut f, s, full[s]);
            }
            let z = f.cx[self.layout.slot[Z].1];
            f.lastsqr = z.norm();
            !z.is_finite() || !(self.bailout)(&f)
        })
    }

    /// [`Compiled::run_with`] by perturbation: the deltas of the sample at offset `dpix` from
    /// the reference iterate; the frame holds the full values for the bailout, the hooks and
    /// `final`. With `dseed` (the derivative of the pixel) the locals also get their
    /// derivatives (dual numbers; no linear steps should be used then).
    pub fn run_perturbed(
        &self,
        f: &mut Frame<S>,
        maxit: u32,
        deep: super::perturb::Deep,
        dpix: crate::math::fx::Cfx,
        dseed: Option<crate::math::fx::Cfx>,
        mut hook: impl FnMut(Hook<S>),
    ) -> Orbit<S> {
        use crate::math::complex::C64;
        let super::perturb::Deep { pert, orbit, bla } = deep;
        self.reset(f, maxit);
        let z = self.layout.slot[Z].1;
        let mut full = vec![C64::new(0.0, 0.0); pert.nlocals];
        let mut st = pert.start_with(orbit, dpix, dseed);
        let mut write = |f: &mut Frame<S>, st: &super::perturb::DeltaState| {
            pert.full(orbit, st, &mut full);
            for &s in &pert.state {
                // Derivatives beyond f64 (far below the pixel scale) stay at the largest value.
                let d = st.deriv.get(s).map_or(C64::new(0.0, 0.0), |d| {
                    let (re, im) = d.to_c64();
                    if re.is_finite() && im.is_finite() { C64::new(re, im) } else { C64::new(1e300, 0.0) }
                });
                self.set_local_d(f, s, full[s], d);
            }
        };
        write(f, &st);
        hook(Hook::Init(f.cx[z]));
        let mut escaped = false;
        let mut iter = 0;
        let mut zprev2 = Cx::zero();
        while iter < maxit {
            zprev2 = f.zprev;
            f.zprev = f.cx[z];
            // Linear steps skip iterations while they are valid (no hooks run for them).
            let skipped = bla.map_or(0, |t| pert.bla_skip(t, &mut st, dpix, maxit - iter));
            if skipped > 0 {
                pert.rebase_if_needed(orbit, &mut st);
                write(f, &st);
                iter += skipped;
                f.numiter = iter as i64;
                f.lastsqr = f.cx[z].norm();
                continue;
            }
            pert.step(orbit, &mut st, dpix);
            write(f, &st);
            iter += 1;
            f.numiter = iter as i64;
            f.lastsqr = f.cx[z].norm();
            if !f.cx[z].is_finite() || !self.holds(f) {
                escaped = true;
                break;
            }
            hook(Hook::Iter(iter, f.cx[z], f.zprev));
        }
        self.run_fin(f);
        Orbit { z: f.cx[z], zprev: f.zprev, zprev2, iter, escaped }
    }

    /// A 3D object program (`ProgramKind::Object`) on the point `f.p3` with the constant
    /// `f.c3` (the caller sets them and `ismand`): `x`, `y`, `z` start at the point, `init`, then
    /// `loop` while the bailout holds, at most `maxit` times, then `final`. Returns the last
    /// point, whether the bailout ended the orbit and the orbit trap (the smallest |p| seen).
    pub fn run_object(&self, f: &mut Frame<S>, maxit: u32) -> ([S; 3], bool, f64) {
        self.reset(f, maxit);
        let slot = |a: usize| self.layout.slot[a].1;
        for a in 0..3 {
            f.reals[slot(a)] = f.p3[a];
        }
        self.init.iter().for_each(|s| s(f));
        let point = |f: &Frame<S>| [f.reals[slot(0)], f.reals[slot(1)], f.reals[slot(2)]];
        let len = |p: [S; 3]| (p[0].v() * p[0].v() + p[1].v() * p[1].v() + p[2].v() * p[2].v()).sqrt();
        let mut trap = len(point(f));
        let mut escaped = false;
        for iter in 1..=maxit {
            self.body.iter().for_each(|s| s(f));
            f.numiter = iter as i64;
            let p = point(f);
            let r = len(p);
            f.lastsqr = S::from_f64(r * r);
            if !r.is_finite() || !(self.bailout)(f) {
                escaped = true;
                break;
            }
            trap = trap.min(r);
        }
        self.fin.iter().for_each(|s| s(f));
        (point(f), escaped, trap)
    }

    /// Iterates one sample. The caller sets `pixel`, `c`, `ismand`, `center` and `magn`.
    pub fn run(&self, f: &mut Frame<S>, maxit: u32) -> Orbit<S> {
        self.run_hooks(f, maxit, |_| {}, false)
    }

    /// [`Compiled::run`] with a hook called after `init` and after every iteration that
    /// continues (coloring formulas run there).
    pub fn run_with(&self, f: &mut Frame<S>, maxit: u32, hook: impl FnMut(Hook<S>)) -> Orbit<S> {
        self.run_hooks(f, maxit, hook, true)
    }

    /// [`Compiled::run_with`] with the hook called after `init` only (faster when nothing
    /// needs the iterations).
    pub fn run_with_init(&self, f: &mut Frame<S>, maxit: u32, hook: impl FnMut(Hook<S>)) -> Orbit<S> {
        self.run_hooks(f, maxit, hook, false)
    }

    /// Native code that runs this fractal (compiled from `prog` and `values`) together with the
    /// loop sections of `colorings` (in the order of the hook) as one loop, see
    /// [`Compiled::run_fused`]. `None` unless `S` is `f64` and all of them have native code.
    pub fn fuse(&self, prog: &Program, values: &[ParamValue], colorings: &[(&Compiled<S>, &Program, &[ParamValue])]) -> Option<super::jit::Fused> {
        if !self.has_orbit_code() || colorings.len() > super::jit::FUSED_MAX || colorings.iter().any(|c| !c.0.is_native()) {
            return None;
        }
        let list: Vec<(&Program, &[ParamValue], &Layout)> = colorings.iter().map(|&(k, p, v)| (p, v, &k.layout)).collect();
        let layout = &self.layout;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::jit::compile_fused((prog, values, layout), &list, MAX_INNER_LOOP)))
            .ok()
            .flatten()
    }

    /// [`Compiled::run_with`] with the hook of a layer without post-transformations: after
    /// `init` every coloring gets `zcur` and runs `color_init`, after every iteration that
    /// continues its `loop` section (`code` from [`Compiled::fuse`] with the same colorings).
    /// The colorings' `zcur`, `numiter` and `zprev` stay as `color_init` left them
    /// (`color_final` sets them).
    pub fn run_fused(&self, code: &super::jit::Fused, f: &mut Frame<S>, maxit: u32, colorings: &mut [(&Compiled<S>, &mut Frame<S>)]) -> Orbit<S> {
        self.reset(f, maxit);
        let z = self.layout.slot[Z].1;
        self.run_init(f);
        let z0 = f.cx[z];
        let mut frames = [std::ptr::null_mut::<Frame<f64>>(); super::jit::FUSED_MAX];
        for (k, (c, fr)) in colorings.iter_mut().enumerate() {
            fr.zcur = z0;
            c.color_init(fr, maxit);
            frames[k] = Self::f64_frame(fr);
        }
        let o = code.run(Self::f64_frame(f), &frames[..colorings.len()], maxit);
        self.run_fin(f);
        Orbit { z: f.cx[z], zprev: f.zprev, zprev2: Cx::from_f64(o.zprev2[0], o.zprev2[1]), iter: o.iter as u32, escaped: o.escaped != 0 }
    }

    /// Whether the program has a `loop` section (colorings: whether they need the iterations).
    pub fn has_loop(&self) -> bool {
        !self.body.is_empty()
    }

    fn run_hooks<H: FnMut(Hook<S>)>(&self, f: &mut Frame<S>, maxit: u32, mut hook: H, every: bool) -> Orbit<S> {
        self.reset(f, maxit);
        let z = self.layout.slot[Z].1;
        self.run_init(f);
        hook(Hook::Init(f.cx[z]));
        if let Some(j) = self.jit.as_ref().filter(|j| j.has_orbit()) {
            extern "C" fn iter_hook<S: Scalar, H: FnMut(Hook<S>)>(data: *mut u8, iter: i64, zr: f64, zi: f64, pr: f64, pi: f64) {
                // SAFETY: `data` is the hook below, borrowed for the call.
                let h = unsafe { &mut *(data as *mut H) };
                h(Hook::Iter(iter as u32, Cx::from_f64(zr, zi), Cx::from_f64(pr, pi)));
            }
            let call: Option<(super::jit::IterHook, *mut u8)> =
                every.then_some((iter_hook::<S, H> as super::jit::IterHook, &mut hook as *mut H as *mut u8));
            let o = j.orbit(Self::f64_frame(f), maxit, call);
            self.run_fin(f);
            return Orbit {
                z: f.cx[z],
                zprev: f.zprev,
                zprev2: Cx::from_f64(o.zprev2[0], o.zprev2[1]),
                iter: o.iter as u32,
                escaped: o.escaped != 0,
            };
        }
        let mut escaped = false;
        let mut iter = 0;
        let mut zprev2 = Cx::zero();
        // Periodicity: checked every 8th iteration against the z saved at the powers of two
        // from 8 on (as kernel.wgsl; checking every iteration costs more than it saves).
        let (mut saved, mut save_at) = (f.cx[z], 8);
        while iter < maxit {
            zprev2 = f.zprev;
            f.zprev = f.cx[z];
            self.run_body(f);
            iter += 1;
            f.numiter = iter as i64;
            f.lastsqr = f.cx[z].norm();
            if !f.cx[z].is_finite() || !self.holds(f) {
                escaped = true;
                break;
            }
            if every {
                hook(Hook::Iter(iter, f.cx[z], f.zprev));
            }
            if f.period > 0.0 && iter & 7 == 0 {
                let zc = f.cx[z];
                if (zc.re.v() - saved.re.v()).abs() < f.period && (zc.im.v() - saved.im.v()).abs() < f.period {
                    iter = maxit;
                    break;
                }
                if iter == save_at {
                    saved = zc;
                    save_at *= 2;
                }
            }
        }
        self.run_fin(f);
        Orbit { z: f.cx[z], zprev: f.zprev, zprev2, iter, escaped }
    }
}

#[cfg(test)]
mod tests {
    use super::super::check::check;
    use super::super::parse::{parse_ufm_entry, split_entries};
    use super::*;
    use crate::math::complex::C64;
    use crate::math::scalar::Dual;

    fn program(src: &str) -> Program {
        check(&parse_ufm_entry(&split_entries(src)[0]).unwrap()).unwrap()
    }

    #[test]
    fn global_sections_with_image_sized_arrays_run_once() {
        let src = "G {\nglobal:\n  int hits[#width, #height]\n  float scale = 10\n  int i = 0\n  while i < #width\n    hits[i, 1] = i * scale\n    i = i + 1\n  endwhile\ninit:\n  z = hits[#x, #y] + flip(length(hits))\nloop:\n  z = z\nbailout:\n  |z| < 0\n}";
        let p = program(src);
        assert!(!p.global.is_empty() && !p.global_slots.is_empty(), "runs once per image");
        let env = GlobalEnv { width: 8, height: 4, center: [0.0; 2], magn: 1.0, angle: 0.0, maxit: 10, ismand: true, seed: [0.0; 2] };
        let g = run_global(&p, &[], &env).unwrap();
        assert!(g.slots.iter().any(|v| v.len() == 32), "{:?}", g.slots.iter().map(|v| v.len()).collect::<Vec<_>>());
        let c = Compiled::<f64>::new(&p, &[]).with_globals(Some(std::sync::Arc::new(g)));
        let mut f = c.frame();
        (f.width, f.height, f.px, f.py) = (8, 4, 3, 1);
        let o = c.run(&mut f, 10);
        assert_eq!((o.z.re, o.z.im), (30.0, 8.0), "hits[3, 1] and the first dimension");
        f.py = 2;
        assert_eq!(c.run(&mut f, 10).z.re, 0.0);
        // Writing a global value elsewhere is refused.
        let bad = "G {\nglobal:\n  int hits[#width, #height]\ninit:\n  hits[0, 0] = 1\n  z = 0\nloop:\n  z = z\nbailout:\n  |z| < 0\n}";
        let e = check(&parse_ufm_entry(&split_entries(bad)[0]).unwrap()).unwrap_err();
        assert!(e.to_string().contains("global section"), "{e}");
    }

    #[test]
    fn mandelbrot_orbits() {
        let p = program("M {\ninit:\n  z = 0\nloop:\n  z = z^2 + #pixel\nbailout:\n  |z| <= 4\n}");
        let c = Compiled::<f64>::new(&p, &[]);
        let mut f = c.frame();
        f.pixel = C64::new(-1.0, 0.0);
        assert!(!c.run(&mut f, 100).escaped, "-1 is inside");
        f.pixel = C64::new(1.0, 1.0);
        let o = c.run(&mut f, 100);
        assert!(o.escaped && o.iter == 2, "{o:?}");
    }

    #[test]
    fn dual_frame_tracks_dz_dc() {
        // After two iterations z = c² + c, so dz/dc = 2c + 1.
        let p = program("M {\ninit:\n  z = 0\nloop:\n  z = z*z + #pixel\nbailout:\n  #numiter < 2\n}");
        let c = Compiled::<Dual>::new(&p, &[]);
        let mut f = c.frame();
        f.pixel = Cx::new(Dual::new(0.3, 1.0), Dual::new(0.2, 0.0));
        let o = c.run(&mut f, 10);
        assert_eq!(o.iter, 2);
        assert!((o.z.re.d - 1.6).abs() < 1e-12 && (o.z.im.d - 0.4).abs() < 1e-12, "{o:?}");
    }

    #[test]
    fn control_flow_and_ints() {
        let p = program(
            "W {\ninit:\n  int n = 0\n  float s = 0\n  while n < 5\n    n = n + 1\n    s = s + n\n  endwhile\n  repeat\n    n = n - 2\n  until n <= 0\n  z = (s, n)\nloop:\nbailout:\n  false\n}",
        );
        let c = Compiled::<f64>::new(&p, &[]);
        let mut f = c.frame();
        let o = c.run(&mut f, 1);
        assert_eq!(o.z, C64::new(15.0, -1.0));
    }
}
