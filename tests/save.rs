//! Saves finished photos as files and reads them back.

#[path = "support/paper.rs"]
mod paper;
#[path = "support/pdf.rs"]
mod pdf;
#[path = "support/scene.rs"]
mod scene;

use fast_image_print::decode::{Source, decode};
use fast_image_print::layout::Orient;
use fast_image_print::pipeline::Edit;
use fast_image_print::print::{Job, Photo, PrintError, PrintOptions, Progress, Summary, save_pdf, save_pictures, spare};
use fast_image_print::raster::Raster;
use paper::{Temporary, quality, shot};
use pdf::{open, page};
use scene::{Ground, Paper, Scene};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const A4: (f32, f32) = (210.0, 297.0);

type Photos = [Option<Photo>];

fn job<'a>(options: &'a PrintOptions, photos: &'a Photos, photo: &'a (dyn Fn(usize) -> Option<Photo> + Sync)) -> Job<'a> {
    Job { title: "صور: Photos (2)".into(), options, count: photos.len(), photo, output: None }
}

fn to_pdf(options: &PrintOptions, photos: &Photos, to: &Path) -> Result<Summary, PrintError> {
    save_pdf(&job(options, photos, &|i| photos[i].clone()), A4, to, &AtomicBool::new(false), &|_| {})
}

fn to_pictures(photos: &Photos, to: &Path) -> Result<Summary, PrintError> {
    save_pictures(&job(&PrintOptions::default(), photos, &|i| photos[i].clone()), to, &AtomicBool::new(false), &|_| {})
}

/// A plain picture, darker at the top than at the bottom.
fn plain(w: usize, h: usize, colour: [u8; 3]) -> Option<Photo> {
    let mut raster = Raster::filled(w, h, colour);
    (0..h / 4).for_each(|y| (0..w).for_each(|x| raster.set(x, y, colour.map(|c| c / 3))));
    Some(Photo { full: (w, h), source: Source::Memory(Arc::new(raster)), dpi: None, edit: Edit::UNTOUCHED })
}

fn gone() -> Option<Photo> {
    Some(Photo { source: Source::File("C:/no such folder/gone.jpg".into()), ..plain(30, 40, [9; 3])? })
}

