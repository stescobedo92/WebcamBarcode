//! UI strings in English and Spanish.
//!
//! English values are byte-for-byte the literals the UI showed before this
//! module existed (see `ui/mod.rs`, `ui/paint.rs`, and the `Display` impls
//! in `profile.rs` / `symbology.rs` for the validation messages). Spanish
//! values use neutral, professional wording addressed to "tu" (no voseo).
//! Texts that embed a runtime value are methods on [`Strings`]; everything
//! else is a `&'static str` field. This module depends only on `std` and
//! knows nothing about camera, OCR, or workflow types: callers pick the
//! field that matches their state.

/// Language of the user interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    /// English, the original UI language.
    #[default]
    En,
    /// Spanish (neutral).
    Es,
}

impl Lang {
    /// Every supported language, in stable order.
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Es];

    /// Parses a language code such as `"en"`, `"es"`, `"en-US"`, or
    /// `"es-MX"` (any case, `-` or `_` region separator, surrounding
    /// whitespace ignored). Returns `None` for anything else so callers
    /// can fall back explicitly instead of silently changing language.
    pub fn from_code(code: &str) -> Option<Lang> {
        let primary = code
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Lang::En),
            "es" => Some(Lang::Es),
            _ => None,
        }
    }

    /// The canonical two-letter code: `"en"` or `"es"`.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
        }
    }

    /// Shortcut for [`strings`].
    pub fn strings(self) -> Strings {
        strings(self)
    }
}

/// Every user-visible text of the app in one language.
///
/// Field names describe where the text appears, not its wording, so a
/// rewording never forces callers to change. Dynamic texts are methods;
/// they interpolate values verbatim and never reformat digit strings, so
/// leading zeros survive.
#[derive(Clone, Copy, Debug)]
pub struct Strings {
    /// Language these strings are in; dynamic methods branch on it.
    pub lang: Lang,

    // Header and section titles (`ui/paint.rs::header`, `ui/mod.rs::run`).
    /// Window title and brand name; identical in both languages.
    pub app_title: &'static str,
    pub tagline: &'static str,
    pub processed_locally: &'static str,
    pub capture_title: &'static str,
    pub review_title: &'static str,
    pub barcode_title: &'static str,

    // Buttons (`ui/mod.rs::capture_controls`, `editor`, `draw`).
    pub open_camera: &'static str,
    pub retry: &'static str,
    pub stop: &'static str,
    pub new_capture: &'static str,
    pub try_next: &'static str,
    pub capture_button: &'static str,
    pub switch_camera: &'static str,
    pub sample_button: &'static str,
    pub generate_barcode: &'static str,
    pub clear: &'static str,
    pub reset_zoom: &'static str,

    // Camera status pill and output tag (`ui/paint.rs::header`).
    pub status_standby: &'static str,
    pub status_no_signal: &'static str,
    pub status_connecting: &'static str,
    pub status_live: &'static str,
    pub status_sample: &'static str,
    pub status_captured: &'static str,
    /// Symbology name shown on the output panel; not translated.
    pub symbology_code128: &'static str,

    // Camera notice title/detail pairs (`ui/paint.rs::camera_notice`).
    pub camera_starting_title: &'static str,
    pub camera_starting_detail: &'static str,
    pub camera_missing_title: &'static str,
    pub camera_missing_detail: &'static str,
    pub camera_denied_title: &'static str,
    pub camera_denied_detail: &'static str,
    pub camera_format_title: &'static str,
    pub camera_format_detail: &'static str,
    pub camera_disconnected_title: &'static str,
    pub camera_disconnected_detail: &'static str,
    pub camera_timeout_title: &'static str,
    pub camera_timeout_detail: &'static str,
    pub camera_unavailable_title: &'static str,
    pub camera_unavailable_detail: &'static str,
    pub camera_off_title: &'static str,
    pub camera_off_detail: &'static str,

