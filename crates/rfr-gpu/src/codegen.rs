// SPDX-License-Identifier: LGPL-3.0-or-later

//! Formula IR → WGSL. Every IR node maps to one expression over the scalar layer (`s_*`) and
//! the complex library (`c_*`, `r_*`) of `cstd.wgsl`, mirroring rfr_core::formula::cpu. Parameter
//! values come from the `P` uniform (editing them never recompiles); only the chosen functions
//! of function parameters and the scalar mode are part of the shader.

use std::fmt::Write;
use std::hash::{Hash, Hasher};

use rfr_core::formula::ir::*;
use rfr_core::formula::perturb::{PE, Perturbation};
use rfr_core::formula::{ParamKind, ParamValue};
use rfr_core::render::{LayerPlan, Prog};

/// Scalar mode of a shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Plain f32.
    Plain,
    /// Dual numbers: derivatives for distance estimation.
    Dual,
    /// Double-float (two f32 per value, about 48 bits): deep views.
    Df64,
    /// Double-float with f32 derivatives: distance estimation in deep views.
    DualDf64,
    /// Perturbation against a reference orbit (deeper than double precision).
    Pert,
}

const SCALAR_F32: &str = include_str!("wgsl/scalar_f32.wgsl");
const SCALAR_DUAL: &str = include_str!("wgsl/scalar_dual.wgsl");
const PERTURB: &str = include_str!("wgsl/perturb.wgsl");
const DENSITY: &str = include_str!("wgsl/density.wgsl");
const LIGHTING: &str = include_str!("wgsl/lighting.wgsl");
const SHADE: &str = include_str!("wgsl/shade.wgsl");
const OBJECT: &str = include_str!("wgsl/object.wgsl");
const OBJECT_MAIN: &str = include_str!("wgsl/object_main.wgsl");
const SCALAR_DUAL3: &str = include_str!("wgsl/scalar_dual3.wgsl");
const SCALAR_DF64: &str = include_str!("wgsl/scalar_df64.wgsl");
const CSTD: &str = include_str!("wgsl/cstd.wgsl");
const KERNEL: &str = include_str!("wgsl/kernel.wgsl");
const BLEND: &str = include_str!("wgsl/blend.wgsl");

/// Parameters the `P` uniform can hold (all programs of a layer together).
pub const MAX_PARAMS: usize = 4096;

struct Gen<'a> {
    prog: &'a Program,
    values: &'a [ParamValue],
    funcs: Vec<Option<Func>>,
    /// Name prefix of this program's locals (`l` fractal, `t0_` transformations, `ko` / `ki`
    /// colorings).
    prefix: String,
    /// Slot of this program's first image parameter in the layer's images (`layer_images`).
    img_base: usize,
    /// Index of this program's first parameter in `P`.
    base: usize,
    /// A coloring of a layer with post-transformations: `#z` and `#zprev` are the
    /// transformed values (`pz`, `pzp`).
    post: bool,
    /// Image slot of the program's global values (a global section that ran once).
    glob_slot: Option<usize>,
}

/// A WGSL float literal that fits f32 (WGSL rejects literals outside its range).
fn lit(v: f64) -> String {
    let v = if v.is_nan() { 0.0 } else { v.clamp(-3.4e38, 3.4e38) };
    let v = if v != 0.0 && v.abs() < 1e-37 { 0.0 } else { v };
    let s = format!("{v:e}");
    // "1e0" → "1e0" is valid WGSL; make sure there is a mantissa digit before the exponent.
    if s.contains('e') || s.contains('.') { s } else { format!("{s}.0") }
}

/// Name of a unary library function in cstd.wgsl.
fn fname(f: Func) -> &'static str {
    f.name()
}

