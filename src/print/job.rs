//! One print job: lays the pictures out on sheets, prepares several sheets at once and hands them to
//! the printer in order.

use super::devices::{Caps, copying};
use super::spool::{Device, Dib, Gdi, Spot};
use super::{PrintError, PrintOptions, Sides};
use crate::decode::{Source, decode};
use crate::layout::{Item, Placed, Rect, Sheet, arrange};
use crate::pipeline::{Edit, natural_size, real_size, render_at};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// A photo and what is to be done to it.
#[derive(Clone)]
pub struct Photo {
    pub source: Source,
    /// Its upright size in pixels.
    pub full: (usize, usize),
    /// Dots per inch, if the file tells.
    pub dpi: Option<f32>,
    pub edit: Edit,
}

pub struct Job<'a> {
    /// What the printer's queue shows.
    pub title: String,
    pub options: &'a PrintOptions,
    /// How many photos there are.
    pub count: usize,
    /// Hands over one of them, waiting until it is ready; nothing if it cannot be opened.
    pub photo: &'a (dyn Fn(usize) -> Option<Photo> + Sync),
    /// The file a printer that writes files is to write, instead of asking for its name.
    pub output: Option<PathBuf>,
}

/// How many pictures have gone to the printer. Copies count if the program makes them itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Summary {
    /// How many different pictures were printed.
    pub pictures: usize,
    /// Those that could not be opened.
    pub skipped: Vec<usize>,
}

/// Prints. Returns when everything has been handed to Windows, which goes on feeding the printer.
pub fn run(job: &Job, cancel: &AtomicBool, progress: &dyn Fn(Progress)) -> Result<Summary, PrintError> {
    let copies = Copies::plan(job.options, &copying(&job.options.printer));
    let mut printer = Gdi::open(job.options, copies.by_driver, job.output.as_deref())?;
    send(&mut printer, job, copies, cancel, progress)
}

/// Who makes the copies, and how.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Copies {
    by_driver: u32,
    by_us: usize,
    collate: bool,
    /// Two sides go on each piece of paper.
    pairs: bool,
}

impl Copies {
    /// Everything just once.
    pub const NONE: Copies = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };

    fn plan(options: &PrintOptions, caps: &Caps) -> Copies {
        let copies = options.copies.max(1);
        let able = copies <= caps.max_copies && (caps.collate || !options.collate);
        let (by_driver, by_us) = if able { (copies, 1) } else { (1, copies as usize) };
        Copies { by_driver, by_us, collate: options.collate, pairs: options.sides != Sides::One && caps.duplex }
    }

    /// Which side is printed when. A gap means: go on with a new piece of paper.
    fn order(&self, sides: usize) -> Vec<Option<usize>> {
        // What is repeated as a whole: the full set, or one piece of paper.
        let block = if self.collate { sides.max(1) } else { 1 + self.pairs as usize };
        let mut order = Vec::new();
        for first in (0..sides).step_by(block) {
            for _ in 0..self.by_us {
                if self.pairs && !order.is_empty() {
                    order.push(None);
                }
                order.extend((first..(first + block).min(sides)).map(Some));
            }
        }
        order
    }
}

/// One picture with its number and its place on a sheet.
struct Part {
    index: usize,
    photo: Photo,
    place: Placed,
}

/// What the thread that prepares the sheets has for the one that prints.
enum Message<P> {
    /// This picture cannot be opened.
    Skipped(usize),
    NewPaper,
    /// A side in the making, and the memory it takes.
    Side(Receiver<Vec<(usize, Option<P>)>>, usize),
}

