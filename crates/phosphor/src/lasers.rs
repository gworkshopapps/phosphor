//! Laser output: finds the controller boxes lasers plug into (Ether Dream, IDN, LaserCube over the network, Helios
//! and LaserCube over USB, all through the `laser-dac` crate) and sends each projector its look while the lasers are
//! armed. Nothing is opened or sent until then: a project always opens dark (`Lasers::armed` isn't saved), and
//! disarming, Blackout and closing Phosphor stop every laser (a dropped session stops its laser).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use laser_dac::{Frame, FrameSession, FrameSessionConfig};
use phosphor_engine::laser::{LaserInputs, LaserPoint, Picture, project, projector_paths, trace, trace_source};
use phosphor_engine::{Lasers, ModInputs};

pub use phosphor_engine::laser::FPS;
/// Seconds between looks for controller boxes while the Lasers panel is open.
const SCAN_EVERY: f64 = 4.0;
/// Monitor keys for Video trace pictures: `FIRST_KEY + i` for the i-th source (up to `MAX_PICTURES`).
pub const FIRST_KEY: u8 = 240;
pub const MAX_PICTURES: usize = 8;
/// Video trace pictures: this wide (the height follows the canvas), read this many times a second.
const PICTURE_WIDTH: u32 = 128;
/// Traced image files: shrunk to fit this square (a little finer than video: they don't move).
const IMAGE_SIZE: u32 = 160;
const PICTURES_FPS: u32 = 25;

/// A controller box found on the network or USB.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: String,
}

struct Live {
    device: String,
    pps: u32,
    session: FrameSession,
    /// When it last got a look (`clock_ms`): `DarkWhenHeldUp` reads it.
    fed: Arc<AtomicU64>,
}

/// A laser that has had no new look for this long goes dark (its box repeats the last one for as long as it's asked
/// to). A held-up show must not leave a beam standing in the room, and Stop or Blackout pressed then must not wait.
const DARK_AFTER_MS: u64 = 500;

fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// The last thing every point passes on its way to the box, on the laser's own thread: dark while nothing new comes
/// (the graphics card stuck, Phosphor frozen, files being finished on the way out). Lights again with the next look.
struct DarkWhenHeldUp(Arc<AtomicU64>);

impl laser_dac::OutputFilter for DarkWhenHeldUp {
    fn filter(&mut self, points: &mut [laser_dac::LaserPoint], _: &laser_dac::OutputFilterContext) {
        if clock_ms().saturating_sub(self.0.load(Ordering::Relaxed)) > DARK_AFTER_MS {
            for p in points {
                (p.r, p.g, p.b, p.intensity) = (0, 0, 0, 0);
            }
        }
    }
}

impl Live {
    fn start(dac: laser_dac::Dac, device: String, pps: u32) -> Result<Self, String> {
        let fed = Arc::new(AtomicU64::new(clock_ms()));
        let config = FrameSessionConfig::new(pps).with_output_filter(Box::new(DarkWhenHeldUp(fed.clone())));
        let (session, _) = dac.start_frame_session(config).map_err(|e| e.to_string())?;
        session.control().arm().map_err(|e| e.to_string())?;
        Ok(Self { device, pps, session, fed })
    }

    fn send(&self, points: &[LaserPoint]) {
        self.fed.store(clock_ms(), Ordering::Relaxed);
        self.session.send_frame(Frame::new(points.iter().map(to_dac).collect()));
    }
}

#[derive(Default)]
pub struct LaserOut {
    found: Arc<Mutex<Vec<Device>>>,
    scanning: Arc<AtomicBool>,
    last_scan: f64,
    live: HashMap<u64, Live>,
    opening: HashMap<u64, Receiver<Result<Live, String>>>,
    /// When a projector last failed to open (tried again a little later).
    failed_at: HashMap<u64, f64>,
    /// What each projector is doing, for the panel ("sending", "can't open: …").
    pub status: HashMap<u64, String>,
    /// Laser files' frames (read off the UI thread when a look first uses them) and what went wrong reading any.
    files: Arc<Mutex<HashMap<String, Arc<Vec<Vec<phosphor_engine::ilda::Point>>>>>>,
    reading: Arc<Mutex<HashMap<String, Option<String>>>>,
    /// Traced image files (read off the UI thread when a shape first uses them), by path.
    images: Arc<Mutex<HashMap<String, Arc<Picture>>>>,
    /// Video trace pictures, by source, and the sources last asked for (in tag order).
    pictures: HashMap<u64, Arc<Picture>>,
    asked: Vec<u64>,
    /// When the Lasers panel last showed (its Designer traces pictures too).
    shown: Option<web_time::Instant>,
    pacer: crate::pacing::FramePacer,
    picture_pacer: crate::pacing::FramePacer,
}

