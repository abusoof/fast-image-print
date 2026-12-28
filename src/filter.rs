//! Neighbourhood filters on small images.

use crate::raster::Raster;
use rayon::prelude::*;

/// Fills in dark details narrower than `2 * radius + 1` pixels, such as text and thin
/// lines, while larger shapes keep their straight edges exactly where they are.
pub fn closing(r: &Raster, radius: usize) -> Raster {
    extreme(&extreme(r, radius, true), radius, false)
}

/// The brightest (or darkest) value of each channel in the square around every pixel.
pub fn extreme(r: &Raster, radius: usize, brightest: bool) -> Raster {
    let (stride, window) = (r.w * 3, 2 * radius + 1);
    let mut out = r.clone();
    out.px.par_chunks_mut(stride).with_min_len(32).for_each_init(
        || (Vec::new(), Vec::new()),
        |(a, b), row| {
            a.clear();
            (0..radius).for_each(|_| a.extend_from_slice(&row[..3]));
            a.extend_from_slice(row);
            (0..radius).for_each(|_| a.extend_from_slice(&row[stride - 3..]));
            windowed(a, b, 3, window, brightest);
            row.copy_from_slice(&a[..stride]);
        },
    );
    let mut a = Vec::with_capacity((r.h + 2 * radius) * stride);
    for y in 0..r.h + 2 * radius {
        let y = y.saturating_sub(radius).min(r.h - 1);
        a.extend_from_slice(&out.px[y * stride..][..stride]);
    }
    windowed(&mut a, &mut Vec::new(), stride, window, brightest);
    out.px.copy_from_slice(&a[..r.h * stride]);
    out
}

/// Replaces `a[i]` by the extreme of the `window` values `a[i], a[i + step], ..`,
/// doubling the covered span each round.
fn windowed(a: &mut Vec<u8>, b: &mut Vec<u8>, step: usize, window: usize, brightest: bool) {
    let mut covered = 1;
    while covered < window {
        let hop = covered.min(window - covered);
        let (near, far) = (&a[..a.len() - hop * step], &a[hop * step..]);
        b.clear();
        if brightest {
            b.extend(near.iter().zip(far).map(|(x, y)| *x.max(y)));
        } else {
            b.extend(near.iter().zip(far).map(|(x, y)| *x.min(y)));
        }
        std::mem::swap(a, b);
        covered += hop;
    }
}

/// Averages every pixel with its neighbours, weighted 1-2-1 in both directions.
pub fn soften(r: &Raster) -> Raster {
    let stride = r.w * 3;
    let mut across = r.clone();
    across.px.par_chunks_mut(stride).with_min_len(32).zip(r.px.par_chunks(stride)).for_each(|(out, row)| {
        for i in 3..stride.saturating_sub(3) {
            out[i] = ((row[i - 3] as u16 + 2 * row[i] as u16 + row[i + 3] as u16 + 2) / 4) as u8;
        }
    });
    let mut out = across.clone();
    out.px.par_chunks_mut(stride).with_min_len(32).enumerate().for_each(|(y, out)| {
        if y == 0 || y + 1 == r.h {
            return;
        }
        let row = |y: usize| &across.px[y * stride..][..stride];
        for (((o, a), b), c) in out.iter_mut().zip(row(y - 1)).zip(row(y)).zip(row(y + 1)) {
            *o = ((*a as u16 + 2 * *b as u16 + *c as u16 + 2) / 4) as u8;
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_erases_thin_lines_and_keeps_large_shapes() {
        let mut r = Raster::filled(100, 80, [240; 3]);
        for y in 0..80 {
            for x in 0..100 {
                if x == 20 || x == 21 || (x >= 60 && y >= 40) {
                    r.set(x, y, [30; 3]);
                }
            }
        }
        let c = closing(&r, 5);
        assert_eq!(c.get(20, 30), [240; 3], "thin line should vanish");
        assert_eq!(c.get(80, 60), [30; 3], "large block should stay");
        assert_eq!(c.get(59, 70), [240; 3]);
        assert_eq!(c.get(60, 70), [30; 3], "its edge should not move");
    }

    #[test]
    fn extreme_reaches_exactly_the_radius() {
        let mut r = Raster::filled(41, 41, [0; 3]);
        r.set(20, 20, [200, 100, 50]);
        let e = extreme(&r, 6, true);
        assert_eq!(e.get(14, 26), [200, 100, 50]);
        assert_eq!(e.get(13, 20), [0; 3]);
        assert_eq!(e.get(20, 27), [0; 3]);
    }

    #[test]
    fn soften_keeps_flat_areas_and_single_pixels_do_not_panic() {
        assert!(soften(&Raster::filled(9, 7, [77; 3])).px.iter().all(|&v| v == 77));
        soften(&Raster::filled(1, 1, [5; 3]));
        closing(&Raster::filled(1, 3, [5; 3]), 5);
    }
}