pub(super) fn send<D: Device>(to: &mut D, job: &Job, copies: Copies, cancel: &AtomicBool, progress: &dyn Fn(Progress)) -> Result<Summary, PrintError> {
    let over = Arc::new(AtomicBool::new(false));
    let room = Room::new();
    let (queue, ready) = mpsc::sync_channel(rayon::current_num_threads() + 1);
    let maker = Maker::<D> { job, copies, sheet: to.sheet(), dots: to.dpi(), over: over.clone(), room: &room, queue };
    std::thread::scope(|scope| {
        scope.spawn(move || maker.make());
        let (mut begun, mut sides, mut done) = (false, 0, 0);
        let (mut printed, mut skipped) = (BTreeSet::new(), BTreeSet::new());
        let mut print = || -> Result<(), PrintError> {
            while let Some(message) = wait(&ready, cancel)? {
                match message {
                    Message::Skipped(index) => {
                        skipped.insert(index);
                        done += copies.by_us;
                    }
                    Message::NewPaper => {
                        if sides % 2 == 1 {
                            to.side(&[])?;
                            sides += 1;
                        }
                    }
                    Message::Side(made, cost) => {
                        let made = wait(&made, cancel)?.unwrap_or_default();
                        done += made.len();
                        let mut pictures = Vec::new();
                        for (index, picture) in made {
                            if picture.is_some() { &mut printed } else { &mut skipped }.insert(index);
                            pictures.extend(picture.map(|picture| (index, picture)));
                        }
                        if !pictures.is_empty() {
                            // Only now, so that no empty job is left behind if nothing can be opened.
                            if !begun {
                                to.begin(&job.title)?;
                                begun = true;
                            }
                            to.side(&pictures)?;
                            sides += 1;
                        }
                        drop(pictures);
                        room.give(cost);
                    }
                }
                progress(Progress { done, total: job.count * copies.by_us });
            }
            Ok(())
        };
        let result = print();
        over.store(true, Ordering::Relaxed);
        drop(ready);
        match result {
            Err(error) => {
                if begun {
                    to.abort();
                }
                Err(error)
            }
            Ok(()) if !begun => Err(PrintError::NothingToPrint),
            Ok(()) => to.finish().map(|()| Summary { pictures: printed.len(), skipped: skipped.into_iter().collect() }),
        }
    })
}

/// The next message, or nothing when there will be no more. Looks up now and then whether the user
/// wants to stop.
fn wait<T>(from: &Receiver<T>, cancel: &AtomicBool) -> Result<Option<T>, PrintError> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(PrintError::Cancelled);
        }
        match from.recv_timeout(Duration::from_millis(30)) {
            Ok(message) => return Ok(Some(message)),
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Lays out the sheets and has them prepared, the first ones first.
struct Maker<'a, D: Device> {
    job: &'a Job<'a>,
    copies: Copies,
    sheet: Option<Sheet>,
    dots: (f32, f32),
    /// The job has ended, one way or another.
    over: Arc<AtomicBool>,
    room: &'a Room,
    queue: SyncSender<Message<D::Picture>>,
}

