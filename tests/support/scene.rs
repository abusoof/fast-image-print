//! Synthetic photos of paper whose true outline is known, shared by the unit
//! tests, the integration tests and the benchmark.
#![allow(dead_code)]

use fast_image_print::geometry::{BOW, Crop, Homography, Pt, Quad, pt};
use fast_image_print::raster::Raster;
use rayon::prelude::*;
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paper {
    /// Text with a red stamp and a signature.
    Letter,
    /// Text inside a thick printed frame.
    Certificate,
    /// A coloured identity card with a portrait.
    Card,
    /// Text around a large photograph.
    Illustrated,
    /// A long, narrow till receipt with broken lines printed right across it.
    Receipt,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ground {
    Dark,
    Wood,
    Light,
    White,
    Tiles,
    Cloth,
    Clutter,
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub size: (usize, usize),
    pub paper: Paper,
    pub ground: Ground,
    pub outline: Crop,
    /// How dark the cast shadow gets, 0 to 1.
    pub shadow: f32,
    pub noise: f32,
    pub blur: usize,
    pub finger: bool,
    /// A blank sheet lying under the one that is wanted.
    pub under: Option<Quad>,
    pub seed: u64,
}

/// Small, fast, repeatable random numbers.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `a..b`.
    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
    pub fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[(self.next() % from.len() as u64) as usize]
    }
}

fn hash(x: i64, y: i64, seed: u64) -> f32 {
    let n = (x as u64).wrapping_mul(0x8DA6_B343) ^ (y as u64).wrapping_mul(0xD816_3841) ^ seed;
    (Dice::new(n).next() >> 40) as f32 / (1u64 << 24) as f32
}

/// Smooth random field in 0..1 that varies over about one unit.
fn field(x: f32, y: f32, seed: u64) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (ease(x - ix), ease(y - iy));
    let at = |dx: i64, dy: i64| hash(ix as i64 + dx, iy as i64 + dy, seed);
    let top = at(0, 0) * (1.0 - fx) + at(1, 0) * fx;
    let bottom = at(0, 1) * (1.0 - fx) + at(1, 1) * fx;
    top * (1.0 - fy) + bottom * fy
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

impl Paper {
    /// Width and height in millimetres.
    pub fn size_mm(self) -> (f32, f32) {
        match self {
            Paper::Card => (85.6, 54.0),
            Paper::Receipt => (80.0, 190.0),
            _ => (210.0, 297.0),
        }
    }

    /// The clean, flat original, as a scanner would see it.
    pub fn flat(self, seed: u64) -> Raster {
        let mut dice = Dice::new(seed);
        match self {
            Paper::Card => card(&mut dice),
            Paper::Receipt => receipt(&mut dice),
            _ => {
                let mut page = Raster::filled(1050, 1485, [246, 245, 241]);
                let margin = if self == Paper::Certificate { 130 } else { 90 };
                let mut y = margin;
                block(&mut page, 300, y, 450, 26, [30, 30, 40]);
                y += 80;
                while y < 1485 - margin - 20 {
                    if self == Paper::Illustrated && (500..930).contains(&y) {
                        y += 28;
                        continue;
                    }
                    let end = if dice.range(0., 1.) < 0.2 { 600 } else { 1050 - margin };
                    text_line(&mut page, margin, end, y, &mut dice);
                    y += 28;
                }
                if self == Paper::Certificate {
                    frame(&mut page, 45, 26);
                }
                if self == Paper::Illustrated {
                    portrait(&mut page, 250, 500, 550, 420, &mut dice);
                }
                stamp(&mut page, 760, 1240, 85);
                page
            }
        }
    }
}

fn block(r: &mut Raster, x: usize, y: usize, w: usize, h: usize, colour: [u8; 3]) {
    for y in y..(y + h).min(r.h) {
        for x in x..(x + w).min(r.w) {
            r.set(x, y, colour);
        }
    }
}

/// Words made of letter-sized strokes, about 11 point at this resolution.
fn text_line(r: &mut Raster, start: usize, end: usize, y: usize, dice: &mut Dice) {
    let ink = [38, 38, 44];
    let mut x = start;
    while x + 90 < end {
        for _ in 0..(3.0 + dice.range(0., 6.)) as usize {
            if dice.range(0., 1.) < 0.7 {
                block(r, x, y + dice.pick(&[0, 0, 4]), 2, 12, ink);
            }
            block(r, x, y + dice.pick(&[0, 5, 11]), 7, 2, ink);
            if dice.range(0., 1.) < 0.5 {
                block(r, x + 6, y + 4, 2, 9, ink);
            }
            x += 10;
        }
        x += 9;
    }
}

