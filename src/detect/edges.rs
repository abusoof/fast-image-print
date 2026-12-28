//! Follows the edge of the paper between four rough corners.
//!
//! Every side is looked at in a band of columns that cross it. Dynamic programming finds the path
//! along the band that keeps to the clearest edge while bending gently: it follows curled and
//! creased sheets, but not a finger, a line of text or a printed frame.

use crate::geometry::{BOW, Crop, Homography, Pt, Quad, pt};
use crate::raster::Raster;

/// Long side of the copy that is measured.
const WORK: usize = 1200;
/// Columns across a side.
const COLUMNS: usize = 96;
/// The most the path may move between two columns, in pixels.
const JUMP: i32 = 4;
/// Price of a slope of 1, per column. A curl is cheap, a jump to a printed frame is not.
const STIFFNESS: f32 = 16.0;
/// A step of this many brightness levels is half as clear as a step can be.
const HALF_CLEAR: f32 = 12.0;
/// Where the photo ends, an edge this many levels high is assumed.
const END: Colour = [18.0; 3];

type Colour = [f32; 3];

#[derive(Clone, Copy, Debug)]
pub struct Outline {
    pub crop: Crop,
    /// How clear the edge is along the weakest side that is not the end of the photo, 0 to 1.
    pub support: f32,
    /// How much of the most broken side has an edge at all, 0 to 1.
    pub steady: f32,
    /// Which sides are not edges of the paper but the end of the photo.
    pub open: [bool; 4],
    /// The largest share of a side behind which the ground goes on just as before it, 0 to 1.
    pub behind: f32,
}

/// Moves a rough outline onto the paper's edges and records how its sides bend.
pub fn follow(photo: &Raster, rough: &Quad) -> Outline {
    let work = photo.shrink_to(WORK);
    let long = work.w.max(work.h) as f32;
    let grown = |quad: Quad| (0..4).fold(quad, |quad, side| Sheet::new(&work, &quad).grown(side).unwrap_or(quad));
    let settled = |quad: Quad| Sheet::new(&work, &quad).outline(0.028 * long, 0.055).crop.quad;
    let near = settled(grown(*rough));
    // Whether a band of colour belongs to the sheet is easier to tell once the sides are in place.
    let more = grown(near);
    let near = if more == near { near } else { settled(more) };
    Sheet::new(&work, &near).outline(0.01 * long, 0.0)
}

fn minus(a: Colour, b: Colour) -> Colour {
    std::array::from_fn(|i| a[i] - b[i])
}

fn mean(colours: impl IntoIterator<Item = Colour>) -> Colour {
    let (mut sum, mut n) = ([0.0; 3], 0.0);
    for c in colours {
        (0..3).for_each(|i| sum[i] += c[i]);
        n += 1.0;
    }
    sum.map(|v| v / f32::max(n, 1.0))
}

/// The usual value of every channel.
fn median(colours: &[Colour]) -> Colour {
    std::array::from_fn(|k| {
        let mut v: Vec<f32> = colours.iter().map(|c| c[k]).collect();
        let middle = v.len() / 2;
        if v.is_empty() { 0.0 } else { *v.select_nth_unstable_by(middle, f32::total_cmp).1 }
    })
}

fn length(c: Colour) -> f32 {
    ((c[0] * c[0] + c[1] * c[1] + c[2] * c[2]) / 3.0).sqrt()
}

/// How clear a colour change is, 0 to 1.
fn clarity(change: Colour) -> f32 {
    let d = length(change);
    d / (d + HALF_CLEAR)
}

/// Sides are numbered top, right, bottom, left. `t` runs along a side, rightwards or downwards;
/// `out` is the distance outside it.
fn on_side(side: usize, t: f32, out: f32) -> (f32, f32) {
    match side {
        0 => (t, -out),
        1 => (1.0 + out, t),
        2 => (t, 1.0 + out),
        _ => (-out, t),
    }
}

/// The reverse of [`on_side`].
fn along(side: usize, p: Pt) -> (f32, f32) {
    match side {
        0 => (p.x, -p.y),
        1 => (p.y, p.x - 1.0),
        2 => (p.x, p.y - 1.0),
        _ => (p.y, -p.x),
    }
}

/// The photo with an assumed outline laid over it.
struct Sheet<'a> {
    photo: &'a Raster,
    quad: Quad,
    map: Homography,
    /// Width and height of the sheet in photo pixels.
    size: [f32; 2],
}

/// The surroundings of one side: colours at whole pixel distances along columns across it.
struct Band {
    /// Where each column crosses the side, and the direction out of the sheet, one pixel long.
    columns: Vec<(Pt, Pt)>,
    /// Pixels between two columns.
    spacing: f32,
    /// Distance of the first cell of a column from the side.
    first: i32,
    cells: usize,
    /// `None` outside the photo.
    colours: Vec<Option<Colour>>,
    /// The edge of the paper there could be at the start of every cell.
    edges: Vec<Edge>,
    /// The paper's colour inside, for every column.
    paper: Vec<Colour>,
}

