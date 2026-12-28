//! Flattens a sheet out of a photo.

use crate::geometry::{Crop, Homography, Pt, pt};
use crate::raster::Raster;
use rayon::prelude::*;
use std::borrow::Cow;

/// Distance between the points that are mapped exactly. Between them a view is as good as straight.
const STEP: usize = 16;

/// The sheet inside `crop`, seen straight from above, `w` by `h` pixels large.
pub fn warp(photo: &Raster, crop: &Crop, w: usize, h: usize) -> Raster {
    Flat::new(photo, crop, w, h).all(w, h)
}

/// A flattened sheet that is read line by line.
pub struct Flat<'a> {
    source: Cow<'a, Raster>,
    columns: Vec<usize>,
    rows: Vec<usize>,
    /// Where the crossings of `columns` and `rows` lie in the source.
    net: Vec<Pt>,
}

impl<'a> Flat<'a> {
    pub fn new(photo: &'a Raster, crop: &Crop, w: usize, h: usize) -> Flat<'a> {
        let (columns, rows) = (knots(w), knots(h));
        let mut net = net(crop, &columns, &rows, w, h);

        // Shrunk first where many photo pixels share one of the result, so that all of them count.
        let steps = net.chunks(columns.len()).flat_map(|row| row.windows(2)).zip(columns.windows(2).cycle());
        let mut across: Vec<f32> =
            steps.map(|(p, x)| ((p[1].x - p[0].x) * photo.w as f32).hypot((p[1].y - p[0].y) * photo.h as f32) / (x[1] - x[0]) as f32).collect();
        let middle = across.len() / 2;
        let scale = *across.select_nth_unstable_by(middle, f32::total_cmp).1;
        let side = |s: usize| ((s as f32 / (0.9 * scale)) as usize).clamp(1, s);
        let mut source = Cow::Borrowed(photo);
        if scale > 1.4 {
            source = Cow::Owned(photo.shrink(side(photo.w), side(photo.h)));
        }
        if let Some(wider) = at_least_two(&source) {
            source = Cow::Owned(wider);
        }
        for p in &mut net {
            *p = pt(p.x * source.w as f32 - 0.5, p.y * source.h as f32 - 0.5);
        }
        Flat { source, columns, rows, net }
    }

    /// The whole sheet, in the size it was made for.
    pub fn all(&self, w: usize, h: usize) -> Raster {
        let mut out = Raster::filled(w, h, [0; 3]);
        out.px.par_chunks_mut(w * 3).enumerate().with_min_len(8).for_each(|(y, out)| self.line(y, out));
        out
    }

    /// Writes line `y` of the sheet.
    pub fn line(&self, y: usize, out: &mut [u8]) {
        let (rows, columns) = (&self.rows, &self.columns);
        let j = y / STEP;
        let t = (y as f32 + 0.5 - rows[j] as f32) / (rows[j + 1] - rows[j]) as f32;
        let (above, below) = (&self.net[j * columns.len()..], &self.net[(j + 1) * columns.len()..]);
        let mix = |a: Pt, b: Pt, t: f32| pt(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        for (i, piece) in out.chunks_mut(STEP * 3).enumerate() {
            let (a, b) = (mix(above[i], below[i], t), mix(above[i + 1], below[i + 1], t));
            let n = (columns[i + 1] - columns[i]) as f32;
            copy_line(&self.source, mix(a, b, 0.5 / n), pt((b.x - a.x) / n, (b.y - a.y) / n), piece);
        }
    }
}

/// Every `STEP`th pixel boundary from 0 to `size`, and `size` itself.
fn knots(size: usize) -> Vec<usize> {
    (0..size).step_by(STEP).chain([size]).collect()
}

/// Where the knots of the flat sheet lie in the photo, as fractions of it, row by row.
fn net(crop: &Crop, columns: &[usize], rows: &[usize], w: usize, h: usize) -> Vec<Pt> {
    let view = Homography::square_to_quad(&crop.quad);
    let bends = |knots: &[usize], size: usize, sides: [usize; 2]| -> Vec<(f32, [f32; 2])> {
        knots.iter().map(|&k| k as f32 / size as f32).map(|t| (t, sides.map(|side| crop.bend(side, t)))).collect()
    };
    let (us, vs) = (bends(columns, w, [0, 2]), bends(rows, h, [3, 1]));
    vs.iter()
        .flat_map(|&(v, [left, right])| {
            us.iter().map(move |&(u, [top, bottom])| view.apply(u + (1.0 - u) * left + u * right, v + (1.0 - v) * top + v * bottom))
        })
        .collect()
}

/// Reads pixels off the photo along a line, mixing the four around each point.
fn copy_line(photo: &Raster, start: Pt, step: Pt, out: &mut [u8]) {
    let stride = photo.w * 3;
    let (right, bottom) = ((photo.w - 1) as f32 - 0.001, (photo.h - 1) as f32 - 0.001);
    for (k, out) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let x = (start.x + step.x * k as f32).min(right).max(0.0);
        let y = (start.y + step.y * k as f32).min(bottom).max(0.0);
        let (column, row) = (x as u32, y as u32);
        let (fx, fy) = (((x - column as f32) * 256.0) as u32, ((y - row as f32) * 256.0) as u32);
        let at = row as usize * stride + column as usize * 3;
        let (upper, lower) = (&photo.px[at..at + 6], &photo.px[at + stride..at + stride + 6]);
        let weights = [(256 - fx) * (256 - fy), fx * (256 - fy), (256 - fx) * fy, fx * fy];
        for c in 0..3 {
            let sum = upper[c] as u32 * weights[0] + upper[c + 3] as u32 * weights[1] + lower[c] as u32 * weights[2] + lower[c + 3] as u32 * weights[3];
            out[c] = ((sum + (1 << 15)) >> 16) as u8;
        }
    }
}

/// A copy of a picture only one pixel wide or high, with that pixel doubled.
fn at_least_two(r: &Raster) -> Option<Raster> {
    (r.w < 2 || r.h < 2).then(|| {
        let mut out = Raster::filled(r.w.max(2), r.h.max(2), [0; 3]);
        for y in 0..out.h {
            for x in 0..out.w {
                out.set(x, y, r.get(x.min(r.w - 1), y.min(r.h - 1)));
            }
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Quad, pt};
    use crate::scene::*;

    fn grey(r: &Raster) -> Vec<f32> {
        r.px.chunks_exact(3).map(|p| (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0).collect()
    }

    /// How alike two pictures of one size are, whatever their brightness and contrast.
    fn likeness(a: &Raster, b: &Raster) -> f32 {
        let (a, b) = (grey(a), grey(b));
        let n = a.len() as f32;
        let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
        let sum = |f: &dyn Fn(f32, f32) -> f32| a.iter().zip(&b).map(|(a, b)| f(a - ma, b - mb)).sum::<f32>();
        sum(&|a, b| a * b) / (sum(&|a, _| a * a) * sum(&|_, b| b * b)).sqrt()
    }

    fn sharp(paper: Paper) -> Scene {
        Scene { size: (3200, 2400), noise: 0.0, blur: 0, shadow: 0.0, ..Scene::new(paper, Ground::Wood) }
    }

    #[test]
    fn the_whole_photo_is_only_resized() {
        let photo = sharp(Paper::Card).render();
        for (w, h) in [(3200, 2400), (1100, 825), (400, 300)] {
            let (warped, resized) = (warp(&photo, &Crop::FULL, w, h), photo.shrink(w, h));
            assert_eq!((warped.w, warped.h), (w, h));
            let off = warped.px.iter().zip(&resized.px).map(|(a, b)| a.abs_diff(*b) as f32).sum::<f32>() / warped.px.len() as f32;
            assert!(off < 1.5, "{w} x {h}: off by {off} levels");
        }
    }

    #[test]
    fn a_sheet_seen_from_the_side_becomes_flat() {
        for angles in [[0.0, 0.0, 0.0], [0.7, 0.2, 0.1], [-0.4, 0.6, -0.3]] {
            let base = sharp(Paper::Illustrated);
            let outline = Crop::straight(Quad::ordered(pose(Paper::Illustrated, base.size, angles, 0.9).0));
            let scene = Scene { outline, ..base };
            let (w, h) = (525, 742);
            let same = likeness(&warp(&scene.render(), &scene.outline, w, h), &Paper::Illustrated.flat(scene.seed).shrink(w, h));
            assert!(same > 0.93, "{angles:?}: likeness {same}");
        }
    }

    #[test]
    fn a_bent_sheet_becomes_flat() {
        let base = sharp(Paper::Letter);
        let scene = Scene { outline: curl(base.outline.quad, 0.03), ..base };
        let (photo, flat) = (scene.render(), Paper::Letter.flat(scene.seed).shrink(525, 742));
        let same = |crop: &Crop| likeness(&warp(&photo, crop, 525, 742), &flat);
        let (bent, straight) = (same(&scene.outline), same(&Crop::straight(scene.outline.quad)));
        assert!(bent > 0.93 && straight < 0.7, "likeness {bent}, without the bend {straight}");
    }

    #[test]
    fn odd_sizes_and_outlines_do_not_panic() {
        let photo = Raster::filled(5, 3, [9; 3]);
        let outside = Crop::straight(Quad([pt(-0.4, -0.2), pt(1.3, -0.1), pt(1.2, 1.4), pt(-0.3, 1.2)]));
        for (w, h) in [(1, 1), (2, 300), (17, 16), (33, 1)] {
            for crop in [Crop::FULL, outside] {
                assert!(warp(&photo, &crop, w, h).px.iter().all(|&v| v == 9), "{w} x {h}");
            }
        }
        warp(&Raster::filled(1, 1, [9; 3]), &Crop::FULL, 40, 40);
    }
}