/// The names of the files in a folder, in order.
fn inside(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn near(at: [u8; 3], want: [u8; 3]) -> bool {
    (0..3).all(|c| at[c].abs_diff(want[c]) < 12)
}

#[test]
fn a_pdf_holds_the_pages_that_would_be_printed() {
    let size = (2400, 1800);
    let letter = Scene { size, shadow: 0.4, ..Scene::new(Paper::Letter, Ground::Wood) };
    let card = Scene { size, ..Scene::new(Paper::Card, Ground::Dark) };
    let photos = [Some(shot(&letter)), None, gone(), Some(shot(&card))];
    let file = Temporary::new("saved.pdf");
    assert_eq!(to_pdf(&PrintOptions::default(), &photos, &file.0), Ok(Summary { pictures: 2, skipped: vec![1, 2] }));

    let document = open(&file.0);
    assert_eq!(document.PageCount().unwrap(), 2);
    // In 96ths of an inch.
    let size = |i: u32| document.GetPage(i).unwrap().Size().map(|s| (s.Width.round(), s.Height.round())).unwrap();
    assert_eq!(size(0), (794.0, 1123.0));
    let (white, dark) = quality(&page(&document, 0, 1000), &Paper::Letter.flat(letter.seed));
    assert!(white > 0.98 && dark > 0.95, "{:.1} % of the paper is white, {:.1} % of the ink dark", white * 100.0, dark * 100.0);
    // The card is wide. On paper it is turned; on the screen nobody wants to turn the head for it.
    assert_eq!(size(1), (1123.0, 794.0));
    let shown = page(&document, 1, 900);
    let [r, g, b] = shown.get(shown.w / 2, 60);
    assert!(b > r.saturating_add(40) && b > g, "{r} {g} {b}");
}

#[test]
fn a_pdf_follows_the_print_options() {
    let photos = [plain(300, 400, [250, 40, 40]), plain(300, 400, [40, 40, 250]), plain(300, 400, [40, 200, 40])];
    let options = PrintOptions { per_sheet: 2, margin: 20.0, copies: 5, orient: Orient::Landscape, ..Default::default() };
    let file = Temporary::new("options.pdf");
    to_pdf(&options, &photos, &file.0).unwrap();
    let document = open(&file.0);
    // Copies are a matter of the printer.
    assert_eq!(document.PageCount().unwrap(), 2);
    let sheet = page(&document, 0, 1123);
    assert_eq!((sheet.w, sheet.h), (1123, 794));
    // Two upright pictures side by side within the margin of 20 mm, which is 76 dots.
    assert!(near(sheet.get(40, 400), [255; 3]) && near(sheet.get(560, 40), [255; 3]));
    assert!(near(sheet.get(330, 500), [250, 40, 40]) && near(sheet.get(800, 500), [40, 40, 250]), "{:?} {:?}", sheet.get(330, 500), sheet.get(800, 500));
    assert!(near(sheet.get(330, 120), [83, 13, 13]), "{:?}", sheet.get(330, 120));

    let grey = Temporary::new("grey.pdf");
    to_pdf(&PrintOptions { colour: false, ..Default::default() }, &photos[..1], &grey.0).unwrap();
    let [r, g, b] = page(&open(&grey.0), 0, 400).get(200, 400);
    assert!(r == g && g == b && r.abs_diff(103) < 6, "{r} {g} {b}");
}

#[test]
fn a_cancelled_pdf_leaves_the_old_one_alone() {
    let folder = Temporary::new("cancelled");
    std::fs::create_dir_all(&folder.0).unwrap();
    let file = folder.0.join("letter.pdf");
    std::fs::write(&file, "what was there before").unwrap();
    let photos: Vec<Option<Photo>> = (0..30).map(|i| plain(300, 400, [i * 8; 3])).collect();
    let options = PrintOptions::default();
    let cancel = AtomicBool::new(false);
    let stop = |p: Progress| cancel.store(p.done >= 3, Ordering::Relaxed);
    let result = save_pdf(&job(&options, &photos, &|i| photos[i].clone()), A4, &file, &cancel, &stop);
    assert_eq!(result, Err(PrintError::Cancelled));
    assert_eq!((inside(&folder.0), std::fs::read(&file).unwrap()), (vec!["letter.pdf".into()], b"what was there before".to_vec()));
    // The same if there is nothing to put into it.
    assert_eq!(to_pdf(&options, &[None, gone()], &file), Err(PrintError::NothingToPrint));
    assert_eq!((inside(&folder.0), std::fs::read(&file).unwrap().len()), (vec!["letter.pdf".into()], 21));
    // A complete one takes its place.
    to_pdf(&options, &photos[..2], &file).unwrap();
    assert_eq!((inside(&folder.0), open(&file).PageCount().unwrap()), (vec!["letter.pdf".into()], 2));
    // The reason is told when the file cannot be written.
    let result = to_pdf(&options, &photos[..2], &folder.0.join("no such folder").join("a.pdf"));
    assert!(matches!(&result, Err(PrintError::Printer(reason)) if !reason.is_empty() && !reason.contains("os error")), "{result:?}");
}

#[test]
fn pictures_are_saved_one_by_one_in_their_order() {
    let folder = Temporary::new("pictures");
    std::fs::create_dir_all(&folder.0).unwrap();
    let letter = Scene { size: (2400, 1800), ..Scene::new(Paper::Letter, Ground::Wood) };
    let mut photos: Vec<Option<Photo>> = (0..11).map(|i| plain(300 + i, 400, [20 * i as u8, 90, 90])).collect();
    photos[4] = Some(shot(&letter));
    photos[6] = gone();
    let summary = to_pictures(&photos, &folder.0.join("صور.jpg"));
    assert_eq!(summary, Ok(Summary { pictures: 10, skipped: vec![6] }));
    let wanted: Vec<String> = [1, 2, 3, 4, 5, 6, 8, 9, 10, 11].iter().map(|i| format!("صور {i:02}.jpg")).collect();
    assert_eq!(inside(&folder.0), wanted);
    let back = |name: &str| decode(&Source::File(folder.0.join(name)), 99_999).unwrap().raster;
    for i in [0usize, 3, 10] {
        let picture = back(&format!("صور {:02}.jpg", i + 1));
        assert_eq!((picture.w, picture.h), (300 + i, 400));
        assert!(near(picture.get(150, 300), [20 * i as u8, 90, 90]));
    }
    // The sheet alone, white and as large as it is in the photo.
    let sheet = back("صور 05.jpg");
    assert!(sheet.w < sheet.h && sheet.h > 1100, "{} x {}", sheet.w, sheet.h);
    let (white, dark) = quality(&sheet.shrink_to(1400), &Paper::Letter.flat(letter.seed));
    assert!(white > 0.98 && dark > 0.95, "{white} {dark}");

    // The next ones with the same name do not touch the first.
    let before = std::fs::read(folder.0.join("صور 01.jpg")).unwrap();
    assert_eq!(to_pictures(&photos[..2], &folder.0.join("صور.jpg")), Ok(Summary { pictures: 2, skipped: vec![] }));
    assert_eq!(std::fs::read(folder.0.join("صور 01.jpg")).unwrap(), before);
    let new: Vec<String> = inside(&folder.0).into_iter().filter(|n| !wanted.contains(n)).collect();
    assert_eq!(new, ["صور (2) 01.jpg", "صور (2) 02.jpg"]);
}

#[test]
fn a_single_picture_gets_just_the_name_that_was_chosen() {
    let folder = Temporary::new("single");
    std::fs::create_dir_all(&folder.0).unwrap();
    let file = folder.0.join("letter.jpg");
    to_pictures(&[plain(300, 400, [200, 90, 90])], &file).unwrap();
    assert_eq!(inside(&folder.0), ["letter.jpg"]);
    // Whoever chose the name again has agreed to replace it.
    to_pictures(&[plain(500, 400, [200, 90, 90])], &file).unwrap();
    assert_eq!((inside(&folder.0), decode(&Source::File(file.clone()), 9999).unwrap().raster.w), (vec!["letter.jpg".into()], 500));

    // Nothing is done to a photo that is to stay as it is, so it does not lose anything either.
    let same = folder.0.join("same.jpg");
    let photo = Photo { source: Source::File(file.clone()), full: (500, 400), ..plain(500, 400, [0; 3]).unwrap() };
    to_pictures(&[Some(photo.clone())], &same).unwrap();
    assert!(std::fs::read(&same).unwrap() == std::fs::read(&file).unwrap());
    let turned = Photo { edit: Edit { turns: 1, ..Edit::UNTOUCHED }, ..photo };
    to_pictures(&[Some(turned)], &same).unwrap();
    assert_eq!(decode(&Source::File(same), 9999).unwrap().raster.w, 400);
}

#[test]
fn cancelled_pictures_do_not_stay_behind() {
    let folder = Temporary::new("half");
    std::fs::create_dir_all(&folder.0).unwrap();
    std::fs::write(folder.0.join("mine.jpg"), "not to be touched").unwrap();
    let photos: Vec<Option<Photo>> = (0..60).map(|i| plain(900, 1200, [i * 4; 3])).collect();
    let (options, cancel) = (PrintOptions::default(), AtomicBool::new(false));
    let stop = |p: Progress| cancel.store(p.done >= 5, Ordering::Relaxed);
    let result = save_pictures(&job(&options, &photos, &|i| photos[i].clone()), &folder.0.join("half.jpg"), &cancel, &stop);
    assert_eq!((result, inside(&folder.0)), (Err(PrintError::Cancelled), vec!["mine.jpg".into()]));
    assert_eq!(to_pictures(&[None, gone()], &folder.0.join("none.jpg")), Err(PrintError::NothingToPrint));
    assert_eq!(inside(&folder.0), ["mine.jpg"]);
    let result = to_pictures(&photos[..3], &folder.0.join("no such folder").join("a.jpg"));
    assert!(matches!(&result, Err(PrintError::Printer(reason)) if !reason.is_empty() && !reason.contains("os error")), "{result:?}");
}

#[test]
fn progress_ends_full() {
    let folder = Temporary::new("progress");
    std::fs::create_dir_all(&folder.0).unwrap();
    let photos = [plain(300, 400, [90; 3]), None, plain(300, 400, [90; 3])];
    let options = PrintOptions::default();
    let photo = |i: usize| photos[i].clone();
    for pdf in [true, false] {
        let seen = std::sync::Mutex::new(Vec::new());
        let note = |p: Progress| seen.lock().unwrap().push((p.done, p.total));
        let job = job(&options, &photos, &photo);
        let never = AtomicBool::new(false);
        if pdf { save_pdf(&job, A4, &folder.0.join("a.pdf"), &never, &note) } else { save_pictures(&job, &folder.0.join("a.jpg"), &never, &note) }.unwrap();
        let seen = seen.into_inner().unwrap();
        assert!(seen.is_sorted() && seen.last() == Some(&(3, 3)), "{seen:?}");
    }
}

/// Whoever saves over a photo that is still in the list would print the cut one, cut once more.
#[test]
fn a_photo_in_the_list_is_never_replaced() {
    let folder = Temporary::new("own");
    std::fs::create_dir_all(folder.0.join("inner")).unwrap();
    let (mine, other) = (folder.0.join("IMG 1.jpg"), folder.0.join("other.jpg"));
    std::fs::write(&mine, "a photo").unwrap();
    std::fs::write(&other, "something else").unwrap();
    let list = [folder.0.join("gone.jpg"), mine.clone()];
    // The same file under another spelling.
    for to in [mine.clone(), folder.0.join("inner").join("..").join("img 1.JPG")] {
        assert_eq!(spare(&to, &list).file_name().unwrap(), format!("{} (2).jpg", to.file_stem().unwrap().to_str().unwrap()).as_str());
    }
    std::fs::write(folder.0.join("IMG 1 (2).jpg"), "saved before").unwrap();
    assert_eq!(spare(&mine, &list), folder.0.join("IMG 1 (3).jpg"));
    for to in [other, folder.0.join("new.jpg")] {
        assert_eq!(spare(&to, &list), to);
    }
}
