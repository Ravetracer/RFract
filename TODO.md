# TODO

The stages and their scope are in PLAN.md. This file holds the next concrete steps and wishes
that come up along the way.

## Speed work (before 1.0.0)

`rfr-cli bench` (14 cases + julia, minibrot; 1080p) on the development laptop (RTX A2000
Laptop, shared with other work: compare medians of the same run only).
Totals of the 14 original cases: 19.97 s → 12.18 s (−39 %).

- [x] `c_powi` / `Cx::powi` without loops for n = 2, 3, 4 and by squaring otherwise (same
      products): seahorse 1.34 → 0.80 s, distance 1.82 → 0.96 s; total 19.97 → 14.33 s.
- [x] Periodicity check every 8th iteration (z saved at the powers of two from 8): checking
      every iteration cost more than it saved where the bulb test takes the inside (seahorse
      0.78 → 0.66 s, minibrot 0.43 → 0.36 s, julia 0.38 → 0.33 s).
- [x] Linear steps searched from the shortest up (radii shrink with the length): same steps,
      one check where none applies; no measurable change at 1e-40.
- Tried and dropped: periodicity for inside coloring formulas once their state settles
  (orbit traps); the traps rarely settle before the iteration limit (the minimum keeps
  shrinking while the orbit converges), so the check made renders 20 % slower.
- [x] Deep zooms: perturbation steps (`PertGen::fexpr`, rule for rule) and the rebase check in
      plain f32 while every delta's exponent is within ±60; the extended exponent only for
      tiny deltas. 1e-40 example (4000 iterations, 22 % stepped one by one, the rest linear
      steps): 1.05 → 0.50 s. Distance estimation keeps floatexp; the CPU keeps Fx (f64).
- [x] Terrains: `l_trace_in` tracked the height-maxima base per level in a 32-entry array
      filled with an O(levels²) setup on every ray; now the base follows the level (one size
      per step). Terrains got their own entry point (`lit_ter`; `lit` for flat lit layers),
      since the bigger terrain code slowed flat lit layers by 18 % through register use.
      Terrain 1.00 → 0.81 s, path tracing 2.2 → 1.35 s, flat lit layers unchanged.
- Tried and dropped: both colorings looping, iterate with the inside coloring only and run
      escaped orbits again with the outside one (results identical): no faster for traps,
      4–15 % slower for layers and kaleidoscope (the replay runs as divergent work in warps
      whose inside pixels still iterate).
- Coloring-heavy layers stay as they are (their inside orbits need every iteration).

## Stage 11 – Network rendering and scripting

- [x] Network rendering (`rfr-net`, port of `rmb-net`): frames and poster tiles on render nodes.
      Frames (runs of frames for zoom sequences), tiles of 512 px with the server finishing
      them (`poster::finish_tile`, glow from `poster::whole_glow`, PNG bands), density counts
      first (`Unit::Maxima`); files: images by absolute path, user formula files by their
      folder path (client sets its formula folder per job). App window, CLI `client`,
      `net-render`, `net-clients`; loopback test.
- [x] Stage 11 exit: an animation and a poster across two machines (laptop with GPU + a
      second computer by `--client`, since its UDP announcements did not arrive): the 12000 ×
      6750 poster identical to the local render (MAE 0), deep-zoom frames within sampling
      noise.
- [x] Lua scripting (from RWildFire): `rfr-script` (mlua 5.4; the document as a Lua table via
      serde, read back as `Document`; `rfr` module: document, layer, copy, load, save, render,
      animate (through `batch::run_job`), queue, formulas, params, zoom, pan, add_keyframe,
      dump), header parameters as in RWildFire, app window `script_window.rs`, CLI `script`;
      reference = manual chapter 14.

## Stage 10 – Road to 1.0

Open points of the earlier stages (their notes below stay for the details).

