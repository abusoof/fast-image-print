//! Shows pages of a PDF file side by side in one picture:
//! `cargo run --example pages -- <file.pdf> <picture.png> [width of a page] [pages in a row] [first page]`

#[path = "../tests/support/pdf.rs"]
mod pdf;

use fast_image_print::raster::Raster;
use std::path::Path;

fn main() {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, otherwise: usize| given.get(i).map_or(otherwise, |n| n.parse().expect("a number"));
    let (width, columns, first) = (number(2, 300), number(3, 6), number(4, 1));
    let document = pdf::open(Path::new(&given[0]));
    let count = document.PageCount().unwrap() as usize;
    println!("{count} pages");
    let pages: Vec<Raster> = (first - 1..count).take(columns * 3).map(|i| pdf::page(&document, i as u32, width as u32)).collect();
    let height = pages.iter().map(|p| p.h).max().unwrap_or(1);
    let mut all = Raster::filled((width + 8) * columns, (height + 8) * pages.len().div_ceil(columns), [90; 3]);
    for (i, page) in pages.iter().enumerate() {
        for y in 0..page.h {
            for x in 0..page.w {
                all.set(i % columns * (width + 8) + 4 + x, i / columns * (height + 8) + 4 + y, page.get(x, y));
            }
        }
    }
    image::save_buffer(&given[1], &all.px, all.w as u32, all.h as u32, image::ExtendedColorType::Rgb8).unwrap();
}