#[derive(Clone, Copy, Default)]
struct Edge {
    /// How good an edge of the paper this is, 0 to 1.
    good: f32,
    /// Colour change from inside to outside.
    change: Colour,
    /// The photo ends here.
    end: bool,
}

/// One point of the traced edge.
struct Step {
    at: Pt,
    edge: Edge,
    /// Outside looks just like inside.
    same: bool,
}

impl Band {
    fn new(sheet: &Sheet, side: usize, inwards: i32, outwards: i32) -> Band {
        let depth = sheet.depth(side);
        let columns: Vec<(Pt, Pt)> = (0..COLUMNS)
            .map(|i| {
                let t = (i as f32 + 0.5) / COLUMNS as f32;
                let (p, q) = (sheet.at(side, t, 0.0), sheet.at(side, t, 4.0 / depth));
                let d = (q.x - p.x).hypot(q.y - p.y).max(1e-6);
                (p, pt((q.x - p.x) / d, (q.y - p.y) / d))
            })
            .collect();
        let cells = (inwards + outwards) as usize;
        let mut colours = Vec::with_capacity(COLUMNS * cells);
        for &(p, dir) in &columns {
            for cell in 0..cells {
                let out = (cell as i32 - inwards) as f32 + 0.5;
                // Three samples side by side calm the noise.
                let three = [-2.0, 0.0, 2.0].map(|s| sheet.colour(pt(p.x + dir.x * out - dir.y * s, p.y + dir.y * out + dir.x * s)));
                colours.push(if let [Some(a), Some(b), Some(c)] = three { Some(mean([a, b, c])) } else { None });
            }
        }
        let spacing = sheet.size[side % 2] / COLUMNS as f32;
        let mut band = Band { columns, spacing, first: -inwards, cells, colours, edges: Vec::new(), paper: Vec::new() };
        band.paper = band.find_paper(depth);
        band.edges = band.find_edges(&band.paper);
        band
    }

    /// Whether the ground has the same colour on both sides of an edge, whatever is printed on it. The
    /// light may change across the edge as it does before and behind it.
    fn same_behind(&self, column: usize, path: &[i32], depth: i32) -> bool {
        const GAP: i32 = 4;
        let half = depth / 2;
        let ground = |side: i32, from: i32| {
            let near = column.saturating_sub(3)..(column + 4).min(COLUMNS);
            let mut strip: Vec<Colour> =
                near.flat_map(|c| (from..from + half).filter_map(move |d| self.colour(c, path[c] + side * d - (side < 0) as i32))).collect();
            strip.sort_by(|a, b| a.iter().sum::<f32>().total_cmp(&b.iter().sum()));
            let bright = strip.len() * 7 / 10..strip.len() * 9 / 10;
            (bright.len() > 2).then(|| mean(strip[bright].iter().copied()))
        };
        // What the ground would look like right at the edge, seen from one side.
        let at_edge = |side: i32| {
            let (near, far) = (ground(side, GAP)?, ground(side, GAP + half)?);
            let ahead = (GAP as f32 + 0.5 * half as f32) / half as f32;
            Some(std::array::from_fn(|k| near[k] + ((near[k] - far[k]) * ahead).clamp(-12.0, 12.0)))
        };
        matches!((at_edge(-1), at_edge(1)), (Some(a), Some(b)) if length(minus(a, b)) < 9.0)
    }

    fn colour(&self, column: usize, out: i32) -> Option<Colour> {
        let cell = out - self.first;
        if cell < 0 || cell as usize >= self.cells { None } else { self.colours[column * self.cells + cell as usize] }
    }

    /// Mean colour of three cells from `out` on.
    fn strip(&self, column: usize, out: i32) -> Option<Colour> {
        Some(mean([self.colour(column, out)?, self.colour(column, out + 1)?, self.colour(column, out + 2)?]))
    }

    /// The paper's colour near the side for every column, whatever is printed on it.
    fn find_paper(&self, depth: f32) -> Vec<Colour> {
        const BLOCK: usize = 8;
        let blocks: Vec<Colour> = (0..COLUMNS / BLOCK)
            .map(|b| {
                let mut near: Vec<Colour> = Vec::new();
                for column in b * BLOCK..(b + 1) * BLOCK {
                    let mut out = -(0.08 * depth).max(12.0) as i32;
                    while out < -(0.008 * depth).max(3.0) as i32 {
                        near.extend(self.colour(column, out));
                        out += 2;
                    }
                }
                // Ink is darker than paper.
                near.sort_by(|a, b| a.iter().sum::<f32>().total_cmp(&b.iter().sum()));
                mean(near[near.len() * 7 / 10..near.len() * 9 / 10].iter().copied())
            })
            .collect();
        (0..COLUMNS)
            .map(|i| {
                let at = ((i as f32 + 0.5) / BLOCK as f32 - 0.5).clamp(0.0, blocks.len() as f32 - 1.0);
                let (a, b) = (blocks[at as usize], blocks[(at as usize + 1).min(blocks.len() - 1)]);
                std::array::from_fn(|k| a[k] + (b[k] - a[k]) * at.fract())
            })
            .collect()
    }

