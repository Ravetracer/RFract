# Formulas

A formula describes one iteration step: how *z* changes from one step to the next, where it
starts and when it has escaped (the bailout condition). RFract ships 614 formulas:

- **RFract** (23): Mandelbrot (integer powers), Multibrot (real powers), Burning Ship, Tricorn,
  Celtic, Buffalo, Perpendicular Mandelbrot, Phoenix, Lambda, Magnet I and II, Newton, Nova,
  Spider, Manowar, three Barnsley formulas, Lyapunov (Markus–Lyapunov sequences), Truchet
  tiles, Sierpinski carpet, Root finding (polynomial) (Newton, Halley or Schröder steps for
  any polynomial up to degree 6, with relaxation and Nova) and Root finding (function)
  (Newton, Halley, Schröder or Householder steps for f(z) = a·fn1(z)^p + b·fn2(z) + c with
  two function parameters; its derivatives come from `deriv`, so a copy of it finds the
  roots of any function you write).
- **Attractors** (9): strange attractors for density layers (see *Layers*).
- **FractalPark** (534): the published formula library of the open source FractalPark project
  (MIT license), grouped into families such as algebraic powers, transcendental functions,
  function compositions, rational functions, orbit memory, folded absolute values and root
  finding.
- **Gnofract 4D** (48): the formulas of the open source program Gnofract 4D (BSD license):
  *Standard* (Mandelbrot and its relatives, Barnsley, Buffalo, Burning Ship, Lambda, Magnet,
  Newton, Nova, Tetrate, Chebyshev, cubic connectedness locus), *Experiments* (Gravitybrots,
  glitches, Taylor series, warped and damped sets) and *FractInt built-ins* (the fn types).
  Gnofract 4D views every formula in four dimensions; RFract shows its two main planes: the
  Mandelbrot plane and, with Julia mode, the Julia sets. *Start value* is the start of *z*
  in Mandelbrot mode (Gnofract 4D's z and w coordinates). Newton and Newton_exp are Julia
  formulas with the constant as a parameter.

![Burning Ship](images/example-burning-ship.jpg)

## Choosing a formula

Click a formula in the browser. Its parameters are reset to their defaults, the view jumps to
the formula's suggested region and the iteration limit to its suggestion; colors and image size
stay. Ctrl+Z goes back. The search field filters by name, family or id.

## Parameters

The *Formula* section lists the formula's parameters with their own controls: numbers (slider
or drag field), complex numbers (real and imaginary part), switches, choices and functions
(sin, exp, sqr, …). The reset button of the section restores the defaults.

**Iterations** limits the steps per point. Points that never escape within the limit belong to
the set (colored by *Inside*). Deep views and thin structures need more iterations; more take
longer.

**Auto** next to *Iterations* raises the limit by itself: once the view stops moving, a small
preview of the layer is checked, and while more than one in a hundred of its points escape
only in the second half of the limit (and some stay inside), the limit doubles. The status bar
says when it changed. It is never lowered, so lower it by hand after zooming out. Renders
(export, command line, render queue) use the stored limit.

High limits cost little inside the set when *Inside* is a solid color: an orbit that comes
back to an earlier point is caught in a cycle and stops early (*periodicity checking*, for
formulas whose step depends only on z), and the Mandelbrot set skips its main cardioid and
the large bulb to its left entirely. The image stays the same. Other inside colorings
need the orbit's end and run every point to the limit; deep zooms beyond double precision
also iterate every point.