impl LaserOut {
    /// Looks for controller boxes now and then (call while the Lasers panel shows). Off the UI thread.
    pub fn scan(&mut self, now: f64) {
        self.shown = Some(web_time::Instant::now());
        // (Every kind of controller is asked for on every network: not in a test copy.)
        if !crate::control::discovery::may_search() || now - self.last_scan < SCAN_EVERY || self.scanning.swap(true, Ordering::AcqRel) {
            return;
        }
        self.last_scan = now;
        let (found, scanning) = (self.found.clone(), self.scanning.clone());
        let _ = std::thread::Builder::new().name("phosphor-laser-scan".into()).spawn(move || {
            if let Ok(list) = laser_dac::list_devices() {
                *found.lock().unwrap() = list.into_iter().map(|d| Device { id: d.id, name: d.name, kind: d.kind.to_string() }).collect();
            }
            scanning.store(false, Ordering::Release);
        });
    }

    pub fn devices(&self) -> Vec<Device> {
        self.found.lock().unwrap().clone()
    }

    /// What looks draw from: the laser files and traced images `lasers` use, as read so far (files not read yet start
    /// reading, each once), and the latest Video trace pictures.
    pub fn inputs(&mut self, lasers: &Lasers) -> LaserInputs {
        for path in lasers.looks.iter().flat_map(|l| &l.shapes).filter(|s| s.kind == phosphor_engine::LaserShapeKind::Trace && !s.image.is_empty()).map(|s| &s.image) {
            if self.reading.lock().unwrap().contains_key(path) {
                continue;
            }
            self.reading.lock().unwrap().insert(path.clone(), None);
            let (path, images, reading) = (path.clone(), self.images.clone(), self.reading.clone());
            let _ = std::thread::Builder::new().name("phosphor-laser-image".into()).spawn(move || match crate::media::decode_still(&path) {
                Ok(img) => {
                    let rgba = img.thumbnail(IMAGE_SIZE, IMAGE_SIZE).to_rgba8();
                    let pic = Picture { width: rgba.width() as usize, height: rgba.height() as usize, rgba: rgba.into_raw() };
                    images.lock().unwrap().insert(path, Arc::new(pic));
                }
                Err(e) => {
                    reading.lock().unwrap().insert(path, Some(e));
                }
            });
        }
        for path in lasers.looks.iter().flat_map(|l| &l.shapes).filter(|s| s.kind == phosphor_engine::LaserShapeKind::File && !s.file.is_empty()).map(|s| &s.file) {
            if self.reading.lock().unwrap().contains_key(path) {
                continue;
            }
            self.reading.lock().unwrap().insert(path.clone(), None);
            let (path, files, reading) = (path.clone(), self.files.clone(), self.reading.clone());
            let _ = std::thread::Builder::new().name("phosphor-laser-file".into()).spawn(move || {
                match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| phosphor_engine::ilda::parse(&b)) {
                    Ok(frames) => {
                        files.lock().unwrap().insert(path, Arc::new(frames));
                    }
                    Err(e) => {
                        reading.lock().unwrap().insert(path, Some(e));
                    }
                }
            });
        }
        LaserInputs { files: self.files.lock().unwrap().clone(), pictures: self.pictures.clone(), images: self.images.lock().unwrap().clone() }
    }

    /// The pictures Video trace shapes need now (looks on armed projectors, and every look while the panel shows),
    /// as (source, width, height) monitors (keys `FIRST_KEY + i`), and whether to read them back this frame.
    pub fn pictures_wanted(&mut self, lasers: &Lasers, size: (u32, u32), now: f64) -> (Vec<(u64, u32, u32)>, bool) {
        let previewing = self.shown.is_some_and(|t| t.elapsed().as_secs_f32() < 0.5);
        let shows = |p: &phosphor_engine::LaserProjector, look: u64| {
            let is = |id: u64| lasers.look(id).is_some_and(|l| l.id == look);
            if p.zones.is_empty() { is(p.look) } else { p.zones.iter().any(|z| z.enabled && is(if z.look == 0 { p.look } else { z.look })) }
        };
        let in_use = |look: u64| previewing || lasers.armed && lasers.projectors.iter().any(|p| p.enabled && !p.test_pattern && shows(p, look));
        let mut sources: Vec<u64> = Vec::new();
        for s in lasers.looks.iter().filter(|l| in_use(l.id)).flat_map(|l| &l.shapes).filter(|s| s.enabled && s.kind == phosphor_engine::LaserShapeKind::Trace && s.image.is_empty()) {
            let src = trace_source(s);
            if !sources.contains(&src) && sources.len() < MAX_PICTURES {
                sources.push(src);
            }
        }
        self.pictures.retain(|src, _| sources.contains(src));
        self.asked = sources.clone();
        let h = (PICTURE_WIDTH * size.1 / size.0.max(1)).max(2);
        let due = !sources.is_empty() && self.picture_pacer.due(now, PICTURES_FPS);
        (sources.into_iter().map(|s| (s, PICTURE_WIDTH, h)).collect(), due)
    }

    /// A picture read back (monitor key `key`).
    pub fn give_picture(&mut self, key: u8, width: u32, height: u32, rgba: Vec<u8>) {
        if let Some(&src) = key.checked_sub(FIRST_KEY).and_then(|i| self.asked.get(i as usize)) {
            self.pictures.insert(src, Arc::new(Picture { width: width as usize, height: height as usize, rgba }));
        }
    }

    /// Why a laser file or traced image couldn't be read (None: fine, or still reading).
    pub fn file_error(&self, path: &str) -> Option<String> {
        self.reading.lock().unwrap().get(path).cloned().flatten()
    }

    /// A laser file or image was chosen (again): read it anew, whatever came of it before.
    pub fn forget_file(&mut self, path: &str) {
        self.reading.lock().unwrap().remove(path);
        self.files.lock().unwrap().remove(path);
        self.images.lock().unwrap().remove(path);
    }

    pub fn sending(&self) -> usize {
        self.live.len()
    }

    /// Every laser dark and closed, now. Called wherever the show may stand still for a while too: before a frame is
    /// left out, and first thing on the way out (files can take half a minute to finish).
    pub fn stop(&mut self) {
        if self.live.is_empty() && self.opening.is_empty() {
            return;
        }
        // (All dark first: closing one can wait on a box that doesn't answer.)
        for l in self.live.values() {
            let _ = l.session.control().disarm();
        }
        self.live.clear();
        self.opening.clear();
        self.status.clear();
    }

    /// Every frame: while armed, opens projectors' boxes (off the UI thread) and sends each its look at `t` seconds.
    /// `blackout` (0..1) dims every laser with the video (Blackout also disarms them: `Composition::step_blackout`).
    pub fn run(&mut self, lasers: &Lasers, t: f64, mods: &ModInputs, blackout: f32, now: f64) {
        if !lasers.armed {
            self.stop();
            return;
        }
        // Projectors that went, were switched off, or changed box or speed: close (reopened below).
        self.live.retain(|id, l| may_send(lasers, *id, &l.device, l.pps));
        self.status.retain(|id, _| lasers.projectors.iter().any(|p| p.id == *id && p.enabled && !p.device.is_empty()));
        self.live.retain(|id, l| {
            let alive = !l.session.is_finished();
            if !alive {
                self.status.insert(*id, "Lost the connection".into());
                self.failed_at.insert(*id, now);
            }
            alive
        });
        // Boxes that finished opening.
        let mut done = Vec::new();
        for (id, rx) in &self.opening {
            match rx.try_recv() {
                // Switched off or given another box while this one opened: closed again, nothing sent.
                Ok(Ok(live)) if !may_send(lasers, *id, &live.device, live.pps) => done.push((*id, None)),
                Ok(Ok(live)) => {
                    self.status.insert(*id, "Sending".into());
                    done.push((*id, Some(live)));
                }
                Ok(Err(e)) => {
                    if lasers.projectors.iter().any(|p| p.id == *id && p.enabled && !p.device.is_empty()) {
                        self.status.insert(*id, format!("Can't open it: {e}"));
                    }
                    self.failed_at.insert(*id, now);
                    done.push((*id, None));
                }
                Err(TryRecvError::Disconnected) => done.push((*id, None)),
                Err(TryRecvError::Empty) => {}
            }
        }
        for (id, live) in done {
            self.opening.remove(&id);
            if let Some(live) = live {
                self.live.insert(id, live);
            }
        }
        for p in lasers.projectors.iter().filter(|p| p.enabled && !p.device.is_empty()) {
            if self.live.contains_key(&p.id) || self.opening.contains_key(&p.id) || self.failed_at.get(&p.id).is_some_and(|at| now - at < 3.0) {
                continue;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let (device, pps) = (p.device.clone(), p.pps);
            self.status.insert(p.id, "Opening…".into());
            let _ = std::thread::Builder::new().name("phosphor-laser-open".into()).spawn(move || {
                let _ = tx.send(laser_dac::open_device(&device).map_err(|e| e.to_string()).and_then(|dac| Live::start(dac, device, pps)));
            });
            self.opening.insert(p.id, rx);
        }
        if self.live.is_empty() || !self.pacer.due(now, FPS) {
            return;
        }
        let master = lasers.master * (1.0 - blackout.clamp(0.0, 1.0));
        let inputs = self.inputs(lasers);
        for p in &lasers.projectors {
            let Some(live) = self.live.get(&p.id) else { continue };
            let points = frame_for(lasers, p, t, mods, master, &inputs);
            live.send(&points);
        }
    }
}