fn frame(r: &mut Raster, inset: usize, thick: usize) {
    let (w, h) = (r.w, r.h);
    for y in inset..h - inset {
        for x in inset..w - inset {
            let d = (x - inset).min(w - inset - 1 - x).min(y - inset).min(h - inset - 1 - y);
            if d < thick {
                let ornament = (x / 9 + y / 9) % 3 == 0 && d > 5 && d < thick - 5;
                r.set(x, y, if ornament { [225, 200, 120] } else { [40, 70, 60] });
            }
        }
    }
}

fn stamp(r: &mut Raster, cx: usize, cy: usize, radius: usize) {
    for y in cy - radius..=cy + radius {
        for x in cx - radius..=cx + radius {
            let d = (x as f32 - cx as f32).hypot(y as f32 - cy as f32) / radius as f32;
            if (0.88..1.0).contains(&d) || (0.62..0.68).contains(&d) {
                r.set(x, y, [200, 45, 55]);
            }
        }
    }
}

/// A photograph with skin, hair and a mid-tone backdrop.
fn portrait(r: &mut Raster, x0: usize, y0: usize, w: usize, h: usize, dice: &mut Dice) {
    let seed = dice.next();
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut c = mix([120., 140., 165.], [70., 90., 120.], v);
            c = mix(c, [150., 150., 140.], 0.3 * field(u * 6., v * 6., seed));
            if ((u - 0.5) / 0.34).hypot((v - 1.05) / 0.4) < 1.0 {
                c = [55., 60., 85.];
            }
            if ((u - 0.5) / 0.15).hypot((v - 0.42) / 0.26) < 1.0 {
                c = mix([205., 160., 130.], [150., 105., 85.], smoothstep(0.35, 0.65, u));
            }
            if ((u - 0.5) / 0.16).hypot((v - 0.24) / 0.14) < 1.0 {
                c = [45., 35., 30.];
            }
            r.set(x0 + x, y0 + y, c.map(|v| v as u8));
        }
    }
}

fn card(dice: &mut Dice) -> Raster {
    let mut r = Raster::filled(1016, 640, [0; 3]);
    let seed = dice.next();
    for y in 0..640 {
        for x in 0..1016 {
            let (u, v) = (x as f32 / 1016., y as f32 / 640.);
            let wave = 0.5 + 0.5 * ((u * 9. + (v * 7.).sin()) * PI).sin();
            let c = mix([196., 214., 226.], [170., 200., 205.], wave * 0.5 + 0.5 * field(u * 4., v * 4., seed));
            r.set(x, y, c.map(|v| v as u8));
        }
    }
    block(&mut r, 0, 0, 1016, 90, [40, 95, 130]);
    portrait(&mut r, 60, 170, 260, 340, dice);
    for i in 0..8 {
        text_line(&mut r, 380, 940, 180 + i * 44, dice);
    }
    r
}

fn receipt(dice: &mut Dice) -> Raster {
    let mut r = Raster::filled(640, 1520, [243, 241, 240]);
    let mut y = 60;
    while y < 1470 {
        for _ in 0..(2.0 + dice.range(0., 5.)) as usize {
            text_line(&mut r, 30, dice.pick(&[330, 460, 615]), y, dice);
            y += 34;
        }
        let double = dice.range(0., 1.) < 0.5;
        for x in (24..612).step_by(12) {
            block(&mut r, x, y, 8, 3, [60, 60, 68]);
            if double {
                block(&mut r, x, y + 8, 8, 3, [60, 60, 68]);
            }
        }
        y += 40;
    }
    r
}

