//! Whatever a picture looks like, the program finds something to do with it and does not stumble.
//! `FIP_ROUNDS` sets how many pictures are tried.

use fast_image_print::detect::detect;
use fast_image_print::enhance::Look;
use fast_image_print::geometry::{Crop, Quad, pt};
use fast_image_print::pipeline::{Edit, render, render_at};
use fast_image_print::raster::Raster;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Numbers that look like chance but are the same every time.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn up_to(&mut self, most: usize) -> usize {
        1 + self.next() as usize % most
    }

    /// From -1 to 1.
    fn part(&mut self) -> f32 {
        (self.next() % 2001) as f32 / 1000.0 - 1.0
    }

    fn colour(&mut self) -> [u8; 3] {
        let v = self.next().to_le_bytes();
        match v[3] % 4 {
            0 => [v[0]; 3],
            1 => [255; 3],
            2 => [0; 3],
            _ => [v[0], v[1], v[2]],
        }
    }

    fn size(&mut self) -> (usize, usize) {
        match self.next() % 6 {
            0 => (self.up_to(6), self.up_to(6)),
            1 => (self.up_to(3), self.up_to(900)),
            2 => (self.up_to(900), self.up_to(3)),
            // The shape of a card.
            3 => {
                let w = 60 + self.up_to(400);
                (w, (w as f32 * 54.0 / 85.6).round() as usize)
            }
            4 => (self.up_to(120), self.up_to(120)),
            _ => (60 + self.up_to(500), 60 + self.up_to(500)),
        }
    }

    fn picture(&mut self) -> Raster {
        let (w, h) = self.size();
        let mut picture = Raster::filled(w, h, self.colour());
        for _ in 0..self.next() % 9 {
            let (x0, y0) = (self.up_to(w) - 1, self.up_to(h) - 1);
            let (x1, y1) = (x0 + self.up_to(w - x0), y0 + self.up_to(h - y0));
            let (colour, kind, every) = (self.colour(), self.next() % 4, 1 + self.up_to(5));
            for y in y0..y1 {
                for x in x0..x1 {
                    let shown = match kind {
                        0 => true,
                        1 => x % every == 0 || y % every == 0,
                        2 => self.next().is_multiple_of(3),
                        // The outline of a rectangle.
                        _ => x == x0 || y == y0 || x + 1 == x1 || y + 1 == y1,
                    };
                    if shown {
                        picture.set(x, y, colour);
                    }
                }
            }
        }
        picture
    }

    fn edit(&mut self) -> Edit {
        let mut corner = |x: f32, y: f32| pt(x + 0.24 * self.part(), y + 0.24 * self.part());
        let quad = Quad([corner(0.25, 0.25), corner(0.75, 0.25), corner(0.75, 0.75), corner(0.25, 0.75)]);
        let mut crop = Crop::straight(quad);
        if self.next().is_multiple_of(2) {
            crop.bow = std::array::from_fn(|_| std::array::from_fn(|_| 0.2 * self.part()));
        }
        Edit { crop: (!self.next().is_multiple_of(3)).then_some(crop), ..Edit::UNTOUCHED }
    }
}

/// One picture and all that can be done to it.
fn try_out(seed: u64) {
    let mut dice = Dice(seed);
    let photo = dice.picture();
    let found = detect(&photo);
    for edit in [Edit::automatic(&found), Edit::suggested(&found), dice.edit()] {
        for look in [edit.look, Look::Clean, Look::Original, Look::Gray, Look::BlackWhite] {
            let shadow = [0.0, 0.4, 1.0][dice.up_to(3) - 1];
            let (turns, brightness, contrast) = (dice.up_to(4) as u8 - 1, dice.part(), dice.part());
            let edit = Edit { turns, look, shadow, brightness, contrast, ..edit };
            let (w, h) = dice.size();
            let page = render_at(&photo, &edit, w, h);
            assert_eq!((page.w, page.h, page.px.len()), (w, h, w * h * 3));
            let shown = render(&photo, &edit, w, h);
            assert!(shown.w <= w && shown.h <= h && shown.w > 0 && shown.h > 0);
        }
    }
}

#[test]
fn no_picture_makes_the_program_stumble() {
    let rounds: u64 = std::env::var("FIP_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(120);
    let failed: Vec<u64> = std::thread::scope(|scope| {
        let part = |first: u64| (first..rounds).step_by(4).filter(|&s| catch_unwind(AssertUnwindSafe(|| try_out(s))).is_err()).collect::<Vec<_>>();
        let threads: Vec<_> = (0..4).map(|t| scope.spawn(move || part(t))).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    assert!(failed.is_empty(), "numbers {failed:?} of {rounds}");
}