    // Guidance box (`ui/paint.rs::guidance`). The "too long" message is
    // the `too_long_message` method because it embeds the digit limit.
    pub guidance_reading: &'static str,
    pub guidance_ready_to_scan: &'static str,
    pub guidance_compare_digits: &'static str,
    pub guidance_uncertain: &'static str,
    pub guidance_no_digits: &'static str,
    pub guidance_ambiguous: &'static str,
    pub guidance_ocr_unavailable: &'static str,
    pub guidance_read_failed: &'static str,
    pub guidance_digits_only: &'static str,
    pub guidance_center_digits: &'static str,
    pub guidance_capture_or_type: &'static str,
    pub guidance_check_then_generate: &'static str,

    // Review panel (`ui/paint.rs::review`).
    pub number_label: &'static str,
    pub readings_differ: &'static str,
    pub uncertain_verify_all: &'static str,
    pub review_all_digits: &'static str,

    // Output placeholder and window-size messages (`ui/mod.rs`, `paint.rs`).
    pub barcode_placeholder: &'static str,
    pub enlarge_for_barcode: &'static str,
    pub enlarge_or_reduce_zoom: &'static str,

    // Live frame-quality hints (`quality::QualityVerdict::guidance`).
    pub quality_ready: &'static str,
    pub quality_too_dark: &'static str,
    pub quality_too_bright_or_glare: &'static str,
    pub quality_blurry: &'static str,
    pub quality_low_contrast: &'static str,

    // Static validation errors (`profile.rs`, `symbology.rs` Display).
    pub wrong_prefix: &'static str,
    pub check_digit_mismatch: &'static str,
    pub empty_input: &'static str,

    // Notices for the value-adding features (shortcuts, export, wedge).
    pub guidance_invalid_input: &'static str,
    pub notice_copied: &'static str,
    pub notice_continuous_on: &'static str,
    pub notice_continuous_off: &'static str,
    pub notice_typing_scheduled: &'static str,
    pub notice_dispatched: &'static str,
    pub guidance_clipped: &'static str,
}

impl Strings {
    /// Same as [`strings`].
    pub fn new(lang: Lang) -> Strings {
        strings(lang)
    }

    /// Live status with camera position, e.g. `Live  2/3` for the second
    /// of three cameras. `current` is 1-based. Keeps the two spaces of
    /// the original `format!("Live  {}/{}")`.
    pub fn live_with_camera_count(&self, current: usize, count: usize) -> String {
        match self.lang {
            Lang::En => format!("Live  {current}/{count}"),
            Lang::Es => format!("En vivo  {current}/{count}"),
        }
    }

    /// Editor length counter, e.g. `7 / 48`. Same in both languages.
    pub fn digit_counter(&self, count: usize, max: usize) -> String {
        format!("{count} / {max}")
    }

    /// Over-limit editor message embedding the digit limit. With the
    /// current limit of 48 this reproduces the original literal.
    pub fn too_long_message(&self, max_digits: usize) -> String {
        match self.lang {
            Lang::En => {
                format!("Too long. Replace the entire value with up to {max_digits} digits.")
            }
            Lang::Es => {
                format!(
                    "Demasiado largo. Reemplaza todo el valor por uno de hasta {max_digits} dígitos."
                )
            }
        }
    }

    /// Wrong digit count (`profile::ProfileError::WrongLength` wording).
    pub fn expected_digit_count(&self, expected: usize, got: usize) -> String {
        match self.lang {
            Lang::En => format!("expected exactly {expected} digits, got {got}"),
            Lang::Es => {
                format!("se esperaban exactamente {expected} dígitos, se recibieron {got}")
            }
        }
    }

    /// Wrong character count (`symbology::SymbologyError::InvalidLength`).
    pub fn expected_character_count(&self, expected: usize, actual: usize) -> String {
        match self.lang {
            Lang::En => format!("input must be exactly {expected} characters, got {actual}"),
            Lang::Es => {
                format!("la entrada debe tener exactamente {expected} caracteres, tiene {actual}")
            }
        }
    }