    /// How surely the paper's colour comes back further out, 0 to 1, for every cell. Columns are judged
    /// together with their neighbours.
    fn find_paper_again(&self, paper: &[Colour]) -> Vec<f32> {
        const SIDEWAYS: usize = 4;
        let mut like = vec![0.0f32; self.colours.len()];
        let mut off: Vec<Option<Colour>> = Vec::with_capacity(COLUMNS);
        for cell in 0..self.cells {
            off.clear();
            off.extend((0..COLUMNS).map(|i| self.colours[i * self.cells + cell].map(|c| minus(c, paper[i]))));
            for i in 0..COLUMNS {
                let near = &off[i.saturating_sub(SIDEWAYS)..(i + SIDEWAYS + 1).min(COLUMNS)];
                if near.iter().all(Option::is_some) {
                    like[i * self.cells + cell] = (-(length(mean(near.iter().flatten().copied())) / 9.0).powi(2)).exp();
                }
            }
        }
        let mut again = vec![0.0; self.colours.len()];
        for (like, again) in like.chunks_exact(self.cells).zip(again.chunks_exact_mut(self.cells)) {
            let mut most = 0.0f32;
            for cell in (2..self.cells.saturating_sub(4)).rev() {
                // A line of paper colour is not paper; it takes four pixels in a row.
                most = most.max(like[cell..cell + 4].iter().copied().fold(1.0, f32::min));
                again[cell - 2] = most;
            }
        }
        again
    }

    /// The colour change across `out`, and the colour just inside it.
    fn change(&self, column: usize, out: i32) -> Option<(Colour, Colour)> {
        let (inside, outside) = (self.strip(column, out - 4)?, self.strip(column, out + 1)?);
        let step = minus(outside, inside);
        // Between two sheets there may be nothing but a fine dark line.
        let middle = mean([self.colour(column, out - 1)?, self.colour(column, out)?]);
        let line: Colour = std::array::from_fn(|k| 0.8 * (middle[k] - inside[k].min(outside[k])).min(0.0));
        Some((if length(line) > length(step) { line } else { step }, inside))
    }

    fn find_edges(&self, paper: &[Colour]) -> Vec<Edge> {
        let again = self.find_paper_again(paper);
        let mut edges = vec![Edge::default(); self.colours.len()];
        for column in 0..COLUMNS {
            // What lies inside an edge of the paper is paper.
            let paperlike = |inside: Colour| 0.4 + 0.6 * (-length(minus(inside, paper[column])) / 30.0).exp();
            let cells = column * self.cells..(column + 1) * self.cells;
            let changes: Vec<Option<(Colour, Colour)>> = (0..self.cells).map(|cell| self.change(column, self.first + cell as i32)).collect();
            let sizes: Vec<f32> = changes.iter().map(|c| c.map_or(0.0, |c| length(c.0))).collect();
            // The top of the edge on whose slope a cell lies.
            let climb = |cell: usize, by: isize| {
                let next = |c: usize| c.checked_add_signed(by).filter(|&n| n < sizes.len() && sizes[n] > sizes[c]);
                sizes[(0..5).fold(cell, |c, _| next(c).unwrap_or(c))]
            };
            for (cell, edge) in edges[cells.clone()].iter_mut().enumerate() {
                let out = self.first + cell as i32;
                if let Some((change, inside)) = changes[cell] {
                    // A strong line with more paper behind it is printed, and so is its blurred rim. A
                    // faint one may be the edge of a sheet that lies on another.
                    let strong = ((climb(cell, -1).max(climb(cell, 1)) - 25.0) / 25.0).clamp(0.0, 1.0);
                    let good = clarity(change) * paperlike(inside) * (1.0 - 0.8 * strong * again[cells.start + cell]);
                    *edge = Edge { good, change, end: false };
                } else if let (Some(inside), None) = (self.strip(column, out - 4), self.colour(column, out)) {
                    *edge = Edge { good: clarity(END) * paperlike(inside), change: END, end: true };
                }
            }
        }
        edges
    }

    fn edge(&self, column: usize, out: i32) -> Edge {
        let cell = out - self.first;
        if cell < 0 || cell as usize >= self.cells { Edge::default() } else { self.edges[column * self.cells + cell as usize] }
    }