impl Gen<'_> {
    /// Global index of local `i` when the program's global section ran once.
    fn global_of(&self, i: usize) -> Option<usize> {
        self.glob_slot.and_then(|_| self.prog.global_slots.iter().position(|&s| s == i))
    }

    /// Element `idx` of global local `i` (kernel.wgsl `g_*`).
    fn global_read(&self, i: usize, idx: &str) -> String {
        let (slot, g) = (self.glob_slot.unwrap_or(0), self.global_of(i).unwrap_or(0));
        match self.prog.locals[i].ty {
            Ty::Bool => format!("g_bool({slot}u, {g}u, {idx})"),
            Ty::Int => format!("g_int({slot}u, {g}u, {idx})"),
            Ty::Real => format!("s_c(g_real({slot}u, {g}u, {idx}))"),
            Ty::Complex => format!("c_f(g_cx({slot}u, {g}u, {idx}).x, g_cx({slot}u, {g}u, {idx}).y)"),
            Ty::Color => format!("g_color({slot}u, {g}u, {idx})"),
        }
    }

    fn expr(&self, e: &Expr) -> String {
        match &e.kind {
            Kind::Bool(b) => b.to_string(),
            Kind::Int(i) => format!("i32({})", (*i).clamp(i32::MIN as i64, i32::MAX as i64)),
            Kind::Real(v) => {
                // High and low part, so double-float shaders keep the full value.
                let hi = *v as f32;
                let lo = if hi.is_finite() { (*v - hi as f64) as f32 } else { 0.0 };
                format!("s_cc({}, {})", lit(hi as f64), lit(lo as f64))
            }
            Kind::Complex(a, b) => format!("Cx({}, {})", self.expr(a), self.expr(b)),
            Kind::Local(i) if self.global_of(*i).is_some() => self.global_read(*i, "0"),
            Kind::Index(i, idx) if self.global_of(*i).is_some() => self.global_read(*i, &self.expr(idx)),
            Kind::Local(i) => format!("{}{i}", self.prefix),
            Kind::Index(i, idx) => {
                let cap = self.prog.locals[*i].cap.unwrap_or(1);
                format!("{}{i}[clamp({}, 0, {})]", self.prefix, self.expr(idx), cap - 1)
            }
            Kind::Param(i) => {
                let k = self.base + i;
                match self.prog.params[*i].ty {
                    Ty::Bool => format!("(P.p[{k}].x != 0.0)"),
                    Ty::Int => format!("i32(P.p[{k}].x)"),
                    // High parts in x, y and low parts in z, w: double-float shaders keep the
                    // full value.
                    Ty::Real => format!("s_cc(P.p[{k}].x, P.p[{k}].z)"),
                    Ty::Complex => format!("Cx(s_cc(P.p[{k}].x, P.p[{k}].z), s_cc(P.p[{k}].y, P.p[{k}].w))"),
                    Ty::Color => format!("P.p[{k}]"),
                }
            }
            Kind::Sys(s) => match s {
                Sys::Pixel => "pixel".into(),
                Sys::C => "cval".into(),
                Sys::ZPrev => if self.post { "pzp" } else { "zprev" }.into(),
                Sys::LastSqr => "lastsqr".into(),
                Sys::MaxIt => "i32(maxit)".into(),
                Sys::NumIter => "numiter".into(),
                Sys::IsMand => "ismand".into(),
                Sys::Center => "center".into(),
                Sys::Magn => "magn".into(),
                Sys::Z => if self.post { "pz" } else { "l0" }.into(),
                // Screen values are of the whole image (a window renders part of it).
                Sys::X => "xf".into(),
                Sys::Y => "yf".into(),
                Sys::Width => "U.win.z".into(),
                Sys::Height => "U.win.w".into(),
                Sys::ScreenPixel => "c_f(f32(xf), f32(yf))".into(),
                Sys::ScreenMax => "c_f(f32(U.win.z), f32(U.win.w))".into(),
                Sys::Angle => "s_c(atan2(U.rot.y, U.rot.x))".into(),
                // WGSL evaluates arguments left to right, like the CPU's two draws.
                Sys::Random => format!("c_f(rnd_step(&rng_{p}), rnd_step(&rng_{p}))", p = self.prefix),
                // 3D formulas (object_kernel's o_formula).
                Sys::P3(a) => format!("o_p[{a}]"),
                Sys::C3(a) => format!("o_c[{a}]"),
            },
            Kind::Conv(inner) => self.conv(inner, e.ty),
            Kind::Neg(a) => match e.ty {
                Ty::Int => format!("(-{})", self.expr(a)),
                Ty::Real => format!("s_neg({})", self.expr(a)),
                _ => format!("c_neg({})", self.expr(a)),
            },
            Kind::Not(a) => format!("(!{})", self.expr(a)),
            Kind::Arith(op, a, b) => {
                let (a, b) = (self.expr(a), self.expr(b));
                match (e.ty, op) {
                    (Ty::Int, Arith::Add) => format!("({a} + {b})"),
                    (Ty::Int, Arith::Sub) => format!("({a} - {b})"),
                    (Ty::Int, Arith::Mul) => format!("({a} * {b})"),
                    (Ty::Int, Arith::Div) => format!("i_div({a}, {b})"),
                    (Ty::Int, Arith::Mod) => format!("i_mod({a}, {b})"),
                    (Ty::Real, Arith::Add) => format!("s_add({a}, {b})"),
                    (Ty::Real, Arith::Sub) => format!("s_sub({a}, {b})"),
                    (Ty::Real, Arith::Mul) => format!("s_mul({a}, {b})"),
                    (Ty::Real, Arith::Div) => format!("s_div({a}, {b})"),
                    (Ty::Real, Arith::Mod) => format!("s_fmod({a}, {b})"),
                    (_, Arith::Add) => format!("c_add({a}, {b})"),
                    (_, Arith::Sub) => format!("c_sub({a}, {b})"),
                    (_, Arith::Mul) => format!("c_mul({a}, {b})"),
                    (_, Arith::Div | Arith::Mod) => format!("c_div({a}, {b})"),
                }
            }
            Kind::Pow(a, b) => match e.ty {
                Ty::Real => format!("s_rpow({}, {})", self.expr(a), self.expr(b)),
                _ => format!("c_pow({}, {})", self.expr(a), self.expr(b)),
            },
            Kind::PowI(a, n) => match (e.ty, n) {
                (Ty::Real, _) => format!("s_powi({}, {n})", self.expr(a)),
                (_, 2) => format!("c_sqr({})", self.expr(a)),
                _ => format!("c_powi({}, {n})", self.expr(a)),
            },
            Kind::PowN(a, n) => match e.ty {
                Ty::Real => format!("s_powi({}, clamp({}, -64, 64))", self.expr(a), self.expr(n)),
                _ => format!("c_powi({}, clamp({}, -64, 64))", self.expr(a), self.expr(n)),
            },
            Kind::Cmp(op, a, b) => {
                let o = match op {
                    Cmp::Lt => "<",
                    Cmp::Gt => ">",
                    Cmp::Le => "<=",
                    Cmp::Ge => ">=",
                    Cmp::Eq => "==",
                    Cmp::Ne => "!=",
                };
                match a.ty {
                    Ty::Int => format!("({} {o} {})", self.expr(a), self.expr(b)),
                    Ty::Real => format!("(s_v({}) {o} s_v({}))", self.expr(a), self.expr(b)),
                    _ if *op == Cmp::Ne => format!("(!c_eq({}, {}))", self.expr(a), self.expr(b)),
                    _ => format!("c_eq({}, {})", self.expr(a), self.expr(b)),
                }
            }
            Kind::And(a, b) => format!("({} && {})", self.expr(a), self.expr(b)),
            Kind::Or(a, b) => format!("({} || {})", self.expr(a), self.expr(b)),
            Kind::Call(f, args) => self.call(*f, args, e.ty),
            Kind::ColorOp(op, a) => self.color_op(*op, a),
            Kind::RandomInt(a) => format!("bitcast<i32>(hash(bitcast<u32>({})))", self.expr(a)),
            // Arguments run left to right: the seed first, then the second step.
            Kind::Srand(a) => format!("c_f(rnd_seed(&rng_{p}, bitcast<u32>({})), rnd_step(&rng_{p}))", self.expr(a), p = self.prefix),
            Kind::MergeParam(i, a, b) => {
                let mode = merge_choices(self.prog, self.values).get(*i).copied().flatten().unwrap_or_default();
                format!("k_merge({}u, {}, {})", mode.index(), self.expr(a), self.expr(b))
            }
            Kind::Deriv(a, v) => {
                let funcs = |i: usize| self.funcs.get(i).copied().flatten().unwrap_or(Func::Ident);
                self.expr(&rfr_core::formula::deriv::derivative(a, *v, &funcs))
            }
            Kind::CallParam(i, a) => {
                let f = self.funcs.get(*i).copied().flatten().unwrap_or(Func::Ident);
                self.complex_call(f, &self.expr(a))
            }
        }
    }

    /// The layer's image slot of image parameter `p` of this program.
    fn img_slot(&self, p: usize) -> usize {
        self.img_base + self.prog.params[..p].iter().filter(|q| q.kind == ParamKind::Image).count()
    }

    fn color_op(&self, op: ColorOp, a: &[Expr]) -> String {
        let r = |i: usize| format!("s_v({})", self.expr(&a[i]));
        let k = |i: usize| self.expr(&a[i]);
        match op {
            ColorOp::Rgba => format!("vec4<f32>({}, {}, {}, {})", r(0), r(1), r(2), r(3)),
            ColorOp::Hsla => format!("k_hsla({}, {}, {}, {})", r(0), r(1), r(2), r(3)),
            ColorOp::Red => format!("s_c(({}).x)", k(0)),
            ColorOp::Green => format!("s_c(({}).y)", k(0)),
            ColorOp::Blue => format!("s_c(({}).z)", k(0)),
            ColorOp::Alpha => format!("s_c(({}).w)", k(0)),
            ColorOp::Hue => format!("s_c(k_hsl({}).x)", k(0)),
            ColorOp::Sat => format!("s_c(k_hsl({}).y)", k(0)),
            ColorOp::Lum => format!("s_c(k_hsl({}).z)", k(0)),
            ColorOp::Blend => format!("mix({}, {}, {})", k(0), k(1), r(2)),
            ColorOp::Compose => format!("k_compose({}, {}, {})", k(0), k(1), r(2)),
            ColorOp::Merge(m) => format!("k_merge({}u, {}, {})", m.index(), k(0), k(1)),
            ColorOp::Arith(op) => {
                let o = match op {
                    Arith::Add => "+",
                    Arith::Sub => "-",
                    Arith::Mul => "*",
                    _ => "/",
                };
                format!("({} {o} {})", k(0), k(1))
            }
            ColorOp::Splat => format!("vec4<f32>({})", r(0)),
            ColorOp::ImageColor(p) => format!("k_image_color({}u, {})", self.img_slot(p), k(0)),
            ColorOp::ImagePixel(p) => format!("k_image_pixel({}u, {}, {})", self.img_slot(p), k(0), k(1)),
            ColorOp::ImageWidth(p) => format!("k_image_size({}u).x", self.img_slot(p)),
            ColorOp::ImageHeight(p) => format!("k_image_size({}u).y", self.img_slot(p)),
            ColorOp::ImageEmpty(p) => format!("(images[{}u * 4u] == 0u)", self.img_slot(p)),
            ColorOp::Gradient => {
                let base = match self.prefix.as_str() {
                    "ko" => "0u",
                    "ki" => "LUT_SIZE",
                    _ => "0xffffffffu",
                };
                format!("k_gradient({base}, {})", r(0))
            }
        }
    }

    /// A unary function on a complex value, complex result (real-valued functions promoted).
    fn complex_call(&self, f: Func, a: &str) -> String {
        match f {
            Func::Real => format!("c_real(({a}).re)"),
            Func::Imag => format!("c_real(({a}).im)"),
            Func::Cabs => format!("c_real(c_cabs({a}))"),
            Func::Norm => format!("c_real(c_norm({a}))"),
            Func::Arg => format!("c_real(c_arg({a}))"),
            Func::Noise | Func::Perlin | Func::Voronoi => format!("c_real(c_{}({a}))", fname(f)),
            Func::Atan2 | Func::Min | Func::Max => format!("c_real(({a}).re)"),
            f => format!("c_{}({a})", fname(f)),
        }
    }

    fn call(&self, f: Func, args: &[Expr], ty: Ty) -> String {
        match f {
            Func::Atan2 => format!("s_atan2({}, {})", self.expr(&args[0]), self.expr(&args[1])),
            Func::Min => format!("s_min({}, {})", self.expr(&args[0]), self.expr(&args[1])),
            Func::Max => format!("s_max({}, {})", self.expr(&args[0]), self.expr(&args[1])),
            Func::Real => format!("({}).re", self.expr(&args[0])),
            Func::Imag => format!("({}).im", self.expr(&args[0])),
            Func::Cabs => format!("c_cabs({})", self.expr(&args[0])),
            Func::Norm => format!("c_norm({})", self.expr(&args[0])),
            Func::Arg => format!("c_arg({})", self.expr(&args[0])),
            Func::Noise | Func::Perlin | Func::Voronoi => format!("c_{}({})", fname(f), self.expr(&args[0])),
            _ if ty == Ty::Real => {
                let a = self.expr(&args[0]);
                match f {
                    Func::Conj | Func::Ident => format!("r_ident({a})"),
                    Func::Cosxx => format!("r_cos({a})"),
                    f if f.real_closed() => format!("r_{}({a})", fname(f)),
                    f => format!("c_{}(c_real({a})).re", fname(f)),
                }
            }
            _ => self.complex_call(f, &self.expr(&args[0])),
        }
    }

    fn conv(&self, inner: &Expr, to: Ty) -> String {
        let a = self.expr(inner);
        match (inner.ty, to) {
            (Ty::Bool, Ty::Int) => format!("select(0, 1, {a})"),
            (Ty::Bool, Ty::Real) => format!("s_c(select(0.0, 1.0, {a}))"),
            (Ty::Bool, Ty::Complex) => format!("c_f(select(0.0, 1.0, {a}), 0.0)"),
            (Ty::Int, Ty::Bool) => format!("({a} != 0)"),
            (Ty::Int, Ty::Real) => format!("s_c(f32({a}))"),
            (Ty::Int, Ty::Complex) => format!("c_f(f32({a}), 0.0)"),
            (Ty::Real, Ty::Bool) => format!("(s_v({a}) != 0.0)"),
            (Ty::Real, Ty::Int) => format!("i32(trunc(s_v({a})))"),
            (Ty::Real, Ty::Complex) => format!("c_real({a})"),
            (Ty::Complex, Ty::Bool) => format!("(s_v(({a}).re) != 0.0)"),
            (Ty::Complex, Ty::Int) => format!("i32(trunc(s_v(({a}).re)))"),
            (Ty::Complex, Ty::Real) => format!("({a}).re"),
            _ => a,
        }
    }

    fn stmts(&self, list: &[Stmt], out: &mut String, depth: usize, counter: &mut usize) {
        let pad = "    ".repeat(depth);
        for s in list {
            match s {
                Stmt::Assign(i, e) => {
                    let _ = writeln!(out, "{pad}{}{i} = {};", self.prefix, self.expr(e));
                }
                Stmt::SetIndex(i, idx, e) => {
                    let cap = self.prog.locals[*i].cap.unwrap_or(1);
                    let _ = writeln!(out, "{pad}{}{i}[clamp({}, 0, {})] = {};", self.prefix, self.expr(idx), cap - 1, self.expr(e));
                }
                Stmt::SetPart { local, re, value } => {
                    let _ = writeln!(out, "{pad}{}{local}.{} = {};", self.prefix, if *re { "re" } else { "im" }, self.expr(value));
                }
                Stmt::If(arms, els) => {
                    for (k, (c, b)) in arms.iter().enumerate() {
                        let kw = if k == 0 { "if" } else { "} else if" };
                        let _ = writeln!(out, "{pad}{kw} {} {{", self.expr(c));
                        self.stmts(b, out, depth + 1, counter);
                    }
                    if !els.is_empty() {
                        let _ = writeln!(out, "{pad}}} else {{");
                        self.stmts(els, out, depth + 1, counter);
                    }
                    let _ = writeln!(out, "{pad}}}");
                }
                Stmt::While(c, body) => {
                    *counter += 1;
                    let n = *counter;
                    let _ = writeln!(
                        out,
                        "{pad}for (var w{n}{p} = 0u; w{n}{p} < {MAX_INNER_LOOP}u && {}; w{n}{p} = w{n}{p} + 1u) {{",
                        self.expr(c),
                        p = self.prefix
                    );
                    self.stmts(body, out, depth + 1, counter);
                    let _ = writeln!(out, "{pad}}}");
                }
                Stmt::Repeat(body, c) => {
                    *counter += 1;
                    let n = *counter;
                    let p = &self.prefix;
                    let _ = writeln!(out, "{pad}var r{n}{p} = 0u;");
                    let _ = writeln!(out, "{pad}loop {{");
                    self.stmts(body, out, depth + 1, counter);
                    let _ = writeln!(out, "{pad}    r{n}{p} = r{n}{p} + 1u;");
                    let _ = writeln!(out, "{pad}    if r{n}{p} >= {MAX_INNER_LOOP}u || {} {{ break; }}", self.expr(c));
                    let _ = writeln!(out, "{pad}}}");
                }
            }
        }
    }
}

