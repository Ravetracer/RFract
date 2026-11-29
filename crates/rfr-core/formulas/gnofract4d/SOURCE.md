# Gnofract 4D formulas

Bundled from Gnofract 4D (https://github.com/fract4d/gnofract4d), BSD license (see LICENSE in
this folder).

| | |
|---|---|
| Commit | `f63418bf068d1edc99155f4c0903c0a6e73dd96e` |
| Imported | 2026-11-29 |
| Entries | 86 |

Updated with `python3 tools/import_gnofract4d.py <checkout>`. Only files written for Gnofract
4D are taken (not its copies of FractInt's formula collection or of other programs' standard
coloring files). The import rewrites the 4D position for RFract's Julia mode: `#pixel` becomes
`#c`, `#zwpixel` the start value (a parameter, Gnofract 4D's z and w) in Mandelbrot mode and
the pixel in Julia mode; formulas that open in a Julia view become plain Julia formulas.
Colorings read the fractal's z as `#z`; `#tolerance` is computed from `#magn` and `#height`.

| Source | File | Family | Entries |
|---|---|---|---|
| `gf4d.frm` | `gf4d.ufm` | Standard | 22 |
| `experiments.frm` | `experiments.ufm` | Experiments | 17 |
| `fractint-builtin.frm` | `fractint-builtin.ufm` | FractInt built-ins | 9 |
| `gf4d.cfrm` | `gf4d.ucl` | Standard | 15 |
| `experiments.cfrm` | `experiments.ucl` | Experiments | 14 |
| `fractint.cfrm` | `fractint.ucl` | FractInt | 5 |
| `xaos.cfrm` | `xaos.ucl` | XaoS | 2 |
| `gf4d.uxf` | `gf4d.uxf` | Standard | 2 |

Left out:

| Source | Entry | Why |
|---|---|---|
| `gf4d.frm` | HyperMandel | hypercomplex numbers |
| `gf4d.frm` | HyperJulia | hypercomplex numbers |
| `gf4d.frm` | NewtBasin | #fate (which attractor an orbit reached) |
| `gf4d.frm` | T02-01-G4 | copyright Morgan L. Owens |
| `gf4d.frm` | T03-01-G4 | based on a formula by Morgan L. Owens |
| `gf4d.frm` | Cubic Connectedness Locus 2 | #fate (which attractor an orbit reached) |
| `gf4d.frm` | Cubic Connectedness Locus 3 | #fate (which attractor an orbit reached) |
| `gf4d.frm` | FnParts | a function parameter called with two real arguments |
| `experiments.frm` | Evil | a test entry that draws nothing (z = z) |
| `experiments.frm` | PeterDeJong | an attractor plotted point by point (no bailout) |
| `experiments.frm` | C4G | needs p1 = 1, -1 or i, but its syntax has no parameter defaults |
| `experiments.frm` | Triternions | hypercomplex numbers |
| `experiments.frm` | Mandelbrot | direct coloring (#color) in a fractal formula |
| `experiments.frm` | Glitch1 | function parameters with two arguments |
| `experiments.frm` | Glitch2 | function parameters with two arguments |
| `experiments.frm` | Direct CCL | direct coloring (#color) in a fractal formula |
| `experiments.frm` | Taylor2 | an unfinished experiment that draws one flat color |
| `experiments.frm` | He02-01 | copyright Morgan L. Owens |
| `experiments.frm` | MandAutoCritInZ | formula by Jim Muth |
| `experiments.frm` | T02-01-experiment | based on a formula by Morgan L. Owens |
| `experiments.frm` | T02-01-experiment-abs | based on a formula by Morgan L. Owens |
| `gf4d.cfrm` | basins | #fate (which attractor an orbit reached) |
| `gf4d.cfrm` | direct_basins_2 | #fate (which attractor an orbit reached) |
| `gf4d.cfrm` | direct_basins | #fate (which attractor an orbit reached) |
| `experiments.cfrm` | DirectSpeedTraps | written by Damien M. Jones |
| `experiments.cfrm` | OrbitTrace | plot (drawing points into the image) |
| `experiments.cfrm` | Image | image parameters of the Gnofract 4D kind |
| `experiments.cfrm` | ColorTrail | image parameters of the Gnofract 4D kind |
| `experiments.cfrm` | ColorJulia | the 4D position in colorings |
| `experiments.cfrm` | SlowTrail | the 4D position in colorings |
| `experiments.cfrm` | SmoothImage | the 4D position in colorings |
| `xaos.cfrm` | sin_re_sin_im_sin_square_ | the `inset` flag |
| `xaos.cfrm` | hsv | the hsv color function |
| `xaos.cfrm` | hsv3 | the hsv color function |
