# Changelog

User-visible changes per version. Versions are MAJOR.FEATURE.FIX (see AGENT.md).

## [Unreleased]

## [1.4.0] - 2026-12-06

- FractInt `.par` import covers almost all types: IFS and L-system images read their `.ifs`/`.l`
  file, the bifurcation types, inverse Julia, Mandelbrot cloud, dynamic systems, popcorn, Hénon
  and kamtorus become density layers, and the 3D orbit types (lorenz, rossler3d, pickover,
  icons3d) keep FractInt's viewing angles and perspective.
- New FractInt types: mandel4, julia4, manzzpwr, julzzpwr, manfn+exp, julfn+exp, sierpinski,
  tim's_error, circle, complexbasin, cmplxmarksmand, cmplxmarksjul, volterra-lotka,
  escher_julia, mandelbrotmix4, dividebrot5, quat, quatjul, hypercomplex, hypercomplexj,
  frothybasin.
- New attractors: Hénon, Lorenz 3D, Rössler 3D, Pickover 3D, Kamtorus, symmetric icon 3D,
  inverse Julia, Mandelbrot cloud, dynamic system, bifurcation.
- New transformation *Linear map*; `.par` views with corners that are not 4:3 are stretched
  like on FractInt's screen.
- The CPU renderer (`--cpu`, computers without a graphics card) translates formulas,
  colorings and transformations to machine code: the same images, typically 1.2 to 3 times
  faster, and up to 15 times with coloring formulas that run every iteration (orbit traps).
  `RFR_JIT=0` turns it off.
- Fixed: `.par` views given with `center-mag=` and a rotation turned the wrong way.
- Fixed: `.par` images without `params=` lost the type's default parameters.
- Fixed: formula parameters on the GPU had single precision in deep (double-float) views.

## [1.3.3] - 2026-12-03

- Section headers in the panels are easier to see: a full-width bar with a bold, larger title;
  a click anywhere on it opens or closes the section.

## [1.3.2] - 2026-12-02

### Changed

- Light gizmos: hold Ctrl or Alt while dragging a light for ten times finer movement.

### Fixed

- With an interface scale other than 100 % the app ran out of GPU memory at start again
  (since the Wayland fix). The preview now waits until egui reports the real window size.

## [1.3.1] - 2026-12-01

### Fixed

- The preview stayed empty (0 × 0) on Wayland sessions; the app now takes the window size
  from egui's screen rectangle, which Wayland reports.

## [1.3.0] - 2026-11-30

### Added

- Top bar buttons for fly mode, the orbit display, the Julia preview, the animation timeline
  and the explore lane, each with its key, and a field that shows whether the selected layer
  is in Mandelbrot or Julia mode (switch with J over the view).

## [1.2.1] - 2026-11-29

### Fixed

- The manual in the help window no longer crashes the app on chapters with non-ASCII
  characters next to inline markup (*Formulas* and others).

## [1.2.0] - 2026-11-29

### Added

- Formulas whose `global:` section fills arrays as large as the image (or larger than 4096
  elements) work: the section runs once per image and the other sections read its values
  (Buddhabrot colorings, attractors drawn into hit arrays). The preview computes it in the
  background.
- Seven new attractors for density layers: symmetric icons, Latoocarfian, Martin, Chip,
  Quadruptwo, Threeply and Gingerbread man; FractInt `.par` files of these orbit types (and
  hopalong) open as density layers.
- FractInt's cellular automata (*FractInt types › cellular*), also from `.par` files.
- `srand(seed)`, `#skew`, `#stretch` and `#calculationPurpose` in formulas; variables that
  are read but never set count as zero; untyped parameters called as functions are function
  parameters; blank lines after a line continuation.

## [1.1.0] - 2026-11-29

### Added

- 86 formulas from Gnofract 4D (BSD license): 48 fractal formulas (*Gnofract 4D* in the
  formula browser, with Julia mode and a start value), 36 coloring formulas and 2
  transformations (grouped in their menus). New function `cmag` (squared magnitude).