fn wgsl_ty(t: Ty) -> &'static str {
    match t {
        Ty::Bool => "bool",
        Ty::Int => "i32",
        Ty::Real => "S",
        Ty::Complex => "Cx",
        Ty::Color => "vec4<f32>",
    }
}

fn zero(t: Ty) -> &'static str {
    match t {
        Ty::Bool => "false",
        Ty::Int => "0",
        Ty::Real => "s_c(0.0)",
        Ty::Complex => "c_f(0.0, 0.0)",
        Ty::Color => "vec4<f32>(0.0)",
    }
}

/// The functions chosen for the program's function parameters.
pub fn func_choices(prog: &Program, values: &[ParamValue]) -> Vec<Option<Func>> {
    prog.params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if p.ty != Ty::Complex || p.kind != rfr_core::formula::ParamKind::Func {
                return None;
            }
            let name = match values.get(i) {
                Some(ParamValue::Func(f)) => Some(f.clone()),
                _ => None,
            }
            .or(match &p.default {
                ParamValue::Func(f) => Some(f.clone()),
                _ => None,
            });
            Some(name.and_then(|n| Func::by_name(&n)).unwrap_or(Func::Ident))
        })
        .collect()
}

/// The programs of a layer in the order their parameters fill `P`: fractal, transformations,
/// outside coloring, inside coloring, post-transformations; a 3D object's formula alone.
pub fn param_programs(lp: &LayerPlan) -> Vec<&Prog> {
    if let Some(fo) = lp.object.as_ref().and_then(|o| o.formula.as_ref()) {
        return vec![&fo.prog];
    }
    let mut v = vec![&lp.fractal];
    v.extend(lp.transforms.iter());
    v.extend(lp.outside.formula());
    v.extend(lp.inside.formula());
    v.extend(lp.post_transforms.iter());
    // A terrain's scene object with a 3D formula: its parameters after the layer's.
    v.extend(lp.light.as_ref().and_then(|l| l.scene.as_ref()).and_then(|s| s.plan.formula.as_ref()).map(|f| &f.prog));
    v
}

/// Where the parameters and image slots of a layer's 3D formula start (`param_programs`: the
/// last program).
fn formula_bases(lp: &LayerPlan) -> (usize, usize) {
    let progs = param_programs(lp);
    let before = &progs[..progs.len().saturating_sub(1)];
    let params = before.iter().map(|p| p.program.params.len()).sum();
    let images = before.iter().map(|p| p.program.params.iter().filter(|q| q.kind == ParamKind::Image).count()).sum();
    (params, images)
}

/// A chain of transformations on `pixel`: each one runs only when the ones before left the
/// point alive (`tsolid`); `depth` is the indentation of the chain.
fn transform_chain(gens: &[Gen], depth: usize, counter: &mut usize) -> String {
    let mut tr = String::new();
    for (k, g) in gens.iter().enumerate() {
        let d = depth + k;
        let pad = "    ".repeat(d);
        if k > 0 {
            let _ = writeln!(tr, "{}if !tsolid {{", "    ".repeat(d - 1));
        }
        locals(g, &mut tr, &pad, Some("pixel"));
        g.stmts(&g.prog.init, &mut tr, d, counter);
        g.stmts(&g.prog.body, &mut tr, d, counter);
        let solid = g.prog.solid_slot.map_or("false".to_string(), |s| format!("{}{s}", g.prefix));
        let _ = writeln!(tr, "{pad}if {solid} {{ tsolid = true; }} else {{ pixel = {}0; }}", g.prefix);
    }
    for k in (1..gens.len()).rev() {
        let _ = writeln!(tr, "{}}}", "    ".repeat(depth + k - 1));
    }
    tr
}

/// Programs of a layer whose global section ran once, with their image slots: after the
/// image parameters and the environment image of a lit layer (`renderer::pack_globals`).
pub fn global_slots(lp: &LayerPlan) -> Vec<(&Prog, usize)> {
    let env = lp.light.as_ref().or(lp.object.as_ref().map(|o| &o.light)).is_some_and(|l| l.environment.is_some());
    let first = layer_images(lp).len() + usize::from(env);
    param_programs(lp).into_iter().filter(|p| !p.program.global.is_empty()).enumerate().map(|(k, p)| (p, first + k)).collect()
}

/// The image parameter values of a layer in slot order (programs as in `param_programs`).
pub fn layer_images(lp: &LayerPlan) -> Vec<&ParamValue> {
    param_programs(lp)
        .into_iter()
        .flat_map(|prog| prog.program.params.iter().zip(&prog.values).filter(|(p, _)| p.kind == ParamKind::Image).map(|(_, v)| v))
        .collect()
}

/// Parameter values of a layer as `P` entries: colors as RGBA, other values as the high parts
/// of (re, im) followed by their low parts.
pub fn param_values(lp: &LayerPlan) -> Vec<[f32; 4]> {
    let mut p = vec![[0.0f32; 4]; MAX_PARAMS];
    let mut k = 0;
    for prog in param_programs(lp) {
        for v in &prog.values {
            if k < MAX_PARAMS {
                p[k] = match v {
                    ParamValue::Color(c) => c.map(|x| x as f32),
                    v => {
                        let c = v.as_complex();
                        let (x, y) = (c[0] as f32, c[1] as f32);
                        let lo = |v: f64, h: f32| if h.is_finite() { (v - h as f64) as f32 } else { 0.0 };
                        [x, y, lo(c[0], x), lo(c[1], y)]
                    }
                };
            }
            k += 1;
        }
    }
    p
}

