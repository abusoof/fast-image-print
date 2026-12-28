//! From a decoded photo to the picture that goes on paper.

use crate::detect::{Detection, Verdict};
use crate::enhance::{Finish, Look, STUDY, finish};
use crate::geometry::{Crop, true_aspect};
use crate::raster::Raster;
use crate::warp::{Flat, warp};
use serde::{Deserialize, Serialize};

/// Everything that can be done to one photo.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Edit {
    /// The outline of the sheet; the whole photo without it.
    pub crop: Option<Crop>,
    /// Clockwise quarter turns, made after cropping.
    pub turns: u8,
    pub look: Look,
    /// How much of the shadows is removed, 0 to 1.
    pub shadow: f32,
    /// -1 to 1, like `contrast`.
    pub brightness: f32,
    pub contrast: f32,
}

/// How all photos are treated.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Mode {
    /// Sheets are found, cropped and cleaned; what was set by hand comes first.
    #[default]
    Auto,
    /// Only what was set by hand is done.
    Manual,
    /// Every photo is printed as it is.
    Off,
}

impl Edit {
    pub const UNTOUCHED: Edit = Edit { crop: None, turns: 0, look: Look::Original, shadow: 0.0, brightness: 0.0, contrast: 0.0 };

    /// What is done to a photo without asking.
    pub fn automatic(found: &Detection) -> Edit {
        let clean = Edit { look: Look::Clean, shadow: 1.0, ..Edit::UNTOUCHED };
        match found.verdict {
            Verdict::Confident => {
                let quad = found.crop.quad.inset(MARGIN);
                Edit { crop: Some(Crop { quad, ..found.crop }), ..clean }
            }
            Verdict::FullPage => clean,
            Verdict::Uncertain => Edit::UNTOUCHED,
        }
    }

    /// What to offer someone who edits a photo by hand: the same, and a doubtful outline too. That
    /// one gets straight edges, which are easier to put right than wrong curves.
    pub fn suggested(found: &Detection) -> Edit {
        let (crop, verdict) = match found.verdict {
            Verdict::Uncertain if found.crop == Crop::FULL => (found.crop, Verdict::FullPage),
            Verdict::Uncertain => (Crop::straight(found.crop.quad), Verdict::Confident),
            sure => (found.crop, sure),
        };
        Edit::automatic(&Detection { crop, verdict, ..*found })
    }

    /// The same outline and direction, with the colours and the light of another edit.
    pub fn looking_like(&self, other: Option<Edit>) -> Edit {
        other.map_or(*self, |other| Edit { crop: self.crop, turns: self.turns, ..other })
    }

    fn finish(&self) -> Finish {
        Finish { look: self.look, shadow: self.shadow, brightness: self.brightness, contrast: self.contrast }
    }
}

/// How far inside the outline a sheet is cut, as a fraction of it, so that no line of the desk is left.
const MARGIN: f32 = 0.002;

/// What is to be done to a photo in the chosen mode.
pub fn effective(mode: Mode, manual: Option<&Edit>, found: &Detection) -> Edit {
    match (mode, manual) {
        (Mode::Off, _) | (Mode::Manual, None) => Edit::UNTOUCHED,
        (_, Some(edit)) => *edit,
        (Mode::Auto, None) => Edit::automatic(found),
    }
}

/// Width and height of the finished picture in photo pixels, with the true shape of the sheet.
pub fn natural_size(w: usize, h: usize, edit: &Edit) -> (f32, f32) {
    let (w, h) = (w as f32, h as f32);
    let (width, height) = match &edit.crop {
        None => (w, h),
        Some(crop) => {
            let shape = true_aspect(&crop.quad, w, h);
            let corners = crop.quad.scaled(w, h).0;
            let side = |a: usize, b: usize| (corners[a].x - corners[b].x).hypot(corners[a].y - corners[b].y);
            let width = side(0, 1).max(side(3, 2)).max(side(0, 3).max(side(1, 2)) * shape);
            (width, width / shape)
        }
    };
    if edit.turns % 2 == 1 { (height, width) } else { (width, height) }
}

