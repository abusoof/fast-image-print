//! Photos of paper as the program treats them, and how well the finished pages turned out.
#![allow(dead_code)]

use crate::scene::Scene;
use fast_image_print::decode::Source;
use fast_image_print::detect::detect;
use fast_image_print::pipeline::{Mode, effective};
use fast_image_print::print::Photo;
use fast_image_print::raster::Raster;
use std::path::PathBuf;
use std::sync::Arc;

/// A name for files that are gone when the test is over.
pub struct Temporary(pub PathBuf);

impl Temporary {
    pub fn new(name: &str) -> Temporary {
        let path = std::env::temp_dir().join(format!("fast-image-print-{}-{name}", std::process::id()));
        let it = Temporary(path);
        it.remove();
        it
    }

    fn remove(&self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        self.remove();
    }
}

/// A phone's photo of a paper on a desk, treated the way the program does it by itself.
pub fn shot(scene: &Scene) -> Photo {
    let photo = scene.render();
    let edit = effective(Mode::Auto, None, &detect(&photo));
    Photo { full: (photo.w, photo.h), source: Source::Memory(Arc::new(photo)), dpi: None, edit }
}

/// How much of the paper came out white and of the ink dark. Each place is judged with its
/// surroundings, as the outline may be a few dots off.
pub fn quality(page: &Raster, flat: &Raster) -> (f32, f32) {
    let flat = flat.shrink(page.w, page.h);
    let around = |r: &Raster, x: usize, y: usize| {
        let greens = (y - 4..=y + 4).flat_map(|y| (x - 4..=x + 4).map(move |x| (x, y))).map(|(x, y)| r.get(x, y)[1]);
        greens.fold((255, 0), |(low, high), v| (v.min(low), v.max(high)))
    };
    let (mut paper, mut white, mut ink, mut dark) = (0, 0, 0, 0);
    for y in (5..page.h - 5).step_by(3) {
        for x in (5..page.w - 5).step_by(3) {
            if around(&flat, x, y).0 > 240 {
                paper += 1;
                white += page.get(x, y).iter().all(|&v| v > 235) as usize;
            } else if flat.get(x, y)[1] < 60 {
                ink += 1;
                dark += (around(page, x, y).0 < 110) as usize;
            }
        }
    }
    (white as f32 / paper as f32, dark as f32 / ink as f32)
}
