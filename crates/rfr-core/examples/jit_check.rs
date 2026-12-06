// SPDX-License-Identifier: LGPL-3.0-or-later

//! Compares native code with the closures for every formula, coloring and transformation in
//! the given formula folders: `jit_check <folder> …` (development check of `formula::jit`).

use rfr_core::formula::cpu::Compiled;
use rfr_core::formula::jit;
use rfr_core::formula::library;

fn main() {
    let folders: Vec<std::path::PathBuf> = std::env::args().skip(1).map(Into::into).collect();
    library::set_user_folders(&folders);
    let lib = library::library();
    let m = lib.get("rfract:Mandelbrot").unwrap().program().unwrap();
    let fractal = Compiled::<f64>::new(&m, &[]);
    let (mut total, mut native, mut bad, mut panics) = (0, 0, 0, 0);
    for e in lib.entries.iter().filter(|e| e.path().is_some()) {
        if e.program().is_err() {
            continue;
        }
        total += 1;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| jit::compare(e, &fractal))) {
            Ok(Ok(true)) => native += 1,
            Ok(Ok(false)) => {}
            Ok(Err(msg)) => {
                bad += 1;
                println!("DIFF {msg}");
            }
            Err(_) => {
                panics += 1;
                println!("PANIC {}", e.id);
            }
        }
    }
    println!("{total} programs, {native} native, {bad} differ, {panics} panicked");
}
