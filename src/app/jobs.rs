//! Printing and saving: one job at a time, on a thread of its own, and what is said about it.

use super::window::{Saved, Tr};
use super::{App, Said, post};
use crate::decode::Source;
use crate::print::{Job, PrintError, Progress, list, run, save_pdf, save_pictures, spare};
use crate::shell::{pick_name, show, today};
use slint::{CloseRequestResponse, Global};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Width and height of an A4 sheet in millimetres.
const A4: (f32, f32) = (210.0, 297.0);

/// Where the finished photos go.
enum Goal {
    Printer,
    Pdf(PathBuf),
    /// The name for a single picture, which gets numbers if there are several.
    Pictures(PathBuf),
}

impl App {
    pub(super) fn print(&mut self) {
        if !self.settings.print.printer.is_empty() {
            self.begin(Goal::Printer);
        }
    }

    /// Asks for a name and saves the photos under it: as one PDF or each as a picture.
    pub(super) fn save(&mut self, pdf: bool) {
        if self.job.is_some() || self.batch.to_print().is_empty() {
            return;
        }
        let goal = if pdf { Goal::Pdf } else { Goal::Pictures };
        if let Some(file) = self.output.clone() {
            return self.begin(goal(file));
        }
        let (owner, name) = (self.handle(), self.lang().file_name(&today()));
        self.question.run(move || {
            if let Some(file) = pick_name(owner, &name, if pdf { "pdf" } else { "jpg" }) {
                post(move |app| app.begin(goal(file)));
            }
        });
    }

    fn begin(&mut self, goal: Goal) {
        let photos = self.batch.to_print();
        if self.job.is_some() || photos.is_empty() {
            return;
        }
        self.settings.save();
        self.said = Said::Nothing;
        self.say();
        self.saving = !matches!(goal, Goal::Printer);
        let state = self.state();
        state.set_done(0);
        state.set_total(photos.len() as i32);
        state.set_saving(self.saving);
        state.set_printing(true);
        let (options, output) = (self.settings.print.clone(), self.output.clone());
        let paper = self.caps.papers.iter().find(|p| Some(p.id) == options.paper).map_or(A4, |p| (p.w, p.h));
        let title = Tr::get(&self.ui).get_name().to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let sources: Vec<PathBuf> = self.batch.items.iter().filter_map(|item| file(&item.source)).collect();
        let thread = std::thread::spawn(move || {
            let photo = |i: usize| photos[i].photo(&stop);
            let job = Job { title, options: &options, count: photos.len(), photo: &photo, output };
            let progress = |p: Progress| {
                post(move |app| {
                    app.state().set_done(p.done as i32);
                    app.state().set_total(p.total as i32);
                });
            };
            let done = catch_unwind(AssertUnwindSafe(|| match &goal {
                Goal::Printer => {
                    let done = run(&job, &stop, &progress);
                    Said::Printed(done, list().iter().any(|p| p.name == options.printer && p.offline))
                }
                Goal::Pdf(to) => Said::Saved(save_pdf(&job, paper, to, &stop, &progress), to.clone(), Saved::File),
                Goal::Pictures(to) if job.count == 1 => {
                    let to = spare(to, &sources);
                    Said::Saved(save_pictures(&job, &to, &stop, &progress), to, Saved::File)
                }
                Goal::Pictures(to) => {
                    let folder = to.parent().unwrap_or(to).to_path_buf();
                    Said::Saved(save_pictures(&job, to, &stop, &progress), folder, Saved::Folder)
                }
            }));
            let unexpected = Err(PrintError::Printer(String::new()));
            let done = done.unwrap_or(match goal {
                Goal::Printer => Said::Printed(unexpected, false),
                Goal::Pdf(to) | Goal::Pictures(to) => Said::Saved(unexpected, to, Saved::Nothing),
            });
            post(move |app| app.end(done));
        });
        self.job = Some((cancel, thread));
    }

    fn end(&mut self, said: Said) {
        self.job = None;
        self.said = said;
        self.say();
        self.state().set_printing(false);
        if self.closing {
            let _ = slint::quit_event_loop();
        }
    }

    pub(super) fn cancel(&self) {
        self.job.iter().for_each(|(cancel, _)| cancel.store(true, Ordering::Relaxed));
    }

    pub(super) fn say(&self) {
        let lang = self.lang();
        let cancelled = |error: &PrintError| *error == PrintError::Cancelled;
        let (text, bad) = match &self.said {
            Said::Nothing => (String::new(), false),
            Said::NothingAdded => (lang.nothing_added(), false),
            Said::Silent(error) => (lang.printer_silent(error), true),
            Said::Printed(Ok(done), offline) => (lang.sent(done.pictures, done.skipped.len(), *offline), false),
            Said::Printed(Err(error), _) => (lang.print_error(error), !cancelled(error)),
            Said::Saved(Ok(done), place, _) => (lang.saved(done.pictures, done.skipped.len(), &name(place)), false),
            Said::Saved(Err(error), ..) => (lang.save_error(error), !cancelled(error)),
            Said::Closing => (lang.closing(self.saving), false),
        };
        let state = self.state();
        state.set_message(text.into());
        state.set_message_bad(bad);
        state.set_saved(if let Said::Saved(Ok(_), _, what) = &self.said { *what } else { Saved::Nothing });
    }

    /// Opens what was saved last.
    pub(super) fn show_saved(&self) {
        if let Said::Saved(Ok(_), place, _) = &self.said {
            let place = place.clone();
            std::thread::spawn(move || show(&place));
        }
    }

    /// The user closes the window. Pages on their way are not simply dropped.
    pub(super) fn close(&mut self) -> CloseRequestResponse {
        if self.job.is_some() && !self.closing {
            self.closing = true;
            self.said = Said::Closing;
            self.say();
            return CloseRequestResponse::KeepWindowShown;
        }
        CloseRequestResponse::HideWindow
    }
}

/// How a file or folder is called; the root of a disk by its letter.
fn name(place: &Path) -> String {
    place.file_name().unwrap_or(place.as_os_str()).to_string_lossy().into_owned()
}

fn file(source: &Source) -> Option<PathBuf> {
    match source {
        Source::File(path) => Some(path.clone()),
        Source::Memory(_) => None,
    }
}
