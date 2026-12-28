//! Looks: turns the photo of a page into something worth printing.

mod light;

use crate::raster::Raster;
use light::Light;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Look {
    /// White paper, black ink, and colour where there is any.
    #[default]
    Clean,
    /// The colours of the photo.
    Original,
    Gray,
    /// Black ink on white paper; only pictures keep their greys.
    BlackWhite,
}

/// How a page is to look. `shadow` says how much of the shadows is removed, 0 to 1; `brightness` and
/// `contrast` run from -1 to 1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Finish {
    pub look: Look,
    pub shadow: f32,
    pub brightness: f32,
    pub contrast: f32,
}

impl Finish {
    /// Whether nothing is to be done.
    pub fn is_plain(&self) -> bool {
        self.look == Look::Original && self.shadow <= 0.0 && self.brightness == 0.0 && self.contrast == 0.0
    }
}

/// Long side of the copy a page is judged by.
pub const STUDY: usize = 1000;

/// A `w` by `h` page made of the lines that `line` writes. `small` is the same page, no longer than
/// [`STUDY`].
pub fn finish(w: usize, h: usize, small: &Raster, how: &Finish, line: impl Fn(usize, &mut [u8]) + Sync) -> Raster {
    let tone = tone(how.brightness, how.contrast);
    let plain = how.look == Look::Original && how.shadow <= 0.0;
    let gains = if plain { Vec::new() } else { gains(&Light::of(small, is_card(w, h)), how) };
    let gain_along = |y: usize, out: &mut [[f32; 4]]| {
        let (above, below, t) = beside(y, h, small.h);
        let row = |i: usize| &gains[i * small.w..][..small.w];
        for ((g, a), b) in out.iter_mut().zip(row(above)).zip(row(below)) {
            *g = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
        }
    };
    let look = if how.look == Look::Original {
        Tables::of(how.look, 0.0)
    } else {
        // A few lines of the page tell how strong its ink is.
        let (top, every) = (h / 20, (h / 150).max(1));
        let strips = (top..h - top).into_par_iter().step_by(every).map_init(
            || (vec![0; w * 3], vec![[0f32; 4]; small.w]),
            |(row, gain), y| {
                line(y, row);
                gain_along(y, gain);
                Ink::along(gain, row)
            },
        );
        Tables::of(how.look, strips.reduce(Ink::default, Ink::plus).level())
    };
    let mut page = Raster::filled(w, h, [0; 3]);
    page.px.par_chunks_mut(w * 3).enumerate().with_min_len(8).for_each_init(
        || vec![[0f32; 4]; small.w],
        |gain, (y, out)| {
            line(y, out);
            if !plain {
                gain_along(y, gain);
                look.apply(gain, out);
            }
            out.iter_mut().for_each(|v| *v = tone[*v as usize]);
        },
    );
    page
}

/// Goes along a row of pixels with each one's evenly lit colour and how much of a picture it is.
/// `gain` spans the whole row.
#[inline]
fn evenly(gain: &[[f32; 4]], row: &mut [u8], mut each: impl FnMut(usize, &mut [u8; 3], [f32; 3], f32)) {
    let step = gain.len() as f32 / (row.len() / 3) as f32;
    for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let at = ((x as f32 + 0.5) * step - 0.5).max(0.0);
        let i = (at as usize).min(gain.len() - 1);
        let (a, b, t) = (gain[i], gain[(i + 1).min(gain.len() - 1)], at - i as f32);
        let g: [f32; 4] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
        let n = std::array::from_fn(|c| (px[c] as f32 * g[c]).min(TOP as f32));
        each(x, px, n, g[3]);
    }
}

fn grey(n: [f32; 3]) -> f32 {
    0.299 * n[0] + 0.587 * n[1] + 0.114 * n[2]
}

/// The difference between the strongest and the weakest channel.
fn chroma(n: [f32; 3]) -> usize {
    (n[0].max(n[1]).max(n[2]) - n[0].min(n[1]).min(n[2])) as usize
}

/// How often each brightness occurs in the writing of a page.
struct Ink([u32; Ink::PALEST]);

