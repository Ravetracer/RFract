#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Import the Gnofract 4D formula files into crates/rfr-core/formulas/gnofract4d.

    python3 tools/import_gnofract4d.py <gnofract4d checkout>

Only files written for Gnofract 4D itself (BSD license) are taken; entries credited to other
authors and entries that need features RFract lacks are left out (listed in SOURCE.md).

Gnofract 4D formulas live in a 4D space: `#pixel` is the constant c, `#zwpixel` the start value
of z. In RFract the Julia mode swaps them, so the import rewrites
  - `#pixel` -> `#c` (the pixel in Mandelbrot mode, the seed in Julia mode) in fractal formulas,
  - `#zwpixel` -> a local that is the start value (parameter, Gnofract's `zcenter`/`wcenter`)
    in Mandelbrot mode and the pixel in Julia mode,
  - formulas that open in a Julia view (`xzangle` = `ywangle` = pi/2) -> plain Julia formulas
    (`#zwpixel` -> `#pixel`, `#pixel` -> a parameter `c` from `xcenter`/`ycenter`),
  - plain `z` in colorings -> `#z` (the fractal's z in both languages' terms),
  - `#tolerance` (a tenth of the pixel spacing) -> the same from `#magn` and `#height`,
  - the view defaults (`xcenter`, `ycenter`, `magnitude` = view width) -> `center` and `magn`.
"""

import re
import subprocess
import sys
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "rfr-core" / "formulas" / "gnofract4d"

# Source file -> (output file, family shown in the formula browser).
FILES = {
    "gf4d.frm": ("gf4d.ufm", "Standard"),
    "experiments.frm": ("experiments.ufm", "Experiments"),
    "fractint-builtin.frm": ("fractint-builtin.ufm", "FractInt built-ins"),
    "gf4d.cfrm": ("gf4d.ucl", "Standard"),
    "experiments.cfrm": ("experiments.ucl", "Experiments"),
    "fractint.cfrm": ("fractint.ucl", "FractInt"),
    "xaos.cfrm": ("xaos.ucl", "XaoS"),
    "gf4d.uxf": ("gf4d.uxf", "Standard"),
}

# Entries credited to other authors: not covered by the BSD license of Gnofract 4D.
NOT_OURS = {
    ("gf4d.frm", "T02-01-G4"): "copyright Morgan L. Owens",
    ("gf4d.frm", "T03-01-G4"): "based on a formula by Morgan L. Owens",
    ("experiments.frm", "He02-01"): "copyright Morgan L. Owens",
    ("experiments.frm", "MandAutoCritInZ"): "formula by Jim Muth",
    ("experiments.frm", "T02-01-experiment"): "based on a formula by Morgan L. Owens",
    ("experiments.frm", "T02-01-experiment-abs"): "based on a formula by Morgan L. Owens",
    ("experiments.cfrm", "DirectSpeedTraps"): "written by Damien M. Jones",
}

# Entries that need what RFract does not have, or draw nothing with their defaults.
UNSUPPORTED = {
    ("gf4d.frm", "HyperMandel"): "hypercomplex numbers",
    ("gf4d.frm", "HyperJulia"): "hypercomplex numbers",
    ("experiments.frm", "PeterDeJong"): "an attractor plotted point by point (no bailout)",
    ("experiments.frm", "Triternions"): "hypercomplex numbers",
    ("gf4d.cfrm", "basins"): "#fate (which attractor an orbit reached)",
    ("gf4d.cfrm", "direct_basins"): "#fate (which attractor an orbit reached)",
    ("gf4d.cfrm", "direct_basins_2"): "#fate (which attractor an orbit reached)",
    ("experiments.cfrm", "OrbitTrace"): "plot (drawing points into the image)",
    ("experiments.cfrm", "Image"): "image parameters of the Gnofract 4D kind",
    ("experiments.cfrm", "ColorTrail"): "image parameters of the Gnofract 4D kind",
    ("experiments.cfrm", "ColorJulia"): "the 4D position in colorings",
    ("experiments.cfrm", "SlowTrail"): "the 4D position in colorings",
    ("experiments.cfrm", "SmoothImage"): "the 4D position in colorings",
    ("xaos.cfrm", "hsv"): "the hsv color function",
    ("xaos.cfrm", "hsv3"): "the hsv color function",
    ("xaos.cfrm", "sin_re_sin_im_sin_square_"): "the `inset` flag",
    ("experiments.frm", "Mandelbrot"): "direct coloring (#color) in a fractal formula",
    ("experiments.frm", "Direct CCL"): "direct coloring (#color) in a fractal formula",
    ("experiments.frm", "Glitch1"): "function parameters with two arguments",
    ("experiments.frm", "Glitch2"): "function parameters with two arguments",
    ("gf4d.frm", "Cubic Connectedness Locus 2"): "#fate (which attractor an orbit reached)",
    ("gf4d.frm", "Cubic Connectedness Locus 3"): "#fate (which attractor an orbit reached)",
    ("gf4d.frm", "FnParts"): "a function parameter called with two real arguments",
    ("gf4d.frm", "NewtBasin"): "#fate (which attractor an orbit reached)",
    ("experiments.frm", "Evil"): "a test entry that draws nothing (z = z)",
    ("experiments.frm", "Taylor2"): "an unfinished experiment that draws one flat color",
    ("experiments.frm", "C4G"): "needs p1 = 1, -1 or i, but its syntax has no parameter defaults",
}


def entries(text):
    """Top-level entries of a formula file: (name, full text). `comment { }` blocks are
    skipped."""
    out = []
    i, n = 0, len(text)
    lines = text.splitlines(keepends=True)
    pos = 0
    depth = 0
    start = None
    name = None
    for line in lines:
        code = line.split(";", 1)[0]
        # Strings never hold braces in these files, but keep them out anyway.
        code = re.sub(r'"[^"]*"', '""', code)
        if depth == 0 and start is None:
            m = re.match(r"\s*([^\s{;][^{;]*?)\s*(\([A-Za-z]+\))?\s*\{", code)
            if m:
                name = m.group(1).strip()
                start = pos
        depth += code.count("{") - code.count("}")
        pos += len(line)
        if start is not None and depth <= 0:
            out.append((name, text[start:pos]))
            start, name, depth = None, None, 0
    return [(nm, body) for nm, body in out if nm.lower() != "comment"]


def number(body, key, default=0.0):
    m = re.search(rf"^\s*{key}\s*=\s*([-+0-9.eE]+)", body, re.M)
    return float(m.group(1)) if m else default


def add_defaults(body, lines):
    """Lines added at the start of the `default:` section (made when missing)."""
    text = "".join(f"  {l}\n" for l in lines)
    if re.search(r"^\s*default:\s*$", body, re.M):
        return re.sub(r"^(\s*default:\s*\n)", lambda m: m.group(1) + text, body, count=1, flags=re.M)
    return re.sub(r"\}\s*$", "default:\n" + text + "}\n", body, count=1)


def in_init(body, prologue):
    """`prologue` at the start of the `init:` section (made when missing)."""
    if re.search(r"^\s*init:\s*$", body, re.M):
        return re.sub(r"^(\s*init:\s*\n)", lambda m: m.group(1) + prologue, body, count=1, flags=re.M)
    return re.sub(r"^(\s*loop:\s*\n)", lambda m: "init:\n" + prologue + m.group(1), body, count=1, flags=re.M)


def fractal(body):
    """Gnofract 4D's 4D view mapped onto RFract's Mandelbrot and Julia modes."""
    x, y = number(body, "xcenter"), number(body, "ycenter")
    zc, wc = number(body, "zcenter"), number(body, "wcenter")
    # A Julia view by default (the plane of z rotated onto the screen).
    julia = abs(number(body, "xzangle") - 1.5707963) < 1e-3 and abs(number(body, "ywangle") - 1.5707963) < 1e-3
    size = number(body, "magnitude", 4.0)
    body = re.sub(r"^\s*(xcenter|ycenter|zcenter|wcenter|magnitude|xyangle|xzangle|xwangle|yzangle|ywangle|zwangle)\s*=.*\n", "", body, flags=re.M)
    # 10 % of the distance between adjacent pixels (the view is 3 / #magn high).
    body = re.sub(r"#tolerance\b", "(0.3 / (#magn * #height))", body)
    uses_zw = "#zwpixel" in body
    uses_c = re.search(r"#pixel\b", body) is not None
    defaults = []
    if julia:
        # A plain Julia formula: the pixel is the start value, c a parameter.
        body = re.sub(r"#pixel\b", "@gf4d_c", body)
        body = body.replace("#zwpixel", "#pixel")
        center = (zc, wc)
        if uses_c:
            defaults += ["complex param gf4d_c", '  caption = "c"', f"  default = ({x:g}, {y:g})",
                         '  hint = "The constant of the Julia set"', "endparam"]
    else:
        # #pixel: the pixel in Mandelbrot mode, the seed in Julia mode; #zwpixel: the start
        # value in Mandelbrot mode, the pixel in Julia mode.
        body = re.sub(r"#pixel\b", "#c", body)
        center = (x, y)
        if uses_zw:
            body = body.replace("#zwpixel", "gf4d_zw")
            body = in_init(body, "  complex gf4d_zw = @gf4d_start\n  if !#ismand\n    gf4d_zw = #pixel\n  endif\n")
            defaults += ["complex param gf4d_start", '  caption = "Start value"', f"  default = ({zc:g}, {wc:g})",
                         '  hint = "The start value of z in Mandelbrot mode"', "endparam"]
    # RFract: half the view height is 1.5 / magn; 16:9 images, Gnofract's size is the width.
    radius = size / 2 * 9 / 16
    view = [f"center = ({center[0]:g}, {center[1]:g})", f"magn = {1.5 / radius:.6g}"]
    if not re.search(r"^\s*(init|loop|bailout|default):", body, re.M):
        # FractInt syntax (no sections): nothing to add.
        return body
    return add_defaults(body, view + defaults)


def coloring(body):
    """Plain `z` in a coloring is the fractal's z (`#z`); in UFM colorings it would be a new
    local. Code only: comments and strings stay."""
    out = []
    for line in body.splitlines(keepends=True):
        code, sep, comment = line.partition(";")
        parts = code.split('"')
        for k in range(0, len(parts), 2):
            parts[k] = re.sub(r"(?<![#@\w.])z(?!\w)", "#z", parts[k])
        out.append('"'.join(parts) + sep + comment)
    return "".join(out)


def strip_header(text):
    """Leading comment lines of a file (some point to other programs' sites)."""
    lines = text.splitlines(keepends=True)
    while lines and (lines[0].strip().startswith(";") or not lines[0].strip()):
        lines.pop(0)
    return "".join(lines)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    src = Path(sys.argv[1])
    commit = subprocess.run(["git", "-C", str(src), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.u*"):
        old.unlink()
    counts, left_out = [], []
    for name, (out_name, family) in FILES.items():
        text = (src / "formulas" / name).read_text(encoding="utf-8", errors="replace")
        is_fractal = name.endswith(".frm")
        kept = []
        for entry, body in entries(strip_header(text)):
            why = NOT_OURS.get((name, entry)) or UNSUPPORTED.get((name, entry))
            if why:
                left_out.append((name, entry, why))
                continue
            kept.append(fractal(body) if is_fractal else coloring(body) if name.endswith(".cfrm") else body)
        header = (
            f"; From Gnofract 4D (https://github.com/fract4d/gnofract4d), formulas/{name},\n"
            f"; commit {commit[:12]}. Copyright (c) 1999-2025 Edwin Young, BSD license (see LICENSE).\n"
            f"; Imported by tools/import_gnofract4d.py (family: {family}).\n\n"
        )
        (OUT / out_name).write_text(header + "\n".join(k.rstrip() + "\n" for k in kept), encoding="utf-8")
        counts.append((name, out_name, family, len(kept)))
    (OUT / "LICENSE").write_text((src / "LICENSE").read_text(encoding="utf-8"), encoding="utf-8")
    rows = "\n".join(f"| `{a}` | `{b}` | {c} | {d} |" for a, b, c, d in counts)
    left = "\n".join(f"| `{a}` | {b} | {c} |" for a, b, c in left_out)
    (OUT / "SOURCE.md").write_text(
        f"""# Gnofract 4D formulas

Bundled from Gnofract 4D (https://github.com/fract4d/gnofract4d), BSD license (see LICENSE in
this folder).

| | |
|---|---|
| Commit | `{commit}` |
| Imported | {date.today().isoformat()} |
| Entries | {sum(c[3] for c in counts)} |

Updated with `python3 tools/import_gnofract4d.py <checkout>`. Only files written for Gnofract
4D are taken (not its copies of FractInt's formula collection or of other programs' standard
coloring files). The import rewrites the 4D position for RFract's Julia mode: `#pixel` becomes
`#c`, `#zwpixel` the start value (a parameter, Gnofract 4D's z and w) in Mandelbrot mode and
the pixel in Julia mode; formulas that open in a Julia view become plain Julia formulas.
Colorings read the fractal's z as `#z`; `#tolerance` is computed from `#magn` and `#height`.

| Source | File | Family | Entries |
|---|---|---|---|
{rows}

Left out:

| Source | Entry | Why |
|---|---|---|
{left}
""",
        encoding="utf-8",
    )
    for a, b, c, d in counts:
        print(f"{a:22} -> {b:22} {d:3} entries")
    print(f"left out: {len(left_out)}")


if __name__ == "__main__":
    main()
