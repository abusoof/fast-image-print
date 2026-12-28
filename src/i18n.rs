//! What the program says while it runs, in Arabic and in English. Fixed labels are in
//! `ui/strings.slint`.

use crate::decode::DecodeError;
use crate::print::PrintError;
use crate::range::RangeError;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "ar")]
    Ar,
    #[serde(rename = "en")]
    En,
}

/// A thing that is counted, in the forms Arabic has for it and in the two of English.
struct Noun {
    one: &'static str,
    /// Two of them doing something, and two of them to which something is done.
    two: &'static str,
    two_of: &'static str,
    /// After the numbers from 3 to 10.
    few: &'static str,
    /// After all other numbers.
    many: &'static str,
    en: [&'static str; 2],
}

const PHOTO: Noun = Noun { one: "صورة واحدة", two: "صورتان", two_of: "صورتين", few: "صور", many: "صورة", en: ["photo", "photos"] };
const PAGE: Noun = Noun { one: "صفحة واحدة", two: "صفحتان", two_of: "صفحتين", few: "صفحات", many: "صفحة", en: ["page", "pages"] };

impl Lang {
    /// `done_to`: something is done to the things counted, they do nothing themselves.
    fn count(self, n: usize, noun: &Noun, done_to: bool) -> String {
        match (self, n) {
            (Lang::En, _) => format!("{n} {}", noun.en[(n != 1) as usize]),
            (Lang::Ar, 1) => noun.one.into(),
            (Lang::Ar, 2) => if done_to { noun.two_of } else { noun.two }.into(),
            (Lang::Ar, _) => format!("{n} {}", if (3..=10).contains(&(n % 100)) { noun.few } else { noun.many }),
        }
    }

    /// `6 photos`.
    pub fn photos(self, n: usize) -> String {
        match (self, n) {
            (Lang::Ar, 0) => "لا توجد صور".into(),
            (Lang::En, 0) => "No photos".into(),
            _ => self.count(n, &PHOTO, false),
        }
    }

    /// The print button.
    pub fn print_pages(self, n: usize) -> String {
        match (self, n) {
            (Lang::Ar, 0) => "طباعة".into(),
            (Lang::En, 0) => "Print".into(),
            (Lang::Ar, _) => format!("طباعة {}", self.count(n, &PAGE, true)),
            (Lang::En, _) => format!("Print {}", self.count(n, &PAGE, true)),
        }
    }

    pub fn preparing(self, done: usize, all: usize) -> String {
        match self {
            Lang::Ar => format!("تجهيز الصور: {done} من {all}"),
            Lang::En => format!("Preparing photos: {done} of {all}"),
        }
    }

    pub fn sending(self, done: usize, all: usize) -> String {
        match self {
            Lang::Ar => format!("أُرسلت {done} من {all}"),
            Lang::En => format!("{done} of {all} sent"),
        }
    }

    /// The end of a print job. `offline`: the printer cannot be reached, so the pages wait.
    pub fn sent(self, pictures: usize, skipped: usize, offline: bool) -> String {
        let photos = self.photos(pictures);
        let mut text = match (self, offline) {
            (Lang::Ar, false) => format!("أُرسلت {photos} إلى الطابعة."),
            (Lang::Ar, true) => format!("{photos} في قائمة الانتظار. الطابعة غير متصلة، وتبدأ الطباعة حالما تتصل."),
            (Lang::En, false) => format!("{photos} sent to the printer."),
            (Lang::En, true) => {
                let are = if pictures == 1 { "is" } else { "are" };
                format!("{photos} {are} waiting in the queue. The printer is not connected; printing starts once it is.")
            }
        };
        text += &self.left_out(skipped, "تُطبع");
        text
    }

    /// What is said about photos that could not be opened. `done`: what was to be done to them, in Arabic.
    fn left_out(self, skipped: usize, done: &str) -> String {
        let photos = self.photos(skipped);
        match (self, skipped) {
            (_, 0) => String::new(),
            (Lang::Ar, 1) => format!(" لم {done} {photos} لأن ملفها لا يُفتح."),
            (Lang::Ar, 2) => format!(" لم {done} {photos} لأن ملفيهما لا يُفتحان."),
            (Lang::Ar, _) => format!(" لم {done} {photos} لأن ملفاتها لا تُفتح."),
            (Lang::En, 1) => format!(" {photos} could not be opened and was left out."),
            (Lang::En, _) => format!(" {photos} could not be opened and were left out."),
        }
    }