impl Default for Ink {
    fn default() -> Ink {
        Ink([0; Ink::PALEST])
    }
}

impl Ink {
    /// What is brighter than this is paper, or the soft rim of a letter.
    const PALEST: usize = 217;

    fn along(gain: &[[f32; 4]], row: &mut [u8]) -> Ink {
        let (mut ink, w) = (Ink::default(), row.len() / 3);
        evenly(gain, row, |x, _, n, picture| {
            let level = grey(n) as usize;
            // Along the border something else than the page may still show.
            let inside = x >= w / 20 && x < w - w / 20;
            if level < Ink::PALEST && inside && picture < 0.1 && chroma(n) < 25 {
                ink.0[level] += 1;
            }
        });
        ink
    }

    fn plus(self, other: Ink) -> Ink {
        Ink(std::array::from_fn(|i| self.0[i] + other.0[i]))
    }

    /// The brightness of the darker strokes, 0 to 1 where 1 is paper. The darkest ones say most: beside
    /// them, a grey area is no faint writing.
    fn level(&self) -> f32 {
        let all: u32 = self.0.iter().sum();
        let below = |share: f32| {
            let mut left = (all as f32 * share) as i64;
            let found = self.0.iter().position(|&n| {
                left -= n as i64;
                left < 0
            });
            found.unwrap_or(0) as f32 / 255.0
        };
        below(0.2).min(below(0.05) + 0.15)
    }
}

/// Whether a page has the shape of an identity or bank card.
fn is_card(w: usize, h: usize) -> bool {
    let shape = w.max(h) as f32 / w.min(h) as f32;
    w.min(h) >= 100 && (shape / (85.6 / 54.0) - 1.0).abs() < 0.012
}

/// The two points of `size` that lie around point `i` of `of`, and how near the second one is.
fn beside(i: usize, of: usize, size: usize) -> (usize, usize, f32) {
    let at = ((i as f32 + 0.5) * size as f32 / of as f32 - 0.5).clamp(0.0, (size - 1) as f32);
    (at as usize, (at as usize + 1).min(size - 1), at.fract())
}

/// What each point has to be multiplied by, and how much of a picture it is.
fn gains(light: &Light, how: &Finish) -> Vec<[f32; 4]> {
    let white = if how.look == Look::Original { light.best } else { [255.0; 3] };
    let shadow = how.shadow.clamp(0.0, 1.0);
    let even = light.best.map(|b| (1.0 - shadow) / b);
    let point = |p: &[f32; 4]| [0, 1, 2, 3].map(|c| if c == 3 { p[3] } else { white[c] * (shadow / p[c] + even[c]) });
    light.paper.par_iter().with_min_len(4096).map(point).collect()
}

/// Brightness bends the tones between black and white. More contrast parts them around the middle;
/// less lifts the dark ones, so that paper stays white.
fn tone(brightness: f32, contrast: f32) -> [u8; 256] {
    std::array::from_fn(|v| {
        let v = (v as f32 / 255.0).powf(2f32.powf(-brightness));
        let v = if contrast > 0.0 { (v - 0.5) * (1.0 + 1.5 * contrast) + 0.5 } else { 1.0 - (1.0 - v) * (1.0 + 0.7 * contrast) };
        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    })
}

/// Evenly lit colours go up to here; paper is at 255.
const TOP: usize = 320;

/// What a look does to an evenly lit page.
struct Tables {
    look: Look,
    /// The new brightness of paper and ink.
    level: [f32; TOP + 1],
    /// The same for what has a colour.
    tint: [f32; TOP + 1],
    /// How much a point counts as coloured, 0 to 1, by its [`chroma`].
    vivid: [f32; TOP + 1],
}