    /// Over-maximum character count (`symbology::SymbologyError::TooLong`).
    pub fn character_count_over_max(&self, actual: usize, max: usize) -> String {
        match self.lang {
            Lang::En => format!("input has {actual} characters, maximum is {max}"),
            Lang::Es => format!("la entrada tiene {actual} caracteres, el máximo es {max}"),
        }
    }

    /// Too few digits to carry a check digit (`profile` wording).
    pub fn check_digit_too_short(&self, got: usize) -> String {
        match self.lang {
            Lang::En => format!("check digit requires at least 2 digits, got {got}"),
            Lang::Es => {
                format!("el dígito verificador requiere al menos 2 dígitos, se recibieron {got}")
            }
        }
    }

    /// Check-digit mismatch (`symbology` wording). Digit strings are
    /// interpolated verbatim, so leading zeros are preserved.
    pub fn invalid_check_digit(&self, expected: &str, actual: &str) -> String {
        match self.lang {
            Lang::En => format!("invalid check digit: expected {expected}, got {actual}"),
            Lang::Es => {
                format!("dígito verificador no válido: se esperaba {expected}, se recibió {actual}")
            }
        }
    }

    /// Label files saved for one value (file name shown verbatim).
    pub fn saved_label(&self, file: &str) -> String {
        match self.lang {
            Lang::En => format!("Label saved: {file}"),
            Lang::Es => format!("Etiqueta guardada: {file}"),
        }
    }

    /// Session-history duplicate warning; value goes in verbatim.
    pub fn duplicate_value(&self, value: &str, count: usize) -> String {
        match self.lang {
            Lang::En => format!("\"{value}\" was already generated {count} times this session."),
            Lang::Es => {
                format!("\"{value}\" ya se generó {count} veces en esta sesión.")
            }
        }
    }

    /// Name of the now-active validation profile.
    pub fn active_profile(&self, name: &str) -> String {
        match self.lang {
            Lang::En => format!("Validation profile: {name}"),
            Lang::Es => format!("Perfil de validación: {name}"),
        }
    }

    /// Name of the now-active symbology.
    pub fn active_symbology(&self, name: &str) -> String {
        match self.lang {
            Lang::En => format!("Symbology: {name}"),
            Lang::Es => format!("Simbología: {name}"),
        }
    }

    /// Batch-drop result summary.
    pub fn batch_done(&self, saved: usize, invalid: usize) -> String {
        match self.lang {
            Lang::En => format!("Batch: {saved} labels saved, {invalid} invalid rows."),
            Lang::Es => {
                format!("Lote: {saved} etiquetas guardadas, {invalid} filas no válidas.")
            }
        }
    }

    /// Compact session-metrics line for the output panel footer.
    pub fn metrics_line(&self, generated: u64, corrected: u64, conflicts: u64) -> String {
        match self.lang {
            Lang::En => {
                format!("Generated {generated} · Corrections {corrected} · Conflicts {conflicts}")
            }
            Lang::Es => {
                format!("Generados {generated} · Correcciones {corrected} · Conflictos {conflicts}")
            }
        }
    }

    /// Generic visible failure; `error` is a module's own message.
    pub fn operation_failed(&self, error: &str) -> String {
        match self.lang {
            Lang::En => format!("Failed: {error}"),
            Lang::Es => format!("Error: {error}"),
        }
    }

    /// Fatal startup message printed by `main` when the UI cannot start.
    pub fn could_not_start(&self, error: &str) -> String {
        match self.lang {
            Lang::En => format!("WebcamBarcode could not start: {error}"),
            Lang::Es => format!("WebcamBarcode no pudo iniciarse: {error}"),
        }
    }
}

