# WebcamBarcode

Read a printed number with a webcam, check the digits, and display a plain Code 128 barcode. The number stays a string throughout. `00123` and `123` produce different barcodes. All image processing runs on the computer.

[![WebcamBarcode showing the sample number 0012345678 and its matching Code 128 barcode](docs/screenshots/generated.png)](docs/screenshots/generated.png)

## Try it

On this Windows build, start `target\release\webcam-barcode.exe`. To test without a webcam, select **Sample**, wait for `0012345678`, and select **Generate barcode**. Edit the value to see the previous barcode disappear.

1. Select **Open camera** and grant camera access if prompted. **Switch** cycles through available devices. **Stop** ends the preview.
2. Place one horizontal line of dark, separated digits on light paper inside the green corners. Leave a margin on all sides. Hold the paper still and select **Capture**. The app freezes the frame and releases the camera.
3. Compare every digit in **Number** with the paper. Correct mistakes, including any missing leading zeros. If two readings disagree, the app displays both and leaves the field empty. You can always type the number manually.
4. Select **Generate barcode** or press Enter in the field. Scan the black bars and check that the receiving application also preserves leading zeros. Use **New capture** for another sheet or **Clear** to reset the session.

## Screenshots

Select a screenshot to view it at full size.

| Start with the camera off | Review the recognized digits |
| :---: | :---: |
| [![Start screen with Open camera, Sample and an empty number field](docs/screenshots/start.png)](docs/screenshots/start.png) | [![The sample number 0012345678 is ready to edit before generating a barcode](docs/screenshots/review.png)](docs/screenshots/review.png) |
| **Generate a barcode after editing** | **Continue without a camera** |
| [![The original sample stays visible while the barcode reflects the edited value 0000456](docs/screenshots/corrected.png)](docs/screenshots/corrected.png) | [![No camera found, with options to retry, use the sample or enter a number manually](docs/screenshots/no-camera.png)](docs/screenshots/no-camera.png) |

## Build and run