impl Tables {
    /// `ink` tells how bright the writing is, see [`Ink::level`].
    fn of(look: Look, ink: f32) -> Tables {
        let curve = |black: f32, white: f32, bend: f32| -> [f32; TOP + 1] {
            std::array::from_fn(|v| ((v as f32 / 255.0 - black) / (white - black)).clamp(0.0, 1.0).powf(bend) * 255.0)
        };
        let level = if look == Look::BlackWhite {
            // Halfway between ink and paper.
            let middle = (0.72 + (ink - 0.5) / 2.0).clamp(0.72, 0.87);
            curve(middle - 0.05, middle + 0.05, 1.0)
        } else {
            // Ink of any strength comes out dark.
            curve(((ink - 0.27) / 0.71).clamp(0.22, 0.65), 0.93, 1.3)
        };
        let vivid = std::array::from_fn(|v| {
            let t = ((v as f32 - 14.0) / 22.0).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        });
        Tables { look, level, tint: curve(0.08, 0.93, 1.0), vivid }
    }

    /// Evens out the light on a row of pixels and gives it its look. `gain` spans the whole row.
    fn apply(&self, gain: &[[f32; 4]], row: &mut [u8]) {
        evenly(gain, row, |_, px, n, picture| {
            if self.look == Look::Original {
                *px = n.map(|v| (v + 0.5) as u8);
                return;
            }
            let grey = grey(n);
            let level = self.level[grey as usize];
            let vivid = if self.look == Look::Clean { self.vivid[chroma(n)] } else { 0.0 };
            let level = level + vivid * (self.tint[grey as usize] - level);
            *px = std::array::from_fn(|c| {
                let ink = level + 1.15 * vivid * (n[c] - grey);
                let own = if self.look == Look::Clean { n[c] } else { grey };
                (ink + (own - ink) * picture + 0.5) as u8
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::*;
    use crate::warp::warp;

    const CLEAN: Finish = Finish { look: Look::Clean, shadow: 1.0, brightness: 0.0, contrast: 0.0 };

    fn finished(page: &Raster, how: &Finish) -> Raster {
        let row = page.w * 3;
        finish(page.w, page.h, &page.shrink_to(STUDY), how, |y, out| out.copy_from_slice(&page.px[y * row..][..row]))
    }

    /// A photographed and flattened page beside its clean original, 150 dots per inch.
    fn shot(paper: Paper, ground: Ground, shadow: f32) -> (Raster, Raster) {
        let scene = Scene { size: (2400, 1800), shadow, ..Scene::new(paper, ground) };
        let (w, h) = if paper == Paper::Card { (1016, 640) } else { (1050, 1485) };
        (warp(&scene.render(), &scene.outline, w, h), paper.flat(scene.seed))
    }

    fn level(p: [u8; 3]) -> u8 {
        *p.iter().min().unwrap()
    }

    /// The pixels whose whole surroundings in the original satisfy `wanted`, a little off the border.
    fn places(flat: &Raster, reach: usize, wanted: impl Fn([u8; 3]) -> bool) -> Vec<(usize, usize)> {
        let edge = flat.w.max(flat.h) / 80;
        let mut found = Vec::new();
        for y in (edge..flat.h - edge).step_by(3) {
            for x in (edge..flat.w - edge).step_by(3) {
                if (y - reach..=y + reach).all(|y| (x - reach..=x + reach).all(|x| wanted(flat.get(x, y)))) {
                    found.push((x, y));
                }
            }
        }
        found
    }

    fn share(page: &Raster, places: &[(usize, usize)], of: impl Fn([u8; 3]) -> bool) -> f32 {
        places.iter().filter(|p| of(page.get(p.0, p.1))).count() as f32 / places.len() as f32
    }

    fn mean(page: &Raster, places: &[(usize, usize)]) -> [f32; 3] {
        std::array::from_fn(|c| places.iter().map(|p| page.get(p.0, p.1)[c] as f32).sum::<f32>() / places.len() as f32)
    }

    #[track_caller]
    fn reads_well(page: &Raster, flat: &Raster, what: &str) {
        let paper = places(flat, 3, |p| level(p) > 230);
        let ink = places(flat, 0, |p| p.iter().all(|&v| v < 60));
        let (white, dark) = (share(page, &paper, |p| level(p) >= 245), mean(page, &ink)[1]);
        assert!(white > 0.99 && dark < 110.0, "{what}: {:.1} % of the paper is white, ink is at {dark:.0}", white * 100.0);
    }

    #[test]
    fn a_soft_shadow_becomes_white_paper() {
        for ground in [Ground::Dark, Ground::Wood, Ground::White] {
            for shadow in [0.0, 0.3, 0.55] {
                let (page, flat) = shot(Paper::Letter, ground, shadow);
                reads_well(&finished(&page, &CLEAN), &flat, &format!("{ground:?}, shadow {shadow}"));
            }
        }
    }

    #[test]
    fn a_hard_shadow_becomes_white_paper() {
        let (mut page, flat) = shot(Paper::Letter, Ground::Dark, 0.0);
        for y in 0..page.h {
            for x in 0..page.w {
                // The shadow of a phone held over the lower right corner, a little bluish.
                let depth = (0.7 * x as f32 + 0.5 * y as f32 - 900.0) / 8.0;
                let light = 1.0 - depth.clamp(0.0, 1.0) * 0.5;
                let [r, g, b] = page.get(x, y).map(|v| v as f32 * light);
                page.set(x, y, [r as u8, g as u8, (b * (1.1 - 0.1 * light)) as u8]);
            }
        }
        reads_well(&finished(&page, &CLEAN), &flat, "hard shadow");
    }

    #[test]
    fn a_red_stamp_stays_red() {
        let (page, flat) = shot(Paper::Letter, Ground::Wood, 0.5);
        let stamp = places(&flat, 1, |p| p[0] > 180 && p[1] < 80);
        let [r, g, b] = mean(&finished(&page, &CLEAN), &stamp);
        assert!(stamp.len() > 200 && r > g + 80.0 && r > b + 60.0, "{r:.0} {g:.0} {b:.0}");
    }

    #[test]
    fn an_embedded_photo_keeps_its_midtones() {
        for (ground, shadow) in [(Ground::Dark, 0.0), (Ground::Wood, 0.45)] {
            let (page, flat) = shot(Paper::Illustrated, ground, shadow);
            let out = finished(&page, &CLEAN);
            let inside: Vec<_> = (510..910).step_by(5).flat_map(|y| (260..790).step_by(5).map(move |x| (x, y))).collect();
            let bleached = share(&out, &inside, |p| level(p) > 235);
            let off = inside.iter().map(|&(x, y)| {
                let (a, b) = (out.get(x, y), flat.get(x, y));
                (0..3).map(|c| a[c].abs_diff(b[c]) as f32).sum::<f32>() / 3.0
            });
            let off = off.sum::<f32>() / inside.len() as f32;
            assert!(bleached < 0.01 && off < 32.0, "{ground:?}: {:.1} % bleached, off by {off:.0}", bleached * 100.0);
            reads_well(&out, &flat, &format!("around the photo on {ground:?}"));
        }
    }

    #[test]
    fn a_printed_frame_and_the_paper_inside_it_come_out_clean() {
        let (page, flat) = shot(Paper::Certificate, Ground::Wood, 0.4);
        let out = finished(&page, &CLEAN);
        reads_well(&out, &flat, "certificate");
        let [r, g, b] = mean(&out, &places(&flat, 1, |p| p == [40, 70, 60]));
        assert!(r.max(g).max(b) < 110.0, "the frame is at {r:.0} {g:.0} {b:.0}");
    }

    #[test]
    fn marker_strokes_keep_their_colour() {
        let (mut page, _) = shot(Paper::Letter, Ground::Dark, 0.3);
        let markers = [[1.0, 0.95, 0.25], [0.55, 0.98, 0.5], [1.0, 0.6, 0.8]];
        for (i, tint) in markers.iter().enumerate() {
            for y in 300 + i * 250..332 + i * 250 {
                for x in 200..700 {
                    let p = page.get(x, y);
                    page.set(x, y, std::array::from_fn(|c| (p[c] as f32 * tint[c]) as u8));
                }
            }
        }
        let out = finished(&page, &CLEAN);
        for (i, tint) in markers.iter().enumerate() {
            let stroke: Vec<_> = (306 + i * 250..326 + i * 250).flat_map(|y| (210..690).map(move |x| (x, y))).collect();
            let colour = mean(&out, &stroke);
            let (strong, weak) = ((0..3).max_by(|&a, &b| tint[a].total_cmp(&tint[b])).unwrap(), (0..3).min_by(|&a, &b| tint[a].total_cmp(&tint[b])).unwrap());
            assert!(colour[strong] - colour[weak] > 50.0, "marker {i} is {colour:.0?}");
        }
    }

    #[test]
    fn an_identity_card_keeps_its_colours() {
        let (page, flat) = shot(Paper::Card, Ground::Wood, 0.35);
        let out = finished(&page, &CLEAN);
        let body = places(&flat, 2, |p| level(p) > 160);
        let (now, before) = (mean(&out, &body), mean(&flat, &body));
        assert!((0..3).all(|c| (now[c] - before[c]).abs() < 32.0), "body {now:.0?}, was {before:.0?}");
        let header: Vec<_> = (15..75).step_by(4).flat_map(|y| (20..996).step_by(4).map(move |x| (x, y))).collect();
        let [r, g, b] = mean(&out, &header);
        assert!(b > r + 45.0 && b > g + 15.0, "header {r:.0} {g:.0} {b:.0}");
    }

    #[test]
    fn a_dark_cover_is_not_bleached() {
        let mut cover = Raster::filled(900, 1200, [28, 44, 96]);
        for y in 200..320 {
            for x in 150..750 {
                if (x / 30 + y / 60) % 2 == 0 {
                    cover.set(x, y, [230, 225, 210]);
                }
            }
        }
        let [r, g, b] = mean(&finished(&cover, &CLEAN), &places(&cover, 2, |p| p == [28, 44, 96]));
        assert!(r < 60.0 && g < 80.0 && (70.0..150.0).contains(&b), "{r:.0} {g:.0} {b:.0}");
    }

    #[test]
    fn faint_writing_stays_visible() {
        let (page, _) = shot(Paper::Letter, Ground::Dark, 0.3);
        let mut page = Raster { px: page.px.iter().map(|&v| v.max(90)).collect(), ..page };
        // Pencil: a tenth to a fifth darker than the paper.
        for y in (320..1000).step_by(28) {
            for x in 60..88 {
                for d in 0..3 {
                    let p = page.get(x, y + d).map(|v| (v as f32 * 0.8) as u8);
                    page.set(x, y + d, p);
                }
            }
        }
        let out = finished(&page, &CLEAN);
        let strokes: Vec<_> = (320..1000).step_by(28).flat_map(|y| (64..84).map(move |x| (x, y + 1))).collect();
        let grey = mean(&out, &strokes)[1];
        assert!(grey < 225.0, "pencil is at {grey:.0}");
    }

    /// A page in uneven light, its black ink only as strong as told.
    fn lit(flat: &Raster, strength: f32) -> Raster {
        let mut page = flat.clone();
        let mut dice = Dice::new(5);
        for (i, p) in page.px.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let light = 0.95 - 0.35 * (i % flat.w) as f32 / flat.w as f32;
            let strength = if p[0].abs_diff(p[1]).max(p[2].abs_diff(p[1])) < 40 { strength } else { 1.0 };
            *p = p.map(|v| ((255.0 - (255.0 - v as f32) * strength) * light + dice.range(-3.0, 3.0)) as u8);
        }
        page
    }

    #[test]
    fn faint_print_comes_out_dark() {
        let flat = Paper::Letter.flat(7);
        let page = lit(&flat, 0.28);
        for look in [Look::Clean, Look::Gray, Look::BlackWhite] {
            reads_well(&finished(&page, &Finish { look, ..CLEAN }), &flat, &format!("faint print, {look:?}"));
        }
        let stamp = places(&flat, 1, |p| p[0] > 180 && p[1] < 80);
        let [r, g, b] = mean(&finished(&page, &CLEAN), &stamp);
        assert!(r > 180.0 && g < 90.0 && b < 100.0, "the stamp is at {r:.0} {g:.0} {b:.0}");
    }

    #[test]
    fn a_receipt_as_long_as_a_card_becomes_white() {
        let long = Paper::Receipt.flat(7);
        let flat = Raster { w: 640, h: 1014, px: long.px[..640 * 1014 * 3].to_vec() };
        assert!(is_card(flat.w, flat.h));
        reads_well(&finished(&lit(&flat, 1.0), &CLEAN), &flat, "receipt");
    }

    #[test]
    fn untouched_means_untouched() {
        let (page, _) = shot(Paper::Illustrated, Ground::Wood, 0.4);
        let how = Finish { look: Look::Original, shadow: 0.0, brightness: 0.0, contrast: 0.0 };
        assert!(finished(&page, &how) == page);
    }

    #[test]
    fn original_colours_without_shadow() {
        let (page, flat) = shot(Paper::Letter, Ground::Wood, 0.55);
        let out = finished(&page, &Finish { look: Look::Original, ..CLEAN });
        let paper = places(&flat, 3, |p| level(p) > 230);
        let spread = |r: &Raster| {
            let mut v: Vec<u8> = paper.iter().map(|p| r.get(p.0, p.1)[1]).collect();
            v.sort_unstable();
            v[v.len() * 95 / 100] - v[v.len() * 5 / 100]
        };
        assert!(spread(&page) > 60 && spread(&out) < 25, "paper varies by {} levels, before {}", spread(&out), spread(&page));
    }

    #[test]
    fn grey_and_black_white_have_no_colour() {
        let (page, flat) = shot(Paper::Illustrated, Ground::Wood, 0.4);
        for look in [Look::Gray, Look::BlackWhite] {
            let out = finished(&page, &Finish { look, ..CLEAN });
            assert!(out.px.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]), "{look:?}");
            reads_well(&out, &flat, &format!("{look:?}"));
        }
        let (page, _) = shot(Paper::Letter, Ground::Wood, 0.4);
        let out = finished(&page, &Finish { look: Look::BlackWhite, ..CLEAN });
        let between = out.px.iter().filter(|v| (25..230).contains(*v)).count() as f32 / out.px.len() as f32;
        assert!(between < 0.04, "{:.1} % is neither black nor white", between * 100.0);
    }

    #[test]
    fn brightness_and_contrast_do_what_they_say() {
        let (page, flat) = shot(Paper::Illustrated, Ground::Wood, 0.2);
        let photo: Vec<_> = (510..910).step_by(5).flat_map(|y| (260..790).step_by(5).map(move |x| (x, y))).collect();
        let ink = places(&flat, 0, |p| p.iter().all(|&v| v < 60));
        let paper = places(&flat, 3, |p| level(p) > 230);
        for look in [Look::Clean, Look::Original, Look::Gray] {
            let of = |brightness: f32, contrast: f32| finished(&page, &Finish { look, brightness, contrast, ..CLEAN });
            let (dark, usual, bright) = (of(-0.4, 0.0), of(0.0, 0.0), of(0.4, 0.0));
            let at = |r: &Raster| mean(r, &photo)[1];
            assert!(at(&dark) + 15.0 < at(&usual) && at(&usual) + 15.0 < at(&bright), "{look:?}");
            let (soft, hard) = (of(0.0, -0.5), of(0.0, 0.5));
            let [weak, normal, strong] = [&soft, &usual, &hard].map(|r| mean(r, &ink)[1]);
            assert!(weak > normal + 20.0 && normal > strong, "{look:?}: ink at {weak:.0}, {normal:.0}, {strong:.0}");
            let [weak, normal, strong] = [&soft, &usual, &hard].map(|r| mean(r, &paper)[1]);
            assert!(weak >= normal && strong >= normal, "{look:?}: paper at {weak:.0}, {normal:.0}, {strong:.0}");
        }
    }

    #[test]
    fn odd_pages_do_not_panic() {
        for (w, h) in [(1, 1), (2, 700), (640, 3), (33, 47)] {
            for shade in [0, 90, 255] {
                for look in [Look::Clean, Look::Original, Look::Gray, Look::BlackWhite] {
                    let out = finished(&Raster::filled(w, h, [shade; 3]), &Finish { look, ..CLEAN });
                    assert_eq!((out.w, out.h), (w, h));
                }
            }
        }
    }
}
