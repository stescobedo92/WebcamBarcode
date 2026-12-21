use crate::{
    barcode::Barcode,
    camera::{Camera, Problem},
    frame::Frame,
    number::{Digits, Invalid},
    ocr::{self, Reading},
};
use std::sync::Arc;

pub enum Source {
    Idle,
    Live(Camera),
    Error(Problem),
    Still { example: bool },
}

#[derive(Default)]
pub struct Editor {
    pub text: String,
    pub reading: Option<Reading>,
    pub code: Option<Barcode>,
}

impl Editor {
    pub fn edit(&mut self, text: String) {
        self.code = None;
        self.reading = None;
        self.text = text;
    }

    pub fn finish(&mut self, reading: Reading) {
        let suggestion = match &reading {
            Reading::Agreed(value) | Reading::Uncertain(value) => value.as_str(),
            _ => "",
        };
        self.edit(suggestion.to_owned());
        self.reading = Some(reading);
    }

    pub fn validate(&self) -> Result<Digits, Invalid> {
        Digits::parse(&self.text)
    }

    pub fn generate(&mut self) {
        self.code = self.validate().ok().map(Barcode::new);
    }
}

pub struct Workflow {
    pub source: Source,
    pub frame: Option<Arc<Frame>>,
    pub editor: Editor,
    selected_camera: u8,
    recognition: Option<ocr::Job>,
}

impl Default for Workflow {
    fn default() -> Self {
        Self {
            source: Source::Idle,
            frame: None,
            editor: Editor::default(),
            selected_camera: 0,
            recognition: None,
        }
    }
}

#[derive(PartialEq, Eq)]
pub enum Update {
    None,
    Video,
    Status,
    Text,
}

impl Workflow {
    pub fn reading(&self) -> bool {
        self.recognition.is_some()
    }

    pub fn active(&self) -> bool {
        matches!(self.source, Source::Live(_))
    }

    pub fn can_capture(&self) -> bool {
        matches!(&self.source, Source::Live(camera) if camera.fresh() && self.frame.is_some())
    }

    pub fn can_try_next(&self) -> bool {
        // Some V4L2 devices expose metadata-only nodes. Allow a different
        // device to be requested even when the first one never produced video.
        matches!(
            self.source,
            Source::Error(
                Problem::Format | Problem::Unavailable | Problem::Disconnected | Problem::Timeout
            )
        )
    }

    pub fn next_camera(&mut self) {
        self.selected_camera = self.selected_camera.wrapping_add(1);
        self.open();
    }

    pub fn open(&mut self) {
        self.stop();
        // A new session must never show a scannable result from the last sheet.
        self.editor.code = None;
        self.editor.reading = None;
        self.source = Camera::open(self.selected_camera)
            .map_or(Source::Error(Problem::Unavailable), Source::Live);
    }

    pub fn stop(&mut self) {
        self.source = Source::Idle;
        self.frame = None;
        self.recognition = None;
    }

    pub fn capture(&mut self) {
        if self.can_capture() {
            self.recognize(false);
        }
    }

    pub fn example(&mut self, frame: Frame) {
        self.frame = Some(Arc::new(frame));
        self.recognize(true);
    }

    fn recognize(&mut self, example: bool) {
        if let Some(frame) = self.frame.clone() {
            // Drop the camera before starting OCR. A cancelled job never
            // gets another poll, so its result cannot replace a manual edit.
            self.source = Source::Still { example };
            self.editor = Editor::default();
            self.recognition = Some(ocr::Job::start(frame));
        }
    }

    pub fn edit(&mut self, text: String) {
        self.recognition = None;
        self.editor.edit(text);
    }

    pub fn tick(&mut self) -> Update {
        if let Some(job) = &mut self.recognition {
            if let Some(reading) = job.poll() {
                self.recognition = None;
                self.editor.finish(reading);
                return Update::Text;
            }
            return Update::None;
        }

        let problem = match &mut self.source {
            Source::Live(camera) => match camera.next_frame() {
                Ok(Some(frame)) => {
                    let first = self.frame.is_none();
                    self.selected_camera = camera.index;
                    self.frame = Some(Arc::new(frame));
                    return if first { Update::Status } else { Update::Video };
                }
                Ok(None) if !camera.fresh() && self.frame.is_some() => {
                    self.frame = None;
                    return Update::Status;
                }
                Ok(None) => return Update::None,
                Err(problem) => problem,
            },
            _ => return Update::None,
        };
        self.frame = None;
        self.source = Source::Error(problem);
        Update::Status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_camera_is_available_on_a_failed_video_node() {
        let mut workflow = Workflow::default();
        for error in [
            Problem::Format,
            Problem::Unavailable,
            Problem::Timeout,
            Problem::Disconnected,
        ] {
            workflow.source = Source::Error(error);
            assert!(workflow.can_try_next());
        }
        for error in [Problem::Denied, Problem::Missing] {
            workflow.source = Source::Error(error);
            assert!(!workflow.can_try_next());
        }
    }

    #[test]
    fn ocr_requires_explicit_generation_and_edits_invalidate_output() {
        let mut editor = Editor::default();
        editor.finish(Reading::Agreed(Digits::parse("0008").unwrap()));
        assert!(editor.code.is_none());
        editor.edit("0009".into());
        editor.generate();
        assert_eq!(editor.code.as_ref().unwrap().number.as_str(), "0009");
        editor.edit("00090".into());
        assert!(editor.code.is_none());
        editor.edit("00O9".into());
        editor.generate();
        assert!(editor.code.is_none());
    }

    #[test]
    fn new_sample_removes_the_old_code_and_stop_discards_pending_work() {
        let mut state = Workflow::default();
        state.edit("009".into());
        state.editor.generate();
        state.example(crate::sheet::sample("007").unwrap());
        assert!(state.editor.code.is_none());
        assert!(state.editor.text.is_empty());
        state.stop();
        assert!(!state.active() && !state.can_capture());
        assert!(state.tick() == Update::None);
    }

    #[test]
    fn discarded_job_cannot_overwrite_manual_input() {
        let mut state = Workflow::default();
        state.example(Frame::new(64, 48, vec![0; 64 * 48]).unwrap());
        state.edit("007".into());
        state.tick();
        assert!(!state.reading());
        assert_eq!(state.editor.text, "007");
    }

    #[test]
    fn ambiguous_capture_clears_previous_suggestion() {
        let mut editor = Editor::default();
        editor.edit("1".into());
        editor.generate();
        editor.finish(Reading::Conflict(
            Digits::parse("1").unwrap(),
            Digits::parse("7").unwrap(),
        ));
        assert!(editor.code.is_none() && editor.text.is_empty());
    }
}
