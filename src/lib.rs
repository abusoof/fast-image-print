//! Turns photos of paper into printed pages: decode, find the sheet, flatten it,
//! remove its shadows, lay it out and send it straight to the printer.

#[cfg(feature = "ui")]
pub mod app;
pub mod batch;
pub mod decode;
pub mod detect;
pub mod enhance;
mod filter;
pub mod geometry;
pub mod handles;
pub mod i18n;
pub mod layout;
pub mod pipeline;
pub mod print;
pub mod range;
pub mod raster;
pub mod settings;
pub mod shell;
pub mod warp;
pub mod wic;
pub mod workers;

// The test scenes name this crate from outside, as the benchmark does.
#[cfg(test)]
extern crate self as fast_image_print;
#[cfg(test)]
#[path = "../tests/support/scene.rs"]
mod scene;
