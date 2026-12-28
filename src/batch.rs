//! The photos on the list: what is known about each, what is done to it and which are printed.

use crate::decode::{DecodeError, Source, decode};
use crate::detect::{Detection, Verdict, WORK, detect};
use crate::pipeline::{Edit, Mode, effective, natural_size, render};
use crate::print::Photo;
use crate::range::{self, RangeError};
use crate::raster::Raster;
use crate::shell::sort_key;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Long side of the copies for the screen.
const SMALL: usize = 1000;
/// So many photos keep one, a good 2 MB each. For the others it is made again when it is needed.
const KEPT: usize = 200;

/// What a first look at a photo told.
#[derive(Clone)]
pub struct Known {
    /// Its upright size in pixels.
    pub full: (usize, usize),
    /// Dots per inch, if the file tells.
    pub dpi: Option<f32>,
    pub found: Detection,
    /// A small copy for the screen. Long lists do not keep one of every photo.
    pub small: Option<Arc<Raster>>,
}

/// The first look at a photo. A worker takes it; whoever needs to know waits for it here.
#[derive(Default)]
pub struct Study {
    told: Mutex<Option<Result<Known, DecodeError>>>,
    ready: Condvar,
    /// The photo was taken off the list.
    unwanted: AtomicBool,
}

impl Study {
    pub fn known(&self) -> Option<Result<Known, DecodeError>> {
        self.told.lock().unwrap().clone()
    }

    fn tell(&self, what: Result<Known, DecodeError>) {
        *self.told.lock().unwrap() = Some(what);
        self.ready.notify_all();
    }

    /// Opens the photo and looks for the sheet in it. `keep` a small copy for the screen?
    fn look(&self, source: &Source, keep: bool, find: impl Fn(&Raster) -> Detection) {
        self.tell(decode(source, WORK).map(|picture| Known {
            full: picture.full,
            dpi: picture.dpi,
            // Should it stumble over a photo, nobody is to wait for ever for this one.
            found: catch_unwind(AssertUnwindSafe(|| find(&picture.raster))).unwrap_or(Detection::NOTHING),
            small: keep.then(|| Arc::new(picture.raster.shrink_to(SMALL))),
        }));
    }

    fn wait(&self, source: &Source, cancel: &AtomicBool) -> Option<Known> {
        let mut told = self.told.lock().unwrap();
        loop {
            if let Some(what) = &*told {
                return what.clone().ok();
            }
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            // It has left the list since the print button was pressed: no worker will come.
            if self.unwanted.load(Ordering::Relaxed) {
                drop(told);
                self.look(source, false, detect);
                return self.known()?.ok();
            }
            told = self.ready.wait_timeout(told, Duration::from_millis(50)).unwrap().0;
        }
    }
}

/// A photo nobody has looked at yet.
pub struct Work {
    pub id: u64,
    source: Source,
    study: Arc<Study>,
    keep: bool,
}

impl Work {
    /// Takes the look, unless that is no longer needed.
    pub fn run(&self) {
        if !self.study.unwanted.load(Ordering::Relaxed) && self.study.known().is_none() {
            self.study.look(&self.source, self.keep, detect);
        }
    }
}

/// A photo as it will be printed, as large as fits into `w` by `h`. It is made from the small copy
/// as long as that has the detail for it, and nothing if it takes a file that is gone.
pub fn preview(source: &Source, known: &Known, edit: &Edit, w: usize, h: usize) -> Option<Raster> {
    let (across, down) = natural_size(known.full.0, known.full.1, edit);
    let scale = (w as f32 / across).min(h as f32 / down).min(1.0);
    let enough = (known.full.0.max(known.full.1) as f32 * scale).ceil() as usize;
    let photo = match &known.small {
        Some(small) if enough <= SMALL => small.clone(),
        _ => Arc::new(decode(source, enough).ok()?.raster),
    };
    Some(render(&photo, edit, w, h))
}

/// Which of the pages below each other is at height `y`, or the nearest one. `tops` is what
/// [`Batch::tops`] says; the pages are as wide as `width` and have `around` left free above and below.
pub fn page_at(tops: &[f32], y: f32, width: f32, around: f32) -> usize {
    let ends = tops.iter().enumerate().skip(1).map(|(i, top)| top * width + i as f32 * around);
    ends.take_while(|end| *end <= y).count().min(tops.len().saturating_sub(2))
}

