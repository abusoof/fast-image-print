//! Sends pictures straight to the printer, sheet by sheet, with no file in between.

mod devices;
mod devmode;
mod job;
mod save;
mod spool;

pub use devices::{Caps, Kind, PaperSize, Printer, capabilities, list};
pub use devmode::native_dialog;
pub use job::{Job, Photo, Progress, Summary, run};
pub use save::{save_pdf, save_pictures, spare};

use crate::layout::{Fit, Orient};
use serde::{Deserialize, Serialize};

/// Everything there is to choose about printing.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintOptions {
    /// The printer's name; empty for the one Windows prefers.
    pub printer: String,
    pub copies: u32,
    /// One full set after the other, not all copies of a page together.
    pub collate: bool,
    /// Paper, tray and kind of paper by the printer's own numbers. Without them it decides itself.
    pub paper: Option<i16>,
    pub tray: Option<i16>,
    pub media: Option<u32>,
    pub orient: Orient,
    pub colour: bool,
    pub quality: Quality,
    pub sides: Sides,
    /// White border in millimetres.
    pub margin: f32,
    pub fit: Fit,
    pub per_sheet: usize,
    /// What was chosen in the printer's own window.
    pub own: Option<OwnSettings>,
}

impl Default for PrintOptions {
    fn default() -> Self {
        PrintOptions {
            printer: String::new(),
            copies: 1,
            collate: true,
            paper: None,
            tray: None,
            media: None,
            orient: Orient::Auto,
            colour: true,
            quality: Quality::Normal,
            sides: Sides::One,
            margin: 0.0,
            fit: Fit::Fit,
            per_sheet: 1,
            own: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Quality {
    Draft,
    #[default]
    Normal,
    High,
}

impl Quality {
    /// How finely pictures are prepared, in dots per inch.
    fn dpi(self) -> f32 {
        match self {
            Quality::Draft => 150.0,
            Quality::Normal => 300.0,
            Quality::High => 600.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Sides {
    #[default]
    One,
    /// Both, turned over like the page of a book.
    LongEdge,
    /// Both, turned over like the sheet of a calendar.
    ShortEdge,
}

/// The settings of one printer in its own form.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct OwnSettings {
    pub printer: String,
    #[serde(with = "hex")]
    pub settings: Vec<u8>,
}

/// Bytes as text, short enough for a settings file.
mod hex {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(from)?;
        let byte = |i: usize| text.get(i..i + 2).and_then(|t| u8::from_str_radix(t, 16).ok());
        (0..text.len()).step_by(2).map(|i| byte(i).ok_or_else(|| D::Error::custom("not a byte"))).collect()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PrintError {
    /// Stopped by the user, here or in a window of the printer.
    Cancelled,
    NothingToPrint,
    /// What Windows or the printer's driver says went wrong.
    Printer(String),
}

impl From<std::io::Error> for PrintError {
    fn from(error: std::io::Error) -> PrintError {
        // Windows has words for it in the user's language.
        let code = error.raw_os_error().map(|code| windows::core::HRESULT::from_win32(code as u32).message());
        PrintError::Printer(code.unwrap_or_else(|| error.to_string()))
    }
}

impl PrintError {
    /// The last error Windows reports on this thread.
    fn last() -> PrintError {
        let error = windows::core::Error::from_thread();
        // ERROR_CANCELLED and ERROR_PRINT_CANCELLED.
        match error.code().0 as u32 {
            0x8007_04C7 | 0x8007_003F => PrintError::Cancelled,
            _ => PrintError::Printer(error.message()),
        }
    }
}