    pub fn saving(self, done: usize, all: usize) -> String {
        match self {
            Lang::Ar => format!("حُفظت {done} من {all}"),
            Lang::En => format!("{done} of {all} saved"),
        }
    }

    /// The end of saving. `place` is the name of the file or of the folder with the files.
    pub fn saved(self, pictures: usize, skipped: usize, place: &str) -> String {
        let photos = self.photos(pictures);
        let text = match self {
            Lang::Ar => format!("حُفظت {photos} في «{place}»."),
            Lang::En => format!("{photos} saved in “{place}”."),
        };
        text + &self.left_out(skipped, "تُحفظ")
    }

    /// What files are called until the user finds a better name.
    pub fn file_name(self, date: &str) -> String {
        match self {
            Lang::Ar => format!("صور {date}"),
            Lang::En => format!("Photos {date}"),
        }
    }

    /// The window was closed in the middle of a job.
    pub fn closing(self, saving: bool) -> String {
        match (self, saving) {
            (Lang::Ar, false) => "تُغلق النافذة بعد إرسال آخر صفحة. أغلقها مرة أخرى لإلغاء الطباعة.",
            (Lang::En, false) => "The window closes once the last page is sent. Close it again to cancel printing.",
            (Lang::Ar, true) => "تُغلق النافذة بعد اكتمال الحفظ. أغلقها مرة أخرى لإلغاء الحفظ.",
            (Lang::En, true) => "The window closes once everything is saved. Close it again to cancel saving.",
        }
        .into()
    }

    /// Photos in which no sheet was found with certainty.
    pub fn to_review(self, n: usize) -> String {
        let photos = self.photos(n);
        match (self, n) {
            (Lang::Ar, 2) => format!("{photos} تحتاجان مراجعة، وستُطبعان بلا قص"),
            (Lang::Ar, _) => format!("{photos} تحتاج مراجعة، وستُطبع بلا قص"),
            (Lang::En, 1) => format!("{photos} needs a look and will be printed uncropped"),
            (Lang::En, _) => format!("{photos} need a look and will be printed uncropped"),
        }
    }

    pub fn print_error(self, error: &PrintError) -> String {
        match (self, error) {
            (Lang::Ar, PrintError::Cancelled) => "أُلغيت الطباعة.".into(),
            (Lang::En, PrintError::Cancelled) => "Printing was cancelled.".into(),
            (Lang::Ar, PrintError::NothingToPrint) => "لم يُطبع شيء: لا تُفتح أي صورة من الصور المحددة.".into(),
            (Lang::En, PrintError::NothingToPrint) => "Nothing was printed: none of the chosen photos can be opened.".into(),
            (Lang::Ar, PrintError::Printer(reason)) if reason.is_empty() => "توقفت الطباعة بسبب خطأ غير متوقع.".into(),
            (Lang::En, PrintError::Printer(reason)) if reason.is_empty() => "Printing stopped because of an unexpected error.".into(),
            (Lang::Ar, PrintError::Printer(reason)) => format!("توقفت الطباعة: {reason}"),
            (Lang::En, PrintError::Printer(reason)) => format!("Printing stopped: {reason}"),
        }
    }

    pub fn save_error(self, error: &PrintError) -> String {
        match (self, error) {
            (Lang::Ar, PrintError::Cancelled) => "أُلغي الحفظ.".into(),
            (Lang::En, PrintError::Cancelled) => "Saving was cancelled.".into(),
            (Lang::Ar, PrintError::NothingToPrint) => "لم يُحفظ شيء: لا تُفتح أي صورة من الصور المحددة.".into(),
            (Lang::En, PrintError::NothingToPrint) => "Nothing was saved: none of the chosen photos can be opened.".into(),
            (Lang::Ar, PrintError::Printer(reason)) if reason.is_empty() => "توقف الحفظ بسبب خطأ غير متوقع.".into(),
            (Lang::En, PrintError::Printer(reason)) if reason.is_empty() => "Saving stopped because of an unexpected error.".into(),
            (Lang::Ar, PrintError::Printer(reason)) => format!("توقف الحفظ: {reason}"),
            (Lang::En, PrintError::Printer(reason)) => format!("Saving stopped: {reason}"),
        }
    }

    /// The printer was asked what it can do, or for its own settings, and failed.
    pub fn printer_silent(self, error: &PrintError) -> String {
        match (self, error) {
            (Lang::Ar, PrintError::Printer(reason)) => format!("لا تستجيب الطابعة: {reason}"),
            (Lang::En, PrintError::Printer(reason)) => format!("The printer does not answer: {reason}"),
            (_, other) => self.print_error(other),
        }
    }

