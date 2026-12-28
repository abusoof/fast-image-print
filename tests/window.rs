//! Works with the window like a person would, but without a screen: adds photos, looks at them in all
//! sizes, puts them in order, edits them by hand and saves them.
#![cfg(feature = "drive")]

#[path = "support/hand.rs"]
mod hand;
#[path = "support/paper.rs"]
mod paper;
#[path = "support/scene.rs"]
mod scene;

use fast_image_print::app::{self, window::Main, window::Ui};
use fast_image_print::decode::{Source, decode};
use hand::{ask, obey, tree, without_screen};
use paper::Temporary;
use scene::{Ground, Paper, Scene};
use slint::{ComponentHandle, Global, Model, Weak};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::time::{Duration, Instant};

/// The window, and what a person sees and does there.
struct Hand(Weak<Main>);

impl Hand {
    fn does(&self, commands: &[&str]) {
        for command in commands {
            let answer = obey(command, &self.0);
            assert!(!answer.starts_with("not there") && !answer.starts_with("never"), "{command}: {answer}{}", self.sees());
        }
    }

    fn sees(&self) -> String {
        ask(&self.0, |ui| tree(&ui))
    }

    /// Asks the window until the answer is the right one, for at most five seconds.
    fn waits<T: PartialEq + std::fmt::Debug + Send + 'static>(&self, wanted: T, look: fn(&Main) -> T) {
        let start = Instant::now();
        loop {
            let found = ask(&self.0, move |ui| look(&ui));
            if found == wanted {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{found:?} instead of {wanted:?}\n{}", self.sees());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The photo of the list at this place, like "3. c.png".
    fn under(&self, x: i32, y: i32) -> String {
        let text = self.sees();
        let here = |line: &&str| {
            let numbers: Vec<i32> = line.rsplit('"').next().unwrap().split([' ', ',', 'x']).filter_map(|n| n.parse().ok()).collect();
            let &[left, top, wide, high] = numbers.as_slice() else { return false };
            line.starts_with("ListItem") && (left..left + wide).contains(&x) && (top..top + high).contains(&y)
        };
        text.lines().find(here).and_then(|line| line.split('"').nth(1)).unwrap_or_default().to_string()
    }

    /// The photos are in this order, each called by a letter.
    fn order(&self, wanted: &str) {
        self.waits(wanted.to_string(), |ui| Ui::get(ui).get_photos().iter().map(|photo| photo.name[..1].to_string()).collect());
    }
}

/// How large the pictures of the first and the last photo are.
fn ends(ui: &Main) -> [(u32, u32); 2] {
    let photos = Ui::get(ui).get_photos();
    [0, photos.row_count() - 1].map(|i| photos.row_data(i).unwrap().picture.size()).map(|size| (size.width, size.height))
}

/// Six photos: four letters, a card and a receipt.
fn photos(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    let papers = [Paper::Letter, Paper::Card, Paper::Letter, Paper::Letter, Paper::Receipt, Paper::Letter];
    std::thread::scope(|scope| {
        for (i, paper) in papers.into_iter().enumerate() {
            scope.spawn(move || {
                let scene = Scene { size: (2400, 1800), seed: i as u64, ..Scene::new(paper, Ground::Dark) };
                let photo = scene.render();
                let file = folder.join(format!("{}.png", ["a", "b", "c", "d", "e", "f"][i]));
                image::save_buffer(file, &photo.px, photo.w as u32, photo.h as u32, image::ExtendedColorType::Rgb8).unwrap();
            });
        }
    });
}

/// All in one, as there is one window for each program.
#[test]
fn photos_are_looked_at_put_in_order_edited_and_saved() {
    let folder = Temporary::new("window");
    let root = folder.0.clone();
    let place = move |name: &str| root.join(name).to_string_lossy().into_owned();
    photos(&folder.0.join("photos"));
    // Its own settings, and English whatever this Windows speaks. Nobody else is running yet.
    let settings = folder.0.join("FastImagePrint");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("settings.json"), r#"{"language": "en"}"#).unwrap();
    unsafe { std::env::set_var("APPDATA", &folder.0) };

    without_screen();
    let ui = app::open().unwrap();
    let window = Hand(ui.as_weak());
    let steps = std::thread::spawn(move || {
        let done = catch_unwind(AssertUnwindSafe(|| {
            window.does(&["size 1120 681", &format!("add {}", place("photos"))]);
            window.order("abcdef");
            sizes(&window);
            order(&window);
            by_hand(&window);
            saving(&window, &place);
        }));
        ask(&window.0, |_| slint::quit_event_loop().unwrap());
        done
    });
    ui.run().unwrap();
    app::finish();
    if let Err(failure) = steps.join().unwrap() {
        resume_unwind(failure);
    }
}

fn sizes(window: &Hand) {
    // All of a letter fits into 220 by 274.
    window.waits([(194, 274); 2], ends);
    // The keys work although nothing was clicked yet, and also after something was typed.
    window.does(&["key Control+-"]);
    window.waits(0, |ui| Ui::get(ui).get_view());
    window.does(&["drag 1043 117 1043 117", "type 3", "key Enter", "key Control+="]);
    window.waits((1, 3), |ui| (Ui::get(ui).get_view(), Ui::get(ui).get_copies()));
    // Two of them fill the height of the list. The last ones are far from the screen.
    window.does(&["click Large"]);
    window.waits([(370, 523), (194, 274)], ends);
    // As wide as the list, and the last one has its small picture again.
    window.does(&["click To read"]);
    window.waits([(776, 1097), (194, 274)], ends);
    window.does(&["scroll 400 400 -60", "wait 250"]);
    assert!(window.sees().contains("ListItem \"1. a.png\" 14,-20"), "one step of the wheel moves the list by 120: {}", window.sees());
    window.does(&["key PageUp", "wait 250", "key PageDown", "wait 250"]);
    assert!(window.sees().contains("ListItem \"1. a.png\" 14,-423"), "a page of the list is 90 % of 581: {}", window.sees());
    // Ctrl and the wheel, from the last photo in sight to the smallest size.
    window.does(&["scroll 400 400 -60 ctrl", "scroll 400 400 -60 ctrl", "scroll 400 400 -60 ctrl"]);
    window.waits([(194, 274); 2], ends);
    window.waits(0, |ui| Ui::get(ui).get_view());
    window.does(&["key Control+="]);
    window.waits(1, |ui| Ui::get(ui).get_view());
    // What is under the mouse stays there, also when the photos beside it go elsewhere.
    assert_eq!(window.under(500, 200), "3. c.png");
    window.does(&["scroll 500 200 60 ctrl", "scroll 500 200 60 ctrl"]);
    window.waits(3, |ui| Ui::get(ui).get_view());
    assert_eq!(window.under(500, 200), "3. c.png");
    window.does(&["click Medium", "key Home", "wait 200"]);
}

fn order(window: &Hand) {
    // In rows of four: the first photo behind the third, and the way back.
    window.does(&["drag 90 200 520 230"]);
    window.order("bcadef");
    window.does(&["key Control+z"]);
    window.order("abcdef");
    // The keyboard went along with it to the third place.
    window.does(&["drag 90 200 520 230", "key Control+Right"]);
    window.order("bcdaef");
    window.does(&["key Control+Home"]);
    window.order("abcdef");
    // Where it already is, and the Escape key.
    window.does(&["drag 90 200 200 230", "drag 90 200 520 230 hold", "key Escape", "release 520 230"]);
    window.order("abcdef");
    assert!(!window.sees().contains("What gets printed"), "dragging does not open a photo");
    window.does(&["click Sort", "click The other way round"]);
    window.order("fedcba");
    window.does(&["click Remove", "click Undo"]);
    window.order("fedcba");
    window.does(&["click Sort", "click By name"]);
    window.order("abcdef");
    // One below the other, a photo goes to its new place by a button.
    window.does(&["click To read", "hover Print photo 1", "click Move later"]);
    window.order("bacdef");
    window.does(&["click Undo", "click Medium"]);
    window.order("abcdef");
}

fn by_hand(window: &Hand) {
    window.does(&["until Cropped", "click By hand", "until As it is", "click 1. a.png", "until 1 / 6"]);
    // One button leads through the photos and takes the outline that is shown.
    window.does(&["click Apply and next", "until 2 / 6", "click Apply and next", "until 3 / 6", "click Previous", "until 2 / 6"]);
    window.does(&["until Next photo", "click Next photo", "until 3 / 6", "click All photos", "until 1. a.png"]);
    let text = window.sees();
    for (photo, status) in [("1. a.png", "By hand"), ("2. b.png", "By hand"), ("3. c.png", "As it is")] {
        assert!(text.lines().any(|l| l.contains(photo) && l.ends_with(status)), "{photo} is not \"{status}\": {text}");
    }
    window.does(&["click Automatic", "until Cropped"]);
}

fn saving(window: &Hand, place: &dyn Fn(&str) -> String) {
    let (pdf, pictures) = (place("all.pdf"), place("saved"));
    window.does(&[&format!("output {pdf}"), "click Save", "click One PDF file", "until 6 photos saved in “all.pdf”.", "until Open file"]);
    assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));

    // The third photo stays at home; the card goes to the end.
    std::fs::create_dir(&pictures).unwrap();
    window.does(&["click Print photo 3", "drag 290 200 600 420"]);
    window.does(&[&format!("output {pictures}/page.jpg"), "click Save", "click Separate pictures", "until 5 photos saved in “saved”.", "until Open folder"]);
    let mut files: Vec<_> = std::fs::read_dir(&pictures).unwrap().map(|file| file.unwrap().path()).collect();
    files.sort();
    let wide = |file| decode(&Source::File(file), 3000).map(|photo| photo.full.0 > photo.full.1).unwrap();
    assert_eq!(files.into_iter().map(wide).collect::<Vec<_>>(), [false, false, false, false, true]);
}
