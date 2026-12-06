// SPDX-License-Identifier: LGPL-3.0-or-later

//! Times the CPU formula back ends: closures against native code, single thread.
//! `cargo run --release -p rfr-core --example jit_bench -- [<formula id> …]`

use rfr_core::formula::cpu::Compiled;
use rfr_core::formula::library::library;
use rfr_core::math::complex::C64;

fn main() {
    let ids: Vec<String> = std::env::args().skip(1).collect();
    let ids = if ids.is_empty() {
        ["rfract:Mandelbrot", "rfract:Multibrot", "rfract:BurningShip", "rfract:Newton", "fractint:fn*fn", "fractint:lambdafn", "fractint:barnsleyj1"]
            .map(String::from)
            .to_vec()
    } else {
        ids
    };
    let lib = library();
    for id in ids {
        let Some(e) = lib.get(&id) else {
            println!("{id}: unknown");
            continue;
        };
        let p = e.program().unwrap();
        let t0 = std::time::Instant::now();
        let fast = Compiled::<f64>::new(&p, &[]).native(&p, &[]);
        let compile = t0.elapsed();
        let plain = Compiled::<f64>::new(&p, &[]);
        let time = |k: &Compiled<f64>| {
            let mut f = k.frame();
            let t = std::time::Instant::now();
            let mut n = 0u64;
            for y in 0..200 {
                for x in 0..200 {
                    let px = C64::new(
                        e.view.center[0] + (x as f64 / 100.0 - 1.0) * e.view.radius,
                        e.view.center[1] + (y as f64 / 100.0 - 1.0) * e.view.radius,
                    );
                    f.pixel = px;
                    f.c = px;
                    n += k.run(&mut f, 500).iter as u64;
                }
            }
            (t.elapsed().as_secs_f64(), n)
        };
        let (a, na) = time(&plain);
        let (b, nb) = time(&fast);
        assert_eq!(na, nb);
        println!(
            "{id}: closures {:.1} ns/iter, native {:.1} ns/iter ({:.2}x), native: {}, compile {:.2} ms",
            a * 1e9 / na as f64,
            b * 1e9 / nb as f64,
            a / b,
            fast.is_native(),
            compile.as_secs_f64() * 1e3
        );
    }
}