### Changed

- Exports above 2048 pixels (4K, 8K, animation frames): the glows and lens flares of light
  sources are computed at every pixel, as on posters (before, they were scaled up from a
  2048-pixel image and looked soft).

## [1.0.1] - 2026-11-29

### Changed

- `rfr-cli net-render` lists at the end how many frames or tiles every client rendered and
  how fast; clients given by address (`--client`) show their own name and graphics card.

## [1.0.0] - 2026-11-29

### Changed

- RFract 1.0: the first full release; all stages of the plan are done.
- Posters: the glows and lens flares of light sources are computed at every pixel of the
  poster (before, they came from a 2048-pixel image and were soft on large posters).
- `rfr-cli info` lists the built-in formulas by kind (fractals, colorings, transformations,
  3D formulas) and how many do not compile.

## [0.13.0] - 2026-11-28

### Added

- `rfr-cli bench`: renders a fixed set of documents (or given ones) and reports the median
  render times, for comparing builds on one machine.

- Lua scripting (*File › Scripts…*, `rfr-cli script`): scripts change the document (a Lua
  table with the fields of an `.rfr` file), render images and animations, fill the render
  queue and list formulas and their parameters; parameters declared in the script header
  get a form. Five example scripts; the Scripting chapter of the manual is the reference.
- Network rendering: render clients on other computers (`rfr-cli client`) take frames of an
  animation or tiles of an image; *File › Network render…* and `rfr-cli net-render` send the
  document with its images and formula files and put the results together (`net-clients`
  lists the clients).

### Changed

- Faster rendering: whole-number powers of z without loops (z², z³, z⁴ directly) and the
  periodicity check every 8th iteration instead of every one; on the benchmark set the GPU
  renders about 30 % faster overall (seahorse valley about 2×, distance estimation 2.2×).
- Deep zooms on the GPU about twice as fast: perturbation steps and the rebasing check run in
  plain f32 while the deltas are well inside its range (the extended exponent only for tiny
  deltas).
- 3D terrains about 20 % faster, path-traced terrains about 40 %: the ray march finds the
  height maxima without recomputing their layout for every ray, and terrains have their own
  lighting entry point on the GPU.

## [0.12.0] - 2026-11-28

### Added

- Histogram coloring (*Transfer › Histogram*): the colors spread by how often each value
  occurs in the view, so every part of the gradient covers about as many pixels.
- Post-transformations (layer section *Post-transformations*): transformation formulas
  applied to z as the coloring formulas see it, for new patterns on the same set.
- Orbit display (*View › Orbit display*, O): the orbit of the point under the cursor, with
  its iteration count and the period of orbits that stay inside.
- Julia preview (*View › Julia preview*, I): a small Julia set of the point under the cursor
  in the corner of the view; a click on it opens that Julia set.
- Distance estimation in deep views: double-float views and perturbation views (beyond
  10⁻¹⁵) color by distance instead of falling back to the smooth iteration count.
- Posters in tiles with every kind of layer: 3D objects, lit layers, layer effects, 3D
  terrains (the ground of a terrain has at most 4096 cells on its long side) and density layers
  (a first sweep over the tiles finds the largest counts for the tone curve). Tiles are now
  parts of the whole image (same sample positions and noise), so a tiled poster is the whole
  render pixel for pixel.
- Terrain walls (*Walls*, *Wall depth*, *Wall color*): a 3D terrain can be a closed block with
  sides down to a base.
- 3D terrain camera: *Camera target height* (Shift+Ctrl-drag) moves the camera up and down;
  keyframes and recorded flights include it.
- Terrain *Ground size* (×1 to ×16): the ground reaches beyond the view in rings that get
  coarser outward, so the horizon can be far away while the middle keeps its detail.
- Terrain path tracing (*Path tracing*, *Bounces*): light bounces between the surfaces and
  the sky lights them, for the denoiser.
