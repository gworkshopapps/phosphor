//! Live streaming and recording without OBS: output frames are piped to FFmpeg, which encodes
//! with VideoToolbox and sends to RTMP (YouTube, Twitch, …), SRT, or a file.

#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;
use std::process::{Child, Stdio};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Destination {
    #[default]
    YouTube,
    Twitch,
    CustomRtmp,
    Srt,
    /// WebRTC ingest (WHIP): sub-second latency to Cloudflare Stream, Dolby.io / Millicast, OBS, MediaMTX…
    Whip,
    File,
}

impl Destination {
    pub const ALL: [Destination; 6] =
        [Destination::YouTube, Destination::Twitch, Destination::CustomRtmp, Destination::Srt, Destination::Whip, Destination::File];

    pub fn name(self) -> &'static str {
        match self {
            Destination::YouTube => "YouTube Live",
            Destination::Twitch => "Twitch",
            Destination::CustomRtmp => "Custom RTMP",
            Destination::Srt => "SRT",
            Destination::Whip => "WebRTC (WHIP)",
            Destination::File => "Record to file",
        }
    }
}

/// What a recording to a file is encoded as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FileFormat {
    /// By the file name: .mp4 = H.264, .mov = ProRes 422.
    #[default]
    Auto,
    /// Hap (DXT1): plays back with almost no CPU in VJ apps.
    Hap,
    /// Hap Alpha (DXT5): keeps transparency.
    HapAlpha,
    /// Hap Q (YCoCg DXT5): better color than Hap, twice the size.
    HapQ,
    /// Hap Q with a separate alpha image.
    HapQAlpha,
    /// Hap R (BC7): Hap's best color, with transparency; the size of Hap Q, slower to record.
    HapR,
    /// HEVC (H.265) through the computer's encoder (VideoToolbox, a graphics card's, else x265): about half the size of
    /// H.264 at the same quality.
    Hevc,
}

impl FileFormat {
    pub const ALL: [FileFormat; 7] = [FileFormat::Auto, FileFormat::Hap, FileFormat::HapAlpha, FileFormat::HapQ, FileFormat::HapQAlpha, FileFormat::HapR, FileFormat::Hevc];

    /// The Hap flavour this records, if it's one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn hap(self) -> Option<crate::media::video::hap_encode::HapKind> {
        use crate::media::video::hap_encode::HapKind;
        match self {
            FileFormat::Hap => Some(HapKind::Hap),
            FileFormat::HapAlpha => Some(HapKind::HapAlpha),
            FileFormat::HapQ => Some(HapKind::HapQ),
            FileFormat::HapQAlpha => Some(HapKind::HapQAlpha),
            FileFormat::HapR => Some(HapKind::HapR),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FileFormat::Auto => "H.264 (.mp4) / ProRes (.mov)",
            FileFormat::Hap => "Hap (.mov)",
            FileFormat::HapAlpha => "Hap Alpha (.mov)",
            FileFormat::HapQ => "Hap Q (.mov, better color)",
            FileFormat::HapQAlpha => "Hap Q Alpha (.mov)",
            FileFormat::HapR => "Hap R (.mov, best color + alpha)",
            FileFormat::Hevc => "HEVC (.mp4, smaller files)",
        }
    }
}

impl phosphor_engine::Choice for FileFormat {
    const OPTIONS: &'static [Self] = &FileFormat::ALL;
    fn label(self) -> &'static str {
        self.name()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamSettings {
    pub destination: Destination,
    pub rtmp_url: String,
    pub stream_key: String,
    pub srt_url: String,
    /// WHIP endpoint (https://…/whip); the bearer token, if the service wants one, is `stream_key`.
    pub whip_url: String,
    pub file_path: String,
    pub file_format: FileFormat,
    /// 0 = same as canvas.
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
    /// AVFoundation audio device index to include (-1 = no audio).
    pub audio_device: i32,
    /// Phosphor's own sound (movie sound) in the stream / recording, mixed with the device when both are on.
    pub program_sound: bool,
    /// A second live destination at the same time (one encode, FFmpeg's tee): YouTube, Twitch or custom RTMP.
    pub second_enabled: bool,
    pub second_destination: Destination,
    pub second_key: String,
    pub second_url: String,
    /// While streaming, also write an H.264 copy to this file.
    pub copy_enabled: bool,
    pub copy_path: String,
    /// YouTube / Twitch over RTMPS (TLS) instead of plain RTMP.
    pub secure: bool,
    /// What's sent: 0 = the program (what the output shows), else one layer, group or comp's picture.
    pub source: u64,
    /// Start and stop on the next bar of the clock.
    pub on_bar: bool,
    /// A sound file mixed in from its own timing, starting this many seconds into the movie (negative = from
    /// partway into the sound): an offline render's soundtrack. Not saved.
    #[serde(skip)]
    pub sound_file: Option<(String, f64)>,
}

/// The monitor key a recording of one layer / group / comp reads its frames from.
pub const MONITOR_KEY: u8 = 253;

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            destination: Destination::YouTube,
            rtmp_url: "rtmp://live.example.com/app".into(),
            stream_key: String::new(),
            srt_url: "srt://host:9000?mode=caller".into(),
            whip_url: String::new(),
            file_path: String::new(),
            file_format: FileFormat::Auto,
            height: 1080,
            fps: 30,
            kbps: 6000,
            audio_device: -1,
            program_sound: false,
            second_enabled: false,
            second_destination: Destination::Twitch,
            second_key: String::new(),
            second_url: "rtmp://live.example.com/app".into(),
            copy_enabled: false,
            copy_path: String::new(),
            secure: true,
            source: 0,
            on_bar: false,
            sound_file: None,
        }
    }
}

impl StreamSettings {
    /// Where a recording to a file ends up (Hap always goes in a .mov).
    pub fn recorded_path(&self) -> String {
        let p = self.file_path.trim();
        match self.file_format {
            FileFormat::Auto => p.to_string(),
            FileFormat::Hevc => std::path::Path::new(p).with_extension("mp4").to_string_lossy().to_string(),
            _ => std::path::Path::new(p).with_extension("mov").to_string_lossy().to_string(),
        }
    }

    fn hap(&self) -> bool {
        self.destination == Destination::File && !matches!(self.file_format, FileFormat::Auto | FileFormat::Hevc)
    }

    /// A .mov that isn't Hap is ProRes, which has its own fixed rate.
    fn prores(&self) -> bool {
        self.destination == Destination::File && self.file_format == FileFormat::Auto && self.file_path.trim().to_lowercase().ends_with(".mov")
    }

    /// Sound goes in (Hap movies are silent).
    pub fn uses_sound(&self) -> bool {
        !self.hap()
    }

    /// The Size setting counts (Hap is written at the canvas size).
    pub fn uses_size(&self) -> bool {
        !self.hap()
    }

    pub fn uses_bitrate(&self) -> bool {
        !self.hap() && !self.prores()
    }

    /// Never over an earlier take: files that are there already get the next free name ("take 2.mp4").
    pub fn next_take(&mut self) {
        if self.destination == Destination::File {
            if !self.file_path.trim().is_empty() {
                let free = free_name(&self.recorded_path());
                if free != self.recorded_path() {
                    self.file_path = free;
                }
            }
        } else if self.copy_enabled && !self.copy_path.trim().is_empty() {
            self.copy_path = free_name(self.copy_path.trim());
        }
    }

    /// Text without the stream keys and what's in the addresses after the host (they can hold a key or a password too).
    pub fn hide_secrets(&self, text: &str) -> String {
        let mut out = text.to_string();
        let mut urls = vec![self.target().1];
        urls.extend(self.extra_targets().into_iter().filter(|(f, _)| *f != "mp4").map(|(_, u)| u));
        urls.extend([&self.rtmp_url, &self.second_url, &self.srt_url, &self.whip_url].map(|u| u.trim().to_string()));
        urls.retain(|u| u.contains("://"));
        urls.sort_by_key(|u| std::cmp::Reverse(u.len()));
        for u in urls {
            out = out.replace(&u, &shown_address(&u));
        }
        for key in [self.stream_key.trim(), self.second_key.trim()].into_iter().filter(|k| k.len() > 2) {
            out = out.replace(key, "(key)");
        }
        out
    }