/// Ways to put the list in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    Name,
    /// The oldest first.
    Date,
    Reverse,
    /// The way they were added.
    Added,
}

/// The numbers of photos in a new order. It may have to ask the disk, so the window does not do it.
pub fn order(photos: &[(u64, Source)], by: Order) -> Vec<u64> {
    let mut photos: Vec<(u64, Option<&Path>)> = photos
        .iter()
        .map(|(id, source)| match source {
            Source::File(path) => (*id, Some(path.as_path())),
            Source::Memory(_) => (*id, None),
        })
        .collect();
    match by {
        Order::Reverse => photos.reverse(),
        Order::Added => photos.sort_by_key(|(id, _)| *id),
        Order::Name | Order::Date => photos.sort_by_cached_key(|(id, path)| {
            let date = path.filter(|_| by == Order::Date).and_then(|p| p.metadata().ok()?.modified().ok());
            let name = path.and_then(Path::file_name).map(|name| sort_key(Path::new(name)));
            // What has no date or no name comes last.
            (by == Order::Date && date.is_none(), date, name.is_none(), name, path.map(sort_key), *id)
        }),
    }
    photos.into_iter().map(|(id, _)| id).collect()
}

/// How a photo stands, for the line below it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Waiting,
    /// It cannot be opened.
    Broken,
    /// Cut out along the sheet's edges and cleaned.
    Cropped,
    /// The sheet fills the photo; cleaned only.
    Whole,
    /// No sheet was found with certainty, so nothing was done.
    Doubtful,
    /// Edited by hand.
    ByHand,
    /// Printed as it is, as the user wants.
    Plain,
}

pub struct Item {
    pub id: u64,
    pub source: Source,
    /// It will be printed.
    pub on: bool,
    /// What was done to it by hand.
    pub manual: Option<Edit>,
    pub study: Arc<Study>,
}

#[derive(Default)]
pub struct Batch {
    pub items: Vec<Item>,
    pub mode: Mode,
    /// Colours and light for all photos that were not edited by hand; their outline and
    /// direction are of no meaning here.
    look: Option<Edit>,
    past: Past,
    next: u64,
}

/// What is needed to take back the last change of the list.
#[derive(Default)]
enum Past {
    #[default]
    Nothing,
    /// The photos with their places.
    Removed(Vec<(usize, Item)>),
    /// The numbers in the order they had before.
    Moved(Vec<u64>),
}

/// What was done last to the list and can be taken back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Last {
    Nothing,
    Removed(usize),
    Moved,
}

impl Batch {
    /// Adds photos at the end. Each comes with a look to be taken at it.
    pub fn add(&mut self, sources: Vec<Source>) -> Vec<Work> {
        let from = self.items.len();
        for source in sources {
            self.items.push(Item { id: self.next, source, on: true, manual: None, study: Default::default() });
            self.next += 1;
        }
        (from..self.items.len()).map(|i| self.work(i)).collect()
    }

    fn work(&self, i: usize) -> Work {
        let Item { id, source, study, .. } = &self.items[i];
        Work { id: *id, source: source.clone(), study: study.clone(), keep: i < KEPT }
    }

    /// Takes photos off the list and tells how many.
    pub fn remove(&mut self, which: impl Fn(&Item) -> bool) -> usize {
        let (gone, left) = self.items.drain(..).enumerate().partition(|(_, item)| which(item));
        self.items = Vec::into_iter(left).map(|(_, item)| item).collect();
        gone.iter().for_each(|(_, item): &(usize, Item)| item.study.unwanted.store(true, Ordering::Relaxed));
        let count = gone.len();
        self.past = Past::Removed(gone);
        count
    }

    /// Puts a photo before the one that is at `to` now, or at the end. Tells whether it moved.
    pub fn shift(&mut self, id: u64, to: usize) -> bool {
        let Some(from) = self.index(id) else { return false };
        let mut ids = self.ids();
        ids.remove(from);
        let to = if to > from { to - 1 } else { to };
        ids.insert(to.min(ids.len()), id);
        self.reorder(&ids)
    }