fn locals(g: &Gen, out: &mut String, pad: &str, first: Option<&str>) {
    for (i, l) in g.prog.locals.iter().enumerate() {
        if let Some(cap) = l.cap {
            // Function-scope variables start zeroed.
            let _ = writeln!(out, "{pad}var {}{i}: array<{}, {cap}>;", g.prefix, wgsl_ty(l.ty));
            continue;
        }
        let init = if i == 0
            && let Some(f) = first
        {
            f.to_string()
        } else {
            zero(l.ty).to_string()
        };
        let _ = writeln!(out, "{pad}var {}{i}: {} = {init};", g.prefix, wgsl_ty(l.ty));
    }
}

/// The fractal of a layer lowered for perturbation (`None`: it cannot be perturbed).
pub fn perturbation(lp: &LayerPlan) -> Option<Perturbation> {
    if !lp.transforms.is_empty() {
        return None;
    }
    Perturbation::new(&lp.fractal.program, &lp.fractal.values, !lp.julia, lp.seed).ok()
}

/// WGSL for perturbation expressions: reference values (`vec2<f32>`) and deltas (`Cf`) in
/// temporaries (rfr_core::formula::perturb::Perturbation::eval_delta, step for step).
struct PertGen {
    out: String,
    n: usize,
    pad: &'static str,
    /// Derivatives (distance estimation): `pdd<i>` per local, `pdseed` for the pixel.
    deriv: bool,
}

impl PertGen {
    fn tmp(&mut self, r: String, d: String) -> (String, String) {
        self.n += 1;
        let k = self.n;
        let _ = writeln!(self.out, "{}let q{k}r = {r};", self.pad);
        let _ = writeln!(self.out, "{}let q{k}d = {d};", self.pad);
        (format!("q{k}r"), format!("q{k}d"))
    }

    fn expr(&mut self, e: &PE) -> (String, String) {
        match e {
            PE::Const(c) => (format!("vec2<f32>({}, {})", lit(c.re), lit(c.im)), "CF0".into()),
            PE::Local(i) => (format!("pr{i}"), format!("pd{i}")),
            PE::Pixel => ("pcen".into(), "dpix".into()),
            PE::Add(a, b) => {
                let ((ra, da), (rb, db)) = (self.expr(a), self.expr(b));
                self.tmp(format!("{ra} + {rb}"), format!("cf_add({da}, {db})"))
            }
            PE::Sub(a, b) => {
                let ((ra, da), (rb, db)) = (self.expr(a), self.expr(b));
                self.tmp(format!("{ra} - {rb}"), format!("cf_sub({da}, {db})"))
            }
            PE::Mul(a, b) => {
                let ((ra, da), (rb, db)) = (self.expr(a), self.expr(b));
                self.tmp(
                    format!("v2_mul({ra}, {rb})"),
                    format!("cf_add(cf_add(cf_mul(cf_v2({ra}), {db}), cf_mul({da}, cf_v2({rb}))), cf_mul({da}, {db}))"),
                )
            }
            PE::Div(a, b) => {
                let ((ra, da), (rb, db)) = (self.expr(a), self.expr(b));
                self.tmp(
                    format!("v2_div({ra}, {rb})"),
                    format!("cf_div(cf_sub(cf_mul({da}, cf_v2({rb})), cf_mul(cf_v2({ra}), {db})), cf_mul(cf_v2({rb}), cf_add(cf_v2({rb}), {db})))"),
                )
            }
            PE::Neg(a) => {
                let (r, d) = self.expr(a);
                self.tmp(format!("-{r}"), format!("cf_neg({d})"))
            }
            PE::PowI(a, n) => {
                let (r, d) = self.expr(a);
                let (mut pr, mut pd) = (r.clone(), d.clone());
                for _ in 1..*n {
                    let next_d = format!("cf_add(cf_add(cf_mul(cf_v2({pr}), {d}), cf_mul({pd}, cf_v2({r}))), cf_mul({pd}, {d}))");
                    (pr, pd) = self.tmp(format!("v2_mul({pr}, {r})"), next_d);
                }
                (pr, pd)
            }
            PE::Conj(a) => {
                let (r, d) = self.expr(a);
                self.tmp(format!("vec2<f32>({r}.x, -{r}.y)"), format!("cf_conj({d})"))
            }
            PE::Abs(a) => {
                let (r, d) = self.expr(a);
                self.tmp(format!("abs({r})"), format!("cf_absd({r}, {d})"))
            }
            PE::Re(a) => {
                let (r, d) = self.expr(a);
                self.tmp(format!("vec2<f32>({r}.x, 0.0)"), format!("cf_re({d})"))
            }
            PE::Im(a) => {
                let (r, d) = self.expr(a);
                self.tmp(format!("vec2<f32>({r}.y, 0.0)"), format!("cf_im({d})"))
            }
            PE::Flip(a) => {
                let (r, d) = self.expr(a);
                self.tmp(format!("{r}.yx"), format!("cf_flip({d})"))
            }
            PE::MakeC(a, b) => {
                let ((ra, da), (rb, db)) = (self.expr(a), self.expr(b));
                self.tmp(format!("vec2<f32>({ra}.x, {rb}.x)"), format!("cf_makec(cf_re({da}), cf_re({db}))"))
            }
        }
    }

    fn ftmp(&mut self, r: String, d: String) -> (String, String) {
        self.n += 1;
        let k = self.n;
        let _ = writeln!(self.out, "{}let q{k}r = {r};", self.pad);
        let _ = writeln!(self.out, "{}let q{k}f = {d};", self.pad);
        (format!("q{k}r"), format!("q{k}f"))
    }

    /// [`PertGen::expr`] with the delta in plain f32 (`fd<i>`, `dpixf`): rule for rule, for
    /// steps whose deltas lie well inside the f32 range.
    fn fexpr(&mut self, e: &PE) -> (String, String) {
        let mul = |ra: &str, da: &str, rb: &str, db: &str| format!("v2_mul({ra}, {db}) + v2_mul({da}, {rb}) + v2_mul({da}, {db})");
        match e {
            PE::Const(c) => (format!("vec2<f32>({}, {})", lit(c.re), lit(c.im)), "vec2<f32>(0.0)".into()),
            PE::Local(i) => (format!("pr{i}"), format!("fd{i}")),
            PE::Pixel => ("pcen".into(), "dpixf".into()),
            PE::Add(a, b) => {
                let ((ra, da), (rb, db)) = (self.fexpr(a), self.fexpr(b));
                self.ftmp(format!("{ra} + {rb}"), format!("{da} + {db}"))
            }
            PE::Sub(a, b) => {
                let ((ra, da), (rb, db)) = (self.fexpr(a), self.fexpr(b));
                self.ftmp(format!("{ra} - {rb}"), format!("{da} - {db}"))
            }
            PE::Mul(a, b) => {
                let ((ra, da), (rb, db)) = (self.fexpr(a), self.fexpr(b));
                self.ftmp(format!("v2_mul({ra}, {rb})"), mul(&ra, &da, &rb, &db))
            }
            PE::Div(a, b) => {
                let ((ra, da), (rb, db)) = (self.fexpr(a), self.fexpr(b));
                self.ftmp(format!("v2_div({ra}, {rb})"), format!("v2_div(v2_mul({da}, {rb}) - v2_mul({ra}, {db}), v2_mul({rb}, {rb} + {db}))"))
            }
            PE::Neg(a) => {
                let (r, d) = self.fexpr(a);
                self.ftmp(format!("-{r}"), format!("-{d}"))
            }
            PE::PowI(a, n) => {
                let (r, d) = self.fexpr(a);
                let (mut pr, mut pd) = (r.clone(), d.clone());
                for _ in 1..*n {
                    let next = mul(&pr, &pd, &r, &d);
                    (pr, pd) = self.ftmp(format!("v2_mul({pr}, {r})"), next);
                }
                (pr, pd)
            }
            PE::Conj(a) => {
                let (r, d) = self.fexpr(a);
                self.ftmp(format!("vec2<f32>({r}.x, -{r}.y)"), format!("vec2<f32>({d}.x, -{d}.y)"))
            }
            PE::Abs(a) => {
                let (r, d) = self.fexpr(a);
                self.ftmp(format!("abs({r})"), format!("f_absd({r}, {d})"))
            }
            PE::Re(a) => {
                let (r, d) = self.fexpr(a);
                self.ftmp(format!("vec2<f32>({r}.x, 0.0)"), format!("vec2<f32>({d}.x, 0.0)"))
            }
            PE::Im(a) => {
                let (r, d) = self.fexpr(a);
                self.ftmp(format!("vec2<f32>({r}.y, 0.0)"), format!("vec2<f32>({d}.y, 0.0)"))
            }
            PE::Flip(a) => {
                let (r, d) = self.fexpr(a);
                self.ftmp(format!("{r}.yx"), format!("{d}.yx"))
            }
            PE::MakeC(a, b) => {
                let ((ra, da), (rb, db)) = (self.fexpr(a), self.fexpr(b));
                self.ftmp(format!("vec2<f32>({ra}.x, {rb}.x)"), format!("vec2<f32>({da}.x, {db}.x)"))
            }
        }
    }