    /// Why a photo cannot be opened. `name` is its file name.
    pub fn decode_error(self, error: &DecodeError, name: &str) -> String {
        let name = name.to_lowercase();
        let heic = name.ends_with(".heic") || name.ends_with(".heif");
        match (self, error) {
            (Lang::Ar, DecodeError::Missing(_)) => "الملف غير موجود أو لا يُسمح بقراءته.",
            (Lang::En, DecodeError::Missing(_)) => "The file is gone or may not be read.",
            (Lang::Ar, DecodeError::Unsupported) if heic => "لفتح صور HEIC ثبّت «HEIF Image Extensions» من متجر Microsoft.",
            (Lang::En, DecodeError::Unsupported) if heic => "To open HEIC photos, install “HEIF Image Extensions” from the Microsoft Store.",
            (Lang::Ar, DecodeError::Unsupported) => "هذا النوع من الملفات غير مدعوم.",
            (Lang::En, DecodeError::Unsupported) => "This kind of file is not supported.",
            (Lang::Ar, DecodeError::Corrupt(_)) => "الملف تالف.",
            (Lang::En, DecodeError::Corrupt(_)) => "The file is damaged.",
        }
        .into()
    }

    pub fn range_error(self, error: RangeError) -> String {
        match (self, error) {
            (Lang::Ar, RangeError::Syntax) => "اكتب أرقام الصور، مثل 1-3 أو 5".into(),
            (Lang::En, RangeError::Syntax) => "Type photo numbers, such as 1-3 or 5".into(),
            (Lang::Ar, RangeError::NoSuch(n)) => format!("لا توجد صورة رقم {n}"),
            (Lang::En, RangeError::NoSuch(n)) => format!("There is no photo {n}"),
        }
    }

    pub fn removed(self, n: usize) -> String {
        let photos = self.photos(n);
        match self {
            Lang::Ar => format!("أُزيلت {photos}"),
            Lang::En => format!("{photos} removed"),
        }
    }