    /// Puts the photos in the order of these numbers; others stay behind them. Tells whether
    /// anything moved.
    pub fn reorder(&mut self, ids: &[u64]) -> bool {
        let before = self.ids();
        let places: HashMap<u64, usize> = ids.iter().enumerate().map(|(place, id)| (*id, place)).collect();
        self.items.sort_by_key(|item| places.get(&item.id).copied().unwrap_or(usize::MAX));
        let moved = self.ids() != before;
        if moved {
            self.past = Past::Moved(before);
        }
        moved
    }

    fn ids(&self) -> Vec<u64> {
        self.items.iter().map(|item| item.id).collect()
    }

    /// Where each page begins if all are put below each other, each as wide as 1, and at the end where
    /// the last one ends.
    pub fn tops(&self) -> Vec<f32> {
        let height = |i: usize| {
            let known = self.items[i].study.known().and_then(Result::ok);
            let size = known.zip(self.edit(i)).map(|(known, edit)| natural_size(known.full.0, known.full.1, &edit));
            // That of A4 as long as nobody knows. A strip is not to be longer than anybody would scroll.
            size.map_or(1.414, |(w, h)| (h / w).clamp(0.1, 4.0))
        };
        let mut tops = vec![0.0];
        (0..self.items.len()).for_each(|i| tops.push(tops[i] + height(i)));
        tops
    }

    pub fn last(&self) -> Last {
        match &self.past {
            Past::Removed(gone) if !gone.is_empty() => Last::Removed(gone.len()),
            Past::Moved(_) => Last::Moved,
            _ => Last::Nothing,
        }
    }

    /// Takes back the last change of the list. Photos that come back may still need a first look.
    pub fn undo(&mut self) -> Vec<Work> {
        let mut work = Vec::new();
        match std::mem::take(&mut self.past) {
            Past::Nothing => {}
            Past::Removed(gone) => {
                for (i, item) in gone {
                    item.study.unwanted.store(false, Ordering::Relaxed);
                    let waiting = item.study.known().is_none();
                    self.items.insert(i, item);
                    work.extend(waiting.then(|| self.work(i)));
                }
            }
            Past::Moved(before) => {
                self.reorder(&before);
                self.past = Past::Nothing;
            }
        }
        work
    }