impl<D: Device> Maker<'_, D> {
    fn make(&self) -> Option<()> {
        let mut photos = 0..self.job.count;
        let mut first = true;
        if self.copies.by_us == 1 {
            while let Some(side) = self.next_side(&mut photos)? {
                self.start(&Arc::new(side), std::mem::take(&mut first))?;
            }
            return Some(());
        }
        let mut sides = Vec::new();
        while let Some(side) = self.next_side(&mut photos)? {
            sides.push(Arc::new(side));
        }
        for side in self.copies.order(sides.len()) {
            match side {
                Some(side) => self.start(&sides[side], std::mem::take(&mut first))?,
                None => self.queue.send(Message::NewPaper).ok()?,
            }
        }
        Some(())
    }

    /// The pictures of the next side with their places. The outer nothing: the job is over.
    fn next_side(&self, photos: &mut std::ops::Range<usize>) -> Option<Option<Vec<Part>>> {
        let options = self.job.options;
        let together = if self.sheet.is_some() { options.per_sheet.max(1) } else { 1 };
        let mut group = Vec::new();
        while group.len() < together {
            let Some(index) = photos.next() else { break };
            let photo = (self.job.photo)(index);
            if self.over.load(Ordering::Relaxed) {
                return None;
            }
            match photo {
                Some(photo) => group.push((index, photo)),
                None => self.queue.send(Message::Skipped(index)).ok()?,
            }
        }
        let items: Vec<Item> = group.iter().enumerate().map(|(i, (_, photo))| photo.item(i)).collect();
        let places = match &self.sheet {
            Some(sheet) => arrange(&items, sheet, options.per_sheet, options.fit, options.orient).pop(),
            None => group.first().map(|(_, photo)| vec![photo.alone(self.dots)]),
        };
        Some(places.map(|places| group.into_iter().zip(places).map(|((index, photo), place)| Part { index, photo, place }).collect()))
    }

    /// Has a side prepared as soon as a processor and the memory for it are free. The printer can
    /// begin with the first one, so all processors work on that `alone`.
    fn start(&self, side: &Arc<Vec<Part>>, alone: bool) -> Option<()> {
        let fine = self.job.options.quality.dpi().min(self.dots.0.max(self.dots.1));
        let cost = side.iter().map(|part| part.photo.cost(&part.place, fine)).sum();
        if !self.room.take(cost, &self.over) {
            return None;
        }
        let (done, made) = mpsc::sync_channel(1);
        let (side, over) = (side.clone(), self.over.clone());
        let corner = self.sheet.map_or((0.0, 0.0), |sheet| (sheet.printable.x, sheet.printable.y));
        let (dots, colour) = (self.dots, self.job.options.colour);
        let make = move || {
            let make = |part: &Part| {
                let make = || D::as_it_is(&part.photo).or_else(|| D::form(picture(&part.photo, &part.place, corner, dots, fine, colour)?));
                // A picture that trips the decoder must not take the others with it.
                (part.index, catch_unwind(AssertUnwindSafe(make)).ok().flatten())
            };
            if !over.load(Ordering::Relaxed) {
                let _ = done.send(side.iter().map(make).collect());
            }
        };
        if alone {
            make()
        } else {
            rayon::spawn_fifo(make)
        }
        self.queue.send(Message::Side(made, cost)).ok()
    }
}

/// The memory that sheets in the making may take together.
struct Room {
    all: usize,
    free: Mutex<usize>,
    changed: Condvar,
}

impl Room {
    fn new() -> Room {
        let all = (free_memory() / 2).clamp(300 << 20, 2 << 30);
        Room { all, free: Mutex::new(all), changed: Condvar::new() }
    }

    /// Waits until there is so much room. Whether the job still goes on.
    fn take(&self, cost: usize, over: &AtomicBool) -> bool {
        let mut free = self.free.lock().unwrap();
        // What is larger than the whole room gets it alone.
        while *free < cost.min(self.all) {
            if over.load(Ordering::Relaxed) {
                return false;
            }
            free = self.changed.wait_timeout(free, Duration::from_millis(50)).unwrap().0;
        }
        *free -= cost.min(self.all);
        true
    }

    fn give(&self, cost: usize) {
        *self.free.lock().unwrap() += cost.min(self.all);
        self.changed.notify_all();
    }
}

/// Memory that no program uses now, in bytes.
fn free_memory() -> usize {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => status.ullAvailPhys as usize,
        Err(_) => 0,
    }
}

impl Photo {
    /// What the layout has to know about it.
    pub fn item(&self, index: usize) -> Item {
        let (w, h) = self.full;
        Item { index, size: natural_size(w, h, &self.edit), real_mm: real_size(w, h, &self.edit, self.dpi) }
    }

    /// The place of a picture that gets paper of its own size: a dot for every pixel of the photo.
    fn alone(&self, dots: (f32, f32)) -> Placed {
        let (w, h) = natural_size(self.full.0, self.full.1, &self.edit);
        // An odd outline must not make more of a photo than there is in it.
        let less = ((self.full.0 * self.full.1) as f32 / (w * h)).sqrt().min(1.0);
        let rect = Rect { x: 0.0, y: 0.0, w: w * less / dots.0 * 25.4, h: h * less / dots.1 * 25.4 };
        Placed { index: 0, rect, turned: false, crop: Rect::UNIT }
    }