    /// [`PertGen::assign`] in plain f32 (no derivatives).
    fn fassign(&mut self, list: &[(usize, PE)]) {
        for (i, e) in list {
            let (r, d) = self.fexpr(e);
            let _ = writeln!(self.out, "{}pr{i} = {r};", self.pad);
            let _ = writeln!(self.out, "{}fd{i} = {d};", self.pad);
        }
    }

    fn dtmp(&mut self, f: String, d: String) -> (String, String) {
        self.n += 1;
        let k = self.n;
        let _ = writeln!(self.out, "{}let w{k}f = {f};", self.pad);
        let _ = writeln!(self.out, "{}let w{k}d = {d};", self.pad);
        (format!("w{k}f"), format!("w{k}d"))
    }

    /// Forward-mode derivative of an expression: its full value (`vec2<f32>`) and derivative
    /// (`Cf`) (rfr_core Perturbation::eval_deriv, rule for rule).
    fn dexpr(&mut self, e: &PE) -> (String, String) {
        match e {
            PE::Const(c) => (format!("vec2<f32>({}, {})", lit(c.re), lit(c.im)), "CF0".into()),
            PE::Local(i) => (format!("(pr{i} + cf_f(pd{i}))"), format!("pdd{i}")),
            PE::Pixel => ("(pcen + cf_f(dpix))".into(), "pdseed".into()),
            PE::Add(a, b) => {
                let ((fa, da), (fb, db)) = (self.dexpr(a), self.dexpr(b));
                self.dtmp(format!("{fa} + {fb}"), format!("cf_add({da}, {db})"))
            }
            PE::Sub(a, b) => {
                let ((fa, da), (fb, db)) = (self.dexpr(a), self.dexpr(b));
                self.dtmp(format!("{fa} - {fb}"), format!("cf_sub({da}, {db})"))
            }
            PE::Mul(a, b) => {
                let ((fa, da), (fb, db)) = (self.dexpr(a), self.dexpr(b));
                self.dtmp(format!("v2_mul({fa}, {fb})"), format!("cf_add(cf_mul({da}, cf_v2({fb})), cf_mul(cf_v2({fa}), {db}))"))
            }
            PE::Div(a, b) => {
                let ((fa, da), (fb, db)) = (self.dexpr(a), self.dexpr(b));
                let (q, _) = self.dtmp(format!("v2_div({fa}, {fb})"), "CF0".into());
                self.dtmp(q.clone(), format!("cf_div(cf_sub({da}, cf_mul(cf_v2({q}), {db})), cf_v2({fb}))"))
            }
            PE::Neg(a) => {
                let (f, d) = self.dexpr(a);
                self.dtmp(format!("-{f}"), format!("cf_neg({d})"))
            }
            PE::PowI(a, n) => {
                let (f, d) = self.dexpr(a);
                let (p, _) = self.dtmp(format!("v2_powi({f}, {}u)", n - 1), "CF0".into());
                self.dtmp(format!("v2_mul({p}, {f})"), format!("cf_mul(cf_v2({p} * {}), {d})", lit(*n as f64)))
            }
            PE::Conj(a) => {
                let (f, d) = self.dexpr(a);
                self.dtmp(format!("vec2<f32>({f}.x, -{f}.y)"), format!("cf_conj({d})"))
            }
            PE::Abs(a) => {
                let (f, d) = self.dexpr(a);
                self.dtmp(format!("abs({f})"), format!("cf_signs(sign({f}), {d})"))
            }
            PE::Re(a) => {
                let (f, d) = self.dexpr(a);
                self.dtmp(format!("vec2<f32>({f}.x, 0.0)"), format!("cf_re({d})"))
            }
            PE::Im(a) => {
                let (f, d) = self.dexpr(a);
                self.dtmp(format!("vec2<f32>({f}.y, 0.0)"), format!("cf_im({d})"))
            }
            PE::Flip(a) => {
                let (f, d) = self.dexpr(a);
                self.dtmp(format!("{f}.yx"), format!("cf_flip({d})"))
            }
            PE::MakeC(a, b) => {
                let ((fa, da), (fb, db)) = (self.dexpr(a), self.dexpr(b));
                self.dtmp(format!("vec2<f32>({fa}.x, {fb}.x)"), format!("cf_makec(cf_re({da}), cf_re({db}))"))
            }
        }
    }

    fn assign(&mut self, list: &[(usize, PE)]) {
        for (i, e) in list {
            // The derivative reads the locals before the assignment, like the delta.
            let dd = self.deriv.then(|| self.dexpr(e).1);
            let (r, d) = self.expr(e);
            let _ = writeln!(self.out, "{}pr{i} = {r};", self.pad);
            let _ = writeln!(self.out, "{}pd{i} = {d};", self.pad);
            if let Some(dd) = dd {
                let _ = writeln!(self.out, "{}pdd{i} = {dd};", self.pad);
            }
        }
    }
}

