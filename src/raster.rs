//! RGB8 pixel buffers and the whole-image operations everything else builds on.

use rayon::prelude::*;

/// A tightly packed, 8 bits per channel RGB image.
#[derive(Clone, PartialEq, Eq)]
pub struct Raster {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// Side of the square tiles used when rows become columns, small enough for the cache.
const TILE: usize = 64;

impl Raster {
    pub fn filled(w: usize, h: usize, colour: [u8; 3]) -> Self {
        Raster { w, h, px: colour.repeat(w * h) }
    }

    pub fn get(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * 3;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }

    pub fn set(&mut self, x: usize, y: usize, colour: [u8; 3]) {
        let i = (y * self.w + x) * 3;
        self.px[i..i + 3].copy_from_slice(&colour);
    }

    /// The colour at a point between pixels; `(0.5, 0.5)` is the middle of the first pixel.
    /// Points outside take the nearest border colour.
    #[inline]
    pub fn sample(&self, x: f32, y: f32) -> [f32; 3] {
        let (x, y) = ((x - 0.5).clamp(0.0, (self.w - 1) as f32), (y - 0.5).clamp(0.0, (self.h - 1) as f32));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let (a, b, c, d) = (self.get(x0, y0), self.get(x1, y0), self.get(x0, y1), self.get(x1, y1));
        std::array::from_fn(|i| {
            let top = a[i] as f32 + (b[i] as f32 - a[i] as f32) * fx;
            let bottom = c[i] as f32 + (d[i] as f32 - c[i] as f32) * fx;
            top + (bottom - top) * fy
        })
    }

    /// Turned clockwise by the given number of quarter turns.
    pub fn rotated(&self, quarter_turns: u8) -> Self {
        let clockwise = match quarter_turns % 4 {
            0 => return self.clone(),
            2 => {
                let px = self.px.rchunks_exact(3).flat_map(|p| [p[0], p[1], p[2]]).collect();
                return Raster { w: self.w, h: self.h, px };
            }
            turns => turns == 1,
        };
        let (w, h) = (self.h, self.w);
        let mut px = vec![0; self.px.len()];
        px.par_chunks_mut(TILE * w * 3).enumerate().for_each(|(band, rows)| {
            for x0 in (0..w).step_by(TILE) {
                for (dy, row) in rows.chunks_exact_mut(w * 3).enumerate() {
                    let y = band * TILE + dy;
                    for x in x0..(x0 + TILE).min(w) {
                        let (sx, sy) = if clockwise { (y, w - 1 - x) } else { (h - 1 - y, x) };
                        let s = (sy * self.w + sx) * 3;
                        row[x * 3..x * 3 + 3].copy_from_slice(&self.px[s..s + 3]);
                    }
                }
            }
        });
        Raster { w, h, px }
    }

    /// Mirrored left to right.
    pub fn flipped(&self) -> Self {
        let px = self.px.chunks_exact(self.w * 3).flat_map(|row| row.rchunks_exact(3).flat_map(|p| [p[0], p[1], p[2]])).collect();
        Raster { w: self.w, h: self.h, px }
    }

    /// Scaled down so that neither side exceeds `max_side`; smaller images are left as they are.
    pub fn shrink_to(&self, max_side: usize) -> Self {
        let long = self.w.max(self.h);
        if long <= max_side {
            return self.clone();
        }
        let side = |s: usize| ((s * max_side) as f64 / long as f64).round().max(1.0) as usize;
        self.shrink(side(self.w), side(self.h))
    }