- 3D object shapes: bicomplex Julia and Mandelbrot sets, the Sierpinski tetrahedron and an
  octahedral folding fractal; the shape is now picked from a list.
- 3D formulas (`.r3d` files in UFM syntax): 3D object layers run your own formulas on x, y, z;
  the surface comes from distance estimates by automatic derivatives. Bundled: Mandelbulb,
  Burning bulb, Bristorbrot, Mandelbox.
- Deep zooms: linear steps (bilinear approximation) for formulas that carry more than `z`
  (values kept from `init`, Phoenix and other formulas with several changing variables), on
  the CPU and the GPU; such views at 10⁻³⁰ now skip most iterations.
- Terrain fly mode: in fly mode over a 3D terrain, W/A/S/D or the arrow keys move the camera,
  E/Q rise and sink, Shift is faster and dragging looks around; flight recording follows.
- 3D objects in a terrain (*Place in terrain*): an object layer stands in the scene of the 3D
  terrain below it, seen through its camera and lit by its lights; the nearer surface hides
  the other and both cast shadows.

### Changed

- Dragging over a 3D terrain moves the ground the way the mouse goes in the 3D view
  (sideways and forward or back as the camera looks), not along the image's axes.
- Lit layers: shadows also come from parts of the relief just outside the image; large images
  read far heights at a coarser resolution.

### Fixed

- Complex square roots next to the real axis could give NaN on the GPU (also behind `asin`,
  `acos` of real values), which left dots in images.

- The parameter fields and checkboxes of transformations were hard to see (same color as
  their frame).

## [0.11.0] - 2026-11-27

### Added

- Periodicity checking and the main cardioid and bulb test: with a solid inside color,
  points inside the set stop early, so high iteration limits render much faster on views
  with large inside areas; the image stays the same.
- Automatic iteration count (*Auto* next to *Iterations*): the limit rises when the view
  needs more.
- Light sources (*Lights* in the inspector): points in the plane with a visible glow and lens
  flares (core, haze, star rays, streak, ghosts, ring, sparkles, lens dirt) with presets;
  drag them in the view. Lit layers and 3D terrains can be lit by them as point lights
  (*Document lights*), as can 3D objects; over a terrain or an object they hang at their
  height, seen through the camera, and fade out behind them. Lights can fall off with
  distance (*Reach*), and flare ghosts can be edited one by one.
- Location bookmarks (*View › Bookmarks*, Ctrl+B adds the current view): named views with
  thumbnails, saved with the document; `rfr-cli render --bookmark <name>`.

### Changed

- Development versions are published as pre-releases on the GitHub releases page (Linux,
  Windows, macOS), with the PDF manual.

### Removed

- The lens flare of the effects (ghosts of bright pixels); flares now come from lights.

## [0.10.0] - 2026-11-27

### Added

- Explore lane (*View › Explore lane*): presets, batches of random fractals (escape time,
  Julia sets, root finding, lit reliefs) framed at their edge, mutations of the current
  document (parameters, colors, view, formula), a quality filter and snapshots.
- Posters: images above 8K UHD render in tiles (export, command line, render queue) and
  are written a band at a time, so 20000 px and more fit on any graphics card.
- Render queue: settings per job (name, size, samples, frames, output file).
- Adaptive sampling (*Image › Adaptive*, on by default): pixels stop taking samples once
  they and their neighbours are smooth; renders with many samples are about three times
  faster.
- CPU renderer: guessing fills blocks inside the set from their border, so inside areas
  render two to three times faster without a graphics card (`rfr-cli --no-guess` computes every
  pixel).
- Manual: how-tos (deep zoom movie, poster, landscape fly-over, music video, exploring,
  parameter files, overnight renders); the introduction describes the current program.

## [0.9.0] - 2026-11-27

### Added

