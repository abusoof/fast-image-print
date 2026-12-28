//! How the light falls on a page: what bare paper would look like at every point of it.
//!
//! The way there is the one of "Even Light" in ScanCraft (MIT or Apache-2.0, see `licenses/`): take
//! the writing out, keep pictures out, spread the bare paper over them and follow the edges of hard
//! shadows. What is paper is decided here for whole regions, which keeps photographs in one piece,
//! and all of it runs on small 8-bit pictures.

use crate::filter::{closing, extreme, soften};
use crate::raster::Raster;
use rayon::prelude::*;

/// Dark strokes up to about twice this wide, on the copy a page is judged by, count as writing.
const STROKE: usize = 8;

pub struct Light {
    /// For every point of the page the colour bare paper would have there, and how much it belongs
    /// to a picture, 0 to 1.
    pub paper: Vec<[f32; 4]>,
    /// Bare paper where the light is best.
    pub best: [f32; 3],
}

impl Light {
    /// `card`: it has the shape of an identity or bank card, whose coloured ground is no white paper.
    pub fn of(page: &Raster, card: bool) -> Light {
        if page.w.min(page.h) < 32 {
            return Light::none(page);
        }
        let bare = soften(&closing(&soften(page), STROKE));
        let half = bare.shrink(page.w.div_ceil(2), page.h.div_ceil(2));
        let map = Regions::of(half.w, half.h, &smooth(&half));
        let Some(main) = map.main_paper(&half) else { return Light::none(page) };
        let known = map.paper(&half, main);
        let share = (0..known.len()).filter(|&r| known[r]).map(|r| map.area[r]).sum::<usize>() as f32 / half.px.len() as f32 * 3.0;
        if share < 0.25 {
            return Light::gentle(page, &half, &map, &known);
        }

        // The edge of a hard shadow lies between two pieces of paper, and is as bright as either.
        let (w, h) = (half.w, half.h);
        let mut low = Raster::filled(w, h, [255; 3]);
        for (i, &r) in map.region.iter().enumerate() {
            if known[r as usize] {
                low.px[i * 3..i * 3 + 3].copy_from_slice(&half.px[i * 3..i * 3 + 3]);
            }
        }
        let low = extreme(&low, 4, false);
        let paper: Vec<bool> = (0..w * h)
            .map(|i| {
                let r = map.region[i] as usize;
                let between = || (i * 3..i * 3 + 3).all(|k| half.px[k] as f32 >= low.px[k] as f32 * 0.97);
                known[r] || (map.area[r] < SPECK || r == 0) && between()
            })
            .collect();
        let inner = eroded(&paper, w, h);
        let light = spread(w, h, |i| inner[i].then(|| colour(&half, i)));
        let picture = pictures(&half, &paper, &light);
        // A card shows a face or a coat of arms; a receipt may be just as long and wide.
        if card && picture.iter().filter(|p| p[0] > 0.0).count() * 12 >= w * h {
            return Light::gentle(page, &half, &map, &known);
        }

        let points = (0..page.h).into_par_iter().with_min_len(16).flat_map_iter(|y| {
            let (light, picture, paper, bare) = (&light, &picture, &paper, &bare);
            (0..page.w).map(move |x| {
                let i = (y / 2).min(h - 1) * w + (x / 2).min(w - 1);
                let mut b = between(light, w, h, x, y);
                if paper[i] {
                    let own = bare.get(x, y);
                    (0..3).for_each(|c| b[c] = b[c].min(own[c] as f32));
                }
                [b[0].max(4.0), b[1].max(4.0), b[2].max(4.0), between(picture, w, h, x, y)[0]]
            })
        });
        let best = brightest(&light, &paper);
        Light { paper: points.collect(), best }
    }

    /// Nothing here is paper: all of it is to stay as it is.
    fn none(page: &Raster) -> Light {
        Light { paper: vec![[255.0, 255.0, 255.0, 1.0]; page.w * page.h], best: [255.0; 3] }
    }

