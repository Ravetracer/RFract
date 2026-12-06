// SPDX-License-Identifier: LGPL-3.0-or-later

//! FractInt parameter files (`.par`): `name { key=value … }` entries with the fractal type,
//! its parameters and functions, the view (`corners=` or `center-mag=`), the iteration limit,
//! inside and outside coloring and the 256-color palette (`colors=`). Built-in escape-time
//! types use RFract's FractInt types (`formulas/rfract/fractint.ufm`) or its own formulas;
//! `type=formula` looks the formula up in the user's formula folders. Whatever is approximated
//! or missing is reported in the notes.

use std::collections::BTreeMap;
use std::path::Path;

use super::ImportedImage;
use crate::doc::{Coloring, DensityMode, Document, InsideMethod, Layer, LayerKind, OutsideMethod, Transfer};
use crate::formula::ProgramKind;
use crate::formula::ir::Func;
use crate::formula::library::{Library, library};
use crate::formula::{ParamKind, ParamValue};
use crate::gradient::{Blend, Gradient, Stop};

/// Reads every image of a `.par` file. A palette given as `colors=@file.map` is looked up next
/// to the parameter file.
pub fn read(path: &Path) -> Result<Vec<ImportedImage>, String> {
    let text = super::read_text_lossy(path)?;
    let images = parse(&text, path.parent());
    if images.is_empty() {
        return Err(format!("{}: no images in this parameter file", path.display()));
    }
    Ok(images)
}

/// The images of a parameter file's text (`dir`: where `colors=@file.map` palettes are).
pub fn parse(text: &str, dir: Option<&Path>) -> Vec<ImportedImage> {
    // A line ending in a backslash continues on the next one (long palettes).
    let mut joined = String::with_capacity(text.len());
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let t = l.trim_end();
        if let Some(head) = t.strip_suffix('\\') {
            joined.push_str(head);
            if let Some(next) = lines.peek_mut() {
                *next = next.trim_start();
            }
        } else {
            joined.push_str(t);
            joined.push('\n');
        }
    }
    let lib = library();
    crate::formula::parse::split_entries(&joined)
        .iter()
        .filter_map(|e| {
            let items = items(e.body);
            items.iter().any(|(k, _)| k == "type").then(|| convert(&lib, &e.name, &items, dir))
        })
        .collect()
}

/// `key=value` items of an entry (comments after `;` dropped), keys lowercase.
fn items(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.split(';').next().unwrap_or("");
        for tok in line.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') {
                out.push((k.to_ascii_lowercase(), v.to_string()));
            }
        }
    }
    out
}

fn get<'a>(items: &'a [(String, String)], key: &str) -> Option<&'a str> {
    items.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn nums(v: &str) -> Vec<f64> {
    v.split('/').map(|s| s.trim().parse().unwrap_or(0.0)).collect()
}

/// The 256 colors of a `colors=` value (6-bit channels, `<n>` for n blended colors).
pub fn decode_colors(v: &str) -> Option<Vec<[u8; 3]>> {
    let mut out: Vec<[u8; 3]> = Vec::new();
    let b = v.as_bytes();
    let mut i = 0;
    let mut pending: usize = 0;
    let digit = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'A'..=b'Z' => Some(c - b'A' + 10),
            b'_'..=b'z' => Some(c - b'_' + 36),
            _ => None,
        }
    };
    while i < b.len() {
        if b[i] == b'<' {
            let end = v[i..].find('>')? + i;
            pending = v[i + 1..end].trim().parse().ok()?;
            i = end + 1;
            continue;
        }
        if i + 3 > b.len() {
            return None;
        }
        let c = [digit(b[i])?, digit(b[i + 1])?, digit(b[i + 2])?];
        i += 3;
        if pending > 0 {
            let start = *out.last()?;
            let spread = pending + 1;
            for k in 1..spread {
                out.push(std::array::from_fn(|j| ((k * c[j] as usize + (spread - k) * start[j] as usize + spread / 2) / spread) as u8));
            }
            pending = 0;
        }
        out.push(c);
    }
    if out.is_empty() {
        return None;
    }
    out.truncate(256);
    while out.len() < 256 {
        out.push([40, 40, 40]);
    }
    Some(out.into_iter().map(|c| c.map(|x| ((x as u32 * 255 + 31) / 63) as u8)).collect())
}

/// A gradient with one stop per palette entry, sampled exactly at the entries by the
/// iteration coloring (one entry per iteration).
fn palette_gradient(colors: &[[u8; 3]]) -> Gradient {
    let n = colors.len().max(1) as f64;
    Gradient {
        stops: colors.iter().enumerate().map(|(i, c)| Stop::srgb(i as f64 / n, c[0], c[1], c[2])).collect(),
        blend: Blend::Linear,
        alpha: Vec::new(),
    }
}

/// The standard VGA palette, FractInt's palette when a parameter file names none: the 16 EGA
/// colors, 16 grays, nine 24-step hue circles (three intensities × three saturations) and
/// black.
pub fn vga_palette() -> Vec<[u8; 3]> {
    let six = |v: u32| ((v * 255 + 31) / 63) as u8;
    let mut out: Vec<[u8; 3]> = Vec::with_capacity(256);
    for i in 0..16u32 {
        let hi = if i & 8 != 0 { 21 } else { 0 };
        let mut c = [if i & 4 != 0 { 42 } else { 0 }, if i & 2 != 0 { 42 } else { 0 }, if i & 1 != 0 { 42 } else { 0 }];
        c = c.map(|x| x + hi);
        if i == 6 {
            c = [42, 21, 0];
        }
        out.push(c.map(six));
    }
    for g in [0, 5, 8, 11, 14, 17, 20, 24, 28, 32, 36, 40, 45, 50, 56, 63] {
        out.push([six(g); 3]);
    }
    let levels: [[[u32; 5]; 3]; 3] = [
        [[0, 16, 31, 47, 63], [31, 39, 47, 55, 63], [45, 49, 54, 58, 63]],
        [[0, 7, 14, 21, 28], [14, 17, 21, 24, 28], [20, 22, 24, 26, 28]],
        [[0, 4, 8, 12, 16], [8, 10, 12, 14, 16], [11, 12, 13, 15, 16]],
    ];
    // Blue, magenta, red, yellow, green, cyan, back to blue: (r, g, b) level indices.
    let mut circle: Vec<[usize; 3]> = Vec::with_capacity(24);
    for k in 0..4 {
        circle.push([k, 0, 4]);
    }
    for k in 0..4 {
        circle.push([4, 0, 4 - k]);
    }
    for k in 0..4 {
        circle.push([4, k, 0]);
    }
    for k in 0..4 {
        circle.push([4 - k, 4, 0]);
    }
    for k in 0..4 {
        circle.push([0, 4, k]);
    }
    for k in 0..4 {
        circle.push([0, 4 - k, 4]);
    }
    for intensity in &levels {
        for l in intensity {
            for c in &circle {
                out.push([six(l[c[0]]), six(l[c[1]]), six(l[c[2]])]);
            }
        }
    }
    out.resize(256, [0, 0, 0]);
    out
}