    /// The path from the first column to the last that keeps to the best edges and bends gently.
    /// `room` says how far it may go from `middle` at a point of the side, and `worth` what an edge
    /// counts there, given how much of that room it takes.
    fn path(&self, middle: &[i32], room: impl Fn(f32) -> f32, worth: impl Fn(&Edge, f32) -> f32) -> Vec<i32> {
        let rooms: Vec<f32> = (0..COLUMNS).map(|i| room((i as f32 + 0.5) / COLUMNS as f32)).collect();
        let reach = rooms.iter().fold(0.0, |a: f32, b| a.max(*b)).ceil() as i32;
        let wide = (2 * reach + 1) as usize;

        let mut best = vec![f32::MIN; COLUMNS * wide];
        let mut from = vec![0i8; COLUMNS * wide];
        for i in 0..COLUMNS {
            for k in 0..wide {
                let out = k as i32 - reach;
                if out.abs() as f32 > rooms[i] {
                    continue;
                }
                let mut before = (if i == 0 { 0.0 } else { f32::MIN }, 0);
                if i > 0 {
                    for j in -JUMP..=JUMP {
                        // `middle` may itself move between the columns.
                        let q = k as i32 + j;
                        if (0..wide as i32).contains(&q) {
                            let moved = (j + middle[i - 1] - middle[i]).unsigned_abs() as f32;
                            let price = STIFFNESS * ((moved - 0.5).max(0.0) / self.spacing).powi(2);
                            let score = best[(i - 1) * wide + q as usize] - price;
                            if score > before.0 {
                                before = (score, j as i8);
                            }
                        }
                    }
                }
                best[i * wide + k] = before.0 + worth(&self.edge(i, middle[i] + out), out as f32 / rooms[i]);
                from[i * wide + k] = before.1;
            }
        }
        let last = &best[(COLUMNS - 1) * wide..];
        let mut k = (0..wide).max_by(|&a, &b| last[a].total_cmp(&last[b])).unwrap_or(reach as usize);
        let mut path = vec![0; COLUMNS];
        for i in (0..COLUMNS).rev() {
            path[i] = middle[i] + k as i32 - reach;
            k = (k as i32 + from[i * wide + k] as i32) as usize;
        }
        path
    }

    fn step(&self, column: usize, out: i32) -> Step {
        let ((p, dir), d) = (self.columns[column], out as f32);
        Step { at: pt(p.x + dir.x * d, p.y + dir.y * d), edge: self.edge(column, out), same: false }
    }
}

impl<'a> Sheet<'a> {
    fn new(photo: &'a Raster, quad: &Quad) -> Self {
        let c = quad.scaled(photo.w as f32, photo.h as f32);
        let d = |a: usize, b: usize| (c.0[a].x - c.0[b].x).hypot(c.0[a].y - c.0[b].y);
        let size = [(d(0, 1) + d(3, 2)) / 2.0, (d(0, 3) + d(1, 2)) / 2.0].map(|s| s.max(8.0));
        Sheet { photo, quad: *quad, map: Homography::square_to_quad(&c), size }
    }

    /// Size of the sheet in pixels at right angles to `side`.
    fn depth(&self, side: usize) -> f32 {
        self.size[1 - side % 2]
    }

    fn at(&self, side: usize, t: f32, out: f32) -> Pt {
        let (u, v) = on_side(side, t, out);
        self.map.apply(u, v)
    }

    fn colour(&self, p: Pt) -> Option<Colour> {
        let inside = p.x >= 0.0 && p.y >= 0.0 && p.x <= self.photo.w as f32 && p.y <= self.photo.h as f32;
        inside.then(|| self.photo.sample(p.x, p.y))
    }

    /// The edge of the paper along a side, starting and ending within `slack` pixels of it.
    fn trace(&self, side: usize, slack: f32) -> Vec<Step> {
        let depth = self.depth(side);
        let bulge = 0.07 * depth;
        let reach = (slack + bulge).ceil() as i32;
        let band = Band::new(self, side, (reach + 4).max((0.08 * depth) as i32 + 13), reach + (0.07 * depth) as i32 + 8);
        // The rough line is usually right to a few pixels. A fair edge along most of it settles the
        // matter, even if there is a clearer one nearby, such as that of a sheet lying underneath.
        let close = 0.009 * self.photo.w.max(self.photo.h) as f32;
        let near = band.path(&[0; COLUMNS], |_| close, |edge, off| edge.good.min(0.5) - 0.1 * off * off);
        let good = |columns: std::ops::Range<usize>| {
            let n = columns.len();
            columns.filter(|&i| band.edge(i, near[i]).good > 0.3).count() * 4 >= n * 3
        };
        let path = if good(0..COLUMNS) && good(0..COLUMNS / 5) && good(COLUMNS * 4 / 5..COLUMNS) {
            band.path(&near, |_| 3.0, |edge, _| edge.good)
        } else {
            // Even now a place far from the rough line needs a clearer edge than one close to it.
            let room = |t: f32| slack + bulge * 4.0 * t * (1.0 - t);
            let doubt = |off: f32| 0.2 * (1.0 - (-(off * (slack + bulge) / close).powi(2)).exp()) + 0.1 * off * off;
            band.path(&[0; COLUMNS], room, |edge, off| edge.good - doubt(off))
        };
        let strip = ((0.03 * depth) as i32).max(10);
        (0..COLUMNS).map(|column| Step { same: band.same_behind(column, &path, strip), ..band.step(column, path[column]) }).collect()
    }