impl Ground {
    fn colour(self, x: f32, y: f32, seed: u64) -> [f32; 3] {
        // `x` and `y` run over about 0..1.33 and 0..1.
        let grain = field(x * 260., y * 260., seed);
        match self {
            Ground::Dark => {
                let v = 48. + 16. * field(x * 5., y * 5., seed) + 6. * grain;
                [v, v * 0.95, v * 0.9]
            }
            Ground::Wood => {
                let lane = (y * 4.3).fract();
                let bend = 0.6 * field(x * 2., y * 9., seed);
                let ring = 0.5 + 0.5 * ((y * 95. + bend * 20.) + 3. * field(x * 3., y * 40., seed)).sin();
                let c = mix([172., 122., 78.], [120., 78., 46.], ring * 0.6 + 0.3 * grain);
                if lane < 0.012 { [52., 34., 22.] } else { c }
            }
            Ground::Light => {
                let v = 196. + 10. * field(x * 4., y * 4., seed) + 7. * grain;
                [v, v * 0.98, v * 0.93]
            }
            Ground::White => {
                let v = 226. + 5. * field(x * 3., y * 3., seed) + 3. * grain;
                [v, v, v * 0.985]
            }
            Ground::Tiles => {
                let (cx, cy) = ((x * 3.1 + 0.3).fract(), (y * 3.1 + 0.6).fract());
                if cx < 0.025 || cy < 0.025 {
                    [120., 116., 110.]
                } else {
                    let v = 182. + 14. * hash((x * 3.1 + 0.3) as i64, (y * 3.1 + 0.6) as i64, seed) + 6. * grain;
                    [v, v * 0.94, v * 0.84]
                }
            }
            Ground::Cloth => {
                let stripe = |t: f32| if (t * 13.).fract() < 0.5 { 1.0 } else { 0.0 };
                let c = mix([222., 214., 206.], [176., 52., 58.], 0.5 * (stripe(x) + stripe(y)));
                mix(c, [120., 60., 60.], 0.15 * grain)
            }
            Ground::Clutter => {
                let mut c = [92., 98., 110.];
                for i in 0..14 {
                    let at = |k: i64| hash(i, k, seed);
                    let (cx, cy, a) = (at(0) * 1.33, at(1), at(2) * PI);
                    let (dx, dy) = (x - cx, y - cy);
                    let (px, py) = (dx * a.cos() + dy * a.sin(), dy * a.cos() - dx * a.sin());
                    if px.abs() < 0.03 + 0.12 * at(3) && py.abs() < 0.02 + 0.1 * at(4) {
                        c = [40. + 190. * at(5), 40. + 180. * at(6), 40. + 170. * at(7)];
                    }
                }
                mix(c, [128.; 3], 0.12 * grain)
            }
        }
    }
}

/// Projects a sheet through a phone-like camera, then scales and centres it so
/// that it spans `fill` of the photo's tighter side.
pub fn pose(paper: Paper, size: (usize, usize), angles: [f32; 3], fill: f32) -> Quad {
    let ((w, h), [pitch, yaw, roll]) = (paper.size_mm(), angles);
    let (pw, ph) = (size.0 as f32, size.1 as f32);
    let (focal, distance) = (0.75 * pw.max(ph), 2.4 * w.max(h));
    let corner = |x: f32, y: f32| {
        let (x, y) = (x * roll.cos() - y * roll.sin(), x * roll.sin() + y * roll.cos());
        let (y, z) = (y * pitch.cos(), y * pitch.sin());
        let (x, z) = (x * yaw.cos() + z * yaw.sin(), z * yaw.cos() - x * yaw.sin());
        pt(focal * x / (distance + z), focal * y / (distance + z))
    };
    let (a, b) = (w / 2.0, h / 2.0);
    let c = [corner(-a, -b), corner(a, -b), corner(a, b), corner(-a, b)];
    let low = pt(c.iter().map(|p| p.x).fold(f32::MAX, f32::min), c.iter().map(|p| p.y).fold(f32::MAX, f32::min));
    let high = pt(c.iter().map(|p| p.x).fold(f32::MIN, f32::max), c.iter().map(|p| p.y).fold(f32::MIN, f32::max));
    let scale = (pw * fill / (high.x - low.x)).min(ph * fill / (high.y - low.y));
    let (cx, cy) = ((low.x + high.x) / 2.0, (low.y + high.y) / 2.0);
    Quad(c.map(|p| pt(0.5 + (p.x - cx) * scale / pw, 0.5 + (p.y - cy) * scale / ph)))
}

