//! Writes photos of papers, as a telephone would take them, to try the program with:
//! `cargo run --example scenes -- <folder> <how many> [longer side in pixels]`

#[path = "../tests/support/scene.rs"]
mod scene;

use image::ExtendedColorType;
use image::codecs::jpeg::JpegEncoder;
use std::fs::{File, create_dir_all};
use std::io::BufWriter;
use std::path::PathBuf;

fn main() {
    let mut given = std::env::args().skip(1);
    let folder = PathBuf::from(given.next().expect("a folder"));
    let count: u64 = given.next().and_then(|n| n.parse().ok()).expect("how many");
    let side: usize = given.next().map_or(4000, |n| n.parse().expect("a size in pixels"));
    create_dir_all(&folder).unwrap();
    for i in 0..count {
        let mut scene = scene::Scene::random(i);
        let (w, h) = scene.size;
        scene.size = (w * side / w.max(h), h * side / w.max(h));
        let photo = scene.render();
        let file = File::create(folder.join(format!("photo-{:02}.jpg", i + 1))).unwrap();
        let mut writer = JpegEncoder::new_with_quality(BufWriter::new(file), 96);
        writer.encode(&photo.px, photo.w as u32, photo.h as u32, ExtendedColorType::Rgb8).unwrap();
    }
}