fn default_gradient() -> Gradient {
    palette_gradient(&vga_palette())
}

/// Attractor formulas whose parameters do not follow FractInt's order one to one.
const OWN_LAYOUT: [&str; 4] =
    ["rfract-attractor:Bifurcation", "rfract-attractor:InverseJulia", "rfract-attractor:MandelCloud", "rfract-attractor:Dynamic"];

/// FractInt types whose formulas leave the palette position in z (colored by "Value of z").
const Z_PALETTE: [&str; 5] = ["fractint:lyapunov", "fractint:circle", "fractint:complexbasin", "fractint:escher_julia", "fractint:frothybasin"];

/// Library formula of a FractInt type: (id, Julia mode with seed p1).
fn type_formula(lib: &Library, t: &str) -> Option<(String, bool)> {
    let t = t.trim_start_matches('*').to_ascii_lowercase();
    // Floating-point variants compute the same set.
    let base = t.strip_suffix("fp").filter(|b| lib.get(&format!("fractint:{b}")).is_some() || ["mandel", "julia"].contains(b)).unwrap_or(&t);
    Some(match base {
        "mandel" => ("rfract:Mandelbrot".into(), false),
        "julia" => ("rfract:Mandelbrot".into(), true),
        "magnet1m" => ("rfract:Magnet1".into(), false),
        "magnet1j" => ("rfract:Magnet1".into(), true),
        "magnet2m" => ("rfract:Magnet2".into(), false),
        "magnet2j" => ("rfract:Magnet2".into(), true),
        "newton" | "newtbasin" => ("rfract:Newton".into(), false),
        "manzpower" => ("fractint:mandelzpower".into(), false),
        // Every pixel's orbit drawn as points (density layer, see `orbit_type`).
        "popcorn" => ("fractint:popcornjul".into(), false),
        "tim's_error" => ("fractint:tims_error".into(), false),
        // Orbit types: RFract's attractors as density layers.
        "icons" => ("rfract-attractor:SymmetricIcon".into(), false),
        "icons3d" => ("rfract-attractor:Icon3D".into(), false),
        "henon" => ("rfract-attractor:Henon".into(), false),
        "lorenz" | "lorenz3d" | "lorenz3d1" | "lorenz3d3" | "lorenz3d4" => ("rfract-attractor:Lorenz3D".into(), false),
        "rossler3d" => ("rfract-attractor:Rossler3D".into(), false),
        "pickover" => ("rfract-attractor:Pickover3D".into(), false),
        "kamtorus" | "kamtorus3d" => ("rfract-attractor:Kamtorus".into(), false),
        "julia_inverse" => ("rfract-attractor:InverseJulia".into(), false),
        "mandelcloud" => ("rfract-attractor:MandelCloud".into(), false),
        "dynamic" => ("rfract-attractor:Dynamic".into(), false),
        "bifurcation" | "biflambda" | "bif+sinpi" | "bif=sinpi" | "bifstewart" | "bifmay" => ("rfract-attractor:Bifurcation".into(), false),
        "latoocarfian" => ("rfract-attractor:Latoocarfian".into(), false),
        "martin" => ("rfract-attractor:Martin".into(), false),
        "chip" => ("rfract-attractor:Chip".into(), false),
        "quadruptwo" => ("rfract-attractor:Quadruptwo".into(), false),
        "threeply" => ("rfract-attractor:Threeply".into(), false),
        "hopalong" => ("rfract-attractor:Hopalong".into(), false),
        "gingerbreadman" => ("rfract-attractor:Gingerbreadman".into(), false),
        other if lib.get(&format!("fractint:{other}")).is_some() => (format!("fractint:{other}"), false),
        _ => return None,
    })
}

/// The corners (top left, bottom right, bottom left) of a `center-mag=` view with an x
/// magnification factor and skew, as FractInt converts them (4:3 screen).
fn center_mag_corners(cx: f64, cy: f64, mag: f64, xmag: f64, rotation: f64, skew: f64) -> [[f64; 2]; 3] {
    let h = 1.0 / mag.max(1e-300);
    let w = h / (0.75 * xmag);
    let t = skew.to_radians().tan();
    let (s, c) = rotation.to_radians().sin_cos();
    let turn = |x: f64, y: f64| [x * c + y * s + cx, -x * s + y * c + cy];
    [turn(-w + h * t, h), turn(w - h * t, -h), turn(-w - h * t, -h)]
}

/// FractInt types drawn from a file of their own (`.ifs`, `.l`).
fn is_file_type(t: &str) -> bool {
    matches!(t.trim_start_matches('*').to_ascii_lowercase().as_str(), "ifs" | "lsystem")
}

/// FractInt's 3D view of the orbit types (`rotation=`, `perspective=`): the rotation, and the
/// shift that centers the first points of FractInt's own orbit (and puts the nearest at depth
/// 0), found by running the formula from FractInt's start point.
struct View3d {
    rot: [f64; 3],
    perspective: f64,
    waste: u32,
    start: [f64; 2],
}

/// The orbit's points as FractInt's view transform sees them: (x, y, z) per step.
fn orbit_points(l: &Layer, start: [f64; 2], steps: u32) -> Vec<[f64; 3]> {
    use crate::formula::cpu::Hook;
    let run = |xrot: f64| -> Vec<[f64; 2]> {
        let mut params = l.params.clone();
        for (k, v) in [("xrot", xrot), ("yrot", 0.0), ("zrot", 0.0), ("shiftz", 0.0), ("eye", 0.0)] {
            params.insert(k.into(), ParamValue::Float(v));
        }
        params.insert("shift".into(), ParamValue::Complex([0.0, 0.0]));
        let Ok(prog) = crate::render::Prog::resolve(&l.formula, &params, ProgramKind::Fractal) else { return Vec::new() };
        let k = prog.compiled::<f64>();
        let mut f = k.frame();
        f.pixel = crate::math::complex::Cx::new(start[0], start[1]);
        f.c = f.pixel;
        let mut out = Vec::new();
        k.run_with(&mut f, steps, |h| {
            if let Hook::Iter(_, z, _) = h {
                out.push([z.re, z.im]);
            }
        });
        out
    };
    // Seen from the front: (x, y); turned by 90° about x: (x, z).
    let (front, side) = (run(0.0), run(90.0));
    front.iter().zip(&side).map(|(a, b)| [a[0], a[1], b[1]]).collect()
}

