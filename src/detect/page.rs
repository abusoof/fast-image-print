//! Recognises pictures that are already just the page: scans, screenshots of documents, and photos
//! taken so close that no edge of the paper shows.

use crate::geometry::{Homography, Quad, pt};
use crate::raster::Raster;

/// Side of the squares a picture is judged by, in pixels of a copy `WORK` pixels long.
const CELL: usize = 20;
const WORK: usize = 800;

/// The border of the picture is evenly white all around. No camera manages that, so whatever lies
/// inside, a frame or a picture, is printed on the page.
pub fn is_scan(photo: &Raster) -> bool {
    let small = photo.shrink_to(WORK);
    let rim = (small.w.min(small.h) / 60).max(1);
    let mut border = Vec::new();
    for y in 0..small.h {
        for x in 0..small.w {
            if x.min(small.w - 1 - x).min(y).min(small.h - 1 - y) < rim {
                border.push(small.get(x, y));
            }
        }
    }
    let usual = usual(&border);
    let even = border.iter().filter(|p| (0..3).all(|c| p[c].abs_diff(usual[c]) <= 7)).count();
    let (low, high) = (usual.iter().min().unwrap(), usual.iter().max().unwrap());
    *low >= 210 && high - low <= 18 && even * 100 >= border.len() * 97
}

/// The picture is covered by one page of text, even if the light falls unevenly on it.
pub fn fills_the_picture(photo: &Raster) -> bool {
    let small = photo.shrink_to(WORK);
    let (w, h) = ((small.w / CELL * CELL) as f32, (small.h / CELL * CELL) as f32);
    let (mut all, mut paper) = (0, 0);
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for (x, y, cell) in cells(&small, [255; 3]) {
        all += 1;
        paper += cell.is_paper as usize;
        if cell.is_text() {
            xs.push(x / w);
            ys.push(y / h);
        }
    }
    // Text all over the picture, not just on a sheet in the middle of it.
    let text = xs.len() * 20 >= all && reach(xs) >= 0.7 && reach(ys) >= 0.38;
    paper * 10 >= all * 6 && text && has_paper_rim(photo)
}

/// There is paper all along the border of the picture.
pub fn has_paper_rim(photo: &Raster) -> bool {
    let small = photo.shrink_to(WORK);
    let (w, h) = ((small.w / CELL * CELL) as f32, (small.h / CELL * CELL) as f32);
    let rim: Vec<bool> = cells(&small, [255; 3]).filter(|(x, y, _)| x.min(w - x).min(*y).min(h - y) < CELL as f32).map(|(_, _, cell)| cell.is_paper).collect();
    rim.len() >= 12 && rim.iter().filter(|p| **p).count() * 10 >= rim.len() * 9
}

/// What lies inside and outside an outline.
pub struct Contents {
    /// The inside is mostly blank paper, whatever the colour of the light.
    pub paper: bool,
    /// There is text all over the inside.
    pub text: bool,
    /// How much of the strip along the inside of each side is such paper, 0 to 1.
    pub rim: [f32; 4],
    /// How much text there is on such paper outside, compared to the inside: on another sheet, or on
    /// the rest of this one.
    pub beyond: f32,
}

impl Contents {
    pub fn of(photo: &Raster, quad: &Quad) -> Contents {
        let small = photo.shrink_to(WORK);
        let c = quad.scaled(small.w as f32, small.h as f32);
        let sheet = Homography::square_to_quad(&c);
        let mut colours: Vec<[u8; 3]> = Vec::with_capacity(64 * 64);
        for i in 0..64 * 64 {
            let p = sheet.apply((i % 64) as f32 / 64.0 + 0.008, (i / 64) as f32 / 64.0 + 0.008);
            colours.push(small.sample(p.x, p.y).map(|v| v as u8));
        }
        colours.sort_unstable_by_key(|p| std::cmp::Reverse(p.iter().map(|&v| v as u32).sum::<u32>()));
        let white = usual(&colours[..colours.len() / 2]);
        let back = sheet.inverse();
        let (mut inside, mut paper, mut rims) = (0, 0, [(0usize, 0usize); 4]);
        let (mut us, mut vs) = (Vec::new(), Vec::new());
        let across = small.w / CELL;
        let mut beyond = vec![false; across * (small.h / CELL)];
        for (i, (x, y, cell)) in cells(&small, white).enumerate() {
            let p = back.as_ref().map_or(pt(0.5, 0.5), |b| b.apply(x, y));
            let depth = p.x.min(1.0 - p.x).min(p.y).min(1.0 - p.y);
            if depth > 0.0 {
                inside += 1;
                paper += cell.is_paper as usize;
                for (rim, near) in rims.iter_mut().zip([p.y, 1.0 - p.x, 1.0 - p.y, p.x]) {
                    if (0.015..0.06).contains(&near) {
                        *rim = (rim.0 + 1, rim.1 + cell.is_paper as usize);
                    }
                }
                if cell.is_text() {
                    us.push(p.x);
                    vs.push(p.y);
                }
            } else if depth < -0.03 {
                // Should the outline be that of a picture on the page, its colours say nothing about
                // the paper around it.
                beyond[i] = cell.is_text() || Cell::read(&small, x as usize - CELL / 2, y as usize - CELL / 2, [255; 3]).is_text();
            }
        }
        // Text comes in blocks. A cable or the edge of a table makes a line.
        let in_block = |i: usize| {
            let (x, y) = (i % across, i / across);
            let near = (y.max(1) - 1..=y + 1).flat_map(|y| (x.max(1) - 1..=x + 1).map(move |x| (x, y)));
            near.filter(|&(x, y)| x < across && beyond.get(y * across + x) == Some(&true)).count() >= 5
        };
        let outside = (0..beyond.len()).filter(|&i| beyond[i] && in_block(i)).count();
        let text = us.len();
        Contents {
            paper: paper * 10 >= inside * 6 && tint(white) < 0.4,
            text: text * 20 >= inside && reach(us) >= 0.68 && reach(vs) >= 0.38,
            rim: rims.map(|(all, paper)| paper as f32 / all.max(1) as f32),
            beyond: if outside < 10 { 0.0 } else { outside as f32 / text.max(1) as f32 },
        }
    }
}

