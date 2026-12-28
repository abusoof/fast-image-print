//! The list: a row for every photo, their order, and pictures of them as sharp as they are shown.

use super::window::{Photo as Card, Status as Shown};
use super::{App, Said, file_name, pixels, post};
use crate::batch::{Order, Status, Work, order, preview};
use crate::decode::Source;
use crate::pipeline::Mode;
use crate::settings::LARGEST;
use crate::shell::expand;
use slint::{ComponentHandle, Image, Model};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Largest size of the pictures that every photo has all the time, in units of the window.
const TILE: (f32, f32) = (220.0, 274.0);

/// Which photos are on the screen or close to it, and the room for the picture of each.
#[derive(Clone, Copy, PartialEq, Default)]
pub(super) struct Seen {
    pub first: usize,
    pub last: usize,
    pub room: (f32, f32),
}

/// A picture that was ordered for a photo on the screen.
pub(super) struct Sharp {
    room: (usize, usize),
    unwanted: Arc<AtomicBool>,
}

impl Drop for Sharp {
    fn drop(&mut self) {
        self.unwanted.store(true, Ordering::Relaxed);
    }
}

impl App {
    /// Lets the user choose files in a window of Windows.
    pub(super) fn ask<R: Into<Option<Vec<PathBuf>>>>(&self, choose: impl FnOnce(isize) -> R + Send + 'static) {
        let owner = self.handle();
        self.question.run(move || {
            if let Some(files) = choose(owner).into()
                && !files.is_empty()
            {
                post_photos(files.into_iter().map(Source::File).collect());
            }
        });
    }

    pub(super) fn drop(&mut self, path: PathBuf) {
        self.state().set_dropping(false);
        self.dropped.push(path);
        if self.dropped.len() == 1 {
            // The others of the same drop are already waiting in line.
            post(|app| {
                let paths = std::mem::take(&mut app.dropped);
                app.gather(paths);
            });
        }
    }

    /// Adds the photos among these files and in these folders.
    pub(super) fn gather(&mut self, paths: Vec<PathBuf>) {
        self.workers.now(move || post_photos(expand(&paths).into_iter().map(Source::File).collect()));
    }

    fn add(&mut self, photos: Vec<Source>) {
        self.said = if photos.is_empty() { Said::NothingAdded } else { Said::Nothing };
        self.say();
        let work = self.batch.add(photos);
        self.follow();
        self.look(work);
    }

    fn look(&self, work: Vec<Work>) {
        for work in work {
            self.workers.later(move || {
                work.run();
                let id = work.id;
                post(move |app| {
                    if let Some(i) = app.batch.index(id) {
                        app.draw(i);
                        app.count();
                        // There may be a next photo now.
                        app.show_desk();
                    }
                });
            });
        }
    }

    /// Makes the rows follow the batch: photos were added, removed or brought back, or went to other
    /// places.
    fn follow(&mut self) {
        let ids: HashSet<u64> = self.batch.items.iter().map(|item| item.id).collect();
        for i in (0..self.cards.row_count()).rev() {
            if self.cards.row_data(i).is_some_and(|card| !ids.contains(&(card.id as u64))) {
                self.cards.remove(i);
            }
        }
        self.tiles.retain(|id, _| ids.contains(id));
        self.sharp.retain(|id, _| ids.contains(id));
        for i in 0..self.batch.items.len() {
            let is_here = |row: &usize| self.cards.row_data(*row).is_some_and(|card| card.id as u64 == self.batch.items[i].id);
            match (i..self.cards.row_count()).find(is_here) {
                Some(row) if row == i => {}
                Some(row) => {
                    let card = self.cards.remove(row);
                    self.cards.insert(i, card);
                }
                None => {
                    self.cards.insert(i, self.card(i, Image::default()));
                    self.draw(i);
                }
            }
        }
        self.count();
        self.sharpen();
        self.show_desk();
    }

    fn card(&self, i: usize, picture: Image) -> Card {
        let item = &self.batch.items[i];
        let name = file_name(&item.source);
        let why = match item.study.known() {
            Some(Err(error)) => self.lang().decode_error(&error, &name),
            _ => String::new(),
        };
        let status = match self.batch.status(i) {
            Status::Broken => Shown::Broken,
            // Nothing can be said before there is something to see.
            _ if picture.size().width == 0 => Shown::Waiting,
            Status::Waiting => Shown::Waiting,
            Status::Cropped => Shown::Cropped,
            Status::Whole => Shown::Whole,
            Status::Doubtful => Shown::Doubtful,
            Status::ByHand => Shown::ByHand,
            Status::Plain => Shown::Plain,
        };
        Card { id: item.id as i32, name: name.into(), picture, on: item.on, status, why: why.into() }
    }

    /// Brings a row up to date, with a new picture if there is one.
    pub(super) fn show(&self, i: usize, picture: Option<Image>) {
        if let Some(row) = self.cards.row_data(i) {
            self.cards.set_row_data(i, self.card(i, picture.unwrap_or(row.picture)));
        }
    }

