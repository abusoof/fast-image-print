//! The window: tells the photos and the printer what the user does, and shows what comes of it.
//! Everything here runs on the window's thread, and nothing here takes long: opening, drawing,
//! printing and asking printers happen on other threads, which [`post`] what they have found.

/// Made from the files in `ui`.
pub mod window {
    slint::include_modules!();
}

mod editor;
mod jobs;
mod list;

use crate::batch::{Batch, Last, Order, Status, page_at};
use crate::decode::Source;
use crate::detect;
use crate::i18n::Lang;
use crate::layout::{Fit, Orient};
use crate::pipeline::Mode;
use crate::print::{Caps, PrintError, PrintOptions, Printer, Quality, Sides, Summary, capabilities, native_dialog};
use crate::raster::Raster;
use crate::settings::Settings;
use crate::shell::{middle_of_screen, paste, pick_folder, pick_images, system_is_arabic, wear_icon};
use crate::workers::{Latest, Single, Workers, step_back};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, Global, Image, Model, ModelRc, PhysicalPosition, PhysicalSize, PlatformError, Rgb8Pixel, SharedPixelBuffer,
    SharedString, VecModel,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use window::{Main, Photo as Card, Saved, Setting, Tr, Ui};

/// What the list of margins offers, in millimetres, as in `strings.slint`.
const MARGINS: [f32; 7] = [0.0, 3.0, 5.0, 10.0, 15.0, 20.0, 25.0];
/// What the list of photos per sheet offers, as in `panel.slint`.
const PER_SHEET: [usize; 6] = [1, 2, 4, 6, 9, 16];
/// Windows calls A4 by this number everywhere.
const A4: i16 = 9;

struct App {
    ui: Main,
    batch: Batch,
    /// The rows of the list, one for each photo.
    cards: Rc<VecModel<Card>>,
    /// The number of the last picture ordered for each photo. Older ones come too late.
    ordered: HashMap<u64, u64>,
    /// The small pictures. Photos on the screen may show a sharper one for the time being.
    tiles: HashMap<u64, Image>,
    sharp: HashMap<u64, list::Sharp>,
    seen: list::Seen,
    /// Where each photo begins if they are shown below each other; see [`Batch::tops`].
    tops: Rc<VecModel<f32>>,
    settings: Settings,
    printers: Vec<Printer>,
    caps: Caps,
    workers: Workers,
    /// The photo that is open for editing, the room for its pictures and what draws them.
    desk: Option<editor::Desk>,
    rooms: [(f32, f32); 2],
    painter: Latest,
    /// The window of Windows that asks for files, for a name or for what the printer can do. It comes
    /// a moment after the click, and until then this window would take another one.
    question: Single,
    /// The job that is under way, and what stops it.
    job: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    /// It writes files and does not print.
    saving: bool,
    /// The window is to close when the job is done.
    closing: bool,
    said: Said,
    /// Files dropped on the window; they arrive one by one.
    dropped: Vec<PathBuf>,
    /// Where files are written, by printers too, instead of asking. For tests.
    output: Option<PathBuf>,
}

/// What the program said last. It is said again if the language changes.
enum Said {
    Nothing,
    NothingAdded,
    /// The printer did not tell what it can do.
    Silent(PrintError),
    /// Whether the printer is out of reach.
    Printed(Result<Summary, PrintError>, bool),
    /// What was written: a file, or a folder with several.
    Saved(Result<Summary, PrintError>, PathBuf, Saved),
    Closing,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.borrow_mut().as_mut().map(f))
}

/// Does something on the window's thread as soon as it can.
fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with(f);
    });
}

/// Shows the window, with the photos the program was started with, and returns when it is closed.
pub fn start() -> Result<(), PlatformError> {
    let window = open()?;
    if let Some(([x, y], [w, h])) = middle_of_screen((window.get_wide(), window.get_high())) {
        window.window().set_position(PhysicalPosition::new(x, y));
        window.window().set_size(PhysicalSize::new(w as u32, h as u32));
    }
    let given: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if !given.is_empty() {
        add(given);
    }
    window.run()?;
    finish();
    Ok(())
}