/// The fractal's init and loop by perturbation (rfr_core Perturbation::start, step and full):
/// deltas iterate against the reference orbit in `refo`; the locals `l<i>` get the full values
/// for the bailout, the colorings and `final`. With `deriv` the locals carry derivatives
/// `pdd<i>` (per pixel; no linear steps then).
fn pert_code(p: &Perturbation, prog: &Program, use_bla: bool, deriv: bool, init: &mut String, body: &mut String) {
    let ns = p.state.len();
    let kz = p.state.iter().position(|&s| s == Z).unwrap_or(0);
    let write_full = |out: &mut String, pad: &str| {
        for (k, &s) in p.state.iter().enumerate() {
            let _ = writeln!(out, "{pad}let f{s} = refo[pm * {ns}u + {k}u] + cf_f(pd{s});");
            let v = if prog.locals[s].ty == Ty::Complex { format!("c_f(f{s}.x, f{s}.y)") } else { format!("s_c(f{s}.x)") };
            let _ = writeln!(out, "{pad}l{s} = {v};");
        }
    };
    let mut g = PertGen { out: String::new(), n: 0, pad: "        ", deriv };
    for &s in &p.state {
        let _ = writeln!(g.out, "        var pr{s} = vec2<f32>(0.0);\n        var pd{s} = CF0;");
        if deriv {
            let _ = writeln!(g.out, "        var pdd{s} = CF0;");
        }
    }
    if deriv {
        // The pixel's derivative: the sample's direction times the pixel size.
        let _ = writeln!(g.out, "        let pdir = vec2<f32>(cos(turn * TAU), sin(turn * TAU));");
        let _ = writeln!(g.out, "        let pdseed = cf_make(pdir.x * U.pert.x, pdir.y * U.pert.x, U.perti.x);");
    }
    g.assign(&p.init);
    let _ = writeln!(g.out, "        var pm = 0u;\n        let plen = u32(max(U.perti.y, 1));");
    write_full(&mut g.out, "        ");
    *init = std::mem::take(&mut g.out);
    g.pad = "            ";
    // Linear steps (rfr_core Perturbation::bla_skip): the longest valid one at pm, searched from
    // the shortest up; the loop counts the last of its iterations.
    let mut skip = String::new();
    let shape = p.bla_shape().filter(|_| use_bla);
    if let Some(sh) = &shape {
        // One step: its 2 × 2 blocks (M, then N), then their exponents and the radius
        // (renderer::pack_bla).
        let (d, u, nb) = (sh.dynamic.len(), sh.nin(), sh.blocks());
        let stride = nb + (nb + 2).div_ceil(4);
        let word = |i: usize| format!("bla[at + {}u][{}]", nb + i / 4, i % 4);
        let _ = writeln!(skip, "            var skipped = 0u;");
        let _ = writeln!(skip, "            if U.perti.w > 0 {{");
        let dz = sh.dynamic.iter().map(|l| format!("cf_norm(pd{l})")).reduce(|a, b| format!("cf_add({a}, {b})")).unwrap_or_default();
        let _ = writeln!(skip, "                let dz = {dz};");
        let _ = writeln!(skip, "                var top = u32(U.perti.w) - 1u;");
        let _ = writeln!(skip, "                if pm != 0u {{ top = min(top, countTrailingZeros(pm)); }}");
        // From the shortest step up: a longer step from the same start reaches no farther, so
        // the first that does not fit ends the search (one check where none applies).
        let _ = writeln!(skip, "                var take = 0u;");
        let _ = writeln!(skip, "                for (var k = 1u; k <= top; k = k + 1u) {{");
        let _ = writeln!(skip, "                    let len = 1u << k;");
        let _ = writeln!(skip, "                    let idx = pm >> k;");
        let _ = writeln!(skip, "                    if len > maxit - iter || idx >= ((plen - 1u) >> k) {{ break; }}");
        let _ = writeln!(skip, "                    let at = 8u + {stride}u * (bitcast<u32>(bla[k / 4u][k % 4u]) + idx);");
        let _ = writeln!(skip, "                    let rr = cf_make({}, 0.0, bitcast<i32>({}));", word(nb), word(nb + 1));
        let _ = writeln!(skip, "                    if !cf_lt(dz, cf_mul(rr, rr)) {{ break; }}");
        let _ = writeln!(skip, "                    take = k;");
        let _ = writeln!(skip, "                }}");
        let _ = writeln!(skip, "                if take > 0u {{");
        let _ = writeln!(skip, "                    let k = take;");
        let _ = writeln!(skip, "                    let len = 1u << k;");
        let _ = writeln!(skip, "                    let at = 8u + {stride}u * (bitcast<u32>(bla[k / 4u][k % 4u]) + (pm >> k));");
        let _ = writeln!(skip, "                    {{");
        // x ↦ M x + N u (u: δc, then the inputs), all rows from the old values.
        let block = |b: usize, v: &str| format!("cf_mapply(bla[at + {b}u], bitcast<i32>({}), {v})", word(b));
        for (row, l) in sh.dynamic.iter().enumerate() {
            let mut terms: Vec<String> = sh.dynamic.iter().enumerate().map(|(j, x)| block(row * d + j, &format!("pd{x}"))).collect();
            terms.push(block(d * d + row * u, "dpix"));
            for (j, x) in sh.inputs.iter().enumerate() {
                terms.push(block(d * d + row * u + 1 + j, &format!("pd{x}")));
            }
            let sum = terms.into_iter().reduce(|a, b| format!("cf_add({a}, {b})")).unwrap_or_default();
            let _ = writeln!(skip, "                        let bn{l} = {sum};");
        }
        for l in &sh.dynamic {
            let _ = writeln!(skip, "                        pd{l} = bn{l};");
        }
        let _ = writeln!(skip, "                        pm = pm + len;");
        let _ = writeln!(skip, "                        skipped = len;");
        let _ = writeln!(skip, "                    }}");
        let _ = writeln!(skip, "                }}");
        let _ = writeln!(skip, "            }}");
        let _ = writeln!(skip, "            if skipped > 0u {{");
        let _ = writeln!(skip, "                iter = iter + skipped - 1u;");
        let _ = writeln!(skip, "            }} else {{");
        g.pad = "                ";
    }
    let use_bla = shape.is_some();
    g.out.push_str(&skip);
    let pad = g.pad;
    for (k, &s) in p.state.iter().enumerate() {
        let _ = writeln!(g.out, "{pad}pr{s} = refo[pm * {ns}u + {k}u];");
    }
    if deriv {
        g.assign(&p.body);
    } else {
        // Deltas well inside the f32 range (squares included): the step in plain f32,
        // normalized once; tiny deltas keep the extended exponent.
        let inner: &'static str = if pad.len() <= 12 { "                " } else { "                    " };
        let cond = p.state.iter().map(|s| format!("pd{s}.e > -60 && pd{s}.e < 60")).collect::<Vec<_>>().join(" && ");
        let _ = writeln!(g.out, "{pad}if {cond} {{");
        g.pad = inner;
        for &s in &p.state {
            let _ = writeln!(g.out, "{inner}var fd{s} = cf_f(pd{s});");
        }
        g.fassign(&p.body);
        for &s in &p.state {
            let _ = writeln!(g.out, "{inner}pd{s} = cf_v2(fd{s});");
        }
        let _ = writeln!(g.out, "{pad}}} else {{");
        g.assign(&p.body);
        let _ = writeln!(g.out, "{pad}}}");
        g.pad = pad;
    }
    let _ = writeln!(g.out, "{pad}pm = pm + 1u;");
    if use_bla {
        let _ = writeln!(g.out, "            }}");
    }
    // Rebase where |Z + δ| < |δ| (in plain f32 while δ is in range).
    let _ = writeln!(g.out, "            var rebase = pm + 1u >= plen;");
    let _ = writeln!(g.out, "            if !rebase {{");
    let _ = writeln!(g.out, "                let zref = refo[min(pm, plen - 1u) * {ns}u + {kz}u];");
    let _ = writeln!(g.out, "                if pd{z}.e > -60 && pd{z}.e < 60 {{", z = Z);
    let _ = writeln!(g.out, "                    let dzf = cf_f(pd{z});", z = Z);
    let _ = writeln!(g.out, "                    let fzf = zref + dzf;");
    let _ = writeln!(g.out, "                    rebase = dot(fzf, fzf) < dot(dzf, dzf);");
    let _ = writeln!(g.out, "                }} else {{");
    let _ = writeln!(g.out, "                    let fz = cf_add(cf_v2(zref), pd{z});", z = Z);
    let _ = writeln!(g.out, "                    rebase = cf_lt(cf_norm(fz), cf_norm(pd{z}));", z = Z);
    let _ = writeln!(g.out, "                }}");
    let _ = writeln!(g.out, "            }}");
    let _ = writeln!(g.out, "            if rebase {{");
    let _ = writeln!(g.out, "                let at = min(pm, plen - 1u);");
    for (k, &s) in p.state.iter().enumerate() {
        let _ = writeln!(g.out, "                pd{s} = cf_sub(cf_add(cf_v2(refo[at * {ns}u + {k}u]), pd{s}), cf_v2(refo[{k}u]));");
    }
    let _ = writeln!(g.out, "                pm = 0u;\n            }}");
    {
        let mut w = String::new();
        write_full(&mut w, "            ");
        g.out.push_str(&w);
    }
    *body = g.out;
}

/// The shader of a density layer: kernel.wgsl before its main plus density.wgsl with the
/// formula's init, loop and bailout (entry points `scatter`, `dmax` and `main`).
pub fn density_kernel(lp: &LayerPlan) -> String {
    let g = Gen {
        prog: &lp.fractal.program,
        values: &lp.fractal.values,
        funcs: func_choices(&lp.fractal.program, &lp.fractal.values),
        prefix: "l".into(),
        base: 0,
        img_base: 0,
        post: false,
        glob_slot: None,
    };
    let mut counter = 0;
    let mut loc = String::new();
    locals(&g, &mut loc, "        ", None);
    let mut init = String::new();
    g.stmts(&g.prog.init, &mut init, 2, &mut counter);
    let mut body = String::new();
    g.stmts(&g.prog.body, &mut body, 3, &mut counter);
    let prelude = KERNEL.split("@compute").next().unwrap_or_default().replace("//@RNG_DECL", "var<private> rng_l: u32;");
    let dens = DENSITY
        .replace("//@MODE_INIT", "        rng_l = hash(rng_base ^ 1u);")
        .replace("//@LOCALS", loc.trim_end())
        .replace("//@INIT", init.trim_end())
        .replace("//@BODY", body.trim_end())
        .replace("//@BAILOUT", &g.expr(&g.prog.bailout));
    format!("{SCALAR_F32}\n{CSTD}\n{BLEND}\n{prelude}\n{dens}")
}

/// The scene object of a terrain, or a 3D object layer's own object.
pub fn object_of(lp: &LayerPlan) -> Option<&rfr_core::render::object::ObjectPlan> {
    lp.object.as_ref().or_else(|| lp.light.as_ref().and_then(|l| l.scene.as_ref()).map(|s| &s.plan))
}

/// `o_formula` of a 3D formula over the three-derivative scalar layer
/// (render::object::ObjectPlan::formula_de, step for step), or a stub for the built-in shapes.
fn object_formula_code(fo: Option<&rfr_core::render::object::ObjectFormula>, bases: (usize, usize)) -> String {
    let Some(fo) = fo else {
        return "fn o_formula(p: vec3<f32>) -> vec2<f32> {\n    return vec2<f32>(1.0, 1.0);\n}\n".into();
    };
    let prog = &fo.prog;
    let g = Gen {
        prog: &prog.program,
        values: &prog.values,
        funcs: func_choices(&prog.program, &prog.values),
        prefix: "o".into(),
        base: bases.0,
        img_base: bases.1,
        post: false,
        glob_slot: None,
    };
    let mut counter = 0;
    let mut out = String::new();
    out.push_str("var<private> o_p: array<S, 3>;\nvar<private> o_c: array<S, 3>;\n\n");
    out.push_str("fn o_formula(p: vec3<f32>) -> vec2<f32> {\n");
    out.push_str("    let ismand = U.obji.z == 0u;\n    let maxit = U.obji.y;\n");
    out.push_str("    o_p = array<S, 3>(S(p.x, 1.0, 0.0, 0.0), S(p.y, 0.0, 1.0, 0.0), S(p.z, 0.0, 0.0, 1.0));\n");
    out.push_str("    o_c = o_p;\n    if !ismand {\n        o_c = array<S, 3>(s_c(U.objc.x), s_c(U.objc.y), s_c(U.objc.z));\n    }\n");
    out.push_str("    var numiter = 0;\n    var lastsqr = s_c(0.0);\n");
    locals(&g, &mut out, "    ", None);
    out.push_str("    o0 = o_p[0];\n    o1 = o_p[1];\n    o2 = o_p[2];\n");
    g.stmts(&g.prog.init, &mut out, 1, &mut counter);
    out.push_str("    var trap = length(vec3<f32>(s_v(o0), s_v(o1), s_v(o2)));\n");
    out.push_str("    for (var it = 1u; it <= maxit; it = it + 1u) {\n");
    g.stmts(&g.prog.body, &mut out, 2, &mut counter);
    let _ = writeln!(
        out,
        "        numiter = i32(it);\n        let r = length(vec3<f32>(s_v(o0), s_v(o1), s_v(o2)));\n        lastsqr = s_c(r * r);\n        if !(r <= 3.4e38) || !({}) {{\n            break;\n        }}\n        trap = min(trap, r);\n    }}",
        g.expr(&g.prog.bailout)
    );
    g.stmts(&g.prog.fin, &mut out, 1, &mut counter);
    let de = if prog.program.linear_de { "r / dr" } else { "0.5 * r * log(max(r, 1e-30)) / dr" };
    let _ = writeln!(
        out,
        "    let r = length(vec3<f32>(s_v(o0), s_v(o1), s_v(o2)));\n    let frob = sqrt(dot(o0.yzw, o0.yzw) + dot(o1.yzw, o1.yzw) + dot(o2.yzw, o2.yzw));\n    let dr = max(frob / sqrt(3.0), 1e-12);\n    var de = {de};\n    if !(abs(de) <= 3.4e38) {{\n        de = 0.0;\n    }}\n    return vec2<f32>(max(de, 0.0), min(trap, r));\n}}"
    );
    out
}

