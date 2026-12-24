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
    even: Even,
}

/// Keeps the sound in its place through a long recording: a sound card's clock never runs exactly like the computer's,
/// and what adds up used to come out all at once, as a hole of 0.1 s or a piece cut out (every few minutes to every
/// half hour). It acts only on what really adds up, and then so little that nobody hears it.
#[derive(Default)]
struct Even {
    /// How late the sound is (seconds; below 0 = early): the least of this second's blocks, as any of them can be held up.
    least: Option<f64>,
    until: f64,
    on: bool,
}

impl Even {
    /// Out of place by more than this (seconds): put right, until it's nearly back.
    const FROM: f64 = 0.02;
    const TO: f64 = 0.005;
    /// This much slower or faster meanwhile (a sixtieth of a semitone).
    const BY: f64 = 0.001;

    fn block(&mut self, late: f64) {
        self.least = Some(self.least.map_or(late, |l| l.min(late)));
    }

    /// How much slower the sound goes in now (below 0 = faster), `t` seconds after the start.
    fn slower(&mut self, t: f64, before: f64) -> f64 {
        if t < self.until {
            return before;
        }
        self.until = t + 1.0;
        let Some(late) = self.least.take() else { return 0.0 };
        self.on = late.abs() > if self.on { Self::TO } else { Self::FROM };
        if self.on { Self::BY.copysign(late) } else { 0.0 }
    }
}