/// Stops what is still being printed or saved.
pub fn finish() {
    let job = with(|app| {
        app.settings.save();
        app.job.take()
    });
    if let Some(Some((cancel, thread))) = job {
        cancel.store(true, Ordering::Relaxed);
        let _ = thread.join();
    }
}

/// Adds photos and folders of photos.
pub fn add(paths: Vec<PathBuf>) {
    with(|app| app.gather(paths));
}

/// Writes this file from now on, instead of asking for a name.
pub fn print_to(file: PathBuf) {
    with(|app| app.output = Some(file));
}

/// Makes the window ready, but does not show it yet.
pub fn open() -> Result<Main, PlatformError> {
    // Whoever has made these threads already keeps them.
    let _ = rayon::ThreadPoolBuilder::new().start_handler(|_| step_back()).build_global();
    let ui = Main::new()?;
    let settings = Settings::load();
    let (cards, tops) = (Rc::new(VecModel::default()), Rc::new(VecModel::default()));
    let state = Ui::get(&ui);
    state.set_photos(ModelRc::from(cards.clone()));
    state.set_tops(ModelRc::from(tops.clone()));
    state.set_view(settings.view as i32);
    state.set_version(env!("CARGO_PKG_VERSION").into());
    Tr::get(&ui).set_ar(settings.language.map_or_else(system_is_arabic, |l| l == Lang::Ar));
    connect(&ui);
    let mut batch = Batch::default();
    batch.mode = settings.mode;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let app = App {
        ui: ui.clone_strong(),
        batch,
        cards,
        ordered: HashMap::new(),
        tiles: HashMap::new(),
        sharp: HashMap::new(),
        seen: list::Seen::default(),
        tops,
        settings,
        printers: Vec::new(),
        caps: Caps::default(),
        workers: Workers::new(threads),
        desk: None,
        rooms: [(0.0, 0.0); 2],
        painter: Latest::new(),
        question: Single::default(),
        job: None,
        saving: false,
        closing: false,
        said: Said::Nothing,
        dropped: Vec::new(),
        output: None,
    };
    app.show_options();
    app.find_printers();
    // The first photo is not to wait for this.
    app.workers.later(detect::prepare);
    APP.with(|a| *a.borrow_mut() = Some(app));
    Ok(ui)
}