- [x] Periodicity checking (Brent, power-of-two saves; formulas whose loop is a map of z
      alone, `formula/period.rs`) and the main cardioid/period-2 bulb test (`rfract:Mandelbrot`
      power 2 from 0); only with a solid inside, not in double-float (GPU) and perturbation
      views. Tolerance pixel/65536, floors 3.6e-15 (f64) and 2.4e-7 (f32). Images identical
      to before; CPU 1080p heavy view 141 s → 4 s (timings with a busy GPU, rough).
- [x] Automatic iteration count: layer flag `auto_iterations`, app probes after the view
      settles (`render/iterations.rs`, 192 px CPU probe, doubles while >1 % escape in the
      second half and some stay inside; never lowers).
- [x] Light sources (from RMandelbulb3D): document lights (`doc.lights`, exact plane
      positions), visible glow (2D shapes), lens flares with presets (`flare.rs`, ported),
      CPU image added as glow (`post::Glow::with_lights`, GPU: `levels` region 5 at
      `post::light_size`), inspector section, gizmos (drag, select), keyframes interpolate
      positions. The threshold flare of the effects is gone.
- [x] Light sources, part 2: point lighting of lit layers and terrains by the document lights
      (`Lighting::scene_lights`, `LightPlan::points`, CPU and GPU, shadows up to the light);
      terrain views place glow, flare and gizmo through the camera (`flare::screen_pos`,
      `position_at`; the camera's center height from one CPU sample).
- [x] Light sources, part 3: 3D objects lit by the document lights (plane = ground through
      the object, one image height = its diameter), projection/drag/occlusion for terrains
      and objects (`flare::View3d`, `visibility`), falloff (`reach`), ghost list editor.
      Exports and posters evaluate the lights at every pixel (`flare::Lights`,
      `Glow::with_exact_lights`); only the preview uses the light image (`post::LIGHT_SIDE`).
- [x] Location bookmarks: `doc.bookmarks` (name + view, saved in the document, skipped by
      keyframe blending), *View › Bookmarks* window with thumbnails (explore renderer),
      Ctrl+B, `rfr-cli render --bookmark`.
- [x] Histogram coloring: `Transfer::Histogram` maps the value through quantiles of the
      view (`render/histogram.rs`, 128² px CPU probe, cached; 257 quantiles per region in
      the layer's gradient buffer, `kernel.wgsl` `hist_cdf`); posters take the whole
      view's tables (`Plan::region`).
- [x] Post-transformations: `Layer::post_transforms` (transformation formulas) on z as the
      coloring formulas see it, every value of the orbit once (`render::cpu` `PostZ`,
      `codegen` `post_tf`, `pz`/`pzp`/`psolid`); dropped from the plan without a coloring
      formula; deep zooms take no linear steps with them (`coloring_loops`).
- [x] Orbit display (`render::orbit::Tracer`, f64, period of inside orbits) and Julia preview
      inset (`rfr-app` `inset.rs`, CPU render in the background, newest request only, at most
      1000 iterations; a click opens the Julia set).
- [x] Distance estimation in double-float views (`Mode::DualDf64`, `scalar_dd_dual.wgsl`:
      double-float values, f32 derivatives) and perturbation views (forward-mode derivatives
      of the full values with an extended exponent, `Perturbation::eval_deriv`, codegen
      `PertGen::dexpr`; no linear steps then). Derivatives are per pixel everywhere
      (`OrbitResult::dz`). The CPU reference is slow there (no BLA, `Cfx` per operation).
- [x] Windows of a larger frame: poster tiles with lit layers, effects, density layers and 3D
      objects; shadow field margin.
  - [x] Part 1: `Plan::window` (`Window`), both renderers compute positions, jitter and random
        streams in whole-image pixels; posters render windows (pixel-identical to the whole
        render, CPU guessing on the whole image's grid); 3D objects tile.
  - [x] Part 2: flat lit layers and layer effects: `light::Grids` (a far field over the image
        and the shading's reach beyond it, coarser above `FAR_SIDE`; a near field around the
        window when the far one is coarse; lookups within `NEAR_MARGIN` of the pixel read the
        near one), so windows shade exactly like the whole image; shadows from beyond the
        border.
  - [x] Part 3: terrains: the field of the whole view (step `terrain_step`, at most
        `far_side` cells on the long side, lookups in cells), camera rays of whole-image pixels
        (`camera_ray_in`); lengths in field cells.
  - [x] Part 4: density layers: `Histogram` of the window (whole-image pixels in, the rest
        dropped; Metropolis scores on the whole image), `density_maxima` (first sweep over the
        tiles), `Plan::with_density_max` (the whole image's largest counts per pass).
- [x] Terrain: larger than the view, walls down to a base, optional path tracing into OIDN.
  - [x] Larger than the view: `Lighting::ground`, `light::Rings` (levels of the view's cells,
        2^j apart around the middle; outer bands blended into the next level; the trace runs
        through the rings in order, each part in its own level's maxima).
  - [x] Path tracing (`Lighting::path_tracing`, `bounces`; `Fields::path`: direct light with
        shadows, cosine-weighted bounces through the rings, the sky times the ambient strength;
        the denoiser's albedo and normal images render without it).
  - [x] Walls down to a base (`Lighting::walls`, `Hit::Wall`, base below the source's lowest
        ground; walls lit without shadows, edge colors fading to the wall color).
- [x] Terrain camera: camera-relative dragging (`viewport::terrain_drag`), target height
      (`Camera::target`, Shift+Ctrl-drag; a fifth camera path channel).
- [x] Terrain fly mode: move the camera freely (WASD or arrow keys, mouse look), with flight
      recording (`viewport::terrain_fly`: keys move the orbit point along the camera's axes,
      looking turns about the camera's position, `look_shift`/`fly_shift`).
- [x] 3D objects: bicomplex Julia and more DE formulas, 3D formula programs, depth compositing
      with terrains.
  - [x] Bicomplex Julia/Mandelbrot (idempotent basis: the product of two complex sets, distance
        from the two complex estimates), Sierpinski tetrahedron, octahedral folds.
  - [x] 3D formula programs: `ProgramKind::Object` (`.r3d`), real `x`, `y`, `z` and `#px…#cz`
        (`Sys::P3`, `Sys::C3`), `Dual3` gradients (CPU, `scalar_dual3.wgsl`), distance from the
        Jacobian (Frobenius / √3; `distance = "linear"`), `bound`; `codegen::object_kernel`.
  - [x] Depth compositing: 3D objects placed into a terrain's scene (`doc::Placement`,
        `light::SceneObject`/`Place`, `Plan::build` attaches the object to the terrain below;
        nearer surface wins, shadows both ways; path-traced bounces do not see the object).
- [x] Perturbation: BLA for formulas with more than z, double-float reference values on the
      GPU, fallback or hint for formulas that cannot be perturbed.
  - [x] BLA with several carried locals (`BlaShape`: changing locals up to 4 as the state,
        locals only read as inputs next to δc; 2 × 2 `Mfx` blocks, σ_min by Jacobi;
        `codegen::pert_code` and `pack_bla` with the general layout). 146 of 352 perturbable
        library formulas had no BLA before.
  - [x] Double-float reference values: not needed. f32 reference values add the same relative
        error per step as the f32 delta arithmetic; CPU/GPU match at 1e-31 with orbits of tens
        of thousands of iterations (MAE 1.3 %).
  - [x] Hint: the status bar names the layers that cannot be perturbed (no bignum fallback:
        far too slow per pixel).
- [x] Exit: full renders of stage 8 (deep zoom from the app, 1080p fly-over): the deep zoom
      (1800 frames to 1e-40) through the app's render queue in 48:47, the 1080p fly-over
      (600 frames, 8 samples, motion blur) through the CLI in 12 min; both checked frame by
      frame at sample times.

## Stage 9 – Explore, scale, polish

- [x] Explore lane: presets (the manual's examples), random documents framed by zooming into
      the busiest part of a neutral preview, mutations (parameters, colors, view, formula),
      quality filter (noise and contrast of the thumbnail), snapshots.
- [x] Tiled poster renders (20k+ px, tile-wise denoising): exact tiles for per-pixel layers,
      effects per region with margins, glow from a 4K render, PNG written in bands (20000 ×
      11250 in 76 s, 0.7 GB memory). Lit layers, layer effects, density layers and 3D
      objects tile since stage 10 (windows of a larger frame).
- [x] Render queue polish: settings per job (size, samples, frames, output); posters above
      8K render in tiles as jobs.
- [x] Adaptive sampling: running mean per pixel, statistics (Σ√L, Σ L), done after 32
      samples when the pixel and its four neighbours are settled; layer kernels and the
      accumulation skip done pixels (CPU and GPU). 1080p, 256 spp: 19 s → 6 s, same error.
- [x] Shader cache on disk: not needed, the drivers cache compiled shaders (NVIDIA: 130–720 ms
      first, 20–80 ms after).
- [x] CPU guessing (solid guessing per 16-px tile on every pass): blocks whose border stayed
      inside with one color are filled; 1280×720 views with large inside areas 2.4–2.9×
      faster. Loses isolated slow-escaping pixels inside such blocks (seahorse example:
      270 of 921600 pixels at 4 spp); `rfr-cli --no-guess` turns it off.
- [x] Manual: how-tos chapter, introduction updated, screenshots of the timeline, explore lane
      and render queue; example documents as explore presets.
- Network rendering and Lua scripting moved to stage 11; shared crate extraction stays an idea.

## Stage 8 – Animation

- [x] Core: keyframes as documents, JSON blend (monotone cubic, log fields, unwrapped angles),
      view path (log zoom, target in place, exact centers), timing per keyframe or steady,
      palette rotation, motion blur (sub-frames over the shutter).
- [x] Frame rendering (one renderer for all frames, reference orbits waited for), video
      through ffmpeg (H.264, H.265, AV1, ProRes, VP9, GIF) or PNG frames, `rfr-cli animate`.
- [x] Timeline in the app: keyframes from the current document, scrubbing, preview playback,
      animation export with progress.
- [x] Deep-zoom sequence mode: one image per 2× zoom step (at twice the frame size, kept in
      memory two at a time), frames composed by scaling; motion blur by blending zooms.
- [x] Fly mode (hold to fly in/out toward the cursor, smooth speed ramps), flight recording →
      keyframes (fewest within a tolerance), recorded timing with smoothed speed, cameraman
      smoothing (Gaussian, scale-aware centers, ends kept).
- [x] Drivers and expressions, audio-reactive values (sound under the movie), render queue
      (app window, `rfr-cli batch`).
- [x] Exit: 1-minute 1080p deep zoom with palette rotation and motion blur (app and CLI);
      fly-over of a lit Mandelbrot landscape.
      Note: the full render ran through the CLI (1800 frames to 1e-40, 52 min,
      `docs/manual/examples/deep-zoom.rfr`). The same render from the app (render queue) and
      the 1080p fly-over (`docs/manual/examples/flyover.rfr`) were done in stage 10.

## Stage 7 – Effects and textures

- [x] Global post: exposure, tone mapping (Reinhard, ACES, filmic, AgX), contrast,
      saturation, white balance, split toning, bloom pyramid, streaks, sharpen, lens
      distortion, chromatic aberration, vignette, grain; preview and export agree.
- [x] More post: lens flares and god rays (light position), curves and levels, spectral
      chromatic aberration.
- [x] Layer effects: DE-based edge glow (neon), drop shadow, outer and inner glow (emboss:
      lit layers with brightness heights).
- [x] Texture mapping: image textures through coloring coordinates (final z, pixel, orbit
      trap, iteration × angle), procedural patterns (value, Perlin, Voronoi, fractal noise),
      textures as bumps (lit layers with coloring heights).
- [x] Droste (log-polar spiral) as a transformation (the *Droste spiral* of stage 2).
- [x] Denoiser (OIDN) for exports and the command line (color only).
- [x] Denoiser: albedo and normal images from lit layers and objects (keeps fine detail).
- [x] Exit: effects available in preview and export with identical results (tested within 1/255).

## Stage 6 – 3D looks: lighting, 2.5D, 3D objects

- [x] Lit layers: a height field per pass (smooth iterations, coloring value, luminance),
      normals from neighboring heights, ambient + diffuse + specular (Blinn-Phong, GGX), up to
      four colored lights; CPU and GPU (field pre-pass like density layers). Luminance on image
      layers gives bump maps.
- [x] Shadows marched over the height field, ambient occlusion (shadows from beyond the image
      border through the field margin of stage 10).
- [x] Environment reflections (gradient sky or image), distance estimation as height source.
- [x] 3D height view: the field as a terrain under a perspective camera (height-field
      ray tracing over a maximum pyramid, CPU and GPU).
- [x] Terrain: orbit (Ctrl-drag) and dolly (Ctrl-wheel) the camera with the mouse.
- [x] Terrain: larger than the view (more detail near the camera), optional walls down to a
      base, optional path tracing into OIDN (done in stage 10).
- [x] 3D object layers: Mandelbulb, quaternion Julia, Mandelbox, Menger sponge, sphere traced
      with the same lights (shadows, occlusion, reflections).
- [x] 3D objects: bicomplex Julia and more DE formulas, formulas from the formula language
      (3D programs), depth for compositing with terrains (done in stage 10).
- [x] Exit: lit 2.5D renders, 3D terrains and objects (the fly-over moved to stage 8).

## Stage 5 – More fractal types (layer kinds)

- [x] Density layers (CPU and GPU): Buddhabrot, anti-Buddhabrot, Nebulabrot, strange
      attractors (bundled family), log-density tone mapping, restart while the counts fill.
- [x] Lyapunov (Markus–Lyapunov sequences) with its coloring.
- [x] Fill and image layers (presets of the Pixel formula), gradient fill coloring.
- [x] IFS density layers (affine maps, ten variations, presets, view fitting) and `.ifs` import.
- [x] Root finding for polynomials (Newton, Halley, Schröder, relaxation, Nova).
- [x] Root finding for any formula with derivatives from the compiler (`deriv(e, x)`).
- [x] Kleinian limit sets (Grandma's recipe, Riley; Maskit and the Apollonian gasket as cases).
- [x] Truchet tiles and the Sierpinski carpet.
- [x] L-systems (density layer of strokes, presets, `.l` import).
- [x] Density layers: Metropolis–Hastings sampling for zoomed Buddhabrots.

## Stage 4 – Deep zoom

- [x] Views at any depth (floatexp radius, decimal center, exact panning and zooming).
- [x] Perturbation derived from the formula (sums, products, quotients, integer powers, conj,
      abs via diffabs, real/imag/flip), bignum reference orbit (dashu), floatexp deltas with
      rebasing; CPU and GPU (`Mode::Pert`), parity tests.
- [x] BLA (linear steps derived from the formula, binary table, floatexp matrices).
- [x] Reference orbit kept while navigating near it, new ones in the background.
- [x] Periodicity checking and interior checks (cardioid/bulbs) for faster inside regions.
- [x] Automatic iteration count (raise while pixels at the limit border escaping ones).
- [x] Location bookmarks.
- [x] Distance estimation in perturbation views (derivative deltas), BLA for formulas that
      carry more than z, reference values in double-float on the GPU (long orbits).
- [x] Formulas that cannot be perturbed: CPU arbitrary-precision fallback (slow) or a hint.
      (These five: done in stage 10; df64 reference values judged unnecessary.)

## Stage 3b – UFM classes (done, v0.4.1)

- Classes, inheritance, methods, static and base calls, fields, object parameters (plugins)
  with nested parameters, casts, compiled into plain IR (GPU and CPU); arrays of objects,
  counting loops unrolled (also up to a parameter's maximum), objects chosen at run time
  (tags), image parameters and the *Image* coloring, arithmetic on colors, assignments inside
  expressions, formula functions, array copies, RFract's standard classes on top of
  `common.ulb` (formulas, colorings, orbit traps, trap shapes, transfers).
- Local database (default plugins): 97.9 % of all entries compile and render (was 97.3 %);
  class colorings 65 of 80 (was 35), class fractal formulas 43 of 48 (was 36); classic
  fractal formulas 98.9 %, colorings 90.4 %, transformations 97.9 %.
- [x] After 1.1.0: global sections with image-sized or large arrays run once per image
      (`Program::global`, `cpu::run_global`, `Prog::globals` at plan build, cached, in the
      background for the preview; GPU reads them from the layer's image buffer, `g_*`);
      `srand`, `#skew`, `#stretch`, `#calculationPurpose`, implicit zero variables, untyped
      parameters called as functions, blank lines after continuations. Local database:
      97.9 % → 99.3 % (274 → 88 failures; classic colorings 90.4 % → 98.1 %).
- [x] FractInt types: icons, latoocarfian, martin, chip, quadruptwo, threeply, hopalong,
      gingerbreadman as attractor density layers; cellular as a formula with a global
      section. FractInt's own `.par` files: unavailable types 108 → 48 of 216 images.
- [x] FractInt import gaps: IFS and L-systems from `.par`, bifurcation types, inverse Julia,
      Mandelbrot cloud, dynamic, popcorn, Hénon, kamtorus, 3D orbit types (lorenz, rossler3d,
      pickover, icons3d with FractInt's view), 20 more escape-time types (quat, hypercomplex,
      escher_julia, mandelbrotmix4, frothybasin, …), 4:3 screen with stretched views
      (`LinearMap`), `params=` defaults, center-mag rotation sign, double-float parameters on
      the GPU. All 216 images of FractInt's own `.par` files open; not supported: ant,
      diffusion, plasma, julibrot, ifs3d, test; stereo pairs.
- Open: class libraries that are not in the database (`JLB_SwitchCombo`, …), the ray
  tracers' huge object lists, loops that change which object a variable refers to, arrays
  over 4096 elements outside global sections, global arrays sized with `setLength`.
- [x] Cranelift JIT for the CPU path (`formula/jit.rs`): sections, the whole iteration loop
      and the colorings' loops fused into it; bit-identical to the closures (all bundled
      programs, 12949 of 13192 programs of the local UFM database). 640×360 × 4 samples,
      same-run A/B: seahorse 0.55 → 0.22 s, kaleidoscope 2.0 → 0.8 s, traps 18 → 1.1 s,
      layers 23 → 1.4 s; distance estimation (dual numbers) and deep zooms keep the
      closures. Open: dual numbers, perturbation.

## Done in stage 3 (v0.4.0)

- UFM: arrays, color type and direct coloring, FractInt syntax, preprocessor; local database:
  classic fractal formulas 98.4 %, colorings 89.1 %, transformations 97.1 % compile and render.
- FractInt: `.frm` files 98.6 % (orgform), 40 escape-time types, `.par` with palettes.
- Formula folders, `.upr` import (all 1571 images open, 51.6 % without notes), formula editor.
- Assignments inside expressions, color function parameters (`color func` with merge modes)
  and UFM user functions followed in stage 3b. Image-sized arrays and the orbit, attractor,
  IFS and cellular FractInt types are open (see stage 3b).

## Open points from stage 2

- Histogram coloring: done in stage 10.
- Post-transformations: done in stage 10.

## Open points from stage 1

- Distance estimation in double-float views: done in stage 10.
- Integer arithmetic: the CPU uses 64-bit, the GPU 32-bit integers (only differs on overflow).
- Orbit display and Julia preview inset: done in stage 10.

## Ideas

- [x] Gnofract 4D's `formulas/` checked file by file: its own files bundled (86 entries,
      `formulas/gnofract4d`, `tools/import_gnofract4d.py`); FractInt's collection, other
      programs' standard colorings and entries credited to other authors left out.

- [x] Shared crate with RWildFire / RMandelbulb3D: `rtc-common` (OIDN loader, palette tools,
      theme). Post effects and gradients have grown apart per app and stay separate.