/// How far apart the channels of a colour are, 0 to 1.
fn tint(c: [u8; 3]) -> f32 {
    let (low, high) = (c.iter().min().unwrap(), c.iter().max().unwrap());
    (high - low) as f32 / (*high).max(1) as f32
}

/// The span of the values without the outermost twentieth on either side, which may be anything.
fn reach(mut v: Vec<f32>) -> f32 {
    v.sort_unstable_by(f32::total_cmp);
    let cut = v.len() / 20;
    if v.is_empty() { 0.0 } else { v[v.len() - 1 - cut] - v[cut] }
}

/// The picture cut into squares, each with its middle.
fn cells(picture: &Raster, white: [u8; 3]) -> impl Iterator<Item = (f32, f32, Cell)> {
    let (across, down) = (picture.w / CELL, picture.h / CELL);
    (0..across * down).map(move |i| {
        let (x, y) = (i % across * CELL, i / across * CELL);
        let middle = CELL as f32 / 2.0;
        (x as f32 + middle, y as f32 + middle, Cell::read(picture, x, y, white))
    })
}

/// The middle value of every channel.
fn usual(colours: &[[u8; 3]]) -> [u8; 3] {
    std::array::from_fn(|c| {
        let mut v: Vec<u8> = colours.iter().map(|p| p[c]).collect();
        let middle = v.len() / 2;
        *v.select_nth_unstable(middle).1
    })
}

struct Cell {
    /// Bright, close to the colour of white paper, and smooth between the ink.
    is_paper: bool,
    /// How often paper turns to ink along the rows of the cell, and along its columns.
    strokes: [usize; 2],
}

impl Cell {
    /// Letters have edges in every direction, unlike the grain of wood.
    fn is_text(&self) -> bool {
        let [a, b] = self.strokes;
        self.is_paper && a + b > 2 * CELL && a.min(b) * 3 >= a.max(b)
    }