/// FractInt's view matrix applied to a point: rotations about x, y, z (degrees), row vector.
fn rotate(p: [f64; 3], rot: [f64; 3]) -> [f64; 3] {
    let [a, b, c] = rot.map(f64::to_radians);
    let (x, y, z) = (p[0], p[1] * a.cos() + p[2] * a.sin(), p[2] * a.cos() - p[1] * a.sin());
    let (x, z) = (x * b.cos() - z * b.sin(), x * b.sin() + z * b.cos());
    [x * c.cos() + y * c.sin(), y * c.cos() - x * c.sin(), z]
}

impl View3d {
    /// Sets the view parameters of layer `l` (its formula and parameters already chosen).
    fn apply(&self, l: &mut Layer) {
        let pts = orbit_points(l, self.start, self.waste);
        // FractInt's extents: a value that sets a new minimum is not checked as a maximum.
        let (mut lo, mut hi) = ([100000.0f64; 3], [-100000.0f64; 3]);
        for p in pts.iter().map(|p| rotate(*p, self.rot)) {
            for i in 0..3 {
                if p[i] < lo[i] {
                    lo[i] = p[i];
                } else if p[i] > hi[i] {
                    hi[i] = p[i];
                }
            }
        }
        let (shift, shiftz, eye) = if pts.is_empty() {
            ([0.0; 2], 0.0, 0.0)
        } else {
            ([-(lo[0] + hi[0]) / 2.0, -(lo[1] + hi[1]) / 2.0], -hi[2], (lo[2] - hi[2]) * self.perspective / 100.0)
        };
        for (k, v) in [("xrot", self.rot[0]), ("yrot", self.rot[1]), ("zrot", self.rot[2]), ("shiftz", shiftz), ("eye", eye)] {
            l.params.insert(k.into(), ParamValue::Float(v));
        }
        l.params.insert("shift".into(), ParamValue::Complex(shift));
    }
}

/// Settings of FractInt's orbit types beyond the formula's parameters: the 3D view, the start
/// region and warm-up of the density layer, grids of start points, bifurcation filters.
fn orbit_type(t: &str, items: &[(String, String)], given: Option<&[f64]>, rect: [f64; 4], l: &mut Layer, notes: &mut Vec<String>) {
    let p = |k: usize, default: f64| given.map(|g| g.get(k).copied().unwrap_or(0.0)).unwrap_or(default);
    let rotation = get(items, "rotation").map(nums).filter(|r| r.len() == 3).map(|r| [r[0], r[1], r[2]]).unwrap_or([60.0, 30.0, 0.0]);
    let perspective = get(items, "perspective").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let near = |x: f64, y: f64| [x - 1e-3, y - 1e-3, x + 1e-3, y + 1e-3];
    let three_d = |waste: u32, start: [f64; 2]| View3d { rot: rotation, perspective, waste, start };
    let d = &mut l.density;
    let mut view: Option<View3d> = None;
    match t {
        "henon" => (d.region, d.warmup) = (near(1.0, 1.0), 100),
        "lorenz" | "lorenz3d" | "lorenz3d1" | "lorenz3d3" | "lorenz3d4" => {
            let lobes = match t {
                "lorenz3d1" => 1,
                "lorenz3d3" => 3,
                "lorenz3d4" => 4,
                _ => 2,
            };
            l.params.insert("lobes".into(), ParamValue::Int(lobes));
            let waste = if lobes == 2 { 100 } else { 750 };
            (d.region, d.warmup) = (near(1.0, 1.0), waste);
            if t == "lorenz" {
                // The plane of x and z, without FractInt's 3D view.
                for (k, v) in [("xrot", 90.0), ("yrot", 0.0), ("zrot", 0.0), ("shiftz", 0.0), ("eye", 0.0)] {
                    l.params.insert(k.into(), ParamValue::Float(v));
                }
            } else {
                view = Some(three_d(waste, [1.0, 1.0]));
            }
        }
        "rossler3d" => {
            (d.region, d.warmup) = (near(1.0, 1.0), 500);
            view = Some(three_d(500, [1.0, 1.0]));
        }
        "pickover" => {
            (d.region, d.warmup) = (near(1.0, 1.0), 100);
            view = Some(three_d(100, [1.0, 1.0]));
        }
        "icons3d" => {
            (d.region, d.warmup) = (near(0.01, 0.003), 2000);
            view = Some(three_d(2000, [0.01, 0.003]));
        }
        "kamtorus" | "kamtorus3d" => {
            // Every orbit's start comes from the region's x; FractInt's own first points all
            // lie at the origin, so its view needs no shift.
            let stop = p(2, 1.5);
            d.region = [0.0, 0.0, stop.max(0.0), 0.0];
            d.warmup = 0;
            l.max_iter = p(3, 150.0).max(1.0) as u32 + 1;
            let r = if t == "kamtorus3d" { rotation } else { [0.0; 3] };
            for (k, v) in [("xrot", r[0]), ("yrot", r[1]), ("zrot", r[2]), ("shiftz", 0.0), ("eye", 0.0)] {
                l.params.insert(k.into(), ParamValue::Float(v));
            }
        }
        "frothybasin" if given.is_some_and(|g| g.len() < 3) => {
            // Files from before FractInt 18.20: the first parameter counts the basins (3 or 6),
            // the constant a is fixed.
            let twice = matches!(p(0, 1.0) as i64, 2 | 6);
            l.params.insert("p1".into(), ParamValue::Complex([if twice { 2.0 } else { 1.0 }, if p(1, 0.0) != 0.0 { 1.0 } else { 0.0 }]));
            l.params.insert("p2".into(), ParamValue::Complex([1.02871376822, 0.0]));
        }
        "julia_inverse" => {
            l.params.insert("c".into(), ParamValue::Complex([p(0, -0.11), p(1, 0.6557)]));
            (d.region, d.warmup) = (rect, 20);
        }
        "mandelcloud" | "dynamic" => {
            // FractInt starts one orbit per cell of an n × n grid over the view.
            let n = p(0, 50.0).abs().max(1.0);
            l.params.insert("origin".into(), ParamValue::Complex([rect[0], rect[3]]));
            l.params.insert("step".into(), ParamValue::Complex([(rect[2] - rect[0]) / n, -(rect[3] - rect[1]) / n]));
            (d.region, d.warmup) = (rect, 0);
            if t == "dynamic" {
                let dt = p(1, 0.1);
                l.params.insert("dt".into(), ParamValue::Float(dt));
                l.params.insert("euler".into(), ParamValue::Bool(dt < 0.0));
                l.params.insert("a".into(), ParamValue::Float(p(2, 1.0)));
                l.params.insert("b".into(), ParamValue::Float(p(3, 3.0)));
            }
            if p(0, 50.0) < 0.0 {
                notes.push("The orbits are drawn as points, not connected by lines.".into());
            }
        }
        "bifurcation" | "biflambda" | "bif+sinpi" | "bif=sinpi" | "bifstewart" | "bifmay" => {
            let model = ["bifurcation", "biflambda", "bif+sinpi", "bif=sinpi", "bifstewart", "bifmay"].iter().position(|m| *m == t).unwrap_or(0);
            l.params.insert("model".into(), ParamValue::Int(model as i64));
            let filter = if p(0, 0.0) > 0.0 {
                p(0, 0.0) as u32
            } else if model == 5 {
                300
            } else {
                1000
            };
            let seed = if p(1, 0.0) != 0.0 {
                p(1, 0.0)
            } else if model == 5 {
                0.9
            } else {
                0.66
            };
            l.params.insert("seed".into(), ParamValue::Float(seed));
            if model == 5 {
                l.params.insert("beta".into(), ParamValue::Int((p(2, 5.0) as i64).max(2)));
            }
            // The sin(πp) models default to sin, the others to the identity.
            if get(items, "function").is_none() && (model == 2 || model == 3) {
                l.params.insert("fn1".into(), ParamValue::Func("sin".into()));
            }
            // The rates span the view's width; every rate settles for the filter cycles first.
            d.region = [rect[0], 0.0, rect[2], 0.0];
            d.warmup = filter;
            l.max_iter = l.max_iter.saturating_add(filter);
            notes.push("Bifurcation counts are tone-mapped (FractInt colors a pixel by its count of hits).".into());
        }
        "popcorn" => {
            // Every pixel's orbit, drawn as points.
            l.kind = LayerKind::Density;
            d.mode = DensityMode::Attractor;
            (d.region, d.warmup) = (rect, 0);
            notes.push("The orbits are counted per pixel; FractInt colors each orbit by the row it starts on.".into());
        }
        _ => {}
    }
    if let Some(v) = view {
        v.apply(l);
    }
    // FractInt runs these orbits without a limit: every orbit settles, then draws at least
    // 2000 points.
    if matches!(t, "henon" | "lorenz" | "lorenz3d" | "lorenz3d1" | "lorenz3d3" | "lorenz3d4" | "rossler3d" | "pickover" | "icons3d") {
        l.max_iter = l.density.warmup + l.max_iter.max(2000);
    }
    if get(items, "stereo").is_some_and(|v| v != "0") {
        notes.push("The stereo view (red and blue glasses) is shown as one image.".into());
    }
}

