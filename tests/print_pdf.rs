//! Prints for real, on the PDF printer that comes with Windows, and reads the result back.

#[path = "support/paper.rs"]
mod paper;
#[path = "support/pdf.rs"]
mod pdf;
#[path = "support/scene.rs"]
mod scene;

use fast_image_print::decode::Source;
use fast_image_print::pipeline::Edit;
use fast_image_print::print::{Job, Photo, PrintError, PrintOptions, Progress, Summary, list, run};
use fast_image_print::raster::Raster;
use paper::{Temporary, quality, shot};
use pdf::{open, page};
use scene::{Ground, Paper, Scene};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const PRINTER: &str = "Microsoft Print to PDF";
const A4: i16 = 9;

fn is_here() -> bool {
    let here = list().iter().any(|p| p.name == PRINTER);
    if !here {
        eprintln!("skipped: {PRINTER} is not installed");
    }
    here
}

fn print(options: &PrintOptions, photos: &[Option<Photo>], to: &Path) -> Result<Summary, PrintError> {
    let job = Job { title: "Fast Image Print".into(), options, count: photos.len(), photo: &|i| photos[i].clone(), output: Some(to.into()) };
    run(&job, &AtomicBool::new(false), &|_: Progress| {})
}

#[test]
fn photos_become_pages_of_a4() {
    if !is_here() {
        return;
    }
    let size = (2400, 1800);
    let letter = Scene { size, shadow: 0.4, ..Scene::new(Paper::Letter, Ground::Wood) };
    let card = Scene { size, ..Scene::new(Paper::Card, Ground::Dark) };
    let gone = Photo { source: Source::File("C:/no such folder/gone.jpg".into()), ..shot(&card) };
    let photos = [Some(shot(&letter)), None, Some(gone), Some(shot(&card))];
    let file = Temporary::new("pages.pdf");
    let options = PrintOptions { printer: PRINTER.into(), paper: Some(A4), ..Default::default() };
    assert_eq!(print(&options, &photos, &file.0), Ok(Summary { pictures: 2, skipped: vec![1, 2] }));

    let document = open(&file.0);
    assert_eq!(document.PageCount().unwrap(), 2);
    let first = document.GetPage(0).unwrap().Size().unwrap();
    // In 96ths of an inch.
    assert!((first.Width - 793.7).abs() < 2.0 && (first.Height - 1122.5).abs() < 2.0, "{first:?}");
    let printed = page(&document, 0, 1000);
    let (white, dark) = quality(&printed, &Paper::Letter.flat(letter.seed));
    assert!(white > 0.98 && dark > 0.95, "{:.1} % of the paper is white, {:.1} % of the ink dark", white * 100.0, dark * 100.0);
    // The card is wide, so it is turned to fill the sheet; its blue head is on the right then.
    let printed = page(&document, 1, 620);
    let [r, g, b] = printed.get(printed.w - 40, printed.h / 2);
    assert!(b > r.saturating_add(40) && b > g, "{r} {g} {b}");
}

#[test]
fn copies_and_greys_come_out_as_asked() {
    if !is_here() {
        return;
    }
    let photo = |red: u8| {
        let raster = Raster::filled(300, 420, [red, 40, 200]);
        Some(Photo { full: (300, 420), source: Source::Memory(Arc::new(raster)), dpi: None, edit: Edit::UNTOUCHED })
    };
    let file = Temporary::new("copies.pdf");
    let options = PrintOptions { printer: PRINTER.into(), paper: Some(A4), copies: 2, colour: false, ..Default::default() };
    print(&options, &[photo(250), photo(0)], &file.0).unwrap();
    let document = open(&file.0);
    assert_eq!(document.PageCount().unwrap(), 4);
    let middle: Vec<[u8; 3]> = (0..4).map(|i| page(&document, i, 200)).map(|p| p.get(p.w / 2, p.h / 2)).collect();
    // 0.299 of red, 0.587 of green, 0.114 of blue.
    let near = |p: [u8; 3], grey: u8| p.iter().all(|v| v.abs_diff(grey) < 4);
    assert!(near(middle[0], 121) && near(middle[1], 46) && near(middle[2], 121) && near(middle[3], 46), "{middle:?}");
}
