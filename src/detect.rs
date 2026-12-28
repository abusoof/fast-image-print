//! Finds the sheet of paper in a photo.

mod edges;
mod net;
mod page;

use crate::geometry::Crop;
use crate::raster::Raster;
use edges::Outline;
use page::Contents;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// The outline is clear: crop to it.
    Confident,
    /// The picture is already just the page, like a scan or screenshot.
    FullPage,
    /// No sheet, or not sure enough to crop without asking. `crop` is a suggestion.
    Uncertain,
}

#[derive(Clone, Copy, Debug)]
pub struct Detection {
    pub crop: Crop,
    pub verdict: Verdict,
    /// 0 to 1
    pub score: f32,
}

impl Detection {
    /// The whole photo, with no opinion about it.
    pub const NOTHING: Detection = Detection { crop: Crop::FULL, verdict: Verdict::Uncertain, score: 0.0 };
}

/// Long side of the copy that is looked at.
pub(crate) const WORK: usize = 1200;
/// An outline this clear on every side needs no second opinion.
const CLEAR: f32 = 0.5;
/// Below this, no opinion helps.
const FAINT: f32 = 0.2;

/// Gets the detector ready, so that the first photo does not have to wait for it.
pub fn prepare() {
    net::prepare();
}

pub fn detect(photo: &Raster) -> Detection {
    let whole = |verdict, score| Detection { crop: Crop::FULL, verdict, score };
    if photo.w.min(photo.h) < 64 {
        return Detection::NOTHING;
    }
    let photo = &photo.shrink_to(WORK);
    if page::is_scan(photo) {
        return whole(Verdict::FullPage, 1.0);
    }
    let mut seen: Vec<Detection> = Vec::new();
    let mut filled = false;
    for way in 0..net::WAYS {
        let Some((rough, sure)) = net::guess(photo, way) else { continue };
        let Outline { crop, support, steady, open, behind } = edges::follow(photo, &rough);
        let Contents { paper, text, beyond, rim } = Contents::of(photo, &crop.quad);
        let along_edges = rim.iter().zip(open).filter(|s| !s.1).all(|s| *s.0 >= 0.5);
        let open = open.iter().filter(|o| **o).count();
        if open == 4 {
            filled |= paper && text;
            if filled && page::has_paper_rim(photo) {
                return whole(Verdict::FullPage, sure);
            }
            // Something else shows at the border: another look may find where the sheet ends.
            continue;
        }
        // The end of the photo is no evidence of a sheet. The more of the outline it makes up, the
        // more the inside has to look like one.
        let sheet = open == 0 || (paper && (text || open < 3));
        // An edge that is strong but broken is the end of many lines of text.
        let sheet = sheet && steady >= support;
        // One with the same paper on both sides is a printed line, unless it is as faint as the edge of a
        // sheet that lies on another one.
        let sheet = sheet && behind < if support >= CLEAR { 0.5 } else { 0.85 };
        // More text outside: this is only a part of the sheet, or there is a second one.
        let alone = beyond < 0.2;
        // Where the edges are faint, as on a sheet of white paper that lies on others, a second look has
        // to come to the same result. So it has where the inside may be a picture on a page, or where
        // the first look failed: the outline may then run around two sheets. Of a sheet that goes on
        // outside the photo, the rim is paper; a strip of the ground may have an edge as well.
        let clear = support >= CLEAR && sure >= 0.6 && paper && alone && if open == 0 { way == 0 } else { along_edges };
        let score = sure.min(support);
        if sheet && (clear || (support >= FAINT && net::agrees(photo, &crop.quad))) {
            // With several sheets, only the user knows which one is wanted.
            let verdict = if alone { Verdict::Confident } else { Verdict::Uncertain };
            return Detection { crop, verdict, score };
        }
        seen.push(Detection { crop, verdict: Verdict::Uncertain, score: if sheet { score } else { score / 2.0 } });
    }
    if filled || page::fills_the_picture(photo) {
        return whole(Verdict::FullPage, 0.8);
    }
    seen.into_iter().max_by(|a, b| a.score.total_cmp(&b.score)).unwrap_or(Detection::NOTHING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Quad, pt};
    use crate::scene::*;
    use rayon::prelude::*;

    const GROUNDS: [Ground; 7] = [Ground::Dark, Ground::Wood, Ground::Light, Ground::White, Ground::Tiles, Ground::Cloth, Ground::Clutter];

    #[track_caller]
    fn finds(scene: &Scene, limit: f32) {
        let d = detect(&scene.render());
        let error = outline_error(&d.crop, &scene.outline, scene.size);
        assert!(
            d.verdict == Verdict::Confident && error < limit,
            "{:?} on {:?}: {:?}, score {:.2}, outline off by {:.2} %",
            scene.paper,
            scene.ground,
            d.verdict,
            d.score,
            error * 100.0
        );
    }

    #[test]
    fn finds_white_sheet_on_dark_table() {
        finds(&Scene::new(Paper::Letter, Ground::Dark), 0.01);
    }

    #[test]
    fn finds_sheet_on_wood_with_shadow() {
        finds(&Scene { shadow: 0.55, ..Scene::new(Paper::Letter, Ground::Wood) }, 0.01);
    }

    #[test]
    fn finds_sheet_on_light_table() {
        finds(&Scene::new(Paper::Letter, Ground::Light), 0.01);
    }

    #[test]
    fn finds_sheet_on_patterned_cloth_and_tiles() {
        finds(&Scene::new(Paper::Illustrated, Ground::Cloth), 0.01);
        finds(&Scene::new(Paper::Letter, Ground::Tiles), 0.01);
    }

    #[test]
    fn finds_id_card() {
        finds(&Scene::new(Paper::Card, Ground::Light), 0.01);
        finds(&Scene::new(Paper::Card, Ground::Wood), 0.01);
    }

    #[test]
    fn prefers_paper_edge_over_printed_frame() {
        for ground in [Ground::Dark, Ground::Wood, Ground::Light, Ground::Clutter] {
            finds(&Scene::new(Paper::Certificate, ground), 0.01);
        }
    }

    #[test]
    fn finds_sheet_at_every_rotation() {
        let size = (1600, 1200);
        let failures: Vec<String> = (0..24)
            .into_par_iter()
            .filter_map(|step| {
                let roll = step as f32 * 15.0_f32.to_radians();
                let quad = Quad::ordered(pose(Paper::Letter, size, [0.1, 0.05, roll], 0.86).0);
                let scene = Scene { outline: Crop::straight(quad), ..Scene::new(Paper::Letter, Ground::Wood) };
                let d = detect(&scene.render());
                let error = outline_error(&d.crop, &scene.outline, size);
                (d.verdict != Verdict::Confident || error > 0.01).then(|| format!("{} degrees: {:?}, off by {:.2} %", step * 15, d.verdict, error * 100.0))
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn finds_sheet_shot_from_the_side() {
        let size = (1600, 1200);
        for angles in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.8, 0.6, 0.5]] {
            let outline = Crop::straight(Quad::ordered(pose(Paper::Letter, size, angles, 0.86).0));
            finds(&Scene { outline, ..Scene::new(Paper::Letter, Ground::Dark) }, 0.01);
        }
    }

    #[test]
    fn follows_curved_edges() {
        for (ground, amount) in [(Ground::Dark, 0.03), (Ground::Wood, -0.03), (Ground::Light, 0.025)] {
            let base = Scene::new(Paper::Letter, ground);
            finds(&Scene { outline: curl(base.outline.quad, amount), ..base }, 0.008);
        }
    }

    #[test]
    fn survives_finger_over_edge() {
        finds(&Scene { finger: true, ..Scene::new(Paper::Letter, Ground::Wood) }, 0.012);
    }

    #[test]
    fn finds_sheet_touching_image_border() {
        // The lower part of the sheet is outside the photo.
        let base = Scene::new(Paper::Letter, Ground::Dark);
        let outline = Crop::straight(Quad(base.outline.quad.0.map(|p| pt(p.x, p.y + 0.16))));
        let scene = Scene { outline, ..base };
        let d = detect(&scene.render());
        let [tl, tr, br, bl] = scene.outline.quad.0;
        let cut = |a: crate::geometry::Pt, b: crate::geometry::Pt| pt(a.x + (b.x - a.x) * (1. - a.y) / (b.y - a.y), 1.0);
        let visible = Crop::straight(Quad([tl, tr, cut(tr, br), cut(tl, bl)]));
        let error = outline_error(&d.crop, &visible, scene.size);
        assert!(d.verdict == Verdict::Confident && error < 0.012, "{:?} {error}", d.verdict);
    }

    #[test]
    fn finds_every_paper_on_every_ground() {
        let papers = [Paper::Letter, Paper::Certificate, Paper::Card, Paper::Illustrated];
        for (paper, ground) in papers.iter().flat_map(|p| GROUNDS.iter().map(move |g| (*p, *g))) {
            finds(&Scene::new(paper, ground), 0.005);
        }
        for ground in GROUNDS {
            finds(&Scene { shadow: 0.55, ..Scene::new(Paper::Letter, ground) }, 0.005);
        }
    }

    #[test]
    fn never_drops_one_of_two_sheets() {
        for ground in GROUNDS {
            let place = |by: f32, roll: f32, size: f32| {
                let quad = pose(Paper::Letter, (1600, 1200), [0.1, 0.1, roll], size);
                Crop::straight(Quad(quad.0.map(|p| pt(p.x + by, p.y))))
            };
            let one = Scene { outline: place(-0.25, 0.05, 0.75), ..Scene::new(Paper::Letter, ground) };
            let other = Scene { outline: place(0.24, -0.2, 0.7), seed: 7, ..one.clone() };
            let (mut photo, second) = (one.render(), other.render());
            for y in 0..photo.h {
                for x in photo.w / 2..photo.w {
                    photo.set(x, y, second.get(x, y));
                }
            }
            assert_ne!(detect(&photo).verdict, Verdict::Confident, "{ground:?}");
        }
    }

    #[test]
    fn crops_a_page_that_reaches_past_three_borders() {
        // Only the top edge shows, with the table above it.
        let quad = Quad([pt(-0.1, 0.24), pt(1.08, 0.27), pt(1.2, 1.5), pt(-0.15, 1.45)]);
        let scene = Scene { size: (1200, 1600), outline: Crop::straight(quad), ..Scene::new(Paper::Letter, Ground::Dark) };
        let d = detect(&scene.render());
        let visible = Crop::straight(Quad([pt(0., 0.2425), pt(1., 0.268), pt(1., 1.), pt(0., 1.)]));
        let error = outline_error(&d.crop, &visible, scene.size);
        assert!(d.verdict == Verdict::Confident && error < 0.01, "{:?} {error}", d.verdict);
    }

    /// Receipts have lines printed right across them, and photos of them often end before the paper does.
    #[test]
    fn a_line_printed_across_a_receipt_is_not_its_end() {
        let results: Vec<_> = (0..48u64)
            .into_par_iter()
            .map(|seed| {
                let mut dice = Dice::new(seed);
                let (left, right, tilt) = (dice.range(0.02, 0.1), dice.range(0.02, 0.1), dice.range(-0.03, 0.03));
                let top = dice.range(0.06, 0.35);
                let quad = Quad([pt(-left, top - tilt), pt(1. + right, top + tilt), pt(1. + right, top + 1.8 + tilt), pt(-left, top + 1.8 - tilt)]);
                let ground = GROUNDS[seed as usize % GROUNDS.len()];
                let base = Scene { size: (900, 1200), outline: Crop::straight(quad), seed, ..Scene::new(Paper::Receipt, ground) };
                let scene = Scene { shadow: dice.range(0., 0.5), noise: dice.range(2., 6.), blur: 1, ..base };
                let d = detect(&scene.render());
                let at = |x: f32| top - tilt + 2. * tilt * (x + left) / (1. + left + right);
                let visible = Crop::straight(Quad([pt(0., at(0.)), pt(1., at(1.)), pt(1., 1.), pt(0., 1.)]));
                (seed, ground, d.verdict, outline_error(&d.crop, &visible, scene.size), d.crop.quad)
            })
            .collect();
        // Printing the photo whole, with some of the table, is no harm. Leaving out some of the text is.
        let wrong: Vec<_> = results.iter().filter(|r| r.2 == Verdict::Confident && r.3 > 0.012).collect();
        let right = results.iter().filter(|r| r.2 == Verdict::Confident && r.3 <= 0.012).count();
        assert!(wrong.is_empty(), "{} cropped wrongly: {wrong:#.2?}", wrong.len());
        assert!(right >= 18, "only {right} of {} cropped well: {results:#.2?}", results.len());
    }

    #[test]
    fn close_up_is_full_page() {
        let quad = Quad([pt(-0.12, -0.1), pt(1.1, -0.14), pt(1.12, 1.1), pt(-0.1, 1.15)]);
        let scene = Scene { size: (1200, 1600), outline: Crop::straight(quad), shadow: 0.35, ..Scene::new(Paper::Letter, Ground::Dark) };
        assert_eq!(detect(&scene.render()).verdict, Verdict::FullPage);
    }

    #[test]
    fn scan_is_full_page() {
        for paper in [Paper::Letter, Paper::Certificate, Paper::Illustrated] {
            let d = detect(&paper.flat(3));
            assert_eq!(d.verdict, Verdict::FullPage, "{paper:?}");
            assert_eq!(d.crop, Crop::FULL, "{paper:?}");
        }
    }

    #[test]
    fn photo_without_paper_is_uncertain() {
        let nowhere = Crop::straight(Quad([pt(5., 5.), pt(6., 5.), pt(6., 6.), pt(5., 6.)]));
        for ground in [Ground::Wood, Ground::Tiles, Ground::Cloth, Ground::Clutter, Ground::Dark] {
            let photo = Scene { outline: nowhere, ..Scene::new(Paper::Letter, ground) }.render();
            let d = detect(&photo);
            assert_eq!(d.verdict, Verdict::Uncertain, "{ground:?} score {}", d.score);
        }
    }

    #[test]
    fn dark_screenshot_is_uncertain() {
        let mut shot = Raster::filled(1080, 1920, [24, 26, 31]);
        for line in 0..30 {
            for y in 0..14 {
                for x in 90..(400 + line * 17) {
                    if (x / 9) % 4 != 0 {
                        shot.set(x, 200 + line * 48 + y, [225, 225, 230]);
                    }
                }
            }
        }
        assert_eq!(detect(&shot).verdict, Verdict::Uncertain);
    }

    #[test]
    fn blank_and_tiny_images_do_not_panic() {
        for (w, h) in [(1, 1), (3, 500), (40, 40), (800, 600), (3000, 20)] {
            for shade in [0, 128, 255] {
                let d = detect(&Raster::filled(w, h, [shade; 3]));
                assert_ne!(d.verdict, Verdict::Confident, "{w} x {h} of {shade}");
            }
        }
    }

    /// The promise that matters most: never crop wrongly without telling the user.
    #[test]
    fn never_confident_and_wrong() {
        let results: Vec<(u64, Verdict, f32, f32)> = (0..160u64)
            .into_par_iter()
            .map(|seed| {
                let scene = Scene::random(seed);
                let d = detect(&scene.render());
                (seed, d.verdict, d.score, outline_error(&d.crop, &scene.outline, scene.size))
            })
            .collect();
        let wrong: Vec<_> = results.iter().filter(|r| r.1 != Verdict::Uncertain && r.3 > 0.02).collect();
        let right = results.iter().filter(|r| r.1 == Verdict::Confident && r.3 < 0.01).count();
        assert!(wrong.is_empty(), "confident but wrong (seed, verdict, score, error): {wrong:#?}");
        assert!(right * 100 >= results.len() * 90, "only {right} of {} cropped well", results.len());
    }
}
