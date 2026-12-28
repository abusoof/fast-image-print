//! Places pictures on sheets of paper. All lengths are millimetres.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const UNIT: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
}

/// How a picture uses the space it gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Fit {
    /// All of it, as large as possible.
    #[default]
    Fit,
    /// No white left over; the overflow is cut off evenly.
    Fill,
    /// The size of the real document.
    Actual,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Orient {
    /// Each picture is turned if that prints it larger.
    #[default]
    Auto,
    Portrait,
    Landscape,
}

/// The paper as it goes through the printer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sheet {
    pub w: f32,
    pub h: f32,
    /// The part the printer can reach.
    pub printable: Rect,
    /// White border the user asked for, measured from the paper's edge.
    pub margin: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Item {
    pub index: usize,
    /// Width and height in any unit; only the ratio matters.
    pub size: (f32, f32),
    /// Size of the real document, if known.
    pub real_mm: Option<(f32, f32)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placed {
    pub index: usize,
    /// Where it goes on the sheet, from the paper's top-left corner.
    pub rect: Rect,
    /// Turned a quarter clockwise before it is placed.
    pub turned: bool,
    /// The part of the unturned picture that shows, in 0..1.
    pub crop: Rect,
}

/// White space between pictures that share a sheet.
const GAP: f32 = 4.0;
/// How much of a real-size document may fall off the sheet before it is shrunk instead:
/// enough to keep a full A4 page at its own size on A4 paper.
const MAY_LOSE: f32 = 1.1;

/// Splits the pictures over sheets, `per_sheet` on each, in order.
pub fn arrange(items: &[Item], sheet: &Sheet, per_sheet: usize, fit: Fit, orient: Orient) -> Vec<Vec<Placed>> {
    let per_sheet = per_sheet.max(1);
    let area = usable(sheet);
    let sideways = match orient {
        Orient::Auto => false,
        Orient::Portrait => sheet.w > sheet.h,
        Orient::Landscape => sheet.w < sheet.h,
    };
    // Cells are laid out on the sheet as the reader holds it.
    let (w, h) = if sideways { (area.h, area.w) } else { (area.w, area.h) };
    let may_turn = orient == Orient::Auto;
    let cells = best_grid(items, (w, h), per_sheet, fit, may_turn);
    items
        .chunks(per_sheet)
        .map(|group| {
            let placed = group.iter().zip(&cells).map(|(item, cell)| {
                let p = place(item, *cell, fit, may_turn);
                let r = p.rect;
                let rect = if sideways {
                    Rect { x: area.x + area.w - r.y - r.h, y: area.y + r.x, w: r.h, h: r.w }
                } else {
                    Rect { x: area.x + r.x, y: area.y + r.y, ..r }
                };
                Placed { rect, turned: p.turned || sideways, ..p }
            });
            placed.collect()
        })
        .collect()
}

/// The printable area less the margin the user asked for.
fn usable(sheet: &Sheet) -> Rect {
    let margin = sheet.margin.clamp(0.0, sheet.w.min(sheet.h) / 4.0);
    let p = sheet.printable;
    let left = (margin - p.x).max(0.0);
    let top = (margin - p.y).max(0.0);
    let right = (margin - (sheet.w - p.x - p.w)).max(0.0);
    let bottom = (margin - (sheet.h - p.y - p.h)).max(0.0);
    Rect { x: p.x + left, y: p.y + top, w: p.w - left - right, h: p.h - top - bottom }
}

/// The split into rows and columns that prints the pictures largest.
fn best_grid(items: &[Item], (w, h): (f32, f32), per_sheet: usize, fit: Fit, may_turn: bool) -> Vec<Rect> {
    let mut grids: Vec<(usize, usize)> = (1..=per_sheet).map(|cols| (cols, per_sheet.div_ceil(cols))).collect();
    let fewest = grids.iter().map(|(c, r)| c * r).min().unwrap_or(1);
    grids.retain(|(c, r)| c * r == fewest);
    // Of equally good grids, the one whose cells look most like the sheet wins.
    grids.sort_by_key(|(c, r)| c.abs_diff(*r));
    let mut best = (f32::MIN, Vec::new());
    for (cols, rows) in grids {
        let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
        let ch = (h - GAP * (rows - 1) as f32) / rows as f32;
        let cells: Vec<Rect> = (0..cols * rows).map(|i| Rect { x: (i % cols) as f32 * (cw + GAP), y: (i / cols) as f32 * (ch + GAP), w: cw, h: ch }).collect();
        let gain = items.iter().map(|i| worth(&place(i, cells[0], fit, may_turn))).sum::<f32>();
        if gain > best.0 * 1.001 || best.1.is_empty() {
            best = (gain, cells);
        }
    }
    best.1
}

/// Larger is better: printed area, marked down by what is cut off.
fn worth(p: &Placed) -> f32 {
    p.rect.w * p.rect.h * p.crop.w * p.crop.h
}

/// Puts one picture in a cell, turned only if that is clearly better.
fn place(item: &Item, cell: Rect, fit: Fit, may_turn: bool) -> Placed {
    let upright = place_as(item, cell, fit, false);
    if may_turn {
        let turned = place_as(item, cell, fit, true);
        if worth(&turned) > worth(&upright) * 1.001 {
            return turned;
        }
    }
    upright
}

fn place_as(item: &Item, cell: Rect, fit: Fit, turned: bool) -> Placed {
    let (w, h) = (item.size.0.max(1e-3), item.size.1.max(1e-3));
    let (w, h) = if turned { (h, w) } else { (w, h) };
    let (fits, fills) = ((cell.w / w).min(cell.h / h), (cell.w / w).max(cell.h / h));
    let scale = match (fit, item.real_mm) {
        (Fit::Fill, _) => fills,
        (Fit::Actual, Some((real_w, real_h))) => {
            // Keeps the picture's own proportions even if the document's were rounded.
            let real = (real_w * real_h / (w * h)).sqrt();
            if real <= fits * MAY_LOSE { real } else { fits }
        }
        _ => fits,
    };
    let (full_w, full_h) = (w * scale, h * scale);
    let (shown_w, shown_h) = (full_w.min(cell.w), full_h.min(cell.h));
    let (cw, ch) = (shown_w / full_w, shown_h / full_h);
    let (cw, ch) = if turned { (ch, cw) } else { (cw, ch) };
    Placed {
        index: item.index,
        rect: Rect { x: cell.x + (cell.w - shown_w) / 2.0, y: cell.y + (cell.h - shown_h) / 2.0, w: shown_w, h: shown_h },
        turned,
        crop: Rect { x: (1.0 - cw) / 2.0, y: (1.0 - ch) / 2.0, w: cw, h: ch },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A4 with the border most printers cannot reach.
    const A4: Sheet = Sheet { w: 210.0, h: 297.0, printable: Rect { x: 4.2, y: 4.2, w: 201.6, h: 288.6 }, margin: 0.0 };

    fn item(index: usize, w: f32, h: f32) -> Item {
        Item { index, size: (w, h), real_mm: None }
    }

    fn one(item: Item, fit: Fit, orient: Orient) -> Placed {
        let sheets = arrange(&[item], &A4, 1, fit, orient);
        assert_eq!((sheets.len(), sheets[0].len()), (1, 1));
        sheets[0][0]
    }

    #[track_caller]
    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 0.05, "{a} is not {b}");
    }

    #[track_caller]
    fn centred(r: Rect, on: Rect) {
        near(r.x + r.w / 2.0, on.x + on.w / 2.0);
        near(r.y + r.h / 2.0, on.y + on.h / 2.0);
    }

    #[test]
    fn portrait_on_portrait_fills_width() {
        let p = one(item(0, 1000., 1414.), Fit::Fit, Orient::Auto);
        assert!(!p.turned);
        assert_eq!(p.crop, Rect::UNIT);
        near(p.rect.w, 201.6);
        near(p.rect.h, 201.6 * 1.414);
        centred(p.rect, A4.printable);
    }

    #[test]
    fn landscape_photo_turns_on_portrait_sheet() {
        let p = one(item(0, 1414., 1000.), Fit::Fit, Orient::Auto);
        assert!(p.turned);
        near(p.rect.w, 201.6);
        near(p.rect.h, 201.6 * 1.414);
    }

    #[test]
    fn forced_portrait_never_turns() {
        let p = one(item(0, 1414., 1000.), Fit::Fit, Orient::Portrait);
        assert!(!p.turned);
        near(p.rect.w, 201.6);
        near(p.rect.h, 201.6 / 1.414);
    }

    #[test]
    fn forced_landscape_uses_the_sheet_sideways() {
        // On a sideways sheet a portrait page is limited by the short side.
        let p = one(item(0, 1000., 1414.), Fit::Fit, Orient::Landscape);
        assert!(p.turned, "everything on a sideways sheet goes to the printer turned");
        near(p.rect.w, 201.6);
        near(p.rect.h, 201.6 / 1.414);
        centred(p.rect, A4.printable);
    }

    #[test]
    fn landscape_sheets_read_left_to_right() {
        // Seen sideways, with the sheet's right edge on top, picture 0 is on the left.
        let items = [item(0, 1000., 1414.), item(1, 1000., 1414.)];
        let sheet = &arrange(&items, &A4, 2, Fit::Fit, Orient::Landscape)[0];
        assert!(sheet.iter().all(|p| p.turned));
        assert!(sheet[0].rect.y < sheet[1].rect.y);
    }

    #[test]
    fn fill_crops_without_distortion() {
        let p = one(item(0, 1000., 1000.), Fit::Fill, Orient::Auto);
        assert_eq!(p.rect, A4.printable);
        near(p.crop.h, 1.0);
        near(p.crop.w / p.crop.h, p.rect.w / p.rect.h);
        near(p.crop.x, (1.0 - p.crop.w) / 2.0);
    }

    #[test]
    fn actual_size_id_card_is_85_6_by_54_mm() {
        let card = Item { real_mm: Some((85.6, 54.0)), ..item(0, 856., 540.) };
        let p = one(card, Fit::Actual, Orient::Auto);
        assert!(!p.turned, "it fits upright, so it stays upright");
        near(p.rect.w, 85.6);
        near(p.rect.h, 54.0);
        centred(p.rect, A4.printable);
    }

    #[test]
    fn actual_size_a4_loses_only_the_unprintable_edge() {
        let page = Item { real_mm: Some((210., 297.)), ..item(0, 210., 297.) };
        let p = one(page, Fit::Actual, Orient::Auto);
        assert_eq!(p.rect, A4.printable);
        assert!((p.crop.x - 4.2 / 210.0).abs() < 1e-4);
        assert!((p.crop.h - 288.6 / 297.0).abs() < 1e-4);
    }

    #[test]
    fn actual_size_larger_than_the_sheet_shrinks_to_fit() {
        let poster = Item { real_mm: Some((420., 594.)), ..item(0, 420., 594.) };
        let p = one(poster, Fit::Actual, Orient::Auto);
        assert_eq!(p.crop, Rect::UNIT);
        near(p.rect.w, 201.6);
    }

    #[test]
    fn actual_size_of_unknown_document_fits_the_sheet() {
        let p = one(item(0, 1000., 1414.), Fit::Actual, Orient::Auto);
        near(p.rect.w, 201.6);
    }

    #[test]
    fn margin_counts_from_the_paper_edge() {
        let sheet = Sheet { margin: 20.0, ..A4 };
        let p = arrange(&[item(0, 1000., 3000.)], &sheet, 1, Fit::Fit, Orient::Auto)[0][0];
        near(p.rect.y, 20.0);
        near(p.rect.h, 257.0);
        // A margin narrower than the printer's own border changes nothing.
        let narrow = Sheet { margin: 2.0, ..A4 };
        let p = arrange(&[item(0, 1000., 3000.)], &narrow, 1, Fit::Fit, Orient::Auto)[0][0];
        near(p.rect.h, 288.6);
    }

    #[test]
    fn six_per_sheet_splits_fourteen_images_into_three_sheets() {
        let items: Vec<Item> = (0..14).map(|i| item(i, 1000., 1414.)).collect();
        let sheets = arrange(&items, &A4, 6, Fit::Fit, Orient::Auto);
        assert_eq!(sheets.iter().map(Vec::len).collect::<Vec<_>>(), [6, 6, 2]);
        let order: Vec<usize> = sheets.iter().flatten().map(|p| p.index).collect();
        assert_eq!(order, (0..14).collect::<Vec<_>>());
        // The last sheet keeps the grid of the others.
        assert_eq!(sheets[2][0].rect, sheets[0][0].rect);
    }

    #[test]
    fn two_pages_per_sheet_turn_to_print_larger() {
        let items = [item(0, 1000., 1414.), item(1, 1000., 1414.)];
        let sheet = &arrange(&items, &A4, 2, Fit::Fit, Orient::Auto)[0];
        assert!(sheet.iter().all(|p| p.turned));
        assert!(sheet[0].rect.w > 190.0, "each page gets half the sheet: {:?}", sheet[0].rect);
    }

    #[test]
    fn content_stays_inside_printable_area_and_never_overlaps() {
        let sizes = [(1000., 1414.), (1414., 1000.), (3000., 500.), (500., 3000.), (800., 800.)];
        let items: Vec<Item> = (0..20).map(|i| Item { real_mm: (i % 3 == 0).then_some((85.6, 54.0)), ..item(i, sizes[i % 5].0, sizes[i % 5].1) }).collect();
        let sideways = Sheet { w: 297.0, h: 210.0, printable: Rect { x: 4.2, y: 4.2, w: 288.6, h: 201.6 }, margin: 0. };
        for sheet in [A4, sideways, Sheet { margin: 15.0, ..A4 }] {
            let area = sheet.printable;
            for per_sheet in [1, 2, 4, 6, 9, 16] {
                for fit in [Fit::Fit, Fit::Fill, Fit::Actual] {
                    for orient in [Orient::Auto, Orient::Portrait, Orient::Landscape] {
                        for placed in arrange(&items, &sheet, per_sheet, fit, orient) {
                            for (i, p) in placed.iter().enumerate() {
                                let r = p.rect;
                                assert!(r.w > 0. && r.h > 0., "{r:?}");
                                assert!(r.x >= area.x - 0.01 && r.y >= area.y - 0.01, "{r:?}");
                                assert!(r.x + r.w <= area.x + area.w + 0.01, "{r:?} in {area:?}");
                                assert!(r.y + r.h <= area.y + area.h + 0.01, "{r:?} in {area:?}");
                                for q in &placed[..i] {
                                    let q = q.rect;
                                    let apart = r.x >= q.x + q.w - 0.01 || q.x >= r.x + r.w - 0.01 || r.y >= q.y + q.h - 0.01 || q.y >= r.y + r.h - 0.01;
                                    assert!(apart, "{r:?} overlaps {q:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_picture_keeps_its_proportions() {
        for fit in [Fit::Fit, Fit::Fill, Fit::Actual] {
            for orient in [Orient::Auto, Orient::Portrait, Orient::Landscape] {
                for per_sheet in [1, 2, 6] {
                    let page = Item { real_mm: Some((210., 297.)), ..item(0, 2100., 2970.) };
                    let p = arrange(&[page], &A4, per_sheet, fit, orient)[0][0];
                    let (w, h) = (p.crop.w * 2100., p.crop.h * 2970.);
                    let (w, h) = if p.turned { (h, w) } else { (w, h) };
                    let stretch = (w / h) / (p.rect.w / p.rect.h);
                    assert!((stretch - 1.0).abs() < 0.002, "{fit:?} {orient:?} {per_sheet}: {stretch}");
                }
            }
        }
    }
}
