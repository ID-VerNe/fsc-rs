//! Rectangular region capture (spec 01, Alt+A).
//!
//! Flow: freeze the virtual desktop into a DIB -> show a borderless
//! overlay covering the whole desktop -> run the mouse/keyboard state
//! machine -> on accept crop the selection out of the frozen bitmap.

pub mod overlay;
pub mod freeze;

use crate::config::ProgramSettings;

/// Entry point called by the shell when hotkey slot 3 fires.
/// Returns Some(cropped 24-bit RGB pixels) on accept, None on cancel.
pub fn run(settings: &ProgramSettings) -> Option<overlay::CaptureResult> {
    overlay::run(settings)
}