/// The scalar layer of a module with 3D object code: three derivatives for a 3D formula.
fn object_scalar(lp: &LayerPlan) -> (&'static str, Option<&rfr_core::render::object::ObjectFormula>) {
    match object_of(lp).and_then(|o| o.formula.as_deref()) {
        Some(fo) => (SCALAR_DUAL3, Some(fo)),
        None => (SCALAR_F32, None),
    }
}

/// The shader of a 3D object layer: kernel.wgsl before its main, shade.wgsl, `o_formula`,
/// object.wgsl and its entry point (object_main.wgsl); the built-in shapes take their
/// parameters from uniforms.
pub fn object_kernel(lp: &LayerPlan) -> String {
    let prelude = KERNEL.split("@compute").next().unwrap_or_default().replace("//@RNG_DECL", "var<private> rng_o: u32;");
    let (scalar, fo) = object_scalar(lp);
    let formula = object_formula_code(fo, (0, 0));
    format!("{scalar}\n{CSTD}\n{BLEND}\n{prelude}\n{SHADE}\n{formula}\n{OBJECT}\n{OBJECT_MAIN}")
}

/// The shading shader of a lit layer (entry points `lit`, `lmip`, `lblend`): kernel.wgsl
/// before its main, shade.wgsl, a terrain's scene object (object.wgsl, `o_formula`) and
/// lighting.wgsl; it reads the fields the layer kernel wrote, so it needs no fractal code.
pub fn lit_module(lp: &LayerPlan) -> String {
    let prelude = KERNEL.split("@compute").next().unwrap_or_default().replace("//@RNG_DECL", "var<private> rng_o: u32;");
    let (scalar, fo) = object_scalar(lp);
    let formula = object_formula_code(fo, formula_bases(lp));
    format!("{scalar}\n{CSTD}\n{BLEND}\n{prelude}\n{SHADE}\n{formula}\n{OBJECT}\n{LIGHTING}")
}

