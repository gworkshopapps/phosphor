//! Audio input analysis: overall level, three bands and a small spectrum, all 0..1 with a fast
//! attack and adjustable release. Feeds the `~` modulations and the Audio panel's meters.

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioAnalysis {
    pub level: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    /// A beat (kick) was detected this frame.
    pub beat: bool,
    /// 1 on a beat, decaying over ~150 ms.
    pub beat_env: f32,
    /// Estimated tempo (0 until a few beats were heard) and how steady it is (0..1).
    pub bpm: f32,
    pub confidence: f32,
}

/// Envelope follower: how fast a signal rises (attack) and falls (release), in seconds (0 attack = instant).
/// Used by the audio meters, so every audio-driven modulation can snap up on a kick and fade out slowly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Envelope {
    pub attack: f32,
    pub release: f32,
}

impl Default for Envelope {
    fn default() -> Self {
        Self { attack: 0.0, release: 0.15 }
    }
}

impl Envelope {
    /// Moves `s` toward `v` over `dt` seconds.
    pub fn follow(&self, s: &mut f32, v: f32, dt: f32) {
        let time = if v > *s { self.attack } else { self.release };
        *s = if time <= 0.001 { v } else { *s + (v - *s) * (1.0 - (-dt / time).exp()) };
    }
}


/// A tempo put in the range dance music is felt in (78 to 156 BPM) by halving or doubling: kicks heard on the
/// off-beats too read as twice the tempo, and the clock jumped between the two (owner, 2026-12-06: "jumping all over").
pub fn dance_range(bpm: f32) -> f32 {
    let mut b = bpm;
    if !(b.is_finite() && b > 0.0) {
        return bpm;
    }
    while b >= 156.0 {
        b /= 2.0;
    }
    while b < 78.0 {
        b *= 2.0;
    }
    b
}

/// Kick/beat detection from low-frequency energy, plus a tempo estimate from the gaps between beats.
pub struct BeatTracker {
    /// Higher = needs a stronger kick (1.2 … 3).
    pub sensitivity: f32,
    avg: f32,
    prev: f32,
    since_last: f32,
    intervals: std::collections::VecDeque<f32>,
    env: f32,
    bpm: f32,
    confidence: f32,
}

impl Default for BeatTracker {
    fn default() -> Self {
        Self { sensitivity: 1.5, avg: 0.0, prev: 0.0, since_last: 0.0, intervals: Default::default(), env: 0.0, bpm: 0.0, confidence: 0.0 }
    }
}

impl BeatTracker {
    /// Feeds one analysis frame (`energy` = bass energy, `dt` seconds since the last call).
    pub fn process(&mut self, energy: f32, dt: f32) -> bool {
        self.since_last += dt;
        let rising = energy > self.prev;
        self.prev = energy;
        let floor = 1e-4;
        let beat = rising && energy > floor && energy > self.avg * self.sensitivity && self.since_last > 0.28;
        // ~1 s running average of the bass level.
        let a = 1.0 - (-dt / 1.0f32).exp();
        self.avg += (energy - self.avg) * a;
        if beat {
            if (0.25..2.0).contains(&self.since_last) {
                self.intervals.push_back(self.since_last);
                if self.intervals.len() > 16 {
                    self.intervals.pop_front();
                }
                self.estimate();
            }
            self.since_last = 0.0;
            self.env = 1.0;
        } else {
            self.env *= (-dt / 0.15f32).exp();
        }
        beat
    }

    /// The beat period is the typical gap between kicks; a missed kick shows as a double (or triple) gap, so gaps
    /// are divided by the whole number of typical gaps they span. Confidence = the share of gaps that agree.
    fn estimate(&mut self) {
        if self.intervals.len() < 4 {
            return;
        }
        let mut sorted: Vec<f32> = self.intervals.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        // The typical gap: the median of the shorter half (long gaps are usually missed kicks).
        let base = sorted[sorted.len() / 3];
        let folded: Vec<f32> = sorted.iter().map(|iv| iv / (iv / base).round().max(1.0)).collect();
        let agreeing: Vec<f32> = folded.iter().copied().filter(|p| ((p - base) / base).abs() < 0.06).collect();
        self.confidence = agreeing.len() as f32 / folded.len() as f32;
        // The mean of the agreeing gaps, not the median: beat times are quantised to frames (16.7 ms at 60 fps),
        // so a median lands on a whole number of frames (128 BPM reads as 128.6); the mean averages that out.
        let mean = agreeing.iter().sum::<f32>() / agreeing.len().max(1) as f32;
        self.bpm = dance_range(60.0 / mean.max(0.1));
    }

    pub fn reset(&mut self) {
        *self = Self { sensitivity: self.sensitivity, ..Default::default() };
    }

    fn fill(&self, a: &mut AudioAnalysis, beat: bool) {
        a.beat = beat;
        a.beat_env = self.env;
        a.bpm = self.bpm;
        a.confidence = self.confidence;
    }
}

/// How loud the sound is between `lo` and `hi` Hz (0..1), from the analyzer's log-spaced bins (30 Hz–16 kHz).
pub fn band_level(bins: &[f32], lo: f32, hi: f32) -> f32 {
    if bins.is_empty() {
        return 0.0;
    }
    let n = bins.len() as f32;
    let at = |hz: f32| ((hz.clamp(30.0, 16_000.0) / 30.0).ln() / (16_000.0f32 / 30.0).ln() * n) as usize;
    let (a, b) = (at(lo.min(hi)).min(bins.len() - 1), at(lo.max(hi)));
    let b = b.clamp(a + 1, bins.len());
    bins[a..b].iter().sum::<f32>() / (b - a) as f32
}

/// The input that listens to this computer's own sound (every app; no loopback driver): the Mac's through
/// ScreenCaptureKit, Windows' through WASAPI loopback on the default output.
pub const SYSTEM_SOUND: &str = if cfg!(windows) { "This PC's sound (all apps)" } else { "This Mac's sound (all apps)" };
/// Sound inputs named this way are an NDI source's sound ("NDI · STUDIO (OBS)").
pub const NDI_PREFIX: &str = "NDI · ";

