// SPDX-License-Identifier: LGPL-3.0-or-later

//! Palette tools from `rtc_common::palette` (random palettes, edits of whole gradients in
//! OKLCh) for RFract's gradient stops.

pub use rtc_common::palette::*;

use crate::gradient::Stop as ColorStop;

impl PaletteStop for ColorStop {
    fn new(pos: f64, color: [f32; 3]) -> Self {
        ColorStop { pos, color }
    }
    fn pos(&self) -> f64 {
        self.pos
    }
    fn set_pos(&mut self, pos: f64) {
        self.pos = pos;
    }
    fn color(&self) -> [f32; 3] {
        self.color
    }
    fn set_color(&mut self, color: [f32; 3]) {
        self.color = color;
    }
    fn same_look(&self, other: &Self) -> bool {
        self.color == other.color
    }
    fn sample(stops: &[Self], u: f64) -> Self {
        ColorStop { pos: u, color: crate::gradient::sample(stops, u) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generate(o: &PaletteOptions) -> Vec<ColorStop> {
        super::generate(o)
    }

    #[test]
    fn hardness_makes_bands_and_back() {
        let o = PaletteOptions { colors: 4, cyclic: false, ..Default::default() };
        let smooth = generate(&o);
        let hard = set_hardness(&smooth, 1.0);
        assert_eq!(hard.len(), 8);
        // Each color holds over its quarter.
        assert_eq!(crate::gradient::sample(&hard, 0.1), smooth[0].color);
        assert_eq!(crate::gradient::sample(&hard, 0.6), smooth[2].color);
        assert_eq!(set_hardness(&hard, 0.0), smooth, "back to one stop per color");
        assert_eq!(set_hardness(&smooth, 0.0), smooth);
    }

    #[test]
    fn edits_keep_the_gradient_consistent() {
        let g = generate(&PaletteOptions { colors: 5, cyclic: false, ..Default::default() });
        let r = reverse(&g);
        assert_eq!(r[0].color, g[4].color);
        assert_eq!(reverse(&r), g);
        assert_eq!(g.len(), 5);
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-5);
        let m = mirror(&g);
        assert!(close(crate::gradient::sample(&m, 0.25), crate::gradient::sample(&g, 0.5)));
        assert!(close(crate::gradient::sample(&m, 0.75), crate::gradient::sample(&g, 0.5)));
        let rep = repeat(&g, 3);
        assert_eq!(rep.len(), 15);
        let c = crate::gradient::sample(&rep, 0.5 / 3.0);
        let want = crate::gradient::sample(&g, 0.5);
        assert!((0..3).all(|k| (c[k] - want[k]).abs() < 1e-5));
        let rot = rotate(&g, 0.25);
        let c = crate::gradient::sample(&rot, 0.5);
        let want = crate::gradient::sample(&g, 0.25);
        assert!((0..3).all(|k| (c[k] - want[k]).abs() < 1e-5), "{c:?} vs {want:?}");
        let same = adjust(&g, Adjust::default());
        assert!(same.iter().zip(&g).all(|(a, b)| (0..3).all(|k| (a.color[k] - b.color[k]).abs() < 1e-4)));
        let gray = adjust(&g, Adjust { saturation: -1.0, ..Default::default() });
        assert!(gray.iter().all(|s| to_oklch(s.color)[1] < 1e-3));
        let sorted = sort_by_lightness(&g);
        assert!(sorted.windows(2).all(|w| to_oklch(w[0].color)[0] <= to_oklch(w[1].color)[0] + 1e-9));
    }
}
