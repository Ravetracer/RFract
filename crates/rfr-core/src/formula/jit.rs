// SPDX-License-Identifier: LGPL-3.0-or-later

//! Native code for the CPU path: compiles the sections of a program (`init`, `loop`, `bailout`,
//! `final`) to machine code with Cranelift, for `f64` frames. Programs that use what is not
//! translated here (colors, images, global sections) keep the closures of [`super::cpu`].
//!
//! Every rule mirrors the closure back end with the same floating-point operations in the same
//! order, so both give the same bits; transcendental functions call the Rust library functions.
//! Scalar locals live in registers inside a section and go back to the frame at its end;
//! arrays stay in the frame.

use std::collections::BTreeSet;
use std::mem::offset_of;
use std::sync::atomic::{AtomicU8, Ordering};

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{AbiParam, Block, InstBuilder, MemFlagsData, Signature, StackSlot, StackSlotData, StackSlotKind, Type, Value, types};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Linkage, Module, default_libcall_names};

use super::ast::ParamValue;
use super::cpu::{Compiled, Frame, Layout, SRAND_TAG, complex_fn, noise_fn, real_fn, real_pow, real_powi, rnd_next};
use super::ir::*;
use crate::math::complex::{C64, Cx};

/// 0: not decided yet, 1: off, 2: on.
static STATE: AtomicU8 = AtomicU8::new(0);