/// FractInt's IFS and L-system types: the system comes from the file named in the entry
/// (`ifsfile=`/`ifs=`, `lfile=`/`lname=`), looked up like palettes.
fn file_type(
    t: &str,
    items: &[(String, String)],
    given: Option<&[f64]>,
    dir: Option<&Path>,
    doc: &mut Document,
    l: &mut Layer,
    notes: &mut Vec<String>,
) {
    let (file, entry) = if t == "ifs" {
        (get(items, "ifsfile").unwrap_or("fractint.ifs"), get(items, "ifs").unwrap_or(""))
    } else {
        (get(items, "lfile").unwrap_or("fractint.l"), get(items, "lname").unwrap_or(""))
    };
    let found = find_file(file, dir, if t == "ifs" { "ifs" } else { "lsystem" });
    let Some(path) = found else {
        notes.push(format!(
            "The file {file} was not found (next to the parameter file, in ../{} or in the formula folders).",
            if t == "ifs" { "ifs" } else { "lsystem" }
        ));
        return;
    };
    let images = if t == "ifs" { super::ifs::read(&path) } else { super::lsystem::read(&path) };
    let Some(img) = images.ok().and_then(|v| v.into_iter().find(|i| i.name.eq_ignore_ascii_case(entry))) else {
        notes.push(format!("{file} has no entry {entry}."));
        return;
    };
    notes.extend(img.notes.iter().cloned());
    let Some(src) = img.doc.layers.first() else { return };
    l.kind = LayerKind::Density;
    l.density = src.density.clone();
    l.max_iter = src.max_iter;
    l.density.orbits = src.density.orbits;
    l.outside.gradient = src.outside.gradient.clone();
    doc.image.background = img.doc.image.background;
    if t == "lsystem" {
        // FractInt fits the turtle's drawing to the screen; the order is the first parameter.
        if let Some(order) = given.and_then(|g| g.first()).filter(|o| **o >= 1.0) {
            l.density.lsystem.iterations = (*order as u32).min(16);
        }
        doc.layers = vec![l.clone()];
        crate::render::density::fit_view(doc, &[0]);
        if let Some(fitted) = doc.layers.first() {
            *l = fitted.clone();
        }
    } else {
        // The par's corners frame the IFS; the starts come from the attractor's extent.
        l.density.region = src.density.region;
    }
}

/// A file of an orbit type: next to the parameter file, in a sibling folder `sub` (FractInt's
/// `ifs`, `lsystem`) or in the formula folders.
fn find_file(file: &str, dir: Option<&Path>, sub: &str) -> Option<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(d) = dir {
        dirs.push(d.to_path_buf());
        dirs.push(d.join(sub));
        if let Some(up) = d.parent() {
            dirs.push(up.join(sub));
        }
    }
    for f in crate::formula::library::user_folders() {
        dirs.push(f.join(sub));
        dirs.push(f);
    }
    dirs.into_iter().map(|d| d.join(file)).find(|p| p.is_file())
}

/// A palette file: next to the parameter file, in a `maps` folder beside it or in the formula
/// folders (and their `maps` subfolders).
fn find_map(file: &str, dir: Option<&Path>) -> Option<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(d) = dir {
        dirs.push(d.to_path_buf());
        dirs.push(d.join("maps"));
        if let Some(up) = d.parent() {
            dirs.push(up.join("maps"));
        }
    }
    for f in crate::formula::library::user_folders() {
        dirs.push(f.join("maps"));
        dirs.push(f);
    }
    dirs.into_iter().map(|d| d.join(file)).find(|p| p.is_file())
}

