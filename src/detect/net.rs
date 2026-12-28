//! The engine that finds the sheet: DocAligner's corner network (Apache-2.0, see
//! `assets/docaligner`), run by rten.

use crate::geometry::{Homography, Pt, Quad, pt};
use crate::raster::Raster;
use rten::{Model, ModelOptions, OpRegistry, op_types as op};
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;
use std::sync::OnceLock;
use std::thread;

/// Side of the square picture the network looks at.
const SIZE: usize = 256;

/// How many ways there are to show a photo to the network.
pub const WAYS: usize = 4;

/// The sheet's rough corners, and how sure the network is of the least certain one, 0 to 1. The ways
/// of looking are numbered from the most to the least successful.
pub fn guess(photo: &Raster, way: usize) -> Option<(Quad, f32)> {
    // The very border of the photo is hard to make out for the network.
    let to_border = |v: f32| {
        if v < 0.012 {
            0.0
        } else if v > 0.988 {
            1.0
        } else {
            v
        }
    };
    let (quad, sure) = match way {
        0 => look(photo, &framed(0.12), 118),
        1 => look(photo, &turned(photo, 45.0), 118),
        // Laid on a dark table, a sheet that is cut off by the photo gets its missing edges back.
        2 => look(photo, &framed(0.4), 60),
        _ => look(photo, &turned(photo, -20.0), 118),
    };
    let quad = Quad(quad.0.map(|p| pt(to_border(p.x), to_border(p.y))));
    (sure > 0.5 && plausible(photo, &quad)).then_some((quad, sure))
}

/// Whether the network sees the sheet in the same place when it is shown it flattened. It does not
/// where the four corners belong to different things.
pub fn agrees(photo: &Raster, quad: &Quad) -> bool {
    const MARGIN: f32 = 0.4;
    let sheet = Homography::square_to_quad(quad);
    let (a, b) = (-MARGIN, 1.0 + MARGIN);
    let view = Homography::square_to_quad(&Quad([sheet.apply(a, a), sheet.apply(b, a), sheet.apply(b, b), sheet.apply(a, b)]));
    let (again, sure) = look(photo, &view, 118);
    let near = |a: Pt, b: Pt| (a.x - b.x).hypot(a.y - b.y) < 0.02;
    // Seen upright, the corners may come in another order.
    sure > 0.5 && quad.0.iter().all(|&p| again.0.iter().any(|&q| near(p, q)))
}

/// Four corners a sheet could have.
pub(super) fn plausible(photo: &Raster, quad: &Quad) -> bool {
    let (w, h) = (photo.w as f32, photo.h as f32);
    let c = quad.scaled(w, h).0;
    let shortest = (0..4).map(|i| (c[i].x - c[(i + 1) % 4].x).hypot(c[i].y - c[(i + 1) % 4].y)).fold(f32::MAX, f32::min);
    quad.is_convex() && quad.area() > 0.02 && shortest > 0.06 * w.max(h)
}

/// The whole photo with a margin around it. Without one, lines that run into the border, such as the
/// joints of a tiled floor, look like corners, and a sheet cut off by the photo has none.
pub(super) fn framed(margin: f32) -> Homography {
    let (a, b) = (-margin, 1.0 + margin);
    Homography::square_to_quad(&Quad([pt(a, a), pt(b, a), pt(b, b), pt(a, b)]))
}

/// The whole photo turned by some degrees.
pub(super) fn turned(photo: &Raster, degrees: f32) -> Homography {
    let (w, h) = (photo.w as f32, photo.h as f32);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let reach = (w + h) / 2.0 * std::f32::consts::FRAC_1_SQRT_2;
    let corner = |x: f32, y: f32| pt(0.5 + (x * cos - y * sin) * reach / w, 0.5 + (x * sin + y * cos) * reach / h);
    Homography::square_to_quad(&Quad([corner(-1., -1.), corner(1., -1.), corner(1., 1.), corner(-1., 1.)]))
}