fn connect(ui: &Main) {
    let state = Ui::get(ui);
    state.on_add_photos(|| {
        with(|app| {
            let kind = match app.lang() {
                Lang::Ar => "الصور",
                Lang::En => "Photos",
            };
            app.ask(move |owner| pick_images(owner, kind))
        });
    });
    state.on_add_folder(|| {
        with(|app| app.ask(pick_folder));
    });
    state.on_paste(|| {
        with(|app| app.workers.now(|| list::post_photos(paste())));
    });
    state.on_set_view(|view| {
        with(|app| app.set_view(view));
    });
    state.on_seen(|first, last, width, height| {
        let place = |i: i32| i.max(0) as usize;
        with(|app| app.see(list::Seen { first: place(first), last: place(last), room: (width, height) }));
    });
    state.on_page_at(|y, width, around| with(|app| page_at(&app.tops.iter().collect::<Vec<_>>(), y, width, around)).unwrap_or(0) as i32);
    state.on_shift(|id, to| {
        with(|app| app.shift(id as u64, to.max(0) as usize));
    });
    state.on_sort(|by| {
        with(|app| app.sort([Order::Name, Order::Date, Order::Reverse, Order::Added][by.clamp(0, 3) as usize]));
    });
    state.on_set_mode(|mode| {
        with(|app| app.set_mode([Mode::Auto, Mode::Manual, Mode::Off][mode.clamp(0, 2) as usize]));
    });
    state.on_set_language(|ar| {
        with(|app| app.set_language(if ar { Lang::Ar } else { Lang::En }));
    });
    state.on_tick(|id, on| {
        with(|app| app.tick(|photo| photo == id as u64, on));
    });
    state.on_tick_all(|on| {
        with(|app| app.tick(|_| true, on));
    });
    state.on_turn(|id| {
        with(|app| app.turn(id as u64));
    });
    state.on_remove(|id| {
        with(|app| app.remove(|photo| photo == id as u64));
    });
    state.on_remove_all(|| {
        with(|app| app.remove(|_| true));
    });
    state.on_undo(|| {
        with(App::undo);
    });
    state.on_edit(|id| {
        with(|app| {
            if let Some(i) = app.batch.index(id as u64) {
                app.open_editor(i);
            }
        });
    });
    state.on_review(|| {
        with(App::review);
    });
    editor::connect(&window::Editor::get(ui));
    state.on_set_range(|text| {
        with(|app| app.set_range(&text));
    });
    state.on_choose(|what, value| {
        with(|app| app.choose(what, value.max(0) as usize));
    });
    state.on_properties(|| {
        with(App::properties);
    });
    state.on_print(|| {
        with(App::print);
    });
    state.on_save(|pdf| {
        with(|app| app.save(pdf));
    });
    state.on_show_saved(|| {
        with(|app| app.show_saved());
    });
    state.on_cancel(|| {
        with(|app| app.cancel());
    });
    let texts = Tr::get(ui);
    let lang = |ar| if ar { Lang::Ar } else { Lang::En };
    let number = |n: i32| n.max(0) as usize;
    texts.on_photos(move |ar, n| lang(ar).photos(number(n)).into());
    texts.on_print_pages(move |ar, n| lang(ar).print_pages(number(n)).into());
    texts.on_preparing(move |ar, done, all| lang(ar).preparing(number(done), number(all)).into());
    texts.on_sending(move |ar, done, all| lang(ar).sending(number(done), number(all)).into());
    texts.on_saving(move |ar, done, all| lang(ar).saving(number(done), number(all)).into());
    texts.on_to_review(move |ar, n| lang(ar).to_review(number(n)).into());
    texts.on_removed(move |ar, n| lang(ar).removed(number(n)).into());

    ui.window().on_close_requested(|| with(App::close).unwrap_or(CloseRequestResponse::HideWindow));
    let dressed = Cell::new(false);
    ui.window().on_winit_window_event(move |_, event| {
        if !dressed.replace(true) {
            post(|app| wear_icon(app.handle()));
        }
        match event {
            WindowEvent::HoveredFile(_) => post(|app| Ui::get(&app.ui).set_dropping(true)),
            WindowEvent::HoveredFileCancelled => post(|app| Ui::get(&app.ui).set_dropping(false)),
            WindowEvent::DroppedFile(path) => {
                let path = path.clone();
                post(move |app| app.drop(path));
            }
            // A printer may have been switched on meanwhile.
            WindowEvent::Focused(true) => post(|app| app.find_printers()),
            WindowEvent::ScaleFactorChanged { .. } => post(|app| {
                app.draw_all();
                app.paint();
            }),
            _ => {}
        }
        EventResult::Propagate
    });
}