![Newton's method for z⁵ = 1 with relaxation (1.2, 0.3)](images/example-newton.jpg)

## Formula files

RFract reads formulas in three languages:

- **UFM syntax** (`.ufm`): sections `init:`, `loop:`, `bailout:` and `default:` (parameters
  with `param … endparam`, function parameters with `func … endfunc`). `|z|` is the squared
  magnitude, `#pixel` the point, `@name` a parameter. RFract adds `#ismand` (true in Mandelbrot
  mode) and `#c` (the point in Mandelbrot mode, the seed in Julia mode): formulas that use them
  get the Julia switch. RFract's built-in formulas are written this way
  (`formulas/rfract/rfract.ufm` in the source code).
- **FractalPark FRM-like v1** (`.frm` with the `; @language: frm-like/1` header): the language
  of the bundled FractalPark formulas.
- The bundled Gnofract 4D formulas are written in UFM syntax (converted from Gnofract 4D's
  language when they were imported); `cmag(z)` is the squared magnitude, like `|z|`.
- **FractInt formulas** (`.frm`): `name { init : loop, bailout }`, with FractInt's predefined
  names and functions. A symmetry after the name (`Mandelbrot(XAXIS)`) is ignored.

The browser's *RFract › FractInt types* group holds FractInt's escape-time fractal types
(lambda, the fn types, phoenix, Barnsley, Man-o-war, spider, Marks, Halley, complex Newton,
popcorn Julia, tetrate, unity, Lyapunov, the one-dimensional cellular automata of *cellular*,
quaternion and hypercomplex sets, Volterra–Lotka, Escher Julia, MandelbrotMix4, frothy basins
and more) with FractInt's parameter layout, so `.par` files carry over; mandel, julia, magnet
and newton use RFract's own formulas. Color *lyapunov*, *circle*, *complexbasin*,
*escher_julia* and *frothybasin* with the coloring *Value of z*: these types compute the
palette position themselves.

### Your formula folders

*File › Preferences › Formula folders* lists folders with your own formula files: `.ufm` and
`.frm` (fractals), `.ucl` (colorings), `.uxf` (transformations) and `.r3d` (3D formulas, see
below), subfolders included. RFract
reads the folders in the background when it starts and when the list changes (*Rescan* after
you changed files); the status bar reports how many formulas it found.

The formulas appear in the browser under *User formulas*, one group per file; user colorings
and transformations appear in the coloring picker and in *Add a transformation*, 3D formulas in
the formula list of a 3D object layer. A formula
compiles when you pick it; if it does not compile, the view shows why and the browser hides it
afterwards. Documents store user formulas as `user:<file path in the folder>:<entry name>`, so
a document opens on another computer as long as the same file lies in one of its formula
folders.

### Formula editor

*Source* next to a formula's name (and below the coloring picker) opens the formula editor.
It shows the formula's entry and checks it while you type: the line above the text says
whether it compiles or names the line and the problem. **Save** (or Ctrl+S in the editor)
writes the entry back into its file and the view shows the change; **Revert** goes back to the
saved text.

Built-in formulas open read-only. *Copy to my formulas* copies one into `my-formulas.ufm`
(`.ucl`, `.uxf`) in your first formula folder, where you can change it; a copied fractal
formula replaces the original on the selected layer. The **+** button above the formula list
creates a new fractal formula, coloring, transformation or 3D formula from a small template in
the same file and opens it (a new 3D formula goes onto the selected 3D object layer).

The command line checks formula files and reports what does not compile yet:

```
rfr-cli formulas --check path/to/formulas
```

### 3D formulas

A 3D object layer with the shape *Formula…* runs a 3D formula from a `.r3d` file (UFM
syntax). It iterates the three real variables `x`, `y` and `z`, which start at the point
being tested:

```
Bristorbrot {
loop:
  float nx = x * x - y * y - z * z + #cx
  float ny = y * (2 * x - z) + #cy
  z = z * (2 * x + y) + #cz
  x = nx
  y = ny
bailout:
  x * x + y * y + z * z < 16
default:
  title = "Bristorbrot"
  bound = 2.5
}
```

| Name | Meaning |
|------|---------|
| `x`, `y`, `z` | The point, iterated (real numbers) |
| `#px`, `#py`, `#pz` | The point the orbit started at |
| `#cx`, `#cy`, `#cz` | The constant: the point itself, or the layer's *Seed* in Julia mode |
| `#ismand`, `#numiter`, `#maxiter` | Mandelbrot or Julia mode, the iteration count and the layer's *Iterations* |

`init:` runs once, `loop:` while `bailout:` holds (at most *Iterations* times); parameters,
functions, `if`, loops and complex numbers work as in fractal formulas (`atan2(x + flip(y))`
is the angle of x + iy). RFract finds the surface from the distance estimate of the orbit,
computed from its derivatives (by automatic differentiation, nothing to write): logarithmic by
default, for formulas with powers (½ r ln r / |dr|), linear with `distance = "linear"` in
`default:`, for folding formulas such as the Mandelbox (r / |dr|). `bound = 2` sets the radius
of a sphere around the origin that holds the whole object (the rays start there). The bundled
3D formulas (Mandelbulb, Burning bulb, Bristorbrot, Mandelbox) show both kinds.

### What the UFM support covers

- Types `bool`, `int`, `float`, `complex` and `color`; declared variables keep their type,
  undeclared ones take the widest type assigned to them. A variable that is read but never
  set is a complex zero.
- Sections `global:`, `init:`, `loop:`, `bailout:`, `final:`, `transform:` and `default:`;
  `if`/`elseif`/`else`, `while`, `repeat … until`; several statements on one line separated
  by commas; chained assignments (`z = c = #pixel`).
- Parameters of all simple kinds (bool, int, enumerations, float, complex, color, function);
  undeclared `@name` parameters become complex parameters, undeclared `@fn` function
  parameters default to `ident`. Assigning to a parameter (`@p = …`) turns it into a
  variable that starts with the parameter's value. A plain `param name` without a type or a
  default that the formula calls (`@name(z)`) is a function parameter.
- Arrays: `float a[10]`, `complex b[4, 4]`, dynamic arrays with `setLength(a, n)` and
  `length(a)`. Each sample keeps its own arrays (at most 4096 elements; dynamic arrays get
  2048). Indices outside the array are clamped to its ends.
- Global sections with large arrays: when `global:` declares an array as large as the image
  (`int hits[#width, #height]`) or with more than 4096 elements, the section runs once per
  image instead of once per sample, and the other sections read what it left (they cannot
  change it). Formulas that trace orbits over the whole image (Buddhabrot colorings,
  attractors drawn into a hit array) work this way. Its array sizes may use `#width`,
  `#height`, parameters and constants, up to 64 million elements together. It runs again
  when the view, the image size or a parameter changes; in the preview it runs in the
  background (the status bar shows *global section running…*) and the image appears when it
  is done.
- Functions of the formula: `complex func f(complex w, int n) … endfunc` (or `func p()`
  without a value) in any section, called like built-in functions; arrays are passed by
  reference. `complex b[n] = a` and `b = a` copy array `a`. RFract builds every call into the formula, as it does with class methods.
- Assignments inside expressions: `(x = sqrt(y)) < 1`, `(a = b = 0)`, `abs(r = random(r))`,
  `until (i = i + 1) >= 10` assign and give the assigned value. A single `=` compares when
  its left side cannot be assigned or a text follows (`(@mode = "Julia")`).
- Derivatives: `deriv(e, x)` is the derivative of the real or complex expression `e` with
  respect to the variable `x` (for complex functions the complex derivative), built by
  RFract from the expression. Variables that were assigned earlier in the same section are
  followed, so `f = z^3 - 1` and then `d = deriv(f, z)` and `dd = deriv(d, z)` give the
  first and second derivative. Variables that change under a condition or in a loop in
  between, parameters and rounding functions count as constants. Root finding formulas
  (Newton, Halley, …) need no hand-written derivatives this way.
- Colors: `rgb`, `rgba`, `hsl`, `hsla` (hue 0 to 6), `red`, `green`, `blue`, `alpha`, `hue`,
  `sat`, `lum`, `blend`, `compose`, `gradient` (the coloring's gradient) and the merge
  functions (`mergenormal`, `mergemultiply`, `mergescreen`, … `mergeluminance`). Colors are
  sRGB values from 0 to 1 with straight alpha. `+`, `-`, `*` and `/` work channel by channel
  on colors (`c1 * t + c2 * (1 - t)`); a number counts for all four channels. A coloring
  formula that writes `#color` colors the region directly; the gradient then only serves
  `gradient()`.
- Noise: `noise(p)` (value noise, 0 to 1), `perlin(p)` (gradient noise, about −1 to 1) and
  `voronoi(p)` (distance to the nearest of random points, one per unit cell, 0 to about 1)
  of a complex point `p`; scale `p` for finer or coarser patterns.
- Symbols `#pixel`, `#z`, `#c`, `#zprev`, `#numiter`, `#maxiter`, `#ismand`, `#center`,
  `#magn`, `#x`, `#y`, `#width`, `#height`, `#screenpixel`, `#screenmax`, `#angle`,
  `#random` (a new random complex number per use) and `#randomrange`; `random(seed)` gives
  the next pseudo-random integer after `seed`, `srand(seed)` starts the numbers of `#random`
  anew from the integer part of `seed` (and gives the first of them). `#skew` is 0,
  `#stretch` 1 and `#calculationPurpose` 0 (a normal render).
- FractInt syntax inside UFM files (`init : loop, bailout`), its predefined names (`pixel`,
  `p1`…`p6`, `fn1`…`fn4`, `whitesq`, `scrnpix`, `maxit`, `lastsqr`, `rand`, …) and the
  preprocessor (`$define`, `$ifdef`, `$ifndef`, `$else`, `$endif`). Blank lines after a
  line continuation (`\`) belong to it.

### Classes and plugins

Formulas can use classes from class libraries (`.ulb` files in your formula folders):
`import "common.ulb"`, `Formula f = new @formulaClass(this)`, methods (`f.Iterate(#z)`),
inheritance with base class calls (`Formula.Init(pz)`), static methods, fields and arrays in
objects, and object parameters (plugins): `Formula param formulaClass … endparam` lets you pick
any class derived from `Formula` in the inspector, and the parameters of the chosen class
appear indented below it. RFract brings its own versions of the most used standard classes
(Mandelbrot, Julia, Pixel, Newton, Smooth, Gradient, Default, Orbit Traps and Direct Orbit
Traps with a closest-point trap mode and 18 trap shapes, Exponential Smoothing, Distance
Estimator, Height Transfer); they build on `common.ulb`, which must be in a formula folder.

RFract compiles objects away: every `new` becomes a set of variables and every method call is
built into the formula, so class formulas render on the graphics card like any other.
Changing a plugin compiles the formula again.

Arrays of objects (`TrapShape m_Elements[10]`) have a size known while compiling, or one set
with `setLength` from an int parameter that has a maximum (the array gets room for the
maximum). Counting loops that make or use objects (`int j = 0`, `while j < 10`, `j = j + 1`)
are unrolled, so objects made inside them stay alive; a loop up to such a parameter
(`while j < @count`) unrolls to its maximum and checks the condition while rendering.

When the object a variable or an array element refers to depends on the rendering (a
condition on a parameter, an index from a parameter, a method that returns different objects
in different branches), the formula keeps all candidates and picks the right one while
rendering. Each method call on such a variable is built in once per candidate.

### Image parameters

`Image param name … endparam` lets you choose an image file (PNG or JPEG) in the inspector.
Formulas read it through an image object: `Image img = new @name`, then `img.getColor(z)`
(the whole image covers the square from −1−1i to 1+1i, the top row at +1i; transparent
outside), `img.getPixel(x, y)` (pixel coordinates from the top left), `img.getWidth()`,
`img.getHeight()` and `img.getEmpty()` (no image chosen or the file cannot be read). Class
libraries use them through their image classes (`ImageImport` and its relatives). Images
larger than 4096 × 4096 pixels are scaled down; they render on the graphics card like
everything else.

!!! note
    Not supported yet: object arrays sized by a value without a known maximum (such as the
    large object lists of ray tracers), a loop that changes which object a variable refers to,
    and recursion. The check lists what fails by frequency.