- Animation (core and command line): keyframes are whole documents, every number blends
  between them (monotone cubic, distances on a log scale, angles the short way); the view
  zooms at an even pace in log space with the target staying put, exact at any depth;
  timing per keyframe (frames, easing) or steady (length, ease in and out); palette rotation;
  motion blur (shutter); `rfr-cli animate` writes MP4 (H.264, H.265, AV1), MOV (ProRes),
  WebM, GIF through ffmpeg, or PNG frames. In the app: *View › Timeline* with keyframes,
  scrubbing, playback in the view, timing, palette rotation, motion blur and *Export
  animation…*. *Zoom sequence*: a straight deep zoom composed from one image per doubling
  of the zoom (many times faster for long zooms).
- Fly mode (*View › Fly mode*, F): hold the left mouse button to fly into the fractal toward
  the cursor, the right one to fly out, the wheel sets the speed; the speed ramps up and
  down smoothly.
- Flight recording in the timeline: the view and the 3D cameras while navigating become
  keyframes (as few as the *Tolerance* allows) with the recorded timing (*As flown*, speed
  changes smoothed); the *Cameraman* smooths jerky moves.
- Drivers: document values computed by expressions in every frame (time, keyframe position,
  the keyframed value, other values, sound levels), with a curve per driver in the timeline.
- Sound: a sound file under exported movies; drivers can follow its loudness, bass, mids and
  treble (analysed once with ffmpeg, stored in the document).
- Render queue (*File › Render queue…*): images and animations rendered one after the other,
  kept between sessions; `rfr-cli batch` runs a queue file or a list of documents.

## [0.8.0] - 2026-11-27

### Changed

- 3D terrain: its own *Terrain height* (a share of the image height) instead of the relief,
  with heights normalized per source; before, the set rose as a column thousands of pixels
  high and the walls looked like streaks.

### Fixed

- 3D terrain: the ground no longer moves between render passes (its heights stay at the
  pixel centers), which left translucent, blurred stair steps along edges seen from low
  cameras; rays that skim the ground no longer run out of steps on large images.

### Added

- Effects on the finished image (inspector section *Effects*): exposure, tone mapping
  (Reinhard, ACES, filmic, AgX), contrast, saturation, white balance, split toning, bloom,
  streaks, sharpening, lens distortion, chromatic aberration, vignette and film grain; the
  preview (GPU) and the export (GPU or CPU, command line) show the same.
- Effects: god rays toward a light position, lens flares (ghosts and halo), levels (black
  and white point, midtones), a five-point tone curve and spectral chromatic aberration.
- *Denoise exports* (Effects): exports and command line renders through Intel Open Image
  Denoise, with an amount; with lit layers or 3D objects helped by albedo and normal images
  (fine detail stays sharp); the export message names the device.
- Procedural noise in the formula language (`noise`, `perlin`, `voronoi`) and the colorings
  *Noise pattern* (value, Perlin, Voronoi or fractal noise; as lit heights a bump texture)
  and *Image along the bands*.
- Layer effects (inspector section *Layer effects*): drop shadow, outer glow, inner glow and
  neon edges by distance estimation, on the GPU and the CPU.

## [0.7.0] - 2026-11-27

### Added

- 3D object layers: Mandelbulb, quaternion Julia sets, Mandelbox and Menger sponge, sphere
  traced by their distance estimates from an orbiting camera (drag to orbit), lit with the
  lighting of lit layers (shadows, occlusion, reflections) and colored by an orbit trap; on
  the GPU and the CPU.
- Lit layers: any layer except density layers can be shaded as a relief (heights from the
  smooth iteration count, the coloring value or the brightness) with ambient light, diffuse
  light and highlights (GGX or Blinn-Phong) from up to four colored lights; on the GPU and
  the CPU. Brightness heights on image layers give bump maps. Soft shadows over the relief,
  ambient occlusion, reflections of a sky or a panorama image, heights from distance
  estimation. *3D terrain* shows the relief as a landscape under an orbiting perspective
  camera (height-field ray tracing over a maximum pyramid of the heights); Ctrl-drag orbits
  the camera, Ctrl-wheel changes its distance.

### Fixed