    /// An RTMP address for a live destination with these credentials (None for SRT / file).
    fn rtmp_target(dest: Destination, url: &str, key: &str, secure: bool) -> Option<String> {
        Some(match dest {
            Destination::YouTube if secure => format!("rtmps://a.rtmps.youtube.com:443/live2/{key}"),
            Destination::YouTube => format!("rtmp://a.rtmp.youtube.com/live2/{key}"),
            Destination::Twitch if secure => format!("rtmps://live.twitch.tv:443/app/{key}"),
            Destination::Twitch => format!("rtmp://live.twitch.tv/app/{key}"),
            Destination::CustomRtmp => {
                let url = url.trim_end_matches('/');
                if key.is_empty() { url.to_string() } else { format!("{url}/{key}") }
            }
            _ => return None,
        })
    }

    /// Everything the stream goes to besides the main destination: (container, address).
    fn extra_targets(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        // WebRTC goes out on its own (FFmpeg's tee can't carry it). A recording goes to its file only: "Also send to" left
        // on from an earlier stream isn't shown then, went live, and the file was never written.
        if matches!(self.destination, Destination::Whip | Destination::File) {
            return out;
        }
        if self.second_enabled && let Some(url) = Self::rtmp_target(self.second_destination, &self.second_url, &self.second_key, self.secure) {
            out.push(("flv", url));
        }
        if self.copy_enabled && !self.copy_path.trim().is_empty() {
            out.push(("mp4", self.copy_path.trim().to_string()));
        }
        out
    }

    fn target(&self) -> (Vec<String>, String) {
        match self.destination {
            Destination::YouTube | Destination::Twitch | Destination::CustomRtmp => {
                (vec!["-f".into(), "flv".into()], Self::rtmp_target(self.destination, &self.rtmp_url, &self.stream_key, self.secure).unwrap_or_default())
            }
            Destination::Srt => (vec!["-f".into(), "mpegts".into()], self.srt_url.clone()),
            Destination::Whip => {
                let mut fmt = vec!["-f".into(), "whip".into()];
                if !self.stream_key.trim().is_empty() {
                    fmt.extend(["-authorization".into(), self.stream_key.trim().to_string()]);
                }
                (fmt, self.whip_url.trim().to_string())
            }
            // (HEVC always goes in a .mp4, whatever ending was typed: the file is written where `recorded_path` says.)
            // Never "+faststart": FFmpeg then writes the whole movie a second time once it's over. A long one on a slow
            // disk wasn't done after `FINISH_SECS`, and couldn't be opened.
            Destination::File if self.file_format == FileFormat::Hevc => (Vec::new(), self.recorded_path()),
            Destination::File => (Vec::new(), self.file_path.clone()),
        }
    }
}

/// `path`, or the first of "name 2", "name 3"… that isn't there yet.
fn free_name(path: &str) -> String {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return path.to_string();
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let (base, n) = match stem.rsplit_once(' ').and_then(|(b, n)| Some((b.to_string(), n.parse::<u32>().ok().filter(|n| (2..10_000).contains(n))?))) {
        Some((b, n)) => (b, n + 1),
        None => (stem, 2),
    };
    (n..).map(|i| p.with_file_name(format!("{base} {i}{ext}"))).find(|p| !p.exists()).map_or(path.to_string(), |p| p.to_string_lossy().to_string())
}

/// An address as it may be shown: the service, never what comes after it.
fn shown_address(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    // (user:password@host)
    let host = host.rsplit('@').next().unwrap_or_default();
    format!("{scheme}://{host}")
}

/// One destination of FFmpeg's tee. The address is read through its escapes (a Windows path's backslashes went missing).
fn tee_slave(format: &str, target: &str) -> String {
    let target = target.replace('\\', "\\\\").replace('\'', "\\'").replace('|', "\\|");
    // A live one that drops out connects again by itself; the others go on without a gap.
    let live = if format == "mp4" { "" } else { ":use_fifo=1:fifo_options=attempt_recovery=1\\\\:recover_any_error=1\\\\:recovery_wait_time=2\\\\:drop_pkts_on_overflow=1\\\\:restart_with_keyframe=1\\\\:queue_size=600" };
    format!("[f={format}:onfail=ignore{live}]{target}")
}

/// All of them. The copy on this computer comes first: FFmpeg finishes them in this order, and one whose server doesn't
/// answer any more takes until FFmpeg is stopped (the movie was left without its index then, and didn't open).
fn tee_all(main_format: &str, main: &str, extra: &[(&str, String)]) -> String {
    let mut all: Vec<(&str, &str)> = std::iter::once((main_format, main)).chain(extra.iter().map(|(f, url)| (*f, url.as_str()))).collect();
    all.sort_by_key(|(f, _)| *f != "mp4");
    all.iter().map(|(f, to)| tee_slave(f, to)).collect::<Vec<_>>().join("|")
}

#[derive(Default)]
struct Shared {
    status: String,
    error: bool,
    sent: u64,
    dropped: u64,
    log: Vec<String>,
    /// One sample a second from FFmpeg's progress report, newest last (two minutes kept, across reconnects).
    history: std::collections::VecDeque<Sample>,
}

/// One second of a stream's life: what FFmpeg reported plus Phosphor's own dropped-frame count at that moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// Average bitrate so far (kbit/s).
    pub kbps: f32,
    /// Encoding speed against real time (1.0 = keeping up).
    pub speed: f32,
    /// Frames Phosphor had to drop so far (FFmpeg / the network couldn't take them).
    pub dropped: u64,
}

pub const HISTORY: usize = 120;
/// Samples at the start of a stream left out of the verdict and the red marks.
pub const WARM_UP: usize = 3;

/// How the last ten seconds went.
#[derive(Clone, Debug, PartialEq)]
pub enum Health {
    /// Not enough data yet.
    Starting,
    Good,
    /// Frames dropped or falling behind real time: the connection (or the computer) can't keep up.
    Struggling { dropped: u64, speed: f32 },
}

impl Health {
    pub fn of(history: &std::collections::VecDeque<Sample>) -> Health {
        // FFmpeg's first seconds run below real time while it warms up: they say nothing about the connection.
        let n = history.len().saturating_sub(WARM_UP).min(10);
        if n < 3 {
            return Health::Starting;
        }
        let recent: Vec<&Sample> = history.iter().rev().take(n).collect();
        let dropped = recent[0].dropped.saturating_sub(recent[n - 1].dropped);
        let speed = recent.iter().map(|s| s.speed).sum::<f32>() / n as f32;
        if dropped > 0 || speed < 0.95 { Health::Struggling { dropped, speed } } else { Health::Good }
    }
}

/// Reads FFmpeg's `-progress` report (key=value lines, a block per second ending in `progress=…`).
#[derive(Default)]
struct Progress {
    kbps: f32,
    speed: f32,
}

impl Progress {
    /// Feeds one line; returns a finished sample (without the drop count) at the end of a block.
    fn line(&mut self, line: &str) -> Option<(f32, f32)> {
        let (k, v) = line.trim().split_once('=')?;
        let v = v.trim();
        match k {
            "bitrate" => self.kbps = v.trim_end_matches("kbits/s").trim().parse().unwrap_or(self.kbps),
            "speed" => self.speed = v.trim_end_matches('x').trim().parse().unwrap_or(self.speed),
            "progress" => return Some((self.kbps, self.speed)),
            _ => {}
        }
        None
    }
}