/// The corners the network sees in a view of the photo, with its least certain peak. Around the photo
/// everything has the brightness `ground`.
pub(super) fn look(photo: &Raster, view: &Homography, ground: u8) -> (Quad, f32) {
    let picture = seen(photo, view, ground);
    let mut input = NdTensor::<f32, 4>::zeros([1, 3, SIZE, SIZE]);
    let planes = input.data_mut().expect("a new tensor is contiguous");
    for (i, p) in picture.px.as_chunks::<3>().0.iter().enumerate() {
        // The network was trained on blue-green-red pictures.
        for c in 0..3 {
            planes[c * SIZE * SIZE + i] = p[2 - c] as f32 / 255.0;
        }
    }
    let output = aside(|| model().run_one(input.view().into(), None)).expect("the network takes this picture size");
    let maps: NdTensor<f32, 4> = output.try_into().expect("the network answers with heat maps");
    let peaks: [_; 4] = std::array::from_fn(|corner| peak(&maps, corner));
    let quad = Quad(peaks.map(|(x, y, _)| view.apply(x, y)));
    (Quad::ordered(quad.0), peaks.iter().map(|p| p.2).fold(1.0, f32::min))
}

/// The highest point of one corner's heat map, finer than its cells, and its height.
fn peak(maps: &NdTensor<f32, 4>, corner: usize) -> (f32, f32, f32) {
    let [_, _, h, w] = maps.shape();
    let at = |x: usize, y: usize| maps[[0, corner, y, x]];
    let (mut px, mut py) = (0, 0);
    for y in 0..h {
        for x in 0..w {
            if at(x, y) > at(px, py) {
                (px, py) = (x, y);
            }
        }
    }
    let top = at(px, py);
    let (mut sx, mut sy, mut sum) = (0.0, 0.0, 1e-9);
    for y in py.saturating_sub(4)..(py + 5).min(h) {
        for x in px.saturating_sub(4)..(px + 5).min(w) {
            let weight = (at(x, y) - 0.3 * top).max(0.0);
            sx += weight * (x as f32 + 0.5);
            sy += weight * (y as f32 + 0.5);
            sum += weight;
        }
    }
    (sx / sum / w as f32, sy / sum / h as f32, top)
}

/// The photo through `view`; what lies outside it is evenly grey.
fn seen(photo: &Raster, view: &Homography, ground: u8) -> Raster {
    let (w, h) = (photo.w as f32, photo.h as f32);
    // Shrunk first, so that neighbouring samples miss nothing between them.
    let across = |a: (f32, f32), b: (f32, f32)| {
        let (a, b) = (view.apply(a.0, a.1), view.apply(b.0, b.1));
        ((a.x - b.x) * w).hypot((a.y - b.y) * h)
    };
    let span = across((0.2, 0.5), (0.8, 0.5)).min(across((0.5, 0.2), (0.5, 0.8))) / 0.6;
    let scale = 1.2 * SIZE as f32 / span;
    let side = |s: usize| ((s as f32 * scale) as usize).clamp(1, s);
    let small = if scale < 0.8 { photo.shrink(side(photo.w), side(photo.h)) } else { photo.clone() };
    let mut out = Raster::filled(SIZE, SIZE, [ground; 3]);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let p = view.apply((x as f32 + 0.5) / SIZE as f32, (y as f32 + 0.5) / SIZE as f32);
            if (0.0..1.0).contains(&p.x) && (0.0..1.0).contains(&p.y) {
                let colour = small.sample(p.x * small.w as f32, p.y * small.h as f32);
                out.set(x, y, colour.map(|v| (v + 0.5) as u8));
            }
        }
    }
    out
}

/// Loads the model and runs it once on nothing, which starts its threads as well.
pub fn prepare() {
    guess(&Raster::filled(SIZE, SIZE, [128; 3]), 0);
}

