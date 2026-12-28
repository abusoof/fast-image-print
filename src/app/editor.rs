//! The editor: one photo with the outline of its sheet, and beside it what will be printed.

use super::window::{Editor, Spot, Tool};
use super::{App, file_name, pixels, post, with};
use crate::batch::Status;
use crate::decode::decode;
use crate::enhance::Look;
use crate::geometry::{Pt, pt};
use crate::pipeline::{Edit, Mode, render};
use crate::raster::Raster;
use slint::{ComponentHandle, Global, Image, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::fmt::Write;
use std::sync::Arc;

/// Long side of the copy that is edited, large enough for the magnifier.
const SHARP: usize = 2400;

/// The photo that is open.
pub(super) struct Desk {
    id: u64,
    /// What the window shows. It is done to the photo as well, unless it is only a suggestion.
    edit: Edit,
    /// The small copy at first, a sharp one as soon as it is there.
    photo: Option<Arc<Raster>>,
    /// How the photo was shown last.
    shown: Option<View>,
}

/// All that the picture of the photo depends on.
#[derive(Clone, Copy, PartialEq)]
struct View {
    turns: u8,
    detail: usize,
    room: (usize, usize),
}

/// The pictures of the photo: one of the size of its room and one for the magnifier.
type Pictures = [SharedPixelBuffer<Rgb8Pixel>; 2];

pub(super) fn connect(editor: &Editor) {
    editor.on_pull(|handle, x, y| {
        with(|app| app.change(|edit| edit.pull(handle.clamp(0, 7) as usize, pt(x, y))));
    });
    editor.on_find_sheet(|| {
        with(|app| {
            let crop = app.suggested().and_then(|edit| edit.crop);
            app.change(|edit| replace(&mut edit.crop, crop));
        });
    });
    editor.on_whole_photo(|| {
        with(|app| app.change(|edit| replace(&mut edit.crop, None)));
    });
    editor.on_turn(|| {
        with(|app| {
            app.change(|edit| {
                edit.turns = (edit.turns + 1) % 4;
                true
            })
        });
    });
    editor.on_set(|tool, value| {
        with(|app| {
            app.change(|edit| match tool {
                Tool::Look => replace(&mut edit.look, LOOKS[(value as usize).min(LOOKS.len() - 1)]),
                Tool::Shadow => replace(&mut edit.shadow, value),
                Tool::Brightness => replace(&mut edit.brightness, value),
                Tool::Contrast => replace(&mut edit.contrast, value),
            })
        });
    });
    editor.on_use_for_all(|| {
        with(App::use_for_all);
    });
    editor.on_apply(|| {
        with(|app| app.change(|_| true));
    });
    editor.on_reset(|| {
        with(App::reset);
    });
    editor.on_go(|step| {
        with(|app| app.go(step as isize));
    });
    editor.on_close(|| {
        with(App::close_editor);
    });
    editor.on_resized(|photo, result, height| {
        with(|app| {
            app.rooms = [(photo, height), (result, height)];
            app.paint();
        });
    });
}

/// In the order of `Tr.looks`.
const LOOKS: [Look; 4] = [Look::Clean, Look::Original, Look::Gray, Look::BlackWhite];

/// Sets something and tells whether it was different before.
fn replace<T: PartialEq>(old: &mut T, new: T) -> bool {
    let changed = *old != new;
    *old = new;
    changed
}

impl App {
    pub(super) fn open_editor(&mut self, i: usize) {
        let (Some(Ok(known)), Some(draft), Some(edit)) = (self.batch.items[i].study.known(), self.batch.draft(i), self.batch.edit(i)) else {
            return;
        };
        self.put_away();
        let (id, source) = (self.batch.items[i].id, self.batch.items[i].source.clone());
        let edit = if self.batch.mode == Mode::Off { edit } else { draft };
        self.desk = Some(Desk { id, edit, photo: known.small.clone(), shown: None });
        let editor = Editor::get(&self.ui);
        editor.set_used_for_all(false);
        self.show_desk();
        editor.set_open(true);
        self.paint();
        self.workers.now(move || {
            let Ok(photo) = decode(&source, SHARP) else { return };
            let photo = Arc::new(photo.raster.shrink_to(SHARP));
            post(move |app| {
                if let Some(desk) = app.desk.as_mut().filter(|d| d.id == id) {
                    desk.photo = Some(photo);
                    app.paint();
                }
            });
        });
    }

    /// Ends the work on the photo that is open; its picture in the list may have to change.
    fn put_away(&mut self) {
        if let Some(i) = self.desk.take().and_then(|desk| self.batch.index(desk.id)) {
            self.draw(i);
            self.count();
        }
    }

    pub(super) fn close_editor(&mut self) {
        self.put_away();
        let editor = Editor::get(&self.ui);
        editor.set_open(false);
        // They take a lot of memory.
        editor.set_photo(Image::default());
        editor.set_sharp(Image::default());
        editor.set_result(Image::default());
    }

    /// Opens the first photo after this one that needs a look, or the first of all.
    pub(super) fn review(&mut self) {
        let count = self.batch.items.len();
        let from = self.place().map_or(0, |i| i + 1);
        let doubtful = |i: &usize| self.batch.items[*i].on && self.batch.status(*i) == Status::Doubtful;
        if let Some(i) = (from..count).chain(0..from.min(count)).find(doubtful) {
            self.open_editor(i);
        }
    }

    /// Where the open photo is in the list.
    fn place(&self) -> Option<usize> {
        self.batch.index(self.desk.as_ref()?.id)
    }

    /// The next photo in a direction that can be opened.
    fn beside(&self, step: isize) -> Option<usize> {
        let ready = |i: &usize| matches!(self.batch.items[*i].study.known(), Some(Ok(_)));
        let place = self.place()?;
        if step < 0 { (0..place).rev().find(ready) } else { (place + 1..self.batch.items.len()).find(ready) }
    }

    fn go(&mut self, step: isize) {
        if let Some(i) = self.beside(step) {
            self.open_editor(i);
        }
    }

    /// The outline that was found in the open photo, doubtful or not.
    fn suggested(&self) -> Option<Edit> {
        let found = self.batch.items[self.place()?].study.known()?.ok()?.found;
        Some(Edit::suggested(&found))
    }

    /// Does something to the open photo, and with it all that was only suggested so far.
    fn change(&mut self, how: impl FnOnce(&mut Edit) -> bool) {
        let (Some(i), Some(desk)) = (self.place(), self.desk.as_mut()) else { return };
        if self.batch.mode != Mode::Off && how(&mut desk.edit) {
            self.batch.items[i].manual = Some(desk.edit);
            Editor::get(&self.ui).set_used_for_all(false);
            self.show_desk();
            self.paint();
            self.count();
        }
    }

    fn use_for_all(&mut self) {
        let Some(desk) = &self.desk else { return };
        self.batch.same_look(&desk.edit);
        self.draw_all();
        self.show_desk();
        Editor::get(&self.ui).set_used_for_all(true);
    }

    fn reset(&mut self) {
        let Some(i) = self.place() else { return };
        self.batch.items[i].manual = None;
        if let (Some(draft), Some(desk)) = (self.batch.draft(i), &mut self.desk) {
            desk.edit = draft;
        }
        self.show_desk();
        self.paint();
        self.count();
    }

    /// Brings all but the pictures up to date.
    pub(super) fn show_desk(&self) {
        let (Some(desk), Some(i)) = (&self.desk, self.place()) else { return };
        let (editor, item, edit) = (Editor::get(&self.ui), &self.batch.items[i], &desk.edit);
        editor.set_name(file_name(&item.source).into());
        editor.set_number(i as i32 + 1);
        editor.set_has_previous(self.beside(-1).is_some());
        editor.set_has_next(self.beside(1).is_some());
        editor.set_sheet_found(self.suggested().is_some_and(|s| s.crop.is_some()));
        editor.set_cropped(edit.crop.is_some());
        editor.set_suggestion(self.batch.mode != Mode::Off && self.batch.edit(i) != Some(*edit));
        editor.set_edited(item.manual.is_some());
        editor.set_look(LOOKS.iter().position(|l| *l == edit.look).unwrap_or(0) as i32);
        editor.set_shadow(edit.shadow);
        editor.set_brightness(edit.brightness);
        editor.set_contrast(edit.contrast);
        // The outline waits for the picture it belongs to.
        if desk.shown.is_some_and(|view| view.turns == edit.turns) {
            self.show_outline();
        }
    }

    fn show_outline(&self) {
        let (Some(desk), Some(i)) = (&self.desk, self.place()) else { return };
        let Some(Ok(known)) = self.batch.items[i].study.known() else { return };
        let (w, h) = if desk.edit.turns % 2 == 1 { (known.full.1, known.full.0) } else { known.full };
        let tall = 1000.0 * h as f32 / w as f32;
        let editor = Editor::get(&self.ui);
        let handles = desk.edit.handles().map(|p| Spot { x: p.x, y: p.y });
        editor.set_handles(ModelRc::new(VecModel::from(handles.to_vec())));
        let outline = path(&desk.edit.line(), tall);
        editor.set_outside(format!("M0 0H1000V{tall}H0Z{outline}").into());
        editor.set_outline(outline.into());
        editor.set_tall(tall);
    }

    /// Orders new pictures of the open photo, as many as are needed.
    pub(super) fn paint(&self) {
        let Some((desk, photo)) = self.desk.as_ref().and_then(|d| Some((d, d.photo.clone()?))) else { return };
        let scale = self.ui.window().scale_factor();
        let [room, result] = self.rooms.map(|(w, h)| ((w * scale) as usize, (h * scale) as usize));
        if room.0 == 0 || room.1 == 0 || result.0 == 0 {
            return;
        }
        let (id, edit) = (desk.id, desk.edit);
        let view = View { turns: edit.turns, detail: photo.w.max(photo.h), room };
        let again = desk.shown != Some(view);
        self.painter.ask(move || {
            let photos = again.then(|| {
                let turned = photo.rotated(view.turns);
                let shrunk = (room.0 as f32 / turned.w as f32).min(room.1 as f32 / turned.h as f32).min(1.0);
                let side = |s: usize| ((s as f32 * shrunk).round() as usize).max(1);
                [pixels(&turned.shrink(side(turned.w), side(turned.h))), pixels(&turned)]
            });
            let result = pixels(&render(&photo, &edit, result.0, result.1));
            post(move |app| app.painted(id, view, photos, result));
        });
    }

    fn painted(&mut self, id: u64, view: View, photos: Option<Pictures>, result: SharedPixelBuffer<Rgb8Pixel>) {
        let Some(desk) = self.desk.as_mut().filter(|d| d.id == id) else { return };
        let editor = Editor::get(&self.ui);
        if let Some([photo, sharp]) = photos {
            desk.shown = Some(view);
            editor.set_photo(Image::from_rgb8(photo));
            editor.set_sharp(Image::from_rgb8(sharp));
            if desk.edit.turns == view.turns {
                self.show_outline();
            }
        }
        editor.set_result(Image::from_rgb8(result));
    }
}

/// A closed line for a photo that is 1000 wide and `tall` high.
fn path(points: &[Pt], tall: f32) -> String {
    let mut text = String::new();
    for (i, p) in points.iter().enumerate() {
        let _ = write!(text, "{}{:.2} {:.2}", if i == 0 { 'M' } else { 'L' }, p.x * 1000.0, p.y * tall);
    }
    text + "Z"
}