    /// What was added holds no photos.
    pub fn nothing_added(self) -> String {
        match self {
            Lang::Ar => "لا توجد صور في ما أُضيف.",
            Lang::En => "No photos were found there.",
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Lang::*;

    #[test]
    fn arabic_counts_use_correct_forms() {
        let cases = [
            (0, "لا توجد صور"),
            (1, "صورة واحدة"),
            (2, "صورتان"),
            (3, "3 صور"),
            (10, "10 صور"),
            (11, "11 صورة"),
            (50, "50 صورة"),
            (100, "100 صورة"),
            (102, "102 صورة"),
            (103, "103 صور"),
            (111, "111 صورة"),
        ];
        for (n, text) in cases {
            assert_eq!(Ar.photos(n), text);
        }
        for (n, text) in [(1, "طباعة صفحة واحدة"), (2, "طباعة صفحتين"), (6, "طباعة 6 صفحات"), (12, "طباعة 12 صفحة")]
        {
            assert_eq!(Ar.print_pages(n), text);
        }
        assert_eq!((Ar.removed(2), Ar.removed(7)), ("أُزيلت صورتان".into(), "أُزيلت 7 صور".into()));
        assert_eq!(Ar.to_review(2), "صورتان تحتاجان مراجعة، وستُطبعان بلا قص");
        assert_eq!(Ar.to_review(1), "صورة واحدة تحتاج مراجعة، وستُطبع بلا قص");
        assert_eq!(Ar.to_review(5), "5 صور تحتاج مراجعة، وستُطبع بلا قص");
    }

    #[test]
    fn english_counts_use_correct_forms() {
        for (n, text) in [(0, "No photos"), (1, "1 photo"), (2, "2 photos"), (50, "50 photos")] {
            assert_eq!(En.photos(n), text);
        }
        assert_eq!((En.print_pages(1), En.print_pages(6)), ("Print 1 page".into(), "Print 6 pages".into()));
        assert_eq!(En.removed(1), "1 photo removed");
        assert_eq!(En.to_review(1), "1 photo needs a look and will be printed uncropped");
        assert_eq!(En.to_review(3), "3 photos need a look and will be printed uncropped");
    }

    #[test]
    fn the_end_of_a_job_tells_what_happened() {
        assert_eq!(En.sent(12, 0, false), "12 photos sent to the printer.");
        assert_eq!(En.sent(1, 1, false), "1 photo sent to the printer. 1 photo could not be opened and was left out.");
        assert_eq!(En.sent(2, 0, true), "2 photos are waiting in the queue. The printer is not connected; printing starts once it is.");
        assert_eq!(Ar.sent(2, 0, false), "أُرسلت صورتان إلى الطابعة.");
        assert_eq!(Ar.sent(12, 3, false), "أُرسلت 12 صورة إلى الطابعة. لم تُطبع 3 صور لأن ملفاتها لا تُفتح.");
        assert_eq!(Ar.sent(5, 1, true), "5 صور في قائمة الانتظار. الطابعة غير متصلة، وتبدأ الطباعة حالما تتصل. لم تُطبع صورة واحدة لأن ملفها لا يُفتح.");
    }

    #[test]
    fn the_end_of_saving_tells_where_it_went() {
        assert_eq!(En.saved(12, 0, "Notes.pdf"), "12 photos saved in “Notes.pdf”.");
        assert_eq!(En.saved(1, 1, "Notes"), "1 photo saved in “Notes”. 1 photo could not be opened and was left out.");
        assert_eq!(Ar.saved(2, 0, "ملاحظات.pdf"), "حُفظت صورتان في «ملاحظات.pdf».");
        assert_eq!(Ar.saved(12, 1, "ملاحظات"), "حُفظت 12 صورة في «ملاحظات». لم تُحفظ صورة واحدة لأن ملفها لا يُفتح.");
        assert_eq!(Ar.saved(12, 2, "ملاحظات"), "حُفظت 12 صورة في «ملاحظات». لم تُحفظ صورتان لأن ملفيهما لا يُفتحان.");
        assert_eq!((En.saving(3, 50), Ar.saving(3, 50)), ("3 of 50 saved".into(), "حُفظت 3 من 50".into()));
        let reason = PrintError::Printer("The disk is full.".into());
        assert_eq!((En.save_error(&reason), Ar.save_error(&reason)), ("Saving stopped: The disk is full.".into(), "توقف الحفظ: The disk is full.".into()));
        assert_eq!(En.save_error(&PrintError::Printer(String::new())), "Saving stopped because of an unexpected error.");
    }

    #[test]
    fn errors_say_what_failed() {
        let reason = PrintError::Printer("RPC server is unavailable".into());
        assert_eq!(En.print_error(&reason), "Printing stopped: RPC server is unavailable");
        assert_eq!(En.print_error(&PrintError::Printer(String::new())), "Printing stopped because of an unexpected error.");
        // Before anything is printed, nothing can have stopped.
        assert_eq!(En.printer_silent(&reason), "The printer does not answer: RPC server is unavailable");
        assert_eq!(Ar.printer_silent(&reason), "لا تستجيب الطابعة: RPC server is unavailable");
    }

    #[test]
    fn every_message_exists_in_both_languages() {
        let messages = |lang: Lang| {
            let print = [PrintError::Cancelled, PrintError::NothingToPrint, PrintError::Printer("0x5".into())];
            let decode = [DecodeError::Missing("x".into()), DecodeError::Unsupported, DecodeError::Corrupt("x".into())];
            let mut all = vec![lang.preparing(3, 50), lang.sending(3, 50), lang.nothing_added(), lang.closing(false), lang.closing(true)];
            all.extend([lang.photos(4), lang.print_pages(4), lang.to_review(4), lang.removed(4), lang.saving(3, 50)]);
            all.extend([lang.saved(4, 1, "0"), lang.saved(4, 2, "0"), lang.saved(4, 3, "0"), lang.file_name("0")]);
            all.extend(print.iter().flat_map(|e| [lang.print_error(e), lang.save_error(e)]));
            all.extend([lang.print_error(&PrintError::Printer(String::new())), lang.printer_silent(&print[2])]);
            all.push(lang.save_error(&PrintError::Printer(String::new())));
            all.extend(decode.iter().flat_map(|e| ["a.jpg", "a.HEIC"].map(|name| lang.decode_error(e, name))));
            all.extend([RangeError::Syntax, RangeError::NoSuch(9)].map(|e| lang.range_error(e)));
            all
        };
        let is_arabic = |text: &str| text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
        for (ar, en) in messages(Ar).iter().zip(messages(En)) {
            assert!(is_arabic(ar), "not Arabic: {ar}");
            assert!(!en.is_empty() && !is_arabic(&en), "not English: {en}");
        }
        assert!(Ar.print_error(&PrintError::Printer("0x5".into())).contains("0x5"));
        assert!(En.decode_error(&DecodeError::Unsupported, "IMG_1.HEIC").contains("HEIF"));
    }
}