impl Line {
    fn new(delay: f64) -> Self {
        Self { delay: delay.max(0.0), pending: Default::default(), sent: 0, flows: false, even: Even::default() }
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
            self.even.least = None;
        } else if !mixed.is_empty() {
            self.even.block((here as f64 - (placed + (mixed.len() / 2) as u64) as f64) / RATE as f64);
        }
        // What was held up comes on top of the silence that took its place: without this, all that follows stays late.
        let ahead = (placed + (mixed.len() / 2) as u64).saturating_sub(here);
        if ahead > frames(EARLY) {
            self.even.least = None;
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
    let mut slower = 0.0;
    loop {
        let last = stopped(rx);
        if !last {
            std::thread::sleep(TICK);
        }
        let mixed = sound::take_program();
        let from = sound::stats().0;
        let mixed = resampler.run(&mixed, if from == 0 { RATE } else { from }, RATE, slower);
        bytes.clear();
        let t = start.elapsed().as_secs_f64();
        let out = line.step(mixed, t, last);
        slower = line.even.slower(t, slower);
        for s in out {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if conn.write_all(&bytes).is_err() || last {
            return;
        }
    }
}

/// Stereo resampling (a windowed sinc) that carries its position across blocks. At the same rate the sound goes through
/// as it is, and speeding up or slowing down a touch starts and ends without a seam.
#[derive(Default)]
pub struct Resampler {
    rates: (u32, u32),
    /// Frames looked at on each side of a place, and the weights for `PHASES` places between two frames.
    half: usize,
    weights: Vec<f32>,
    /// Input still needed (interleaved), and the next output's place in it (frames).
    kept: Vec<f32>,
    pos: f64,
}

impl Resampler {
    const PHASES: usize = 512;

    fn set(&mut self, from: u32, to: u32) {
        use std::f64::consts::PI;
        self.rates = (from, to);
        // Going down, what the lower rate can't hold is left out (it would come back as other notes).
        let cut = if from > to { to as f64 / from as f64 * 0.95 } else { 1.0 };
        self.half = (12.0 / cut).ceil() as usize;
        let (half, width) = (self.half as f64, self.half * 2);
        self.weights = Vec::with_capacity((Self::PHASES + 1) * width);
        for p in 0..=Self::PHASES {
            let row = (0..width).map(|k| {
                // How far this frame is from the place, in input frames.
                let x = k as f64 - (half - 1.0) - p as f64 / Self::PHASES as f64;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { (PI * x * cut).sin() / (PI * x * cut) };
                let w = if x.abs() >= half { 0.0 } else { 0.42 + 0.5 * (PI * x / half).cos() + 0.08 * (2.0 * PI * x / half).cos() };
                sinc * w * cut
            });
            let row: Vec<f64> = row.collect();
            let sum: f64 = row.iter().sum();
            self.weights.extend(row.iter().map(|w| (w / sum) as f32));
        }
        self.kept = vec![0.0; (self.half - 1) * 2];
        self.pos = (self.half - 1) as f64;
    }

    /// The next block, from one rate to another, and `slower` than it is by this much (0.001 = 0.1 %).
    pub fn run(&mut self, input: &[f32], from: u32, to: u32, slower: f64) -> Vec<f32> {
        if self.rates != (from, to) {
            self.set(from, to);
        }
        self.kept.extend_from_slice(input);
        let (n, width) = (self.kept.len() / 2, self.half * 2);
        let step = from as f64 / to as f64 / (1.0 + slower);
        let mut out = Vec::with_capacity((input.len() as f64 / step) as usize + 16);
        while self.pos as usize + self.half < n {
            let i = self.pos as usize;
            let at = (self.pos - i as f64) * Self::PHASES as f64;
            let (p, f) = (at as usize, at.fract() as f32);
            let (a, b) = (&self.weights[p * width..][..width], &self.weights[(p + 1) * width..][..width]);
            let mut sum = [0.0f32; 2];
            for ((s, a), b) in self.kept[(i + 1 - self.half) * 2..].chunks_exact(2).zip(a).zip(b) {
                let w = a + (b - a) * f;
                sum[0] += s[0] * w;
                sum[1] += s[1] * w;
            }
            out.extend(sum);
            self.pos += step;
        }
        let gone = (self.pos as usize + 1).saturating_sub(self.half).min(n);
        self.kept.drain(..gone * 2);
        self.pos -= gone as f64;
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

    /// Three minutes with a sound card whose clock is as far off as half an hour with a usual one: no hole, nothing cut, and always
    /// within a picture of its place. One that runs right is left alone.
    #[test]
    fn a_sound_cards_own_clock_tears_no_holes_in_a_long_recording() {
        for ppm in [-600.0, 0.0, 600.0f64] {
            let (mut line, mut r) = (Line::new(0.0), Resampler::default());
            let (mut made, mut sent, mut slower, mut last, mut acted) = (0u64, 0u64, 0.0, 0.0f32, 0u32);
            for tick in 1..=18_000u64 {
                let t = tick as f64 * 0.01;
                // Blocks of 10 ms by the card's clock, some held up for a while.
                let held = if tick % 37 == 0 { 0.03 } else { 0.0 };
                let upto = made.max((((t - held) * (1.0 + ppm / 1e6) * 100.0).floor() * 480.0) as u64);
                // Every sample says when it was made (seconds, from 0 again every 8).
                let mixed: Vec<f32> = (made..upto).flat_map(|i| [((i as f64 / (1.0 + ppm / 1e6) / 48_000.0) % 8.0) as f32; 2]).collect();
                made = upto;
                let mixed = r.run(&mixed, 48_000, 48_000, slower);
                let out = line.step(mixed, t, false);
                slower = line.even.slower(t, slower);
                acted += (slower != 0.0) as u32;
                for s in out.chunks(2) {
                    sent += 1;
                    let at = sent as f64 / 48_000.0;
                    // (Around where the count starts over, the resampler rounds the corner.)
                    if at > 1.0 && (0.01..7.99).contains(&s[0]) && (0.01..7.99).contains(&last) {
                        assert!((s[0] - last - 1.0 / 48_000.0).abs() < 1e-5, "{ppm} ppm: a jump at {at:.2} s from {last} to {}", s[0]);
                        let late = (at - s[0] as f64 + 4.0).rem_euclid(8.0) - 4.0;
                        assert!(late.abs() < 0.033, "{ppm} ppm: {:.0} ms off at {at:.1} s", late * 1000.0);
                    }
                    last = s[0];
                }
            }
            assert_eq!(acted > 0, ppm != 0.0, "{ppm} ppm: acted in {acted} of 18000 steps");
        }
    }

    #[test]
    fn the_same_rate_goes_through_as_it_is_and_high_notes_stay() {
        let tone = |hz: f32, rate: f32, n: usize| -> Vec<f32> { (0..n).flat_map(|i| [(i as f32 * hz / rate * std::f32::consts::TAU).sin(); 2]).collect() };
        let input = tone(997.0, 48_000.0, 9600);
        let out = Resampler::default().run(&input, 48_000, 48_000, 0.0);
        assert!(out.iter().zip(&input).all(|(a, b)| (a - b).abs() < 1e-5));
        let loud = |v: &[f32]| (v[2000..].iter().map(|s| s * s).sum::<f32>() / (v.len() - 2000) as f32).sqrt() * std::f32::consts::SQRT_2;
        assert!((loud(&Resampler::default().run(&tone(15_000.0, 48_000.0, 48_000), 48_000, 48_000, 0.001)) - 1.0).abs() < 0.02);
        assert!((loud(&Resampler::default().run(&tone(15_000.0, 44_100.0, 44_100), 44_100, 48_000, 0.0)) - 1.0).abs() < 0.02);
        // From 96 kHz: 30 kHz doesn't fit into 48 and mustn't come back as 18.
        assert!(loud(&Resampler::default().run(&tone(30_000.0, 96_000.0, 96_000), 96_000, 48_000, 0.0)) < 0.01);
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
            out.extend(r.run(&input, 44_100, 48_000, 0.0));
        }
        let frames = out.len() / 2;
        // (The last few wait for what comes next.)
        assert!((47_980..=48_000).contains(&frames), "{frames}");
        for (k, lr) in out.chunks_exact(2).enumerate().skip(10).step_by(97) {
            let want = (k as f32 / 48_000.0 * 441.0 * std::f32::consts::TAU).sin();
            assert!((lr[0] - want).abs() < 0.02, "frame {k}: {} vs {want}", lr[0]);
            assert_eq!(lr[1], -lr[0]);
        }
    }
}