/// Width and height of the real document in millimetres, where they can be told: from the
/// resolution a scanner noted, or by the shape of an A4 sheet or an identity card.
pub fn real_size(w: usize, h: usize, edit: &Edit, dpi: Option<f32>) -> Option<(f32, f32)> {
    let (w, h) = natural_size(w, h, edit);
    if let (None, Some(dpi)) = (&edit.crop, dpi) {
        return Some((w / dpi * 25.4, h / dpi * 25.4));
    }
    let known = [(210.0, 297.0), (85.6, 54.0)].into_iter().flat_map(|(a, b)| [(a, b), (b, a)]);
    known.into_iter().find(|(a, b)| (w / h / (a / b) - 1.0f32).abs() < 0.005)
}

/// The finished picture, as large as fits into `max_w` by `max_h`, but no larger than its detail.
pub fn render(photo: &Raster, edit: &Edit, max_w: usize, max_h: usize) -> Raster {
    let (w, h) = natural_size(photo.w, photo.h, edit);
    let scale = (max_w as f32 / w).min(max_h as f32 / h).min(1.0);
    let size = |s: f32, most: usize| ((s * scale).round() as usize).clamp(1, most.max(1));
    render_at(photo, edit, size(w, max_w), size(h, max_h))
}

/// The finished picture in exactly this size, even if that is more than its detail.
pub fn render_at(photo: &Raster, edit: &Edit, w: usize, h: usize) -> Raster {
    let how = edit.finish();
    let (across, down) = if edit.turns % 2 == 1 { (h, w) } else { (w, h) };
    let whole = (across > photo.w || down > photo.h).then_some(Crop::FULL);
    let Some(crop) = edit.crop.or(whole) else {
        let page = photo.shrink(across, down);
        let page = if edit.turns % 4 == 0 { page } else { page.rotated(edit.turns) };
        if how.is_plain() {
            return page;
        }
        let row = page.w * 3;
        return finish(page.w, page.h, &page.shrink_to(STUDY), &how, |y, out| out.copy_from_slice(&page.px[y * row..][..row]));
    };
    let crop = crop.turned(edit.turns);
    let flat = Flat::new(photo, &crop, w, h);
    if how.is_plain() {
        return flat.all(w, h);
    }
    let study = (STUDY as f32 / w.max(h) as f32).min(1.0);
    let side = |s: usize| ((s as f32 * study).round() as usize).max(1);
    let small = warp(photo, &crop, side(w), side(h));
    finish(w, h, &small, &how, |y, out| flat.line(y, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::detect;
    use crate::geometry::{Quad, pt};
    use crate::scene::*;

    fn found(verdict: Verdict) -> Detection {
        let crop = Crop::straight(Quad([pt(0.2, 0.1), pt(0.8, 0.12), pt(0.78, 0.9), pt(0.22, 0.88)]));
        Detection { crop, verdict, score: 0.9 }
    }

    #[test]
    fn automatic_crops_and_cleans_a_sheet_it_is_sure_of() {
        let edit = effective(Mode::Auto, None, &found(Verdict::Confident));
        assert!(edit.crop.is_some() && edit.look == Look::Clean && edit.shadow == 1.0);
    }

    #[test]
    fn a_page_that_fills_the_photo_is_cleaned_but_not_cropped() {
        let edit = effective(Mode::Auto, None, &found(Verdict::FullPage));
        assert!(edit.crop.is_none() && edit.look == Look::Clean && edit.shadow == 1.0);
    }

    #[test]
    fn a_doubtful_photo_is_left_alone() {
        assert_eq!(effective(Mode::Auto, None, &found(Verdict::Uncertain)), Edit::UNTOUCHED);
        let photo = Scene::new(Paper::Letter, Ground::Wood).render();
        assert!(render(&photo, &Edit::UNTOUCHED, 9999, 9999) == photo);
    }

    #[test]
    fn a_doubtful_outline_is_offered_with_straight_edges() {
        let bent = |verdict| Detection { crop: curl(found(verdict).crop.quad, 0.03), ..found(verdict) };
        let bow = |verdict| Edit::suggested(&bent(verdict)).crop.unwrap().bow;
        assert_eq!(bow(Verdict::Uncertain), Crop::FULL.bow);
        assert_eq!(bow(Verdict::Confident), bent(Verdict::Confident).crop.bow);
    }

    #[test]
    fn what_was_done_by_hand_comes_first() {
        let by_hand = Edit { turns: 1, look: Look::Gray, ..Edit::UNTOUCHED };
        for mode in [Mode::Auto, Mode::Manual] {
            assert_eq!(effective(mode, Some(&by_hand), &found(Verdict::Confident)), by_hand);
        }
        assert_eq!(effective(Mode::Manual, None, &found(Verdict::Confident)), Edit::UNTOUCHED);
    }

    #[test]
    fn without_edits_nothing_is_done_at_all() {
        let by_hand = Edit { turns: 1, look: Look::Gray, ..Edit::UNTOUCHED };
        assert_eq!(effective(Mode::Off, Some(&by_hand), &found(Verdict::Confident)), Edit::UNTOUCHED);
    }

    #[test]
    fn the_size_follows_the_sheet_and_not_the_photo() {
        assert_eq!(natural_size(4000, 3000, &Edit::UNTOUCHED), (4000.0, 3000.0));
        assert_eq!(natural_size(4000, 3000, &Edit { turns: 3, ..Edit::UNTOUCHED }), (3000.0, 4000.0));
        // An A4 sheet seen from the side.
        let quad = pose(Paper::Letter, (4000, 3000), [0.5, 0.3, 0.1], 0.8);
        let edit = Edit { crop: Some(Crop::straight(Quad::ordered(quad.0))), ..Edit::UNTOUCHED };
        let (w, h) = natural_size(4000, 3000, &edit);
        assert!((w / h - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.001 && h > 1500.0 && h < 3200.0, "{w} x {h}");
        let (w, h) = natural_size(4000, 3000, &Edit { turns: 1, ..edit });
        assert!((h / w - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.001, "{w} x {h}");
    }

    #[test]
    fn the_result_fits_and_is_never_blown_up() {
        let photo = Raster::filled(400, 300, [200; 3]);
        for turns in 0..4 {
            let edit = Edit { turns, ..Edit::UNTOUCHED };
            let (small, large) = (render(&photo, &edit, 100, 90), render(&photo, &edit, 5000, 5000));
            let (w, h) = if turns % 2 == 0 { (400, 300) } else { (300, 400) };
            assert!(small.w <= 100 && small.h <= 90 && (small.w == 100 || small.h == 90));
            assert_eq!((large.w, large.h), (w, h));
        }
        let thin = render(&Raster::filled(3000, 2, [9; 3]), &Edit::UNTOUCHED, 100, 100);
        assert_eq!((thin.w, thin.h), (100, 1));
    }

    #[test]
    fn a_small_picture_can_be_made_larger_for_print() {
        // A ramp from left to right: enlarged, it has to stay one, without steps.
        let mut photo = Raster::filled(40, 30, [0; 3]);
        (0..30).for_each(|y| (0..40).for_each(|x| photo.set(x, y, [(x * 6) as u8; 3])));
        for look in [Look::Original, Look::Gray] {
            for turns in 0..4 {
                let large = render_at(&photo, &Edit { turns, look, ..Edit::UNTOUCHED }, 200, 150);
                assert_eq!((large.w, large.h), (200, 150));
            }
        }
        let large = render_at(&photo, &Edit::UNTOUCHED, 200, 150);
        let row: Vec<u8> = (0..200).map(|x| large.get(x, 70)[0]).collect();
        assert!(row.is_sorted() && row.windows(2).all(|w| w[1] - w[0] < 4) && row[199] > 225, "{row:?}");
    }

    #[test]
    fn the_real_size_is_known_for_documents_and_scans() {
        let sheet = |paper: Paper| Edit { crop: Some(Crop::straight(Quad::ordered(pose(paper, (4000, 3000), [0.2, 0.1, 0.0], 0.8).0))), ..Edit::UNTOUCHED };
        assert_eq!(real_size(4000, 3000, &sheet(Paper::Letter), None), Some((210.0, 297.0)));
        assert_eq!(real_size(4000, 3000, &sheet(Paper::Card), None), Some((85.6, 54.0)));
        assert_eq!(real_size(4000, 3000, &Edit { turns: 1, ..sheet(Paper::Card) }, None), Some((54.0, 85.6)));
        // A cut-out receipt could be any size.
        assert_eq!(real_size(4000, 3000, &sheet(Paper::Receipt), None), None);
        // What a scanner writes into its files counts, except for a sheet cut out of a photo.
        assert_eq!(real_size(1748, 2480, &Edit::UNTOUCHED, Some(300.0)).map(|(w, h)| (w.round(), h.round())), Some((148.0, 210.0)));
        assert_eq!(real_size(4000, 3000, &sheet(Paper::Letter), Some(300.0)), Some((210.0, 297.0)));
        assert_eq!(real_size(1240, 1754, &Edit::UNTOUCHED, None), Some((210.0, 297.0)));
        assert_eq!(real_size(4000, 3000, &Edit::UNTOUCHED, None), None);
    }

    #[test]
    fn turning_goes_clockwise() {
        let mut photo = Raster::filled(40, 20, [200; 3]);
        (0..20).for_each(|y| (0..5).for_each(|x| photo.set(x, y, [10; 3])));
        let turned = render(&photo, &Edit { turns: 1, ..Edit::UNTOUCHED }, 100, 100);
        assert_eq!((turned.get(10, 1), turned.get(10, 38)), ([10; 3], [200; 3]));
    }

    /// The whole way: a photo of a sheet lying askew on a desk becomes a clean page.
    #[test]
    fn a_photo_becomes_a_page() {
        let base = Scene { size: (2400, 1800), shadow: 0.4, ..Scene::new(Paper::Letter, Ground::Wood) };
        let quad = pose(Paper::Letter, base.size, [0.45, -0.2, 0.25], 0.85);
        let scene = Scene { outline: Crop::straight(Quad::ordered(quad.0)), ..base };
        let photo = scene.render();
        let edit = effective(Mode::Auto, None, &detect(&photo));
        let page = render(&photo, &edit, 1050, 1485);
        assert!((page.w as f32 / page.h as f32 - 0.707).abs() < 0.003, "{} x {}", page.w, page.h);
        let flat = Paper::Letter.flat(scene.seed).shrink(page.w, page.h);
        // The outline may be a few pixels off, so each place is judged with its surroundings.
        let around = |r: &Raster, x: usize, y: usize| {
            let greens = (y - 4..=y + 4).flat_map(|y| (x - 4..=x + 4).map(move |x| (x, y))).map(|(x, y)| r.get(x, y)[1]);
            greens.fold((255, 0), |(low, high), v| (v.min(low), v.max(high)))
        };
        let (mut paper, mut white, mut ink, mut dark) = (0, 0, 0, 0);
        for y in (5..page.h - 5).step_by(3) {
            for x in (5..page.w - 5).step_by(3) {
                if around(&flat, x, y).0 > 240 {
                    paper += 1;
                    white += (page.get(x, y).iter().all(|&v| v > 240)) as usize;
                } else if flat.get(x, y)[1] < 60 {
                    ink += 1;
                    dark += (around(&page, x, y).0 < 100) as usize;
                }
            }
        }
        let (white, dark) = (white as f32 / paper as f32, dark as f32 / ink as f32);
        assert!(white > 0.98 && dark > 0.95, "{:.1} % of the paper is white, {:.1} % of the ink dark", white * 100.0, dark * 100.0);
        // Nothing of the desk is left along the sides.
        let sides =
            (0..page.h).flat_map(|y| [page.get(0, y), page.get(page.w - 1, y)]).chain((0..page.w).flat_map(|x| [page.get(x, 0), page.get(x, page.h - 1)]));
        let clean = sides.clone().filter(|p| p.iter().all(|&v| v > 200)).count() as f32 / sides.count() as f32;
        assert!(clean > 0.98, "{:.1} % of the sides are clean", clean * 100.0);
    }
}