    /// The outline whose corners lie within `slack` pixels, or that part of the sheet, of this one.
    fn outline(&self, slack: f32, part: f32) -> Outline {
        let sides: [Vec<Step>; 4] = std::array::from_fn(|side| {
            let depth = self.depth(side);
            self.trace(side, slack.max(part * depth).min(0.1 * depth))
        });
        let none = Outline { crop: Crop::straight(self.quad), support: 0.0, steady: 0.0, open: [false; 4], behind: 0.0 };

        // The new corners are where neighbouring sides, drawn on as straight lines, cross.
        let Some(lines) = self.lines(&sides) else { return none };
        let corner = |a: usize, b: usize, start: Pt| {
            let mut p = start;
            for _ in 0..4 {
                for side in [a, b] {
                    let out = line_at(&lines[side], along(side, p).0, 0.1);
                    match side {
                        0 => p.y = -out,
                        1 => p.x = 1.0 + out,
                        2 => p.y = 1.0 + out,
                        _ => p.x = -out,
                    }
                }
            }
            self.map.apply(p.x, p.y)
        };
        let corners = [corner(3, 0, pt(0., 0.)), corner(0, 1, pt(1., 0.)), corner(1, 2, pt(1., 1.)), corner(2, 3, pt(0., 1.))];
        let quad = Quad(corners.map(|p| pt(p.x / self.photo.w as f32, p.y / self.photo.h as f32)));
        if !quad.is_convex() || corners.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return none;
        }