/// Whether programs get native code (default on; the environment variable `RFR_JIT=0` turns it
/// off).
pub fn enabled() -> bool {
    match STATE.load(Ordering::Relaxed) {
        0 => {
            let on = std::env::var("RFR_JIT").map_or(true, |v| v != "0");
            STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
        s => s == 2,
    }
}

/// Turns native code on or off for programs compiled from now on.
pub fn set_enabled(on: bool) {
    STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// What the native code gets: the frame and its typed local vectors.
#[repr(C)]
pub(super) struct Ctx {
    frame: *mut Frame<f64>,
    bools: *mut bool,
    ints: *mut i64,
    reals: *mut f64,
    cx: *mut Cx<f64>,
}

impl Ctx {
    fn of(f: *mut Frame<f64>) -> Ctx {
        // SAFETY: `f` comes from a reference; the vectors are not resized while code runs.
        unsafe {
            Ctx { frame: f, bools: (*f).bools.as_mut_ptr(), ints: (*f).ints.as_mut_ptr(), reals: (*f).reals.as_mut_ptr(), cx: (*f).cx.as_mut_ptr() }
        }
    }
}

type SecFn = unsafe extern "C" fn(*mut Ctx);
type BailFn = unsafe extern "C" fn(*mut Ctx) -> u8;
type OrbitFn = unsafe extern "C" fn(*mut Ctx, i64, *mut OrbitOut, usize, *mut u8);

/// The called back after every iteration that continues: (data, iteration, z, z before).
pub(super) type IterHook = extern "C" fn(*mut u8, i64, f64, f64, f64, f64);

/// What the native iteration loop leaves besides the frame (`z`, `#zprev`, `#numiter`,
/// `#lastsqr` are in the frame).
#[repr(C)]
#[derive(Default)]
pub(super) struct OrbitOut {
    pub zprev2: [f64; 2],
    pub iter: i64,
    pub escaped: i64,
}

/// A program's sections as native code.
pub(super) struct Code {
    module: Option<JITModule>,
    init: SecFn,
    body: SecFn,
    fin: SecFn,
    bailout: BailFn,
    /// The whole iteration loop of a fractal (see [`Code::orbit`]).
    orbit: Option<OrbitFn>,
}

// SAFETY: the module is only touched again when the code is dropped; the functions keep no state.
unsafe impl Send for Code {}
unsafe impl Sync for Code {}

impl Drop for Code {
    fn drop(&mut self) {
        if let Some(m) = self.module.take() {
            // SAFETY: nothing can call the functions any more.
            unsafe { m.free_memory() }
        }
    }
}

impl Code {
    pub(super) fn init(&self, f: &mut Frame<f64>) {
        let mut c = Ctx::of(f);
        unsafe { (self.init)(&mut c) }
    }
    pub(super) fn body(&self, f: &mut Frame<f64>) {
        let mut c = Ctx::of(f);
        unsafe { (self.body)(&mut c) }
    }
    pub(super) fn fin(&self, f: &mut Frame<f64>) {
        let mut c = Ctx::of(f);
        unsafe { (self.fin)(&mut c) }
    }
    pub(super) fn has_orbit(&self) -> bool {
        self.orbit.is_some()
    }
    /// The iteration loop of `cpu::Compiled::run_with` after `init` (the same steps, the
    /// periodicity check included); `hook` (when given) gets every iteration that continues.
    pub(super) fn orbit(&self, f: &mut Frame<f64>, maxit: u32, hook: Option<(IterHook, *mut u8)>) -> OrbitOut {
        let mut c = Ctx::of(f);
        let mut out = OrbitOut::default();
        let (h, d) = hook.map_or((0, std::ptr::null_mut()), |(h, d)| (h as usize, d));
        unsafe { (self.orbit.unwrap())(&mut c, maxit as i64, &mut out, h, d) };
        out
    }
    /// The bailout condition; it only reads the frame (and `#random`'s atomic state).
    pub(super) fn bailout(&self, f: &Frame<f64>) -> bool {
        let mut c = Ctx::of(f as *const Frame<f64> as *mut Frame<f64>);
        unsafe { (self.bailout)(&mut c) != 0 }
    }
}

/// Every [`Func`] at the index of its discriminant (the native code passes the index).
const FUNCS: [Func; 40] = [
    Func::Abs,
    Func::Sqr,
    Func::Sqrt,
    Func::Exp,
    Func::Log,
    Func::Recip,
    Func::Conj,
    Func::Flip,
    Func::Round,
    Func::Floor,
    Func::Ceil,
    Func::Trunc,
    Func::Sin,
    Func::Cos,
    Func::Tan,
    Func::Cotan,
    Func::Asin,
    Func::Acos,
    Func::Atan,
    Func::Sinh,
    Func::Cosh,
    Func::Tanh,
    Func::Cotanh,
    Func::Asinh,
    Func::Acosh,
    Func::Atanh,
    Func::Cosxx,
    Func::Ident,
    Func::Zero,
    Func::Real,
    Func::Imag,
    Func::Cabs,
    Func::Norm,
    Func::Arg,
    Func::Atan2,
    Func::Min,
    Func::Max,
    Func::Noise,
    Func::Perlin,
    Func::Voronoi,
];

fn func_index(f: Func) -> Result<i64, ()> {
    let k = f as usize;
    if FUNCS.get(k) == Some(&f) { Ok(k as i64) } else { Err(()) }
}

// Library calls of the native code (C ABI).

unsafe fn put(out: *mut f64, z: C64) {
    unsafe {
        *out = z.re;
        *out.add(1) = z.im;
    }
}
extern "C" fn h_cfn(func: u32, re: f64, im: f64, out: *mut f64) {
    unsafe { put(out, complex_fn(FUNCS[func as usize], C64::new(re, im))) }
}
extern "C" fn h_rfn(func: u32, x: f64) -> f64 {
    real_fn(FUNCS[func as usize], x)
}
extern "C" fn h_cpow(ar: f64, ai: f64, br: f64, bi: f64, out: *mut f64) {
    unsafe { put(out, C64::new(ar, ai).pow(C64::new(br, bi))) }
}
extern "C" fn h_rpow(x: f64, y: f64) -> f64 {
    real_pow(x, y)
}
extern "C" fn h_cpowi(re: f64, im: f64, n: i64, out: *mut f64) {
    unsafe { put(out, C64::new(re, im).powi(n.clamp(-64, 64) as i32)) }
}
extern "C" fn h_rpowi(x: f64, n: i64) -> f64 {
    real_powi(x, n.clamp(-64, 64) as i32)
}
extern "C" fn h_atan2(y: f64, x: f64) -> f64 {
    y.atan2(x)
}
extern "C" fn h_noise(func: u32, x: f64, y: f64) -> f64 {
    noise_fn(FUNCS[func as usize], x, y)
}
extern "C" fn h_random(f: *const Frame<f64>, out: *mut f64) {
    unsafe {
        let re = rnd_next(&(*f).rng);
        let im = rnd_next(&(*f).rng);
        put(out, C64::new(re, im))
    }
}
extern "C" fn h_srand(f: *const Frame<f64>, seed: i64, out: *mut f64) {
    unsafe {
        (*f).rng.set(crate::render::hash(seed as u32 ^ SRAND_TAG));
        let re = rnd_next(&(*f).rng);
        let im = rnd_next(&(*f).rng);
        put(out, C64::new(re, im))
    }
}
extern "C" fn h_hash(a: i64) -> i64 {
    crate::render::hash(a as u32) as i32 as i64
}

/// Compiles `prog` with the parameter values `values`; `None` when the program uses something
/// the native code does not cover (the closures run then).
pub(super) fn compile(prog: &Program, values: &[ParamValue], layout: &Layout, loop_limit: u32) -> Option<Code> {
    if !supported(prog) {
        return None;
    }
    let funcs = |i: usize| func_choice(prog, values, i);
    let mut sections = vec![Section::Stmts(&prog.init), Section::Stmts(&prog.body), Section::Stmts(&prog.fin), Section::Bail(&prog.bailout)];
    // Fractals get their whole iteration loop as one function.
    let looped = prog.kind == super::ast::ProgramKind::Fractal && prog.locals.get(Z).is_some_and(|l| l.ty == Ty::Complex && l.cap.is_none());
    if looped {
        sections.push(Section::Orbit(&prog.body, &prog.bailout));
    }
    let mut uses = Vec::new();
    for s in &sections {
        let mut u = Uses::default();
        match s {
            Section::Stmts(list) => u.stmts(list, prog, &funcs).ok()?,
            Section::Bail(e) => u.expr(e, prog, &funcs).ok()?,
            Section::Orbit(list, e) => {
                u.stmts(list, prog, &funcs).ok()?;
                u.expr(e, prog, &funcs).ok()?;
                u.used.insert(Z);
                u.written.insert(Z);
            }
        }
        uses.push(u);
    }

    let mut module = new_module()?;
    let config = module.target_config();
    let conv = config.default_call_conv;
    let mut ids = Vec::new();
    let mut fbc = FunctionBuilderContext::new();
    for (k, (s, u)) in sections.iter().zip(&uses).enumerate() {
        let mut sig = Signature::new(conv);
        sig.params.push(AbiParam::new(types::I64));
        match s {
            Section::Bail(_) => sig.returns.push(AbiParam::new(types::I8)),
            // maxit, out, hook, hook data
            Section::Orbit(..) => sig.params.extend([AbiParam::new(types::I64); 4]),
            Section::Stmts(_) => {}
        }
        let id = module.declare_function(&format!("s{k}"), Linkage::Local, &sig).ok()?;
        let mut cx = module.make_context();
        cx.func.signature = sig;
        let done = {
            let b = FunctionBuilder::new(&mut cx.func, &mut fbc);
            let mut g = Gen::new(b, &[(prog, values, layout, u)], config, loop_limit);
            let r = match s {
                Section::Stmts(list) => g.stmts(list).map(|_| None),
                Section::Bail(e) => g.b(e).map(Some),
                Section::Orbit(body, bail) => g.orbit(body, bail, &[]).map(|_| None),
            };
            g.finish(r)
        };
        if !done {
            return None;
        }
        module.define_function(id, &mut cx).ok()?;
        module.clear_context(&mut cx);
        ids.push(id);
    }
    module.finalize_definitions().ok()?;
    let p = |k: usize| module.get_finalized_function(ids[k]);
    // SAFETY: the functions were defined with these signatures.
    let (init, body, fin, bailout, orbit) = unsafe {
        (
            std::mem::transmute::<*const u8, SecFn>(p(0)),
            std::mem::transmute::<*const u8, SecFn>(p(1)),
            std::mem::transmute::<*const u8, SecFn>(p(2)),
            std::mem::transmute::<*const u8, BailFn>(p(3)),
            looped.then(|| std::mem::transmute::<*const u8, OrbitFn>(p(4))),
        )
    };
    Some(Code { module: Some(module), init, body, fin, bailout, orbit })
}

/// Programs with global sections keep the closures (and those that compute with colors, see
/// [`Uses`]; an unused color local such as a coloring's `#color` is fine).
fn supported(prog: &Program) -> bool {
    prog.global_slots.is_empty() && prog.global.is_empty()
}

/// A JIT module for the host (64-bit targets only).
fn new_module() -> Option<JITModule> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").ok()?;
    flags.set("use_colocated_libcalls", "false").ok()?;
    flags.set("is_pic", "false").ok()?;
    let isa = cranelift_native::builder().ok()?.finish(settings::Flags::new(flags)).ok()?;
    if isa.pointer_type() != types::I64 {
        return None;
    }
    Some(JITModule::new(JITBuilder::with_isa(isa, default_libcall_names())))
}

/// The most colorings a fused loop takes (outside and inside).
pub(super) const FUSED_MAX: usize = 2;

/// A fractal's iteration loop with the loop sections of the colorings that follow its orbit
/// in one native function (see `cpu::Compiled::run_fused`).
pub struct Fused {
    module: Option<JITModule>,
    orbit: OrbitFn,
    colorings: usize,
}

// SAFETY: as for `Code`.
unsafe impl Send for Fused {}
unsafe impl Sync for Fused {}

impl Drop for Fused {
    fn drop(&mut self) {
        if let Some(m) = self.module.take() {
            // SAFETY: nothing can call the function any more.
            unsafe { m.free_memory() }
        }
    }
}

impl Fused {
    /// Runs the loop on the fractal's frame and the colorings' frames (in the order given to
    /// [`compile_fused`]).
    pub(super) fn run(&self, fractal: &mut Frame<f64>, colorings: &[*mut Frame<f64>], maxit: u32) -> OrbitOut {
        assert_eq!(colorings.len(), self.colorings);
        let f: *mut Frame<f64> = fractal;
        let mut ctx = [Ctx::of(f), Ctx::of(f), Ctx::of(f)];
        for (c, &fr) in ctx[1..].iter_mut().zip(colorings) {
            *c = Ctx::of(fr);
        }
        let mut out = OrbitOut::default();
        unsafe { (self.orbit)(ctx.as_mut_ptr(), maxit as i64, &mut out, 0, std::ptr::null_mut()) };
        out
    }
}

/// Compiles the fused loop of `fractal` and `colorings` (program, values, frame layout); `None`
/// when one of them uses what the native code does not cover.
pub(super) fn compile_fused(
    fractal: (&Program, &[ParamValue], &Layout),
    colorings: &[(&Program, &[ParamValue], &Layout)],
    loop_limit: u32,
) -> Option<Fused> {
    let (prog, values, layout) = fractal;
    if colorings.len() > FUSED_MAX || !supported(prog) || colorings.iter().any(|c| !supported(c.0)) {
        return None;
    }
    if prog.kind != super::ast::ProgramKind::Fractal || !prog.locals.get(Z).is_some_and(|l| l.ty == Ty::Complex && l.cap.is_none()) {
        return None;
    }
    let funcs = |i: usize| func_choice(prog, values, i);
    let mut uses = vec![Uses::default()];
    uses[0].stmts(&prog.body, prog, &funcs).ok()?;
    uses[0].expr(&prog.bailout, prog, &funcs).ok()?;
    uses[0].used.insert(Z);
    uses[0].written.insert(Z);
    for &(p, v, _) in colorings {
        let funcs = |i: usize| func_choice(p, v, i);
        let mut u = Uses::default();
        u.stmts(&p.body, p, &funcs).ok()?;
        uses.push(u);
    }
    let mut module = new_module()?;
    let config = module.target_config();
    let mut sig = Signature::new(config.default_call_conv);
    sig.params.extend([AbiParam::new(types::I64); 5]);
    let id = module.declare_function("fused", Linkage::Local, &sig).ok()?;
    let mut cx = module.make_context();
    cx.func.signature = sig;
    let mut fbc = FunctionBuilderContext::new();
    let done = {
        let b = FunctionBuilder::new(&mut cx.func, &mut fbc);
        let mut specs: Vec<UnitSpec> = vec![(prog, values, layout, &uses[0])];
        specs.extend(colorings.iter().zip(&uses[1..]).map(|(&(p, v, l), u)| (p, v, l, u)));
        let mut g = Gen::new(b, &specs, config, loop_limit);
        let bodies: Vec<&[Stmt]> = colorings.iter().map(|c| &c.0.body[..]).collect();
        let r = g.orbit(&prog.body, &prog.bailout, &bodies).map(|_| None);
        g.finish(r)
    };
    if !done {
        return None;
    }
    module.define_function(id, &mut cx).ok()?;
    module.clear_context(&mut cx);
    module.finalize_definitions().ok()?;
    // SAFETY: defined with this signature.
    let orbit = unsafe { std::mem::transmute::<*const u8, OrbitFn>(module.get_finalized_function(id)) };
    Some(Fused { module: Some(module), orbit, colorings: colorings.len() })
}

enum Section<'a> {
    Stmts(&'a [Stmt]),
    Bail(&'a Expr),
    /// The iteration loop: body and bailout.
    Orbit(&'a [Stmt], &'a Expr),
}

fn func_choice(prog: &Program, values: &[ParamValue], i: usize) -> Func {
    match values.get(i) {
        Some(ParamValue::Func(name)) => Func::by_name(name),
        _ => None,
    }
    .or_else(|| match &prog.params[i].default {
        ParamValue::Func(name) => Func::by_name(name),
        _ => None,
    })
    .unwrap_or(Func::Ident)
}

fn value(prog: &Program, values: &[ParamValue], i: usize) -> ParamValue {
    values.get(i).cloned().unwrap_or_else(|| prog.params[i].default.clone())
}

/// The locals a section reads or writes; fails on what the native code does not cover.
#[derive(Default)]
struct Uses {
    used: BTreeSet<usize>,
    written: BTreeSet<usize>,
}

impl Uses {
    fn stmts(&mut self, list: &[Stmt], prog: &Program, funcs: &dyn Fn(usize) -> Func) -> Result<(), ()> {
        for s in list {
            match s {
                Stmt::Assign(slot, e) | Stmt::SetPart { local: slot, value: e, .. } => {
                    self.used.insert(*slot);
                    self.written.insert(*slot);
                    self.expr(e, prog, funcs)?;
                }
                Stmt::SetIndex(slot, i, e) => {
                    self.used.insert(*slot);
                    self.written.insert(*slot);
                    self.expr(i, prog, funcs)?;
                    self.expr(e, prog, funcs)?;
                }
                Stmt::If(arms, els) => {
                    for (c, b) in arms {
                        self.expr(c, prog, funcs)?;
                        self.stmts(b, prog, funcs)?;
                    }
                    self.stmts(els, prog, funcs)?;
                }
                Stmt::While(c, b) | Stmt::Repeat(b, c) => {
                    self.expr(c, prog, funcs)?;
                    self.stmts(b, prog, funcs)?;
                }
            }
        }
        Ok(())
    }

    fn expr(&mut self, e: &Expr, prog: &Program, funcs: &dyn Fn(usize) -> Func) -> Result<(), ()> {
        if e.ty == Ty::Color {
            return Err(());
        }
        match &e.kind {
            Kind::Bool(_) | Kind::Int(_) | Kind::Real(_) | Kind::Sys(_) => Ok(()),
            Kind::Param(i) => {
                if prog.params[*i].ty == Ty::Color {
                    Err(())
                } else {
                    Ok(())
                }
            }
            Kind::Local(slot) => {
                self.used.insert(*slot);
                Ok(())
            }
            Kind::Index(slot, i) => {
                self.used.insert(*slot);
                self.expr(i, prog, funcs)
            }
            Kind::Complex(a, b) | Kind::Arith(_, a, b) | Kind::Pow(a, b) | Kind::PowN(a, b) | Kind::And(a, b) | Kind::Or(a, b) => {
                self.expr(a, prog, funcs)?;
                self.expr(b, prog, funcs)
            }
            Kind::Cmp(_, a, b) => {
                if !matches!(a.ty, Ty::Int | Ty::Real | Ty::Complex) {
                    return Err(());
                }
                self.expr(a, prog, funcs)?;
                self.expr(b, prog, funcs)
            }
            Kind::Conv(a) | Kind::Neg(a) | Kind::Not(a) | Kind::PowI(a, _) | Kind::RandomInt(a) | Kind::Srand(a) | Kind::CallParam(_, a) => {
                self.expr(a, prog, funcs)
            }
            Kind::Call(f, args) => {
                func_index(*f)?;
                args.iter().try_for_each(|a| self.expr(a, prog, funcs))
            }
            Kind::Deriv(a, v) => self.expr(&super::deriv::derivative(a, *v, funcs), prog, funcs),
            Kind::ColorOp(..) | Kind::MergeParam(..) => Err(()),
        }
    }
}

#[derive(Clone, Copy)]
enum V {
    B(Value),
    I(Value),
    R(Value),
    C(Value, Value),
}

#[derive(Clone, Copy)]
enum Var {
    B(Variable),
    I(Variable),
    R(Variable),
    C(Variable, Variable),
}

const CX_SIZE: i64 = std::mem::size_of::<Cx<f64>>() as i64;
const RE: i32 = offset_of!(Cx<f64>, re) as i32;
const IM: i32 = offset_of!(Cx<f64>, im) as i32;

/// One program of a generated function: its frame and locals.
struct Unit<'a> {
    prog: &'a Program,
    values: &'a [ParamValue],
    layout: &'a Layout,
    frame: Value,
    /// Base pointers of the bool, int, real and complex vectors.
    base: [Value; 4],
    /// Scalar locals held in variables (by slot).
    vars: Vec<Option<Var>>,
    written: Vec<usize>,
    /// System values that live in variables (inside the iteration loop).
    sysv: SysVars,
}

/// `#zprev`, `#numiter`, `#lastsqr` and `#z` when they live in variables.
#[derive(Clone, Copy, Default)]
struct SysVars {
    zprev: Option<(Variable, Variable)>,
    numiter: Option<Variable>,
    lastsqr: Option<Variable>,
    z: Option<(Variable, Variable)>,
}

/// A program to generate code for: the program, its values, its frame layout and the locals
/// the function uses.
type UnitSpec<'a, 'u> = (&'a Program, &'a [ParamValue], &'a Layout, &'u Uses);

struct Gen<'a, 'b> {
    b: FunctionBuilder<'b>,
    conv: CallConv,
    loop_limit: u32,
    out: StackSlot,
    exit: Block,
    config: cranelift_codegen::isa::TargetFrontendConfig,
    /// The function's parameters.
    params: Vec<Value>,
    /// The programs (the first one is the function's own; colorings follow in a fused loop).
    units: Vec<Unit<'a>>,
    /// The program being generated.
    cur: usize,
}

fn mem() -> MemFlagsData {
    MemFlagsData::trusted()
}

impl<'a, 'b> Gen<'a, 'b> {
    /// Starts a function whose first parameter points to one [`Ctx`] per unit.
    fn new(mut b: FunctionBuilder<'b>, units: &[UnitSpec<'a, '_>], config: cranelift_codegen::isa::TargetFrontendConfig, loop_limit: u32) -> Self {
        let conv = config.default_call_conv;
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let params = b.block_params(entry).to_vec();
        let ctx = params[0];
        let out = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
        let exit = b.create_block();
        let mut g = Gen { b, conv, loop_limit, out, exit, config, params, units: Vec::new(), cur: 0 };
        for (n, &(prog, values, layout, uses)) in units.iter().enumerate() {
            let at = (n * std::mem::size_of::<Ctx>()) as i32;
            let ld = |b: &mut FunctionBuilder, k: i32| b.ins().load(types::I64, mem(), ctx, at + k * 8);
            let frame = ld(&mut g.b, 0);
            let base = [ld(&mut g.b, 1), ld(&mut g.b, 2), ld(&mut g.b, 3), ld(&mut g.b, 4)];
            g.units.push(Unit {
                prog,
                values,
                layout,
                frame,
                base,
                vars: vec![None; prog.locals.len()],
                written: Vec::new(),
                sysv: SysVars::default(),
            });
            g.cur = n;
            g.load_locals(uses);
        }
        g.cur = 0;
        g
    }

    /// Loads the scalar locals the current unit uses into variables.
    fn load_locals(&mut self, uses: &Uses) {
        let (prog, layout, base) = (self.units[self.cur].prog, self.units[self.cur].layout, self.units[self.cur].base);
        for &slot in &uses.used {
            if prog.locals[slot].cap.is_some() {
                continue;
            }
            let (ty, k) = layout.slot[slot];
            let k = k as i64;
            let var = match ty {
                Ty::Bool => {
                    let v = self.b.declare_var(types::I8);
                    let x = self.b.ins().load(types::I8, mem(), base[0], k as i32);
                    self.b.def_var(v, x);
                    Var::B(v)
                }
                Ty::Int => {
                    let v = self.b.declare_var(types::I64);
                    let x = self.b.ins().load(types::I64, mem(), base[1], (k * 8) as i32);
                    self.b.def_var(v, x);
                    Var::I(v)
                }
                Ty::Real => {
                    let v = self.b.declare_var(types::F64);
                    let x = self.b.ins().load(types::F64, mem(), base[2], (k * 8) as i32);
                    self.b.def_var(v, x);
                    Var::R(v)
                }
                Ty::Complex => {
                    let (vr, vi) = (self.b.declare_var(types::F64), self.b.declare_var(types::F64));
                    let off = (k * CX_SIZE) as i32;
                    let re = self.b.ins().load(types::F64, mem(), base[3], off + RE);
                    let im = self.b.ins().load(types::F64, mem(), base[3], off + IM);
                    self.b.def_var(vr, re);
                    self.b.def_var(vi, im);
                    Var::C(vr, vi)
                }
                Ty::Color => unreachable!(),
            };
            let u = &mut self.units[self.cur];
            u.vars[slot] = Some(var);
            if uses.written.contains(&slot) {
                u.written.push(slot);
            }
        }
    }

    /// Ends the function: stores the written locals of every unit and returns (the bailout's
    /// value when given). False when generation failed.
    fn finish(mut self, r: Result<Option<Value>, ()>) -> bool {
        let Ok(ret) = r else {
            return false;
        };
        // The bailout's value goes to the exit block through a variable.
        let rv = ret.map(|v| {
            let var = self.b.declare_var(types::I8);
            self.b.def_var(var, v);
            var
        });
        self.b.ins().jump(self.exit, &[]);
        self.b.switch_to_block(self.exit);
        for n in 0..self.units.len() {
            let written = std::mem::take(&mut self.units[n].written);
            let (layout, base) = (self.units[n].layout, self.units[n].base);
            for slot in written {
                let k = layout.slot[slot].1 as i64;
                match self.units[n].vars[slot].unwrap() {
                    Var::B(v) => {
                        let x = self.b.use_var(v);
                        self.b.ins().store(mem(), x, base[0], k as i32);
                    }
                    Var::I(v) => {
                        let x = self.b.use_var(v);
                        self.b.ins().store(mem(), x, base[1], (k * 8) as i32);
                    }
                    Var::R(v) => {
                        let x = self.b.use_var(v);
                        self.b.ins().store(mem(), x, base[2], (k * 8) as i32);
                    }
                    Var::C(vr, vi) => {
                        let off = (k * CX_SIZE) as i32;
                        let (re, im) = (self.b.use_var(vr), self.b.use_var(vi));
                        self.b.ins().store(mem(), re, base[3], off + RE);
                        self.b.ins().store(mem(), im, base[3], off + IM);
                    }
                }
            }
        }
        match rv {
            Some(var) => {
                let v = self.b.use_var(var);
                self.b.ins().return_(&[v]);
            }
            None => {
                self.b.ins().return_(&[]);
            }
        }
        self.b.seal_all_blocks();
        self.b.finalize(self.config);
        true
    }

    /// The iteration loop of `cpu::Compiled::run_with` (after `init`), step by step.
    /// `colorings`: the loop sections of the colorings in units 1.. (a fused loop: they run
    /// where the hook would, seeing `#z`, `#zprev` and `#numiter` of the fractal).
    fn orbit(&mut self, body: &[Stmt], bail: &Expr, colorings: &[&[Stmt]]) -> Result<(), ()> {
        type F = Frame<f64>;
        let (maxit, out, hook, data) = (self.params[1], self.params[2], self.params[3], self.params[4]);
        let Some(Var::C(zr, zi)) = self.units[self.cur].vars[Z] else {
            return Err(());
        };
        let fvar = |g: &mut Self, ty: Type, init: Value| {
            let v = g.b.declare_var(ty);
            g.b.def_var(v, init);
            v
        };
        let V::C(a, b) = self.frame_c(offset_of!(F, zprev)) else { unreachable!() };
        let zprev = (fvar(self, types::F64, a), fvar(self, types::F64, b));
        let x = self.frame_i(offset_of!(F, numiter));
        let numiter = fvar(self, types::I64, x);
        let x = self.frame_f(offset_of!(F, lastsqr));
        let lastsqr = fvar(self, types::F64, x);
        self.units[0].sysv = SysVars { zprev: Some(zprev), numiter: Some(numiter), lastsqr: Some(lastsqr), z: None };
        for k in 1..self.units.len() {
            self.units[k].sysv = SysVars { zprev: Some(zprev), numiter: Some(numiter), lastsqr: None, z: Some((zr, zi)) };
        }
        let period = self.frame_f(offset_of!(F, period));
        let zero_i = self.int(0);
        let iter = fvar(self, types::I64, zero_i);
        let no = self.boolc(false);
        let escaped = fvar(self, types::I8, no);
        let zero = self.f(0.0);
        let zprev2 = (fvar(self, types::F64, zero), fvar(self, types::F64, zero));
        let (z0r, z0i) = (self.b.use_var(zr), self.b.use_var(zi));
        let saved = (fvar(self, types::F64, z0r), fvar(self, types::F64, z0i));
        let eight = self.int(8);
        let save_at = fvar(self, types::I64, eight);
        let blocks: Vec<Block> = (0..11).map(|_| self.b.create_block()).collect();
        let [head, run, check, escape, cont, call, after, pcheck, periodic, psave, dosave] = blocks[..] else { unreachable!() };
        let done = self.b.create_block();
        self.b.ins().jump(head, &[]);

        self.b.switch_to_block(head);
        let it = self.b.use_var(iter);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, it, maxit);
        self.b.ins().brif(more, run, &[], done, &[]);

        self.b.switch_to_block(run);
        let (pr, pi) = (self.b.use_var(zprev.0), self.b.use_var(zprev.1));
        self.b.def_var(zprev2.0, pr);
        self.b.def_var(zprev2.1, pi);
        let (r, i) = (self.b.use_var(zr), self.b.use_var(zi));
        self.b.def_var(zprev.0, r);
        self.b.def_var(zprev.1, i);
        self.stmts(body)?;
        let it = self.b.use_var(iter);
        let it1 = self.b.ins().iadd_imm_s(it, 1);
        self.b.def_var(iter, it1);
        self.b.def_var(numiter, it1);
        let (r, i) = (self.b.use_var(zr), self.b.use_var(zi));
        let n = self.cnorm((r, i));
        self.b.def_var(lastsqr, n);
        let inf = self.f(f64::INFINITY);
        let (ar, ai) = (self.b.ins().fabs(r), self.b.ins().fabs(i));
        let (fr, fi) = (self.b.ins().fcmp(FloatCC::LessThan, ar, inf), self.b.ins().fcmp(FloatCC::LessThan, ai, inf));
        let finite = self.b.ins().band(fr, fi);
        self.b.ins().brif(finite, check, &[], escape, &[]);

        self.b.switch_to_block(check);
        let holds = self.b(bail)?;
        self.b.ins().brif(holds, cont, &[], escape, &[]);

        self.b.switch_to_block(escape);
        let yes = self.boolc(true);
        self.b.def_var(escaped, yes);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(cont);
        for (k, list) in colorings.iter().enumerate() {
            self.cur = k + 1;
            self.stmts(list)?;
        }
        self.cur = 0;
        let has = self.b.ins().icmp_imm_s(IntCC::NotEqual, hook, 0);
        self.b.ins().brif(has, call, &[], after, &[]);

        self.b.switch_to_block(call);
        let it = self.b.use_var(iter);
        let (r, i) = (self.b.use_var(zr), self.b.use_var(zi));
        let (pr, pi) = (self.b.use_var(zprev.0), self.b.use_var(zprev.1));
        let mut sig = Signature::new(self.conv);
        sig.params.extend([AbiParam::new(types::I64), AbiParam::new(types::I64)]);
        sig.params.extend([AbiParam::new(types::F64); 4]);
        let sr = self.b.import_signature(sig);
        self.b.ins().call_indirect(sr, hook, &[data, it, r, i, pr, pi]);
        self.b.ins().jump(after, &[]);

        self.b.switch_to_block(after);
        let on = self.b.ins().fcmp(FloatCC::GreaterThan, period, zero);
        let it = self.b.use_var(iter);
        let low = self.b.ins().band_imm_s(it, 7);
        let at8 = self.b.ins().icmp_imm_s(IntCC::Equal, low, 0);
        let both = self.b.ins().band(on, at8);
        self.b.ins().brif(both, pcheck, &[], head, &[]);

        self.b.switch_to_block(pcheck);
        let (r, i) = (self.b.use_var(zr), self.b.use_var(zi));
        let (sr, si) = (self.b.use_var(saved.0), self.b.use_var(saved.1));
        let (dr, di) = (self.b.ins().fsub(r, sr), self.b.ins().fsub(i, si));
        let (dr, di) = (self.b.ins().fabs(dr), self.b.ins().fabs(di));
        let (cr, ci) = (self.b.ins().fcmp(FloatCC::LessThan, dr, period), self.b.ins().fcmp(FloatCC::LessThan, di, period));
        let close = self.b.ins().band(cr, ci);
        self.b.ins().brif(close, periodic, &[], psave, &[]);

        self.b.switch_to_block(periodic);
        self.b.def_var(iter, maxit);
        self.b.ins().jump(done, &[]);

        self.b.switch_to_block(psave);
        let it = self.b.use_var(iter);
        let sa = self.b.use_var(save_at);
        let eq = self.b.ins().icmp(IntCC::Equal, it, sa);
        self.b.ins().brif(eq, dosave, &[], head, &[]);

        self.b.switch_to_block(dosave);
        let (r, i) = (self.b.use_var(zr), self.b.use_var(zi));
        self.b.def_var(saved.0, r);
        self.b.def_var(saved.1, i);
        let sa = self.b.use_var(save_at);
        let sa2 = self.b.ins().iadd(sa, sa);
        self.b.def_var(save_at, sa2);
        self.b.ins().jump(head, &[]);

        self.b.switch_to_block(done);
        let fr = self.units[self.cur].frame;
        let (pr, pi) = (self.b.use_var(zprev.0), self.b.use_var(zprev.1));
        let off = offset_of!(F, zprev) as i32;
        self.b.ins().store(mem(), pr, fr, off + RE);
        self.b.ins().store(mem(), pi, fr, off + IM);
        let n = self.b.use_var(numiter);
        self.b.ins().store(mem(), n, fr, offset_of!(F, numiter) as i32);
        let l = self.b.use_var(lastsqr);
        self.b.ins().store(mem(), l, fr, offset_of!(F, lastsqr) as i32);
        let (q, w) = (self.b.use_var(zprev2.0), self.b.use_var(zprev2.1));
        self.b.ins().store(mem(), q, out, offset_of!(OrbitOut, zprev2) as i32);
        self.b.ins().store(mem(), w, out, offset_of!(OrbitOut, zprev2) as i32 + 8);
        let it = self.b.use_var(iter);
        self.b.ins().store(mem(), it, out, offset_of!(OrbitOut, iter) as i32);
        let e = self.b.use_var(escaped);
        let e = self.b.ins().uextend(types::I64, e);
        self.b.ins().store(mem(), e, out, offset_of!(OrbitOut, escaped) as i32);
        for u in &mut self.units {
            u.sysv = SysVars::default();
        }
        Ok(())
    }

    // Constants and small helpers.

    fn f(&mut self, x: f64) -> Value {
        self.b.ins().f64const(x)
    }
    fn int(&mut self, x: i64) -> Value {
        self.b.ins().iconst(types::I64, x)
    }
    fn boolc(&mut self, x: bool) -> Value {
        self.b.ins().iconst(types::I8, x as i64)
    }

    fn call(&mut self, f: usize, params: &[Type], ret: Option<Type>, args: &[Value]) -> Option<Value> {
        let mut sig = Signature::new(self.conv);
        sig.params.extend(params.iter().map(|&t| AbiParam::new(t)));
        if let Some(t) = ret {
            sig.returns.push(AbiParam::new(t));
        }
        let sr = self.b.import_signature(sig);
        let callee = self.b.ins().iconst(types::I64, f as i64);
        let inst = self.b.ins().call_indirect(sr, callee, args);
        self.b.inst_results(inst).first().copied()
    }

    fn out_ptr(&mut self) -> Value {
        self.b.ins().stack_addr(types::I64, self.out, 0)
    }
    fn read_out(&mut self) -> V {
        let re = self.b.ins().stack_load(types::I64, types::F64, self.out, 0);
        let im = self.b.ins().stack_load(types::I64, types::F64, self.out, 8);
        V::C(re, im)
    }

    /// A complex library function through the Rust implementation.
    fn cfn_call(&mut self, func: Func, re: Value, im: Value) -> Result<V, ()> {
        let k = func_index(func)?;
        let fk = self.b.ins().iconst(types::I32, k);
        let out = self.out_ptr();
        self.call(h_cfn as *const () as usize, &[types::I32, types::F64, types::F64, types::I64], None, &[fk, re, im, out]);
        Ok(self.read_out())
    }

    fn rfn_call(&mut self, func: Func, x: Value) -> Result<Value, ()> {
        let k = func_index(func)?;
        let fk = self.b.ins().iconst(types::I32, k);
        Ok(self.call(h_rfn as *const () as usize, &[types::I32, types::F64], Some(types::F64), &[fk, x]).unwrap())
    }

    fn atan2(&mut self, y: Value, x: Value) -> Value {
        self.call(h_atan2 as *const () as usize, &[types::F64, types::F64], Some(types::F64), &[y, x]).unwrap()
    }

    // Complex arithmetic (the operations of `Cx` in the same order).

    fn cmul(&mut self, (ar, ai): (Value, Value), (br, bi): (Value, Value)) -> (Value, Value) {
        let rr = self.b.ins().fmul(ar, br);
        let ii = self.b.ins().fmul(ai, bi);
        let re = self.b.ins().fsub(rr, ii);
        let ri = self.b.ins().fmul(ar, bi);
        let ir = self.b.ins().fmul(ai, br);
        let im = self.b.ins().fadd(ri, ir);
        (re, im)
    }
    fn csqr(&mut self, (r, i): (Value, Value)) -> (Value, Value) {
        let rr = self.b.ins().fmul(r, r);
        let ii = self.b.ins().fmul(i, i);
        let re = self.b.ins().fsub(rr, ii);
        let ri = self.b.ins().fmul(r, i);
        let two = self.f(2.0);
        let im = self.b.ins().fmul(ri, two);
        (re, im)
    }
    fn cnorm(&mut self, (r, i): (Value, Value)) -> Value {
        let rr = self.b.ins().fmul(r, r);
        let ii = self.b.ins().fmul(i, i);
        self.b.ins().fadd(rr, ii)
    }
    fn cdiv(&mut self, (ar, ai): (Value, Value), (br, bi): (Value, Value)) -> (Value, Value) {
        let n = self.cnorm((br, bi));
        let x1 = self.b.ins().fmul(ar, br);
        let x2 = self.b.ins().fmul(ai, bi);
        let x = self.b.ins().fadd(x1, x2);
        let re = self.b.ins().fdiv(x, n);
        let y1 = self.b.ins().fmul(ai, br);
        let y2 = self.b.ins().fmul(ar, bi);
        let y = self.b.ins().fsub(y1, y2);
        let im = self.b.ins().fdiv(y, n);
        (re, im)
    }
    fn crecip(&mut self, (r, i): (Value, Value)) -> (Value, Value) {
        let n = self.cnorm((r, i));
        let re = self.b.ins().fdiv(r, n);
        let ni = self.b.ins().fneg(i);
        let im = self.b.ins().fdiv(ni, n);
        (re, im)
    }
    /// `Cx::powi` for a known exponent (the same squarings and products).
    fn cpowi(&mut self, z: (Value, Value), n: i32) -> (Value, Value) {
        match n {
            2 => return self.csqr(z),
            3 => {
                let s = self.csqr(z);
                return self.cmul(z, s);
            }
            4 => {
                let s = self.csqr(z);
                return self.csqr(s);
            }
            _ => {}
        }
        let mut e = n.unsigned_abs();
        if e == 0 {
            return (self.f(1.0), self.f(0.0));
        }
        let mut b = z;
        while e & 1 == 0 {
            b = self.csqr(b);
            e >>= 1;
        }
        let mut r = b;
        e >>= 1;
        while e > 0 {
            b = self.csqr(b);
            if e & 1 == 1 {
                r = self.cmul(r, b);
            }
            e >>= 1;
        }
        if n < 0 { self.crecip(r) } else { r }
    }
    /// `real_powi` for a known exponent.
    fn rpowi(&mut self, x: Value, n: i32) -> Value {
        let mut r = self.f(1.0);
        let mut b = x;
        let mut e = n.unsigned_abs();
        while e > 0 {
            if e & 1 == 1 {
                r = self.b.ins().fmul(r, b);
            }
            if e > 1 {
                b = self.b.ins().fmul(b, b);
            }
            e >>= 1;
        }
        if n < 0 {
            let one = self.f(1.0);
            self.b.ins().fdiv(one, r)
        } else {
            r
        }
    }
    fn fmod(&mut self, a: Value, b: Value) -> Value {
        // b == 0 ? 0 : a - b * trunc(a / b)
        let q = self.b.ins().fdiv(a, b);
        let t = self.b.ins().trunc(q);
        let m = self.b.ins().fmul(b, t);
        let r = self.b.ins().fsub(a, m);
        let zero = self.f(0.0);
        let isz = self.b.ins().fcmp(FloatCC::Equal, b, zero);
        self.b.ins().select(isz, zero, r)
    }

    // Typed expression results.

    fn b(&mut self, e: &Expr) -> Result<Value, ()> {
        match self.expr(e)? {
            V::B(v) => Ok(v),
            _ => Err(()),
        }
    }
    fn i(&mut self, e: &Expr) -> Result<Value, ()> {
        match self.expr(e)? {
            V::I(v) => Ok(v),
            _ => Err(()),
        }
    }
    fn r(&mut self, e: &Expr) -> Result<Value, ()> {
        match self.expr(e)? {
            V::R(v) => Ok(v),
            _ => Err(()),
        }
    }
    fn c(&mut self, e: &Expr) -> Result<(Value, Value), ()> {
        match self.expr(e)? {
            V::C(r, i) => Ok((r, i)),
            _ => Err(()),
        }
    }

    // Frame access.

    fn frame_f(&mut self, off: usize) -> Value {
        self.b.ins().load(types::F64, mem(), self.units[self.cur].frame, off as i32)
    }
    fn frame_i(&mut self, off: usize) -> Value {
        self.b.ins().load(types::I64, mem(), self.units[self.cur].frame, off as i32)
    }
    fn frame_c(&mut self, off: usize) -> V {
        let re = self.b.ins().load(types::F64, mem(), self.units[self.cur].frame, off as i32 + RE);
        let im = self.b.ins().load(types::F64, mem(), self.units[self.cur].frame, off as i32 + IM);
        V::C(re, im)
    }

    /// Address of element `idx` (clamped to the local's capacity) of an array local and the
    /// local's type.
    fn element(&mut self, slot: usize, idx: Option<Value>) -> (Ty, Value) {
        let (ty, k) = self.units[self.cur].layout.slot[slot];
        let last = self.units[self.cur].layout.cap[slot] as i64 - 1;
        let (base, size) = match ty {
            Ty::Bool => (self.units[self.cur].base[0], 1),
            Ty::Int => (self.units[self.cur].base[1], 8),
            Ty::Real => (self.units[self.cur].base[2], 8),
            _ => (self.units[self.cur].base[3], CX_SIZE),
        };
        let start = self.b.ins().iadd_imm_s(base, k as i64 * size);
        let addr = match idx {
            Some(i) => {
                let zero = self.int(0);
                let lo = self.b.ins().smax(i, zero);
                let hi = self.int(last);
                let j = self.b.ins().smin(lo, hi);
                let off = self.b.ins().imul_imm_s(j, size);
                self.b.ins().iadd(start, off)
            }
            None => start,
        };
        (ty, addr)
    }

    fn load_at(&mut self, ty: Ty, addr: Value) -> V {
        match ty {
            Ty::Bool => V::B(self.b.ins().load(types::I8, mem(), addr, 0)),
            Ty::Int => V::I(self.b.ins().load(types::I64, mem(), addr, 0)),
            Ty::Real => V::R(self.b.ins().load(types::F64, mem(), addr, 0)),
            _ => {
                let re = self.b.ins().load(types::F64, mem(), addr, RE);
                let im = self.b.ins().load(types::F64, mem(), addr, IM);
                V::C(re, im)
            }
        }
    }

    fn store_at(&mut self, addr: Value, v: V) {
        match v {
            V::B(x) | V::I(x) | V::R(x) => {
                self.b.ins().store(mem(), x, addr, 0);
            }
            V::C(re, im) => {
                self.b.ins().store(mem(), re, addr, RE);
                self.b.ins().store(mem(), im, addr, IM);
            }
        }
    }

    fn read_local(&mut self, slot: usize, idx: Option<Value>) -> V {
        match self.units[self.cur].vars[slot] {
            Some(Var::B(v)) => V::B(self.b.use_var(v)),
            Some(Var::I(v)) => V::I(self.b.use_var(v)),
            Some(Var::R(v)) => V::R(self.b.use_var(v)),
            Some(Var::C(r, i)) => V::C(self.b.use_var(r), self.b.use_var(i)),
            None => {
                let (ty, addr) = self.element(slot, idx);
                self.load_at(ty, addr)
            }
        }
    }

    fn write_local(&mut self, slot: usize, idx: Option<Value>, v: V) -> Result<(), ()> {
        match (self.units[self.cur].vars[slot], v) {
            (Some(Var::B(var)), V::B(x)) | (Some(Var::I(var)), V::I(x)) | (Some(Var::R(var)), V::R(x)) => self.b.def_var(var, x),
            (Some(Var::C(vr, vi)), V::C(re, im)) => {
                self.b.def_var(vr, re);
                self.b.def_var(vi, im);
            }
            (None, _) => {
                let (ty, addr) = self.element(slot, idx);
                let ok = matches!((ty, v), (Ty::Bool, V::B(_)) | (Ty::Int, V::I(_)) | (Ty::Real, V::R(_)) | (Ty::Complex, V::C(..)));
                if !ok {
                    return Err(());
                }
                self.store_at(addr, v);
            }
            _ => return Err(()),
        }
        Ok(())
    }

    // Statements.

    fn stmts(&mut self, list: &[Stmt]) -> Result<(), ()> {
        list.iter().try_for_each(|s| self.stmt(s))
    }

    fn stmt(&mut self, s: &Stmt) -> Result<(), ()> {
        match s {
            Stmt::Assign(slot, e) => {
                let v = self.expr(e)?;
                self.write_local(*slot, None, v)
            }
            Stmt::SetIndex(slot, idx, e) => {
                let i = self.i(idx)?;
                let v = self.expr(e)?;
                self.write_local(*slot, Some(i), v)
            }
            Stmt::SetPart { local, re, value } => {
                let v = self.r(value)?;
                match self.units[self.cur].vars[*local] {
                    Some(Var::C(vr, vi)) => {
                        self.b.def_var(if *re { vr } else { vi }, v);
                    }
                    None => {
                        let (_, addr) = self.element(*local, None);
                        self.b.ins().store(mem(), v, addr, if *re { RE } else { IM });
                    }
                    _ => return Err(()),
                }
                Ok(())
            }
            Stmt::If(arms, els) => {
                // Leading arms whose conditions are known (parameters) are decided here.
                let mut arms = &arms[..];
                while let Some((c, body)) = arms.first() {
                    match self.const_bool(c) {
                        Some(true) => return self.stmts(body),
                        Some(false) => arms = &arms[1..],
                        None => break,
                    }
                }
                if arms.is_empty() {
                    return self.stmts(els);
                }
                let end = self.b.create_block();
                for (c, body) in arms {
                    let cv = self.b(c)?;
                    let (then, next) = (self.b.create_block(), self.b.create_block());
                    self.b.ins().brif(cv, then, &[], next, &[]);
                    self.b.switch_to_block(then);
                    self.stmts(body)?;
                    self.b.ins().jump(end, &[]);
                    self.b.switch_to_block(next);
                }
                self.stmts(els)?;
                self.b.ins().jump(end, &[]);
                self.b.switch_to_block(end);
                Ok(())
            }
            Stmt::While(c, body) => {
                let n = self.b.declare_var(types::I64);
                let zero = self.int(0);
                self.b.def_var(n, zero);
                let (head, check, run, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.ins().jump(head, &[]);
                self.b.switch_to_block(head);
                let nv = self.b.use_var(n);
                let more = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, nv, self.loop_limit as i64);
                self.b.ins().brif(more, check, &[], done, &[]);
                self.b.switch_to_block(check);
                let cv = self.b(c)?;
                self.b.ins().brif(cv, run, &[], done, &[]);
                self.b.switch_to_block(run);
                self.stmts(body)?;
                let nv = self.b.use_var(n);
                let n1 = self.b.ins().iadd_imm_s(nv, 1);
                self.b.def_var(n, n1);
                self.b.ins().jump(head, &[]);
                self.b.switch_to_block(done);
                Ok(())
            }
            Stmt::Repeat(body, c) => {
                let n = self.b.declare_var(types::I64);
                let zero = self.int(0);
                self.b.def_var(n, zero);
                let (run, check, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.ins().jump(run, &[]);
                self.b.switch_to_block(run);
                self.stmts(body)?;
                let nv = self.b.use_var(n);
                let n1 = self.b.ins().iadd_imm_s(nv, 1);
                self.b.def_var(n, n1);
                let full = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, n1, self.loop_limit as i64);
                self.b.ins().brif(full, done, &[], check, &[]);
                self.b.switch_to_block(check);
                let cv = self.b(c)?;
                self.b.ins().brif(cv, done, &[], run, &[]);
                self.b.switch_to_block(done);
                Ok(())
            }
        }
    }

    // Expressions.

    fn expr(&mut self, e: &Expr) -> Result<V, ()> {
        Ok(match &e.kind {
            Kind::Bool(b) => V::B(self.boolc(*b)),
            Kind::Int(i) => V::I(self.int(*i)),
            Kind::Real(v) => V::R(self.f(*v)),
            Kind::Complex(a, b) => {
                let a = self.r(a)?;
                let b = self.r(b)?;
                V::C(a, b)
            }
            Kind::Local(slot) => self.read_local(*slot, None),
            Kind::Index(slot, idx) => {
                let i = self.i(idx)?;
                self.read_local(*slot, Some(i))
            }
            Kind::Param(i) => {
                let v = value(self.units[self.cur].prog, self.units[self.cur].values, *i);
                match self.units[self.cur].prog.params[*i].ty {
                    Ty::Bool => V::B(self.boolc(v.as_f64() != 0.0)),
                    Ty::Int => V::I(self.int(v.as_f64() as i64)),
                    Ty::Real => V::R(self.f(v.as_f64())),
                    Ty::Complex => {
                        let c = v.as_complex();
                        V::C(self.f(c[0]), self.f(c[1]))
                    }
                    Ty::Color => return Err(()),
                }
            }
            Kind::Sys(s) => self.sys(*s),
            Kind::Conv(inner) => self.conv(inner, e.ty)?,
            Kind::Neg(a) => match self.expr(a)? {
                V::I(x) => V::I(self.b.ins().ineg(x)),
                V::R(x) => V::R(self.b.ins().fneg(x)),
                V::C(r, i) => V::C(self.b.ins().fneg(r), self.b.ins().fneg(i)),
                V::B(_) => return Err(()),
            },
            Kind::Not(a) => {
                let a = self.b(a)?;
                V::B(self.b.ins().icmp_imm_s(IntCC::Equal, a, 0))
            }
            Kind::Arith(op, a, b) => self.arith(*op, a, b, e.ty)?,
            Kind::Pow(a, b) => match e.ty {
                Ty::Real => {
                    let (a, b) = (self.r(a)?, self.r(b)?);
                    V::R(self.call(h_rpow as *const () as usize, &[types::F64, types::F64], Some(types::F64), &[a, b]).unwrap())
                }
                _ => {
                    let (a, b) = (self.c(a)?, self.c(b)?);
                    let out = self.out_ptr();
                    self.call(
                        h_cpow as *const () as usize,
                        &[types::F64, types::F64, types::F64, types::F64, types::I64],
                        None,
                        &[a.0, a.1, b.0, b.1, out],
                    );
                    self.read_out()
                }
            },
            Kind::PowI(a, n) => match e.ty {
                Ty::Real => {
                    let a = self.r(a)?;
                    V::R(self.rpowi(a, *n))
                }
                _ => {
                    let a = self.c(a)?;
                    let (r, i) = self.cpowi(a, *n);
                    V::C(r, i)
                }
            },
            // A constant exponent (a parameter): the products inline.
            Kind::PowN(a, n) if self.const_int(n).is_some() => {
                let n = self.const_int(n).unwrap().clamp(-64, 64) as i32;
                match e.ty {
                    Ty::Real => {
                        let a = self.r(a)?;
                        V::R(self.rpowi(a, n))
                    }
                    _ => {
                        let a = self.c(a)?;
                        let (r, i) = self.cpowi(a, n);
                        V::C(r, i)
                    }
                }
            }
            Kind::PowN(a, n) => {
                let n = self.i(n)?;
                match e.ty {
                    Ty::Real => {
                        let a = self.r(a)?;
                        V::R(self.call(h_rpowi as *const () as usize, &[types::F64, types::I64], Some(types::F64), &[a, n]).unwrap())
                    }
                    _ => {
                        let a = self.c(a)?;
                        let out = self.out_ptr();
                        self.call(h_cpowi as *const () as usize, &[types::F64, types::F64, types::I64, types::I64], None, &[a.0, a.1, n, out]);
                        self.read_out()
                    }
                }
            }
            Kind::Cmp(op, a, b) => {
                let op = *op;
                match a.ty {
                    Ty::Int => {
                        let (a, b) = (self.i(a)?, self.i(b)?);
                        let cc = match op {
                            Cmp::Lt => IntCC::SignedLessThan,
                            Cmp::Gt => IntCC::SignedGreaterThan,
                            Cmp::Le => IntCC::SignedLessThanOrEqual,
                            Cmp::Ge => IntCC::SignedGreaterThanOrEqual,
                            Cmp::Eq => IntCC::Equal,
                            Cmp::Ne => IntCC::NotEqual,
                        };
                        V::B(self.b.ins().icmp(cc, a, b))
                    }
                    Ty::Real => {
                        let (a, b) = (self.r(a)?, self.r(b)?);
                        let cc = match op {
                            Cmp::Lt => FloatCC::LessThan,
                            Cmp::Gt => FloatCC::GreaterThan,
                            Cmp::Le => FloatCC::LessThanOrEqual,
                            Cmp::Ge => FloatCC::GreaterThanOrEqual,
                            Cmp::Eq => FloatCC::Equal,
                            Cmp::Ne => FloatCC::NotEqual,
                        };
                        V::B(self.b.ins().fcmp(cc, a, b))
                    }
                    Ty::Complex => {
                        let (a, b) = (self.c(a)?, self.c(b)?);
                        let er = self.b.ins().fcmp(FloatCC::Equal, a.0, b.0);
                        let ei = self.b.ins().fcmp(FloatCC::Equal, a.1, b.1);
                        let eq = self.b.ins().band(er, ei);
                        V::B(if op == Cmp::Ne { self.b.ins().icmp_imm_s(IntCC::Equal, eq, 0) } else { eq })
                    }
                    Ty::Bool | Ty::Color => return Err(()),
                }
            }
            Kind::And(a, b) | Kind::Or(a, b) => {
                let and = matches!(e.kind, Kind::And(..));
                let res = self.b.declare_var(types::I8);
                let av = self.b(a)?;
                self.b.def_var(res, av);
                let (other, end) = (self.b.create_block(), self.b.create_block());
                if and {
                    self.b.ins().brif(av, other, &[], end, &[]);
                } else {
                    self.b.ins().brif(av, end, &[], other, &[]);
                }
                self.b.switch_to_block(other);
                let bv = self.b(b)?;
                self.b.def_var(res, bv);
                self.b.ins().jump(end, &[]);
                self.b.switch_to_block(end);
                V::B(self.b.use_var(res))
            }
            Kind::Call(func, args) => self.call_fn(*func, args, e.ty)?,
            Kind::CallParam(i, a) => {
                let func = func_choice(self.units[self.cur].prog, self.units[self.cur].values, *i);
                let a = self.c(a)?;
                self.complex_fn(func, a)?
            }
            Kind::RandomInt(a) => {
                let a = self.i(a)?;
                V::I(self.call(h_hash as *const () as usize, &[types::I64], Some(types::I64), &[a]).unwrap())
            }
            Kind::Srand(a) => {
                let a = self.i(a)?;
                let out = self.out_ptr();
                let frame = self.units[self.cur].frame;
                self.call(h_srand as *const () as usize, &[types::I64, types::I64, types::I64], None, &[frame, a, out]);
                self.read_out()
            }
            Kind::Deriv(a, v) => {
                let (prog, values) = (self.units[self.cur].prog, self.units[self.cur].values);
                let d = super::deriv::derivative(a, *v, &|i| func_choice(prog, values, i));
                self.expr(&d)?
            }
            Kind::ColorOp(..) | Kind::MergeParam(..) => return Err(()),
        })
    }

    /// The value of a real expression known at compile time (literals and parameters).
    fn const_real(&self, e: &Expr) -> Option<f64> {
        match &e.kind {
            Kind::Real(v) => Some(*v),
            Kind::Param(i) if self.units[self.cur].prog.params[*i].ty == Ty::Real => {
                Some(value(self.units[self.cur].prog, self.units[self.cur].values, *i).as_f64())
            }
            Kind::Conv(a) if a.ty == Ty::Int => self.const_int(a).map(|i| i as f64),
            _ => None,
        }
    }

    /// The value of a condition known at compile time (comparisons of literals and parameters),
    /// evaluated as the closures do.
    fn const_bool(&self, e: &Expr) -> Option<bool> {
        match &e.kind {
            Kind::Bool(b) => Some(*b),
            Kind::Param(i) if self.units[self.cur].prog.params[*i].ty == Ty::Bool => {
                Some(value(self.units[self.cur].prog, self.units[self.cur].values, *i).as_f64() != 0.0)
            }
            Kind::Not(a) => self.const_bool(a).map(|b| !b),
            Kind::And(a, b) => Some(self.const_bool(a)? && self.const_bool(b)?),
            Kind::Or(a, b) => Some(self.const_bool(a)? || self.const_bool(b)?),
            Kind::Cmp(op, a, b) => match a.ty {
                Ty::Int => Some(super::cpu::cmp_ord(*op, self.const_int(a)?.cmp(&self.const_int(b)?))),
                Ty::Real => Some(super::cpu::cmp_f(*op, self.const_real(a)?, self.const_real(b)?)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The value of an int expression known at compile time (literals and parameters).
    fn const_int(&self, e: &Expr) -> Option<i64> {
        match &e.kind {
            Kind::Int(i) => Some(*i),
            Kind::Param(i) if self.units[self.cur].prog.params[*i].ty == Ty::Int => {
                Some(value(self.units[self.cur].prog, self.units[self.cur].values, *i).as_f64() as i64)
            }
            _ => None,
        }
    }

    fn sys(&mut self, s: Sys) -> V {
        type F = Frame<f64>;
        let sv = self.units[self.cur].sysv;
        match (s, sv.zprev, sv.numiter, sv.lastsqr, sv.z) {
            (Sys::ZPrev, Some((r, i)), ..) | (Sys::Z, .., Some((r, i))) => return V::C(self.b.use_var(r), self.b.use_var(i)),
            (Sys::NumIter, _, Some(n), ..) => return V::I(self.b.use_var(n)),
            (Sys::LastSqr, _, _, Some(l), _) => return V::R(self.b.use_var(l)),
            _ => {}
        }
        match s {
            Sys::Pixel => self.frame_c(offset_of!(F, pixel)),
            Sys::C => self.frame_c(offset_of!(F, c)),
            Sys::ZPrev => self.frame_c(offset_of!(F, zprev)),
            Sys::Center => self.frame_c(offset_of!(F, center)),
            Sys::Z => self.frame_c(offset_of!(F, zcur)),
            Sys::LastSqr => V::R(self.frame_f(offset_of!(F, lastsqr))),
            Sys::Magn => V::R(self.frame_f(offset_of!(F, magn))),
            Sys::Angle => V::R(self.frame_f(offset_of!(F, angle))),
            Sys::X => V::I(self.frame_i(offset_of!(F, px))),
            Sys::Y => V::I(self.frame_i(offset_of!(F, py))),
            Sys::Width => V::I(self.frame_i(offset_of!(F, width))),
            Sys::Height => V::I(self.frame_i(offset_of!(F, height))),
            Sys::MaxIt => V::I(self.frame_i(offset_of!(F, maxit))),
            Sys::NumIter => V::I(self.frame_i(offset_of!(F, numiter))),
            Sys::IsMand => V::B(self.b.ins().load(types::I8, mem(), self.units[self.cur].frame, offset_of!(F, ismand) as i32)),
            Sys::ScreenPixel | Sys::ScreenMax => {
                let (a, b) =
                    if s == Sys::ScreenPixel { (offset_of!(F, px), offset_of!(F, py)) } else { (offset_of!(F, width), offset_of!(F, height)) };
                let (x, y) = (self.frame_i(a), self.frame_i(b));
                V::C(self.b.ins().fcvt_from_sint(types::F64, x), self.b.ins().fcvt_from_sint(types::F64, y))
            }
            Sys::P3(a) => V::R(self.frame_f(offset_of!(F, p3) + a as usize * 8)),
            Sys::C3(a) => V::R(self.frame_f(offset_of!(F, c3) + a as usize * 8)),
            Sys::Random => {
                let out = self.out_ptr();
                let frame = self.units[self.cur].frame;
                self.call(h_random as *const () as usize, &[types::I64, types::I64], None, &[frame, out]);
                self.read_out()
            }
        }
    }

    fn conv(&mut self, inner: &Expr, to: Ty) -> Result<V, ()> {
        let from = self.expr(inner)?;
        Ok(match (from, to) {
            (V::B(a), Ty::Int) => V::I(self.b.ins().uextend(types::I64, a)),
            (V::B(a), Ty::Real) => {
                let i = self.b.ins().uextend(types::I64, a);
                V::R(self.b.ins().fcvt_from_sint(types::F64, i))
            }
            (V::B(a), Ty::Complex) => {
                let i = self.b.ins().uextend(types::I64, a);
                let re = self.b.ins().fcvt_from_sint(types::F64, i);
                V::C(re, self.f(0.0))
            }
            (V::I(a), Ty::Bool) => V::B(self.b.ins().icmp_imm_s(IntCC::NotEqual, a, 0)),
            (V::I(a), Ty::Real) => V::R(self.b.ins().fcvt_from_sint(types::F64, a)),
            (V::I(a), Ty::Complex) => {
                let re = self.b.ins().fcvt_from_sint(types::F64, a);
                V::C(re, self.f(0.0))
            }
            (V::R(a), Ty::Bool) => {
                let z = self.f(0.0);
                V::B(self.b.ins().fcmp(FloatCC::NotEqual, a, z))
            }
            (V::R(a), Ty::Int) => V::I(self.b.ins().fcvt_to_sint_sat(types::I64, a)),
            (V::R(a), Ty::Complex) => V::C(a, self.f(0.0)),
            (V::C(re, _), Ty::Bool) => {
                let z = self.f(0.0);
                V::B(self.b.ins().fcmp(FloatCC::NotEqual, re, z))
            }
            (V::C(re, _), Ty::Int) => V::I(self.b.ins().fcvt_to_sint_sat(types::I64, re)),
            (V::C(re, _), Ty::Real) => V::R(re),
            (same, _) => same,
        })
    }

    fn arith(&mut self, op: Arith, a: &Expr, b: &Expr, ty: Ty) -> Result<V, ()> {
        Ok(match ty {
            Ty::Int => {
                let (a, b) = (self.i(a)?, self.i(b)?);
                V::I(match op {
                    Arith::Add => self.b.ins().iadd(a, b),
                    Arith::Sub => self.b.ins().isub(a, b),
                    Arith::Mul => self.b.ins().imul(a, b),
                    Arith::Div | Arith::Mod => {
                        // d == 0 gives 0; d == -1 wraps (no trap on MIN / -1).
                        let isz = self.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
                        let ism1 = self.b.ins().icmp_imm_s(IntCC::Equal, b, -1);
                        let special = self.b.ins().bor(isz, ism1);
                        let one = self.int(1);
                        let d = self.b.ins().select(special, one, b);
                        let zero = self.int(0);
                        if op == Arith::Div {
                            let q = self.b.ins().sdiv(a, d);
                            let neg = self.b.ins().ineg(a);
                            let q = self.b.ins().select(ism1, neg, q);
                            self.b.ins().select(isz, zero, q)
                        } else {
                            let r = self.b.ins().srem(a, d);
                            self.b.ins().select(special, zero, r)
                        }
                    }
                })
            }
            Ty::Real => {
                let (a, b) = (self.r(a)?, self.r(b)?);
                V::R(match op {
                    Arith::Add => self.b.ins().fadd(a, b),
                    Arith::Sub => self.b.ins().fsub(a, b),
                    Arith::Mul => self.b.ins().fmul(a, b),
                    Arith::Div => self.b.ins().fdiv(a, b),
                    Arith::Mod => self.fmod(a, b),
                })
            }
            _ => {
                let (a, b) = (self.c(a)?, self.c(b)?);
                let (r, i) = match op {
                    Arith::Add => (self.b.ins().fadd(a.0, b.0), self.b.ins().fadd(a.1, b.1)),
                    Arith::Sub => (self.b.ins().fsub(a.0, b.0), self.b.ins().fsub(a.1, b.1)),
                    Arith::Mul => self.cmul(a, b),
                    Arith::Div | Arith::Mod => self.cdiv(a, b),
                };
                V::C(r, i)
            }
        })
    }

    fn call_fn(&mut self, func: Func, args: &[Expr], ty: Ty) -> Result<V, ()> {
        Ok(match func {
            Func::Atan2 | Func::Min | Func::Max => {
                let (a, b) = (self.r(&args[0])?, self.r(&args[1])?);
                V::R(match func {
                    Func::Atan2 => self.atan2(a, b),
                    Func::Min => {
                        let lt = self.b.ins().fcmp(FloatCC::LessThan, b, a);
                        self.b.ins().select(lt, b, a)
                    }
                    _ => {
                        let gt = self.b.ins().fcmp(FloatCC::GreaterThan, b, a);
                        self.b.ins().select(gt, b, a)
                    }
                })
            }
            Func::Noise | Func::Perlin | Func::Voronoi => {
                let (x, y) = self.c(&args[0])?;
                let k = func_index(func)?;
                let fk = self.b.ins().iconst(types::I32, k);
                V::R(self.call(h_noise as *const () as usize, &[types::I32, types::F64, types::F64], Some(types::F64), &[fk, x, y]).unwrap())
            }
            Func::Real | Func::Imag | Func::Cabs | Func::Norm | Func::Arg => {
                let (re, im) = self.c(&args[0])?;
                V::R(match func {
                    Func::Real => re,
                    Func::Imag => im,
                    Func::Cabs => {
                        let n = self.cnorm((re, im));
                        self.b.ins().sqrt(n)
                    }
                    Func::Norm => self.cnorm((re, im)),
                    _ => self.atan2(im, re),
                })
            }
            _ if ty == Ty::Real => {
                let x = self.r(&args[0])?;
                V::R(self.real_fn(func, x)?)
            }
            _ => {
                let z = self.c(&args[0])?;
                self.complex_fn(func, z)?
            }
        })
    }

    /// `cpu::real_fn`: the cheap cases inline, the rest through the library.
    fn real_fn(&mut self, func: Func, x: Value) -> Result<Value, ()> {
        Ok(match func {
            Func::Abs => self.b.ins().fabs(x),
            Func::Sqr => self.b.ins().fmul(x, x),
            Func::Recip => {
                let one = self.f(1.0);
                self.b.ins().fdiv(one, x)
            }
            Func::Conj | Func::Ident => x,
            Func::Floor => self.b.ins().floor(x),
            Func::Ceil => self.b.ins().ceil(x),
            Func::Trunc => self.b.ins().trunc(x),
            Func::Zero => self.f(0.0),
            _ => self.rfn_call(func, x)?,
        })
    }

    /// `cpu::complex_fn`: the cheap cases inline, the rest through the library.
    fn complex_fn(&mut self, func: Func, (re, im): (Value, Value)) -> Result<V, ()> {
        let (r, i) = match func {
            Func::Ident => (re, im),
            Func::Zero => (self.f(0.0), self.f(0.0)),
            Func::Conj => (re, self.b.ins().fneg(im)),
            Func::Flip => (im, re),
            Func::Sqr => self.csqr((re, im)),
            Func::Abs => (self.b.ins().fabs(re), self.b.ins().fabs(im)),
            Func::Floor => (self.b.ins().floor(re), self.b.ins().floor(im)),
            Func::Ceil => (self.b.ins().ceil(re), self.b.ins().ceil(im)),
            Func::Trunc => (self.b.ins().trunc(re), self.b.ins().trunc(im)),
            Func::Recip => self.crecip((re, im)),
            Func::Real => (re, self.f(0.0)),
            Func::Imag => (im, self.f(0.0)),
            Func::Norm => (self.cnorm((re, im)), self.f(0.0)),
            Func::Cabs => {
                let n = self.cnorm((re, im));
                (self.b.ins().sqrt(n), self.f(0.0))
            }
            _ => return self.cfn_call(func, re, im),
        };
        Ok(V::C(r, i))
    }
}

/// Runs `e` (a fractal, coloring or transformation) with closures and with native code at 25
/// points of its view (colorings on the orbits of `fractal`) and compares the bits: `Ok(false)`
/// when it gets no native code, an error naming the first difference. Development check
/// (tests, `examples/jit_check.rs`).
pub fn compare(e: &super::library::Entry, fractal: &Compiled<f64>) -> Result<bool, String> {
    use super::ast::ProgramKind;
    use super::cpu::Hook;
    fn same(a: f64, b: f64) -> bool {
        a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
    }
    if !matches!(e.kind, ProgramKind::Fractal | ProgramKind::Coloring | ProgramKind::Transform) {
        return Ok(false);
    }
    let p = e.program().map_err(|err| format!("{}: {err}", e.id))?;
    let plain = Compiled::<f64>::new(&p, &[]);
    let fast = Compiled::<f64>::new(&p, &[]).native(&p, &[]);
    if !fast.is_native() {
        return Ok(false);
    }
    let (mut f1, mut f2) = (plain.frame(), fast.frame());
    let (center, radius) = (e.view.center, e.view.radius.max(1e-3));
    for k in 0..25 {
        let (dx, dy) = ((k % 5) as f64 / 2.0 - 1.0, (k / 5) as f64 / 2.0 - 1.0);
        let px = C64::new(center[0] + dx * radius, center[1] + dy * radius);
        for f in [&mut f1, &mut f2] {
            f.pixel = px;
            f.c = px;
            f.ismand = k % 3 != 0;
            f.px = k;
            f.py = 2 * k;
            f.width = 64;
            f.height = 48;
        }
        match e.kind {
            ProgramKind::Transform => {
                let (a, sa) = plain.transform(&mut f1, px);
                let (b, sb) = fast.transform(&mut f2, px);
                if !(same(a.re, b.re) && same(a.im, b.im) && sa == sb) {
                    return Err(format!("{}: {a:?} {b:?}", e.id));
                }
            }
            ProgramKind::Coloring => {
                let mut ff = fractal.frame();
                ff.pixel = px;
                ff.c = px;
                let mut out = Vec::new();
                for (k, f) in [(&plain, &mut f1), (&fast, &mut f2)] {
                    let o = fractal.run_with(&mut ff, 150, |h| match h {
                        Hook::Init(z) => {
                            f.zcur = z;
                            k.color_init(f, 150);
                        }
                        Hook::Iter(it, z, zp) => {
                            f.zcur = z;
                            k.color_loop(f, it, zp);
                        }
                    });
                    f.zcur = o.z;
                    out.push(k.color_final(f, o.iter, o.zprev));
                }
                if !(same(out[0].0, out[1].0) && out[0].1 == out[1].1) {
                    return Err(format!("{}: {:?} {:?}", e.id, out[0], out[1]));
                }
            }
            _ => {
                // With periodicity checking on every other point, with and without
                // the iteration hook.
                let period = if k % 2 == 0 { 1e-9 } else { 0.0 };
                f1.period = period;
                f2.period = period;
                let (mut h1, mut h2) = (Vec::new(), Vec::new());
                f1.rng.set(7);
                f2.rng.set(7);
                let a = plain.run_with(&mut f1, 300, |h| {
                    if let Hook::Iter(i, z, zp) = h {
                        h1.push((i, z.re.to_bits(), z.im.to_bits(), zp.re.to_bits(), zp.im.to_bits()));
                    }
                });
                let b = fast.run_with(&mut f2, 300, |h| {
                    if let Hook::Iter(i, z, zp) = h {
                        h2.push((i, z.re.to_bits(), z.im.to_bits(), zp.re.to_bits(), zp.im.to_bits()));
                    }
                });
                f2.rng.set(7);
                let c = fast.run(&mut f2, 300);
                let eq = |a: &super::cpu::Orbit<f64>, b: &super::cpu::Orbit<f64>| {
                    [(a.z, b.z), (a.zprev, b.zprev), (a.zprev2, b.zprev2)].iter().all(|(x, y)| same(x.re, y.re) && same(x.im, y.im))
                        && a.iter == b.iter
                        && a.escaped == b.escaped
                };
                if !(eq(&a, &b) && eq(&a, &c) && h1 == h2 && fast.has_orbit_code()) {
                    return Err(format!("{} at {px:?}: {:?} {} / {:?} {} / {:?} {}", e.id, a.z, a.iter, b.z, b.iter, c.z, c.iter));
                }
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_function_table_follows_the_enum() {
        for (k, f) in FUNCS.iter().enumerate() {
            assert_eq!(*f as usize, k, "{f:?}");
        }
    }
}

#[cfg(test)]
mod parity {
    use super::super::ast::ProgramKind;
    use super::super::cpu::Compiled;
    use super::super::library::library;
    use crate::math::complex::C64;

    fn same(a: f64, b: f64) -> bool {
        a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
    }

    /// Every bundled formula, coloring and transformation gives the same bits with native code
    /// as with the closures.
    #[test]
    fn native_code_matches_the_closures() {
        let lib = library();
        let m = lib.get("rfract:Mandelbrot").unwrap().program().unwrap();
        let fractal = Compiled::<f64>::new(&m, &[]);
        let (mut native, mut total, mut bad) = (0, 0, Vec::new());
        for e in &lib.entries {
            if !matches!(e.kind, ProgramKind::Fractal | ProgramKind::Coloring | ProgramKind::Transform) || e.program().is_err() {
                continue;
            }
            total += 1;
            match super::compare(e, &fractal) {
                Ok(true) => native += 1,
                Ok(false) => {}
                Err(msg) => bad.push(msg),
            }
        }
        assert!(bad.is_empty(), "{} differ:\n{}", bad.len(), bad.join("\n"));
        eprintln!("native code for {native} of {total} programs");
        assert!(native * 10 >= total * 8, "native code for only {native} of {total} programs");
    }

    /// Parameter values change the generated code (constant powers, function choices).
    #[test]
    fn parameter_values_match_too() {
        use super::super::ast::ParamValue;
        let lib = library();
        let cases: [(&str, Vec<ParamValue>); 4] = [
            ("rfract:Mandelbrot", vec![ParamValue::Int(5)]),
            ("rfract:Mandelbrot", vec![ParamValue::Int(16), ParamValue::Complex([0.1, 0.2])]),
            ("fractint:fn*fn", vec![ParamValue::Func("cosh".into()), ParamValue::Func("sqr".into())]),
            ("fractint:lambdafn", vec![ParamValue::Complex([1.0, 0.4]), ParamValue::Func("exp".into())]),
        ];
        for (id, values) in cases {
            let p = lib.get(id).unwrap().program().unwrap();
            let mut values = values;
            values.resize(p.params.len(), ParamValue::Int(0));
            // Unset values keep the defaults.
            for (k, v) in values.iter_mut().enumerate() {
                if matches!(v, ParamValue::Int(0)) {
                    *v = p.params[k].default.clone();
                }
            }
            let plain = Compiled::<f64>::new(&p, &values);
            let fast = Compiled::<f64>::new(&p, &values).native(&p, &values);
            assert!(fast.has_orbit_code(), "{id}");
            let (mut f1, mut f2) = (plain.frame(), fast.frame());
            for k in 0..64 {
                let px = C64::new(-1.6 + (k % 8) as f64 * 0.4, -1.4 + (k / 8) as f64 * 0.4);
                for f in [&mut f1, &mut f2] {
                    f.pixel = px;
                    f.c = px;
                }
                let (a, b) = (plain.run(&mut f1, 200), fast.run(&mut f2, 200));
                assert!(same(a.z.re, b.z.re) && same(a.z.im, b.z.im) && a.iter == b.iter, "{id} at {px:?}: {a:?} {b:?}");
            }
        }
    }

    /// The fused loop of a fractal with one or two colorings gives what the hook path gives.
    #[test]
    fn fused_loops_match_the_hook() {
        use super::super::cpu::Hook;
        let lib = library();
        let looped: Vec<_> = lib.colorings().filter(|e| e.program().is_ok_and(|p| !p.body.is_empty())).collect();
        assert!(looped.len() > 10, "{} colorings with loops", looped.len());
        let mut fused_count = 0;
        for id in ["rfract:Mandelbrot", "rfract:Newton", "fractint:barnsleyj1"] {
            let fe = lib.get(id).unwrap();
            let fp = fe.program().unwrap();
            let fractal = Compiled::<f64>::new(&fp, &[]).native(&fp, &[]);
            for (n, e) in looped.iter().enumerate() {
                let other = looped[(n * 7 + 3) % looped.len()];
                for pair in [vec![*e], vec![*e, other]] {
                    let progs: Vec<_> = pair.iter().map(|c| c.program().unwrap()).collect();
                    let plain: Vec<Compiled<f64>> = progs.iter().map(|p| Compiled::new(p, &[])).collect();
                    let fast: Vec<Compiled<f64>> = progs.iter().map(|p| Compiled::new(p, &[]).native(p, &[])).collect();
                    let cols: Vec<_> = fast.iter().zip(&progs).map(|(k, p)| (k, &**p, &[][..])).collect();
                    let Some(code) = fractal.fuse(&fp, &[], &cols) else { continue };
                    fused_count += 1;
                    let mut ff = fractal.frame();
                    let mut f1: Vec<_> = plain.iter().map(|k| k.frame()).collect();
                    let mut f2: Vec<_> = fast.iter().map(|k| k.frame()).collect();
                    for k in 0..16 {
                        let px = C64::new(
                            fe.view.center[0] + ((k % 4) as f64 - 1.5) * 0.5 * fe.view.radius,
                            fe.view.center[1] + ((k / 4) as f64 - 1.5) * 0.5 * fe.view.radius,
                        );
                        for fr in f1.iter_mut().chain(f2.iter_mut()).chain([&mut ff]) {
                            fr.pixel = px;
                            fr.c = px;
                        }
                        // The renderer's hook with closures.
                        let mut pairs: Vec<(&Compiled<f64>, &mut super::super::cpu::Frame<f64>)> = plain.iter().zip(f1.iter_mut()).collect();
                        let a = fractal.run_with(&mut ff, 200, |h| match h {
                            Hook::Init(z) => pairs.iter_mut().for_each(|(k, fr)| {
                                fr.zcur = z;
                                k.color_init(fr, 200);
                            }),
                            Hook::Iter(it, z, zp) => pairs.iter_mut().for_each(|(k, fr)| {
                                fr.zcur = z;
                                k.color_loop(fr, it, zp);
                            }),
                        });
                        let mut pairs2: Vec<(&Compiled<f64>, &mut super::super::cpu::Frame<f64>)> = fast.iter().zip(f2.iter_mut()).collect();
                        let b = fractal.run_fused(&code, &mut ff, 200, &mut pairs2);
                        assert!(same(a.z.re, b.z.re) && same(a.z.im, b.z.im) && a.iter == b.iter && a.escaped == b.escaped, "{id}");
                        for (j, (k1, k2)) in plain.iter().zip(&fast).enumerate() {
                            f1[j].zcur = a.z;
                            f2[j].zcur = b.z;
                            let r1 = k1.color_final(&mut f1[j], a.iter, a.zprev);
                            let r2 = k2.color_final(&mut f2[j], b.iter, b.zprev);
                            assert!(same(r1.0, r2.0) && r1.1 == r2.1, "{id} + {}: {r1:?} {r2:?} at {px:?}", pair[j].id);
                        }
                    }
                }
            }
        }
        assert!(fused_count > 20, "{fused_count} fused loops");
    }
}