impl App {
    fn state(&self) -> Ui<'_> {
        Ui::get(&self.ui)
    }

    fn lang(&self) -> Lang {
        if Tr::get(&self.ui).get_ar() { Lang::Ar } else { Lang::En }
    }

    fn set_language(&mut self, lang: Lang) {
        Tr::get(&self.ui).set_ar(lang == Lang::Ar);
        self.settings.language = Some(lang);
        for i in 0..self.batch.items.len() {
            if self.batch.status(i) == Status::Broken {
                self.show(i, None);
            }
        }
        self.show_printer();
        self.say();
    }

    /// What Windows calls the window by; 0 if there is none.
    fn handle(&self) -> isize {
        let handle = self.ui.window().with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        });
        handle.flatten().unwrap_or(0)
    }

    /// Brings all the numbers in the window up to date.
    fn count(&self) {
        let states: Vec<Status> = (0..self.batch.items.len()).map(|i| self.batch.status(i)).collect();
        let on = |wanted: &dyn Fn(Status) -> bool| self.batch.items.iter().zip(&states).filter(|(item, status)| item.on && wanted(**status)).count();
        let chosen = on(&|s| s != Status::Broken);
        let state = self.state();
        state.set_waiting(states.iter().filter(|s| **s == Status::Waiting).count() as i32);
        state.set_chosen(chosen as i32);
        state.set_doubtful(on(&|s| s == Status::Doubtful) as i32);
        state.set_pages(chosen.div_ceil(self.settings.print.per_sheet) as i32);
        let last = self.batch.last();
        state.set_removed(if let Last::Removed(n) = last { n as i32 } else { 0 });
        state.set_moved(last == Last::Moved);
        state.set_range(self.batch.range().into());
        state.set_range_error(SharedString::new());
        let tops = self.batch.tops();
        if !self.tops.iter().eq(tops.iter().copied()) {
            state.set_tallest(tops.windows(2).map(|t| t[1] - t[0]).fold(0.0, f32::max));
            self.tops.set_vec(tops);
        }
    }

    // ---- The printer --------------------------------------------------------------------------

    fn find_printers(&self) {
        std::thread::spawn(|| {
            let printers = crate::print::list();
            post(move |app| app.use_printers(printers));
        });
    }

    fn use_printers(&mut self, printers: Vec<Printer>) {
        if printers == self.printers {
            return;
        }
        self.printers = printers;
        let has = |wanted: &dyn Fn(&Printer) -> bool| self.printers.iter().find(|p| wanted(p)).map(|p| p.name.clone());
        let chosen = &self.settings.print.printer;
        let name = has(&|p| p.name == *chosen).or_else(|| has(&|p| p.is_default)).or_else(|| has(&|_| true));
        self.settings.print.printer = name.unwrap_or_default();
        self.state().set_printers(names(self.printers.iter().map(|p| &p.name)));
        self.show_options();
        self.ask_printer();
    }

    /// Finds out what the chosen printer can do.
    fn ask_printer(&self) {
        let name = self.settings.print.printer.clone();
        if !name.is_empty() {
            std::thread::spawn(move || {
                let caps = capabilities(&name);
                post(move |app| app.know_printer(name, caps));
            });
        }
    }

    fn know_printer(&mut self, name: String, caps: Result<Caps, PrintError>) {
        if name != self.settings.print.printer {
            return;
        }
        self.caps = match caps {
            Ok(caps) => caps,
            Err(error) => {
                self.said = Said::Silent(error);
                self.say();
                Caps::default()
            }
        };
        let (caps, print) = (&self.caps, &mut self.settings.print);
        let has = |id: i16| caps.papers.iter().any(|p| p.id == id);
        print.paper = print.paper.filter(|p| has(*p)).or(Some(A4).filter(|p| has(*p))).or(caps.paper);
        print.tray = print.tray.filter(|t| caps.trays.iter().any(|k| k.id as i16 == *t));
        print.media = print.media.filter(|m| caps.media.iter().any(|k| k.id == *m));
        self.show_printer();
    }

    /// Shows what the printer can do.
    fn show_printer(&self) {
        let auto = Tr::get(&self.ui).get_automatic().to_string();
        let (state, caps) = (self.state(), &self.caps);
        state.set_papers(names(caps.papers.iter().map(|p| &p.name)));
        state.set_trays(names([&auto].into_iter().chain(caps.trays.iter().map(|k| &k.name))));
        state.set_media(names([&auto].into_iter().chain(caps.media.iter().map(|k| &k.name))));
        state.set_can_colour(caps.colour);
        state.set_can_duplex(caps.duplex);
        self.show_options();
    }

    /// Shows the present options in the panel.
    fn show_options(&self) {
        let (state, print, caps) = (self.state(), &self.settings.print, &self.caps);
        let place = |at: Option<usize>| at.map_or(-1, |i| i as i32);
        // The first entry of these lists leaves it to the printer.
        let kind = |at: Option<usize>| at.map_or(0, |i| i as i32 + 1);
        let printer = self.printers.iter().position(|p| p.name == print.printer);
        state.set_printer(place(printer));
        state.set_offline(printer.is_some_and(|i| self.printers[i].offline));
        state.set_paper(place(caps.papers.iter().position(|p| Some(p.id) == print.paper)));
        state.set_tray(kind(caps.trays.iter().position(|k| Some(k.id as i16) == print.tray)));
        state.set_medium(kind(caps.media.iter().position(|k| Some(k.id) == print.media)));
        state.set_mode(self.batch.mode as i32);
        state.set_copies(print.copies as i32);
        state.set_orient(print.orient as i32);
        state.set_colour(!print.colour as i32);
        state.set_quality(print.quality as i32);
        state.set_sides(print.sides as i32);
        state.set_fit(print.fit as i32);
        state.set_collate(!print.collate as i32);
        let nearest = |x: f32| (0..MARGINS.len()).min_by(|&a, &b| (MARGINS[a] - x).abs().total_cmp(&(MARGINS[b] - x).abs()));
        state.set_margin(place(nearest(print.margin)));
        state.set_per_sheet(place(PER_SHEET.iter().position(|n| *n == print.per_sheet)));
        self.count();
    }

    fn choose(&mut self, what: Setting, value: usize) {
        let (print, caps) = (&mut self.settings.print, &self.caps);
        match what {
            Setting::Printer => {
                if let Some(printer) = self.printers.get(value)
                    && printer.name != print.printer
                {
                    // Trays and kinds of paper have other numbers there.
                    let print = PrintOptions { tray: None, media: None, ..print.clone() };
                    self.settings.print = PrintOptions { printer: printer.name.clone(), ..print };
                    self.ask_printer();
                }
            }
            Setting::Copies => print.copies = value.clamp(1, 999) as u32,
            Setting::Paper => print.paper = caps.papers.get(value).map(|p| p.id),
            Setting::Orient => print.orient = [Orient::Auto, Orient::Portrait, Orient::Landscape][value.min(2)],
            Setting::Colour => print.colour = value == 0,
            Setting::Quality => print.quality = [Quality::Draft, Quality::Normal, Quality::High][value.min(2)],
            Setting::Sides => print.sides = [Sides::One, Sides::LongEdge, Sides::ShortEdge][value.min(2)],
            Setting::PerSheet => print.per_sheet = PER_SHEET[value.min(PER_SHEET.len() - 1)],
            Setting::Fit => print.fit = [Fit::Fit, Fit::Fill, Fit::Actual][value.min(2)],
            Setting::Tray => print.tray = value.checked_sub(1).and_then(|i| caps.trays.get(i)).map(|k| k.id as i16),
            Setting::Medium => print.media = value.checked_sub(1).and_then(|i| caps.media.get(i)).map(|k| k.id),
            Setting::Margin => print.margin = MARGINS[value.min(MARGINS.len() - 1)],
            Setting::Collate => print.collate = value == 0,
        }
        self.show_options();
    }

    /// Opens the window that the printer's driver brings along.
    fn properties(&mut self) {
        let (owner, mut print) = (self.handle(), self.settings.print.clone());
        self.question.run(move || {
            let done = native_dialog(owner, &mut print);
            post(move |app| match done {
                Ok(true) if print.printer == app.settings.print.printer => {
                    app.settings.print = print;
                    app.show_options();
                }
                Ok(_) | Err(PrintError::Cancelled) => {}
                Err(error) => {
                    app.said = Said::Silent(error);
                    app.say();
                }
            });
        });
    }
}

/// Nothing for photos that were pasted.
fn file_name(source: &Source) -> String {
    match source {
        Source::File(path) => path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        Source::Memory(_) => String::new(),
    }
}

fn pixels(picture: &Raster) -> SharedPixelBuffer<Rgb8Pixel> {
    SharedPixelBuffer::clone_from_slice(&picture.px, picture.w as u32, picture.h as u32)
}

fn names<'a>(all: impl Iterator<Item = &'a String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from_iter(all.map(SharedString::from)))
}