- The app could crash at start with "wgpu error: Out of Memory" when the interface scale
  was below 100 %: the first frames laid out the preview for a huge default screen. The
  preview is now never larger than the window, and a render too large for the GPU shows a
  message instead of crashing.

## [0.6.0] - 2026-11-27

### Added

- Density layers: orbits of the layer's formula from random start points, counted per pixel
  and tone-mapped (log density): Buddhabrot (escaping orbits), anti-Buddhabrot (captive
  orbits), Nebulabrot (three channels with their own iteration limits) and strange attractors,
  on the GPU and the CPU. New bundled family *Attractors* (Clifford, de Jong, Hopalong,
  Gumowski–Mira, Ikeda, Tinkerbell, Pickover, Lorenz, Rössler) and the gradients *Ember* and
  *Starlight*.
- L-system density layers: the turtle's strokes, antialiased, with presets and FractInt `.l`
  import.
- Kleinian density layers: limit sets of two-generator groups (Grandma's recipe from two
  traces, Riley's recipe; the Apollonian gasket among the presets).
- IFS density layers: the chaos game over affine maps with weights and variations (as in
  fractal flames), presets, view fitting, FractInt `.ifs` import.
- Formulas *Truchet tiles*, *Sierpinski carpet* and *Root finding (polynomial)* (Newton,
  Halley or Schröder steps for any polynomial up to degree 6, relaxation, Nova).
- Density layers: *Metropolis* sampling for zoomed Buddhabrots and anti-Buddhabrots (start
  points from Markov chains that favor orbits through the view, weighted so the density stays
  the same as with uniform start points).
- Formula language: `deriv(e, x)` gives the derivative of an expression with respect to a
  variable (also through variables assigned before), the same on the GPU and the CPU.
- Formula *Root finding (function)*: Newton, Halley, Schröder or Householder steps for
  f(z) = a·fn1(z)^p + b·fn2(z) + c, with derivatives from `deriv`.
- *Lyapunov* formula (Markus–Lyapunov sequences) with the *Lyapunov exponent* coloring;
  bundled formulas can suggest their coloring.
- Fill and image layers (layer menu): solid fill, gradient fill (new *Gradient fill*
  coloring: linear, radial, conical) and image layers.

## [0.5.0] - 2026-11-26

### Added

- Views at any depth: the zoom is kept as a number with an extended exponent and the center
  as exact decimal text; panning and zooming stay exact below 1e-308. The *Zoom* field takes
  text such as `1e500`.
- Deep zoom by perturbation on the GPU and the CPU: a reference orbit in arbitrary precision
  at the view center, every sample iterates its difference with an extended exponent and
  rebasing. The perturbed iteration is derived from the formula itself (sums, products,
  integer powers, conj, abs, real/imag parts), so Mandelbrot powers, Burning Ship, Celtic,
  Buffalo, Tricorn and similar formulas zoom past 1e-308. The reference orbit stays while
  you navigate near it. The status bar shows *perturbation*; it warns only about layers that
  cannot be perturbed.
- Bilinear approximation (BLA) for deep zooms: linear steps derived from the formula skip
  hundreds to thousands of iterations where the difference to the reference stays small
  (about 20× faster at 1e-30 with 50 000 iterations).
- New reference orbits are computed in the background while the old one keeps rendering
  (status bar: *reference orbit…*); a reference shorter than the iteration limit stays usable
  (rebasing), so changing the iterations does not wait either.

## [0.4.1] - 2026-11-26

### Added

- UFM classes: class libraries (.ulb) from the formula folders, objects, methods,
  inheritance, base class and static calls, object fields and arrays, `return`, object
  parameters (plugins) with their own parameters, chosen in the inspector. Objects are
  compiled into plain formula code, so class formulas render on the GPU.
- RFract's own versions of common standard classes (Mandelbrot, Julia, Pixel, Newton, Smooth,
  Gradient, Default, Orbit Traps, Direct Orbit Traps, a trap mode, 18 trap shapes, Exponential
  Smoothing, Distance Estimator, Height Transfer).