/// Returns every UI string in `lang`.
pub fn strings(lang: Lang) -> Strings {
    match lang {
        Lang::En => EN,
        Lang::Es => ES,
    }
}

const EN: Strings = Strings {
    lang: Lang::En,
    app_title: "WebcamBarcode",
    tagline: "From paper to barcode",
    processed_locally: "Processed locally",
    capture_title: "Capture",
    review_title: "Review the number",
    barcode_title: "Barcode",
    open_camera: "Open camera",
    retry: "Retry",
    stop: "Stop",
    new_capture: "New capture",
    try_next: "Try next",
    capture_button: "Capture",
    switch_camera: "Switch",
    sample_button: "Sample",
    generate_barcode: "Generate barcode",
    clear: "Clear",
    reset_zoom: "Reset zoom",
    status_standby: "Standby",
    status_no_signal: "No signal",
    status_connecting: "Connecting",
    status_live: "Live",
    status_sample: "Sample",
    status_captured: "Captured",
    symbology_code128: "CODE 128",
    camera_starting_title: "Starting camera",
    camera_starting_detail: "Waiting for a frame. Allow camera access if prompted.",
    camera_missing_title: "No camera found",
    camera_missing_detail: "Connect a webcam and click Retry.",
    camera_denied_title: "Camera access denied",
    camera_denied_detail: "Allow camera access in your system settings, then click Retry.",
    camera_format_title: "Unsupported video format",
    camera_format_detail: "Try a camera with a standard 720p or 480p video mode.",
    camera_disconnected_title: "Camera disconnected",
    camera_disconnected_detail: "Reconnect the camera and click Retry.",
    camera_timeout_title: "Camera timed out",
    camera_timeout_detail: "Check the connection and camera permissions.",
    camera_unavailable_title: "Could not open camera",
    camera_unavailable_detail: "Close other camera apps and check permissions.",
    camera_off_title: "Camera off",
    camera_off_detail: "Open the camera or try the sample.",
    guidance_reading: "Reading digits on this device…",
    guidance_ready_to_scan: "Ready to scan. Editing the number removes this barcode.",
    guidance_compare_digits: "Compare every digit with the image and correct any mistakes.",
    guidance_uncertain: "Uncertain reading. Verify every digit before generating.",
    guidance_no_digits: "No digits found. Move closer, improve the lighting or type the number.",
    guidance_ambiguous: "Ambiguous reading. Frame one line of digits or type the number.",
    guidance_ocr_unavailable: "Local OCR unavailable. Type the number or try a clearer capture.",
    guidance_read_failed: "Could not read the image. Try again or type the number.",
    guidance_digits_only: "Use digits 0–9 only. Remove any signs, spaces or line breaks.",
    guidance_center_digits: "Center one line of digits inside the guides and click Capture.",
    guidance_capture_or_type: "Capture a printed number or type it here. Leading zeros are preserved.",
    guidance_check_then_generate: "Check the digits, then click Generate barcode.",
    number_label: "Number",
    readings_differ: "Readings differ. Enter the number.",
    uncertain_verify_all: "Uncertain reading. Verify all digits.",
    review_all_digits: "Review all digits",
    barcode_placeholder: "Your barcode will appear here.",
    enlarge_for_barcode: "Enlarge the window to see the full barcode.",
    enlarge_or_reduce_zoom: "Enlarge the window or reduce the zoom to continue.",
    quality_ready: "Ready to capture",
    quality_too_dark: "Too dark: add light or move toward a light source",
    quality_too_bright_or_glare: "Too bright or glare: tilt the label or diffuse the light",
    quality_blurry: "Blurry: hold steady and let the camera focus",
    quality_low_contrast: "Low contrast: fill the guide with the barcode and avoid shadows",
    wrong_prefix: "value does not start with the required prefix",
    check_digit_mismatch: "check digit does not match",
    empty_input: "input is empty",
    guidance_invalid_input: "This value is not valid for the selected symbology.",
    notice_copied: "Value copied to the clipboard.",
    notice_continuous_on: "Continuous capture on. Review is still required before generating.",
    notice_continuous_off: "Continuous capture off.",
    notice_typing_scheduled: "Switch to the target app now; typing starts in 3 seconds.",
    notice_dispatched: "Value sent to the configured destination.",
    guidance_clipped: "Digits are cut off at the guide edge. Move the paper back so the whole number fits inside the green corners.",
};