    pub fn index(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    pub fn status(&self, i: usize) -> Status {
        let item = &self.items[i];
        match (item.study.known(), self.mode, &item.manual) {
            (None, ..) => Status::Waiting,
            (Some(Err(_)), ..) => Status::Broken,
            (_, Mode::Off, _) => Status::Plain,
            (_, _, Some(_)) => Status::ByHand,
            (_, Mode::Manual, None) if self.look.is_some() => Status::ByHand,
            (_, Mode::Manual, None) => Status::Plain,
            (Some(Ok(known)), Mode::Auto, None) => match known.found.verdict {
                Verdict::Confident => Status::Cropped,
                Verdict::FullPage => Status::Whole,
                Verdict::Uncertain => Status::Doubtful,
            },
        }
    }

    /// What is done to a photo now; nothing before the first look at it.
    pub fn edit(&self, i: usize) -> Option<Edit> {
        let found = self.items[i].study.known()?.ok()?.found;
        Some(treatment(self.mode, self.items[i].manual, self.look, &found))
    }

    /// What the editor starts with: the same, or a suggestion if nothing is done yet.
    pub fn draft(&self, i: usize) -> Option<Edit> {
        let found = self.items[i].study.known()?.ok()?.found;
        let suggested = || Edit::suggested(&found).looking_like(self.look);
        Some(self.items[i].manual.unwrap_or_else(suggested))
    }

    /// Turns a photo a quarter clockwise. Where all edits are off, there is nothing to turn.
    pub fn turn(&mut self, i: usize) {
        if self.mode != Mode::Off
            && let Some(edit) = self.edit(i)
        {
            self.items[i].manual = Some(Edit { turns: (edit.turns + 1) % 4, ..edit });
        }
    }

    /// Gives all photos the colours and the light of one, also those that are added later.
    /// Each keeps its own outline.
    pub fn same_look(&mut self, like: &Edit) {
        self.look = Some(*like);
        for edit in self.items.iter_mut().filter_map(|i| i.manual.as_mut()) {
            *edit = edit.looking_like(self.look);
        }
    }

    /// The numbers of the photos to print; empty for all of them.
    pub fn range(&self) -> String {
        let on: Vec<bool> = self.items.iter().map(|i| i.on).collect();
        if on.contains(&false) { range::format(&on) } else { String::new() }
    }

    pub fn set_range(&mut self, text: &str) -> Result<(), RangeError> {
        let count = self.items.len();
        let on = if text.trim().is_empty() { vec![true; count] } else { range::parse(text, count)? };
        self.items.iter_mut().zip(on).for_each(|(item, on)| item.on = on);
        Ok(())
    }

    /// The photos to print, as they are now: later changes do not reach a job that has begun.
    pub fn to_print(&self) -> Vec<Planned> {
        let chosen = |i: &&Item| i.on && !matches!(i.study.known(), Some(Err(_)));
        let plan = |i: &Item| {
            let (source, study) = (i.source.clone(), i.study.clone());
            Planned { source, study, manual: i.manual, mode: self.mode, look: self.look }
        };
        self.items.iter().filter(chosen).map(plan).collect()
    }
}

/// What is done to a photo: what was set by hand, or what the mode does with the look for all.
fn treatment(mode: Mode, manual: Option<Edit>, look: Option<Edit>, found: &Detection) -> Edit {
    let edit = effective(mode, manual.as_ref(), found);
    if manual.is_some() || mode == Mode::Off { edit } else { edit.looking_like(look) }
}

/// A photo as it was when the print button was pressed.
pub struct Planned {
    source: Source,
    study: Arc<Study>,
    manual: Option<Edit>,
    mode: Mode,
    look: Option<Edit>,
}

impl Planned {
    /// Waits for the first look at the photo. Nothing if it cannot be opened or `cancel` is set.
    pub fn photo(&self, cancel: &AtomicBool) -> Option<Photo> {
        let known = self.study.wait(&self.source, cancel)?;
        let edit = treatment(self.mode, self.manual, self.look, &known.found);
        Some(Photo { source: self.source.clone(), full: known.full, dpi: known.dpi, edit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enhance::Look;
    use crate::geometry::{Crop, Quad, pt};
    use crate::scene::*;
    use std::time::Instant;

    fn picture() -> Source {
        Source::Memory(Arc::new(Raster::filled(40, 30, [90; 3])))
    }

    fn known(verdict: Verdict) -> Known {
        let crop = Crop::straight(Quad([pt(0.2, 0.1), pt(0.8, 0.12), pt(0.78, 0.9), pt(0.22, 0.88)]));
        Known { full: (40, 30), dpi: None, found: Detection { crop, verdict, score: 0.9 }, small: None }
    }

    /// Photos about which the given things are known; a missing file where there is nothing.
    fn batch(all: &[Option<Verdict>]) -> Batch {
        let mut batch = Batch::default();
        batch.add(all.iter().map(|_| picture()).collect());
        for (item, verdict) in batch.items.iter().zip(all) {
            item.study.tell(verdict.map(known).ok_or(DecodeError::Unsupported));
        }
        batch
    }

    const SURE: Option<Verdict> = Some(Verdict::Confident);
    const DOUBT: Option<Verdict> = Some(Verdict::Uncertain);

    fn on(batch: &Batch) -> Vec<bool> {
        batch.items.iter().map(|i| i.on).collect()
    }

    fn ids(batch: &Batch) -> Vec<u64> {
        batch.items.iter().map(|i| i.id).collect()
    }

    /// Whoever waits for such a photo would wait for ever.
    #[test]
    fn a_photo_the_detector_stumbles_over_is_printed_as_it_is() {
        let study = Study::default();
        study.look(&picture(), true, |_| panic!("expected in this test"));
        let known = study.known().expect("something is known").unwrap();
        assert_eq!((known.full, known.found.verdict), ((40, 30), Verdict::Uncertain));
        assert_eq!(treatment(Mode::Auto, None, None, &known.found), Edit::UNTOUCHED);
    }

    /// The button was pressed at once, and the list cleared for the next photos.
    #[test]
    fn photos_that_leave_the_list_are_still_printed() {
        let mut batch = Batch::default();
        let work = batch.add(vec![picture(), picture()]);
        let planned = batch.to_print();
        batch.remove(|_| true);
        work.iter().for_each(Work::run);
        let (told, tell) = (std::sync::mpsc::channel(), AtomicBool::new(false));
        std::thread::scope(|scope| {
            scope.spawn(|| planned.iter().for_each(|p| told.0.send(p.photo(&tell).map(|p| p.full)).unwrap()));
            let sizes = [(); 2].map(|_| told.1.recv_timeout(Duration::from_secs(5)));
            tell.store(true, Ordering::Relaxed);
            assert_eq!(sizes, [Ok(Some((40, 30))); 2]);
        });
    }

    #[test]
    fn the_status_follows_the_mode_and_the_edits() {
        let mut batch = batch(&[SURE, Some(Verdict::FullPage), DOUBT, None, DOUBT]);
        batch.add(vec![picture()]);
        batch.items[4].manual = Some(Edit::UNTOUCHED);
        let all = |b: &Batch| (0..6).map(|i| b.status(i)).collect::<Vec<_>>();
        use Status::*;
        assert_eq!(all(&batch), [Cropped, Whole, Doubtful, Broken, ByHand, Waiting]);
        batch.mode = Mode::Manual;
        assert_eq!(all(&batch), [Plain, Plain, Plain, Broken, ByHand, Waiting]);
        batch.mode = Mode::Off;
        assert_eq!(all(&batch), [Plain, Plain, Plain, Broken, Plain, Waiting]);
    }

    #[test]
    fn ticks_and_numbers_are_one_selection() {
        let mut batch = batch(&[SURE; 6]);
        assert_eq!(batch.range(), "");
        batch.set_range("2-3, 6").unwrap();
        assert_eq!(on(&batch), [false, true, true, false, false, true]);
        batch.items[3].on = true;
        assert_eq!(batch.range(), "2-4, 6");
        // A mistake while typing changes nothing.
        assert_eq!(batch.set_range("2-9"), Err(RangeError::NoSuch(9)));
        assert_eq!(batch.range(), "2-4, 6");
        batch.set_range(" ").unwrap();
        assert_eq!(on(&batch), [true; 6]);
    }

    #[test]
    fn removed_photos_come_back_to_their_places() {
        let mut batch = batch(&[SURE; 6]);
        let before = ids(&batch);
        batch.items[1].manual = Some(Edit::UNTOUCHED);
        let gone = [before[1], before[4]];
        assert_eq!(batch.remove(|i| gone.contains(&i.id)), 2);
        assert_eq!(ids(&batch), [before[0], before[2], before[3], before[5]]);
        assert_eq!((batch.index(before[4]), batch.index(before[5])), (None, Some(3)));
        let new = batch.add(vec![picture()]);
        assert!(batch.undo().is_empty());
        assert_eq!(ids(&batch), [&before[..], &[new[0].id]].concat());
        assert!(batch.items[1].manual.is_some());
        assert!(batch.undo().is_empty() && batch.items.len() == 7);
    }

    #[test]
    fn a_photo_goes_where_it_is_dropped() {
        let mut batch = batch(&[SURE; 5]);
        batch.items[4].on = false;
        // Before the photo that is there now; behind the last one at the end.
        assert!(batch.shift(3, 1));
        assert_eq!(ids(&batch), [0, 3, 1, 2, 4]);
        assert!(batch.shift(0, 3));
        assert_eq!(ids(&batch), [3, 1, 0, 2, 4]);
        assert!(batch.shift(3, 5));
        assert_eq!(ids(&batch), [1, 0, 2, 4, 3]);
        assert_eq!(batch.range(), "1-3, 5");
        // Its own place is on both sides of it, and nobody goes beyond the end.
        for to in [2, 3] {
            assert!(!batch.shift(2, to), "{to}");
        }
        assert!(!batch.shift(3, 99) && !batch.shift(77, 0));
        assert_eq!(ids(&batch), [1, 0, 2, 4, 3]);
        let printed = batch.to_print().len();
        assert_eq!(printed, 4);
    }

    #[test]
    fn a_new_order_can_be_taken_back() {
        let mut batch = batch(&[SURE; 4]);
        batch.shift(0, 4);
        assert!(batch.reorder(&[3, 2, 1, 0]));
        assert_eq!((ids(&batch), batch.last()), (vec![3, 2, 1, 0], Last::Moved));
        // The same order again is no step.
        assert!(!batch.reorder(&[3, 2, 1, 0]));
        batch.add(vec![picture()]);
        assert!(batch.undo().is_empty());
        assert_eq!((ids(&batch), batch.last()), (vec![1, 2, 3, 0, 4], Last::Nothing));
        // Photos that came while somebody worked out the order stay at the end.
        assert!(batch.reorder(&[2, 1]));
        assert_eq!(ids(&batch), [2, 1, 3, 0, 4]);
        // Only the last step counts.
        batch.remove(|i| i.id == 1);
        assert_eq!(batch.last(), Last::Removed(1));
        batch.undo();
        assert_eq!((ids(&batch), batch.last()), (vec![2, 1, 3, 0, 4], Last::Nothing));
    }

    #[test]
    fn photos_are_sorted_by_name_date_and_backwards() {
        let folder = std::env::temp_dir().join(format!("fast-image-print-{}-sorted", std::process::id()));
        std::fs::create_dir_all(folder.join("b")).unwrap();
        let day = |d: u64| std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(20_000 * 86_400 + d * 86_400);
        let file = |name: &str, d: u64| {
            let path = folder.join(name);
            std::fs::File::create(&path).unwrap().set_modified(day(d)).unwrap();
            Source::File(path)
        };
        let photos = [
            (0, file("scan 10.jpg", 3)),
            (1, picture()),
            (2, file("b/scan 2.jpg", 9)),
            (3, file("Scan 1.jpg", 5)),
            (4, Source::File(folder.join("scan 3.jpg"))),
            (5, file("scan 2.jpg", 9)),
        ];
        let sorted = |by| order(&photos, by);
        // Names alone count, and folders only between equal ones. What has no name comes last.
        assert_eq!(sorted(Order::Name), [3, 2, 5, 4, 0, 1]);
        // The oldest first; what has no date comes last.
        assert_eq!(sorted(Order::Date), [0, 3, 2, 5, 4, 1]);
        assert_eq!(sorted(Order::Reverse), [5, 4, 3, 2, 1, 0]);
        let mixed = [photos[4].clone(), photos[0].clone(), photos[2].clone()];
        assert_eq!(order(&mixed, Order::Added), [0, 2, 4]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Large enough to be read, not only larger.
    #[test]
    fn a_large_picture_shows_the_detail_of_the_photo() {
        let mut photo = Raster::filled(2400, 1600, [250; 3]);
        (0..1600).for_each(|y| (0..2400).filter(|x| x % 6 < 3).for_each(|x| photo.set(x, y, [10; 3])));
        let small = Some(Arc::new(photo.shrink_to(SMALL)));
        let known = Known { full: (2400, 1600), small, ..known(Verdict::Uncertain) };
        let source = Source::Memory(Arc::new(photo));
        let large = preview(&source, &known, &Edit::UNTOUCHED, 2000, 2000).unwrap();
        assert_eq!((large.w, large.h), (2000, 1333));
        let row: Vec<u8> = (900..960).map(|x| large.get(x, 600)[1]).collect();
        assert!(row.iter().any(|v| *v < 60) && row.iter().any(|v| *v > 200), "{row:?}");
        // As long as the small copy does, the file is left alone.
        let gone = Source::File("no such file.jpg".into());
        let tile = preview(&gone, &known, &Edit::UNTOUCHED, 220, 274).unwrap();
        assert_eq!((tile.w, tile.h), (220, 147));
        assert!(preview(&gone, &known, &Edit::UNTOUCHED, 2000, 2000).is_none());
        // A sheet of A4 that is a small part of the photo needs more of it.
        let crop = Some(Crop::straight(Quad([pt(0.4, 0.2879), pt(0.6, 0.2879), pt(0.6, 0.7121), pt(0.4, 0.7121)])));
        assert!(preview(&gone, &known, &Edit { crop, ..Edit::UNTOUCHED }, 400, 600).is_none());
        assert!(preview(&source, &known, &Edit { crop, ..Edit::UNTOUCHED }, 400, 600).is_some_and(|p| (p.w, p.h) == (400, 566)));
    }

    #[test]
    fn pages_below_each_other_are_found_by_height() {
        let mut batch = batch(&[SURE; 4]);
        let look = |batch: &mut Batch, i: usize, full: (usize, usize)| {
            *batch.items[i].study.told.lock().unwrap() = Some(Ok(Known { full, ..known(Verdict::FullPage) }));
        };
        look(&mut batch, 0, (1000, 2000));
        look(&mut batch, 1, (2000, 1000));
        // Nobody has looked at this one yet, and that one is a strip nobody could read as wide as the list.
        *batch.items[2].study.told.lock().unwrap() = None;
        look(&mut batch, 3, (100, 5000));
        let tops = batch.tops();
        assert_eq!(tops, [0.0, 2.0, 2.5, 2.5 + 1.414, 2.5 + 1.414 + 4.0]);
        // Pages 100 wide with 10 around each: they end at 210, 270, 421.4 and 831.4.
        let at = |y: f32| page_at(&tops, y, 100.0, 10.0);
        assert_eq!([-5.0, 0.0, 209.0, 211.0, 269.0, 271.0, 421.0, 422.0, 9999.0].map(at), [0, 0, 0, 1, 1, 2, 2, 3, 3]);
        assert_eq!(page_at(&[0.0], 50.0, 100.0, 10.0), 0);
        // A quarter turn makes the high page a wide one.
        batch.turn(0);
        assert_eq!(batch.tops()[1], 0.5);
    }

    #[test]
    fn no_time_is_spent_on_removed_photos() {
        let mut batch = Batch::default();
        let work = batch.add(vec![picture(), picture()]);
        batch.remove(|_| true);
        work.iter().for_each(Work::run);
        let again = batch.undo();
        assert_eq!(again.len(), 2);
        assert_eq!(batch.status(0), Status::Waiting);
        again.iter().for_each(Work::run);
        assert_eq!(batch.status(0), Status::Doubtful);
    }

    #[test]
    fn a_look_finds_the_sheet_and_keeps_a_small_copy() {
        let mut batch = Batch::default();
        let photo = Scene::new(Paper::Letter, Ground::Wood).render();
        let work = batch.add(vec![Source::Memory(Arc::new(photo.clone())), Source::File("no such file.jpg".into())]);
        work.iter().for_each(Work::run);
        assert_eq!((batch.status(0), batch.status(1)), (Status::Cropped, Status::Broken));
        let Some(Ok(known)) = batch.items[0].study.known() else { panic!() };
        let small = known.small.unwrap();
        assert_eq!(known.full, (photo.w, photo.h));
        assert!(small.w.max(small.h) <= 1000 && small.w.min(small.h) >= 500);
        assert!(batch.edit(0).unwrap().crop.is_some() && batch.edit(1).is_none());
    }

    #[test]
    fn a_job_waits_for_the_look_and_can_be_cancelled() {
        let mut batch = Batch::default();
        let work = batch.add(vec![picture(), picture()]);
        let planned = batch.to_print();
        let cancel = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(60));
                work[0].study.tell(Ok(known(Verdict::Confident)));
                std::thread::sleep(Duration::from_millis(60));
                cancel.store(true, Ordering::Relaxed);
            });
            assert!(planned[0].photo(&cancel).unwrap().edit.crop.is_some());
            let start = Instant::now();
            assert!(planned[1].photo(&cancel).is_none());
            assert!(start.elapsed() < Duration::from_secs(2));
        });
    }