/// What goes to the thread that writes: a new picture (or none: the last one again), and how many frames longer the
/// one before it stays first (`pacing::Timeline`).
struct Msg {
    picture: Option<Vec<u8>>,
    hold: u32,
}

/// What was written so far, on the thread that writes.
#[derive(Default)]
struct Written {
    last: Vec<u8>,
    /// Frames due before there was any picture: the first one stays that much longer.
    early: u32,
}

impl Written {
    /// Writes a message's frames in order.
    fn add<E>(&mut self, msg: Msg, mut write: impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
        let before = if self.last.is_empty() { 0 } else { msg.hold };
        self.early += msg.hold - before;
        for _ in 0..before {
            write(&self.last)?;
        }
        if let Some(p) = msg.picture {
            self.last = p;
        }
        if self.last.is_empty() {
            self.early += 1;
            return Ok(());
        }
        for _ in 0..=std::mem::take(&mut self.early) {
            write(&self.last)?;
        }
        Ok(())
    }
}

pub struct Streamer {
    pub settings: StreamSettings,
    tx: Option<SyncSender<Msg>>,
    child: Arc<Mutex<Option<Child>>>,
    /// The thread writing a Hap movie: it writes the movie's index after the last frame, so quitting waits for it.
    #[cfg(not(target_arch = "wasm32"))]
    /// And the file it writes.
    hap_writer: Option<(std::thread::JoinHandle<()>, String)>,
    shared: Arc<Mutex<Shared>>,
    pacer: crate::pacing::FramePacer,
    timeline: crate::pacing::Timeline,
    /// When the movie's time began, on the sound's clock.
    begun: web_time::Instant,
    pub frame_size: (u32, u32),
    started: Option<f64>,
    /// A recording ended by itself, and why (`take_stopped`).
    stopped: Option<String>,
    /// Since when FFmpeg takes no pictures at all (`STUCK_SECS`).
    stuck: Option<web_time::Instant>,
    /// When the canvas's size first differed from the running movie's.
    resize: Option<f64>,
    /// Size the user started streaming at; while set, a dropped network stream reconnects by itself.
    wanted: Option<(u32, u32)>,
    /// Next reconnect attempt (app seconds) and how many in a row so far.
    retry_at: Option<f64>,
    retries: u32,
    /// Mute all sound is on: streams and recordings start without the audio device.
    pub mute_audio: bool,
    /// Rendering offline: every frame is kept (waits for the encoder instead of dropping one).
    pub offline: bool,
    /// Feeding Phosphor's own sound to FFmpeg (dropped = stopped).
    #[cfg(not(target_arch = "wasm32"))]
    program_feed: Option<crate::stream_audio::ProgramFeed>,
}

/// How many pictures may wait to be written: a second or so at 1080p, and never more than 256 MB in all. FFmpeg takes
/// none while it starts, and later none that are further ahead than the sound, which is handed over 0.1 s late
/// (`stream_audio`): with room for only four, pictures were lost all along.
fn queue_len(width: u32, height: u32) -> usize {
    (256_000_000 / (width as usize * height as usize * 4).max(1)).clamp(8, 32)
}

/// How much later than it's mixed Phosphor's own sound goes into a stream or recording (seconds). Both count from the
/// same moment (`ProgramFeed::begin`, `Timeline::begin`).
#[cfg(not(target_arch = "wasm32"))]
const SOUND_DELAY: f64 = 0.0;

/// Seconds before reconnect attempt `n` (1, 2, 3…): 2, 4, 8, then every 15.
pub fn reconnect_delay(n: u32) -> f64 {
    (2.0 * 2f64.powi(n.saturating_sub(1).min(3) as i32)).min(15.0)
}

/// The devices a stream can take its sound from.
#[cfg(target_os = "macos")]
pub static AUDIO_DEVICES: crate::sound_system::Devices<(i32, String)> = crate::sound_system::Devices::new(list_audio_devices);

/// AVFoundation audio capture devices as (index, name), from FFmpeg's device listing (the Mac's; other systems record
/// Phosphor's own sound only).
#[cfg(target_os = "macos")]
fn list_audio_devices() -> Vec<(i32, String)> {
    let Some(ffmpeg) = ffmpeg_path() else { return Vec::new() };
    let Ok(out) = crate::os::command(ffmpeg).args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""]).stdin(Stdio::null()).output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stderr);
    let mut devices = Vec::new();
    let mut in_audio = false;
    for line in text.lines() {
        if line.contains("audio devices") {
            in_audio = true;
            continue;
        }
        if line.contains("video devices") {
            in_audio = false;
        }
        if in_audio && let Some(rest) = line.split("] [").nth(1) && let Some((idx, name)) = rest.split_once("] ") {
            if let Ok(i) = idx.trim().parse::<i32>() {
                devices.push((i, name.trim().to_string()));
            }
        }
    }
    devices
}