pub const FFT_SIZE: usize = 2048;
pub const SPECTRUM_BARS: usize = 32;
/// Spectrum bins handed to shaders (ISF `audioFFT`).
pub const FFT_BINS: usize = 256;
/// Waveform samples handed to shaders (ISF `audio`).
pub const WAVE_SAMPLES: usize = 512;

#[cfg(not(target_arch = "wasm32"))]
pub use native::AudioInput;
#[cfg(target_arch = "wasm32")]
pub use stub::AudioInput;

/// The computer's sound system hangs. (MIDI waits for it on the Mac only: `sound_system::midi_may_open`.)
#[cfg(target_os = "macos")]
const STUCK: &str = "This computer's sound system isn't answering. Phosphor goes on without sound input and MIDI until it does.";
#[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
const STUCK: &str = "This computer's sound system isn't answering. Phosphor goes on without sound input until it does.";

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::VecDeque;
    use std::f32::consts::TAU;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use rustfft::{Fft, FftPlanner, num_complex::Complex};

    use crate::sound_link::{Ended, LASTED, wait_before};
    use crate::sound_system::NO_ANSWER;

    use super::{AudioAnalysis, BeatTracker, FFT_SIZE, SPECTRUM_BARS, FFT_BINS, WAVE_SAMPLES};

    /// The newest (left, right) samples; mono sources fill both.
    type Ring = Arc<Mutex<Samples>>;

    struct Samples {
        newest: VecDeque<[f32; 2]>,
        /// How many came in all: standing still = nothing comes any more.
        came: u64,
    }

    impl Samples {
        fn add(&mut self, frames: impl IntoIterator<Item = [f32; 2]>) {
            let came = &mut self.came;
            push_newest(&mut self.newest, frames.into_iter().inspect(|_| *came += 1));
        }
    }

    /// Nothing new for this long = silence (a device that went, a Windows output nothing plays on): without it the
    /// levels stood still at the last sound heard.
    const SILENT_AFTER: std::time::Duration = std::time::Duration::from_millis(300);

    /// How many samples the ring keeps (made this big up front).
    const RING_LEN: usize = FFT_SIZE * 2;
    /// At most this many play-through samples wait for the next frame (about 1.4 s at 48 kHz): a stalled screen
    /// thread can't make the sound thread's buffer grow.
    const FRESH_MAX: usize = 1 << 16;

    /// Adds samples to the ring, dropping the oldest first so it never grows past `RING_LEN` (no allocation on the
    /// sound thread: the ring was made that big).
    fn push_newest(q: &mut VecDeque<[f32; 2]>, frames: impl IntoIterator<Item = [f32; 2]>) {
        for f in frames {
            if q.len() >= RING_LEN {
                q.pop_front();
            }
            q.push_back(f);
        }
    }

    /// Locks a buffer the sound thread shares, even after a panic elsewhere (a poisoned lock must not panic there:
    /// it would abort the app from inside the system's sound callback).
    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// An input error in the log: the first one, then at most a line every ten seconds saying how many more there
    /// were. A sound card that drops blocks reports it for every block: 57 lines in six seconds filled a crash
    /// report's whole session log, and what the program had been doing was gone from it (report 2026-12-10).
    fn log_input_error(e: cpal::Error, ended: &Ended) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static LAST: AtomicU64 = AtomicU64::new(0);
        static SKIPPED: AtomicU64 = AtomicU64::new(0);
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        // (Whole seconds since the first error, plus one so that 0 means "none logged yet".)
        let now = START.get_or_init(std::time::Instant::now).elapsed().as_secs() + 1;
        let last = LAST.load(Ordering::Relaxed);
        // (The one that ends the stream always gets its line.)
        if !ended.note(e.kind()) && !input_error_due(last, now) {
            SKIPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        LAST.store(now, Ordering::Relaxed);
        match SKIPPED.swap(0, Ordering::Relaxed) {
            0 => log::warn!("audio input: {e}"),
            n => log::warn!("audio input: {e} ({n} more like it since the last line)"),
        }
    }

    /// Whether an input error gets a line: the first one (`last` 0), then one every ten seconds.
    fn input_error_due(last: u64, now: u64) -> bool {
        last == 0 || now >= last + 10
    }

    /// An input stream of `T` samples handed on as floats (-1..1), in a buffer kept between calls (sized once, for
    /// the biggest block seen: no allocation on the sound thread after that).
    fn input_as<T>(device: &cpal::Device, config: cpal::StreamConfig, mut push: impl FnMut(&[f32]) + Send + 'static, ended: Ended) -> Result<cpal::Stream, cpal::Error>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let mut floats: Vec<f32> = Vec::with_capacity(8192);
        device.build_input_stream(
            config,
            move |d: &[T], _| {
                floats.clear();
                floats.extend(d.iter().map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s)));
                push(&floats);
            },
            move |e| log_input_error(e, &ended),
            None,
        )
    }

    fn device_name(d: &cpal::Device) -> Option<String> {
        d.description().ok().map(|desc| desc.name().to_string())
    }

    /// A sound system's own error for people: a bare number ("OSStatus -10875") goes to the log only.
    fn in_words(e: String) -> String {
        if e.contains("OSStatus") {
            log::warn!("the sound input didn't open: {e}");
            return "the device didn't answer".into();
        }
        e
    }

    /// Where a device's samples go, on the system's sound thread.
    #[derive(Clone)]
    struct Sinks {
        ring: Ring,
        fresh: Arc<Mutex<Vec<[f32; 2]>>>,
        through_on: Arc<AtomicBool>,
        ltc: Arc<Mutex<Ltc>>,
        ltc_on: Arc<AtomicBool>,
    }

    /// Starts listening on a device (`None` = the default input). Any thread.
    fn open_device(name: Option<&str>, sinks: &Sinks) -> Result<Open, String> {
        let host = cpal::default_host();
        // Windows: the default output, listened to (WASAPI records what an output plays when it's opened as an
        // input: cpal turns on loopback for it).
        let loopback = cfg!(windows) && name == Some(super::SYSTEM_SOUND);
        let device = match name {
            _ if loopback => host.default_output_device().ok_or("No sound output to listen to")?,
            Some(n) => host
                .input_devices()
                .map_err(|e| e.to_string())?
                .find(|d| device_name(d).as_deref() == Some(n))
                .ok_or_else(|| format!("Audio device '{n}' not found"))?,
            None => host.default_input_device().ok_or("No audio input device available")?,
        };
        let supported = if loopback { device.default_output_config() } else { device.default_input_config() }.map_err(|e| in_words(e.to_string()))?;
        let channels = supported.channels().max(1) as usize;
        let rate = supported.sample_rate();
        let config: cpal::StreamConfig = supported.config();
        let Sinks { ring, fresh, through_on, ltc, ltc_on } = sinks.clone();
        *lock(&ltc) = Ltc::new(rate);
        let ended = Ended::default();
        // Keeps the first two channels (one channel = both sides) and only the newest samples. Runs on the
        // system's sound thread: no allocations (buffers were made big enough), no panics.
        let push = move |data: &[f32]| {
            if ltc_on.load(std::sync::atomic::Ordering::Relaxed)
                && let Ok(mut l) = ltc.lock()
            {
                let l = &mut *l;
                for (ch, d) in l.decoders.iter_mut().enumerate().take(channels) {
                    d.push(data.iter().skip(ch).step_by(channels).copied());
                    l.clock.update(d);
                }
            }
            let frames = data.chunks(channels).map(|frame| [frame[0], frame.get(1).copied().unwrap_or(frame[0])]);
            if through_on.load(std::sync::atomic::Ordering::Relaxed)
                && let Ok(mut f) = fresh.lock()
            {
                let room = FRESH_MAX.saturating_sub(f.len());
                f.extend(frames.clone().take(room));
            }
            lock(&ring).add(frames);
        };
        // Every sample format cpal has for an interface (24- and 32-bit ones are common on pro interfaces): as
        // floats, the way the analysis takes them.
        use cpal::SampleFormat as F;
        let stream = match supported.sample_format() {
            F::F32 => device.build_input_stream(config, move |d: &[f32], _| push(d), { let ended = ended.clone(); move |e| log_input_error(e, &ended) }, None),
            F::F64 => input_as::<f64>(&device, config, push, ended.clone()),
            F::I8 => input_as::<i8>(&device, config, push, ended.clone()),
            F::I16 => input_as::<i16>(&device, config, push, ended.clone()),
            F::I24 => input_as::<cpal::I24>(&device, config, push, ended.clone()),
            F::I32 => input_as::<i32>(&device, config, push, ended.clone()),
            F::I64 => input_as::<i64>(&device, config, push, ended.clone()),
            F::U8 => input_as::<u8>(&device, config, push, ended.clone()),
            F::U16 => input_as::<u16>(&device, config, push, ended.clone()),
            F::U24 => input_as::<cpal::U24>(&device, config, push, ended.clone()),
            F::U32 => input_as::<u32>(&device, config, push, ended.clone()),
            F::U64 => input_as::<u64>(&device, config, push, ended.clone()),
            other => return Err(format!("Unsupported audio sample format {other:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Open { stream: Some(Box::new(stream)), rate, ended, since: Instant::now() })
    }

    /// A device being listened to.
    struct Open {
        /// (Kept for as long as it plays: dropping it closes the device.)
        stream: Option<Box<dyn Send>>,
        rate: u32,
        ended: Ended,
        since: Instant,
    }

    impl Drop for Open {
        /// Closing asks the sound system too: never waited for.
        fn drop(&mut self) {
            if let Some(stream) = self.stream.take() {
                crate::sound_system::later(move || drop(stream));
            }
        }
    }

    /// The inputs there are.
    static INPUTS: crate::sound_system::Devices<String> =
        crate::sound_system::Devices::new(|| cpal::default_host().input_devices().map(|it| it.filter_map(|d| device_name(&d)).collect()).unwrap_or_default());

    /// How a device is opened (a test puts its own here).
    type Opener = fn(Option<&str>, &Sinks) -> Result<Open, String>;

    /// A device being opened on the sound system's thread: one just picked, or one that went away. Dropping this gives
    /// up on it.
    struct Again {
        done: std::sync::mpsc::Receiver<Result<Open, String>>,
        since: Instant,
        tries: u32,
        /// Just picked: it isn't tried again when it can't be opened (true = and nobody asked for it, so nothing is
        /// said about it).
        picked: Option<bool>,
        /// The person was told it isn't there: what the Audio panel says meanwhile.
        said: Option<&'static str>,
    }

    impl Again {
        /// Waits as long as `tries` says and opens `name` (None = the default input).
        fn start(open: Opener, name: Option<String>, sinks: Sinks, tries: u32, said: Option<&'static str>) -> Self {
            let (tx, done) = std::sync::mpsc::channel();
            let job = move || {
                let _ = tx.send(open(name.as_deref(), &sinks));
            };
            let wait = wait_before(tries);
            if wait.is_zero() {
                crate::sound_system::later(job);
            } else {
                let _ = std::thread::Builder::new().name("sound-in-again".into()).spawn(move || {
                    std::thread::sleep(wait);
                    crate::sound_system::later(job);
                });
            }
            Self { done, since: Instant::now(), tries, picked: None, said }
        }
    }

    // "Make a joyful noise unto the LORD, all the earth: make a loud noise, and rejoice, and sing praise." Psalm 98:4 (KJV)
    pub struct AudioInput {
        stream: Option<Open>,
        /// The device is being opened, or went away and is being opened again.
        again: Option<Again>,
        opener: Opener,
        /// The device just picked can't be opened: why.
        failed: Option<String>,
        /// The person was told that the sound system doesn't answer.
        told_stuck: bool,
        /// Tries that opened it but didn't last, for the wait before the next one.
        tries: u32,
        /// The input went or came back: a line for the person.
        news: Option<String>,
        ring: Ring,
        /// `Samples::came` when something last came, and when that was.
        heard_at: (u64, Instant),
        sample_rate: u32,
        current: Option<String>,
        pub gain: f32,
        /// How the meters (and everything modulated by them) rise and fall.
        pub envelope: super::Envelope,
        fft: Arc<dyn Fft<f32>>,
        window: Vec<f32>,
        raw: Vec<f32>,
        /// `raw` as left and right (shaders' audio pictures).
        stereo: Vec<[f32; 2]>,
        scratch: Vec<Complex<f32>>,
        analysis: AudioAnalysis,
        spectrum: Vec<f32>,
        /// Fine spectrum for shaders (ISF `audioFFT`): log-spaced bins 30 Hz–16 kHz, 0..1.
        bins: Vec<f32>,
        last_update: Option<web_time::Instant>,
        /// Analyze samples pushed from the network session instead of a device.
        network: bool,
        /// Analyzing the sound Phosphor plays (movie clips) instead of an input device.
        clips: bool,
        /// This Mac's sound (other apps), from ScreenCaptureKit.
        #[cfg(target_os = "macos")]
        system: Option<crate::screen_capture::SystemSound>,
        /// An NDI source's sound (`NDI_PREFIX` + its name), and the rate it last came at.
        #[cfg(any(target_os = "macos", windows))]
        ndi: Option<(crate::ndi::NdiSound, Arc<std::sync::atomic::AtomicU32>)>,
        pub beats: BeatTracker,
        /// Play-through: hear the input on the sound output (`set_play_through`). New samples since the last frame
        /// wait in `fresh` while it's on.
        through: Option<crate::media::video::sound::PlayThrough>,
        through_on: Arc<AtomicBool>,
        fresh: Arc<Mutex<Vec<[f32; 2]>>>,
        /// `fresh`'s twin: what the last frame handed to play-through (swapped with `fresh` each frame).
        heard: Vec<[f32; 2]>,
        /// LTC (audio timecode) on the first two channels, decoded only while `ltc_on`.
        ltc: Arc<Mutex<Ltc>>,
        ltc_on: Arc<AtomicBool>,
    }

    struct Ltc {
        decoders: [crate::ltc::LtcDecoder; 2],
        clock: crate::ltc::LtcClock,
    }

    impl Ltc {
        fn new(sample_rate: u32) -> Self {
            Self { decoders: [crate::ltc::LtcDecoder::new(sample_rate), crate::ltc::LtcDecoder::new(sample_rate)], clock: Default::default() }
        }
    }

    impl AudioInput {
        pub fn new() -> Self {
            let window = (0..FFT_SIZE).map(|i| 0.5 - 0.5 * (TAU * i as f32 / FFT_SIZE as f32).cos()).collect();
            let input = Self {
                stream: None,
                again: None,
                opener: open_device,
                failed: None,
                told_stuck: false,
                tries: 0,
                news: None,
                ring: Arc::new(Mutex::new(Samples { newest: VecDeque::with_capacity(RING_LEN), came: 0 })),
                heard_at: (0, Instant::now()),
                sample_rate: 48_000,
                current: None,
                gain: 1.0,
                envelope: Default::default(),
                fft: FftPlanner::new().plan_fft_forward(FFT_SIZE),
                window,
                raw: vec![0.0; FFT_SIZE],
                stereo: vec![[0.0; 2]; FFT_SIZE],
                scratch: vec![Complex::default(); FFT_SIZE],
                analysis: AudioAnalysis::default(),
                spectrum: vec![0.0; SPECTRUM_BARS],
                bins: vec![0.0; FFT_BINS],
                last_update: None,
                network: false,
                clips: false,
                #[cfg(target_os = "macos")]
                system: None,
                #[cfg(any(target_os = "macos", windows))]
                ndi: None,
                beats: BeatTracker::default(),
                through: None,
                through_on: Default::default(),
                fresh: Default::default(),
                heard: Vec::new(),
                ltc: Arc::new(Mutex::new(Ltc::new(48_000))),
                ltc_on: Default::default(),
            };
            input.refresh_devices();
            input
        }

        /// The inputs to pick from (the system's come once it has answered).
        pub fn devices(&self) -> Vec<String> {
            #[allow(unused_mut)]
            let mut list = INPUTS.get();
            #[cfg(any(target_os = "macos", windows))]
            list.push(super::SYSTEM_SOUND.into());
            list
        }

        /// Decode LTC from the input (only while a cue list follows it).
        pub fn set_ltc(&self, on: bool) {
            self.ltc_on.store(on, std::sync::atomic::Ordering::Relaxed);
        }

        /// The audio timecode now (seconds), if LTC is coming in.
        pub fn ltc_time(&self) -> Option<f64> {
            self.ltc.lock().ok()?.clock.time()
        }

        pub fn current(&self) -> Option<&str> {
            self.current.as_deref()
        }

        pub fn is_open(&self) -> bool {
            #[cfg(target_os = "macos")]
            if self.system.is_some() {
                return true;
            }
            #[cfg(any(target_os = "macos", windows))]
            if self.ndi.is_some() {
                return true;
            }
            self.stream.is_some() || self.again.is_some() || self.network
        }

        pub fn is_network(&self) -> bool {
            self.network
        }

        pub fn is_open_or_clips(&self) -> bool {
            self.is_open() || self.clips
        }

        /// One line for the bench: where samples come from and how many are queued.
        pub fn debug_line(&self) -> String {
            let n = self.ring.lock().map(|q| q.newest.len()).unwrap_or(0);
            format!("source={} ring={n} rate={} level={:.3}", self.current.as_deref().unwrap_or("default input"), self.sample_rate, self.analysis.level)
        }

        /// Switches analysis to audio arriving from session viewers.
        pub fn use_network(&mut self) {
            self.close();
            self.network = true;
            self.current = Some("Session viewers".into());
        }

        /// Switches analysis to the sound Phosphor itself plays (movie clips).
        pub fn use_clips(&mut self) {
            self.close();
            self.clips = true;
            self.current = Some("Clip sound".into());
        }

        pub fn is_clips(&self) -> bool {
            self.clips
        }

        /// Feeds the clip mix (stereo interleaved at `rate` Hz) into the analyzer.
        pub fn push_clips(&mut self, samples: &[f32], rate: u32) {
            if !self.clips || samples.is_empty() {
                return;
            }
            if rate > 0 && rate != self.sample_rate {
                self.sample_rate = rate;
                self.beats = BeatTracker::default();
            }
            lock(&self.ring).add(samples.chunks_exact(2).map(|lr| [lr[0], lr[1]]));
        }

        /// Feeds viewer audio (mono, 48 kHz) into the analyzer.
        pub fn push_external(&mut self, samples: &[f32]) {
            if !self.network {
                return;
            }
            lock(&self.ring).add(samples.iter().map(|v| [*v; 2]));
        }

        pub fn spectrum(&self) -> &[f32] {
            &self.spectrum
        }

        /// Fine spectrum for shaders (`FFT_BINS` values, 0..1).
        pub fn bins(&self) -> &[f32] {
            &self.bins
        }

        /// The newest `WAVE_SAMPLES` (left, right) samples in a row, as ISF hosts give them (-1..1, gain applied).
        pub fn waveform(&self) -> Vec<[f32; 2]> {
            let g = self.gain;
            self.stereo[FFT_SIZE - WAVE_SAMPLES..].iter().map(|s| s.map(|v| (v * g).clamp(-1.0, 1.0))).collect()
        }

        pub fn analysis(&self) -> AudioAnalysis {
            self.analysis
        }

        /// The newest `frames` stereo samples, interleaved (gain applied), and their sample rate: what came in during
        /// the last frame or so, for visualizers that do their own analysis (MilkDrop).
        pub fn recent(&self, frames: usize) -> (Vec<f32>, u32) {
            let g = self.gain;
            let n = frames.min(FFT_SIZE);
            (self.stereo[FFT_SIZE - n..].iter().flat_map(|s| s.map(|v| (v * g).clamp(-1.0, 1.0))).collect(), self.sample_rate)
        }

        pub fn refresh_devices(&self) {
            INPUTS.refresh();
        }

        /// `open` for a device nobody picked just now (at the start, a show brought back): not there = not a word.
        pub fn open_quietly(&mut self, name: Option<&str>) {
            if let Err(e) = self.open(name) {
                log::info!("audio input: {e}");
            }
            if let Some(again) = &mut self.again {
                again.picked = Some(true);
            }
        }

        /// Starts listening on a device (`None` = system default input). A device opens on the sound system's thread:
        /// one that can't be opened comes with `take_failed`.
        pub fn open(&mut self, name: Option<&str>) -> Result<(), String> {
            self.close();
            if name == Some("Clip sound") {
                self.use_clips();
                return Ok(());
            }
            if name == Some("Session viewers") {
                self.use_network();
                return Ok(());
            }
            #[cfg(any(target_os = "macos", windows))]
            if let Some(source) = name.and_then(|n| n.strip_prefix(super::NDI_PREFIX)) {
                let feed = self.feeder();
                let rate = Arc::new(std::sync::atomic::AtomicU32::new(48_000));
                let at = rate.clone();
                let sound = crate::ndi::NdiSound::connect(source, move |frames, r| {
                    at.store(r, std::sync::atomic::Ordering::Relaxed);
                    feed(frames);
                })?;
                self.ndi = Some((sound, rate));
                self.sample_rate = 48_000;
                self.beats = BeatTracker::default();
                self.current = name.map(str::to_string);
                return Ok(());
            }
            #[cfg(target_os = "macos")]
            if name == Some(super::SYSTEM_SOUND) {
                let feed = self.feeder();
                self.system = Some(crate::screen_capture::SystemSound::start(move |frames| feed(frames)));
                self.sample_rate = crate::screen_capture::SYSTEM_SOUND_RATE;
                self.beats = BeatTracker::default();
                self.current = name.map(str::to_string);
                return Ok(());
            }
            self.current = name.map(str::to_string);
            self.again = Some(Again { picked: Some(false), ..Again::start(self.opener, self.current.clone(), self.sinks(), 0, None) });
            Ok(())
        }

        fn sinks(&self) -> Sinks {
            Sinks { ring: self.ring.clone(), fresh: self.fresh.clone(), through_on: self.through_on.clone(), ltc: self.ltc.clone(), ltc_on: self.ltc_on.clone() }
        }

        fn adopt(&mut self, open: Open) {
            self.sample_rate = open.rate;
            self.stream = Some(open);
        }

        /// The device's name for a sentence.
        fn called(&self) -> String {
            self.current.clone().unwrap_or_else(|| "default input".into())
        }

        /// A device that went away (unplugged, another format, the sound service started again) is opened again, for
        /// as long as it takes. Only a device that isn't back at once is worth a word.
        fn keep_open(&mut self) {
            if INPUTS.stuck() {
                self.tell_stuck();
            }
            if self.stream.as_ref().is_some_and(|s| s.ended.is()) {
                let old = self.stream.take();
                if old.as_ref().is_some_and(|o| o.since.elapsed() >= LASTED) {
                    self.tries = 0;
                }
                drop(old);
                self.again = Some(Again::start(self.opener, self.current.clone(), self.sinks(), self.tries, None));
                self.tries += 1;
                return;
            }
            let Some(again) = &self.again else { return };
            use std::sync::mpsc::TryRecvError;
            let failed = match again.done.try_recv() {
                Ok(Ok(open)) => {
                    let said = again.said.is_some();
                    self.again = None;
                    self.adopt(open);
                    log::info!("audio input: listening to {} at {} Hz", self.called(), self.sample_rate);
                    if said {
                        self.news = Some(format!("Sound input is back: {}", self.called()));
                    }
                    return;
                }
                Err(TryRecvError::Empty) => {
                    if again.said.is_none() && again.since.elapsed() >= NO_ANSWER {
                        self.tell_stuck();
                        if let Some(again) = &mut self.again {
                            again.said = Some("This computer's sound system isn't answering. Phosphor listens as soon as it does.");
                        }
                    }
                    return;
                }
                Ok(Err(e)) => e,
                Err(TryRecvError::Disconnected) => String::new(),
            };
            let (tries, said) = (again.tries + 1, again.said);
            if let (Some(quiet), None) = (again.picked, said) {
                self.again = None;
                log::info!("audio input: {} can't be opened: {failed}", self.called());
                self.failed = Some(failed).filter(|_| !quiet);
                return;
            }
            if said.is_none() {
                log::warn!("audio input: {} can't be opened again yet: {failed}", self.called());
                self.news = Some(format!("Sound input went away: {}. Phosphor listens again as soon as it's back.", self.called()));
            }
            self.again = Some(Again::start(self.opener, self.current.clone(), self.sinks(), tries, Some("This input went away. Phosphor listens again as soon as it's back.")));
        }

        /// Says once that the computer's sound system hangs.
        fn tell_stuck(&mut self) {
            if !std::mem::replace(&mut self.told_stuck, true) {
                log::warn!("the computer's sound system hasn't answered for {} s", NO_ANSWER.as_secs());
                self.news = Some(super::STUCK.into());
            }
        }

        /// Why the device just picked can't be opened (once).
        pub fn take_failed(&mut self) -> Option<String> {
            self.failed.take()
        }

        /// What happened to the input since the last call, in words for the person.
        pub fn take_news(&mut self) -> Option<String> {
            self.news.take()
        }

        /// Hear the input on the sound output (`gain` = how loud), or stop.
        pub fn set_play_through(&mut self, on: bool, gain: f32) {
            self.through_on.store(on, std::sync::atomic::Ordering::Relaxed);
            if !on {
                self.through = None;
                lock(&self.fresh).clear();
                return;
            }
            if self.through.is_none() {
                self.through = crate::media::video::sound::PlayThrough::start();
                let mut f = lock(&self.fresh);
                let room = FRESH_MAX.saturating_sub(f.len());
                f.reserve(room);
                self.heard.reserve(FRESH_MAX);
            }
            if let Some(t) = &self.through {
                t.set_gain(gain);
            }
        }

        pub fn play_through(&self) -> bool {
            self.through.is_some()
        }

        /// Why the input isn't hearing anything, if it knows (this Mac's sound without permission).
        pub fn problem(&self) -> Option<String> {
            #[cfg(target_os = "macos")]
            if let Some(s) = &self.system {
                return s.error();
            }
            self.again.as_ref().and_then(|a| a.said).map(str::to_string)
        }

        /// Something to analyze: a device, the session, the clips or this Mac's sound.
        fn live(&self) -> bool {
            #[cfg(target_os = "macos")]
            if self.system.is_some() {
                return true;
            }
            #[cfg(any(target_os = "macos", windows))]
            if self.ndi.is_some() {
                return true;
            }
            self.stream.is_some() || self.again.is_some() || self.network || self.clips
        }

        pub fn close(&mut self) {
            self.stream = None;
            self.again = None;
            self.tries = 0;
            self.news = None;
            self.failed = None;
            #[cfg(target_os = "macos")]
            {
                self.system = None;
            }
            #[cfg(any(target_os = "macos", windows))]
            {
                self.ndi = None;
            }
            self.network = false;
            self.clips = false;
            lock(&self.ring).newest.clear();
            self.analysis = AudioAnalysis::default();
            self.spectrum.iter_mut().for_each(|v| *v = 0.0);
            self.beats.reset();
        }

        /// Where a sound source's frames go (on its own thread): the analyzer's ring, and play-through while it's on.
        fn feeder(&self) -> impl Fn(&[[f32; 2]]) + Send + Sync + 'static {
            let ring = self.ring.clone();
            let (fresh, through_on) = (self.fresh.clone(), self.through_on.clone());
            move |frames| {
                if through_on.load(std::sync::atomic::Ordering::Relaxed)
                    && let Ok(mut f) = fresh.lock()
                {
                    let room = FRESH_MAX.saturating_sub(f.len());
                    f.extend_from_slice(&frames[..room.min(frames.len())]);
                }
                lock(&ring).add(frames.iter().copied());
            }
        }

        /// Analyzes the newest samples; call once per frame.
        pub fn update(&mut self) -> AudioAnalysis {
            self.keep_open();
            if !self.live() {
                return AudioAnalysis::default();
            }
            // Play-through: what came in since the last frame goes to the sound output.
            if let Some(t) = &self.through {
                // Swap buffers (both keep their size), so the sound thread never has to grow an emptied one.
                std::mem::swap(&mut *lock(&self.fresh), &mut self.heard);
                t.push(&self.heard, self.sample_rate);
                self.heard.clear();
            }
            #[cfg(any(target_os = "macos", windows))]
            if let Some(rate) = self.ndi.as_ref().map(|(_, r)| r.load(std::sync::atomic::Ordering::Relaxed)).filter(|r| *r > 0 && *r != self.sample_rate) {
                self.sample_rate = rate;
                self.beats = BeatTracker::default();
            }
            let now = web_time::Instant::now();
            let dt = self.last_update.map_or(1.0 / 60.0, |t| (now - t).as_secs_f32()).clamp(0.001, 0.1);
            self.last_update = Some(now);
            {
                let mut samples = lock(&self.ring);
                let came = samples.came;
                if came != self.heard_at.0 {
                    self.heard_at = (came, Instant::now());
                } else if self.heard_at.1.elapsed() > SILENT_AFTER {
                    push_newest(&mut samples.newest, std::iter::repeat_n([0.0; 2], RING_LEN));
                }
                let q = &samples.newest;
                if q.len() < FFT_SIZE {
                    return self.analysis;
                }
                let start = q.len() - FFT_SIZE;
                for i in 0..FFT_SIZE {
                    let s = q[start + i];
                    self.stereo[i] = s;
                    self.raw[i] = (s[0] + s[1]) * 0.5;
                }
            }
            let rms = (self.raw.iter().map(|v| v * v).sum::<f32>() / FFT_SIZE as f32).sqrt();
            for (i, c) in self.scratch.iter_mut().enumerate() {
                *c = Complex::new(self.raw[i] * self.window[i], 0.0);
            }
            self.fft.process(&mut self.scratch);

            // Windowed magnitude ≈ amplitude · N/4, so this maps a full-scale sine to 1.0.
            let scale = 4.0 / FFT_SIZE as f32;
            let bin_hz = self.sample_rate as f32 / FFT_SIZE as f32;
            let band = |lo: f32, hi: f32| -> f32 {
                let a = ((lo / bin_hz) as usize).clamp(1, FFT_SIZE / 2 - 1);
                let b = ((hi / bin_hz) as usize).clamp(a + 1, FFT_SIZE / 2);
                self.scratch[a..b].iter().map(|c| c.norm()).sum::<f32>() / (b - a) as f32 * scale
            };
            let gain = self.gain * 6.0;
            let shape = |v: f32| (v * gain).max(0.0).sqrt().min(1.0);
            let targets = [shape(rms * 1.414), shape(band(20.0, 250.0)), shape(band(250.0, 2000.0)), shape(band(2000.0, 8000.0))];
            let bars: Vec<f32> = (0..SPECTRUM_BARS)
                .map(|i| {
                    let f = |k: usize| 30.0 * (16_000.0f32 / 30.0).powf(k as f32 / SPECTRUM_BARS as f32);
                    shape(band(f(i), f(i + 1)))
                })
                .collect();

            for i in 0..FFT_BINS {
                let f = |k: usize| 30.0 * (16_000.0f32 / 30.0).powf(k as f32 / FFT_BINS as f32);
                self.bins[i] = shape(band(f(i), f(i + 1)));
            }
            let env = self.envelope;
            let follow = |s: &mut f32, v: f32| env.follow(s, v, dt);
            follow(&mut self.analysis.level, targets[0]);
            follow(&mut self.analysis.low, targets[1]);
            follow(&mut self.analysis.mid, targets[2]);
            follow(&mut self.analysis.high, targets[3]);
            for (s, v) in self.spectrum.iter_mut().zip(bars) {
                follow(s, v);
            }
            // Kick detection works on the raw bass energy (independent of Gain).
            let kick = band(40.0, 130.0);
            let hit = self.beats.process(kick * kick, dt);
            self.beats.fill(&mut self.analysis, hit);
            self.analysis
        }
    }

    #[cfg(test)]
    mod ring_tests {
        #[test]
        fn input_errors_get_a_line_at_most_every_ten_seconds() {
            assert!(super::input_error_due(0, 1), "the first one is logged");
            assert!(!super::input_error_due(1, 1) && !super::input_error_due(1, 10), "the ones right after aren't");
            assert!(super::input_error_due(1, 11), "ten seconds on, one line again");
        }

        use super::*;

        /// The ring keeps only the newest `RING_LEN` samples and never grows past the size it was made with (the
        /// sound thread pushes into it: growing would allocate there), even for a block bigger than the ring.
        #[test]
        fn the_ring_keeps_the_newest_without_growing() {
            let mut q = VecDeque::with_capacity(RING_LEN);
            let cap = q.capacity();
            for block in 0..10 {
                push_newest(&mut q, (0..RING_LEN / 3 + 7).map(|i| [(block * 10_000 + i) as f32; 2]));
            }
            push_newest(&mut q, (0..RING_LEN * 3).map(|i| [i as f32, -(i as f32)]));
            assert_eq!(q.len(), RING_LEN);
            assert_eq!(q.capacity(), cap, "no new memory");
            assert_eq!(q.back(), Some(&[(RING_LEN * 3 - 1) as f32, -((RING_LEN * 3 - 1) as f32)]), "newest last");
            assert_eq!(q.front(), Some(&[(RING_LEN * 2) as f32, -((RING_LEN * 2) as f32)]), "oldest dropped");
        }

        /// Nothing comes any more: the levels fall to nothing instead of standing still at the last sound heard.
        #[test]
        fn an_input_that_stops_goes_quiet() {
            let mut input = AudioInput::new();
            input.use_network();
            input.push_external(&(0..RING_LEN).map(|i| (i as f32 * 0.05).sin()).collect::<Vec<_>>());
            for _ in 0..5 {
                input.update();
            }
            assert!(input.analysis().level > 0.5, "heard: {}", input.analysis().level);
            std::thread::sleep(SILENT_AFTER + std::time::Duration::from_millis(50));
            for _ in 0..200 {
                input.update();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(input.analysis().level < 0.02, "quiet: {}", input.analysis().level);
            assert!(input.waveform().iter().all(|s| *s == [0.0; 2]));
        }

        fn open_at(rate: u32) -> Open {
            Open { stream: Some(Box::new(())), rate, ended: Ended::default(), since: Instant::now() }
        }

        /// A device that goes away is tried again until it's there, says so once, and is listened to again.
        #[test]
        fn a_device_that_went_away_is_opened_again() {
            let mut input = AudioInput::new();
            input.adopt(open_at(48_000));
            input.current = Some("not-a-device".into());
            input.update();
            assert!(input.again.is_none());
            input.stream.as_ref().unwrap().ended.note(cpal::ErrorKind::DeviceNotAvailable);
            let mut said = Vec::new();
            let until = Instant::now() + std::time::Duration::from_secs(4);
            while Instant::now() < until && input.again.as_ref().is_none_or(|a| a.tries < 2) {
                input.update();
                assert!(input.is_open(), "still the input in use: nothing else takes its place");
                said.extend(input.take_news());
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(said.len(), 1, "said once: {said:?}");
            assert!(input.problem().is_some(), "the Audio panel says so");
            // It's back, at another rate.
            let (tx, done) = std::sync::mpsc::channel();
            tx.send(Ok(open_at(44_100))).unwrap();
            input.again.as_mut().unwrap().done = done;
            input.update();
            assert!(input.stream.is_some() && input.again.is_none() && input.problem().is_none());
            assert_eq!(input.sample_rate, 44_100);
            assert!(input.take_news().is_some_and(|n| n.contains("back")));
            // Turned off meanwhile: no more tries.
            input.stream.as_ref().unwrap().ended.note(cpal::ErrorKind::StreamInvalidated);
            input.update();
            input.close();
            input.update();
            assert!(!input.is_open() && input.again.is_none());
        }

        /// A sound system that doesn't answer never holds up the start, picking an input, or closing it, and the
        /// device is listened to once it does (reports #496 to #498: ten minutes without a window, then a freeze).
        #[test]
        fn a_sound_system_that_hangs_is_not_waited_for() {
            let mut input = AudioInput::new();
            input.opener = |_, _| {
                std::thread::sleep(std::time::Duration::from_millis(600));
                Ok(open_at(44_100))
            };
            let began = Instant::now();
            input.open(Some("a slow one")).unwrap();
            input.update();
            assert!(input.is_open() && input.stream.is_none(), "on its way");
            assert!(began.elapsed() < std::time::Duration::from_millis(400), "waited {:?}", began.elapsed());
            // It takes too long: said once, in the panel too.
            input.again.as_mut().unwrap().since = Instant::now().checked_sub(NO_ANSWER).unwrap();
            input.update();
            assert!(input.take_news().is_some_and(|n| n.contains("isn't answering")) && input.problem().is_some());
            input.update();
            assert!(input.take_news().is_none());
            while input.stream.is_none() && began.elapsed() < std::time::Duration::from_secs(20) {
                input.update();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!((input.sample_rate, input.problem()), (44_100, None));
        }

        /// A device just picked that can't be opened: said once, not tried again; at the start, not a word.
        #[test]
        fn a_picked_device_that_fails_says_why() {
            let mut input = AudioInput::new();
            input.opener = |_, _| Err("not there".into());
            for quiet in [false, true] {
                if quiet { input.open_quietly(None) } else { input.open(None).unwrap() }
                let until = Instant::now() + std::time::Duration::from_secs(20);
                while input.is_open() && Instant::now() < until {
                    input.update();
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert!(!input.is_open() && input.take_news().is_none());
                assert_eq!(input.take_failed().as_deref(), Some("not there").filter(|_| !quiet));
                assert!(input.take_failed().is_none());
            }
        }

        /// Play-through waits at most `FRESH_MAX` samples and the buffers keep their memory between frames.
        #[test]
        fn play_through_buffer_is_bounded_and_kept() {
            let mut input = AudioInput::new();
            input.through_on.store(true, std::sync::atomic::Ordering::Relaxed);
            lock(&input.fresh).reserve(FRESH_MAX);
            input.heard.reserve(FRESH_MAX);
            let feed = input.feeder();
            let block = vec![[0.25f32; 2]; 4096];
            for _ in 0..(FRESH_MAX / 4096 + 5) {
                feed(&block);
            }
            assert_eq!(lock(&input.fresh).len(), FRESH_MAX, "a stalled frame can't grow it");
            std::mem::swap(&mut *lock(&input.fresh), &mut input.heard);
            input.heard.clear();
            assert!(lock(&input.fresh).capacity() >= FRESH_MAX && input.heard.capacity() >= FRESH_MAX);
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod stub {
    use super::AudioAnalysis;

    /// Browser audio input arrives with the WebRTC work; until then the panel shows silence.
    pub struct AudioInput {
        pub gain: f32,
        pub envelope: super::Envelope,
        pub beats: super::BeatTracker,
    }

    impl AudioInput {
        pub fn new() -> Self {
            Self { gain: 1.0, envelope: Default::default(), beats: Default::default() }
        }
        pub fn devices(&self) -> Vec<String> {
            Vec::new()
        }
        pub fn current(&self) -> Option<&str> {
            None
        }
        pub fn is_open(&self) -> bool {
            false
        }
        pub fn spectrum(&self) -> &[f32] {
            &[]
        }
        pub fn set_play_through(&mut self, _on: bool, _gain: f32) {}
        pub fn play_through(&self) -> bool {
            false
        }
        pub fn problem(&self) -> Option<String> {
            None
        }
        pub fn bins(&self) -> &[f32] {
            &[]
        }
        pub fn waveform(&self) -> Vec<[f32; 2]> {
            Vec::new()
        }
        pub fn analysis(&self) -> AudioAnalysis {
            AudioAnalysis::default()
        }
        pub fn refresh_devices(&self) {}
        pub fn open_quietly(&mut self, _name: Option<&str>) {}
        pub fn open(&mut self, _name: Option<&str>) -> Result<(), String> {
            Err("Audio input in the browser is coming with network sessions".into())
        }
        pub fn close(&mut self) {}
        pub fn is_open_or_clips(&self) -> bool {
            false
        }

        pub fn is_clips(&self) -> bool {
            false
        }
        pub fn debug_line(&self) -> String {
            String::new()
        }
        pub fn use_clips(&mut self) {}
        pub fn push_clips(&mut self, _samples: &[f32], _rate: u32) {}
        pub fn is_network(&self) -> bool {
            false
        }
        pub fn use_network(&mut self) {}
        pub fn set_ltc(&self, _on: bool) {}
        pub fn ltc_time(&self) -> Option<f64> {
            None
        }
        pub fn push_external(&mut self, _samples: &[f32]) {}
        pub fn update(&mut self) -> AudioAnalysis {
            AudioAnalysis::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BeatTracker;

    #[test]
    fn a_band_reads_only_its_frequencies() {
        // Loud only in the bottom quarter of the bins (30 Hz to about 140 Hz).
        let bins: Vec<f32> = (0..256).map(|i| if i < 64 { 1.0 } else { 0.0 }).collect();
        assert!(super::band_level(&bins, 40.0, 100.0) > 0.99, "a kick band");
        assert!(super::band_level(&bins, 2000.0, 6000.0) < 0.01, "hats");
        assert_eq!(super::band_level(&[], 40.0, 100.0), 0.0);
        assert!(super::band_level(&bins, 100.0, 40.0) > 0.99, "either way round");
    }

    /// A kick every 0.5 s (120 BPM) at 60 fps should be found and timed.
    #[test]
    fn detects_120_bpm() {
        let mut t = BeatTracker::default();
        let dt = 1.0 / 60.0;
        let mut hits = 0;
        let mut a = super::AudioAnalysis::default();
        for f in 0..(60 * 12) {
            let time = f as f32 * dt;
            let phase = (time % 0.5) / 0.5;
            // Sharp attack, quick decay, with a bit of background.
            let energy = 0.02 + if phase < 0.12 { 1.0 - phase / 0.12 } else { 0.0 };
            let hit = t.process(energy, dt);
            t.fill(&mut a, hit);
            hits += hit as i32;
        }
        assert!((22..=26).contains(&hits), "hits {hits}");
        assert!((a.bpm - 120.0).abs() < 3.0, "bpm {}", a.bpm);
        assert!(a.confidence > 0.8, "confidence {}", a.confidence);
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::Envelope;

    #[test]
    fn attack_and_release_shape_the_signal() {
        let mut s = 0.0;
        Envelope::default().follow(&mut s, 1.0, 0.016);
        assert_eq!(s, 1.0, "no attack: instant");
        let slow = Envelope { attack: 0.2, release: 0.5 };
        let mut s = 0.0;
        slow.follow(&mut s, 1.0, 0.2);
        assert!((s - 0.632).abs() < 0.01, "one attack time reaches ~63%: {s}");
        slow.follow(&mut s, 0.0, 0.5);
        assert!((s - 0.632 * 0.368).abs() < 0.01, "one release time falls to ~37%: {s}");
    }
}
