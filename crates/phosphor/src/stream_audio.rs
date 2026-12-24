//! Phosphor's own sound (the movie-sound mix) into a stream or recording: FFmpeg reads it as raw stereo floats from a
//! local socket (`-f f32le -ar 48000 -ac 2 -i tcp://127.0.0.1:<port>`), fed on the clock. While nothing plays it sends
//! silence, so the audio never holds the stream up; the mix is resampled to 48 kHz when the Mac's output runs at
//! another rate, and never more than `MAX_LAG` behind (older sound is dropped rather than drifting).

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use crate::media::video::sound;

/// What FFmpeg is told the sound is.
pub const RATE: u32 = 48_000;
/// At most this much mixed sound waits to be sent (seconds).
const MAX_LAG: f64 = 0.25;
/// The sound goes out this much after it was mixed (seconds; its place in time stays the same): the system hands it
/// over in blocks that often come late, and sending up to this very moment put bits of silence between them
/// (crackles in recordings and streams, 2026-12-24).
const HOLD: f64 = 0.1;
/// Sound this far ahead of its place (a block that was held up came after its gap was filled) is cut back to it.
const EARLY: f64 = 0.05;
const TICK: Duration = Duration::from_millis(10);

/// The FFmpeg input arguments for a feed on `port`.
pub fn input_args(port: u16) -> Vec<String> {
    ["-f", "f32le", "-ar", &RATE.to_string(), "-ac", "2", "-i", &format!("tcp://127.0.0.1:{port}")].map(String::from).to_vec()
}

/// The feed for one stream: dropping it stops the sound (FFmpeg then sees the end of its audio input).
pub struct ProgramFeed {
    _stop: mpsc::Sender<()>,
    began: Arc<OnceLock<Instant>>,
}

impl ProgramFeed {
    /// Listens on a free local port (pass it to `input_args`); FFmpeg connects once it starts. The sound goes in
    /// `delay` seconds later than it was mixed.
    pub fn start(delay: f64) -> std::io::Result<(ProgramFeed, u16)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (tx, rx) = mpsc::channel::<()>();
        sound::set_program_tap(true);
        let began = Arc::new(OnceLock::new());
        let from = began.clone();
        std::thread::Builder::new().name("stream sound".into()).spawn(move || {
            if let Some(conn) = accept(&listener, &rx) {
                feed(conn, &rx, delay, *from.get_or_init(Instant::now));
            }
            sound::set_program_tap(false);
        })?;
        Ok((ProgramFeed { _stop: tx, began }, port))
    }

    /// The movie's time began at `at`: the sound counts from the same moment as the picture (FFmpeg takes a while to
    /// start and connect; what was missed until then goes in as silence).
    pub fn begin(&self, at: Instant) {
        let _ = self.began.set(at);
    }
}

fn stopped(rx: &mpsc::Receiver<()>) -> bool {
    matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected))
}

/// Waits (up to 15 s) for FFmpeg to connect, unless the stream stops first.
fn accept(listener: &TcpListener, rx: &mpsc::Receiver<()>) -> Option<TcpStream> {
    listener.set_nonblocking(true).ok()?;
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until && !stopped(rx) {
        match listener.accept() {
            Ok((conn, _)) => {
                conn.set_nonblocking(false).ok()?;
                let _ = conn.set_nodelay(true);
                return Some(conn);
            }
            Err(_) => std::thread::sleep(TICK),
        }
    }
    None
}

/// The sound on its way to FFmpeg, every block at the place in time it belongs to.
struct Line {
    /// What's heard at time t goes to t + `delay` (seconds).
    delay: f64,
    pending: std::collections::VecDeque<f32>,
    /// Frames sent so far.
    sent: u64,
    /// Sound has come (the first goes exactly where it belongs).
    flows: bool,
}

impl Line {
    fn new(delay: f64) -> Self {
        Self { delay: delay.max(0.0), pending: Default::default(), sent: 0, flows: false }
    }

    /// Takes in what was mixed since the last call and gives what goes out now, `t` seconds after the start. `last`:
    /// the feed ends, so everything up to now goes.
    fn step(&mut self, mut mixed: Vec<f32>, t: f64, last: bool) -> Vec<f32> {
        let frames = |secs: f64| (secs.max(0.0) * RATE as f64) as u64;
        let here = frames(t + self.delay);
        let placed = self.sent + (self.pending.len() / 2) as u64;
        // Sound after silence (nothing was playing): put where it belongs. Blocks that only come late follow on.
        let missing = here.saturating_sub(placed + (mixed.len() / 2) as u64);
        let first = !mixed.is_empty() && !std::mem::replace(&mut self.flows, true);
        if !mixed.is_empty() && (missing > frames(HOLD) || first) {
            self.pending.extend(std::iter::repeat_n(0.0, missing as usize * 2));
        }
        // What was held up comes on top of the silence that took its place: without this, all that follows stays late.
        let ahead = (placed + (mixed.len() / 2) as u64).saturating_sub(here);
        if ahead > frames(EARLY) {
            mixed.drain(..(ahead as usize * 2).min(mixed.len()));
        }
        self.pending.extend(mixed);
        let due = frames(if last { t } else { t - HOLD }).saturating_sub(self.sent) as usize;
        // Too far behind (the mix ran ahead of the clock): drop the oldest so sound stays with the picture.
        let max = due + frames(MAX_LAG + HOLD + self.delay) as usize;
        let over = (self.pending.len() / 2).saturating_sub(max);
        self.pending.drain(..over * 2);
        let have = self.pending.len().min(due * 2);
        let mut out: Vec<f32> = self.pending.drain(..have).collect();
        out.resize(due * 2, 0.0);
        self.sent += due as u64;
        out
    }
}