    /// Scaled down to exactly `w` by `h`, every source pixel weighing in by the area it covers.
    pub fn shrink(&self, w: usize, h: usize) -> Self {
        assert!(w > 0 && h > 0 && w <= self.w && h <= self.h);
        let columns = spans(self.w, w);
        let rows = spans(self.h, h);
        let norm = (w as f32 / self.w as f32) * (h as f32 / self.h as f32);
        let mut px = vec![0; w * h * 3];
        px.par_chunks_mut(w * 3).zip(rows).with_min_len(16).for_each_init(
            || vec![0f32; self.w * 3],
            |sums, (out, (y0, weights))| {
                sums.fill(0.0);
                for (dy, weight) in weights.iter().enumerate() {
                    let row = &self.px[(y0 + dy) * self.w * 3..][..self.w * 3];
                    for (sum, &v) in sums.iter_mut().zip(row) {
                        *sum += v as f32 * weight;
                    }
                }
                for (out, (x0, weights)) in out.chunks_exact_mut(3).zip(&columns) {
                    let mut total = [0f32; 3];
                    for (p, weight) in sums[x0 * 3..].chunks_exact(3).zip(weights) {
                        for c in 0..3 {
                            total[c] += p[c] * weight;
                        }
                    }
                    for c in 0..3 {
                        out[c] = (total[c] * norm + 0.5) as u8;
                    }
                }
            },
        );
        Raster { w, h, px }
    }
}

/// For each of `to` cells laid over `from` pixels: its first pixel, and how much
/// of every pixel it covers.
fn spans(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let step = from as f64 / to as f64;
    (0..to)
        .map(|i| {
            let (a, b) = (i as f64 * step, ((i + 1) as f64 * step).min(from as f64));
            let first = a as usize;
            let last = (b.ceil() as usize).clamp(first + 1, from);
            let cover = |p: usize| (b.min(p as f64 + 1.0) - a.max(p as f64)).max(0.0) as f32;
            (first, (first..last).map(cover).collect())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pixel different, so any misplaced pixel shows.
    fn numbered(w: usize, h: usize) -> Raster {
        let mut r = Raster::filled(w, h, [0; 3]);
        for y in 0..h {
            for x in 0..w {
                let n = y * w + x;
                r.set(x, y, [n as u8, (n >> 8) as u8, 7]);
            }
        }
        r
    }

    #[test]
    fn sampling_blends_neighbours_and_stops_at_the_border() {
        let mut r = Raster::filled(2, 1, [0, 0, 0]);
        r.set(1, 0, [100, 200, 40]);
        assert_eq!(r.sample(0.5, 0.5), [0., 0., 0.]);
        assert_eq!(r.sample(1.0, 0.5), [50., 100., 20.]);
        assert_eq!(r.sample(9.0, -3.0), [100., 200., 40.]);
    }

    fn mean(r: &Raster) -> [f64; 3] {
        let mut sum = [0f64; 3];
        for p in r.px.chunks_exact(3) {
            for c in 0..3 {
                sum[c] += p[c] as f64;
            }
        }
        sum.map(|s| s / (r.w * r.h) as f64)
    }

    #[test]
    fn rotating_once_moves_top_left_to_top_right() {
        let r = numbered(70, 41);
        let t = r.rotated(1);
        assert_eq!((t.w, t.h), (41, 70));
        assert_eq!(t.get(40, 0), r.get(0, 0));
        assert_eq!(t.get(0, 69), r.get(69, 40));
        assert_eq!(t.get(40 - 5, 33), r.get(33, 5));
    }

    #[test]
    fn rotating_four_times_is_identity() {
        let r = numbered(130, 67);
        assert!(r.rotated(1).rotated(1).rotated(1).rotated(1) == r);
        assert!(r.rotated(2) == r.rotated(1).rotated(1));
        assert!(r.rotated(3) == r.rotated(2).rotated(1));
        assert!(r.rotated(4) == r);
    }

    #[test]
    fn flipping_mirrors_left_and_right() {
        let r = numbered(9, 4);
        let f = r.flipped();
        assert_eq!(f.get(0, 2), r.get(8, 2));
        assert!(f.flipped() == r);
    }

    #[test]
    fn shrink_keeps_mean_colour() {
        let r = numbered(1000, 731);
        let s = r.shrink_to(173);
        assert_eq!(s.w, 173);
        assert_eq!(s.h, 126);
        for (a, b) in mean(&r).iter().zip(mean(&s)) {
            assert!((a - b).abs() < 1.0, "{a} became {b}");
        }
    }

    #[test]
    fn shrink_averages_fine_detail_instead_of_skipping_it() {
        let mut r = Raster::filled(640, 480, [255; 3]);
        for y in (0..480).step_by(2) {
            for x in 0..640 {
                r.set(x, y, [0; 3]);
            }
        }
        let s = r.shrink_to(160);
        assert!(s.px.iter().all(|&v| (120..=135).contains(&v)));
    }

    #[test]
    fn shrink_never_enlarges() {
        let r = numbered(50, 20);
        assert!(r.shrink_to(400) == r);
    }

    #[test]
    fn shrink_keeps_at_least_one_pixel() {
        let s = numbered(4000, 3).shrink_to(100);
        assert_eq!((s.w, s.h), (100, 1));
    }
}