/// Light may go from projector `id` out of box `device` at `pps` points a second: it's on, and set to that box and speed.
fn may_send(lasers: &Lasers, id: u64, device: &str, pps: u32) -> bool {
    !device.is_empty() && lasers.projectors.iter().any(|p| p.id == id && p.enabled && p.device == device && p.pps == pps)
}

/// What projector `p` draws at `t` seconds: its look, its zones' looks or the test pattern, traced to fit its points a
/// second, then placed and dimmed.
pub fn frame_for(lasers: &Lasers, p: &phosphor_engine::LaserProjector, t: f64, mods: &ModInputs, master: f32, inputs: &LaserInputs) -> Vec<LaserPoint> {
    let paths = projector_paths(lasers, p, t, mods, inputs);
    project(&trace(&paths, (p.pps / FPS) as usize), p, master)
}

fn to_dac(p: &LaserPoint) -> laser_dac::LaserPoint {
    let c = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
    let [r, g, b] = p.rgb.map(c);
    laser_dac::LaserPoint::new(p.x, p.y, r, g, b, r.max(g).max(b))
}

#[cfg(test)]
mod keep_tests {
    use super::*;
    use phosphor_engine::LaserProjector;

    fn rig(enabled: bool, device: &str) -> Lasers {
        Lasers { armed: true, projectors: vec![LaserProjector { id: 1, enabled, device: device.into(), pps: 30_000, ..Default::default() }], ..Default::default() }
    }