/// Sides bent like a page that will not lie flat. `amount` is a fraction of the sheet.
pub fn curl(quad: Quad, amount: f32) -> Crop {
    let arch = |k: f32| std::array::from_fn(|i| k * amount * (PI * (i + 1) as f32 / (BOW + 1) as f32).sin());
    Crop { quad, bow: [arch(1.0), arch(-0.5), arch(0.8), arch(0.4)] }
}

impl Scene {
    pub fn new(paper: Paper, ground: Ground) -> Scene {
        let size = (1600, 1200);
        let outline = Crop::straight(pose(paper, size, [0.15, 0.08, 0.06], 0.84));
        Scene { size, paper, ground, outline, shadow: 0.2, noise: 5.0, blur: 1, finger: false, under: None, seed: 7 }
    }

    pub fn random(seed: u64) -> Scene {
        let mut d = Dice::new(seed);
        let paper = d.pick(&[Paper::Letter, Paper::Letter, Paper::Certificate, Paper::Card, Paper::Illustrated]);
        let ground = d.pick(&[Ground::Dark, Ground::Wood, Ground::Light, Ground::White, Ground::Tiles, Ground::Cloth, Ground::Clutter]);
        let size = d.pick(&[(1600, 1200), (1200, 1600), (1600, 900)]);
        let angles = [d.range(-0.6, 0.6), d.range(-0.6, 0.6), d.range(-PI, PI)];
        let quad = pose(paper, size, angles, d.range(0.6, 0.94));
        let quad = Quad::ordered(quad.0);
        let outline = if d.range(0., 1.) < 0.4 { curl(quad, d.range(-0.03, 0.03)) } else { Crop::straight(quad) };
        Scene {
            size,
            paper,
            ground,
            outline,
            shadow: d.range(0.0, 0.5),
            noise: d.range(2.0, 9.0),
            blur: d.pick(&[1, 1, 2]),
            finger: d.range(0., 1.) < 0.2,
            under: None,
            seed,
        }
    }

    pub fn render(&self) -> Raster {
        let (w, h) = self.size;
        let page = self.paper.flat(self.seed);
        let to_sheet = Homography::square_to_quad(&self.outline.quad).inverse().unwrap();
        let to_under = self.under.map(|q| Homography::square_to_quad(&q).inverse().unwrap());
        let c = &self.outline;
        let unit = w.max(h) as f32 / 1.33;
        let mut px = vec![0u8; w * h * 3];
        px.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
            let mut dice = Dice::new(self.seed ^ ((y as u64) << 32));
            for (x, out) in row.chunks_exact_mut(3).enumerate() {
                let p = pt((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                let flat = to_sheet.apply(p.x, p.y);
                let (mut u, mut v) = (flat.x, flat.y);
                if c.bow != [[0.0; BOW]; 4] {
                    for _ in 0..4 {
                        let (cu, cv) = (u.clamp(0., 1.), v.clamp(0., 1.));
                        u = flat.x - ((1. - cu) * c.bend(3, cv) + cu * c.bend(1, cv));
                        v = flat.y - ((1. - cv) * c.bend(0, cu) + cv * c.bend(2, cu));
                    }
                }
                let (gx, gy) = (x as f32 / unit, y as f32 / unit);
                let away = (-u).max(u - 1.0).max(-v).max(v - 1.0);
                let mut colour = if away <= 0.0 {
                    page.get((u * page.w as f32) as usize % page.w, (v * page.h as f32) as usize % page.h).map(|v| v as f32)
                } else {
                    let contact = |away: f32| 1.0 - 0.28 * (-away / 0.012).exp();
                    let below = to_under.map_or(1.0, |map| {
                        let q = map.apply(p.x, p.y);
                        (-q.x).max(q.x - 1.0).max(-q.y).max(q.y - 1.0)
                    });
                    if below <= 0.0 {
                        // A single sheet is thin: its shadow on the next one is a fine line.
                        [246., 245., 241.].map(|v| v * (1.0 - 0.3 * (-away / 0.002).exp()))
                    } else {
                        let ground = self.ground.colour(gx, gy, self.seed);
                        ground.map(|v| v * contact(away.min(below)))
                    }
                };
                if self.finger && self.on_finger(p) {
                    colour = [214., 160., 132.];
                }
                let light = self.light(gx, gy);
                let mut bits = dice.next();
                for (k, out) in out.iter_mut().enumerate() {
                    // Two 10-bit numbers per channel add up to a triangular spread over -2..2.
                    let sum = (bits & 1023) + (bits >> 10 & 1023);
                    bits >>= 20;
                    let noise = (sum as f32 / 511.5 - 2.0) * self.noise;
                    *out = (colour[k] * light[k] + noise).clamp(0., 255.) as u8;
                }
            }
        });
        soften(Raster { w, h, px }, self.blur)
    }

