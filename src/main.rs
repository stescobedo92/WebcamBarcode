#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod barcode;
// The feature modules below expose tested library-style APIs; the fixed
// single-window UI consumes a subset, so unused items are not dead weight.
#[allow(dead_code)]
mod batch;
mod camera;
#[allow(dead_code)]
mod continuous;
#[allow(dead_code)]
mod dispatch;
#[allow(dead_code)]
mod export;
mod frame;
mod glyph;
#[allow(dead_code)]
mod history;
#[allow(dead_code)]
mod i18n;
#[allow(dead_code)]
mod input_file;
#[allow(dead_code)]
mod metrics;
mod number;
mod ocr;
#[allow(dead_code)]
mod output;
mod process;
#[allow(dead_code)]
mod profile;
#[allow(dead_code)]
mod quality;
#[allow(dead_code)]
mod settings;
mod sheet;
#[allow(dead_code)]
mod shortcuts;
#[allow(dead_code)]
mod symbology;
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