        let mut crop = Crop::straight(quad);
        let sheet = Sheet::new(self.photo, &quad);
        let Some(lines) = sheet.lines(&sides) else { return none };
        for (side, line) in lines.iter().enumerate() {
            let bend: [f32; BOW] = std::array::from_fn(|i| line_at(line, (i + 1) as f32 / (BOW + 1) as f32, 0.08));
            // Less than this is the grain of the measurement, not a bend.
            let most = bend.iter().fold(0.0, |m: f32, b| m.max(b.abs())) * sheet.depth(side);
            if most > 1.5 + 0.0012 * sheet.size[side % 2] {
                // Stored as rightwards and downwards, not outwards.
                crop.bow[side] = if side == 0 || side == 3 { bend.map(|b| -b) } else { bend };
            }
        }
        let open = std::array::from_fn(|side: usize| sides[side].iter().filter(|s| s.edge.end).count() * 2 > COLUMNS);
        let edges = || sides.iter().zip(open).filter(|s| !s.1).map(|s| s.0);
        let weakest = |of: fn(&[Step]) -> f32| edges().map(|s| of(s)).reduce(f32::min).unwrap_or(0.0);
        let same = |steps: &Vec<Step>| steps.iter().filter(|s| s.same && !s.edge.end).count() as f32 / COLUMNS as f32;
        let behind = sides.iter().map(same).fold(0.0, f32::max);
        Outline { crop, support: weakest(support), steady: weakest(steady), open, behind }
    }

    /// Traced sides as `(position along the side, distance outside it, weight)`.
    fn lines(&self, sides: &[Vec<Step>; 4]) -> Option<[Vec<(f32, f32, f32)>; 4]> {
        let back = self.map.inverse()?;
        Some(std::array::from_fn(|side| {
            sides[side]
                .iter()
                .map(|s| {
                    let (t, out) = along(side, back.apply(s.at.x, s.at.y));
                    (t, out, clarity(s.edge.change).powi(2) + 1e-4)
                })
                .collect()
        }))
    }

    /// The outline with one side moved to where the sheet really ends, if a band of colour runs along
    /// that side and one or both corners were put below it. The edge of a neighbouring side then goes
    /// on past the corner, up to a point where a new line starts.
    fn grown(&self, side: usize) -> Option<Quad> {
        const STEPS: usize = 60;
        const REACH: f32 = 0.3;
        let beyond = |i: usize| REACH * i as f32 / STEPS as f32;
        let across = |p: Pt, q: Pt| {
            let d = (q.x - p.x).hypot(q.y - p.y).max(1e-6);
            let dir = pt((q.x - p.x) / d, (q.y - p.y) / d);
            let strip = |from: f32| -> Option<Colour> {
                let mut sum = [0.0; 3];
                for i in 0..3 {
                    let c = self.colour(pt(p.x + dir.x * (from + i as f32), p.y + dir.y * (from + i as f32)))?;
                    (0..3).for_each(|k| sum[k] += c[k] / 3.0);
                }
                Some(sum)
            };
            match (strip(-3.5), strip(1.5)) {
                (Some(inside), Some(outside)) => minus(outside, inside),
                _ => [0.0; 3],
            }
        };
        // The line of a neighbouring side beyond the corner at `t`. The corner is rough, so it is
        // looked for a little to either side.
        let width = self.size[side % 2];
        let neighbour = |t: f32| -> Vec<Colour> {
            let line = |shift: f32| -> Vec<Colour> {
                (0..=STEPS)
                    .map(|i| {
                        let sideways = if t > 0.5 { 4.0 } else { -4.0 } / width;
                        across(self.at(side, t + shift, beyond(i)), self.at(side, t + shift + sideways, beyond(i)))
                    })
                    .collect()
            };
            let clear = |l: &Vec<Colour>| clarity(mean(l[2..16].iter().copied()));
            (-4..=4).map(|s| line(s as f32 * 0.003)).max_by(|a, b| clear(a).total_cmp(&clear(b))).unwrap()
        };
        // The places where such a line ends. Zero: the corner may also be right as it is.
        let ends = |t: f32| -> Vec<usize> {
            let line = neighbour(t);
            let clear = |a: usize, b: usize| clarity(mean(line[a.min(STEPS)..b.min(STEPS + 1)].iter().copied()));
            let goes_on = (5..STEPS - 6).take_while(|&i| clear(1, i) > 0.45 && clear(i.saturating_sub(5), i) > 0.3);
            std::iter::once(0).chain(goes_on.filter(|&i| clear(i + 2, i + 7) < 0.6 * clear(1, i))).collect()
        };
        let (starts, stops) = (ends(0.0), ends(1.0));
        let mut tries: Vec<(usize, usize)> = Vec::new();
        for (a, b) in starts.iter().flat_map(|&a| stops.iter().map(move |&b| (a, b))) {
            if a == 0 && b == 0 {
                continue;
            }
            if a == 0 || b == 0 {
                tries.push((a, b));
            }
            // A band has one height, so two wrong corners are wrong by about the same amount. One of
            // the neighbouring edges may get lost on the way, where the ground has the band's colour.
            for known in [a, b].into_iter().filter(|&known| known > 0) {
                for other in known.saturating_sub(8).max(1)..=(known + 8).min(STEPS) {
                    tries.push(if known == a { (a, other) } else { (other, b) });
                }
            }
        }
        tries.sort_unstable();
        tries.dedup();
        let mut best: Option<(f32, usize, usize)> = None;
        for (a, b) in tries {
            let clear = clarity(mean((0..48).map(|c| {
                let t = (c as f32 + 2.0) / 52.0;
                let out = beyond(a) + (beyond(b) - beyond(a)) * t;
                across(self.at(side, t, out), self.at(side, t, out + 4.0 / self.depth(side)))
            })));
            if clear > 0.45 && best.is_none_or(|best| clear > best.0) {
                best = Some((clear, a, b));
            }
        }
        let (_, a, b) = best?;
        let (a, b) = (beyond(a), beyond(b));
        self.looks_printed(side, a, b).then(|| {
            let corner = |t: f32, out: f32| {
                let p = self.at(side, t, out);
                pt(p.x / self.photo.w as f32, p.y / self.photo.h as f32)
            };
            let (start, stop, mut quad) = (corner(0.0, a), corner(1.0, b), self.quad);
            let (i, j) = [(0, 1), (1, 2), (3, 2), (0, 3)][side];
            (quad.0[i], quad.0[j]) = (start, stop);
            quad
        })
    }

    /// The strip beyond a side, `a` sheet heights wide at its start and `b` at its end, looks printed:
    /// mostly one colour, but neither that of the ground next to it nor that of the sheet. A checked
    /// cloth has edges everywhere, but alternates; and a sheet lying underneath is paper as well.
    fn looks_printed(&self, side: usize, a: f32, b: f32) -> bool {
        let patch = |from: f32, to: f32| -> Vec<Colour> {
            (0..72)
                .filter_map(|i| {
                    let t = from + (to - from) * (i % 12) as f32 / 11.0;
                    let out = a + (b - a) * t.clamp(0.0, 1.0);
                    if out < 0.02 { None } else { self.colour(self.at(side, t, out * (0.1 + 0.16 * (i / 12) as f32))) }
                })
                .collect()
        };
        let even = |c: &Vec<Colour>| {
            let usual = median(c);
            c.iter().filter(|c| length(minus(**c, usual)) < 20.0).count() as f32 / c.len().max(1) as f32
        };
        let quarters: Vec<Vec<Colour>> = (0..4).map(|i| patch(0.04 + 0.23 * i as f32, 0.27 + 0.23 * i as f32)).filter(|q| q.len() > 20).collect();
        let (Some(first), Some(last)) = (quarters.first(), quarters.last()) else { return false };
        let ground = [(patch(-0.2, -0.03), first), (patch(1.03, 1.2), last)];
        // Where only one corner is wrong, the band still runs through the sheet near the other one.
        let (from, to) = (if a > 0.0 { 0.05 } else { 0.65 }, if b > 0.0 { 0.95 } else { 0.35 });
        let sheet: Vec<Colour> = (0..48)
            .filter_map(|i| {
                let t = from + (to - from) * (i % 16) as f32 / 15.0;
                self.colour(self.at(side, t, -0.05 - 0.02 * (i / 16) as f32))
            })
            .collect();
        let differ = |a: &[Colour], b: &[Colour]| clarity(minus(median(a), median(b))) > 0.5;
        quarters.iter().map(even).sum::<f32>() / quarters.len() as f32 > 0.65
            && ground.iter().filter(|g| g.0.len() > 20).all(|(g, strip)| differ(strip, g))
            && differ(&quarters.concat(), &sheet)
    }
}