    /// Orders a new picture of a photo as it will be printed.
    pub(super) fn draw(&mut self, i: usize) {
        let (Some(Ok(known)), Some(edit)) = (self.batch.items[i].study.known(), self.batch.edit(i)) else {
            return self.show(i, None);
        };
        let item = &self.batch.items[i];
        let (id, source) = (item.id, item.source.clone());
        // It shows the photo as it was.
        self.sharp.remove(&id);
        let order = self.ordered.entry(id).or_default();
        *order += 1;
        let order = *order;
        let (w, h) = self.pixels(TILE);
        self.workers.now(move || {
            let Some(picture) = preview(&source, &known, &edit, w, h) else { return };
            let picture = pixels(&picture);
            post(move |app| {
                if let Some(i) = app.batch.index(id)
                    && app.ordered.get(&id) == Some(&order)
                {
                    let picture = Image::from_rgb8(picture);
                    app.tiles.insert(id, picture.clone());
                    app.show(i, Some(picture));
                    app.sharpen();
                }
            });
        });
    }

    pub(super) fn draw_all(&mut self) {
        for i in 0..self.batch.items.len() {
            self.draw(i);
        }
    }

    fn pixels(&self, (w, h): (f32, f32)) -> (usize, usize) {
        let scale = self.ui.window().scale_factor();
        ((w * scale).round() as usize, (h * scale).round() as usize)
    }

    /// The list shows other photos now, or in another size.
    pub(super) fn see(&mut self, seen: Seen) {
        if self.seen != seen {
            self.seen = seen;
            self.sharpen();
        }
    }

    /// Gives the photos on the screen pictures as sharp as they can be there. The others go back to
    /// their small ones, as large ones of all would fill the memory.
    pub(super) fn sharpen(&mut self) {
        let Seen { first, last, room } = self.seen;
        let (room, tile, count) = (self.pixels(room), self.pixels(TILE), self.batch.items.len());
        let from = first.min(count);
        let to = if room.0 > tile.0 || room.1 > tile.1 { (last + 1).clamp(from, count) } else { from };
        let near: HashSet<u64> = self.batch.items[from..to].iter().map(|item| item.id).collect();
        let far: Vec<u64> = self.sharp.keys().filter(|id| !near.contains(id)).copied().collect();
        for id in far {
            self.sharp.remove(&id);
            if let (Some(i), Some(tile)) = (self.batch.index(id), self.tiles.get(&id)) {
                self.show(i, Some(tile.clone()));
            }
        }
        for i in from..to {
            let item = &self.batch.items[i];
            let id = item.id;
            // What is there only has another size, or nothing is there yet.
            if self.sharp.get(&id).is_some_and(|sharp| sharp.room == room) || !self.tiles.contains_key(&id) {
                continue;
            }
            let (Some(Ok(known)), Some(edit)) = (item.study.known(), self.batch.edit(i)) else { continue };
            let (source, unwanted) = (item.source.clone(), Arc::new(AtomicBool::new(false)));
            self.sharp.insert(id, Sharp { room, unwanted: unwanted.clone() });
            self.workers.now(move || {
                if unwanted.load(Ordering::Relaxed) {
                    return;
                }
                let Some(picture) = preview(&source, &known, &edit, room.0, room.1) else { return };
                let picture = pixels(&picture);
                post(move |app| {
                    if let Some(i) = app.batch.index(id)
                        && !unwanted.load(Ordering::Relaxed)
                    {
                        app.show(i, Some(Image::from_rgb8(picture)));
                    }
                });
            });
        }
    }

    pub(super) fn set_view(&mut self, view: i32) {
        self.settings.view = (view.max(0) as usize).min(LARGEST);
        self.state().set_view(self.settings.view as i32);
    }

    pub(super) fn set_mode(&mut self, mode: Mode) {
        self.batch.mode = mode;
        self.settings.mode = mode;
        self.state().set_mode(mode as i32);
        self.draw_all();
        self.count();
    }

    pub(super) fn turn(&mut self, id: u64) {
        if let Some(i) = self.batch.index(id) {
            self.batch.turn(i);
            self.draw(i);
            self.count();
        }
    }

    pub(super) fn tick(&mut self, which: impl Fn(u64) -> bool, on: bool) {
        for i in 0..self.batch.items.len() {
            let item = &mut self.batch.items[i];
            if item.on != on && which(item.id) {
                item.on = on;
                self.show(i, None);
            }
        }
        self.count();
    }

    pub(super) fn set_range(&mut self, text: &str) {
        let lang = self.lang();
        match self.batch.set_range(text) {
            Ok(()) => {
                for i in 0..self.batch.items.len() {
                    if self.cards.row_data(i).is_some_and(|c| c.on != self.batch.items[i].on) {
                        self.show(i, None);
                    }
                }
                self.count();
            }
            Err(error) => self.state().set_range_error(lang.range_error(error).into()),
        }
    }

    pub(super) fn remove(&mut self, which: impl Fn(u64) -> bool) {
        self.batch.remove(|item| which(item.id));
        self.follow();
    }

    /// Puts a photo before the one that is at `to` now, or at the end.
    pub(super) fn shift(&mut self, id: u64, to: usize) {
        if self.batch.shift(id, to) {
            self.follow();
        }
    }

    pub(super) fn sort(&mut self, by: Order) {
        let photos: Vec<(u64, Source)> = self.batch.items.iter().map(|item| (item.id, item.source.clone())).collect();
        self.workers.now(move || {
            let ids = order(&photos, by);
            post(move |app| {
                if app.batch.reorder(&ids) {
                    app.follow();
                }
            });
        });
    }

    pub(super) fn undo(&mut self) {
        let work = self.batch.undo();
        self.follow();
        self.look(work);
    }
}

pub(super) fn post_photos(photos: Vec<Source>) {
    post(move |app| app.add(photos));
}