    /// Only the slow change of light over the page, taken from the regions that are `known` to have
    /// one colour. That colour, and everything else, is to stay.
    fn gentle(page: &Raster, half: &Raster, map: &Regions, known: &[bool]) -> Light {
        let (w, h) = (half.w, half.h);
        let place = |x: usize, y: usize| (x as f32 / w as f32 * 2.0 - 1.0, y as f32 / h as f32 * 2.0 - 1.0);
        let mut points = Vec::new();
        for y in (0..h).step_by(3) {
            for x in (0..w).step_by(3) {
                if known[map.region[y * w + x] as usize] {
                    let (u, v) = place(x, y);
                    points.push((u, v, luma(colour(half, y * w + x)).max(1.0).ln()));
                }
            }
        }
        if points.is_empty() {
            return Light::none(page);
        }
        let surface = Surface::through(&points);
        let level = |x: usize, y: usize| {
            let (u, v) = place(x / 2, y / 2);
            surface.at(u, v)
        };
        let mut lit: Vec<f32> = points.iter().map(|&(u, v, _)| surface.at(u, v)).collect();
        let at = lit.len() * 95 / 100;
        let best = *lit.select_nth_unstable_by(at, f32::total_cmp).1;
        // The brightest colours of the card, seen in the best light, come out almost white.
        let mut tops: Vec<f32> = (0..w * h)
            .step_by(7)
            .map(|i| {
                let c = colour(half, i);
                c[0].max(c[1]).max(c[2]) * (best - level(i % w * 2, i / w * 2)).exp()
            })
            .collect();
        let at = tops.len() * 98 / 100;
        let white = (*tops.select_nth_unstable_by(at, f32::total_cmp).1 * 1.05).clamp(90.0, 255.0);
        let paper = (0..page.h).into_par_iter().with_min_len(16).flat_map_iter(|y| {
            (0..page.w).map(move |x| {
                let b = white * (level(x, y) - best).exp().max(0.15);
                [b, b, b, 1.0]
            })
        });
        Light { paper: paper.collect(), best: [white; 3] }
    }
}

/// Regions smaller than this, on the halved copy, say nothing.
const SPECK: usize = 12;

fn colour(r: &Raster, i: usize) -> [f32; 3] {
    [r.px[i * 3] as f32, r.px[i * 3 + 1] as f32, r.px[i * 3 + 2] as f32]
}