    fn read(r: &Raster, x0: usize, y0: usize, paper: [u8; 3]) -> Cell {
        // Four times the brightness.
        let level: [u16; CELL * CELL] = std::array::from_fn(|i| {
            let p = r.get(x0 + i % CELL, y0 + i / CELL);
            p[0] as u16 + 2 * p[1] as u16 + p[2] as u16
        });
        // The brightest 40 % are blank paper, also between lines of text.
        let limit = *level.clone().select_nth_unstable(CELL * CELL * 3 / 5).1;
        let (mut n, mut sum, mut squares, mut colour) = (0.0f32, 0.0f32, 0.0f32, [0.0f32; 3]);
        for (i, &l) in level.iter().enumerate().filter(|l| *l.1 >= limit) {
            let p = r.get(x0 + i % CELL, y0 + i / CELL);
            n += 1.0;
            sum += l as f32;
            squares += (l as f32).powi(2);
            (0..3).for_each(|c| colour[c] += p[c] as f32 / paper[c].max(1) as f32);
        }
        let white = sum / n;
        let spread = (squares / n - white * white).max(0.0).sqrt();
        let (low, high) = (colour.iter().copied().fold(f32::MAX, f32::min), colour.iter().copied().fold(0.01, f32::max));
        let is_paper = white > 240.0 && (high - low) / high < 0.25 && spread < 0.035 * white;

        let ink = level.map(|l| (l as f32) < 0.86 * white);
        let mut strokes = [0; 2];
        for a in 0..CELL {
            for b in 1..CELL {
                strokes[0] += (ink[a * CELL + b] != ink[a * CELL + b - 1]) as usize;
                strokes[1] += (ink[b * CELL + a] != ink[(b - 1) * CELL + a]) as usize;
            }
        }
        Cell { is_paper, strokes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Crop, Quad, pt};
    use crate::scene::*;

    const GROUNDS: [Ground; 7] = [Ground::Dark, Ground::Wood, Ground::Light, Ground::White, Ground::Tiles, Ground::Cloth, Ground::Clutter];

    /// A photo taken from so close that the paper reaches past every border.
    fn close_up(paper: Paper, size: (usize, usize)) -> Raster {
        let quad = Quad([pt(-0.12, -0.1), pt(1.1, -0.14), pt(1.12, 1.1), pt(-0.1, 1.15)]);
        Scene { size, outline: Crop::straight(quad), shadow: 0.35, ..Scene::new(paper, Ground::Dark) }.render()
    }

    fn bare(ground: Ground) -> Raster {
        let nowhere = Crop::straight(Quad([pt(5., 5.), pt(6., 5.), pt(6., 6.), pt(5., 6.)]));
        Scene { outline: nowhere, ..Scene::new(Paper::Letter, ground) }.render()
    }

    #[test]
    fn scans_have_an_even_white_border() {
        for paper in [Paper::Letter, Paper::Certificate, Paper::Illustrated] {
            assert!(is_scan(&paper.flat(3)), "{paper:?}");
        }
    }

    #[test]
    fn photos_do_not() {
        for ground in GROUNDS {
            assert!(!is_scan(&Scene::new(Paper::Letter, ground).render()), "sheet on {ground:?}");
            assert!(!is_scan(&bare(ground)), "bare {ground:?}");
        }
        assert!(!is_scan(&close_up(Paper::Letter, (1200, 1600))));
    }

    #[test]
    fn close_ups_fill_the_picture() {
        for size in [(1200, 1600), (1600, 1200), (3000, 4000)] {
            assert!(fills_the_picture(&close_up(Paper::Letter, size)), "{size:?}");
            assert!(fills_the_picture(&close_up(Paper::Illustrated, size)), "{size:?}");
        }
    }

    #[test]
    fn tables_do_not() {
        for ground in GROUNDS {
            assert!(!fills_the_picture(&bare(ground)), "{ground:?}");
        }
    }

    #[test]
    fn tells_a_sheet_from_a_part_of_one() {
        for paper in [Paper::Letter, Paper::Illustrated] {
            for ground in GROUNDS {
                let scene = Scene::new(paper, ground);
                let photo = scene.render();
                let whole = Contents::of(&photo, &scene.outline.quad);
                assert!(whole.paper && whole.text && whole.beyond < 0.05, "{paper:?} on {ground:?}: beyond {}", whole.beyond);
                let sheet = Homography::square_to_quad(&scene.outline.quad);
                let [_, _, br, bl] = scene.outline.quad.0;
                let half = Contents::of(&photo, &Quad([sheet.apply(0., 0.5), sheet.apply(1., 0.5), br, bl]));
                assert!(half.beyond > 0.3, "{paper:?} on {ground:?}: beyond {}", half.beyond);
            }
        }
    }

    #[test]
    fn grain_and_cables_are_not_text() {
        let scene = Scene::new(Paper::Letter, Ground::Light);
        let mut photo = scene.render();
        // Dark streaks right across the table, and a bent cable.
        for y in 0..photo.h {
            for x in 0..photo.w {
                let (u, v) = (x as f32 / photo.w as f32, y as f32 / photo.h as f32);
                let streak = u < 0.24 && y % 9 < 3 && (x / 90 + y / 9) % 3 != 0;
                let cable = u > 0.76 && (u - 0.86 - 0.07 * (v * 9.0).sin()).abs() < 0.004;
                if streak || cable {
                    photo.set(x, y, [90, 80, 70]);
                }
            }
        }
        let contents = Contents::of(&photo, &scene.outline.quad);
        assert!(contents.beyond < 0.05, "beyond {}", contents.beyond);
    }

    #[test]
    fn a_table_is_not_paper() {
        for ground in [Ground::Wood, Ground::Cloth] {
            assert!(!Contents::of(&bare(ground), &Quad::FULL).paper, "{ground:?}");
        }
    }

    #[test]
    fn a_sheet_with_the_table_around_it_does_not() {
        for ground in GROUNDS {
            for paper in [Paper::Letter, Paper::Certificate, Paper::Card, Paper::Illustrated] {
                assert!(!fills_the_picture(&Scene::new(paper, ground).render()), "{paper:?} on {ground:?}");
            }
        }
    }
}
