//! Has the graphics chip stopped finishing frames? Metal takes 4096 pieces of unfinished work and then blocks whoever
//! hands over the next one, for good: Phosphor froze inside the driver until the watchdog ended it (report #401). wgpu
//! only counts work not handed over yet, so it doesn't see it coming. Here: a chip that finished nothing for a moment
//! gets no new frames (it may catch up: macOS gives up on a stuck piece by itself after some seconds), and one that
//! stays that way counts as stopped (the app then starts again with the show, as after a graphics card reset).
//!
//! And one that does finish them, only slowly (a shader that takes half a second a frame), gets the next frame when it
//! is through with the ones it has ([`Backlog`]). Without that, 60 frames a second went to a card finishing two: the
//! queue grew by minutes and gigabytes until the window stopped answering or the card ran out of memory (reports #457,
//! #458, Windows, 0.5.80; no system was spared).

use super::*;

/// Seconds without a finished frame before no more are handed over (well short of 4096 pieces at any frame rate).
const BEHIND_AFTER: f64 = 1.5;
/// Seconds without a finished frame before the chip counts as stopped (macOS gives up on a stuck piece after about 5).
const STOPPED_AFTER: f64 = 8.0;
/// Off the Mac: seconds a chip that finished nothing is waited for. The driver resets it sooner than that (Windows does
/// after a few seconds), and one that only stopped saying when it's done must not hold the show for good.
const WAITED_ELSEWHERE: f64 = 30.0;
/// The most one look adds: time nobody looked (the computer slept, the program stood still) isn't the chip's.
const MOST_A_LOOK: f64 = 0.25;

/// How the graphics chip keeps up with the frames it's given (`Engine::gpu_pace`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuPace {
    Keeping,
    /// Slow, with enough frames waiting already: skip this one, it gets the next when it has caught up.
    Full,
    /// Nothing finished for a moment: hand over nothing more until it goes on.
    Behind,
    /// Nothing finished for many seconds: it won't go on by itself.
    Stopped,
}

#[derive(Default)]
pub(crate) struct GpuWatch {
    start: Option<std::time::Instant>,
    looked: Option<std::time::Instant>,
    backlog: Backlog,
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

    /// `look` for Windows and Linux: a stuck chip is waited for (the windows slow down too: each picture of theirs is
    /// work for it, 60 a second filled hundreds of megabytes in 15 seconds, reports #473, #480 to #483), but it never
    /// counts as stopped: there the driver resets it and the device is lost.
    fn look_elsewhere(&mut self, given: u64, done: u64, dt: f64) -> GpuPace {
        match self.look(given, done, dt) {
            // (Nothing ever seen finished: this driver may never say.)
            GpuPace::Behind | GpuPace::Stopped if done > 0 && self.waited < WAITED_ELSEWHERE => GpuPace::Behind,
            _ => GpuPace::Keeping,
        }
    }
}

/// Seconds of work that may wait at the graphics chip (always one frame, however long it takes). Measured on a Quadro
/// T1000 and an M-series Mac: with 0.1 s and 4 frames a 55 ms shader lost 15 % of its frames, with these next to none.
const MOST_WAITING: f64 = 0.25;
/// Frames that may wait however quick they are (a healthy chip is one to three behind).
const MOST_FRAMES: u64 = 6;
/// Seconds without a finished frame before one more goes anyway: a driver that doesn't say when it's done must never
/// leave the show standing.
const HELD_AT_MOST: f64 = 10.0;

/// How much work waits at the graphics chip, by how long its frames take (from outside: when each was seen finished).
#[derive(Default)]
pub(crate) struct Backlog {
    done: u64,
    /// When the chip began the frame it's on, as far as can be told: the last one finished, or it had nothing to do.
    began: f64,
    /// Seconds one frame took lately.
    each: f64,
}

impl Backlog {
    /// `given` / `done` as in `GpuWatch::look`, `now` = seconds on any steady clock. True = give it nothing more yet.
    fn full(&mut self, given: u64, done: u64, now: f64) -> bool {
        if done > self.done {
            self.each = (now - self.began).max(0.0) / (done - self.done) as f64;
            self.done = done;
            self.began = now;
        }
        if done >= given {
            self.began = now;
            return false;
        }
        // Nothing has ever been seen finished: this driver may never say.
        if done == 0 {
            return false;
        }
        let on_it = now - self.began;
        if on_it >= HELD_AT_MOST {
            self.began = now;
            return false;
        }
        let each = self.each.max(on_it).max(1.0e-4);
        given - done >= ((MOST_WAITING / each).ceil() as u64).clamp(1, MOST_FRAMES)
    }
}