fn feed(mut conn: TcpStream, rx: &mpsc::Receiver<()>, delay: f64, start: Instant) {
    let mut line = Line::new(delay);
    let mut resampler = Resampler::default();
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        let last = stopped(rx);
        if !last {
            std::thread::sleep(TICK);
        }
        let mixed = sound::take_program();
        let from = sound::stats().0;
        let mixed = resampler.run(&mixed, if from == 0 { RATE } else { from }, RATE);
        bytes.clear();
        for s in line.step(mixed, start.elapsed().as_secs_f64(), last) {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if conn.write_all(&bytes).is_err() || last {
            return;
        }
    }
}

/// Linear stereo resampling that carries its position across blocks.
#[derive(Default)]
pub struct Resampler {
    /// Position in the input, relative to the start of the next block (can be just before it: -1..0 = after `last`).
    pos: f64,
    last: [f32; 2],
}

impl Resampler {
    pub fn run(&mut self, input: &[f32], from: u32, to: u32) -> Vec<f32> {
        if from == to {
            return input.to_vec();
        }
        let n = input.len() / 2;
        let step = from as f64 / to as f64;
        let at = |i: isize, c: usize| if i < 0 { self.last[c] } else { input[i as usize * 2 + c] };
        let mut out = Vec::with_capacity((n as f64 / step) as usize * 2 + 4);
        while self.pos < n as f64 - 1.0 {
            let i = self.pos.floor();
            let f = (self.pos - i) as f32;
            for c in 0..2 {
                let (a, b) = (at(i as isize, c), at(i as isize + 1, c));
                out.push(a + (b - a) * f);
            }
            self.pos += step;
        }
        if n > 0 {
            self.last = [input[(n - 1) * 2], input[(n - 1) * 2 + 1]];
            self.pos -= n as f64;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks that come up to 60 ms late leave no hole in the sound, and sound that starts later is where it belongs.
    #[test]
    fn late_blocks_leave_no_holes_and_sound_keeps_its_place() {
        let mut line = Line::new(1.0 / 30.0);
        let (mut out, mut made) = (Vec::new(), 48_000usize);
        // Nothing plays for the first second; then a steady 1, handed over in bigger or smaller lumps.
        for tick in 1..=500 {
            let t = tick as f64 * 0.01;
            let late = [0, 0, 1, 2, 3, 4, 5, 6, 0, 1][tick % 10] as f64 * 0.01;
            let upto = ((t - late).max(1.0) * RATE as f64) as usize;
            let mixed = vec![1.0; upto.saturating_sub(made) * 2];
            made = made.max(upto);
            out.extend(line.step(mixed, t, tick == 500));
        }
        assert_eq!(out.len() / 2, 5 * 48_000, "as long as the time that passed");
        let first = out.iter().position(|s| *s > 0.0).unwrap() / 2;
        assert!((first as f64 / 48_000.0 - 1.033).abs() < 0.025, "starts at {:.3} s", first as f64 / 48_000.0);
        let holes = out[first * 2..out.len() - 9600].iter().filter(|s| **s == 0.0).count();
        assert_eq!(holes, 0, "silence between the blocks");
    }

    /// Sound held up for longer than the hold (0.3 s here) costs a gap, and what follows is in time with the picture.
    #[test]
    fn sound_held_up_doesnt_make_the_rest_late() {
        let mut line = Line::new(1.0 / 30.0);
        let (mut out, mut made) = (Vec::new(), 0usize);
        for tick in 1..=600 {
            let t = tick as f64 * 0.01;
            // Held up from 1.0 s to 1.3 s, then handed over in pieces: the newest first bit, the rest a moment later.
            let upto = match tick {
                100..130 => 1.0,
                130..133 => 1.05,
                _ => t,
            };
            let upto = (upto * RATE as f64) as usize;
            // Every sample says when it was made (seconds).
            let mixed = (made..upto.max(made)).flat_map(|i| [i as f32 / RATE as f32; 2]).collect();
            made = made.max(upto);
            out.extend(line.step(mixed, t, tick == 600));
        }
        for at in [0.5f32, 2.0, 3.0, 5.5] {
            let late = at - out[(at * RATE as f32) as usize * 2];
            assert!((late - 1.0 / 30.0).abs() < 0.051, "at {at} s the sound is {late:.3} s late");
        }
    }

    #[test]
    fn resampling_keeps_the_rate_and_the_shape() {
        // One second of a 441 Hz sine at 44.1 kHz in 10 ms blocks → about one second at 48 kHz, still a clean sine.
        let mut r = Resampler::default();
        let mut out = Vec::new();
        for block in 0..100 {
            let input: Vec<f32> = (0..441).flat_map(|i| {
                let v = ((block * 441 + i) as f32 / 44_100.0 * 441.0 * std::f32::consts::TAU).sin();
                [v, -v]
            }).collect();
            out.extend(r.run(&input, 44_100, 48_000));
        }
        let frames = out.len() / 2;
        assert!((frames as i64 - 48_000).abs() < 3, "{frames}");
        for (k, lr) in out.chunks_exact(2).enumerate().skip(10).step_by(97) {
            let want = (k as f32 / 48_000.0 * 441.0 * std::f32::consts::TAU).sin();
            assert!((lr[0] - want).abs() < 0.02, "frame {k}: {} vs {want}", lr[0]);
            assert_eq!(lr[1], -lr[0]);
        }
    }
}