- Color function parameters (merge modes, `@f(color1, color2)`).
- Arrays of objects (`TrapShape m_Elements[10]`, `setLength`, `length`): objects stored at
  known indexes, counting loops that make or use objects are unrolled, elements chosen by an
  index known only while rendering are picked at run time; objects in conditions test for
  null (`if m_Elements[j]`). Merge classes such as `TransformMerge` and `TrapShapeMerge`
  compile.
- Object arrays sized by an int parameter with a maximum; loops up to such a parameter unroll
  to the maximum and check the condition while rendering.
- Objects chosen while rendering: variables and array elements that refer to different
  objects depending on conditions, indexes from parameters or the branch a method returns
  from (was an error).
- Method calls on array elements as statements (`m_Elements[j].Init(pz)`).
- Image parameters: `Image param` chooses a PNG or JPEG file in the inspector; formulas read
  it through image objects (`getColor`, `getPixel`, `getWidth`, `getHeight`, `getEmpty`) on
  the CPU and the GPU. Image classes of class libraries (`ImageImport`) work.
- Functions declared in formula sections (`complex func f(…) … endfunc`); arrays are passed
  to functions and methods by reference; `complex b[n] = a` and `b = a` copy arrays.
- Assignments inside expressions (`(x = sqrt(y)) < 1`, `abs(r = random(r))`,
  `until (i = i + 1) >= 10`); a single `=` inside parentheses was a comparison before, which
  computed such formulas wrongly.
- Arithmetic on colors: `+`, `-`, `*`, `/` channel by channel, numbers apply to all four
  channels (`c1 * t + c2 * (1 - t)`).
- The *Image* coloring: an image file looked up by the final z, the pixel or the orbit's
  closest approach (image trap), with size, angle, proportions and tiling.

### Fixed

- `0^0` is 1 in complex and real powers (was 0).

## [0.4.0] - 2026-11-25

Stage 3: formula language compatibility (UFM and FractInt).

### Added

- UFM formulas: arrays (fixed and dynamic), the `color` type with color parameters and color
  functions, direct coloring through `#color`, merge functions, `random(seed)`,
  `#randomrange`, assignments to parameters, FractInt syntax inside UFM files and the
  `$define`/`$ifdef` preprocessor, several statements per line.
- Coloring *Direct color (hue by angle)*.
- Formula folders (File › Preferences): RFract indexes the user's .ufm, .frm, .ucl and .uxf
  files in the background and lists them in the browser under *User formulas*, in the coloring
  picker and in *Add a transformation*; formulas compile when they are picked.
- FractInt .frm formula files (symmetry suffixes ignored, `rotskew`, `magxmag`, variables that
  start at zero, `f(a, b)` as `f((a, b))`, `end if`, a final assignment as the bailout).
- rfr-cli: `--formula-dir <folder>` makes the formulas of a folder available to every command.
- Parameter files (.upr): File › Open lists their images; layers, view, formulas, colorings,
  transformations and gradients are converted, standard formulas map onto built-in ones, and
  an *Import notes* window lists what did not carry over. rfr-cli renders .upr images
  (`--entry`) and checks whole folders (`upr --check`, optional thumbnails).
- Formula *Pixel (plane only)* and colorings *Iteration count* and *Value of z*.
- FractInt types: 40 escape-time types of FractInt (lambda, fn types, phoenix, Barnsley,
  Man-o-war, spider, Marks, Halley, complex Newton, popcorn Julia, tetrate, unity, Lyapunov,
  …) as formulas with FractInt's parameter layout.
- FractInt parameter files (.par): types, parameters, functions, view (corners with rotation,
  center-mag), iteration limit, inside color, palettes (`colors=` and .map files, FractInt's
  default VGA palette otherwise), `type=formula` from the formula folders. rfr-cli
  `params --check` covers .par files too.
- UFM functions `isNaN` and `isInf`.
- Formula editor: *Source* shows a formula's entry, checks it while typing and saves it back
  into its file (the view follows); built-in formulas can be copied into the formula folder;
  **+** above the formula list creates new formulas from templates.