/// How clearly an edge runs along a side, 0 to 1. Texture changes from column to column and cancels
/// out over a stretch; the edge of a sheet does not. The worst stretches, a finger say, are left out.
fn support(steps: &[Step]) -> f32 {
    let mut clear: Vec<f32> = steps.windows(9).map(|w| clarity(mean(w.iter().map(|s| s.edge.change)))).collect();
    clear.sort_by(|a, b| b.total_cmp(a));
    let kept = clear.len() * 85 / 100;
    clear[..kept].iter().sum::<f32>() / kept as f32
}

/// The share of a side that has an edge. A sheet has one everywhere, a block of text only at its lines.
fn steady(steps: &[Step]) -> f32 {
    steps.iter().filter(|s| clarity(s.edge.change) > 0.3).count() as f32 / steps.len() as f32
}

/// Height at `at` of the straight line through the samples `(position, height, weight)` near it.
fn line_at(samples: &[(f32, f32, f32)], at: f32, reach: f32) -> f32 {
    let centre = at.clamp(reach, 1.0 - reach);
    let (mut w, mut wt, mut wy, mut wtt, mut wty) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for &(t, y, weight) in samples {
        let near = weight * (1.0 - (t - centre).abs() / (reach * 1.05)).max(0.0);
        let (t, y, near) = ((t - centre) as f64, y as f64, near as f64);
        w += near;
        wt += near * t;
        wy += near * y;
        wtt += near * t * t;
        wty += near * t * y;
    }
    let spread = w * wtt - wt * wt;
    if w <= 0.0 || spread <= 1e-12 * w * w {
        return if w > 0.0 { (wy / w) as f32 } else { 0.0 };
    }
    let slope = (w * wty - wt * wy) / spread;
    ((wy - slope * wt) / w + slope * (at - centre) as f64) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Homography, pt};
    use crate::scene::*;

    /// The true corners, each moved by up to `amount` of the photo.
    fn shaken(quad: &Quad, amount: f32, seed: u64) -> Quad {
        let mut dice = Dice::new(seed);
        Quad(quad.0.map(|p| pt(p.x + dice.range(-amount, amount), p.y + dice.range(-amount, amount))))
    }

    #[track_caller]
    fn follows(scene: &Scene, rough: &Quad, limit: f32) {
        let found = follow(&scene.render(), rough);
        let error = outline_error(&found.crop, &scene.outline, scene.size);
        assert!(error < limit && found.support > 0.35, "{:?} on {:?}: off by {:.2} %, support {:.2}", scene.paper, scene.ground, error * 100., found.support);
    }

    #[test]
    fn snaps_rough_corners_to_the_paper() {
        for ground in [Ground::Dark, Ground::Wood, Ground::Light, Ground::White, Ground::Tiles, Ground::Cloth, Ground::Clutter] {
            for seed in 0..4 {
                let scene = Scene { seed, ..Scene::new(Paper::Letter, ground) };
                follows(&scene, &shaken(&scene.outline.quad, 0.006, seed), 0.003);
            }
        }
    }

    #[test]
    fn straight_paper_stays_straight() {
        let scene = Scene::new(Paper::Letter, Ground::Wood);
        let found = follow(&scene.render(), &shaken(&scene.outline.quad, 0.004, 9));
        assert_eq!(found.crop.bow, [[0.0; crate::geometry::BOW]; 4]);
    }

    #[test]
    fn follows_bent_sides() {
        for (ground, amount) in [(Ground::Dark, 0.03), (Ground::Wood, -0.03), (Ground::Light, 0.025), (Ground::White, 0.02)] {
            let base = Scene::new(Paper::Letter, ground);
            let scene = Scene { outline: curl(base.outline.quad, amount), ..base };
            follows(&scene, &shaken(&scene.outline.quad, 0.004, 1), 0.005);
        }
    }

    #[test]
    fn a_printed_frame_does_not_attract_the_outline() {
        // The frame of the certificate starts 45 pixels inside its 1050 by 1485 page.
        let (a, b) = (45. / 1050., 45. / 1485.);
        for ground in [Ground::Dark, Ground::Light, Ground::White, Ground::Wood, Ground::Cloth] {
            for curve in [0.0, -0.02] {
                let base = Scene::new(Paper::Certificate, ground);
                let scene = Scene { outline: curl(base.outline.quad, curve), ..base };
                let [tl, tr, br, bl] = scene.outline.quad.0;
                let sheet = Homography::square_to_quad(&scene.outline.quad);
                let on_frame = [sheet.apply(a, b), sheet.apply(1. - a, b), sheet.apply(1. - a, 1. - b), sheet.apply(a, 1. - b)];
                follows(&scene, &shaken(&scene.outline.quad, 0.004, 3), 0.004);
                follows(&scene, &Quad([tl, tr, on_frame[2], on_frame[3]]), 0.004);
                follows(&scene, &Quad([tl, on_frame[1], on_frame[2], bl]), 0.004);
                follows(&scene, &Quad([tl, tr, on_frame[2], bl]), 0.004);
                follows(&scene, &Quad([tl, tr, br, on_frame[3]]), 0.004);
            }
        }
    }

    #[test]
    fn grows_past_a_coloured_header() {
        for ground in [Ground::Dark, Ground::Light, Ground::White, Ground::Wood, Ground::Clutter] {
            let scene = Scene::new(Paper::Card, ground);
            // The header fills the top 14 % of the card. Either or both corners may be put below it.
            let [tl, tr, br, bl] = scene.outline.quad.0;
            let sheet = Homography::square_to_quad(&scene.outline.quad);
            let (low_left, low_right) = (sheet.apply(0., 0.14), sheet.apply(1., 0.14));
            follows(&scene, &Quad([low_left, low_right, br, bl]), 0.004);
            follows(&scene, &Quad([low_left, tr, br, bl]), 0.004);
            follows(&scene, &Quad([tl, low_right, br, bl]), 0.004);
        }
    }

    #[test]
    fn the_border_of_the_photo_is_not_a_sheet() {
        let photo = Raster::filled(800, 600, [128; 3]);
        assert_eq!(follow(&photo, &Quad::FULL).open, [true; 4]);
        let scene = Scene::new(Paper::Letter, Ground::Wood);
        assert_eq!(follow(&scene.render(), &scene.outline.quad).open, [false; 4]);
    }

    #[test]
    fn a_finger_does_not_dent_the_outline() {
        let scene = Scene { finger: true, ..Scene::new(Paper::Letter, Ground::Wood) };
        follows(&scene, &shaken(&scene.outline.quad, 0.004, 5), 0.004);
    }

    #[test]
    fn stays_on_the_top_sheet_of_a_stack() {
        for ground in [Ground::Light, Ground::Wood, Ground::Dark] {
            let top = Scene::new(Paper::Letter, ground);
            // Another sheet sticks out from under it, a little turned.
            let sheet = Homography::square_to_quad(&top.outline.quad);
            let under = Quad([sheet.apply(0.02, 0.03), sheet.apply(1.045, -0.02), sheet.apply(1.03, 1.03), sheet.apply(-0.01, 1.045)]);
            let photo = Scene { under: Some(under), ..top.clone() }.render();
            for seed in 0..3 {
                let found = follow(&photo, &shaken(&top.outline.quad, 0.003, seed));
                let error = outline_error(&found.crop, &top.outline, top.size);
                assert!(error < 0.005, "on {ground:?}: off by {:.2} %, support {:.2}", error * 100., found.support);
            }
        }
    }

    #[test]
    fn the_end_of_the_photo_counts_as_an_edge() {
        let base = Scene::new(Paper::Letter, Ground::Dark);
        let outline = Crop::straight(Quad(base.outline.quad.0.map(|p| pt(p.x, p.y + 0.16))));
        let scene = Scene { outline, ..base };
        let [tl, tr, br, bl] = scene.outline.quad.0;
        let cut = |a: crate::geometry::Pt, b: crate::geometry::Pt| pt(a.x + (b.x - a.x) * (1. - a.y) / (b.y - a.y), 1.0);
        let visible = Quad([tl, tr, cut(tr, br), cut(tl, bl)]);
        let found = follow(&scene.render(), &visible);
        let error = outline_error(&found.crop, &Crop::straight(visible), scene.size);
        assert!(error < 0.004 && found.support > 0.35, "off by {error}, support {}", found.support);
    }

    #[test]
    fn lines_across_bare_ground_have_no_support() {
        let nowhere = Crop::straight(Quad([pt(5., 5.), pt(6., 5.), pt(6., 6.), pt(5., 6.)]));
        for ground in [Ground::Dark, Ground::Light, Ground::White, Ground::Wood, Ground::Clutter] {
            let photo = Scene { outline: nowhere, ..Scene::new(Paper::Letter, ground) }.render();
            for seed in 0..6 {
                let quad = shaken(&Quad([pt(0.25, 0.2), pt(0.75, 0.2), pt(0.75, 0.8), pt(0.25, 0.8)]), 0.1, seed);
                let found = follow(&photo, &quad);
                assert!(found.support < 0.3, "{ground:?} {seed}: support {}", found.support);
            }
        }
    }
}
