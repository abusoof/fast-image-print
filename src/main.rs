//! The program. A finished one opens no console next to its window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use fast_image_print::{app, shell};

fn main() {
    if let Err(error) = app::start() {
        shell::complain(&error.to_string());
    }
    shell::leave()
}
