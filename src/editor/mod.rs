//! The Draw editor page (spec 05 / 06 / 07).
//!
//! Owned entirely by the preview host: the window tree is built once and
//! reused (spec 05 §1.2 — "singleton per app; re-opening reuses the same
//! form"), so the `D` key never pays window-creation cost.

pub mod board;
pub mod clipboard;
pub mod filedialog;
pub mod host;
pub mod model;
pub mod raster;