/// The complete kernel shader of a layer.
pub fn kernel(lp: &LayerPlan, mode: Mode) -> String {
    if lp.object.is_some() {
        return object_kernel(lp);
    }
    if lp.density.is_some() {
        return density_kernel(lp);
    }
    let globals = global_slots(lp);
    fn gen_for<'a>(prog: &'a Prog, prefix: String, base: &mut usize, img: &mut usize, globals: &[(&Prog, usize)]) -> Gen<'a> {
        let g = Gen {
            prog: &prog.program,
            values: &prog.values,
            funcs: func_choices(&prog.program, &prog.values),
            prefix,
            base: *base,
            img_base: *img,
            post: false,
            glob_slot: globals.iter().find(|(p, _)| std::ptr::eq(*p, prog)).map(|(_, s)| *s),
        };
        *base += prog.program.params.len();
        *img += prog.program.params.iter().filter(|p| p.kind == ParamKind::Image).count();
        g
    }
    let (mut base, mut img) = (0, 0);
    let fractal = gen_for(&lp.fractal, "l".into(), &mut base, &mut img, &globals);
    let transforms: Vec<Gen> = lp.transforms.iter().enumerate().map(|(k, t)| gen_for(t, format!("t{k}_"), &mut base, &mut img, &globals)).collect();
    let has_post = !lp.post_transforms.is_empty();
    let outside = lp.outside.formula().map(|p| Gen { post: has_post, ..gen_for(p, "ko".into(), &mut base, &mut img, &globals) });
    let inside = lp.inside.formula().map(|p| Gen { post: has_post, ..gen_for(p, "ki".into(), &mut base, &mut img, &globals) });
    let post: Vec<Gen> = lp.post_transforms.iter().enumerate().map(|(k, t)| gen_for(t, format!("q{k}_"), &mut base, &mut img, &globals)).collect();
    let mut counter = 0;

    let tr = transform_chain(&transforms, 1, &mut counter);
    // Post-transformations: a function from `z` to `z` as the colorings see it, with the
    // values transformations may read (as in the kernel's main).
    let post_fn = if has_post {
        format!(
            concat!(
                "struct PostT {{\n    z: Cx,\n    solid: bool,\n}}\n\n",
                "fn post_tf(pixel_in: Cx, xf: i32, yf: i32) -> PostT {{\n",
                "    let ismand = U.iter.y == 0u;\n",
                "    let center = c_f(U.view.x, U.view.y);\n",
                "    let magn = s_c(U.view.w);\n",
                "    let maxit = U.iter.x;\n",
                "    var pixel = pixel_in;\n",
                "    var tsolid = false;\n",
                "{}",
                "    return PostT(pixel, tsolid);\n}}\n"
            ),
            transform_chain(&post, 1, &mut counter)
        )
    } else {
        String::new()
    };

    let mut loc = String::new();
    locals(&fractal, &mut loc, "        ", None);
    for g in outside.iter().chain(inside.iter()) {
        locals(g, &mut loc, "        ", None);
    }
    if has_post {
        loc.push_str("        var pz = c_f(0.0, 0.0);\n        var pzp = c_f(0.0, 0.0);\n        var psolid = false;\n");
    }
    let mut init = String::new();
    let mut body = String::new();
    let pert = if mode == Mode::Pert { perturbation(lp) } else { None };
    match &pert {
        Some(p) => pert_code(p, &lp.fractal.program, p.bla_possible() && !lp.every_iteration(), lp.needs_derivative(), &mut init, &mut body),
        None => {
            fractal.stmts(&fractal.prog.init, &mut init, 2, &mut counter);
            fractal.stmts(&fractal.prog.body, &mut body, 3, &mut counter);
        }
    }
    // Every value of the orbit the colorings get goes through the post-transformations once
    // (render::cpu `PostZ`).
    let push = |pad: &str| format!("{pad}pzp = pz;\n{pad}let pt = post_tf(l0, xf, yf);\n{pad}pz = pt.z;\n{pad}psolid = pt.solid;\n");
    let mut color_init = if has_post { format!("        {{\n{}        }}\n", push("            ")) } else { String::new() };
    let mut color_loop = if has_post { format!("            {{\n{}            }}\n", push("                ")) } else { String::new() };
    for g in outside.iter().chain(inside.iter()) {
        g.stmts(&g.prog.init, &mut color_init, 2, &mut counter);
        g.stmts(&g.prog.body, &mut color_loop, 3, &mut counter);
    }
    let mut fin = String::new();
    fractal.stmts(&fractal.prog.fin, &mut fin, 2, &mut counter);
    // The step that escaped ran no coloring loop.
    if has_post {
        let _ = write!(fin, "        if escaped {{\n{}        }}\n", push("            "));
    }
    let final_of = |g: &Option<Gen>, inside: bool, counter: &mut usize| -> String {
        let mut out = String::new();
        match g {
            Some(g) => {
                g.stmts(&g.prog.fin, &mut out, 4, counter);
                let idx = g.prog.index_slot.map_or("0.0".to_string(), |s| format!("s_v({}{s})", g.prefix));
                let solid = g.prog.solid_slot.map_or("false".to_string(), |s| format!("{}{s}", g.prefix));
                let solid = if g.post { format!("({solid} || psolid)") } else { solid };
                match g.prog.color_slot.filter(|_| g.prog.direct) {
                    Some(k) => {
                        let _ = writeln!(
                            out,
                            "                if {solid} {{\n                    col = shade_formula({inside}, 0.0, true);\n                }} else {{\n                    col = k_direct({}{k});\n                }}",
                            g.prefix
                        );
                    }
                    None => {
                        let _ = writeln!(out, "                col = shade_formula({inside}, {idx}, {solid});");
                    }
                }
            }
            None => {
                let _ = writeln!(out, "                col = shade_native({inside}, zv, zpv, zp2v, iter, dzv);");
            }
        }
        out
    };
    let dz_pert = format!("        dzv = min(length(cf_f(pdd{})), 3.0e38);", Z);
    let out_final = final_of(&outside, false, &mut counter);
    let in_final = final_of(&inside, true, &mut counter);
    let pixel = match mode {
        Mode::Plain => "    var pixel = c_f(pr.x, pr.y);".to_string(),
        Mode::Dual => {
            "    let dir = vec2<f32>(cos(turn * TAU), sin(turn * TAU)) * U.rot.z;\n    var pixel = Cx(vec2<f32>(pr.x, dir.x), vec2<f32>(pr.y, dir.y));"
                .to_string()
        }
        Mode::Df64 => "    var pixel = Cx(dd_add(dd(U.view.x, U.lo.x), dd_f(off.x)), dd_add(dd(U.view.y, U.lo.y), dd_f(off.y)));".to_string(),
        // The derivative per pixel, like Mode::Dual.
        Mode::DualDf64 => concat!(
            "    let dir = vec2<f32>(cos(turn * TAU), sin(turn * TAU)) * U.rot.z;\n",
            "    var pixel = Cx(S(dd_add(dd(U.view.x, U.lo.x), dd_f(off.x)), dir.x), S(dd_add(dd(U.view.y, U.lo.y), dd_f(off.y)), dir.y));"
        )
        .to_string(),
        // The offset from the reference point in pixels, scaled with an extended exponent.
        Mode::Pert => concat!(
            "    let pxo = vec2<f32>(f32(xf) + ju - w * 0.5, -(f32(yf) + jv - h * 0.5));\n",
            "    let pxr = vec2<f32>(pxo.x * U.rot.x - pxo.y * U.rot.y, pxo.x * U.rot.y + pxo.y * U.rot.x);\n",
            "    let dpix = cf_add(cf_make(pxr.x * U.pert.x, pxr.y * U.pert.x, U.perti.x), cf_make(U.pert.y, U.pert.z, U.perti.z));\n",
            "    let dpixf = cf_f(dpix);\n",
            "    let pcen = U.pref.xy;\n",
            "    var pixel = c_f(pcen.x, pcen.y);"
        )
        .to_string(),
    };
    let mut mode_init = if matches!(mode, Mode::Df64 | Mode::DualDf64) { "    dd_one = U.rot.w;\n".to_string() } else { String::new() };
    // One random stream per program (render::cpu seeds the same way).
    let mut rng_decl = String::new();
    let streams: Vec<(&str, u32)> = std::iter::once((fractal.prefix.as_str(), 1u32))
        .chain(transforms.iter().enumerate().map(|(k, g)| (g.prefix.as_str(), 2 + k as u32)))
        .chain(outside.iter().map(|g| (g.prefix.as_str(), 100)))
        .chain(inside.iter().map(|g| (g.prefix.as_str(), 101)))
        .chain(post.iter().enumerate().map(|(k, g)| (g.prefix.as_str(), 200 + k as u32)))
        .collect();
    for (p, tag) in streams {
        let _ = writeln!(rng_decl, "var<private> rng_{p}: u32;");
        let _ = writeln!(mode_init, "    rng_{p} = hash(rng_base ^ {tag}u);");
    }
    rng_decl.push_str(&post_fn);
    let kernel = KERNEL
        .replace("//@MODE_INIT", &mode_init)
        .replace("//@RNG_DECL", &rng_decl)
        .replace("//@PIXEL", &pixel)
        .replace("//@TRANSFORMS", tr.trim_end())
        .replace("//@LOCALS", loc.trim_end())
        .replace("//@INIT", init.trim_end())
        .replace("//@COLOR_INIT", color_init.trim_end())
        .replace("//@BODY", body.trim_end())
        .replace("//@BAILOUT", &fractal.expr(&fractal.prog.bailout))
        .replace("//@COLOR_LOOP", color_loop.trim_end())
        .replace("//@FINAL", fin.trim_end())
        // Perturbation with derivatives: |dz| from the derivative of z (huge ones stay huge).
        .replace("//@DZ", if pert.is_some() && lp.needs_derivative() { &dz_pert } else { "" })
        .replace("//@OUT_FINAL", out_final.trim_end())
        .replace("//@IN_FINAL", in_final.trim_end());
    // Lit layers: the height of the sample, and the field write of operation 2.
    let (height, field, lighting) = if lp.light.is_some() {
        (
            concat!(
                "        if escaped {\n",
                "            let r2f = norm2(zv);\n",
                "            if r2f > 4.0 && dzv > 0.0 && dzv <= 3.4e38 {\n",
                "                let rf = sqrt(r2f);\n",
                "                fde = max(rf * log(rf) / dzv, 0.0);\n",
                "            }\n",
                "        }\n",
                "        if U.lighti.x == 0u {\n",
                "            if escaped {\n",
                "                hgt = log(1.0 + max(smooth_iter(zv, zpv, zp2v, iter), 0.0));\n",
                "            } else {\n",
                "                hgt = log(1.0 + f32(maxit));\n",
                "            }\n",
                "        } else if U.lighti.x == 1u {\n",
                "            hgt = g_value;\n",
                "        } else if U.lighti.x == 3u {\n",
                "            let r2 = norm2(zv);\n",
                "            if escaped && r2 > 4.0 && dzv > 0.0 && dzv <= 3.4e38 {\n",
                "                let r = sqrt(r2);\n",
                "                hgt = -log(1.0 + max(r * log(r) / dzv, 0.0));\n",
                "            }\n",
                "        }",
            ),
            concat!(
                "    if U.lighti.x == 2u {\n",
                "        hgt = dot(col.xyz, vec3<f32>(0.2126, 0.7152, 0.0722)) * col.w;\n",
                "    }\n",
                "    if U.band.y == 2u {\n",
                "        l_store(fidx, col, hgt, fde);\n",
                "        return;\n",
                "    }",
            ),
            format!("{SHADE}\n{}\n{OBJECT}\n{LIGHTING}", object_formula_code(None, (0, 0))),
        )
    } else {
        ("", "", String::new())
    };
    let kernel = kernel.replace("//@HEIGHT", height).replace("//@FIELD", field);
    let scalar = match mode {
        Mode::Plain => SCALAR_F32,
        Mode::Pert => &format!("{SCALAR_F32}\n{PERTURB}"),
        Mode::Dual => SCALAR_DUAL,
        Mode::Df64 => SCALAR_DF64,
        Mode::DualDf64 => &dd_dual(),
    };
    format!("{scalar}\n{CSTD}\n{BLEND}\n{kernel}\n{lighting}")
}

/// The double-float dual layer: the dd_* arithmetic of `scalar_df64.wgsl` without its scalar
/// names, then `scalar_dd_dual.wgsl`.
fn dd_dual() -> String {
    let dd = SCALAR_DF64.split("// ---- scalar layer names").next().unwrap_or_default();
    format!("{dd}\n{}", include_str!("wgsl/scalar_dd_dual.wgsl"))
}

/// The compositing shader (fill, group merge, accumulation).
pub fn composite_shader() -> String {
    format!("{BLEND}\n{}", include_str!("wgsl/composite.wgsl"))
}

/// Shader identity of a layer: its programs, the chosen functions, which regions use
/// formulas and the mode. Parameter values are not part of it (they live in a buffer).
pub fn signature(lp: &LayerPlan, mode: Mode) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (k, p) in param_programs(lp).iter().enumerate() {
        k.hash(&mut h);
        p.id.hash(&mut h);
        format!("{:?}", p.program).hash(&mut h);
        format!("{:?}", func_choices(&p.program, &p.values)).hash(&mut h);
        format!("{:?}", merge_choices(&p.program, &p.values)).hash(&mut h);
    }
    lp.outside.formula().is_some().hash(&mut h);
    lp.inside.formula().is_some().hash(&mut h);
    lp.transforms.len().hash(&mut h);
    lp.post_transforms.len().hash(&mut h);
    lp.density.is_some().hash(&mut h);
    lp.light.is_some().hash(&mut h);
    lp.object.is_some().hash(&mut h);
    // A terrain's scene object (its 3D formula is among the parameter programs).
    lp.light.as_ref().is_some_and(|l| l.scene.is_some()).hash(&mut h);
    mode.hash(&mut h);
    // Perturbation code has the parameter values folded in.
    if mode == Mode::Pert {
        format!("{:?}", perturbation(lp)).hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_are_valid_wgsl_numbers() {
        assert_eq!(lit(2.0), "2e0");
        assert_eq!(lit(-0.5), "-5e-1");
        assert_eq!(lit(1e300), "3.4e38");
        assert_eq!(lit(1e-300), "0e0");
    }
}