    /// Bytes needed to prepare it: the opened photo, the page and the same as the printer gets it.
    fn cost(&self, place: &Placed, fine: f32) -> usize {
        let page = place.rect.w * place.rect.h / (place.crop.w * place.crop.h) * (fine / 25.4).powi(2);
        // Opened no larger than twice as finely as needed; the page may be only a part of the photo.
        let opened = ((self.full.0 * self.full.1) as f32).min(page * 8.0);
        ((opened + page * 2.0) * 3.0) as usize
    }
}

/// Prepares a picture for its place. `corner` is the first point of the paper the printer can reach.
/// `dots` tells how finely it counts from there, across and down, `fine` how finely the picture is
/// prepared, both per inch. Nothing if it cannot be opened.
fn picture(photo: &Photo, place: &Placed, corner: (f32, f32), dots: (f32, f32), fine: f32, colour: bool) -> Option<Dib> {
    let edit = Edit { turns: photo.edit.turns + place.turned as u8, ..photo.edit };
    let crop = place.crop;
    let part = if place.turned { Rect { x: 1.0 - crop.y - crop.h, y: crop.x, w: crop.h, h: crop.w } } else { crop };
    // The whole picture on paper, in inches.
    let (across, down) = (place.rect.w / part.w / 25.4, place.rect.h / part.h / 25.4);
    let (w, h) = natural_size(photo.full.0, photo.full.1, &edit);
    // More than the photo has to give is of no use, but writing gets smoother up to a point.
    let fine = fine.min((w / across).max(300.0));
    let size = |inches: f32| ((inches * fine).round() as usize).max(1);
    let long = photo.full.0.max(photo.full.1) as f32;
    let enough = long * (across * fine / w).max(down * fine / h).min(1.0);
    let opened = decode(&photo.source, enough.ceil() as usize).ok()?.raster;
    let page = render_at(&opened, &edit, size(across), size(down));
    drop(opened);
    let r = place.rect;
    let span = |from: f32, long: f32, first: f32, dots: f32| {
        let at = |mm: f32| ((mm - first) / 25.4 * dots).round() as i32;
        (at(from), at(from + long) - at(from))
    };
    let ((x, across), (y, down)) = (span(r.x, r.w, corner.0, dots.0), span(r.y, r.h, corner.1, dots.1));
    Some(Dib::of(&page, part, colour, Spot { x, y, across, down, turned: place.turned }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Rect, Sheet};
    use crate::pipeline::Edit;
    use crate::raster::Raster;
    use std::sync::Mutex;

    /// Remembers what it was told to print.
    #[derive(Default)]
    struct Recorder {
        /// The red of the first picture on every side; nothing for a blank one.
        sides: Vec<Option<u8>>,
        pictures: Vec<usize>,
        begun: usize,
        finished: bool,
        aborted: bool,
        fails_at: Option<usize>,
        dialog_dismissed: bool,
    }

    const A4: Sheet = Sheet { w: 210.0, h: 297.0, printable: Rect { x: 5.0, y: 5.0, w: 200.0, h: 287.0 }, margin: 0.0 };

    impl Device for Recorder {
        type Picture = Dib;

        fn form(picture: Dib) -> Option<Dib> {
            Some(picture)
        }
        fn sheet(&self) -> Option<Sheet> {
            Some(A4)
        }
        fn dpi(&self) -> (f32, f32) {
            (50.0, 50.0)
        }
        fn begin(&mut self, _: &str) -> Result<(), PrintError> {
            self.begun += 1;
            if self.dialog_dismissed { Err(PrintError::Cancelled) } else { Ok(()) }
        }
        fn side(&mut self, pictures: &[(usize, Dib)]) -> Result<(), PrintError> {
            if self.fails_at == Some(self.sides.len()) {
                return Err(PrintError::Printer("out of paper".into()));
            }
            self.sides.push(pictures.first().map(|(_, p)| p.rgb(p.w / 2, p.h / 2)[0]));
            self.pictures.push(pictures.len());
            Ok(())
        }
        fn finish(&mut self) -> Result<(), PrintError> {
            self.finished = true;
            Ok(())
        }
        fn abort(&mut self) {
            self.aborted = true;
        }
    }

    /// Picture `i` is a plain area of red `10 * (i + 1)`.
    fn plain(i: usize) -> Photo {
        let raster = Raster::filled(90, 120, [10 * (i as u8 + 1), 200, 90]);
        Photo { full: (90, 120), source: Source::Memory(Arc::new(raster)), dpi: None, edit: Edit::UNTOUCHED }
    }

    fn missing() -> Photo {
        Photo { source: Source::File("C:/no such folder/gone.jpg".into()), ..plain(0) }
    }

    fn print(
        options: &PrintOptions,
        copies: Copies,
        count: usize,
        photo: &(dyn Fn(usize) -> Option<Photo> + Sync),
        to: &mut Recorder,
    ) -> Result<Summary, PrintError> {
        let job = Job { title: "test".into(), options, count, photo, output: None };
        send(to, &job, copies, &AtomicBool::new(false), &|_| {})
    }

    #[test]
    fn software_copies_when_driver_has_none() {
        let options = PrintOptions { copies: 3, collate: true, ..Default::default() };
        let none = Caps { max_copies: 1, collate: false, ..Default::default() };
        assert_eq!(Copies::plan(&options, &none), Copies { by_driver: 1, by_us: 3, collate: true, pairs: false });
        let all = Caps { max_copies: 99, collate: true, ..Default::default() };
        assert_eq!(Copies::plan(&options, &all), Copies { by_driver: 3, by_us: 1, collate: true, pairs: false });
        // It can repeat pages but not whole sets, and sets are wanted.
        let pages_only = Caps { max_copies: 99, collate: false, ..Default::default() };
        assert_eq!(Copies::plan(&options, &pages_only).by_us, 3);
        assert_eq!(Copies::plan(&PrintOptions { collate: false, ..options.clone() }, &pages_only).by_driver, 3);
        // More than it can do.
        let few = Caps { max_copies: 2, collate: true, ..Default::default() };
        assert_eq!(Copies::plan(&options, &few), Copies { by_driver: 1, by_us: 3, collate: true, pairs: false });
    }

    #[test]
    fn collated_order_repeats_the_set() {
        let order = |copies: usize, collate: bool, pairs: bool, sides: usize| Copies { by_driver: 1, by_us: copies, collate, pairs }.order(sides);
        let some = |list: &[usize]| list.iter().map(|i| Some(*i)).collect::<Vec<_>>();
        assert_eq!(order(2, true, false, 3), some(&[0, 1, 2, 0, 1, 2]));
        assert_eq!(order(2, false, false, 3), some(&[0, 0, 1, 1, 2, 2]));
        // On both sides of the paper, a new set and a new copy start on a new sheet.
        assert_eq!(order(2, true, true, 3), [Some(0), Some(1), Some(2), None, Some(0), Some(1), Some(2)]);
        assert_eq!(order(2, false, true, 3), [Some(0), Some(1), None, Some(0), Some(1), None, Some(2), None, Some(2)]);
        assert_eq!(order(1, true, true, 3), some(&[0, 1, 2]));
    }

    #[test]
    fn sheets_leave_in_order_and_every_copy_is_printed() {
        let options = PrintOptions::default();
        let mut to = Recorder::default();
        let once = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };
        let summary = print(&options, once, 20, &|i| Some(plain(i)), &mut to).unwrap();
        assert_eq!(to.sides, (1..=20).map(|i| Some(i * 10)).collect::<Vec<_>>());
        assert_eq!((summary.pictures, summary.skipped.len(), to.begun, to.finished), (20, 0, 1, true));

        let mut to = Recorder::default();
        print(&options, Copies { by_us: 2, pairs: true, ..once }, 3, &|i| Some(plain(i)), &mut to).unwrap();
        assert_eq!(to.sides, [Some(10), Some(20), Some(30), None, Some(10), Some(20), Some(30)]);
    }

    /// The printer begins as soon as it has the first side.
    #[test]
    fn the_first_side_is_made_before_the_others() {
        let options = PrintOptions::default();
        let large = |i| Photo { full: (2400, 3200), source: Source::Memory(Arc::new(Raster::filled(2400, 3200, [i as u8; 3]))), ..plain(0) };
        let job = Job { title: "test".into(), options: &options, count: 3, photo: &|i| Some(large(i)), output: None };
        let once = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };
        let (room, over) = (Room::new(), Arc::new(AtomicBool::new(false)));
        // Without a place to wait in: nothing goes on before the message is taken.
        let (queue, ready) = mpsc::sync_channel(0);
        let maker = Maker::<Recorder> { job: &job, copies: once, sheet: Some(A4), dots: (300.0, 300.0), over: over.clone(), room: &room, queue };
        std::thread::scope(|scope| {
            scope.spawn(move || maker.make());
            let first = ready.recv();
            let made = matches!(&first, Ok(Message::Side(made, _)) if made.try_recv().is_ok());
            over.store(true, Ordering::Relaxed);
            drop(ready);
            assert!(made);
        });
    }

    #[test]
    fn several_pictures_share_a_sheet() {
        let options = PrintOptions { per_sheet: 4, ..Default::default() };
        let mut to = Recorder::default();
        let once = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };
        print(&options, once, 10, &|i| Some(plain(i)), &mut to).unwrap();
        assert_eq!(to.pictures, [4, 4, 2]);
        // The place of a broken picture goes to the next one.
        let mut to = Recorder::default();
        let summary = print(&options, once, 10, &|i| (i != 1).then(|| plain(i)), &mut to).unwrap();
        assert_eq!((to.pictures, summary.skipped), (vec![4, 4, 1], vec![1]));
    }

    #[test]
    fn skips_broken_file_and_reports_it() {
        let options = PrintOptions::default();
        let once = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };
        // Broken from the start, or gone by the time it is printed.
        for broken in [None, Some(missing())] {
            let mut to = Recorder::default();
            let photo = |i: usize| if i == 1 { broken.clone() } else { Some(plain(i)) };
            let summary = print(&options, once, 3, &photo, &mut to).unwrap();
            assert_eq!(to.sides, [Some(10), Some(30)]);
            assert_eq!((summary.skipped, summary.pictures, to.finished), (vec![1], 2, true));
        }
    }

    #[test]
    fn a_picture_missing_from_its_copies_is_reported_once() {
        let options = PrintOptions::default();
        let mut to = Recorder::default();
        let twice = Copies { by_driver: 1, by_us: 2, collate: true, pairs: false };
        let summary = print(&options, twice, 3, &|i| Some(if i == 2 { missing() } else { plain(i) }), &mut to).unwrap();
        assert_eq!((to.sides, summary.skipped, summary.pictures), (vec![Some(10), Some(20), Some(10), Some(20)], vec![2], 2));
    }

    #[test]
    fn nothing_but_broken_files_starts_no_print_job() {
        let options = PrintOptions::default();
        let once = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };
        for photo in [&(|_| None) as &(dyn Fn(usize) -> Option<Photo> + Sync), &|_| Some(missing())] {
            let mut to = Recorder::default();
            assert_eq!(print(&options, once, 3, photo, &mut to), Err(PrintError::NothingToPrint));
            assert_eq!((to.begun, to.finished), (0, false));
        }
    }

    #[test]
    fn cancel_before_start_prints_nothing() {
        let options = PrintOptions::default();
        let once = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };
        let job = Job { title: "test".into(), options: &options, count: 5, photo: &|i| Some(plain(i)), output: None };
        let mut to = Recorder::default();
        assert_eq!(send(&mut to, &job, once, &AtomicBool::new(true), &|_| {}), Err(PrintError::Cancelled));
        assert_eq!((to.begun, to.sides.len()), (0, 0));
    }

    #[test]
    fn cancel_on_the_way_and_errors_of_the_printer_withdraw_the_job() {
        let options = PrintOptions::default();
        let once = Copies { by_driver: 1, by_us: 1, collate: true, pairs: false };
        let job = Job { title: "test".into(), options: &options, count: 30, photo: &|i| Some(plain(i % 20)), output: None };
        let (mut to, cancel) = (Recorder::default(), AtomicBool::new(false));
        let result = send(&mut to, &job, once, &cancel, &|p| cancel.store(p.done >= 4, Ordering::Relaxed));
        assert_eq!((result, to.sides.len(), to.aborted, to.finished), (Err(PrintError::Cancelled), 4, true, false));

        let mut to = Recorder { fails_at: Some(2), ..Default::default() };
        let result = send(&mut to, &job, once, &AtomicBool::new(false), &|_| {});
        assert_eq!((result, to.aborted), (Err(PrintError::Printer("out of paper".into())), true));

        // The window that asks for the name of a PDF was closed.
        let mut to = Recorder { dialog_dismissed: true, ..Default::default() };
        assert_eq!(send(&mut to, &job, once, &AtomicBool::new(false), &|_| {}), Err(PrintError::Cancelled));
        assert_eq!((to.sides.len(), to.finished), (0, false));
    }

    #[test]
    fn progress_counts_pictures_and_ends_full() {
        let options = PrintOptions { per_sheet: 2, ..Default::default() };
        let seen = Mutex::new(Vec::new());
        let job = Job { title: "test".into(), options: &options, count: 5, photo: &|i| (i != 3).then(|| plain(i)), output: None };
        let twice = Copies { by_driver: 1, by_us: 2, collate: true, pairs: false };
        send(&mut Recorder::default(), &job, twice, &AtomicBool::new(false), &|p| seen.lock().unwrap().push((p.done, p.total))).unwrap();
        let seen = seen.into_inner().unwrap();
        assert!(seen.is_sorted() && seen.last() == Some(&(10, 10)), "{seen:?}");
    }

    #[test]
    fn a_turned_and_cut_picture_lands_the_right_way_round() {
        // Left to right 10 to 240 in red, top to bottom in green.
        let mut r = Raster::filled(240, 120, [0, 0, 0]);
        (0..120).for_each(|y| (0..240).for_each(|x| r.set(x, y, [(10 + x * 23 / 24) as u8, 2 * y as u8, 77])));
        let photo = Photo { full: (240, 120), source: Source::Memory(Arc::new(r)), dpi: None, edit: Edit::UNTOUCHED };
        // A quarter clockwise: what was on the left is on top, what was at the bottom is on the left.
        let place = Placed { index: 0, rect: Rect { x: 25.0, y: 35.0, w: 60.0, h: 100.0 }, turned: true, crop: Rect { x: 0.25, y: 0.0, w: 0.5, h: 0.6 } };
        let dib = picture(&photo, &place, (5.0, 5.0), (50.8, 50.8), 50.8, true).unwrap();
        // In dots of the printer, from the corner it can reach.
        assert_eq!(dib.place, Spot { x: 40, y: 60, across: 120, down: 200, turned: true });
        let near = |at: [u8; 3], want: [u8; 3]| assert!((0..3).all(|c| at[c].abs_diff(want[c]) < 8), "{at:?} is not {want:?}");
        // Shown are columns 60 to 180 and rows 0 to 72.
        near(dib.rgb(dib.w - 1, 0), [67, 0, 77]);
        near(dib.rgb(0, 0), [67, 142, 77]);
        near(dib.rgb(dib.w - 1, dib.h - 1), [182, 0, 77]);
        // Its rows from the top, for those who take it like that.
        let rows: Vec<&[u8]> = dib.rows().collect();
        assert_eq!((rows.len(), rows[0].len()), (dib.h, dib.w * 3));
        near(std::array::from_fn(|c| rows[0][dib.w * 3 - 1 - c]), [67, 0, 77]);
        let grey = picture(&photo, &place, (5.0, 5.0), (50.8, 50.8), 50.8, false).unwrap();
        assert!(grey.grey && grey.rgb(3, 3)[0] == grey.rgb(3, 3)[2]);
        assert!(grey.rows().all(|row| row.len() == grey.w));
    }
}