fn convert(lib: &Library, name: &str, items: &[(String, String)], dir: Option<&Path>) -> ImportedImage {
    let mut notes = Vec::new();
    let mut doc = Document::default();
    let mut l = Layer { name: name.to_string(), ..Layer::default() };
    let t = get(items, "type").unwrap_or("mandel");
    // Without `params=` the type keeps its own defaults; with it, missing values are 0.
    let given = get(items, "params").map(nums);
    let p = given.clone().unwrap_or_default();
    let pc = |k: usize| [p.get(2 * k).copied().unwrap_or(0.0), p.get(2 * k + 1).copied().unwrap_or(0.0)];
    let functions: Vec<String> = get(items, "function").map(|f| f.split('/').map(|s| s.trim().to_ascii_lowercase()).collect()).unwrap_or_default();
    l.max_iter = get(items, "maxiter").and_then(|v| v.parse::<f64>().ok()).unwrap_or(150.0).clamp(1.0, 1e9) as u32;

    // The formula and its parameters.
    let resolved = if t.eq_ignore_ascii_case("formula") {
        let file = get(items, "formulafile").unwrap_or("");
        let entry = get(items, "formulaname").unwrap_or("");
        match lib.find_in_file(ProgramKind::Fractal, file, entry) {
            Some(e) if e.program().is_ok() => Some((e.id.clone(), false)),
            Some(e) => {
                notes.push(format!("{file}:{entry} does not compile ({})", e.program().err().map(|x| x.to_string()).unwrap_or_default()));
                None
            }
            None => {
                notes.push(format!("{file}:{entry} is not in your formula folders"));
                None
            }
        }
    } else {
        let r = type_formula(lib, t);
        if r.is_none() && !is_file_type(t) {
            notes.push(format!("The FractInt type '{t}' is not available."));
        }
        r
    };
    match resolved {
        Some((id, julia)) => {
            let program = lib.get(&id).and_then(|e| e.program().ok());
            let mut params: BTreeMap<String, ParamValue> = BTreeMap::new();
            if let Some(prog) = &program {
                let has = |n: &str| prog.params.iter().find(|q| q.name.eq_ignore_ascii_case(n)).map(|q| (q.name.clone(), q.kind));
                for k in 0..4 {
                    if given.is_none() {
                        break;
                    }
                    if let Some((n, ParamKind::Complex)) = has(&format!("p{}", k + 1)) {
                        params.insert(n, ParamValue::Complex(pc(k)));
                    }
                }
                for (k, f) in functions.iter().enumerate() {
                    if let Some((n, ParamKind::Func)) = has(&format!("fn{}", k + 1)) {
                        if Func::by_name(f).is_some() {
                            params.insert(n, ParamValue::Func(f.clone()));
                        } else {
                            notes.push(format!("The function '{f}' is not available; {n} keeps its default."));
                        }
                    }
                }
                if let (Some(b), Some((n, ParamKind::Float))) = (get(items, "bailout").and_then(|v| v.parse::<f64>().ok()), has("bailout")) {
                    params.insert(n, ParamValue::Float(b));
                }
                // RFract's own formulas: the perturbation is the start value, the degree a power.
                if id == "rfract:Mandelbrot" && !julia {
                    params.insert("start".into(), ParamValue::Complex(pc(0)));
                }
                if id == "rfract:Newton" {
                    let degree = if given.is_some() { pc(0)[0] } else { 3.0 };
                    params.insert("power".into(), ParamValue::Int(degree.round().max(2.0) as i64));
                }
            }
            if id.starts_with("rfract-attractor:")
                && let Some(prog) = &program
            {
                // FractInt's parameters in order (a, b, c, d; λ, α, β, γ, ω, degree; dt, a, b, c;
                // angle, step, stop, points), functions as above. The types with their own
                // layout are set up in `orbit_type`.
                if !OWN_LAYOUT.contains(&id.as_str()) {
                    for (q, v) in prog.params.iter().filter(|q| q.kind != ParamKind::Func).zip(&p) {
                        let value = if q.kind == ParamKind::Int { ParamValue::Int(v.round() as i64) } else { ParamValue::Float(*v) };
                        params.insert(q.name.clone(), value);
                    }
                }
                l.kind = LayerKind::Density;
                l.density.mode = DensityMode::Attractor;
                notes.push("The orbit is drawn as a density layer: many orbits counted per pixel (FractInt draws one).".into());
            }
            if julia {
                l.julia = true;
                // FractInt's default Julia constant when the file gives none.
                l.seed = if given.is_some() { pc(0) } else { [0.3, 0.6] };
            }
            l.formula = id;
            l.params = params;
        }
        None if is_file_type(t) => {}
        None => notes.push("The image shows the Mandelbrot set instead.".into()),
    }

    // The view. FractInt shows every view on a 4:3 screen: a view whose corners are not a
    // rotated 4:3 rectangle is stretched, skewed or mirrored.
    let mut aspect = 0.75;
    let mut frame: Option<[[f64; 2]; 3]> = None;
    if let Some(c) = get(items, "corners").map(nums).filter(|c| c.len() >= 4) {
        // Top left (xmin, ymax), bottom right (xmax, ymin), bottom left (x3rd, y3rd).
        let bl = if c.len() >= 6 { [c[4], c[5]] } else { [c[0], c[2]] };
        frame = Some([[c[0], c[3]], [c[1], c[2]], bl]);
    } else if let Some(c) = get(items, "center-mag").map(nums).filter(|c| c.len() >= 3) {
        let xmag = c.get(3).copied().filter(|x| *x != 0.0).unwrap_or(1.0);
        let skew = c.get(5).copied().unwrap_or(0.0);
        doc.view.radius = (1.0 / c[2].max(1e-300)).into();
        doc.view.set_center([c[0], c[1]]);
        // FractInt turns the image by the rotation: the view turns the other way.
        let rotation = c.get(4).copied().unwrap_or(0.0);
        doc.view.rotation = -rotation;
        if (xmag - 1.0).abs() > 1e-9 || skew.abs() > 1e-9 {
            frame = Some(center_mag_corners(c[0], c[1], c[2], xmag, rotation, skew));
        }
    }
    let mut linear: Option<([f64; 2], [f64; 2], [f64; 2])> = None;
    if let Some([tl, br, bl]) = frame {
        let wv = [br[0] - bl[0], br[1] - bl[1]];
        let hv = [tl[0] - bl[0], tl[1] - bl[1]];
        let (w, h) = (wv[0].hypot(wv[1]), hv[0].hypot(hv[1]));
        let center = [(tl[0] + br[0]) / 2.0, (tl[1] + br[1]) / 2.0];
        doc.view.radius = (h / 2.0).max(1e-300).into();
        doc.view.set_center(center);
        let square = w > 0.0
            && h > 0.0
            && ((wv[0] * hv[0] + wv[1] * hv[1]) / (w * h)).abs() < 1e-2
            && wv[0] * hv[1] - wv[1] * hv[0] > 0.0
            && (h / w / 0.75 - 1.0).abs() < 1e-2;
        // Cellular automata draw on the screen's pixels whatever the corners say.
        if square || t.eq_ignore_ascii_case("cellular") {
            doc.view.rotation = wv[1].atan2(wv[0]).to_degrees();
            if w > 0.0 {
                aspect = h / w;
            }
        } else if h > 0.0 {
            // A 4:3 image of height h around the center, mapped onto FractInt's frame.
            doc.view.rotation = 0.0;
            linear = Some((center, [wv[0] * 0.75 / h, wv[1] * 0.75 / h], [hv[0] / h, hv[1] / h]));
        }
    }
    doc.image.width = 1024;
    doc.image.height = ((1024.0 * aspect).round() as u32).clamp(16, 16384);
    if let Some((center, a, b)) = linear {
        if l.kind == LayerKind::Fractal && !is_file_type(t) {
            let mut params = BTreeMap::new();
            params.insert("center".to_string(), ParamValue::Complex(center));
            params.insert("a".to_string(), ParamValue::Complex(a));
            params.insert("b".to_string(), ParamValue::Complex(b));
            l.transforms.push(crate::doc::TransformRef { formula: "rfract-transform:LinearMap".into(), params, enabled: true });
        } else if l.formula == "rfract-attractor:Bifurcation" && a[1] == 0.0 && b[0] == 0.0 && a[0] > 0.0 && b[1] > 0.0 {
            // Rates span the 4:3 image's width; populations are scaled to its height.
            let w = a[0] / 0.75 * doc.view.radius.to_f64() * 2.0;
            doc.view.radius = (w * 3.0 / 8.0).into();
            doc.view.set_center([center[0], center[1] * a[0]]);
            l.params.insert("stretch".into(), ParamValue::Float(a[0]));
        } else {
            // Density layers draw their points unchanged: the whole frame fits undistorted.
            let w = a[0].hypot(a[1]) / 0.75 * doc.view.radius.to_f64() * 2.0;
            doc.view.radius = (doc.view.radius.to_f64().max(w * 0.75 / 2.0)).into();
            doc.view.rotation = a[1].atan2(a[0]).to_degrees();
            notes.push("The stretched or skewed view is shown undistorted, the whole frame in the 4:3 image.".into());
        }
    }
    let half_w = doc.view.radius.to_f64() / aspect;
    let c = doc.view.center_f64();
    let rect = [c[0] - half_w, c[1] - doc.view.radius.to_f64(), c[0] + half_w, c[1] + doc.view.radius.to_f64()];
    let base = t.trim_start_matches('*').to_ascii_lowercase();
    orbit_type(&base, items, given.as_deref(), rect, &mut l, &mut notes);
    if base == "ifs" || base == "lsystem" {
        file_type(&base, items, given.as_deref(), dir, &mut doc, &mut l, &mut notes);
    }

    // Colors: FractInt colors by the iteration count, one palette entry per iteration.
    let gradient = match get(items, "colors") {
        Some(v) if v.starts_with('@') => {
            let file = &v[1..];
            let file = if file.contains('.') { file.to_string() } else { format!("{file}.map") };
            let is_default = file.eq_ignore_ascii_case("default.map");
            match find_map(&file, dir).as_deref().map(crate::gradient_io::import) {
                Some(Ok(mut g)) if !g.is_empty() => g.remove(0).1,
                _ if is_default => default_gradient(),
                _ => {
                    notes.push(format!("The palette file {file} was not found (next to the parameter file, in ../maps or in the formula folders); the default palette stands in."));
                    default_gradient()
                }
            }
        }
        Some(v) => match decode_colors(v) {
            Some(c) => palette_gradient(&c),
            None => {
                notes.push("The palette (colors=) could not be read; a default palette stands in.".into());
                default_gradient()
            }
        },
        None => default_gradient(),
    };
    // The cellular type escapes after state + 1 iterations: palette entry = state.
    let offset = if l.formula == "fractint:cellular" { -1.0 / 256.0 } else { 0.0 };
    let base = Coloring { gradient: gradient.clone(), transfer: Transfer::Linear, density: 1.0 / 256.0, offset, ..Coloring::default() };
    l.outside = base.clone();
    l.outside_method = OutsideMethod::Iterations;
    let outside = get(items, "outside").unwrap_or("iter").to_ascii_lowercase();
    if outside != "iter" && outside.parse::<i64>().is_err() {
        notes.push(format!("outside={outside} is shown as the iteration count."));
    } else if let Ok(k) = outside.parse::<i64>() {
        l.outside_method = OutsideMethod::Solid;
        let c = crate::gradient::lut_sample(&gradient.lut(), (k.rem_euclid(256)) as f64 / 256.0);
        l.outside.solid = [c[0], c[1], c[2]];
    }
    if get(items, "potential").is_some() {
        l.outside_method = OutsideMethod::Smooth;
        notes.push("Continuous potential is shown with smooth coloring.".into());
    }
    if let Some(d) = get(items, "decomp").and_then(|v| v.split('/').next()?.parse::<i64>().ok())
        && d > 0
    {
        l.outside_method = OutsideMethod::Formula;
        l.outside.formula = if d == 2 { "rfract-coloring:BinaryDecomposition".into() } else { "rfract-coloring:Decomposition".into() };
        l.outside.density = 1.0;
    }
    if get(items, "biomorph").is_some_and(|v| v != "-1") {
        notes.push("Biomorph coloring is not supported.".into());
    }
    // Types that compute their palette position into z.
    if Z_PALETTE.contains(&l.formula.as_str()) {
        l.outside_method = OutsideMethod::Formula;
        l.outside.formula = "rfract-coloring:ZValue".into();
        l.outside.density = 1.0;
        let k = get(items, "inside").and_then(|v| v.parse::<f64>().ok()).filter(|k| *k > 0.0).unwrap_or(0.0);
        let c = crate::gradient::lut_sample(&gradient.lut(), k.rem_euclid(256.0) / 256.0);
        l.outside.solid = [c[0], c[1], c[2]];
    }
    let inside = get(items, "inside").unwrap_or("maxiter").to_ascii_lowercase();
    l.inside = Coloring { density: 1.0, ..base };
    l.inside_method = InsideMethod::Solid;
    let solid_at = |k: f64| {
        let c = crate::gradient::lut_sample(&gradient.lut(), k.rem_euclid(256.0) / 256.0);
        [c[0], c[1], c[2]]
    };
    match inside.as_str() {
        "maxiter" | "maxit" => l.inside.solid = solid_at(l.max_iter as f64),
        "bof60" => (l.inside_method, l.inside.formula) = (InsideMethod::Formula, "rfract-coloring:Bof60".into()),
        "bof61" => (l.inside_method, l.inside.formula) = (InsideMethod::Formula, "rfract-coloring:Bof61".into()),
        "zmag" => l.inside_method = InsideMethod::Magnitude,
        "atan" => l.inside_method = InsideMethod::Angle,
        "epscross" => (l.inside_method, l.inside.formula) = (InsideMethod::Formula, "rfract-coloring:EpsilonCross".into()),
        other => match other.parse::<f64>() {
            Ok(k) => l.inside.solid = solid_at(k),
            Err(_) => {
                l.inside.solid = solid_at(0.0);
                notes.push(format!("inside={other} is shown as one color."));
            }
        },
    }
    // Frothy basin points that find no attractor get palette entry 0, also at the limit.
    if l.formula == "fractint:frothybasin" {
        (l.inside_method, l.inside.solid) = (InsideMethod::Solid, solid_at(0.0));
    }
    doc.layers = vec![l];
    ImportedImage { name: name.to_string(), doc, notes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_palettes_with_blends() {
        let c = decode_colors("000<3>zzz").unwrap();
        assert_eq!(c.len(), 256);
        assert_eq!(c[0], [0, 0, 0]);
        assert_eq!(c[4], [255, 255, 255]);
        // Three blended entries between black and white.
        assert!(c[2][0] > 120 && c[2][0] < 135, "{:?}", c[2]);
        assert_eq!(c[5], [162, 162, 162]);
        assert!(decode_colors("00").is_none());
    }

    const SAMPLE: &str = "daisy { ; comment\n  reset type=lambda(fn||fn) function=recip/sqr\n  corners=-0.6/0.6/-0.45/0.45 params=1/0.9/1 maxiter=500\n  inside=0 colors=000zzz<3>z00\\\n  0z0\n  }\n\nclassic { reset type=julia params=-0.8/0.156 center-mag=0/0/0.5 maxiter=99 }\n";

    #[test]
    fn converts_types_views_and_palettes() {
        let images = parse(SAMPLE, None);
        assert_eq!(images.len(), 2);
        let d = &images[0].doc;
        let l = &d.layers[0];
        assert_eq!(l.formula, "fractint:lambda(fn||fn)");
        assert_eq!(l.max_iter, 500);
        assert_eq!(l.params.get("p1"), Some(&ParamValue::Complex([1.0, 0.9])));
        assert_eq!(l.params.get("p2"), Some(&ParamValue::Complex([1.0, 0.0])));
        assert_eq!(l.params.get("fn1"), Some(&ParamValue::Func("recip".into())));
        assert_eq!(l.params.get("fn2"), Some(&ParamValue::Func("sqr".into())));
        assert!((d.view.radius.to_f64() - 0.45).abs() < 1e-12);
        assert_eq!((d.image.width, d.image.height), (1024, 768));
        assert_eq!(l.outside_method, OutsideMethod::Iterations);
        // The continued palette line: black, white, 3 blends, red, green.
        assert_eq!(l.outside.gradient.stops.len(), 256);
        assert!(images[0].notes.is_empty(), "{:?}", images[0].notes);
        let j = &images[1].doc.layers[0];
        assert_eq!(j.formula, "rfract:Mandelbrot");
        assert!(j.julia);
        assert_eq!(j.seed, [-0.8, 0.156]);
        assert!((images[1].doc.view.radius.to_f64() - 2.0).abs() < 1e-12);
    }

    /// Iterations of library formula `id` with `params` at `c` (escape-time orbit).
    fn iters(id: &str, params: &[(&str, ParamValue)], c: [f64; 2], maxit: u32) -> (u32, bool) {
        let map: BTreeMap<String, ParamValue> = params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        let prog = crate::render::Prog::resolve(id, &map, ProgramKind::Fractal).unwrap();
        let k = prog.compiled::<f64>();
        let mut f = k.frame();
        f.pixel = crate::math::complex::Cx::new(c[0], c[1]);
        f.c = f.pixel;
        f.ismand = true;
        let o = k.run(&mut f, maxit);
        (o.iter, o.escaped)
    }

    #[test]
    fn new_escape_time_types_match_their_special_cases() {
        // quat, hypercomplex (sqr), dividebrot5 (a = 2, b = 0) and cmplxmarksmand (exponent 1)
        // reduce to z² + c; mandel4 to (z²)² + c checked step by step.
        let pts = [[-0.75, 0.1], [0.3, 0.5], [-1.2, 0.05], [0.26, 0.0], [-0.1, 0.9]];
        for c in pts {
            // z² + c from 0 until |z|² reaches 4: (steps, escaped).
            let m = {
                let (mut z, mut n) = ((0.0f64, 0.0f64), 0u32);
                loop {
                    if n >= 200 {
                        break (n, false);
                    }
                    z = (z.0 * z.0 - z.1 * z.1 + c[0], 2.0 * z.0 * z.1 + c[1]);
                    n += 1;
                    if z.0 * z.0 + z.1 * z.1 >= 4.0 {
                        break (n, true);
                    }
                }
            };
            // quat tests the old value: it ends one step later.
            let q = iters("fractint:quat", &[("bailout", ParamValue::Float(4.0))], c, 200);
            assert_eq!(q, if m.1 { (m.0 + 1, true) } else { m }, "quat at {c:?}");
            assert_eq!(iters("fractint:hypercomplex", &[("bailout", ParamValue::Float(4.0))], c, 200), m, "hypercomplex at {c:?}");
            assert_eq!(iters("fractint:dividebrot5", &[("bailout", ParamValue::Float(4.0))], c, 200), m, "dividebrot5 at {c:?}");
            // cmplxmarksmand starts at z₁ = c.
            let k = iters("fractint:cmplxmarksmand", &[], c, 200);
            assert_eq!(k, if m.1 { (m.0 - 1, true) } else { m }, "cmplxmarksmand at {c:?}");
            // mandel4: one step of z⁴ + c from z₀ = c, or the escape of z² on the way.
            let (mut z, mut n) = ((c[0], c[1]), 0u32);
            let escaped = loop {
                n += 1;
                let w = (z.0 * z.0 - z.1 * z.1, 2.0 * z.0 * z.1);
                if w.0 * w.0 + w.1 * w.1 >= 4.0 {
                    break true;
                }
                z = (w.0 * w.0 - w.1 * w.1 + c[0], 2.0 * w.0 * w.1 + c[1]);
                if z.0 * z.0 + z.1 * z.1 >= 4.0 {
                    break true;
                }
                if n >= 200 {
                    break false;
                }
            };
            let got = iters("fractint:mandel4", &[], c, 200);
            assert_eq!(got.1, escaped, "mandel4 at {c:?}");
            if escaped {
                assert_eq!(got.0, n, "mandel4 at {c:?}");
            }
        }
    }

    #[test]
    fn imports_the_new_fractint_types() {
        let lib = library();
        for (t, id) in [
            ("mandel4", "fractint:mandel4"),
            ("julia4fp", "fractint:julia4"),
            ("manzpower", "fractint:mandelzpower"),
            ("tim's_error", "fractint:tims_error"),
            ("quatjulfp", "fractint:quatjul"),
            ("frothybasin", "fractint:frothybasin"),
            ("henon", "rfract-attractor:Henon"),
            ("lorenz3d4", "rfract-attractor:Lorenz3D"),
            ("bif=sinpi", "rfract-attractor:Bifurcation"),
            ("julia_inverse", "rfract-attractor:InverseJulia"),
            ("popcorn", "fractint:popcornjul"),
        ] {
            assert_eq!(type_formula(&lib, t).map(|r| r.0).as_deref(), Some(id), "{t}");
            assert!(lib.get(id).and_then(|e| e.program().ok()).is_some(), "{id} compiles");
        }
        // Without params= the type keeps FractInt's defaults.
        let im = parse(
            "a { reset type=julia_inverse center-mag=0/0/0.66667 }
b { reset type=julia center-mag=0/0/0.66667 }",
            None,
        );
        assert_eq!(im[0].doc.layers[0].params.get("c"), Some(&ParamValue::Complex([-0.11, 0.6557])));
        assert_eq!(im[1].doc.layers[0].seed, [0.3, 0.6]);
        // Palette positions in z.
        let im = parse("c { reset type=complexbasin corners=-2/2/-1.5/1.5 }", None);
        assert_eq!(im[0].doc.layers[0].outside.formula, "rfract-coloring:ZValue");
    }

    #[test]
    fn views_follow_fractints_screen() {
        // FractInt turns the image by the rotation: the view turns the other way.
        let im = parse("r { reset type=mandel center-mag=-0.5/0/1/1/30 }", None);
        assert!((im[0].doc.view.rotation + 30.0).abs() < 1e-9);
        // A stretched view: 4:3 image, a linear map onto FractInt's frame.
        let im = parse("s { reset type=mandel corners=-2/2/-1/1 }", None);
        let d = &im[0].doc;
        assert_eq!((d.image.width, d.image.height), (1024, 768));
        let t = &d.layers[0].transforms[0];
        assert_eq!(t.formula, "rfract-transform:LinearMap");
        // The image's right edge (x = 4/3 of the radius) lands on FractInt's x = 2.
        let Some(ParamValue::Complex(a)) = t.params.get("a") else { panic!() };
        assert!((a[0] * 4.0 / 3.0 * d.view.radius.to_f64() - 2.0).abs() < 1e-12, "{a:?}");
        assert!(im[0].notes.is_empty(), "{:?}", im[0].notes);
        // center-mag with an x factor converts like FractInt's corners.
        let c = center_mag_corners(0.0, 0.0, 1.0, 2.0, 0.0, 0.0);
        assert_eq!(c[0], [-2.0 / 3.0, 1.0]);
    }

    #[test]
    fn orbit_types_get_their_density_settings() {
        // Bifurcation: rates over the width, populations stretched to the 4:3 image.
        let im = parse("b { reset type=bifstewart function=cotanh corners=0.7/2/-0.5/1.5 params=500/0.66 }", None);
        let l = &im[0].doc.layers[0];
        assert_eq!(l.kind, LayerKind::Density);
        assert_eq!(l.params.get("model"), Some(&ParamValue::Int(4)));
        assert_eq!(l.density.warmup, 500);
        assert!((l.density.region[0] - 0.7).abs() < 1e-9 && (l.density.region[2] - 2.0).abs() < 1e-9, "{:?}", l.density.region);
        let Some(ParamValue::Float(st)) = l.params.get("stretch") else { panic!() };
        assert!((st - 1.3 * 0.75 / 2.0).abs() < 1e-9);
        // 3D orbits: FractInt's rotation and a shift that centers the first points.
        let im = parse("l { reset type=lorenz3d corners=-30/30/-30/30 rotation=60/30/0 perspective=50 }", None);
        let l = &im[0].doc.layers[0];
        assert_eq!(l.params.get("xrot"), Some(&ParamValue::Float(60.0)));
        let Some(ParamValue::Float(eye)) = l.params.get("eye") else { panic!() };
        assert!(*eye < 0.0);
        assert!(l.max_iter > l.density.warmup);
        // Kamtorus: the orbits' starts come from the region's x, up to the stop.
        let im = parse("k { reset type=kamtorus corners=-1/1/-.75/.75 params=1.3/0.05/1.5/150 }", None);
        assert_eq!(im[0].doc.layers[0].density.region[2], 1.5);
        // Frothy basins from before 18.20: 6 basins, a fixed.
        let im = parse("f { reset type=frothybasin corners=-2.8/2.8/-2.355/1.845 params=6/1 }", None);
        assert_eq!(im[0].doc.layers[0].params.get("p1"), Some(&ParamValue::Complex([2.0, 1.0])));
    }

    #[test]
    fn ifs_types_read_their_file() {
        let dir = std::env::temp_dir().join(format!("rfract-par-ifs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ifs")).unwrap();
        std::fs::write(
            dir.join("ifs").join("my.ifs"),
            "fern {\n 0 0 0 .16 0 0 .01\n .85 .04 -.04 .85 0 1.6 .85\n .2 -.26 .23 .22 0 1.6 .07\n -.15 .28 .26 .24 0 .44 .07\n}\n",
        )
        .unwrap();
        let pars = dir.join("pars");
        std::fs::create_dir_all(&pars).unwrap();
        let im = parse("x { reset type=ifs ifsfile=my.ifs ifs=fern corners=-3/3/0/10 }", Some(&pars));
        let l = &im[0].doc.layers[0];
        assert_eq!(l.density.mode, DensityMode::Ifs);
        assert_eq!(l.density.ifs.len(), 4);
        assert!(im[0].notes.iter().all(|n| !n.contains("Mandelbrot")), "{:?}", im[0].notes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
