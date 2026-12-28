//! The points by which someone pulls the outline of a sheet into place, on the photo as it is
//! shown: turned the way it will be printed.

use crate::geometry::{BOW, Crop, Homography, Pt, pt};
use crate::pipeline::Edit;

/// No side of an outline gets shorter than this part of the photo.
const SHORTEST: f32 = 0.02;
/// Pieces in which each half of a curved side is drawn.
const PIECES: usize = 12;
/// A side is not bent further than this part of the sheet, and becomes straight below the other.
const MOST: f32 = 0.2;
const LEAST: f32 = 0.006;

impl Edit {
    /// The corners of the outline, clockwise, and then the middles of the sides after them.
    /// All as fractions of the photo as it is shown.
    pub fn handles(&self) -> [Pt; 8] {
        let crop = self.crop.unwrap_or(Crop::FULL);
        std::array::from_fn(|i| turned(if i < 4 { crop.quad.0[i] } else { side(&crop, i - 4)(0.5) }, self.turns))
    }

    /// The outline, as the points of a closed line.
    pub fn line(&self) -> Vec<Pt> {
        let crop = self.crop.unwrap_or(Crop::FULL);
        let straight = crop.bow == [[0.0; BOW]; 4];
        let steps = if straight { 1 } else { 2 * PIECES };
        let points = (0..4).flat_map(|i| {
            let point = side(&crop, i);
            (0..steps).map(move |k| point(k as f32 / steps as f32))
        });
        points.map(|p| turned(p, self.turns)).collect()
    }

    /// Moves a corner, or bends a side by its middle. False if nothing came of it, as an outline
    /// must neither cross itself nor leave the photo.
    pub fn pull(&mut self, handle: usize, to: Pt) -> bool {
        let crop = self.crop.unwrap_or(Crop::FULL);
        let to = turned(to, (4 - self.turns % 4) % 4);
        let next = if handle < 4 { with_corner(crop, handle, to) } else { bent(crop, handle - 4, to) };
        let Some(next) = next else { return false };
        let next = (next != Crop::FULL).then_some(next);
        let changed = next != self.crop;
        self.crop = next;
        changed
    }
}

fn with_corner(mut crop: Crop, i: usize, to: Pt) -> Option<Crop> {
    crop.quad.0[i] = pt(to.x.clamp(0.0, 1.0), to.y.clamp(0.0, 1.0));
    let corners = &crop.quad.0;
    let length = |i: usize| (corners[i].x - corners[(i + 1) % 4].x).hypot(corners[i].y - corners[(i + 1) % 4].y);
    ((0..4).all(|i| length(i) >= SHORTEST) && crop.quad.is_convex()).then_some(crop)
}

/// The outline with one side as a smooth arch that comes as near to the point as it can.
fn bent(crop: Crop, i: usize, to: Pt) -> Option<Crop> {
    let sheet = Homography::square_to_quad(&crop.quad).inverse()?;
    let [a, b] = [crop.quad.0[i], crop.quad.0[(i + 1) % 4]];
    let (middle, to) = (sheet.apply((a.x + b.x) / 2.0, (a.y + b.y) / 2.0), sheet.apply(to.x, to.y));
    // Sides 0 and 2 run across the sheet, the others down.
    let (along, depth) = match i {
        0 => (middle.x, to.y),
        1 => (middle.y, to.x - 1.0),
        2 => (middle.x, to.y - 1.0),
        _ => (middle.y, to.x),
    };
    let arch = |t: f32| 4.0 * t * (1.0 - t);
    let depth = if depth.abs() < LEAST { 0.0 } else { depth.clamp(-MOST, MOST) / arch(along).max(0.5) };
    // As far as the photo reaches.
    (0..=10).rev().find_map(|part| {
        let mut next = crop;
        next.bow[i] = std::array::from_fn(|k| (depth * part as f32 / 10.0 * arch((k + 1) as f32 / (BOW + 1) as f32)).clamp(-MOST, MOST));
        let inside = |p: Pt| p.x >= -1e-4 && p.x <= 1.0001 && p.y >= -1e-4 && p.y <= 1.0001;
        let point = side(&next, i);
        (0..=2 * PIECES).all(|k| inside(point(k as f32 / (2 * PIECES) as f32))).then_some(next)
    })
}

/// Where a point of the photo is when that has been turned clockwise.
fn turned(p: Pt, quarter_turns: u8) -> Pt {
    (0..quarter_turns % 4).fold(p, |p, _| pt(1.0 - p.y, p.x))
}