    /// Warm, uneven light with the soft shadow of a hand or phone across it.
    fn light(&self, x: f32, y: f32) -> [f32; 3] {
        let slope = 0.98 - 0.12 * (x * 0.6 + y * 0.4);
        let a = hash(1, 2, self.seed) * PI;
        let across = (x - 0.66) * a.cos() + (y - 0.5) * a.sin() + 0.05 * (6.0 * (x - y)).sin();
        let shade = 1.0 - self.shadow * smoothstep(-0.07, 0.09, across);
        [slope * shade, slope * shade * 0.985, slope * shade * 0.94]
    }

    fn on_finger(&self, p: Pt) -> bool {
        let [_, tr, br, _] = self.outline.quad.0;
        let (mx, my) = (tr.x * 0.4 + br.x * 0.6, tr.y * 0.4 + br.y * 0.6);
        let (dx, dy) = ((p.x - mx) * self.size.0 as f32, (p.y - my) * self.size.1 as f32);
        let cx = (0.5 - mx).signum();
        dy.abs() < 34. && (dx * cx < 40. || (dx * cx - 40.).hypot(dy) < 34.)
    }
}

/// Box blur twice, close enough to a slightly missed focus.
fn soften(r: Raster, radius: usize) -> Raster {
    if radius == 0 {
        return r;
    }
    let pass = |r: &Raster| {
        let mut out = r.clone();
        out.px.par_chunks_mut(r.w * 3).enumerate().for_each(|(y, row)| {
            let (y0, y1) = (y.saturating_sub(radius), (y + radius).min(r.h - 1));
            for x in 0..r.w {
                let (x0, x1) = (x.saturating_sub(radius), (x + radius).min(r.w - 1));
                let mut sum = [0u32; 3];
                for yy in y0..=y1 {
                    for p in r.px[(yy * r.w + x0) * 3..(yy * r.w + x1 + 1) * 3].chunks_exact(3) {
                        for k in 0..3 {
                            sum[k] += p[k] as u32;
                        }
                    }
                }
                let n = ((y1 - y0 + 1) * (x1 - x0 + 1)) as u32;
                for k in 0..3 {
                    row[x * 3 + k] = (sum[k] / n) as u8;
                }
            }
        });
        out
    };
    pass(&r)
}

/// Largest distance between matching corners, as a fraction of the photo's diagonal.
/// The sheet may come out turned by quarter turns, so the best rotation counts.
pub fn corner_error(found: &Quad, truth: &Quad, size: (usize, usize)) -> f32 {
    let (w, h) = (size.0 as f32, size.1 as f32);
    (0..4)
        .map(|turn| {
            (0..4)
                .map(|i| {
                    let (a, b) = (found.0[(i + turn) % 4], truth.0[i]);
                    ((a.x - b.x) * w).hypot((a.y - b.y) * h)
                })
                .fold(0.0, f32::max)
        })
        .fold(f32::MAX, f32::min)
        / w.hypot(h)
}

/// How far the found outline strays from the true one at its worst point, as a
/// fraction of the photo's diagonal. Works for bent sides and any starting corner.
pub fn outline_error(found: &Crop, truth: &Crop, size: (usize, usize)) -> f32 {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let trace = |c: &Crop, n: usize| -> Vec<Pt> {
        (0..n)
            .flat_map(|i| {
                let t = i as f32 / n as f32;
                [c.at(t, 0.), c.at(1., t), c.at(1. - t, 1.), c.at(0., 1. - t)]
            })
            .map(|p| pt(p.x * w, p.y * h))
            .collect()
    };
    let farthest = |from: &[Pt], to: &[Pt]| from.iter().map(|a| to.iter().map(|b| (a.x - b.x).hypot(a.y - b.y)).fold(f32::MAX, f32::min)).fold(0.0, f32::max);
    let (f, t) = (trace(found, 24), trace(truth, 24));
    farthest(&f, &trace(truth, 300)).max(farthest(&t, &trace(found, 300))) / w.hypot(h)
}
