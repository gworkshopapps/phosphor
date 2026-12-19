//! Has the graphics chip stopped finishing frames? Metal takes 4096 pieces of unfinished work and then blocks whoever
//! hands over the next one, for good: Phosphor froze inside the driver until the watchdog ended it (report #401). wgpu
//! only counts work not handed over yet, so it doesn't see it coming. Here: a chip that finished nothing for a moment
//! gets no new frames (it may catch up: macOS gives up on a stuck piece by itself after some seconds), and one that
//! stays that way counts as stopped (the app then starts again with the show, as after a graphics card reset).

use super::*;

/// Seconds without a finished frame before no more are handed over (well short of 4096 pieces at any frame rate).
const BEHIND_AFTER: f64 = 1.5;
/// Seconds without a finished frame before the chip counts as stopped (macOS gives up on a stuck piece after about 5).
const STOPPED_AFTER: f64 = 8.0;
/// The most one look adds: time nobody looked (the computer slept, the program stood still) isn't the chip's.
const MOST_A_LOOK: f64 = 0.25;

/// How the graphics chip keeps up with the frames it's given (`Engine::gpu_pace`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuPace {
    Keeping,
    /// Nothing finished for a moment: hand over nothing more until it goes on.
    Behind,
    /// Nothing finished for many seconds: it won't go on by itself.
    Stopped,
}

#[derive(Default)]
pub(crate) struct GpuWatch {
    looked: Option<std::time::Instant>,
    done: u64,
    waited: f64,
}

impl GpuWatch {
    /// `given` = the last frame handed over, `done` = the last one finished, `dt` = seconds since the last look.
    fn look(&mut self, given: u64, done: u64, dt: f64) -> GpuPace {
        if done >= given || done != self.done {
            self.done = done;
            self.waited = 0.0;
            return GpuPace::Keeping;
        }
        self.waited += dt.clamp(0.0, MOST_A_LOOK);
        match self.waited {
            w if w >= STOPPED_AFTER => GpuPace::Stopped,
            w if w >= BEHIND_AFTER => GpuPace::Behind,
            _ => GpuPace::Keeping,
        }
    }
}

impl Engine {
    /// Does the graphics chip still finish the frames it's given? Ask before each frame (never waits). Metal only:
    /// elsewhere the driver resets a chip that stopped, and the device is lost.
    pub fn gpu_pace(&mut self) -> GpuPace {
        if !cfg!(target_os = "macos") {
            return GpuPace::Keeping;
        }
        let caught_up = self.gpu_caught_up();
        let now = std::time::Instant::now();
        let dt = self.gpu_watch.looked.replace(now).map_or(0.0, |t| now.duration_since(t).as_secs_f64());
        let given = self.frame_index;
        let done = if caught_up { given } else { self.frames_done() };
        self.gpu_watch.look(given, done, dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks 60 times a second for `secs`; the last answer.
    fn watch(w: &mut GpuWatch, given: u64, done: u64, secs: f64) -> GpuPace {
        let mut last = GpuPace::Keeping;
        for _ in 0..(secs * 60.0).round() as u64 {
            last = w.look(given, done, 1.0 / 60.0);
        }
        last
    }

    #[test]
    fn a_stuck_chip_is_waited_for_and_then_counts_as_stopped() {
        let mut w = GpuWatch::default();
        assert_eq!(watch(&mut w, 10, 10, 60.0), GpuPace::Keeping, "caught up");
        assert_eq!(watch(&mut w, 20, 10, 1.0), GpuPace::Keeping);
        assert_eq!(watch(&mut w, 20, 10, 1.0), GpuPace::Behind);
        assert_eq!(w.look(20, 11, 0.01), GpuPace::Keeping, "one finished: it goes on");
        assert_eq!(watch(&mut w, 20, 11, 7.0), GpuPace::Behind);
        assert_eq!(watch(&mut w, 20, 11, 2.0), GpuPace::Stopped);
        assert_eq!(w.look(20, 20, 0.01), GpuPace::Keeping);
    }

    #[test]
    fn slow_frames_and_sleep_are_no_stop() {
        // A frame every 4 s: waited for, never stopped.
        let mut w = GpuWatch::default();
        for f in 1..20 {
            assert_ne!(watch(&mut w, f + 1, f, 4.0), GpuPace::Stopped);
        }
        // An hour nobody looked (asleep) counts as one look.
        let mut w = GpuWatch::default();
        assert_eq!(w.look(5, 4, 0.0), GpuPace::Keeping);
        assert_eq!(w.look(5, 4, 3600.0), GpuPace::Keeping);
    }
}
