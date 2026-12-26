//! More recorders: besides the main stream / recording, up to `MAX` file recorders at once, each with its own
//! source (the program, or a layer, group or comp), file and format. Each reads its own monitor slot
//! (`FIRST_KEY + i`) at its own frame rate.

use super::State;
use crate::stream::{Destination, StreamSettings, Streamer};

pub(crate) const MAX: usize = 8;
/// Monitor keys for recorder `i`: `FIRST_KEY + i` (clear of preview windows and the tools at 250 and up).
pub(crate) const FIRST_KEY: u8 = 230;

/// A new recorder's settings: a file recording of the program at the canvas size.
pub(crate) fn new_settings() -> StreamSettings {
    StreamSettings { destination: Destination::File, height: 0, ..Default::default() }
}

impl State {
    pub(crate) fn recorder_add(&mut self) {
        if self.recorders.len() < MAX {
            self.recorders.push(Streamer::new(new_settings()));
        }
    }

    /// Starts or stops recorder `i`; a finished recording goes into the media bin.
    pub(crate) fn recorder_toggle(&mut self, i: usize, now: f64) {
        let (w, h) = (self.comp.width, self.comp.height);
        let gone = self.recorders.get(i).is_some_and(|r| !r.running() && self.source_gone(r.settings.source));
        let Some(r) = self.recorders.get_mut(i) else { return };
        if gone {
            self.notice = Some(crate::ui::notice::problem(super::recording::SOURCE_GONE));
            return;
        }
        if !r.running() {
            r.settings.destination = Destination::File;
            // No file yet: asked for now, and the recording starts once it's picked.
            #[cfg(not(target_arch = "wasm32"))]
            if r.settings.file_path.trim().is_empty() {
                self.record_when_named = Some(i);
                self.dialogs.save_file(crate::dialogs::Purpose::RecorderFile(i), ("Video", &["mp4", "mov"]), "Phosphor take.mp4");
                return;
            }
            r.mute_audio = true;
            r.settings.next_take();
            self.notice = r.start(w, h, now).err().map(crate::ui::notice::problem);
            return;
        }
        r.stop();
        let path = r.settings.recorded_path();
        self.recording_saved(&path);
    }

    /// The file window for recorder `i` closed with `path` (None = canceled): the recording starts if Record asked for it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn recorder_named(&mut self, i: usize, path: Option<String>, now: f64) {
        let asked = self.record_when_named.take();
        let Some(r) = self.recorders.get_mut(i) else { return };
        if take_name(&mut r.settings, asked == Some(i), path) && !r.running() {
            self.recorder_toggle(i, now);
        }
    }

    /// A recording that just finished: into the media bin, and say where it is.
    pub(crate) fn recording_saved(&mut self, path: &str) {
        let name = std::path::Path::new(path).file_name().map_or(path.to_string(), |n| n.to_string_lossy().to_string());
        self.comp.add_media(&name, path);
        self.notice = Some(format!("Recording saved: {path} (in the media bin)"));
    }

    /// The recorders' settings, to remember between runs.
    pub(crate) fn recorder_settings(&self) -> Vec<StreamSettings> {
        self.recorders.iter().map(|r| r.settings.clone()).collect()
    }
}

/// The file picked for a recorder (None = canceled, its file stays as it was). True = Record asked for it: start now.
#[cfg(not(target_arch = "wasm32"))]
fn take_name(settings: &mut StreamSettings, record_asked: bool, path: Option<String>) -> bool {
    let Some(path) = path else { return false };
    settings.file_path = path;
    record_asked
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{new_settings, take_name};

    /// Record without a file asks for one and then records; choosing a file by itself records nothing.
    #[test]
    fn record_starts_once_its_file_is_named() {
        let mut s = new_settings();
        assert!(s.file_path.is_empty(), "a new recorder has no file: Record asks for one");
        assert!(!take_name(&mut s, true, None) && s.file_path.is_empty(), "canceled: nothing starts");
        assert!(take_name(&mut s, true, Some("take.mp4".into())), "named: it records");
        assert_eq!(s.file_path, "take.mp4");
        assert!(!take_name(&mut s, false, Some("other.mp4".into())), "only another file picked");
        assert_eq!(s.file_path, "other.mp4");
    }
}