- The inspector shows why a formula does not compile.
- Color parameters in the inspector (color picker).

### Changed

- Formula parameters: up to 4096 values per layer (was 256).

## [0.3.0] - 2026-11-25

Stage 2: layers, coloring, transformations, gradients.

### Added

- Layers: any number of fractal layers and groups with 18 merge modes (Normal, Multiply,
  Screen, Overlay, Soft/Hard light, Color dodge/burn, Darken, Lighten, Difference, Exclusion,
  Add, Subtract, Hue, Saturation, Color, Luminosity), opacity and visibility; fractal masks
  (brightness or alpha, invertible) for layers and groups; layer list with add, duplicate,
  delete, move, group and ungroup.
- 13 coloring algorithms as formulas: orbit traps (point, line, circle, cross, square, spiral,
  astroid, heart), triangle inequality average, curvature and stripe averages, exponential
  smoothing, binary decomposition, field lines, decomposition, Gaussian integer, Pickover
  stalks, epsilon cross, closest approach and its iteration.
- 11 transformations: affine, mirror, kaleidoscope, polar coordinates, circle inversion,
  Möbius, Riemann sphere, tiling, twirl, ripple, Droste spiral; several per layer, in order.
- Gradients with an opacity curve; solid colors with opacity; background color with opacity
  (transparent PNG export, checkerboard in the view).
- Gradient import (.ugr, .map, .ggr, .gpl, .cpt) and export (.ugr, .map, .ggr).
- Color cycling in the view (View › Cycle colors, play button).
- rfr-cli formulas --check also checks coloring (.ucl) and transformation (.uxf) files.

### Changed

- Documents are version 2 (version 1 files open unchanged).

## [0.2.0] - 2026-11-25

Stage 1: escape-time core and viewer.

### Added

- Formula language with two front ends: UFM syntax (RFract's own formulas) and FractalPark
  FRM-like v1; one typed IR, compiled for the CPU and generated as WGSL for the GPU.
- 552 built-in formulas: 18 RFract formulas (Mandelbrot, Multibrot, Burning Ship, Tricorn,
  Celtic, Buffalo, Perpendicular, Phoenix, Lambda, Magnet I/II, Newton, Nova, Spider, Manowar,
  Barnsley 1–3) and the 534 FractalPark formulas.
- GPU renderer with progressive anti-aliasing, automatic double-float precision for deep views
  (clean to about 10¹² at full HD) and automatic derivatives for distance estimation; CPU
  reference renderer with the same results.
- Coloring: smooth iteration count (divergent and convergent formulas), bands, distance
  estimation, solid; inside solid, magnitude or angle; transfer, density and offset.
- Gradients blended in OKLab with presets; gradient editor with generator, adjustments and
  tools (from RMandelbulb3D).
- View navigation: drag, wheel zoom at the cursor, box zoom, rotation, double-click zoom,
  Julia sets by Alt+click or J, reset view.
- Formula browser with search, inspector for parameters, iterations, Julia mode, coloring,
  view and image size; undo/redo for every change including the view.
- Documents (.rfr), PNG export with the embedded document (opens again as its settings).
- rfr-cli render (GPU, or --cpu), formulas, formulas --check.

## [0.1.0] - 2026-11-25

Stage 0: foundation and distribution.

### Added

- Program shell: window with the final panel layout (layers, inspector, timeline, explore
  lane, viewport), preferences (UI scale, font size), help window with the embedded manual.
- `rfr-cli info`: version, graphics card, denoiser and settings folders; `rfr-cli --version`.
- Release packages for Linux (tar.gz, AppImage), Windows (zip) and macOS (arm64 and x86_64,
  unsigned) built by GitHub Actions, with the denoiser and the PDF manual.
- FractalPark's published formula library (534 formulas, MIT) bundled as source for the
  built-in formulas; credited in NOTICE, THIRD_PARTY_NOTICES.md and Help › About.