The repository pins [Rust 1.100.1](https://blog.rust-lang.org/releases/1.100.1) in `rust-toolchain.toml`. Use the official [rustup](https://rustup.rs/) toolchain for the host platform. The project does not need a change to the global default. Cargo.lock fixes the dependency versions.

With the toolchain and crates already available, run these commands in the project root.

```sh
cargo +1.100.1 build --release --frozen
cargo +1.100.1 run --release --frozen
```

On a new machine, obtaining the toolchain and filling Cargo's cache require downloads. With approval, use `rustup toolchain install 1.100.1 --profile minimal --no-self-update` from the official Rust distribution and `cargo +1.100.1 fetch --locked` from crates.io. The application performs no install or update at startup.

| Platform | Native requirements and launch |
| --- | --- |
| Windows x64 | MSVC C++ build tools and Windows SDK for compilation. Media Foundation, desktop camera permission and an OpenGL driver at runtime. Run `.\target\release\webcam-barcode.exe`. |
| Linux | A C compiler, Linux V4L2 headers, Clang and libclang for binding generation. Use an X11 or Wayland session with OpenGL, xkbcommon and access to the appropriate `/dev/video*` device. Run `./target/release/webcam-barcode`. The local x86-64 archive was built on Ubuntu 26.04 and requires glibc 2.43. Build from source on older distributions. |
| macOS | Target macOS 12 or newer with Xcode Command Line Tools and the Apple SDK. Run `sh packaging/macos/package.sh` on the Mac. Open the printed path to the locally signed `WebcamBarcode.app`. Each run creates a separate bundle under `target`. The script uses ad hoc signing for local testing only. |

[eframe and egui](https://docs.rs/eframe/0.38.1/eframe/) render the same controls, typography, layout and barcode on all three hosts. Fonts are embedded. OS title bars, device permission prompts, display scaling and GPU rasterization may differ. [nokhwa](https://docs.rs/nokhwa/0.10.11/nokhwa/) selects Media Foundation, Video4Linux or AVFoundation. The macOS bundle and executable include the [camera usage description](https://developer.apple.com/documentation/bundleresources/information-property-list/nscamerausagedescription).

## Recognition and limits

The built-in Rust reader compares separated shapes to digit templates from two bundled fonts. An optional local [Tesseract](https://tesseract-ocr.github.io/tessdoc/Command-Line-Usage.html) 5 installation with English language data improves coverage. The app looks for a trusted executable only at these locations.

| Windows | Linux | macOS |
| --- | --- | --- |
| `C:\Program Files\Tesseract-OCR\tesseract.exe` | `/usr/bin/tesseract` or `/usr/local/bin/tesseract` | `/opt/homebrew/bin/tesseract` or `/usr/local/bin/tesseract` |

- A template-only match or a low-confidence single reading is marked uncertain. Multiple OCR words and mixed characters require manual review. OCR can miss, add or confuse digits even at high confidence. Handwriting, glare, shadows, rotation, touching characters and clipped numbers are unreliable.
- Input accepts 1 to 48 ASCII digits. Signs, whitespace, line breaks and other numerals are invalid. A long paste is capped at 49 characters so the field remains invalid. Replace the entire value if that happens. The maximum applies to manual input too.
- Code 128 uses set C for pairs and set B for a final single digit, a modulo-103 checksum and quiet zones of at least 12 modules. Bars use whole physical pixels, at least two per module. Use a screen-capable scanner with Code 128 enabled. Enlarge the window for long values. The output is ordinary Code 128 without GS1 application identifiers.
- If no video appears, check privacy settings, close other camera apps, reconnect and use **Retry**. **Try next** can skip a busy or incompatible device, including a Linux metadata-only node. WSL needs a camera exposed as a V4L2 device. Some drivers and pixel layouts are unsupported. A window too small for the controls hides the barcode and stops any active preview.

## Privacy and failure handling

- The app opens the camera on request. A separate copy of the executable handles native video and sends grayscale frames through an anonymous pipe. Capture, Stop, Clear and exit end the camera session. The app also stops preview when the window system reports minimization.
- The decoder checks dimensions from 64 × 48 through 1920 × 1080 and validates buffer sizes. It accepts tightly packed YUYV, NV12, grayscale, RGB, BGR and bounded MJPEG. The preview queue holds one frame. Capture is disabled after 750 ms without fresh video. Stalled streams time out after five seconds, with a longer allowance for startup and permissions.
- Only the guided crop goes to Tesseract over stdin. The command uses fixed arguments, no shell, a five-second process limit and a 32 KiB output cap. Editing cancels pending recognition. Generating always requires a user action.
- The app writes no image files, OCR history or barcode exports and makes no network requests. Frames and results are visible in the window and present in process memory. Trust the selected camera, driver and local OCR installation. These processes run with your user permissions. **Clear** resets the UI without securely wiping memory.

## Verification

```sh
cargo +1.100.1 fmt --check
cargo +1.100.1 clippy --frozen --all-targets -- -D warnings
cargo +1.100.1 test --release --frozen
cargo +1.100.1 test --release --frozen -- --include-ignored
cargo +1.100.1 test --release --frozen emit_code_rows -- --ignored --nocapture | python tests/verify_barcodes.py
```

The extended tests exercise the installed Tesseract engine and emit synthetic barcode rows. The separate Python verifier uses ReportLab's reference symbol table. Python and ReportLab are test-only tools. The Rust suite covers frame bounds and formats, simulated camera transport, recognition, ambiguity, invalid pastes, cancellation, editing, layout and encoding.

| Check | Local result |
| --- | --- |
| Windows x64 and Ubuntu 26.04 x86-64 in WSL | 30 extended release tests passed on each host, including Tesseract 5.4.0 and 5.5.0 respectively. Both camera backends reported the missing camera. |
| Display | 768,827 of 769,600 pixels matched in one comparison of the initial 1040 × 740 client areas on Windows and Linux. Exercised the Linux GUI on an isolated X11 display with software OpenGL. |
| Barcode | Decoded 151 cases from generated textures and from the Linux window, including all digit pairs, lengths 1–48 and all 103 checksum values. |
| macOS | Rust type checks for Apple Silicon and Intel on Windows used temporary minimal Objective-C declarations for a dependency because the Apple SDK was unavailable. The plist was parsed and shell syntax checked. Linking, signing, camera permission and runtime behavior still need a Mac. |
| Hardware | No physical webcam or scanner was available. Check focus, capture, unplugging, permission denial and screen scanning on the intended devices before relying on the result. |

The offline review on 2026-12-21 matched all 352 cached crate archives against the lockfile and local registry index. No entries were marked yanked in that cache. `cargo audit --no-fetch --no-yanked` found no known vulnerabilities in the local RustSec database. It flagged the unmaintained [paste 1.0.15](https://rustsec.org/advisories/RUSTSEC-2024-0436.html) procedural macro used by nokhwa. The macOS dependency `block 0.1.6` also triggers a future Rust compatibility warning. Recheck both when updating dependencies. Offline checks cannot rule out new advisories or undiscovered defects.