    #[test]
    fn a_job_holds_what_is_ticked_and_can_be_opened() {
        let mut batch = batch(&[SURE, None, SURE, DOUBT, SURE]);
        batch.items[2].on = false;
        batch.items[4].manual = Some(Edit { look: Look::Gray, ..Edit::UNTOUCHED });
        let planned = batch.to_print();
        // What the user does now belongs to the next job.
        batch.items[4].manual = None;
        let never = AtomicBool::new(false);
        let edits: Vec<Edit> = planned.iter().map(|p| p.photo(&never).unwrap().edit).collect();
        assert_eq!(edits.len(), 3);
        assert_eq!(edits[0], batch.edit(0).unwrap());
        assert_eq!((edits[1], edits[2].look), (Edit::UNTOUCHED, Look::Gray));
    }

    #[test]
    fn turning_a_photo_keeps_what_was_found() {
        let mut batch = batch(&[SURE, DOUBT]);
        let before = batch.edit(0).unwrap();
        for turns in [1, 2, 3, 0] {
            batch.turn(0);
            assert_eq!(batch.edit(0), Some(Edit { turns, ..before }));
        }
        batch.turn(1);
        assert_eq!(batch.edit(1), Some(Edit { turns: 1, ..Edit::UNTOUCHED }));
        batch.mode = Mode::Off;
        assert_eq!(batch.edit(1), Some(Edit::UNTOUCHED));
        batch.turn(1);
        batch.mode = Mode::Auto;
        assert_eq!(batch.edit(1).unwrap().turns, 1);
    }