/// The FFmpeg command line used for streaming and ProRes / H.264 recording: the copy inside the app bundle
/// first (scripts/bundle-mac.sh ships one), then Homebrew / MacPorts, then whatever is on the PATH.
pub fn ffmpeg_path() -> Option<String> {
    let bundled = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX)))).filter(|p| p.exists());
    bundled
        .map(|p| p.to_string_lossy().to_string())
        .or_else(|| ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/opt/local/bin/ffmpeg"].iter().find(|p| std::path::Path::new(p).exists()).map(|p| p.to_string()))
        .or_else(|| {
            crate::os::command("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().ok().map(|_| "ffmpeg".into())
        })
}

/// Why there's no FFmpeg, and what to do about it on this system.
pub fn ffmpeg_missing() -> String {
    if cfg!(target_os = "macos") {
        "FFmpeg not found: it comes inside Phosphor.app. Install Phosphor again, or install FFmpeg with: brew install ffmpeg".into()
    } else if cfg!(windows) {
        "FFmpeg not found: ffmpeg.exe comes beside Phosphor.exe. Install Phosphor again, or put ffmpeg.exe on the PATH".into()
    } else {
        "FFmpeg not found: it comes in Phosphor's folder. Install Phosphor again, or install FFmpeg with: sudo apt install ffmpeg".into()
    }
}

/// How long FFmpeg gets to finish a file after its input ends before it's ended (a stuck one never stays).
#[cfg(not(target_arch = "wasm32"))]
const FINISH_SECS: f64 = 20.0;

/// Seconds a live stream may take no picture at all before its connection counts as gone. A network that dies without
/// a word (Wi-Fi out of reach, a router switched off) leaves FFmpeg waiting for minutes, and it doesn't end by itself.
const STUCK_SECS: f64 = if cfg!(test) { 2.0 } else { 15.0 };

/// Waits for FFmpeg to exit by itself, up to `secs`; then ends it.
#[cfg(not(target_arch = "wasm32"))]
fn reap(mut child: Child, secs: f64) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs);
    while std::time::Instant::now() < until {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

impl Streamer {
    pub fn new(settings: StreamSettings) -> Self {
        Self {
            settings,
            tx: None,
            child: Arc::new(Mutex::new(None)),
            #[cfg(not(target_arch = "wasm32"))]
            hap_writer: None,
            shared: Arc::new(Mutex::new(Shared::default())),
            pacer: Default::default(),
            timeline: Default::default(),
            begun: web_time::Instant::now(),
            frame_size: (0, 0),
            started: None,
            stopped: None,
            stuck: None,
            resize: None,
            wanted: None,
            retry_at: None,
            retries: 0,
            mute_audio: false,
            offline: false,
            #[cfg(not(target_arch = "wasm32"))]
            program_feed: None,
        }
    }

    pub fn running(&self) -> bool {
        self.tx.is_some()
    }

    /// Running, or a live stream about to connect again.
    pub fn active(&self) -> bool {
        self.running() || (self.wanted.is_some() && self.settings.destination != Destination::File)
    }

    /// Why a recording ended without being asked to, told once.
    pub fn take_stopped(&mut self) -> Option<String> {
        self.stopped.take()
    }

    /// Ends a recording because of something else than Stop.
    pub fn end_early(&mut self, why: &str) {
        self.stop();
        let mut s = self.shared.lock().unwrap();
        s.status = format!("Recording stopped: {why}");
        s.error = true;
        self.stopped = Some(why.to_string());
    }

    /// The canvas has this size now. The movie can't change size halfway: once a new size has settled, a stream connects
    /// again with it and a recording ends (it used to go on without pictures).
    pub fn canvas_size(&mut self, width: u32, height: u32, now: f64) {
        if !self.running() || (width, height) == self.frame_size {
            self.resize = None;
            return;
        }
        if now - *self.resize.get_or_insert(now) < 1.0 {
            return;
        }
        self.resize = None;
        if self.settings.destination == Destination::File {
            self.end_early("the canvas changed size");
            return;
        }
        let started = self.started;
        self.close();
        self.started = started;
        self.wanted = Some((width, height));
        self.retries = self.retries.max(1);
        self.retry_at = Some(now);
    }

    /// Frames handed to the encoder so far.
    pub fn sent(&self) -> u64 {
        self.shared.lock().unwrap().sent
    }

    pub fn status(&self) -> (String, bool, u64, u64, Vec<String>) {
        let s = self.shared.lock().unwrap();
        (s.status.clone(), s.error, s.sent, s.dropped, s.log.clone())
    }

    /// The last two minutes, one sample a second.
    pub fn history(&self) -> std::collections::VecDeque<Sample> {
        self.shared.lock().unwrap().history.clone()
    }

    pub fn health(&self) -> Health {
        Health::of(&self.shared.lock().unwrap().history)
    }

    pub fn elapsed(&self, now: f64) -> f64 {
        self.started.map_or(0.0, |t| now - t)
    }

    /// Starts FFmpeg for frames of `width`×`height` (the canvas size).
    pub fn start(&mut self, width: u32, height: u32, now: f64) -> Result<(), String> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (width, height, now);
            return Err("Streaming from the browser arrives with network sessions".into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.stopped = None;
            self.resize = None;
            self.start_native(width, height, now)?;
            self.wanted = Some((width, height));
            self.retries = 0;
            self.retry_at = None;
            Ok(())
        }
    }

    /// While a network stream should be running but isn't (FFmpeg exited: connection lost, server
    /// hiccup), restarts it with growing pauses. Recordings to a file never restart (they'd overwrite it).
    fn keep_alive(&mut self, now: f64) {
        let Some((w, h)) = self.wanted else { return };
        if self.running() || self.settings.destination == Destination::File {
            if !self.running() {
                self.wanted = None;
            }
            return;
        }
        let at = *self.retry_at.get_or_insert_with(|| {
            self.retries += 1;
            now + reconnect_delay(self.retries)
        });
        if now < at {
            let mut s = self.shared.lock().unwrap();
            s.status = format!("Connection lost · reconnecting in {:.0} s (try {})", (at - now).ceil(), self.retries);
            s.error = true;
            return;
        }
        self.retry_at = None;
        self.settings.next_take();
        let started = self.started;
        #[cfg(not(target_arch = "wasm32"))]
        match self.start_native(w, h, now) {
            Ok(()) => {
                // Elapsed time keeps counting from the first start.
                self.started = started.or(Some(now));
                let mut s = self.shared.lock().unwrap();
                s.status = format!("{} · reconnected (try {})", s.status, self.retries);
            }
            Err(e) => self.shared.lock().unwrap().status = format!("Reconnect failed: {e}"),
        }
    }

    /// Recording to Hap: Phosphor encodes and writes the movie itself (no FFmpeg program needed).
    #[cfg(not(target_arch = "wasm32"))]
    fn start_hap(&mut self, width: u32, height: u32, now: f64) -> Result<(), String> {
        let s = &self.settings;
        if s.file_path.trim().is_empty() {
            return Err("Choose a file first".into());
        }
        let path = s.recorded_path();
        let kind = s.file_format.hap().unwrap_or(crate::media::video::hap_encode::HapKind::Hap);
        let fps = s.fps.clamp(1, 120);
        // One still finishing (stopped a moment ago) goes on beside this one, and the new thread sees it out: the show
        // never waits for it. Only a file of the same name is finished first (two writers never share a file).
        let (mut same, mut other) = (None, None);
        if let Some((w, file)) = self.hap_writer.take() {
            *(if file == path { &mut same } else { &mut other }) = Some(w);
        }
        let file = path.clone();
        let create = move || crate::media::video::hap_encode::HapWriter::create(&file, width, height, fps, kind);
        let early = if same.is_none() { Some(create()?) } else { None };
        let (tx, rx) = std::sync::mpsc::sync_channel::<Msg>(queue_len(width, height));
        // (Its own: what the last one still says about its file isn't about this one.)
        self.shared = Arc::default();
        let shared = self.shared.clone();
        let handle = std::thread::Builder::new()
            .name("phosphor-hap-record".into())
            .spawn(move || {
                let failed = |status: String| {
                    let mut s = shared.lock().unwrap();
                    (s.status, s.error) = (status, true);
                };
                if let Some(w) = same {
                    let _ = w.join();
                }
                let mut writer = match early.map_or_else(create, Ok) {
                    Ok(w) => w,
                    Err(e) => return failed(format!("Recording stopped: {e}")),
                };
                let mut written = Written::default();
                while let Ok(msg) = rx.recv() {
                    let done = written.add(msg, |f| {
                        writer.write(f)?;
                        shared.lock().unwrap().sent += 1;
                        Ok::<_, String>(())
                    });
                    if let Err(e) = done {
                        failed(format!("Recording stopped: {e}"));
                        break;
                    }
                }
                if let Err(e) = writer.finish() {
                    failed(format!("Couldn't finish the movie: {e}"));
                }
                if let Some(w) = other {
                    let _ = w.join();
                }
            })
            .map_err(|e| e.to_string())?;
        self.hap_writer = Some((handle, path.clone()));
        self.tx = Some(tx);
        self.frame_size = (width, height);
        self.pacer.reset(now);
        self.begun = web_time::Instant::now();
        self.timeline.begin(0.0);
        self.started = Some(now);
        let name = self.settings.file_format.name().trim_end_matches(" (.mov)").trim_end_matches(" (.mov, better color)");
        *self.shared.lock().unwrap() = Shared { status: format!("Recording {name} · {path}"), ..Default::default() };
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_native(&mut self, width: u32, height: u32, now: f64) -> Result<(), String> {
        // `now` on the sound's clock (finding an encoder and starting FFmpeg take a moment).
        let begun = std::time::Instant::now();
        self.close();
        if self.settings.destination == Destination::File && self.settings.file_format.hap().is_some() {
            return self.start_hap(width, height, now);
        }
        let ffmpeg = ffmpeg_path().ok_or_else(ffmpeg_missing)?;
        let s = &self.settings;
        let (fmt, target) = s.target();
        if s.copy_enabled && s.copy_path.trim().is_empty() && !matches!(s.destination, Destination::File | Destination::Whip) {
            return Err("Choose a file for the copy first".into());
        }
        if s.destination == Destination::Whip && !s.whip_url.trim().starts_with("http") {
            return Err("Enter the WHIP address (https://…) from your WebRTC service".into());
        }
        if s.destination == Destination::File && target.trim().is_empty() {
            return Err("Choose the file to record to first".into());
        }
        if target.trim().is_empty() || (matches!(s.destination, Destination::YouTube | Destination::Twitch) && s.stream_key.is_empty()) {
            return Err("Enter the stream key / destination first".into());
        }
        let fps = s.fps.clamp(1, 120);
        let mut args: Vec<String> = vec![
            // (No `-thread_queue_size` on the inputs: FFmpeg 9 made it a muxer option and refuses it on an input,
            // which stopped every stream and recording with "Error opening input files".)
            "-hide_banner", "-loglevel", "error", "-nostats", "-progress", "pipe:1", "-stats_period", "1", "-y",
            "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{width}x{height}"), "-framerate", &fps.to_string(), "-i", "pipe:0",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let whip = s.destination == Destination::Whip;
        // (A capture device is AVFoundation's: the Mac only. A project from a Mac records without it elsewhere.)
        let audio_device = if self.mute_audio || !cfg!(target_os = "macos") { -1 } else { s.audio_device };
        let program = s.program_sound && !self.mute_audio;
        // A sound file (an offline render's soundtrack), when nothing live is recorded.
        let file_sound = s.sound_file.clone().filter(|_| audio_device < 0 && !program);
        let has_audio = audio_device >= 0 || program || file_sound.is_some();
        if let Some((path, offset)) = &file_sound {
            if *offset >= 0.0 {
                args.extend(["-itsoffset".to_string(), format!("{offset:.3}")]);
            } else {
                args.extend(["-ss".to_string(), format!("{:.3}", -offset)]);
            }
            args.extend(["-i".to_string(), path.clone()]);
        }
        if audio_device >= 0 {
            // Program audio from a capture device (a mic, or a loopback like BlackHole for the DJ feed).
            args.extend(["-f", "avfoundation", "-i", &format!(":{audio_device}")].map(String::from));
        }
        if program {
            // Phosphor's own sound (the movie-sound mix), fed on the clock from a local socket.
            let (feed, port) = crate::stream_audio::ProgramFeed::start(SOUND_DELAY).map_err(|e| format!("Couldn't start the movie sound feed: {e}"))?;
            args.extend(crate::stream_audio::input_args(port));
            self.program_feed = Some(feed);
        }
        if audio_device >= 0 && program {
            args.extend(["-filter_complex", "[1:a][2:a]amix=inputs=2:duration=longest:normalize=0[a]", "-map", "0:v", "-map", "[a]"].map(String::from));
        } else if has_audio {
            args.extend(["-map", "0:v", "-map", "1:a"].map(String::from));
        }
        if has_audio {
            // WebRTC carries Opus (FFmpeg's own encoder, marked experimental); everything else AAC.
            let codec: &[&str] = if whip { &["-c:a", "opus", "-strict", "-2", "-b:a", "128k", "-ac", "2"] } else { &["-c:a", "aac", "-b:a", "160k"] };
            args.extend(codec.iter().map(|a| a.to_string()));
            args.extend(["-ar", "48000"].map(String::from));
            if file_sound.is_some() {
                // The movie is as long as its pictures.
                args.push("-shortest".into());
            }
        } else {
            args.push("-an".into());
        }
        if s.height > 0 && s.height != height {
            args.extend(["-vf".into(), format!("scale=-2:{}", s.height)]);
        }
        let file_mov = s.destination == Destination::File && target.to_lowercase().ends_with(".mov");
        let codec = if s.destination == Destination::File && s.file_format == FileFormat::Hevc {
            crate::video_encoders::Codec::Hevc
        } else if file_mov {
            crate::video_encoders::Codec::ProRes
        } else {
            crate::video_encoders::Codec::H264
        };
        // This computer's encoder (VideoToolbox on the Mac; elsewhere the graphics card's when it works, else FFmpeg's own).
        let encoder = crate::video_encoders::pick(codec, whip);
        args.extend(["-c:v", encoder.name].map(String::from));
        args.extend(encoder.live.iter().map(|a| a.to_string()));
        match codec {
            crate::video_encoders::Codec::Hevc => {
                // HEVC holds the same quality at about 60 % of H.264's bitrate: that's where the smaller file comes from.
                let kbps = (s.kbps as f32 * 0.6) as u32;
                args.extend(["-b:v", &format!("{kbps}k"), "-maxrate", &format!("{kbps}k"), "-tag:v", "hvc1", "-g", &(fps * 2).to_string()].map(String::from));
            }
            crate::video_encoders::Codec::ProRes => args.extend(["-profile:v", "2"].map(String::from)),
            crate::video_encoders::Codec::H264 => {
                args.extend(
                    ["-b:v", &format!("{}k", s.kbps), "-maxrate", &format!("{}k", s.kbps), "-bufsize", &format!("{}k", s.kbps * 2), "-g", &(fps * 2).to_string()]
                        .map(String::from),
                );
                if whip {
                    // WebRTC players take H.264 Baseline only (no B-frames); a keyframe every second for fast joins.
                    args.extend(encoder.baseline.unwrap_or_default().iter().map(|a| a.to_string()));
                    args.extend(["-g", &fps.to_string()].map(String::from));
                }
            }
        }
        args.extend(["-pix_fmt", encoder.pix_fmt].map(String::from));
        let extra = s.extra_targets();
        if extra.is_empty() {
            args.extend(fmt);
            args.push(target.clone());
        } else {
            // One encode, several outputs: FFmpeg's tee. A destination that drops out doesn't stop the others.
            let main_fmt = fmt.get(1).cloned().unwrap_or_else(|| "flv".into());
            // tee picks no streams by itself: name them (audio was mapped above when there is some).
            if !has_audio {
                args.extend(["-map", "0:v"].map(String::from));
            }
            args.extend(["-f", "tee", "-flags", "+global_header"].map(String::from));
            args.push(tee_all(&main_fmt, &target, &extra));
        }

        log::debug!("ffmpeg {}", s.hide_secrets(&args.join(" ")));
        let mut child = crate::os::command(ffmpeg)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start FFmpeg: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("FFmpeg stdin unavailable")?;
        let stderr = child.stderr.take();
        let progress = child.stdout.take();
        *self.child.lock().unwrap() = Some(child);

        let shared = self.shared.clone();
        if let Some(stderr) = stderr {
            let shared = shared.clone();
            let settings = s.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                    let line = settings.hide_secrets(&line);
                    let mut s = shared.lock().unwrap();
                    s.log.push(line);
                    if s.log.len() > 8 {
                        s.log.remove(0);
                    }
                }
            });
        }
        if let Some(out) = progress {
            let shared = shared.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                let mut p = Progress::default();
                for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some((kbps, speed)) = p.line(&line) {
                        let mut s = shared.lock().unwrap();
                        let dropped = s.dropped;
                        s.history.push_back(Sample { kbps, speed, dropped });
                        while s.history.len() > HISTORY {
                            s.history.pop_front();
                        }
                    }
                }
            });
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<Msg>(queue_len(width, height));
        std::thread::Builder::new()
            .name("phosphor-stream".into())
            .spawn(move || {
                let mut written = Written::default();
                while let Ok(msg) = rx.recv() {
                    let done = written.add(msg, |f| {
                        stdin.write_all(f)?;
                        shared.lock().unwrap().sent += 1;
                        Ok::<_, std::io::Error>(())
                    });
                    if let Err(e) = done {
                        let mut s = shared.lock().unwrap();
                        s.status = format!("Stream ended: {e}");
                        s.error = true;
                        break;
                    }
                }
                let _ = stdin.flush();
            })
            .map_err(|e| e.to_string())?;
        self.tx = Some(tx);
        self.stuck = None;
        self.frame_size = (width, height);
        self.pacer.reset(now);
        self.begun = begun;
        self.timeline.begin(0.0);
        if let Some(feed) = &self.program_feed {
            feed.begin(begun);
        }
        self.started = Some(now);
        let mut sh = self.shared.lock().unwrap();
        // A reconnect keeps the graph (the gap shows); a fresh Start begins a new one.
        let history = if self.retries > 0 { std::mem::take(&mut sh.history) } else { Default::default() };
        *sh = Shared { status: s.hide_secrets(&format!("{} · {}", s.destination.name(), target)), history, ..Default::default() };
        Ok(())
    }

    /// Stops for good (no reconnecting): closes the pipe so FFmpeg finishes the file / stream.
    pub fn stop(&mut self) {
        self.wanted = None;
        self.retry_at = None;
        self.close();
    }

    /// Lets go of a live stream whose connection hangs: `keep_alive` connects again (its time goes on).
    fn cut(&mut self) {
        log::warn!("the stream took no picture for {STUCK_SECS} s: connecting again");
        self.stuck = None;
        self.tx = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.program_feed = None;
            if let Some(c) = self.child.lock().unwrap().take() {
                std::thread::spawn(move || reap(c, 0.0));
            }
        }
    }

    /// Closes the pipe and reaps FFmpeg in the background.
    fn close(&mut self) {
        self.tx = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.program_feed = None;
        }
        self.started = None;
        // (Taken out first: the lock isn't held while FFmpeg finishes, so a new start never waits for it.)
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(c) = self.child.lock().unwrap().take() {
            std::thread::spawn(move || reap(c, FINISH_SECS));
        }
    }

    /// Something is still being written: a recording running, or a Hap movie finishing its file.
    pub fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.hap_writer.as_ref().is_some_and(|(w, _)| !w.is_finished()) {
            return true;
        }
        self.running()
    }

    /// Stops and waits for the file to be finished (quitting, benchmarks): FFmpeg's exit, or the Hap movie's index.
    pub fn stop_and_wait(&mut self) {
        self.wanted = None;
        self.tx = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.program_feed = None;
        }
        self.started = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some((w, _)) = self.hap_writer.take() {
                let _ = w.join();
            }
            let child = self.child.lock().unwrap().take();
            if let Some(c) = child {
                reap(c, FINISH_SECS);
            }
        }
    }

    /// True when the next frame at the stream's frame rate is due.
    pub fn frame_due(&mut self, now: f64) -> bool {
        self.keep_alive(now);
        let due = self.running() && self.pacer.due(now, self.settings.fps);
        if due {
            // (By the sound's clock, not the show's: see `Timeline`.)
            self.timeline.frame(self.begun.elapsed().as_secs_f64(), self.settings.fps);
        }
        due
    }

    pub fn push(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if (width, height) != self.frame_size {
            return;
        }
        self.send(Some(rgba));
    }

    /// Keeps the timeline honest when a capture slot wasn't free: resend the previous frame.
    pub fn repeat_last(&mut self) {
        self.send(None);
    }

    fn send(&mut self, picture: Option<Vec<u8>>) {
        let Some(tx) = &self.tx else { return };
        // (Offline every frame is made and kept: none to make up for, however long each one took.)
        let msg = Msg { picture, hold: if self.offline { 0 } else { self.timeline.hold() } };
        if self.offline {
            if tx.send(msg).is_err() {
                self.tx = None;
                self.started = None;
            }
            return;
        }
        match tx.try_send(msg) {
            Ok(()) => {
                self.stuck = None;
                self.timeline.took();
            }
            Err(TrySendError::Full(_)) => {
                self.timeline.refused();
                self.shared.lock().unwrap().dropped += 1;
                // (A recording only waits for its disk: nothing to connect to again, and its file is kept.)
                let since = *self.stuck.get_or_insert_with(web_time::Instant::now);
                if self.settings.destination != Destination::File && since.elapsed().as_secs_f64() >= STUCK_SECS {
                    self.cut();
                }
            }
            Err(TrySendError::Disconnected(_)) => {
                self.tx = None;
                // (A stream connects again: its time goes on.)
                if self.settings.destination == Destination::File {
                    self.started = None;
                    let s = self.shared.lock().unwrap();
                    self.stopped = Some(s.log.last().cloned().unwrap_or_else(|| s.status.clone()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_writes_its_frames_in_order() {
        let mut w = Written::default();
        let mut out = Vec::new();
        for (picture, hold) in [(None, 1), (Some(1), 0), (Some(2), 2), (None, 1), (Some(3), 0)] {
            w.add(Msg { picture: picture.map(|p| vec![p]), hold }, |f| {
                out.push(f[0]);
                Ok::<_, ()>(())
            })
            .unwrap();
        }
        assert_eq!(out, [1, 1, 1, 1, 1, 2, 2, 2, 3], "two due before the first picture, two lost before the second");
    }

    /// An HEVC recording typed as x.mov was written as x.mov while the media bin was given x.mp4 (a file that wasn't there).
    #[test]
    fn an_hevc_recording_is_written_where_the_media_bin_looks() {
        let mut s = StreamSettings { destination: Destination::File, file_format: FileFormat::Hevc, file_path: "/tmp/show.mov".into(), ..Default::default() };
        assert_eq!(s.target().1, "/tmp/show.mp4");
        assert_eq!(s.target().1, s.recorded_path());
        s.file_format = FileFormat::Auto;
        assert_eq!(s.target().1, "/tmp/show.mov", "other formats: as typed");
        // A finished recording is left as it is: going over the whole file again took longer than FFmpeg gets.
        for f in [FileFormat::Auto, FileFormat::Hevc] {
            s.file_format = f;
            assert!(s.target().0.is_empty(), "{f:?}: {:?}", s.target().0);
        }
    }

    #[test]
    fn whip_goes_out_alone_with_its_token() {
        let s = StreamSettings { destination: Destination::Whip, whip_url: " https://ingest.example.com/whip ".into(), stream_key: "tok".into(), second_enabled: true, copy_enabled: true, copy_path: "/tmp/x.mp4".into(), ..Default::default() };
        let (fmt, target) = s.target();
        assert_eq!(fmt, vec!["-f", "whip", "-authorization", "tok"]);
        assert_eq!(target, "https://ingest.example.com/whip");
        assert!(s.extra_targets().is_empty(), "no tee for WebRTC");
    }

    #[test]
    fn progress_blocks_become_samples() {
        let mut p = Progress::default();
        let block = "frame=60\nfps=30.00\nbitrate=2048.5kbits/s\ntotal_size=123\nspeed=0.98x\nprogress=continue";
        let got: Vec<_> = block.lines().filter_map(|l| p.line(l)).collect();
        assert_eq!(got, vec![(2048.5, 0.98)]);
        // FFmpeg writes N/A before it knows: keep the last value.
        assert_eq!(["bitrate=N/A", "speed=N/A", "progress=continue"].iter().filter_map(|l| p.line(l)).collect::<Vec<_>>(), vec![(2048.5, 0.98)]);
    }

    #[test]
    fn health_looks_at_the_last_ten_seconds() {
        let mk = |speed: f32, dropped: u64| Sample { kbps: 3000.0, speed, dropped };
        // Warm-up seconds (slow) don't count.
        let mut h: std::collections::VecDeque<Sample> = [mk(0.5, 0), mk(0.7, 0), mk(0.9, 0), mk(1.0, 0), mk(1.0, 0)].into();
        assert_eq!(Health::of(&h), Health::Starting);
        h.extend((0..10).map(|_| mk(1.0, 5)));
        assert_eq!(Health::of(&h), Health::Good, "old drops don't count");
        h.push_back(mk(1.0, 9));
        assert_eq!(Health::of(&h), Health::Struggling { dropped: 4, speed: 1.0 });
        let slow: std::collections::VecDeque<Sample> = (0..14).map(|_| mk(0.8, 0)).collect();
        assert!(matches!(Health::of(&slow), Health::Struggling { dropped: 0, .. }));
    }

    #[test]
    fn reconnects_back_off_to_every_15_seconds() {
        let d: Vec<f64> = (1..=6).map(super::reconnect_delay).collect();
        assert_eq!(d, vec![2.0, 4.0, 8.0, 15.0, 15.0, 15.0]);
    }

    /// A stream to a server that isn't there drops; Phosphor waits, tries again, and stops trying after Stop.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_dropped_stream_reconnects_until_stopped() {
        use super::*;
        if ffmpeg_path().is_none() {
            return;
        }
        let settings = StreamSettings { destination: Destination::CustomRtmp, rtmp_url: "rtmp://127.0.0.1:1/live".into(), stream_key: "test".into(), fps: 10, height: 0, audio_device: -1, ..Default::default() };
        let mut s = Streamer::new(settings);
        s.start(64, 36, 0.0).unwrap();
        let frame = vec![0u8; 64 * 36 * 4];
        // FFmpeg can't connect and exits; frames start failing.
        let mut t = 0.0;
        while s.running() && t < 10.0 {
            s.push(64, 36, frame.clone());
            std::thread::sleep(std::time::Duration::from_millis(50));
            t += 0.05;
        }
        assert!(!s.running(), "FFmpeg should have given up on a closed port");
        s.frame_due(t);
        assert!(s.status().0.contains("reconnecting"), "{}", s.status().0);
        s.frame_due(t + 2.1);
        assert!(s.running(), "restarted after 2 s");
        s.stop();
        s.frame_due(t + 100.0);
        assert!(!s.running(), "Stop means stop");
    }

    /// The network dies without a word: the server is there but never answers. The badge said LIVE for minutes.
    #[test]
    fn a_stream_that_hangs_connects_again() {
        use super::*;
        if ffmpeg_path().is_none() {
            return;
        }
        let deaf = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("rtmp://{}/live", deaf.local_addr().unwrap());
        let settings = StreamSettings { destination: Destination::CustomRtmp, rtmp_url: url, stream_key: "test".into(), fps: 30, height: 0, audio_device: -1, ..Default::default() };
        let mut s = Streamer::new(settings);
        s.start(320, 180, 0.0).unwrap();
        let from = std::time::Instant::now();
        while s.running() && from.elapsed().as_secs() < 12 {
            s.push(320, 180, vec![0u8; 320 * 180 * 4]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!s.running() && s.active(), "still waiting for a server that never answers");
        s.frame_due(20.0);
        assert!(s.status().0.contains("reconnecting"), "{}", s.status().0);
        s.frame_due(22.1);
        assert!(s.running(), "connected again");
        s.stop();
    }

    /// A disk that stands still for a while (a drive waking up) doesn't end a recording.
    #[test]
    fn a_recording_waits_for_its_disk() {
        use super::*;
        let mut s = Streamer::new(StreamSettings { destination: Destination::File, ..Default::default() });
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        (s.tx, s.frame_size) = (Some(tx), (4, 4));
        s.push(4, 4, vec![0; 64]);
        s.stuck = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(60));
        s.push(4, 4, vec![0; 64]);
        assert!(s.running());
    }
}

/// Recording smoke test: a recording comes out as a movie in its codec with this system's encoders (VideoToolbox on
/// the Mac; elsewhere the graphics card's or FFmpeg's own). Skipped without FFmpeg.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod record_tests {
    use super::*;

    /// A recording started right after stopping one doesn't wait for that file to be finished (the show stood still
    /// meanwhile); quitting does.
    #[test]
    fn a_hap_recording_starts_while_the_last_one_finishes() {
        use std::time::{Duration, Instant};
        let file = |n: u8| std::env::temp_dir().join(format!("phosphor-hap-again-{n}-{}.mov", std::process::id())).to_string_lossy().to_string();
        let mut s = Streamer::new(StreamSettings { destination: Destination::File, file_path: file(2), file_format: FileFormat::Hap, fps: 30, ..Default::default() });
        for last in [1, 2] {
            // One that takes its time over its file: another one's, then this one's.
            let slow = std::thread::spawn(|| std::thread::sleep(Duration::from_millis(1500)));
            s.hap_writer = Some((slow, file(last)));
            let began = Instant::now();
            s.start(64, 64, 0.0).unwrap();
            assert!(began.elapsed() < Duration::from_millis(1000), "waited {:?}", began.elapsed());
            s.push(64, 64, vec![200; 64 * 64 * 4]);
            // Quitting waits for both.
            s.stop_and_wait();
            assert!(began.elapsed() >= Duration::from_millis(1400));
            assert!(std::fs::metadata(file(2)).unwrap().len() > 500, "{:?}", s.status());
            let _ = std::fs::remove_file(file(2));
        }
    }

    /// Flashes and beeps made at the same moment are at the same moment in the movie, also with a busy start and a
    /// show that stands still for a moment (the picture ran 0.2 to 0.4 s ahead, 2026-12-24). The show's own clock jumps
    /// while Phosphor starts: pictures nobody lost aren't made up for.
    #[test]
    fn picture_and_sound_of_a_recording_are_together() {
        let Some(ffmpeg) = ffmpeg_path() else { return };
        let path = std::env::temp_dir().join(format!("phosphor-sync-test-{}.mp4", std::process::id())).to_string_lossy().to_string();
        let (w, h) = (1920, 1080);
        let settings = StreamSettings { destination: Destination::File, file_path: path.clone(), fps: 30, height: 0, audio_device: -1, program_sound: true, ..Default::default() };
        let mut s = Streamer::new(settings);
        let clock = std::time::Instant::now();
        s.start(w, h, 0.0).unwrap();
        let from = clock.elapsed().as_secs_f64();
        let mut made = (from * 48_000.0) as usize;
        // On for a tenth of a second, half a second into each second.
        let on = |t: f64| (t - from).fract() >= 0.5 && (t - from).fract() < 0.6;
        let mut now = from;
        while now - from < 5.0 {
            if (2.7..3.1).contains(&(now - from)) {
                std::thread::sleep(std::time::Duration::from_millis(400));
                now = clock.elapsed().as_secs_f64();
            }
            let show = if now - from < 0.2 { now } else { now + 2.9 };
            if s.frame_due(show) {
                s.push(w, h, vec![if on(now) { 255 } else { 0 }; (w * h * 4) as usize]);
            }
            let upto = (now * 48_000.0) as usize;
            let mix: Vec<f32> = (made..upto).flat_map(|i| [if on(i as f64 / 48_000.0) { (i as f32 * 0.13).sin() * 0.8 } else { 0.0 }; 2]).collect();
            made = upto;
            crate::media::video::sound::give_program(&mix);
            std::thread::sleep(std::time::Duration::from_millis(8));
            now = clock.elapsed().as_secs_f64();
        }
        let dropped = s.shared.lock().unwrap().dropped;
        assert!(dropped == 0, "{dropped} pictures lost");
        s.stop_and_wait();
        let read = |args: &[&str]| crate::os::command(&ffmpeg).args(["-v", "error", "-i", &path]).args(args).arg("-").output().unwrap().stdout;
        let gray = read(&["-vf", "scale=1:1,format=gray", "-f", "rawvideo"]);
        let flashes: Vec<f64> = (1..gray.len()).filter(|&i| gray[i] > 128 && gray[i - 1] <= 128).map(|i| i as f64 / 30.0).collect();
        let sound: Vec<f32> = read(&["-ac", "1", "-ar", "48000", "-f", "f32le"]).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let loud: Vec<bool> = sound.chunks(48).map(|c| c.iter().any(|v| v.abs() > 0.2)).collect();
        let beeps: Vec<f64> = (50..loud.len()).filter(|&i| loud[i] && !loud[i - 50..i].contains(&true)).map(|i| i as f64 / 1000.0).collect();
        let _ = std::fs::remove_file(&path);
        assert!(flashes.len() >= 4 && beeps.len() >= 4, "flashes {flashes:?}, beeps {beeps:?}, {:?}", s.status());
        let (picture, heard) = (gray.len() as f64 / 30.0, sound.len() as f64 / 48_000.0);
        assert!((picture - heard).abs() < 0.3, "{picture:.2} s of picture, {heard:.2} s of sound");
        // (One beep may be late on a busy computer, 79 ms on GitHub's; the fault this is for shifts all of them.)
        let mut offs: Vec<f64> = flashes.iter().map(|f| beeps.iter().map(|b| b - f).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap() * 1000.0).collect();
        offs.sort_by(f64::total_cmp);
        let (typical, worst) = (offs[offs.len() / 2], offs[0].abs().max(offs[offs.len() - 1].abs()));
        assert!(typical.abs() < 60.0 && worst < 130.0, "the sound is {typical:.0} ms off, at worst {worst:.0} (flashes {flashes:.2?}, beeps {beeps:.2?})");
    }

    #[test]
    fn recordings_come_out_in_their_codec() {
        let Some(ffmpeg) = ffmpeg_path() else { return };
        let dir = std::env::temp_dir().join(format!("phosphor-record-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (w, h) = (320, 180);
        for (file, file_format, codec) in [("a.mp4", FileFormat::Auto, "h264"), ("b.mp4", FileFormat::Hevc, "hevc"), ("c.mov", FileFormat::Auto, "prores")] {
            let path = dir.join(file).to_string_lossy().to_string();
            let settings = StreamSettings { destination: Destination::File, file_path: path.clone(), file_format, fps: 30, height: 0, audio_device: -1, ..Default::default() };
            let mut s = Streamer::new(settings);
            s.offline = true; // every frame kept
            s.start(w, h, 0.0).unwrap();
            for i in 0..20u32 {
                s.push(w, h, vec![(i * 12) as u8; (w * h * 4) as usize]);
            }
            s.stop_and_wait();
            let probe = crate::os::command(&ffmpeg).args(["-hide_banner", "-i", &path]).output().unwrap();
            let text = String::from_utf8_lossy(&probe.stderr);
            assert!(text.contains(&format!("Video: {codec}")), "{file}: {text}\nstatus: {:?}", s.status());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;

    #[test]
    fn youtube_and_twitch_use_rtmps_when_secure() {
        assert_eq!(StreamSettings::rtmp_target(Destination::YouTube, "", "KEY", true).unwrap(), "rtmps://a.rtmps.youtube.com:443/live2/KEY");
        assert_eq!(StreamSettings::rtmp_target(Destination::Twitch, "", "KEY", true).unwrap(), "rtmps://live.twitch.tv:443/app/KEY");
        assert_eq!(StreamSettings::rtmp_target(Destination::YouTube, "", "KEY", false).unwrap(), "rtmp://a.rtmp.youtube.com/live2/KEY");
        assert_eq!(StreamSettings::rtmp_target(Destination::CustomRtmp, "rtmp://h/app/", "k", true).unwrap(), "rtmp://h/app/k");
        assert!(StreamSettings::rtmp_target(Destination::File, "", "", true).is_none());
    }

    #[test]
    fn extra_targets_follow_the_switches() {
        let mut s = StreamSettings { second_enabled: true, second_destination: Destination::Twitch, second_key: "T".into(), copy_enabled: true, copy_path: "/tmp/c.mp4".into(), ..Default::default() };
        let extra = s.extra_targets();
        assert_eq!(extra.len(), 2);
        assert_eq!(extra[0].0, "flv");
        assert_eq!(extra[1], ("mp4", "/tmp/c.mp4".to_string()));
        s.destination = Destination::File;
        assert!(s.extra_targets().is_empty(), "a recording to a file never goes out live, and needs no copy");
    }

    #[test]
    fn a_stream_key_is_never_shown() {
        let mut s = StreamSettings { destination: Destination::YouTube, stream_key: "secret-1".into(), second_enabled: true, second_key: "secret-2".into(), srt_url: "srt://h:9000?passphrase=secret-3".into(), rtmp_url: "rtmp://u:secret-4@h/app/secret-5".into(), ..Default::default() };
        for d in [Destination::YouTube, Destination::Twitch, Destination::CustomRtmp, Destination::Srt, Destination::Whip] {
            s.destination = d;
            let line = format!("{} · {} | {:?}", d.name(), s.target().1, s.extra_targets());
            let shown = s.hide_secrets(&line);
            assert!(!shown.contains("secret"), "{shown}");
        }
        s.destination = Destination::YouTube;
        assert_eq!(s.hide_secrets(&s.target().1), "rtmps://a.rtmps.youtube.com:443");
    }

    #[test]
    fn a_new_take_never_replaces_the_last() {
        let dir = tempfile_dir("takes");
        let at = |n: &str| dir.join(n).to_string_lossy().to_string();
        let mut s = StreamSettings { destination: Destination::File, file_path: at("a.mov"), ..Default::default() };
        s.next_take();
        assert_eq!(s.file_path, at("a.mov"), "nothing there yet: as typed");
        for n in ["a.mov", "a 2.mov", "copy.mp4"] {
            std::fs::write(at(n), "x").unwrap();
        }
        s.next_take();
        assert_eq!(s.file_path, at("a 3.mov"));
        std::fs::write(at("a 3.mov"), "x").unwrap();
        s.next_take();
        assert_eq!(s.file_path, at("a 4.mov"));
        let mut live = StreamSettings { copy_enabled: true, copy_path: at("copy.mp4"), ..Default::default() };
        live.next_take();
        assert_eq!(live.copy_path, at("copy 2.mp4"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn tempfile_dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("phosphor-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn running(settings: StreamSettings) -> (Streamer, std::sync::mpsc::Receiver<Msg>) {
        let mut s = Streamer::new(settings);
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        s.tx = Some(tx);
        s.frame_size = (640, 360);
        s.wanted = Some((640, 360));
        s.started = Some(0.0);
        (s, rx)
    }

    /// The canvas got another size: the badge said REC while no picture came in any more.
    #[test]
    fn a_new_canvas_size_ends_a_recording_and_reconnects_a_stream() {
        let (mut file, _rx) = running(StreamSettings { destination: Destination::File, ..Default::default() });
        file.canvas_size(640, 360, 1.0);
        file.canvas_size(1280, 720, 2.0);
        assert!(file.running(), "still being dragged");
        file.canvas_size(640, 360, 2.5);
        file.canvas_size(1280, 720, 4.0);
        file.canvas_size(1280, 720, 5.1);
        assert!(!file.running() && file.status().1);
        assert!(file.take_stopped().is_some() && file.take_stopped().is_none(), "told once");
        let (mut live, _rx) = running(StreamSettings::default());
        live.canvas_size(1280, 720, 2.0);
        live.canvas_size(1280, 720, 3.1);
        assert!(!live.running() && live.active());
        assert_eq!((live.wanted, live.started), (Some((1280, 720)), Some(0.0)));
    }

    /// The disk filled up: the button went back to Record without a word.
    #[test]
    fn a_recording_that_fails_says_so() {
        let (mut r, rx) = running(StreamSettings { destination: Destination::File, ..Default::default() });
        r.shared.lock().unwrap().log.push("No space left on device".into());
        drop(rx);
        r.push(640, 360, vec![]);
        assert_eq!(r.take_stopped().as_deref(), Some("No space left on device"));
    }

    #[test]
    fn hap_says_what_it_leaves_out() {
        for f in FileFormat::ALL {
            let s = StreamSettings { destination: Destination::File, file_format: f, ..Default::default() };
            assert_eq!(s.uses_sound(), f.hap().is_none(), "{f:?}");
        }
        let mov = StreamSettings { destination: Destination::File, file_path: "x.MOV".into(), ..Default::default() };
        assert!(mov.uses_sound() && !mov.uses_bitrate());
    }

    #[test]
    fn a_copys_path_goes_through_the_tee_whole() {
        assert_eq!(tee_slave("mp4", r"C:\Shows\a|b.mp4"), r"[f=mp4:onfail=ignore]C:\\Shows\\a\|b.mp4");
        assert!(tee_slave("flv", "rtmp://h/k").contains("attempt_recovery=1"));
        let all = tee_all("flv", "rtmp://one/k", &[("flv", "rtmp://two/k".into()), ("mp4", "copy.mp4".into())]);
        let at = |s: &str| all.find(s).unwrap();
        assert!(at("copy.mp4") < at("one") && at("one") < at("two"), "the copy is finished first: {all}");
    }
}