impl Engine {
    /// Does the graphics chip keep up with the frames it's given? Ask before each frame (never waits).
    /// `Stopped` on Metal only: elsewhere the driver resets a chip that stopped, and the device is lost.
    pub fn gpu_pace(&mut self) -> GpuPace {
        let caught_up = self.gpu_caught_up();
        let now = std::time::Instant::now();
        let dt = self.gpu_watch.looked.replace(now).map_or(0.0, |t| now.duration_since(t).as_secs_f64());
        let given = self.frame_index;
        let done = if caught_up { given } else { self.frames_done() };
        let start = *self.gpu_watch.start.get_or_insert(now);
        let full = self.gpu_watch.backlog.full(given, done, now.duration_since(start).as_secs_f64());
        let pace = if cfg!(target_os = "macos") { self.gpu_watch.look(given, done, dt) } else { self.gpu_watch.look_elsewhere(given, done, dt) };
        if pace == GpuPace::Keeping && full { GpuPace::Full } else { pace }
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
    fn off_the_mac_a_stuck_chip_is_waited_for_but_never_for_good() {
        let mut w = GpuWatch::default();
        let mut secs = |given, done, secs: f64| (0..(secs * 60.0).round() as u64).map(|_| w.look_elsewhere(given, done, 1.0 / 60.0)).last();
        assert_eq!(secs(20, 10, 1.0), Some(GpuPace::Keeping));
        assert_eq!(secs(20, 10, 15.0), Some(GpuPace::Behind), "the windows slow down while it's stuck");
        assert_eq!(secs(20, 10, 20.0), Some(GpuPace::Keeping), "a driver that stopped saying so doesn't hold the show");
        assert_eq!(secs(21, 20, 0.1), Some(GpuPace::Keeping), "it goes on");
        // A driver that never says when a frame is done.
        let mut w = GpuWatch::default();
        assert!((0..600).all(|_| w.look_elsewhere(9, 0, 1.0 / 60.0) == GpuPace::Keeping));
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

    /// A chip that takes `gpu` seconds a frame, asked `fps` times a second for `secs`: (frames drawn, most waiting
    /// after the first second).
    fn drive(b: &mut Backlog, gpu: f64, fps: f64, secs: f64) -> (u64, u64) {
        let (mut given, mut most) = (b.done, 0);
        let mut ends: std::collections::VecDeque<f64> = Default::default();
        let (first, t0) = (given, b.began);
        for i in 0..(secs * fps) as u64 {
            let now = t0 + i as f64 / fps;
            while ends.front().is_some_and(|e| *e <= now) {
                ends.pop_front();
            }
            if !b.full(given, given - ends.len() as u64, now) {
                given += 1;
                ends.push_back(ends.back().copied().unwrap_or(now).max(now) + gpu);
            }
            if now - t0 > 1.0 {
                most = most.max(ends.len() as u64);
            }
        }
        (given - first, most)
    }

    #[test]
    fn a_slow_chip_gets_no_more_than_it_can_draw() {
        // Half a second a frame (reports #457, #458): one at a time, and still all it can do.
        let mut b = Backlog { done: 1, ..Default::default() };
        let (drawn, _) = drive(&mut b, 0.5, 60.0, 60.0);
        assert!((100..=125).contains(&drawn), "{drawn} frames in a minute");
        let mut b = Backlog { done: 1, each: 0.5, ..Default::default() };
        assert_eq!(drive(&mut b, 0.5, 60.0, 60.0).1, 1);
        // Somewhat slow: hardly a frame lost.
        let mut b = Backlog { done: 1, ..Default::default() };
        let (drawn, most) = drive(&mut b, 0.04, 60.0, 60.0);
        assert!(drawn > 1400 && most <= MOST_FRAMES, "{drawn} frames, {most} waiting");
    }

    #[test]
    fn a_chip_that_keeps_up_never_misses_a_frame() {
        for (gpu, fps) in [(0.002, 60.0), (0.014, 60.0), (0.0165, 60.0), (0.007, 120.0), (0.004, 240.0)] {
            let mut b = Backlog { done: 1, ..Default::default() };
            let (drawn, _) = drive(&mut b, gpu, fps, 30.0);
            assert_eq!(drawn, (30.0 * fps) as u64, "{gpu} s a frame at {fps}");
        }
    }

    #[test]
    fn a_driver_that_never_says_done_still_draws() {
        let mut b = Backlog::default();
        assert!((0..1000).all(|i| !b.full(i + 1, 0, i as f64 / 60.0)), "never said anything");
        let mut b = Backlog { done: 5, ..Default::default() };
        let drawn = (0..60 * 60).filter(|i| !b.full(50, 5, *i as f64 / 60.0)).count();
        assert!((5..=20).contains(&drawn), "went quiet: {drawn} in a minute");
    }
}
