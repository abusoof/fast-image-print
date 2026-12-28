//! Corners, perspective and curved sheet edges. Coordinates of a [`Quad`] are
//! fractions of the photo's width and height, so they hold at any resolution.

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

pub const fn pt(x: f32, y: f32) -> Pt {
    Pt { x, y }
}

/// Four corners in reading order: top-left, top-right, bottom-right, bottom-left.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Quad(pub [Pt; 4]);

/// How many evenly spaced points describe the bend of one side.
pub const BOW: usize = 7;

/// A sheet outline: its corners, plus how far each side strays from the straight
/// line between them. `bow` is in sheet units: sides 0 (top) and 2 (bottom) are
/// displacements downwards, 1 (right) and 3 (left) displacements to the right.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Crop {
    pub quad: Quad,
    pub bow: [[f32; BOW]; 4],
}

/// Maps the unit square onto a quad in perspective.
#[derive(Clone, Copy, Debug)]
pub struct Homography(pub [f64; 9]);

impl Quad {
    pub const FULL: Quad = Quad([pt(0., 0.), pt(1., 0.), pt(1., 1.), pt(0., 1.)]);

    /// Puts four corners given in any order into reading order, turning the sheet
    /// as little as possible.
    pub fn ordered(mut corners: [Pt; 4]) -> Quad {
        let cx = corners.iter().map(|p| p.x).sum::<f32>() / 4.0;
        let cy = corners.iter().map(|p| p.y).sum::<f32>() / 4.0;
        corners.sort_by(|a, b| (a.y - cy).atan2(a.x - cx).total_cmp(&(b.y - cy).atan2(b.x - cx)));
        let uprightness = |start: usize| {
            let c = |i: usize| corners[(start + i) % 4];
            (c(1).x - c(0).x) + (c(2).y - c(1).y) - (c(3).x - c(2).x) - (c(0).y - c(3).y)
        };
        let start = (0..4).max_by(|&a, &b| uprightness(a).total_cmp(&uprightness(b))).unwrap();
        Quad(std::array::from_fn(|i| corners[(start + i) % 4]))
    }

    pub fn area(&self) -> f32 {
        let c = &self.0;
        let twice: f32 = (0..4).map(|i| c[i].x * c[(i + 1) % 4].y - c[(i + 1) % 4].x * c[i].y).sum();
        twice.abs() / 2.0
    }

    pub fn is_convex(&self) -> bool {
        let c = &self.0;
        (0..4).all(|i| {
            let (a, b, d) = (c[i], c[(i + 1) % 4], c[(i + 2) % 4]);
            (b.x - a.x) * (d.y - b.y) - (b.y - a.y) * (d.x - b.x) > 1e-9
        })
    }

    pub fn scaled(&self, w: f32, h: f32) -> Quad {
        Quad(self.0.map(|p| pt(p.x * w, p.y * h)))
    }

    /// Every side moved inwards by `amount`, a fraction of the sheet.
    pub fn inset(&self, amount: f32) -> Quad {
        let (h, a, b) = (Homography::square_to_quad(self), amount, 1.0 - amount);
        Quad([h.apply(a, a), h.apply(b, a), h.apply(b, b), h.apply(a, b)])
    }
}

impl Homography {
    pub fn square_to_quad(quad: &Quad) -> Homography {
        let [p0, p1, p2, p3] = quad.0.map(|p| (p.x as f64, p.y as f64));
        let (dx1, dx2, sx) = (p1.0 - p2.0, p3.0 - p2.0, p0.0 - p1.0 + p2.0 - p3.0);
        let (dy1, dy2, sy) = (p1.1 - p2.1, p3.1 - p2.1, p0.1 - p1.1 + p2.1 - p3.1);
        let det = dx1 * dy2 - dx2 * dy1;
        let (g, h) = if det.abs() < 1e-12 { (0.0, 0.0) } else { ((sx * dy2 - dx2 * sy) / det, (dx1 * sy - sx * dy1) / det) };
        Homography([p1.0 - p0.0 + g * p1.0, p3.0 - p0.0 + h * p3.0, p0.0, p1.1 - p0.1 + g * p1.1, p3.1 - p0.1 + h * p3.1, p0.1, g, h, 1.0])
    }