fn model() -> &'static Model {
    static MODEL: OnceLock<Model> = OnceLock::new();
    MODEL.get_or_init(|| {
        aside(|| {
            let operations = OpRegistry::with_ops(&[
                &op::Add,
                &op::Clip,
                &op::Concat,
                &op::Conv,
                &op::Div,
                &op::Einsum,
                &op::MaxPool,
                &op::Mul,
                &op::ReduceMean,
                &op::ReduceSum,
                &op::Relu,
                &op::Resize,
                &op::Sigmoid,
                &op::Unsqueeze,
            ]);
            let file = include_bytes!("../../assets/docaligner/lcnet100_h_e_bifpn_256_fp32.onnx");
            ModelOptions::with_ops(operations).load_static_slice(file).expect("the built-in model is intact")
        })
    })
}

/// Runs `work` on a thread of its own. rten waits inside its thread pool, and a rayon worker that
/// waits picks up other jobs: another photo, which may need the very model that is being loaded.
fn aside<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    thread::scope(|s| s.spawn(work).join().expect("the engine does not panic"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Crop;
    use crate::scene::*;

    const GROUNDS: [Ground; 7] = [Ground::Dark, Ground::Wood, Ground::Light, Ground::White, Ground::Tiles, Ground::Cloth, Ground::Clutter];

    fn error(scene: &Scene, way: usize) -> f32 {
        guess(&scene.render(), way).map_or(1.0, |(quad, _)| corner_error(&quad, &scene.outline.quad, scene.size))
    }

    #[test]
    fn the_first_look_finds_a_letter_on_every_ground() {
        for ground in GROUNDS {
            let error = error(&Scene::new(Paper::Letter, ground), 0);
            assert!(error < 0.01, "{ground:?}: {error}");
        }
    }

    #[test]
    fn a_turned_look_finds_sheets_standing_on_a_corner() {
        for roll in [0.7, 0.8, 0.9] {
            let quad = Quad::ordered(pose(Paper::Illustrated, (1600, 1200), [0.3, 0.3, roll], 0.9).0);
            let scene = Scene { outline: Crop::straight(quad), ..Scene::new(Paper::Illustrated, Ground::Wood) };
            let error = error(&scene, 1);
            assert!(error < 0.015, "turned by {roll}: {error}");
        }
    }

    #[test]
    fn sheets_cut_off_by_the_photo_end_at_its_border() {
        let base = Scene::new(Paper::Letter, Ground::Wood);
        let outline = Crop::straight(Quad(base.outline.quad.0.map(|p| pt(p.x, p.y + 0.3))));
        let (quad, _) = guess(&Scene { outline, ..base }.render(), 0).unwrap();
        assert!(quad.0[2].y > 0.98 && quad.0[3].y > 0.98 && quad.0.iter().all(|p| p.y <= 1.0), "{quad:?}");
    }

    #[test]
    fn nobody_sees_a_sheet_on_an_empty_table() {
        let nowhere = Crop::straight(Quad(Quad::FULL.0.map(|p| pt(p.x + 5., p.y + 5.))));
        for ground in [Ground::Dark, Ground::Wood, Ground::Light, Ground::White, Ground::Tiles, Ground::Cloth] {
            let photo = Scene { outline: nowhere, ..Scene::new(Paper::Letter, ground) }.render();
            for way in 0..2 {
                assert!(guess(&photo, way).is_none(), "{ground:?}, way {way}");
            }
        }
    }

    #[test]
    fn a_second_look_confirms_only_real_sheets() {
        for ground in GROUNDS {
            let scene = Scene::new(Paper::Letter, ground);
            let photo = scene.render();
            assert!(agrees(&photo, &scene.outline.quad), "{ground:?}");
            let [tl, tr, br, bl] = scene.outline.quad.0;
            let middle = |a: Pt, b: Pt| pt((a.x + b.x) / 2., (a.y + b.y) / 2.);
            assert!(!agrees(&photo, &Quad([tl, tr, middle(tr, br), middle(tl, bl)])), "half of it on {ground:?}");
        }
    }
}