    #[test]
    fn the_editor_starts_with_a_suggestion() {
        let mut batch = batch(&[SURE, DOUBT, Some(Verdict::FullPage)]);
        assert_eq!(batch.draft(0), batch.edit(0));
        let drawn = |b: &Batch, i: usize| b.draft(i).map(|d| (d.crop.is_some(), d.look, d.shadow));
        assert_eq!(drawn(&batch, 1), Some((true, Look::Clean, 1.0)));
        assert_eq!(drawn(&batch, 2), Some((false, Look::Clean, 1.0)));
        batch.mode = Mode::Manual;
        assert_eq!(drawn(&batch, 0), Some((true, Look::Clean, 1.0)));
        assert_eq!(batch.edit(0), Some(Edit::UNTOUCHED));
        let mine = Edit { brightness: 0.5, ..Edit::UNTOUCHED };
        batch.items[0].manual = Some(mine);
        assert_eq!(batch.draft(0), Some(mine));
        // Where nothing at all was found, the whole photo is offered.
        let nothing = Known { found: Detection { crop: Crop::FULL, verdict: Verdict::Uncertain, score: 0.0 }, ..known(Verdict::Uncertain) };
        batch.items[1].study.tell(Ok(nothing));
        assert_eq!(drawn(&batch, 1), Some((false, Look::Clean, 1.0)));
    }

