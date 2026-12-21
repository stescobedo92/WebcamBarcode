#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod barcode;
mod camera;
mod frame;
mod glyph;
mod number;
mod ocr;
mod process;
mod sheet;
mod ui;
mod workflow;

use std::process::ExitCode;

// Also supply the privacy message when launched directly with cargo run.
// SAFETY: this is read-only plist data in the Mach-O metadata section.
#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__TEXT,__info_plist")]
static INFO_PLIST: [u8; include_bytes!("../packaging/macos/Info.plist").len()] =
    *include_bytes!("../packaging/macos/Info.plist");

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        use windows::Win32::System::LibraryLoader::{
            LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
        };
        // SAFETY: set once at startup, before activating any multimedia components.
        if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_err() {
            return ExitCode::FAILURE;
        }
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--capture-pipe")) {
        return match camera::worker() {
            Ok(()) => ExitCode::SUCCESS,
            Err(problem) => ExitCode::from(problem as u8),
        };
    }
    match ui::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("WebcamBarcode could not start: {error}");
            ExitCode::FAILURE
        }
    }
}