/// The points along one side of the sheet: 0 is its first corner, 0.5 the middle as it looks
/// in the photo, and 1 the next corner.
fn side(crop: &Crop, i: usize) -> impl Fn(f32) -> Pt {
    let (crop, a, b) = (*crop, crop.quad.0[i], crop.quad.0[(i + 1) % 4]);
    let sheet = Homography::square_to_quad(&crop.quad).inverse();
    move |t| {
        let straight = pt(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        match &sheet {
            Some(sheet) => {
                let at = sheet.apply(straight.x, straight.y);
                crop.at(at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0))
            }
            None => straight,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Quad;

    const SHEET: Quad = Quad([pt(0.2, 0.1), pt(0.8, 0.2), pt(0.7, 0.9), pt(0.1, 0.8)]);

    fn edit(crop: Crop, turns: u8) -> Edit {
        Edit { crop: Some(crop), turns, ..Edit::UNTOUCHED }
    }

    fn near(a: Pt, b: Pt) -> bool {
        (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4
    }

    fn all_near(a: &[Pt], b: &[Pt]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(*a, *b))
    }

    #[test]
    fn there_are_four_corners_and_four_sides() {
        let handles = edit(Crop::straight(SHEET), 0).handles();
        assert!(all_near(&handles[..4], &SHEET.0));
        assert!(all_near(&handles[4..], &[pt(0.5, 0.15), pt(0.75, 0.55), pt(0.4, 0.85), pt(0.15, 0.45)]), "{handles:?}");
    }

    #[test]
    fn the_whole_photo_is_held_by_its_own_corners() {
        assert!(all_near(&Edit::UNTOUCHED.handles()[..4], &Quad::FULL.0));
    }

    #[test]
    fn handles_go_round_with_the_photo() {
        let corner = |turns| edit(Crop::straight(SHEET), turns).handles()[0];
        assert!(near(corner(1), pt(0.9, 0.2)) && near(corner(2), pt(0.8, 0.9)) && near(corner(3), pt(0.1, 0.8)));
    }

    #[test]
    fn a_corner_goes_where_it_is_pulled_and_the_others_stay() {
        for turns in 0..4 {
            let mut edit = edit(Crop::straight(SHEET), turns);
            let before = edit.handles();
            let to = pt(before[1].x + 0.03, before[1].y - 0.02);
            assert!(edit.pull(1, to));
            let after = edit.handles();
            assert!(near(after[1], to), "{turns}: {:?}", after[1]);
            assert!([0, 2, 3].iter().all(|&i| near(after[i], before[i])));
            assert_eq!(edit.turns, turns);
        }
    }

    #[test]
    fn a_side_is_bent_by_its_middle() {
        for turns in 0..4 {
            for (side, amount) in [(4, 0.03), (5, 0.04), (6, -0.02), (7, -0.05)] {
                let mut edit = edit(Crop::straight(SHEET), turns);
                let before = edit.handles();
                // Away from the side at a right angle, as seen on the sheet.
                let there = |edit: &Edit| Homography::square_to_quad(&edit.crop.unwrap().quad);
                let middle = there(&edit).inverse().unwrap().apply(turned(before[side], (4 - turns) % 4).x, turned(before[side], (4 - turns) % 4).y);
                let to = if side % 2 == 0 { pt(middle.x, middle.y + amount) } else { pt(middle.x + amount, middle.y) };
                let to = turned(there(&edit).apply(to.x, to.y), turns);
                assert!(edit.pull(side, to));
                let after = edit.handles();
                assert!((after[side].x - to.x).hypot(after[side].y - to.y) < 0.003, "{turns} {side}: {:?} {to:?}", after[side]);
                assert!((0..8).all(|i| i == side || near(after[i], before[i])), "{turns} {side}");
                // One smooth arch, whatever was there before.
                let bow = edit.crop.unwrap().bow[side - 4];
                assert!(bow.iter().all(|b| b.signum() == amount.signum() && b.abs() < 1.3 * amount.abs()), "{bow:?}");
            }
        }
    }

    #[test]
    fn a_curled_side_is_easily_made_straight() {
        let mut edit = edit(crate::scene::curl(SHEET, 0.03), 0);
        for side in 4..8 {
            let [a, b] = [side - 4, (side - 3) % 4].map(|i| edit.crop.unwrap().quad.0[i]);
            // The hand is never quite steady.
            assert!(edit.pull(side, pt((a.x + b.x) / 2.0 + 0.002, (a.y + b.y) / 2.0 - 0.002)));
        }
        assert_eq!(edit.crop, Some(Crop::straight(SHEET)));
    }

    #[test]
    fn nothing_is_pulled_out_of_the_photo() {
        let mut one = edit(Crop::straight(SHEET), 0);
        assert!(one.pull(0, pt(-0.3, -0.1)));
        assert!(near(one.handles()[0], pt(0.0, 0.0)));
        // Nor is a side bent further than paper bends, or out of the photo.
        let mut two = edit(Crop::straight(SHEET), 0);
        two.pull(5, pt(1.5, 0.55));
        two.pull(7, pt(-0.4, 0.45));
        assert!(two.line().iter().all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)));
        assert!(two.crop.unwrap().bow.iter().flatten().all(|b| b.abs() <= 0.2));
        let mut all = Edit::UNTOUCHED;
        assert!(!all.pull(4, pt(0.5, -0.1)) && all.crop.is_none());
        assert!(all.pull(4, pt(0.5, 0.05)));
    }

    #[test]
    fn an_outline_is_never_turned_inside_out() {
        let mut edit = edit(Crop::straight(SHEET), 0);
        let before = edit;
        for (handle, to) in [(0, pt(0.9, 0.95)), (0, pt(0.7, 0.9)), (1, pt(0.15, 0.45)), (3, pt(0.75, 0.55))] {
            assert!(!edit.pull(handle, to), "{handle}");
            assert_eq!(edit, before);
        }
    }

    #[test]
    fn the_whole_photo_becomes_an_outline_when_it_is_pulled() {
        let mut edit = Edit::UNTOUCHED;
        assert!(edit.pull(2, pt(0.8, 0.7)));
        assert!(all_near(&edit.crop.unwrap().quad.0, &[pt(0., 0.), pt(1., 0.), pt(0.8, 0.7), pt(0., 1.)]));
        assert!(edit.pull(2, pt(1.2, 1.1)));
        assert_eq!(edit.crop, None);
    }

    #[test]
    fn the_line_goes_through_all_handles_of_a_curled_sheet() {
        for turns in 0..4 {
            let edit = edit(crate::scene::curl(SHEET, 0.03), turns);
            let line = edit.line();
            for (i, handle) in edit.handles().iter().enumerate() {
                let gap = line.iter().map(|p| (p.x - handle.x).hypot(p.y - handle.y)).fold(f32::MAX, f32::min);
                assert!(gap < 1e-4, "{turns} {i}: {gap}");
            }
        }
        assert_eq!(edit(Crop::straight(SHEET), 0).line().len(), 4);
    }
}