    pub fn apply(&self, u: f32, v: f32) -> Pt {
        let (m, u, v) = (&self.0, u as f64, v as f64);
        let w = m[6] * u + m[7] * v + m[8];
        pt(((m[0] * u + m[1] * v + m[2]) / w) as f32, ((m[3] * u + m[4] * v + m[5]) / w) as f32)
    }

    pub fn inverse(&self) -> Option<Homography> {
        let m = &self.0;
        let minor = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        let adjugate = [
            minor(4, 5, 7, 8),
            -minor(1, 2, 7, 8),
            minor(1, 2, 4, 5),
            -minor(3, 5, 6, 8),
            minor(0, 2, 6, 8),
            -minor(0, 2, 3, 5),
            minor(3, 4, 6, 7),
            -minor(0, 1, 6, 7),
            minor(0, 1, 3, 4),
        ];
        let det = m[0] * adjugate[0] + m[1] * adjugate[3] + m[2] * adjugate[6];
        (det.abs() > 1e-15).then(|| Homography(adjugate.map(|v| v / det)))
    }
}

impl Crop {
    pub const FULL: Crop = Crop::straight(Quad::FULL);

    pub const fn straight(quad: Quad) -> Crop {
        Crop { quad, bow: [[0.; BOW]; 4] }
    }

    /// The same sheet read from another side: turned clockwise by a number of quarter turns.
    pub fn turned(&self, quarter_turns: u8) -> Crop {
        (0..quarter_turns % 4).fold(*self, |crop, _| {
            let ([tl, tr, br, bl], [top, right, bottom, left]) = (crop.quad.0, crop.bow);
            let backwards = |bow: [f32; BOW]| std::array::from_fn(|i| bow[BOW - 1 - i]);
            Crop { quad: Quad([bl, tl, tr, br]), bow: [backwards(left), top.map(|b| -b), backwards(right), bottom.map(|b| -b)] }
        })
    }

    /// Displacement of `side` at `t` in `0..=1` along it, a smooth curve through
    /// the bow points that is zero at both corners.
    pub fn bend(&self, side: usize, t: f32) -> f32 {
        let bow = &self.bow[side];
        let knot = |i: isize| match i {
            -1 => -bow[0],
            i if i == BOW as isize + 2 => -bow[BOW - 1],
            i if (1..=BOW as isize).contains(&i) => bow[i as usize - 1],
            _ => 0.0,
        };
        let s = t.clamp(0.0, 1.0) * (BOW + 1) as f32;
        let i = (s as isize).min(BOW as isize);
        let (f, a, b, c, d) = (s - i as f32, knot(i - 1), knot(i), knot(i + 1), knot(i + 2));
        b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
    }

    /// Where the point `(u, v)` of the flattened sheet lies in the photo.
    pub fn at(&self, u: f32, v: f32) -> Pt {
        let du = (1.0 - u) * self.bend(3, v) + u * self.bend(1, v);
        let dv = (1.0 - v) * self.bend(0, u) + v * self.bend(2, u);
        Homography::square_to_quad(&self.quad).apply(u + du, v + dv)
    }
}

/// Width divided by height of common sheets: the A series, US Letter, bank and ID cards.
const COMMON_SHAPES: [f32; 3] = [std::f32::consts::FRAC_1_SQRT_2, 8.5 / 11.0, 54.0 / 85.6];