const ES: Strings = Strings {
    lang: Lang::Es,
    app_title: "WebcamBarcode",
    tagline: "Del papel al código de barras",
    processed_locally: "Procesado localmente",
    capture_title: "Captura",
    review_title: "Revisar el número",
    barcode_title: "Código de barras",
    open_camera: "Abrir cámara",
    retry: "Reintentar",
    stop: "Detener",
    new_capture: "Nueva captura",
    try_next: "Probar otra",
    capture_button: "Capturar",
    switch_camera: "Cambiar",
    sample_button: "Ejemplo",
    generate_barcode: "Generar código de barras",
    clear: "Borrar",
    reset_zoom: "Restablecer zoom",
    status_standby: "En espera",
    status_no_signal: "Sin señal",
    status_connecting: "Conectando",
    status_live: "En vivo",
    status_sample: "Ejemplo",
    status_captured: "Capturada",
    symbology_code128: "CODE 128",
    camera_starting_title: "Iniciando la cámara",
    camera_starting_detail: "Esperando una imagen. Permite el acceso a la cámara si se te solicita.",
    camera_missing_title: "No se encontró ninguna cámara",
    camera_missing_detail: "Conecta una cámara web y haz clic en Reintentar.",
    camera_denied_title: "Acceso a la cámara denegado",
    camera_denied_detail: "Permite el acceso a la cámara en los ajustes del sistema y luego haz clic en Reintentar.",
    camera_format_title: "Formato de video no compatible",
    camera_format_detail: "Prueba con una cámara que tenga un modo de video estándar de 720p o 480p.",
    camera_disconnected_title: "Cámara desconectada",
    camera_disconnected_detail: "Vuelve a conectar la cámara y haz clic en Reintentar.",
    camera_timeout_title: "La cámara no respondió",
    camera_timeout_detail: "Revisa la conexión y los permisos de la cámara.",
    camera_unavailable_title: "No se pudo abrir la cámara",
    camera_unavailable_detail: "Cierra las demás aplicaciones de cámara y revisa los permisos.",
    camera_off_title: "Cámara apagada",
    camera_off_detail: "Abre la cámara o prueba con el ejemplo.",
    guidance_reading: "Leyendo los dígitos en este dispositivo…",
    guidance_ready_to_scan: "Listo para escanear. Si editas el número, se eliminará este código de barras.",
    guidance_compare_digits: "Compara cada dígito con la imagen y corrige cualquier error.",
    guidance_uncertain: "Lectura insegura. Verifica cada dígito antes de generar el código.",
    guidance_no_digits: "No se encontraron dígitos. Acércate, mejora la iluminación o escribe el número.",
    guidance_ambiguous: "Lectura ambigua. Encuadra una sola línea de dígitos o escribe el número.",
    guidance_ocr_unavailable: "El OCR local no está disponible. Escribe el número o prueba con una captura más nítida.",
    guidance_read_failed: "No se pudo leer la imagen. Inténtalo de nuevo o escribe el número.",
    guidance_digits_only: "Usa solo dígitos del 0 al 9. Quita signos, espacios y saltos de línea.",
    guidance_center_digits: "Centra una línea de dígitos dentro de las guías y haz clic en Capturar.",
    guidance_capture_or_type: "Captura un número impreso o escríbelo aquí. Los ceros a la izquierda se conservan.",
    guidance_check_then_generate: "Revisa los dígitos y luego haz clic en Generar código de barras.",
    number_label: "Número",
    readings_differ: "Las lecturas difieren. Ingresa el número.",
    uncertain_verify_all: "Lectura insegura. Verifica todos los dígitos.",
    review_all_digits: "Revisa todos los dígitos",
    barcode_placeholder: "Tu código de barras aparecerá aquí.",
    enlarge_for_barcode: "Amplía la ventana para ver el código de barras completo.",
    enlarge_or_reduce_zoom: "Amplía la ventana o reduce el zoom para continuar.",
    quality_ready: "Listo para capturar",
    quality_too_dark: "Demasiado oscuro: agrega luz o acércate a una fuente de luz",
    quality_too_bright_or_glare: "Demasiado brillo o reflejo: inclina la etiqueta o suaviza la luz",
    quality_blurry: "Borrosa: mantén la posición y deja que la cámara enfoque",
    quality_low_contrast: "Contraste bajo: llena la guía con el código de barras y evita las sombras",
    wrong_prefix: "el valor no comienza con el prefijo requerido",
    check_digit_mismatch: "el dígito verificador no coincide",
    empty_input: "la entrada está vacía",
    guidance_invalid_input: "Este valor no es válido para la simbología seleccionada.",
    notice_copied: "Valor copiado al portapapeles.",
    notice_continuous_on: "Captura continua activada. La revisión sigue siendo necesaria antes de generar.",
    notice_continuous_off: "Captura continua desactivada.",
    notice_typing_scheduled: "Cambia ahora a la aplicación destino; el tipeo comienza en 3 segundos.",
    notice_dispatched: "Valor enviado al destino configurado.",
    guidance_clipped: "Hay dígitos cortados en el borde de la guía. Aleja el papel para que todo el número quede dentro de las esquinas verdes.",
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Every static field, paired with its name for failure messages.
    /// Adding a field to `Strings` without listing it here fails review,
    /// not compilation, so keep this list exhaustive.
    fn all_fields(s: &Strings) -> Vec<(&'static str, &'static str)> {
        vec![
            ("app_title", s.app_title),
            ("tagline", s.tagline),
            ("processed_locally", s.processed_locally),
            ("capture_title", s.capture_title),
            ("review_title", s.review_title),
            ("barcode_title", s.barcode_title),
            ("open_camera", s.open_camera),
            ("retry", s.retry),
            ("stop", s.stop),
            ("new_capture", s.new_capture),
            ("try_next", s.try_next),
            ("capture_button", s.capture_button),
            ("switch_camera", s.switch_camera),
            ("sample_button", s.sample_button),
            ("generate_barcode", s.generate_barcode),
            ("clear", s.clear),
            ("reset_zoom", s.reset_zoom),
            ("status_standby", s.status_standby),
            ("status_no_signal", s.status_no_signal),
            ("status_connecting", s.status_connecting),
            ("status_live", s.status_live),
            ("status_sample", s.status_sample),
            ("status_captured", s.status_captured),
            ("symbology_code128", s.symbology_code128),
            ("camera_starting_title", s.camera_starting_title),
            ("camera_starting_detail", s.camera_starting_detail),
            ("camera_missing_title", s.camera_missing_title),
            ("camera_missing_detail", s.camera_missing_detail),
            ("camera_denied_title", s.camera_denied_title),
            ("camera_denied_detail", s.camera_denied_detail),
            ("camera_format_title", s.camera_format_title),
            ("camera_format_detail", s.camera_format_detail),
            ("camera_disconnected_title", s.camera_disconnected_title),
            ("camera_disconnected_detail", s.camera_disconnected_detail),
            ("camera_timeout_title", s.camera_timeout_title),
            ("camera_timeout_detail", s.camera_timeout_detail),
            ("camera_unavailable_title", s.camera_unavailable_title),
            ("camera_unavailable_detail", s.camera_unavailable_detail),
            ("camera_off_title", s.camera_off_title),
            ("camera_off_detail", s.camera_off_detail),
            ("guidance_reading", s.guidance_reading),
            ("guidance_ready_to_scan", s.guidance_ready_to_scan),
            ("guidance_compare_digits", s.guidance_compare_digits),
            ("guidance_uncertain", s.guidance_uncertain),
            ("guidance_no_digits", s.guidance_no_digits),
            ("guidance_ambiguous", s.guidance_ambiguous),
            ("guidance_ocr_unavailable", s.guidance_ocr_unavailable),
            ("guidance_read_failed", s.guidance_read_failed),
            ("guidance_digits_only", s.guidance_digits_only),
            ("guidance_center_digits", s.guidance_center_digits),
            ("guidance_capture_or_type", s.guidance_capture_or_type),
            (
                "guidance_check_then_generate",
                s.guidance_check_then_generate,
            ),
            ("number_label", s.number_label),
            ("readings_differ", s.readings_differ),
            ("uncertain_verify_all", s.uncertain_verify_all),
            ("review_all_digits", s.review_all_digits),
            ("barcode_placeholder", s.barcode_placeholder),
            ("enlarge_for_barcode", s.enlarge_for_barcode),
            ("enlarge_or_reduce_zoom", s.enlarge_or_reduce_zoom),
            ("quality_ready", s.quality_ready),
            ("quality_too_dark", s.quality_too_dark),
            ("quality_too_bright_or_glare", s.quality_too_bright_or_glare),
            ("quality_blurry", s.quality_blurry),
            ("quality_low_contrast", s.quality_low_contrast),
            ("wrong_prefix", s.wrong_prefix),
            ("check_digit_mismatch", s.check_digit_mismatch),
            ("empty_input", s.empty_input),
            ("guidance_invalid_input", s.guidance_invalid_input),
            ("notice_copied", s.notice_copied),
            ("notice_continuous_on", s.notice_continuous_on),
            ("notice_continuous_off", s.notice_continuous_off),
            ("notice_typing_scheduled", s.notice_typing_scheduled),
            ("notice_dispatched", s.notice_dispatched),
            ("guidance_clipped", s.guidance_clipped),
        ]
    }

    #[test]
    fn every_field_is_non_empty_in_both_languages() {
        for lang in Lang::ALL {
            let s = strings(lang);
            assert_eq!(s.lang, lang);
            let fields = all_fields(&s);
            assert_eq!(fields.len(), 74, "keep all_fields exhaustive");
            for (name, value) in fields {
                assert!(!value.trim().is_empty(), "{lang:?} field {name} is empty");
            }
        }
    }

    #[test]
    fn english_buttons_match_current_ui_literals() {
        let s = strings(Lang::En);
        assert_eq!(s.open_camera, "Open camera");
        assert_eq!(s.retry, "Retry");
        assert_eq!(s.stop, "Stop");
        assert_eq!(s.new_capture, "New capture");
        assert_eq!(s.try_next, "Try next");
        assert_eq!(s.capture_button, "Capture");
        assert_eq!(s.switch_camera, "Switch");
        assert_eq!(s.sample_button, "Sample");
        assert_eq!(s.generate_barcode, "Generate barcode");
        assert_eq!(s.clear, "Clear");
        assert_eq!(s.reset_zoom, "Reset zoom");
    }

    #[test]
    fn english_key_texts_match_current_ui_literals() {
        let s = strings(Lang::En);
        assert_eq!(s.app_title, "WebcamBarcode");
        assert_eq!(s.tagline, "From paper to barcode");
        assert_eq!(s.processed_locally, "Processed locally");
        assert_eq!(s.capture_title, "Capture");
        assert_eq!(s.review_title, "Review the number");
        assert_eq!(s.barcode_title, "Barcode");
        assert_eq!(s.status_standby, "Standby");
        assert_eq!(s.status_no_signal, "No signal");
        assert_eq!(s.status_connecting, "Connecting");
        assert_eq!(s.status_live, "Live");
        assert_eq!(s.status_sample, "Sample");
        assert_eq!(s.status_captured, "Captured");
        assert_eq!(s.symbology_code128, "CODE 128");
        assert_eq!(s.camera_missing_title, "No camera found");
        assert_eq!(s.camera_denied_title, "Camera access denied");
        assert_eq!(s.camera_off_detail, "Open the camera or try the sample.");
        assert_eq!(s.guidance_reading, "Reading digits on this device…");
        assert_eq!(
            s.guidance_digits_only,
            "Use digits 0–9 only. Remove any signs, spaces or line breaks."
        );
        assert_eq!(s.number_label, "Number");
        assert_eq!(s.readings_differ, "Readings differ. Enter the number.");
        assert_eq!(s.barcode_placeholder, "Your barcode will appear here.");
        assert_eq!(
            s.enlarge_or_reduce_zoom,
            "Enlarge the window or reduce the zoom to continue."
        );
        assert_eq!(s.quality_ready, "Ready to capture");
        assert_eq!(s.check_digit_mismatch, "check digit does not match");
    }

    #[test]
    fn spanish_is_translated_except_brand_and_symbology() {
        let en = all_fields(&strings(Lang::En));
        let es = all_fields(&strings(Lang::Es));
        for ((en_name, en_text), (es_name, es_text)) in en.into_iter().zip(es) {
            assert_eq!(en_name, es_name);
            if matches!(en_name, "app_title" | "symbology_code128") {
                assert_eq!(en_text, es_text, "{en_name} must stay untranslated");
            } else {
                assert_ne!(en_text, es_text, "{en_name} is not translated");
            }
        }
        let es = strings(Lang::Es);
        assert_eq!(es.open_camera, "Abrir cámara");
        assert_eq!(es.generate_barcode, "Generar código de barras");
        assert_eq!(es.number_label, "Número");
    }

    #[test]
    fn lang_codes_round_trip_and_reject_unknown() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), Some(lang));
        }
        assert_eq!(Lang::En.code(), "en");
        assert_eq!(Lang::Es.code(), "es");
        assert_eq!(Lang::from_code("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_code("ES_mx"), Some(Lang::Es));
        assert_eq!(Lang::from_code(" es "), Some(Lang::Es));
        assert_eq!(Lang::from_code("fr"), None);
        assert_eq!(Lang::from_code(""), None);
        assert_eq!(Lang::default(), Lang::En);
    }

    #[test]
    fn dynamic_texts_insert_values_and_preserve_leading_zeros() {
        let en = strings(Lang::En);
        let es = strings(Lang::Es);
        assert_eq!(en.live_with_camera_count(2, 3), "Live  2/3");
        assert_eq!(es.live_with_camera_count(2, 3), "En vivo  2/3");
        assert_eq!(en.digit_counter(7, 48), "7 / 48");
        assert_eq!(es.digit_counter(0, 48), "0 / 48");
        assert_eq!(
            en.too_long_message(48),
            "Too long. Replace the entire value with up to 48 digits."
        );
        assert!(es.too_long_message(48).contains("48"));
        assert_eq!(
            en.expected_digit_count(13, 8),
            "expected exactly 13 digits, got 8"
        );
        assert!(es.expected_digit_count(13, 8).contains("13"));
        assert_eq!(
            en.invalid_check_digit("0", "7"),
            "invalid check digit: expected 0, got 7"
        );
        // Digit strings go in verbatim: zero padding is never stripped.
        assert!(en.invalid_check_digit("007", "0").contains("007"));
        assert!(es.invalid_check_digit("007", "0").contains("007"));
        assert_eq!(
            en.could_not_start("boom"),
            "WebcamBarcode could not start: boom"
        );
        assert!(es.could_not_start("boom").ends_with(": boom"));
    }
}
