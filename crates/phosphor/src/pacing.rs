//! Frame pacing for outputs that run slower than the display (recording, streaming, the network
//! session, NDI): "is a frame due at N fps?". One component so every output paces the same way.

#[derive(Clone, Copy, Debug, Default)]
pub struct FramePacer {
    next: f64,
}

impl FramePacer {
    /// True once per 1/fps seconds. After a stall it skips ahead rather than bursting frames.
    pub fn due(&mut self, now: f64, fps: u32) -> bool {
        let step = 1.0 / fps.max(1) as f64;
        // A frame that arrives a little early (display jitter at the same rate) still counts as this one.
        if now < self.next - 0.25 * step {
            return false;
        }
        // On time: keep the steady cadence. Late by more than a frame: restart from now.
        self.next = if self.next + step < now { now + step } else { self.next + step };
        true
    }

    /// Start pacing from `now` (e.g. when a recording begins).
    pub fn reset(&mut self, now: f64) {
        self.next = now;
    }
}

/// Which frames of a recording or stream are missing, so each can be made up for by showing the one before it longer:
/// a movie's time is its number of frames, and one lost while FFmpeg starts made the picture run ahead of the sound
/// from then on (0.2 to 0.4 s, 2026-12-24).
#[derive(Clone, Copy, Debug, Default)]
pub struct Timeline {
    /// When the first frame's time began, and when the last frame was due.
    from: f64,
    last: f64,
    fps: f64,
    /// Frames due so far, lost ones included.
    due: u64,
    /// Lost since the last frame that went out: skipped here (a stall), or refused by an encoder that was busy.
    skipped: u64,
    refused: u64,
    /// Times a busy encoder lost too much to make up for.
    gave_up: u32,
}

impl Timeline {
    /// After this long the encoder should be up to speed.
    const STARTING: f64 = 5.0;

    pub fn begin(&mut self, now: f64) {
        *self = Self { from: now, last: now, ..Default::default() };
    }

    /// The first frame comes `ago` seconds (real ones) after the movie began. The show's own clock may have jumped in
    /// between (it does while Phosphor starts), and frames nobody lost would be made up for.
    pub fn first(&mut self, now: f64, ago: f64) {
        if self.due == 0 {
            self.from = now - ago;
        }
    }

    /// A frame is due (what `FramePacer` said); notes those that were skipped before it.
    pub fn frame(&mut self, now: f64, fps: u32) {
        (self.last, self.fps) = (now, fps.max(1) as f64);
        let missing = ((now - self.from) * self.fps - self.due as f64).max(0.0) as u64;
        self.skipped += missing;
        self.due += missing + 1;
    }

    /// The frame wasn't taken: the encoder is still busy with the ones before it.
    pub fn refused(&mut self) {
        // An encoder too slow for this picture never catches up: more frames to make up for would only slow it more.
        if self.gave_up >= 3 {
            return;
        }
        self.refused += 1;
        if self.last - self.from > Self::STARTING && self.refused as f64 > self.fps {
            self.refused = 0;
            self.gave_up += 1;
        }
    }

    /// How many frames longer the one before stays, now that a new one goes out (`took` once it did).
    pub fn hold(&self) -> u32 {
        (self.skipped + self.refused).min(u32::MAX as u64) as u32
    }

    pub fn took(&mut self) {
        (self.skipped, self.refused) = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::{FramePacer, Timeline};

    /// Frames an encoder gets in `secs` of a 60 Hz show recorded at 30 fps, `busy` = the encoder takes none now,
    /// `stall` = the show itself stands still now.
    fn recorded(secs: f64, busy: impl Fn(f64) -> bool, stall: impl Fn(f64) -> bool) -> u64 {
        let (mut p, mut t, mut out) = (FramePacer::default(), Timeline::default(), 0);
        p.reset(7.0);
        t.begin(7.0);
        for i in 0..(secs * 60.0) as u32 {
            let at = i as f64 / 60.0;
            if stall(at) || !p.due(7.0 + at, 30) {
                continue;
            }
            t.frame(7.0 + at, 30);
            if busy(at) {
                t.refused();
            } else {
                out += t.hold() as u64 + 1;
                t.took();
            }
        }
        out
    }

    #[test]
    fn lost_frames_are_made_up_for() {
        assert_eq!(recorded(20.0, |_| false, |_| false), 600, "nothing lost, nothing added");
        assert_eq!(recorded(20.0, |t| (0.1..0.55).contains(&t), |_| false), 600, "FFmpeg starting");
        assert_eq!(recorded(20.0, |t| (0.1..2.9).contains(&t), |_| false), 600, "FFmpeg starting slowly");
        let stalled = recorded(20.0, |_| false, |t| (4.0..5.51).contains(&t) || (9.0..9.12).contains(&t));
        assert!((599..=601).contains(&stalled), "the show stood still twice: {stalled}");
    }

    #[test]
    fn a_jump_of_the_shows_clock_at_the_start_loses_no_frames() {
        let mut t = Timeline::default();
        t.begin(0.0);
        t.first(0.81, 0.03);
        t.frame(0.81, 30);
        assert_eq!(t.hold(), 0, "0.03 s went by, not 0.81");
        t.first(0.9, 0.12);
        t.frame(0.81 + 1.0 / 30.0, 30);
        assert_eq!(t.hold(), 0, "only the first frame counts");
        let mut slow = Timeline::default();
        slow.begin(0.0);
        slow.first(0.81, 0.5);
        slow.frame(0.81, 30);
        assert!((14..=15).contains(&slow.hold()), "half a second that really went by is made up for: {}", slow.hold());
    }

    /// An encoder that takes two frames in three all the time gets those and no more.
    #[test]
    fn a_slow_encoder_isnt_given_more_and_more() {
        let mut t = Timeline::default();
        t.begin(0.0);
        for i in 0..3000 {
            t.frame(i as f64 / 30.0, 30);
            t.refused();
        }
        assert_eq!(t.hold(), 0);
    }

    #[test]
    fn paces_and_recovers_from_stalls() {
        let mut p = FramePacer::default();
        // 120 Hz display, 30 fps output: one frame in four.
        let frames = (0..480).filter(|i| p.due(*i as f64 / 120.0, 30)).count();
        assert!((119..=121).contains(&frames), "{frames}");
        // A one-second stall gives one frame, not a burst of 30.
        let after = (0..4).filter(|i| p.due(5.0 + *i as f64 / 1000.0, 30)).count();
        assert_eq!(after, 1);
    }
}