/// Width divided by height of the real sheet seen as `quad` in a `w` by `h` photo.
///
/// Follows Zhang and He, "Whiteboard scanning and image enhancement": the
/// vanishing points give the focal length, which gives the shape. The result
/// snaps to a common sheet when it is within 4 % of one.
pub fn true_aspect(quad: &Quad, w: f32, h: f32) -> f32 {
    type V3 = [f64; 3];
    let cross = |a: V3, b: V3| -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] };
    let dot = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let [tl, tr, br, bl] = quad.0.map(|p| [(p.x as f64 - 0.5) * w as f64, (p.y as f64 - 0.5) * h as f64, 1.0]);
    let diagonal = cross(tl, br);
    let k_top = dot(diagonal, bl) / dot(cross(tr, br), bl);
    let k_side = dot(diagonal, tr) / dot(cross(bl, br), tr);
    let top: V3 = std::array::from_fn(|i| k_top * tr[i] - tl[i]);
    let side: V3 = std::array::from_fn(|i| k_side * bl[i] - tl[i]);

    let long = w.max(h) as f64;
    let squared = -(top[0] * side[0] + top[1] * side[1]) / (top[2] * side[2]);
    let focal = if squared.is_finite() && squared > 0.0 { squared.sqrt().clamp(0.55 * long, 2.5 * long) } else { 0.8 * long };
    let length = |n: V3| ((n[0] * n[0] + n[1] * n[1]) / (focal * focal) + n[2] * n[2]).sqrt();
    let aspect = (length(top) / length(side)) as f32;
    if !aspect.is_finite() || aspect <= 0.0 {
        return w / h;
    }
    COMMON_SHAPES.iter().flat_map(|&s| [s, 1.0 / s]).find(|s| (aspect / s).ln().abs() < 0.04).unwrap_or(aspect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Pt, b: Pt, tolerance: f32) {
        assert!((a.x - b.x).hypot(a.y - b.y) < tolerance, "{a:?} is not {b:?}");
    }

    const TILTED: Quad = Quad([pt(0.2, 0.1), pt(0.8, 0.25), pt(0.95, 0.9), pt(0.05, 0.7)]);

    /// Projects a flat `w` by `h` sheet, tilted by the given angles, into a
    /// 4000 x 3000 photo taken with a phone-like focal length.
    fn photograph(w: f32, h: f32, pitch: f32, yaw: f32, roll: f32) -> Quad {
        let (f, dist) = (0.75 * 4000.0, 3.2 * w.max(h));
        let corner = |x: f32, y: f32| {
            let (x, y) = (x * roll.cos() - y * roll.sin(), x * roll.sin() + y * roll.cos());
            let (y, z) = (y * pitch.cos(), y * pitch.sin());
            let (x, z) = (x * yaw.cos() + z * yaw.sin(), z * yaw.cos() - x * yaw.sin());
            let d = dist + z;
            pt((2000.0 + f * x / d) / 4000.0, (1500.0 + f * y / d) / 3000.0)
        };
        let (a, b) = (w / 2.0, h / 2.0);
        Quad([corner(-a, -b), corner(a, -b), corner(a, b), corner(-a, b)])
    }

    #[test]
    fn homography_maps_unit_corners_to_quad() {
        let h = Homography::square_to_quad(&TILTED);
        for (uv, corner) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].into_iter().zip(TILTED.0) {
            close(h.apply(uv.0, uv.1), corner, 1e-5);
        }
    }

    #[test]
    fn homography_keeps_straight_lines_straight() {
        let h = Homography::square_to_quad(&TILTED);
        let (a, m, b) = (h.apply(0.1, 0.2), h.apply(0.5, 0.45), h.apply(0.9, 0.7));
        let cross = (b.x - a.x) * (m.y - a.y) - (b.y - a.y) * (m.x - a.x);
        assert!(cross.abs() < 1e-5, "bent by {cross}");
    }

    #[test]
    fn inverse_homography_undoes_it() {
        let h = Homography::square_to_quad(&TILTED);
        let p = h.apply(0.3, 0.6);
        close(h.inverse().unwrap().apply(p.x, p.y), pt(0.3, 0.6), 1e-4);
    }

    #[test]
    fn ordered_sorts_any_corner_order() {
        let [a, b, c, d] = TILTED.0;
        for shuffled in [[c, a, d, b], [d, c, b, a], [b, d, a, c]] {
            assert_eq!(Quad::ordered(shuffled), TILTED);
        }
    }

    #[test]
    fn area_and_convexity() {
        assert!((Quad::FULL.area() - 1.0).abs() < 1e-6);
        assert!(TILTED.is_convex());
        let dented = Quad([pt(0., 0.), pt(1., 0.), pt(0.2, 0.2), pt(0., 1.)]);
        assert!(!dented.is_convex());
        let crossed = Quad([pt(0., 0.), pt(1., 1.), pt(1., 0.), pt(0., 1.)]);
        assert!(!crossed.is_convex());
    }

    #[test]
    fn inset_moves_every_corner_inwards() {
        let q = Quad::FULL.inset(0.01);
        close(q.0[0], pt(0.01, 0.01), 1e-4);
        close(q.0[2], pt(0.99, 0.99), 1e-4);
        assert!(TILTED.inset(0.02).area() < TILTED.area());
    }

    #[test]
    fn true_aspect_recovers_a4_from_tilted_view() {
        let a4 = 210.0 / 297.0;
        for (pitch, yaw, roll) in [(0., 0., 0.), (0.6, 0., 0.), (0.45, 0.35, 0.2), (-0.7, 0.2, 0.0), (0.3, -0.6, 1.2)] {
            let got = true_aspect(&photograph(210., 297., pitch, yaw, roll), 4000., 3000.);
            assert!((got / a4 - 1.0).abs() < 0.02, "pitch {pitch} yaw {yaw} roll {roll}: {got}");
        }
    }

    #[test]
    fn true_aspect_of_frontal_id_card_is_1_586() {
        let got = true_aspect(&photograph(85.6, 54.0, 0.05, 0.02, 0.0), 4000., 3000.);
        assert!((got - 1.586).abs() < 0.01, "{got}");
    }

    #[test]
    fn true_aspect_leaves_unusual_shapes_alone() {
        let got = true_aspect(&photograph(80., 200., 0.3, 0.1, 0.), 4000., 3000.);
        assert!((got - 0.4).abs() < 0.02, "{got}");
    }

    #[test]
    fn a_turned_crop_shows_the_same_points() {
        let mut crop = Crop::straight(TILTED);
        for (side, bow) in crop.bow.iter_mut().enumerate() {
            for (i, b) in bow.iter_mut().enumerate() {
                *b = 0.01 * (side as f32 - 1.3) + 0.004 * i as f32;
            }
        }
        for turns in 0..8 {
            let turned = crop.turned(turns);
            for (u, v) in [(0.0, 0.0), (0.3, 0.8), (1.0, 0.45), (0.62, 0.0), (0.1, 1.0)] {
                let (mut x, mut y) = (u, v);
                // Where a point of the turned sheet was before each clockwise quarter turn.
                (0..turns % 4).for_each(|_| (x, y) = (y, 1.0 - x));
                close(turned.at(u, v), crop.at(x, y), 1e-4);
            }
        }
    }

    #[test]
    fn straight_crop_map_equals_homography() {
        let (crop, h) = (Crop::straight(TILTED), Homography::square_to_quad(&TILTED));
        for (u, v) in [(0., 0.), (0.25, 0.75), (1., 0.4), (0.5, 0.5)] {
            close(crop.at(u, v), h.apply(u, v), 1e-5);
        }
    }

    #[test]
    fn bowed_crop_map_follows_the_sides() {
        let mut crop = Crop::FULL;
        for (i, b) in crop.bow[0].iter_mut().enumerate() {
            let t = (i + 1) as f32 / (BOW + 1) as f32;
            *b = 0.08 * (std::f32::consts::PI * t).sin();
        }
        close(crop.at(0.0, 0.0), pt(0.0, 0.0), 1e-5);
        close(crop.at(0.5, 0.0), pt(0.5, 0.08), 1e-3);
        close(crop.at(0.31, 0.0), pt(0.31, 0.08 * (std::f32::consts::PI * 0.31).sin()), 2e-3);
        close(crop.at(0.5, 1.0), pt(0.5, 1.0), 1e-5);
        close(crop.at(0.5, 0.5), pt(0.5, 0.54), 1e-3);
    }
}