fn luma(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// Where neither the brightness nor the tint changes suddenly. Light changes slowly over a sheet,
/// what is printed on it does not.
fn smooth(r: &Raster) -> Vec<bool> {
    let ln: [f32; 256] = std::array::from_fn(|v| (v as f32 + 8.0).ln());
    let logs: Vec<[f32; 3]> = r.px.chunks_exact(3).map(|p| [ln[p[0] as usize], ln[p[1] as usize], ln[p[2] as usize]]).collect();
    let calm = |a: usize, b: usize| {
        let d: [f32; 3] = std::array::from_fn(|c| logs[a][c] - logs[b][c]);
        let step = d[0].abs().max(d[1].abs()).max(d[2].abs());
        let tint = (d[0] - d[1]).abs().max((d[2] - d[1]).abs());
        step < 0.1 && tint < 0.05
    };
    let mut out = vec![false; r.w * r.h];
    out.par_chunks_mut(r.w).enumerate().with_min_len(32).for_each(|(y, row)| {
        let (up, down) = (y.saturating_sub(1) * r.w, (y + 1).min(r.h - 1) * r.w);
        for (x, out) in row.iter_mut().enumerate() {
            let (left, right) = (y * r.w + x.saturating_sub(1), y * r.w + (x + 1).min(r.w - 1));
            *out = calm(left, right) && calm(up + x, down + x);
        }
    });
    out
}

/// Connected areas of a picture. Region 0 is what belongs to none.
struct Regions {
    w: usize,
    region: Vec<u32>,
    area: Vec<usize>,
    /// How many points of the region lie on the border of the page.
    rim: Vec<usize>,
}

impl Regions {
    fn of(w: usize, h: usize, inside: &[bool]) -> Regions {
        let mut map = Regions { w, region: vec![0; w * h], area: vec![0], rim: vec![0] };
        let mut open = Vec::new();
        for start in 0..w * h {
            if !inside[start] || map.region[start] != 0 {
                continue;
            }
            let id = map.area.len() as u32;
            let (mut area, mut rim) = (0, 0);
            map.region[start] = id;
            open.push(start);
            while let Some(i) = open.pop() {
                let (x, y) = (i % w, i / w);
                area += 1;
                rim += (x == 0 || y == 0 || x + 1 == w || y + 1 == h) as usize;
                let near = [(x > 0, i.wrapping_sub(1)), (x + 1 < w, i + 1), (y > 0, i.wrapping_sub(w)), (y + 1 < h, i + w)];
                for (_, n) in near.into_iter().filter(|n| n.0) {
                    if inside[n] && map.region[n] == 0 {
                        map.region[n] = id;
                        open.push(n);
                    }
                }
            }
            map.area.push(area);
            map.rim.push(rim);
        }
        map
    }

    /// The mean of some colours over each region.
    fn means(&self, of: impl Fn(usize) -> [f32; 3]) -> Vec<[f32; 3]> {
        let mut sums = vec![[0f32; 3]; self.area.len()];
        // Every second point of every second row is plenty.
        let mut counts = vec![0f32; self.area.len()];
        for (i, &r) in self.region.iter().enumerate() {
            if self.area[r as usize] < 400 || (i % self.w) % 2 == 0 && (i / self.w) % 2 == 0 {
                let c = of(i);
                (0..3).for_each(|k| sums[r as usize][k] += c[k]);
                counts[r as usize] += 1.0;
            }
        }
        sums.iter().zip(counts).map(|(s, n)| s.map(|v| v / n.max(1.0))).collect()
    }

    /// The region that is bare paper beyond doubt: large, bright and without much colour.
    fn main_paper(&self, page: &Raster) -> Option<usize> {
        let means = self.means(|i| colour(page, i));
        let judge = |r: usize| {
            let [a, b, c] = means[r];
            let (top, low) = (a.max(b).max(c).max(1.0), a.min(b).min(c));
            let grey = low / top;
            let paper = top > 60.0 && grey > 0.4 && self.area[r] * 100 > self.region.len();
            (paper, self.area[r] as f32 * (top / 255.0).powi(2) * grey * grey)
        };
        (1..self.area.len()).filter(|&r| judge(r).0).max_by(|&a, &b| judge(a).1.total_cmp(&judge(b).1))
    }

    /// Which regions are paper, given one of them.
    fn paper(&self, page: &Raster, main: usize) -> Vec<bool> {
        let own = self.means(|i| colour(page, i));
        let total = self.region.len();
        let mut known = vec![false; self.area.len()];
        known[main] = true;
        for _ in 0..5 {
            let light = spread(self.w, total / self.w, |i| known[self.region[i] as usize].then(|| colour(page, i)));
            let due = self.means(|i| [light[i][0], light[i][1], light[i][2]]);
            let mut found = false;
            for r in 1..self.area.len() {
                if known[r] || self.area[r] < SPECK {
                    continue;
                }
                let d: [f32; 3] = std::array::from_fn(|c| ((own[r][c] + 4.0) / (due[r][c] + 4.0)).ln());
                let (low, high) = (d[0].min(d[1]).min(d[2]), d[0].max(d[1]).max(d[2]));
                let (tint, rim, area) = (high - low, self.rim[r] > 0, self.area[r]);
                let same = low > if rim { -0.2 } else { -0.08 } && tint < 0.07;
                let brighter = low > 0.0 && tint < 0.15;
                // Shadows come in from outside the page and take little of its tint away.
                let shadow = tint < 0.2 && low > -1.4 && rim && area * 300 > total;
                if same || brighter || shadow {
                    known[r] = true;
                    found = true;
                }
            }
            if !found {
                break;
            }
        }
        known
    }
}

/// The points whose neighbours are all inside too.
fn eroded(inside: &[bool], w: usize, h: usize) -> Vec<bool> {
    let row = |y: usize| &inside[y * w..][..w];
    (0..h)
        .flat_map(|y| {
            let (a, b, c) = (row(y.saturating_sub(1)), row(y), row((y + 1).min(h - 1)));
            (0..w).map(move |x| {
                let span = x.saturating_sub(1)..(x + 2).min(w);
                a[span.clone()].iter().chain(&b[span.clone()]).chain(&c[span]).all(|&v| v)
            })
        })
        .collect()
}

/// Which points belong to pictures: not paper, wide, and not solid ink either.
fn pictures(half: &Raster, paper: &[bool], light: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let (w, h) = (half.w, half.h);
    let other: Vec<bool> = paper.iter().map(|p| !p).collect();
    let core = eroded(&eroded(&other, w, h), w, h);
    let map = Regions::of(w, h, &other);
    let mut wide = vec![(0usize, 0usize); map.area.len()];
    for i in (0..w * h).filter(|&i| core[i]) {
        let (own, due) = (colour(half, i), light[i]);
        let ink = luma(own) < 0.3 * luma([due[0], due[1], due[2]]);
        let count = &mut wide[map.region[i] as usize];
        *count = (count.0 + 1, count.1 + ink as usize);
    }
    let picture = |i: usize| {
        let (all, ink) = wide[map.region[i] as usize];
        other[i] && all >= SPECK && ink * 10 < all * 8
    };
    (0..w * h).map(|i| [if picture(i) { 1.0 } else { 0.0 }; 4]).collect()
}

/// The mean colour of the brightest tenth of the paper.
fn brightest(light: &[[f32; 4]], paper: &[bool]) -> [f32; 3] {
    let level = |c: &[f32; 4]| luma([c[0], c[1], c[2]]);
    let known: Vec<&[f32; 4]> = light.iter().zip(paper).step_by(5).filter(|(_, p)| **p).map(|(c, _)| c).collect();
    let mut levels: Vec<f32> = known.iter().map(|c| level(c)).collect();
    if levels.is_empty() {
        return [255.0; 3];
    }
    let at = levels.len() * 9 / 10;
    let top = *levels.select_nth_unstable_by(at, f32::total_cmp).1;
    let bright: Vec<_> = known.iter().filter(|c| level(c) >= top).collect();
    std::array::from_fn(|k| bright.iter().map(|c| c[k]).sum::<f32>() / bright.len() as f32)
}

/// Colours for all points of a picture from those that are known, near ones counting most. Known
/// ones stay as they are.
fn spread(w: usize, h: usize, known: impl Fn(usize) -> Option<[f32; 3]>) -> Vec<[f32; 4]> {
    let first = (0..w * h).map(|i| known(i).map_or([0.0; 4], |[a, b, c]| [a, b, c, 1.0])).collect();
    let mut levels: Vec<(usize, usize, Vec<[f32; 4]>)> = vec![(w, h, first)];
    while let Some((w, h, fine)) = levels.last().filter(|l| l.0.max(l.1) > 1) {
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let mut coarse = vec![[0f32; 4]; cw * ch];
        for (y, row) in fine.chunks_exact(*w).enumerate() {
            let out = &mut coarse[y / 2 * cw..][..cw];
            for (x, v) in row.iter().enumerate() {
                (0..4).for_each(|k| out[x / 2][k] += v[k] * 0.25);
            }
        }
        levels.push((cw, ch, coarse));
    }
    let (mut cw, mut ch, mut coarse) = levels.pop().unwrap();
    coarse.iter_mut().for_each(|v| *v = whole(*v));
    while let Some((w, h, mut fine)) = levels.pop() {
        for (i, v) in fine.iter_mut().enumerate() {
            let trust = (v[3] * 2.0).min(1.0);
            if trust < 1.0 {
                let (own, far) = (whole(*v), between(&coarse, cw, ch, i % w, i / w));
                *v = std::array::from_fn(|k| far[k] + (own[k] - far[k]) * trust);
            } else {
                *v = whole(*v);
            }
        }
        (cw, ch, coarse) = (w, h, fine);
    }
    coarse
}

/// A sum of colours, weighted by its last part, as one colour.
fn whole(v: [f32; 4]) -> [f32; 4] {
    if v[3] > 0.0 { [v[0] / v[3], v[1] / v[3], v[2] / v[3], 1.0] } else { v }
}

/// The value at point `(x, y)` of a picture twice as large as the given one.
fn between(small: &[[f32; 4]], w: usize, h: usize, x: usize, y: usize) -> [f32; 4] {
    let near = |v: usize, size: usize| {
        let own = (v / 2).min(size - 1);
        (own, if v % 2 == 0 { own.saturating_sub(1) } else { (own + 1).min(size - 1) })
    };
    let ((x0, x1), (y0, y1)) = (near(x, w), near(y, h));
    let (a, b, c, d) = (small[y0 * w + x0], small[y0 * w + x1], small[y1 * w + x0], small[y1 * w + x1]);
    std::array::from_fn(|k| (a[k] * 9.0 + (b[k] + c[k]) * 3.0 + d[k]) / 16.0)
}

/// A smooth, gently curved surface over the square from -1 to 1.
#[derive(Clone, Copy)]
struct Surface([f32; 6]);

impl Surface {
    /// The surface closest to the points, those far below it left out: they are no ground.
    fn through(points: &[(f32, f32, f32)]) -> Surface {
        let mut best = Surface([0.0; 6]);
        for round in 0..4 {
            let mut m = [[0f64; 7]; 6];
            for &(u, v, z) in points {
                if round > 0 && (z - best.at(u, v)).abs() > 0.3 / round as f32 {
                    continue;
                }
                let t = terms(u, v);
                for i in 0..6 {
                    for j in 0..6 {
                        m[i][j] += (t[i] * t[j]) as f64;
                    }
                    m[i][6] += (t[i] * z) as f64;
                }
            }
            (0..6).for_each(|i| m[i][i] += 1e-3 * (1.0 + m[0][0]));
            for i in 0..6 {
                let pivot = m[i][i];
                m[i].iter_mut().for_each(|v| *v /= pivot);
                let row = m[i];
                for (_, other) in m.iter_mut().enumerate().filter(|(j, _)| *j != i) {
                    let factor = other[i];
                    other.iter_mut().zip(&row).for_each(|(o, r)| *o -= factor * r);
                }
            }
            best = Surface(std::array::from_fn(|i| m[i][6] as f32));
        }
        best
    }

    fn at(&self, u: f32, v: f32) -> f32 {
        terms(u, v).iter().zip(&self.0).map(|(a, b)| a * b).sum()
    }
}

fn terms(u: f32, v: f32) -> [f32; 6] {
    [1.0, u, v, u * u, u * v, v * v]
}
