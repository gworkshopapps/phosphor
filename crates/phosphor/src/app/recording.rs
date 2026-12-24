//! Starting and stopping the stream / recording: now, or on the next bar of the clock (`StreamSettings::on_bar`).
use super::State;

impl State {
    /// Starts the stream or recording at the canvas size.
    pub(crate) fn stream_start(&mut self, now: f64) {
        let (w, h) = (self.comp.width, self.comp.height);
        if self.source_gone(self.stream.settings.source) {
            self.notice = Some(crate::ui::notice::problem(SOURCE_GONE));
            return;
        }
        self.stream.settings.next_take();
        self.notice = self.stream.start(w, h, now).err().map(crate::ui::notice::problem);
    }

    /// Stops it; a finished recording goes into the media bin, ready to play.
    pub(crate) fn stream_stop(&mut self) {
        self.stream.stop();
        if self.stream.settings.destination == crate::stream::Destination::File {
            let path = self.stream.settings.recorded_path();
            self.recording_saved(&path);
        }
    }

    /// Start (or stop) now, or on the next bar when that's set. Pressing again while waiting cancels.
    pub(crate) fn stream_toggle(&mut self, now: f64) {
        // (Between two tries of a lost connection it's still on: Stop has to end it.)
        let start = !self.stream.active();
        if !self.stream.settings.on_bar {
            if start { self.stream_start(now) } else { self.stream_stop() }
            return;
        }
        self.stream_bar = match self.stream_bar {
            Some(_) => None,
            None => Some((start, bar_of(self.clock.beats(now)))),
        };
    }

    pub(crate) fn source_gone(&self, id: u64) -> bool {
        id != 0 && !self.comp.layers.iter().any(|l| l.id == id) && self.comp.group(id).is_none() && self.comp.comp(id).is_none()
    }

    /// Recordings that can't go on (the canvas changed size, their layer is gone, the disk is full) end with a word about it.
    /// Every frame.
    pub(crate) fn run_recordings(&mut self, now: f64) {
        if self.offline.is_some() {
            return;
        }
        let (w, h) = (self.comp.width, self.comp.height);
        let mut ended = Vec::new();
        for i in 0..=self.recorders.len() {
            let gone = self.source_gone(if i == 0 { self.stream.settings.source } else { self.recorders[i - 1].settings.source });
            let r = if i == 0 { &mut self.stream } else { &mut self.recorders[i - 1] };
            if r.running() && gone && r.settings.destination == crate::stream::Destination::File {
                r.end_early("what it recorded was deleted");
            }
            r.canvas_size(w, h, now);
            if let Some(why) = r.take_stopped() {
                ended.push((r.settings.recorded_path(), why));
            }
        }
        for (path, why) in ended {
            self.recording_saved(&path);
            self.notice = Some(crate::ui::notice::problem(format!("Recording stopped: {why}. What was recorded until then: {path}")));
        }
    }

    /// Another project opened: a layer's number means another layer there.
    pub(crate) fn recordings_to_program(&mut self) {
        if self.offline.is_some() {
            return;
        }
        for r in std::iter::once(&mut self.stream).chain(self.recorders.iter_mut()).filter(|r| r.settings.source != 0) {
            if r.running() && r.settings.destination == crate::stream::Destination::File {
                r.end_early("another project opened");
            }
            r.settings.source = 0;
        }
    }

    /// Waiting for the next bar: goes when the clock gets there. Every frame.
    pub(crate) fn run_stream_bar(&mut self, now: f64) {
        let Some((start, bar)) = self.stream_bar else { return };
        if bar_of(self.clock.beats(now)) > bar {
            self.stream_bar = None;
            if start { self.stream_start(now) } else { self.stream_stop() }
        }
    }
}

/// The layer, group or comp picked to be recorded isn't in the project any more.
pub(crate) const SOURCE_GONE: &str = "What it should record is gone: choose another picture";

/// Which bar (of four beats) the clock is in.
fn bar_of(beats: f64) -> i64 {
    (beats / 4.0).floor() as i64
}

#[cfg(test)]
mod tests {
    #[test]
    fn bars_are_four_beats() {
        assert_eq!((super::bar_of(0.0), super::bar_of(3.99), super::bar_of(4.0), super::bar_of(-0.5)), (0, 0, 1, -1));
    }
}