    #[test]
    fn a_laser_only_sends_while_its_on_and_set_to_that_box() {
        assert!(may_send(&rig(true, "a"), 1, "a", 30_000));
        assert!(!may_send(&rig(false, "a"), 1, "a", 30_000));
        assert!(!may_send(&rig(true, "b"), 1, "a", 30_000));
        assert!(!may_send(&rig(true, ""), 1, "", 30_000));
        assert!(!may_send(&rig(true, "a"), 2, "a", 30_000));
    }

    #[test]
    fn a_laser_switched_off_stops_saying_sending() {
        let mut out = LaserOut::default();
        out.status.insert(1, "Sending".into());
        out.run(&rig(false, "a"), 0.0, &ModInputs::default(), 0.0, 0.0);
        assert!(out.status.is_empty());
        out.status.insert(1, "Sending".into());
        out.run(&rig(true, ""), 0.0, &ModInputs::default(), 0.0, 0.0);
        assert!(out.status.is_empty(), "no box chosen");
    }

    #[test]
    fn a_file_chosen_again_is_read_again() {
        let mut out = LaserOut::default();
        out.reading.lock().unwrap().insert("x.ild".into(), Some("damaged".into()));
        assert!(out.file_error("x.ild").is_some());
        out.forget_file("x.ild");
        assert!(out.file_error("x.ild").is_none() && !out.reading.lock().unwrap().contains_key("x.ild"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use laser_dac::backend::{BackendKind, DacBackend, FrameSwapBackend, Result, WriteOutcome};
    use laser_dac::device::{DacCapabilities, DacInfo, DacType, OutputModel};
    use std::time::{Duration, Instant};

    /// A box that notes when it was last sent light, and when it was last sent anything.
    struct Box_ {
        caps: DacCapabilities,
        on: bool,
        next: Instant,
        sent: Arc<Mutex<(Option<Instant>, Option<Instant>)>>,
        dark: Arc<AtomicU64>,
    }

    impl DacBackend for Box_ {
        fn dac_type(&self) -> DacType {
            DacType::Custom("Test".into())
        }
        fn caps(&self) -> &DacCapabilities {
            &self.caps
        }
        fn connect(&mut self) -> Result<()> {
            self.on = true;
            Ok(())
        }
        fn disconnect(&mut self) -> Result<()> {
            self.on = false;
            Ok(())
        }
        fn is_connected(&self) -> bool {
            self.on
        }
        fn stop(&mut self) -> Result<()> {
            Ok(())
        }
        fn set_shutter(&mut self, _open: bool) -> Result<()> {
            Ok(())
        }
    }

    impl FrameSwapBackend for Box_ {
        fn frame_capacity(&self) -> usize {
            4095
        }
        fn is_ready_for_frame(&mut self) -> bool {
            Instant::now() >= self.next
        }
        fn write_frame(&mut self, _pps: u32, points: &[laser_dac::LaserPoint]) -> Result<WriteOutcome> {
            let now = Instant::now();
            self.next = now + Duration::from_millis(10);
            let mut sent = self.sent.lock().unwrap();
            sent.1 = Some(now);
            if points.iter().any(|p| p.r | p.g | p.b | p.intensity != 0) {
                sent.0 = Some(now);
            } else {
                self.dark.fetch_add(1, Ordering::Relaxed);
            }
            Ok(WriteOutcome::Written)
        }
    }

    /// The show stands still (a stuck graphics card, a frozen window): the box goes on asking for points, and gets
    /// dark ones. The next look lights it again; `stop` darkens it at once.
    #[test]
    fn a_laser_goes_dark_when_the_show_stands_still() {
        let caps = DacCapabilities { output_model: OutputModel::UsbFrameSwap, ..Default::default() };
        let sent = Arc::new(Mutex::new((None, None)));
        let dark = Arc::new(AtomicU64::new(0));
        let backend = Box_ { caps: caps.clone(), on: false, next: Instant::now(), sent: sent.clone(), dark: dark.clone() };
        let dac = laser_dac::Dac::new(DacInfo::new("test", "Test", DacType::Custom("Test".into()), caps), BackendKind::frame_swap(Box::new(backend)).unwrap());
        let live = Live::start(dac, "test".into(), 30_000).unwrap();
        let look = vec![LaserPoint { x: 0.0, y: 0.0, rgb: [1.0; 3] }; 300];
        let lit_lately = || sent.lock().unwrap().0.is_some_and(|t: Instant| t.elapsed() < Duration::from_millis(80));
        let feed = |live: &Live| {
            for _ in 0..30 {
                live.send(&look);
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        feed(&live);
        assert!(lit_lately(), "a look sent is a look drawn");
        // The same look over and over, and a show that stutters: not one dark frame.
        let before = dark.load(Ordering::Relaxed);
        for _ in 0..6 {
            live.send(&look);
            std::thread::sleep(Duration::from_millis(300));
        }
        assert_eq!(dark.load(Ordering::Relaxed), before, "a stutter doesn't blink");
        std::thread::sleep(Duration::from_millis(DARK_AFTER_MS + 300));
        assert!(!lit_lately(), "nothing new for a while: dark");
        assert!(sent.lock().unwrap().1.is_some_and(|t| t.elapsed() < Duration::from_millis(80)), "the box is still being served");
        feed(&live);
        assert!(lit_lately(), "and lit again with the next look");
        let mut out = LaserOut::default();
        out.live.insert(1, live);
        out.stop();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!lit_lately() && out.sending() == 0, "stopped");
    }
}