    #[test]
    fn one_look_for_all_keeps_each_outline() {
        let mut batch = batch(&[SURE, DOUBT, None, SURE]);
        batch.add(vec![picture()]);
        batch.items[3].manual = Some(Edit { turns: 2, ..Edit::UNTOUCHED });
        let crop = batch.edit(0).unwrap().crop;
        let like = Edit { look: Look::BlackWhite, shadow: 0.4, brightness: 0.1, contrast: -0.2, turns: 3, crop: None };
        batch.same_look(&like);
        assert_eq!(batch.edit(0), Some(Edit { crop, turns: 0, ..like }));
        assert_eq!(batch.edit(1), Some(Edit { crop: None, turns: 0, ..like }));
        assert_eq!(batch.edit(3), Some(Edit { crop: None, turns: 2, ..like }));
        // A doubtful outline still needs somebody to look at it.
        assert_eq!([0, 1, 3].map(|i| batch.status(i)), [Status::Cropped, Status::Doubtful, Status::ByHand]);
        // Photos that nobody has looked at yet get the same, in the window and on paper.
        batch.items[4].study.tell(Ok(known(Verdict::Confident)));
        assert_eq!(batch.edit(4), Some(Edit { crop, turns: 0, ..like }));
        let printed: Vec<Edit> = batch.to_print().iter().map(|p| p.photo(&AtomicBool::new(false)).unwrap().edit).collect();
        assert_eq!(printed, [0, 1, 3, 4].map(|i| batch.edit(i).unwrap()));
    }

    #[test]
    fn one_look_for_all_goes_with_every_mode() {
        let mut batch = batch(&[SURE]);
        let crop = batch.edit(0).unwrap().crop;
        let like = Edit { look: Look::Gray, shadow: 0.7, ..Edit::UNTOUCHED };
        batch.same_look(&like);
        batch.mode = Mode::Manual;
        assert_eq!((batch.edit(0), batch.status(0)), (Some(like), Status::ByHand));
        assert_eq!(batch.draft(0), Some(Edit { crop, ..like }));
        batch.mode = Mode::Off;
        assert_eq!((batch.edit(0), batch.status(0)), (Some(Edit::UNTOUCHED), Status::Plain));
    }
}
