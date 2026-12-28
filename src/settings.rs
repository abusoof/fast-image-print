//! What the program remembers from one run to the next.

use crate::i18n::Lang;
use crate::pipeline::Mode;
use crate::print::PrintOptions;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Follows Windows until the user chooses.
    pub language: Option<Lang>,
    pub mode: Mode,
    /// How large the list shows the photos, from 0 to [`LARGEST`].
    pub view: usize,
    pub print: PrintOptions,
}

/// One photo across the whole list, to be read.
pub const LARGEST: usize = 3;

impl Default for Settings {
    fn default() -> Self {
        Settings { language: None, mode: Mode::default(), view: 1, print: PrintOptions::default() }
    }
}

impl Settings {
    pub fn load() -> Settings {
        path().map(|p| Settings::read(&p)).unwrap_or_default()
    }

    /// Losing them is no reason to bother the user.
    pub fn save(&self) {
        if let Some(path) = path() {
            let _ = self.write(&path);
        }
    }

    fn read(from: &Path) -> Settings {
        let text = std::fs::read_to_string(from).unwrap_or_default();
        let mut settings: Settings = serde_json::from_str(&text).unwrap_or_default();
        settings.view = settings.view.min(LARGEST);
        let print = &mut settings.print;
        // Nobody expects the twenty copies of yesterday.
        print.copies = 1;
        print.margin = print.margin.clamp(0.0, 100.0);
        print.per_sheet = print.per_sheet.clamp(1, 16);
        settings
    }

    /// The old file stays until the new one is complete.
    fn write(&self, to: &Path) -> std::io::Result<()> {
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let new = to.with_extension("new");
        std::fs::write(&new, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(new, to)
    }
}

fn path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("FastImagePrint").join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print::{OwnSettings, Quality, Sides};

    fn file(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("fast-image-print-{}-{name}", std::process::id()));
        folder.join("deeper").join("settings.json")
    }

    fn remove(file: &Path) {
        std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn settings_survive_a_restart_but_copies_do_not() {
        let print = PrintOptions {
            printer: "Canon".into(),
            copies: 20,
            paper: Some(9),
            quality: Quality::High,
            sides: Sides::LongEdge,
            margin: 7.5,
            own: Some(OwnSettings { printer: "Canon".into(), settings: vec![0, 15, 16, 255] }),
            ..Default::default()
        };
        let settings = Settings { language: Some(Lang::En), mode: Mode::Manual, view: 3, print };
        let file = file("kept");
        settings.write(&file).unwrap();
        settings.write(&file).unwrap();
        let back = Settings::read(&file);
        remove(&file);
        // Twenty copies of yesterday would be a nasty surprise today.
        assert_eq!(back, Settings { print: PrintOptions { copies: 1, ..settings.print.clone() }, ..settings });
    }

    #[test]
    fn corrupt_settings_fall_back_to_defaults() {
        let file = file("corrupt");
        assert_eq!(Settings::read(&file), Settings::default());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for text in ["", "{", "[1, 2]", "{\"mode\": \"Sideways\"}", "{\"print\": {\"copies\": -3}}"] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(Settings::read(&file), Settings::default(), "{text}");
        }
        // What an older version did not know yet gets its usual value.
        std::fs::write(&file, "{\"mode\": \"Off\", \"print\": {\"margin\": 5.0}, \"new\": 1}").unwrap();
        let read = Settings::read(&file);
        assert_eq!((read.mode, read.view, read.print.margin, read.print.per_sheet), (Mode::Off, 1, 5.0, 1));
        // Numbers no one can have chosen.
        std::fs::write(&file, "{\"view\": 77, \"print\": {\"margin\": -9.0, \"per_sheet\": 0}}").unwrap();
        let read = Settings::read(&file);
        remove(&file);
        assert_eq!((read.view, read.print.margin, read.print.per_sheet), (3, 0.0, 1));
    }
}
