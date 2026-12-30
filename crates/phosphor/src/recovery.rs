//! Crash recovery. While Phosphor runs it keeps a rolling snapshot of the show and a "running"
//! marker. A tiny watchdog process (no window) reopens the app if it dies without a normal quit,
//! and the next launch restores the snapshot: project, layout, output windows on their screens,
//! session and audio input.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::panels::Tab;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputWindowState {
    pub id: u64,
    pub open: bool,
    pub display: Option<u32>,
    pub fullscreen: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    /// Shared with the UI thread (`State::shared_comp`): handing it to the writer copies nothing while it's unchanged.
    pub comp: Option<std::sync::Arc<phosphor_engine::Composition>>,
    pub dock: Option<serde_json::Value>,
    pub detached: Vec<Tab>,
    pub outputs: Vec<OutputWindowState>,
    pub session: bool,
    pub audio_open: bool,
    pub audio_device: Option<String>,
    pub streaming: bool,
    pub selected: Option<u64>,
    /// (layer, seconds) for each playing video, so it resumes where it was.
    #[serde(default)]
    pub video_positions: Vec<(u64, f64)>,
    /// What the project in here belongs to (None: written by 0.5.77 or older, which left it to the settings). Those are
    /// written every few minutes, this every two seconds: after a crash the show just opened came back under the name
    /// of the one before it, and Save wrote it over that one's file.
    pub of: Option<ProjectOf>,
}

/// The file and account copy a project was opened from or saved to, and whether it has changes not saved there.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectOf {
    pub path: Option<String>,
    /// The account's id and name of it.
    pub cloud: Option<(String, String)>,
    pub edited: bool,
    /// It's the project of the Phosphor this one follows, not one of this computer's own.
    pub led: bool,
}

/// A snapshot from its text. The project goes through `Composition::from_json`, like one from a file (older ones are
/// brought up to date, lost numbers put right).
fn read_snapshot(text: &str) -> Option<Snapshot> {
    let mut tree: serde_json::Value = serde_json::from_str(text).ok()?;
    let comp = tree.get_mut("comp").map(serde_json::Value::take).filter(|c| !c.is_null());
    let mut snap: Snapshot = serde_json::from_value(tree).ok()?;
    snap.comp = comp.and_then(|c| phosphor_engine::Composition::from_json(&c.to_string()).ok()).map(std::sync::Arc::new);
    Some(snap)
}

fn dir() -> Option<PathBuf> {
    crate::show::storage_dir()
}

fn snapshot_path() -> Option<PathBuf> {
    dir().map(|d| copies::snapshot_of(&d, copies::number()))
}

// Each running copy has its own marker and heartbeat, named by its process id: two copies open at once (say an old one
// from a disk image next to the updated one) shared one heartbeat, so one copy's watchdog judged the other and restarted
// the old version over and over (reports 2026-11-22). Up to 0.5.17 these were "running.lock" and "heartbeat".
pub(crate) fn lock_path(pid: u32) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("running-{pid}.lock")))
}

fn heartbeat_path(pid: u32) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("heartbeat-{pid}")))
}

/// The note that says work is in hand (`busy`).
fn busy_path(pid: u32) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("busy-{pid}")))
}

mod busy;
pub use busy::busy;
pub mod copies;
pub mod last_end;
pub mod safe_start;

/// Keeps a project (its JSON) as a file of its own in the settings folder's Recovered folder: work that would be lost
/// otherwise. None = it couldn't be written.
pub fn keep_project(name: &str, json: &[u8]) -> Option<PathBuf> {
    keep_in(&dir()?.join("Recovered"), name, unix_now(), json)
}

fn keep_in(folder: &std::path::Path, name: &str, now: u64, json: &[u8]) -> Option<PathBuf> {
    std::fs::create_dir_all(folder).ok()?;
    let file: String = name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c }).take(80).collect();
    let stem = format!("{file} {}", crate::backups::stamp(now));
    // (Two of one name in one second: neither replaces the other.)
    let copy = (1..100).map(|k| folder.join(if k == 1 { format!("{stem}.phosphor") } else { format!("{stem} ({k}).phosphor") })).find(|p| !p.exists())?;
    crate::project_files::write_whole(&copy, json).ok()?;
    Some(copy)
}

/// What the last run left (`begin_session`).
pub enum LastRun {
    /// It ended with a normal quit (or there was none).
    Quit,
    /// It ended some other way: its show comes back.
    Ended(Box<Snapshot>),
    /// It ended the same way again and again: its show is left out, and Phosphor asks.
    LeftOut(safe_start::SafeStart),
}

/// This run's marker, kept open and locked for as long as Phosphor runs: the system lets go of the lock the moment the
/// process ends, however it ends. (A process id alone can't say "still running": after a restart of the computer
/// another program gets the same number.)
static SESSION_LOCK: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);

/// Is this marker's copy of Phosphor still running (does it hold the lock)?
fn held(lock: &std::path::Path) -> bool {
    let Ok(f) = std::fs::File::open(lock) else { return false };
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(_)) => false,
    }
}

/// Markers left by runs that are no longer running (crashed, or killed): nobody holds them. The old shared
/// "running.lock" counts too.
fn stale_locks(dir: &std::path::Path, held: impl Fn(&std::path::Path) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "running.lock" {
                return true;
            }
            name.starts_with("running-") && name.ends_with(".lock") && !held(p)
        })
        .collect()
}

/// Seconds without a heartbeat (while the watchdog itself was awake) before Phosphor counts as frozen.
const FROZEN_AFTER: f64 = 20.0;

/// The same for a Phosphor that draws on the processor (no graphics card driver: about a frame a second, some taking
/// many seconds). Ended after 20 s, it was restarted four times in half an hour and each restart was as slow (report
/// 2026-12-12, Windows' Basic Render Driver); it only counts as frozen after two minutes.
const FROZEN_AFTER_SLOW: f64 = 120.0;

/// The same wait goes to a computer that crawls: a frame that took this many seconds, within the last
/// `CRAWLED_LATELY`. Two reports from one PC (2026-12-13, Intel UHD, frames of 4 to 17 s, the first one starting up)
/// were each ended after 20 s, and the copy that came back was as slow.
const CRAWL: f64 = 3.0;
const CRAWLED_LATELY: f64 = 60.0;

/// The heartbeat's last word when the picture is drawn by the processor, or frames have been taking seconds.
const SLOW_MARK: &str = ", slow drawing";

/// How long this Phosphor may go without a heartbeat, from what its last one said.
fn frozen_after(last_beat: Option<&str>) -> f64 {
    if last_beat.is_some_and(|b| beat_state(b).ends_with(SLOW_MARK)) { FROZEN_AFTER_SLOW } else { FROZEN_AFTER }
}

/// Written once a second by the render loop (which keeps running even when the window is
/// hidden); the watchdog restarts Phosphor if it stops.
#[derive(Default)]
pub struct Heartbeat {
    last: f64,
    count: u64,
    /// The control window's state at the last frame (minimized, focused, occluded, fullscreen) and the outputs open:
    /// written with each beat, so when drawing stops the watchdog can say what the window was doing.
    pub window: [Option<bool>; 4],
    pub outputs: usize,
    /// The picture is drawn by the processor: the watchdog waits longer before it calls a stall a freeze.
    pub slow: bool,
    /// When a frame last took `CRAWL` seconds or more (None = never).
    crawled: Option<f64>,
}

impl Heartbeat {
    pub fn beat(&mut self, now: f64) {
        if now - self.last < 1.0 {
            return;
        }
        if self.count > 0 && now - self.last >= CRAWL {
            self.crawled = Some(now);
        }
        self.last = now;
        self.count += 1;
        #[cfg(any(unix, windows))]
        crate::crash_signals::frame();
        if let Some(p) = heartbeat_path(std::process::id()) {
            let _ = write_in_place(&p, &format!("{} {}", self.count, self.state()));
        }
    }

    /// "window minimized=no focused=yes occluded=? fullscreen=no, 1 output open"
    fn state(&self) -> String {
        let f = |b: Option<bool>| match b {
            Some(true) => "yes",
            Some(false) => "no",
            None => "?",
        };
        let [m, foc, occ, full] = self.window;
        let crawling = self.crawled.is_some_and(|at| self.last - at < CRAWLED_LATELY);
        let slow = if self.slow || crawling { SLOW_MARK } else { "" };
        format!("window minimized={} focused={} occluded={} fullscreen={}, {} outputs open{slow}", f(m), f(foc), f(occ), f(full), self.outputs)
    }
}

/// Bytes a heartbeat always takes (padded with spaces).
const BEAT_LEN: usize = 160;

/// Writes the heartbeat over the file that's there, always the same length, never truncating it first: on a full disk
/// a new or truncated file can't be written, so the beat stopped and a Phosphor that was drawing fine was ended as
/// frozen (report 2026-12-04, 0.5.42; checked on a full disk image: overwriting in place still works).
fn write_in_place(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    f.write_all(format!("{text:<BEAT_LEN$}").as_bytes())
}

/// What the last heartbeat said about the window ("" for an old-style heartbeat).
fn beat_state(beat: &str) -> &str {
    beat.trim_end().split_once(' ').map_or("", |(_, rest)| rest)
}

fn crashes_path() -> Option<PathBuf> {
    dir().map(|d| d.join("crashes.txt"))
}

pub fn crash_log_path() -> Option<PathBuf> {
    dir().map(|d| d.join("crash.log"))
}

fn reported_path() -> Option<PathBuf> {
    dir().map(|d| d.join("crash-reported"))
}

/// How old a crash.log entry may be to go into a crash report on a computer that has no "reported up to" mark yet.
const FRESH_SECS: u64 = 7 * 24 * 3600;

/// The part of crash.log a crash report hasn't carried yet: everything after `reported` bytes (a log that's shorter
/// was started again: all of it); with no mark, the entries of the last week. (A run that ends without a panic or a
/// freeze logs nothing: its report used to carry the end of the log anyway, so a weeks-old crash read as today's;
/// report 2026-11-24.)
fn unreported(log: &str, reported: Option<usize>, now: u64) -> &str {
    match reported {
        Some(n) if n <= log.len() && log.is_char_boundary(n) => &log[n..],
        Some(_) => log,
        None => {
            let mut at = 0;
            for line in log.split_inclusive('\n') {
                let stamp = line.strip_prefix('[').and_then(|l| l.split_once(']')).and_then(|(t, _)| t.parse::<u64>().ok());
                if stamp.is_some_and(|t| t + FRESH_SECS >= now) {
                    return &log[at..];
                }
                at += line.len();
            }
            ""
        }
    }
}

/// What crash.log gained since the last crash report (empty = nothing new).
pub fn unreported_crash_log() -> String {
    let Some(log) = crash_log_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return String::new() };
    let reported = reported_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| t.trim().parse().ok());
    unreported(&log, reported, unix_now()).to_string()
}

/// Seconds since the last frame within which an end from outside counts as ending a running Phosphor.
const LIVE_SECS: u64 = 2;

/// Is everything in this part of crash.log an end asked for from outside (SIGTERM) while Phosphor was still drawing?
/// One computer sent 36 such reports in two and a half hours (2026-11-29): these are held to one a day
/// (`live_end_may_report`). An end after frames had stopped is always reported.
pub fn only_live_ends(part: &str) -> bool {
    let mut lines = part.lines().peekable();
    let mut ends = 0;
    while let Some(line) = lines.next() {
        if !line.starts_with('[') {
            continue;
        }
        if !line.contains("] ended by SIGTERM") {
            return false;
        }
        let ago = lines.peek().and_then(|l| l.trim().strip_prefix("last frame: ")).and_then(|l| l.split(' ').next()).and_then(|n| n.parse::<u64>().ok());
        if !ago.is_some_and(|s| s <= LIVE_SECS) {
            return false;
        }
        ends += 1;
    }
    ends > 0
}

/// What crash.log says when Windows ended Phosphor by shutting down, restarting or signing out
/// (`crash_signals::windows::SESSION_END` writes it).
const SESSION_END: &str = "] ended by Windows shutting down";

/// Ctrl+C in the terminal Phosphor was started from, or that window closed (`crash_signals::windows::exit_words`).
const CONSOLE_END: &str = "(0xC000013A)";

/// The drive or disk image Phosphor ran from was ejected (Mac: `crash_signals::drive::WENT`).
const DRIVE_WENT: &str = "] ended: the drive or disk image Phosphor was running from went away";

/// Seconds around that within which an end nobody explained is the same one, seen from the next start (report #520).
const SAME_END: u64 = 120;

/// When a line of crash.log was written (None: not the first line of an entry).
fn stamp(line: &str) -> Option<u64> {
    line.strip_prefix('[')?.split_once(']')?.0.parse().ok()
}

/// Did the drive Phosphor ran from go away around `at`?
fn drive_went_around(log: &str, at: u64) -> bool {
    log.lines().filter(|l| l.contains(DRIVE_WENT)).filter_map(stamp).any(|t| t.abs_diff(at) <= SAME_END)
}

/// The computer being switched off or restarted on a Mac or Linux: told to end while still drawing, and started again
/// since (`booted`, when it is known). It may take a while to go: then the next start has added what it found.
fn went_with_the_computer(line: &str, ago: Option<u64>, booted: Option<u64>) -> bool {
    let at = stamp(line);
    line.contains("] ended by SIGTERM") && ago.is_some_and(|s| s <= LIVE_SECS) && at.zip(booted).is_some_and(|(at, b)| b > at)
}

/// Is everything in this part of crash.log somebody ending Phosphor from outside, knowingly or not: Windows ending the
/// session, the drive it ran from ejected (report #520), or Ctrl+C while it was still drawing (reports #459 to #464)? That isn't a crash and is never reported (the show still comes
/// back at the next start). Ctrl+C after the frames had stopped is a stuck window given up on: reported.
pub fn only_session_ends(part: &str) -> bool {
    only_session_ends_since(part, last_end::booted_at())
}

fn only_session_ends_since(part: &str, booted: Option<u64>) -> bool {
    let mut lines = part.lines().peekable();
    let mut ends = 0;
    let mut off = false;
    while let Some(line) = lines.next() {
        if !line.starts_with('[') {
            continue;
        }
        let ago = lines.peek().and_then(|l| l.trim().strip_prefix("last frame: ")).and_then(|l| l.split(' ').next()).and_then(|n| n.parse::<u64>().ok());
        if off && line.contains("] ended together with the computer: it was started again since") {
            continue; // the same end, seen from the next start (report #508)
        }
        if line.contains("] ended without a word") && stamp(line).is_some_and(|at| drive_went_around(part, at)) {
            continue;
        }
        off = went_with_the_computer(line, ago, booted);
        if !off && !line.contains(SESSION_END) && !line.contains(DRIVE_WENT) && !(line.contains(CONSOLE_END) && ago.is_some_and(|s| s <= LIVE_SECS)) {
            return false;
        }
        ends += 1;
    }
    ends > 0
}

fn live_end_path() -> Option<PathBuf> {
    dir().map(|d| d.join("live-end-reported"))
}

/// Was a report of that kind sent in the last day (`last` = when, in seconds)?
fn within_a_day(last: Option<u64>, now: u64) -> bool {
    last.is_some_and(|t| now.saturating_sub(t) < 24 * 3600)
}

/// May a report go for an end from outside while Phosphor was still drawing? One a day from a computer: such an
/// end is often someone giving up on a window that stopped answering while frames were still drawn (a user said
/// so, 2026-11-30), so it's worth knowing about, but one computer sent 36 in an evening. Asking counts as sending.
pub fn live_end_may_report() -> bool {
    let Some(mark) = live_end_path() else { return true };
    let last = std::fs::read_to_string(&mark).ok().and_then(|t| t.trim().parse().ok());
    let now = unix_now();
    if within_a_day(last, now) {
        return false;
    }
    let _ = std::fs::write(mark, now.to_string());
    true
}

/// A crash report was made: the next one starts after what crash.log holds now.
pub fn mark_crash_log_reported() {
    if let (Some(mark), Some(log)) = (reported_path(), crash_log_path()) {
        let len = std::fs::metadata(log).map_or(0, |m| m.len());
        let _ = std::fs::write(mark, len.to_string());
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Marks this run as live, and says how the previous one ended.
pub fn begin_session() -> LastRun {
    begin().unwrap_or(LastRun::Quit)
}

fn begin() -> Option<LastRun> {
    let lock = lock_path(std::process::id())?;
    let _ = std::fs::create_dir_all(lock.parent()?);
    // Another copy that's still running isn't a crash; a marker whose run is gone is. (One whose place another copy
    // takes, or nobody has taken yet, is left for that: `copies`.)
    let stale = copies::begin(lock.parent()?, &lock);
    let unclean = !stale.is_empty();
    // (A marker is written once, when its run starts.)
    let started = |p: &PathBuf| p.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
    let started = unclean.then(|| stale.iter().filter_map(started).max().unwrap_or(0));
    // (Before the heartbeats of runs that are gone are taken away below.)
    let last_beat = last_end::last_beat(&stale);
    // (The same process number twice: this run's own marker, written anew below.)
    for old in stale.iter().filter(|old| **old != lock) {
        copies::forget(old);
    }
    // Heartbeats of runs that are gone (their watchdog normally removes them), and the old shared one.
    if let Ok(entries) = std::fs::read_dir(lock.parent()?) {
        for p in entries.flatten().map(|e| e.path()) {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let gone = name == "heartbeat" || name.strip_prefix("heartbeat-").and_then(|n| n.parse::<u32>().ok()).is_some_and(|pid| !lock_path(pid).is_some_and(|l| held(&l)));
            if gone {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(true).write(true).read(true).open(&lock) {
        let _ = f.try_lock();
        *SESSION_LOCK.lock().unwrap() = Some(f);
    }
    if let Some(last) = last_beat {
        last_end::look(last);
    }
    // (An exported show always comes back: nobody may be there to ask.)
    if crate::show::bundled().is_none()
        && let Some(safe) = safe_start::begin(started)
    {
        return Some(LastRun::LeftOut(safe));
    }
    if !unclean {
        return None;
    }
    read_snapshot(&std::fs::read_to_string(snapshot_path()?).ok()?).map(|s| LastRun::Ended(Box::new(s)))
}

/// The project in the snapshot the last run left (whatever way it ended): the app's settings leave it out while the
/// snapshot holds it (`Saver::holds_project`).
pub fn last_project() -> Option<phosphor_engine::Composition> {
    project_in(&std::fs::read_to_string(snapshot_path()?).ok()?)
}

/// The project in a snapshot's text, read the way a project file is (`Composition::from_json`: older formats brought
/// up to date, groups tidied, the id counter past every id), as the settings' copy was.
fn project_in(snapshot: &str) -> Option<phosphor_engine::Composition> {
    let mut snap: serde_json::Value = serde_json::from_str(snapshot).ok()?;
    let comp = snap.get_mut("comp")?.take();
    if comp.is_null() {
        return None;
    }
    phosphor_engine::Composition::from_json(&comp.to_string()).ok()
}

/// The last run's project when this Phosphor can't read it (an older one started after a newer one, or a damaged
/// file): put aside in Recovered before the first snapshot of this run goes over it. Where it is now.
pub fn keep_unreadable() -> Option<PathBuf> {
    let text = std::fs::read_to_string(snapshot_path()?).ok()?;
    keep_in(&dir()?.join("Recovered"), "Not opened", unix_now(), unreadable(&text)?.as_bytes())
}

/// The project in a snapshot's text when it's there and can't be read (the whole text when even that can't be told).
fn unreadable(snapshot: &str) -> Option<String> {
    if snapshot.trim().is_empty() || project_in(snapshot).is_some() {
        return None;
    }
    match serde_json::from_str::<serde_json::Value>(snapshot) {
        Ok(snap) => snap.get("comp").filter(|c| !c.is_null()).map(|c| c.to_string()),
        Err(_) => Some(snapshot.to_string()),
    }
}

#[cfg(test)]
#[test]
fn a_project_that_cant_be_read_is_put_aside() {
    let good = serde_json::to_string(&Snapshot { comp: Some(std::sync::Arc::new(phosphor_engine::Composition::default())), ..Default::default() }).unwrap();
    assert_eq!(unreadable(&good), None, "read as it is");
    assert_eq!(unreadable(""), None);
    assert_eq!(unreadable(r#"{"comp":null,"session":true}"#), None, "there was none");
    assert_eq!(unreadable(r#"{"comp":{"layers":"from the future"}}"#).as_deref(), Some(r#"{"layers":"from the future"}"#));
    let half = &good[..good.len() / 2];
    assert_eq!(unreadable(half).as_deref(), Some(half));
}

/// Whose project that is.
pub fn last_of() -> Option<ProjectOf> {
    let mut snap: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(snapshot_path()?).ok()?).ok()?;
    serde_json::from_value(snap.get_mut("of")?.take()).ok()
}

/// The snapshot left by the last run, whatever way it ended (a normal quit writes one too): to reopen as it was.
pub fn last_snapshot() -> Option<Snapshot> {
    read_snapshot(&std::fs::read_to_string(snapshot_path()?).ok()?)
}

/// A normal quit: the watchdog won't relaunch and the next start won't restore.
/// Phosphor ends itself to start again (the graphics device was lost): said in crash.log, so the watchdog's restart
/// and the report afterwards tell what happened.
/// How many graphics card resets crash.log holds from the last `within` seconds (before this one is noted).
pub fn recent_device_losses(within: u64) -> usize {
    let Some(log) = crash_log_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return 0 };
    device_losses_since(&log, unix_now().saturating_sub(within))
}

fn device_losses_since(log: &str, since: u64) -> usize {
    log.lines()
        .filter(|l| l.contains("graphics device lost"))
        .filter_map(|l| l.strip_prefix('[')?.split(']').next()?.trim().parse::<u64>().ok())
        .filter(|t| *t >= since)
        .count()
}

pub fn note_restart(why: &str, detail: &str) {
    let detail = if detail.is_empty() { String::new() } else { format!("  {detail}\n") };
    log_line(&format!("[{}] {why}; restarting to draw again\n{detail}", unix_now()));
}

pub fn end_session() {
    let pid = std::process::id();
    *SESSION_LOCK.lock().unwrap() = None;
    if let Some(marker) = lock_path(pid) {
        copies::end(&marker);
    }
    for p in [heartbeat_path(pid), busy_path(pid)].into_iter().flatten() {
        let _ = std::fs::remove_file(p);
    }
}

/// Writes this copy's snapshot now, on this thread (it ends without quitting and starts again).
pub fn write_now(json: &str) {
    if let Some(p) = snapshot_path() {
        let _ = crate::project_files::write_whole(&p, json);
    }
}

/// Writes the snapshot every couple of seconds when something changed. The UI thread only hands over the project it
/// shares (a copy only when it changed since the last time); one writer thread of its own turns it into text, compares
/// it with the last and writes it whole (never two at once).
#[derive(Default)]
pub struct Saver {
    last_time: f64,
    worker: Option<(std::sync::mpsc::SyncSender<Snapshot>, std::thread::JoinHandle<()>)>,
    /// Where it writes (None = `snapshot_path`; tests give their own).
    to: Option<PathBuf>,
    /// The file on disk holds the project as of the last write, and that write went through (a failed one clears it).
    written: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Saver {
    pub fn due(&self, now: f64) -> bool {
        now - self.last_time >= 2.0
    }

    pub fn save(&mut self, now: f64, snapshot: Snapshot) {
        self.last_time = now;
        if self.worker.is_none() {
            let Some(path) = self.to.clone().or_else(snapshot_path) else { return };
            // (No room to queue: a copy is only taken while the writer waits, so the newest one is what gets written.)
            let (tx, rx) = std::sync::mpsc::sync_channel::<Snapshot>(0);
            let written = self.written.clone();
            let Ok(handle) = std::thread::Builder::new().name("recovery-snapshot".into()).spawn(move || {
                let mut last = String::new();
                while let Ok(snap) = rx.recv() {
                    let Ok(json) = serde_json::to_string(&snap) else {
                        written.store(false, std::sync::atomic::Ordering::Relaxed);
                        continue;
                    };
                    if json != last {
                        let ok = crate::project_files::write_whole(&path, &json).is_ok();
                        written.store(ok && snap.comp.is_some(), std::sync::atomic::Ordering::Relaxed);
                        // (A failed write is tried again with the next snapshot, even if nothing changed.)
                        last = if ok { json } else { String::new() };
                    }
                }
            }) else {
                return;
            };
            self.worker = Some((tx, handle));
        }
        // Still writing the last one: this one is skipped (the next comes in two seconds).
        if let Some((tx, _)) = &self.worker {
            let _ = tx.try_send(snapshot);
        }
    }

    /// The snapshot on disk holds the project, freshly (written within the last couple of seconds, the last write
    /// went through): the app's settings needn't carry a second copy (`save_settings`). False until the first write.
    pub fn holds_project(&self) -> bool {
        self.worker.is_some() && self.written.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Lets the writer finish what it has and stop (before the last snapshot is written on quit).
    pub fn finish(&mut self) {
        if let Some((tx, handle)) = self.worker.take() {
            drop(tx);
            let _ = handle.join();
        }
    }
}

/// Starts the watchdog for this process (a second copy of the binary with `--watchdog <pid>`): its process number.
pub fn spawn_watchdog() -> Option<u32> {
    let exe = std::env::current_exe().ok()?;
    let started = crate::os::command(exe)
        .args(["--watchdog", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    started.ok().map(|c| c.id())
}

/// The watchdog: waits for `pid` to exit, or to freeze (no heartbeat for `FROZEN_AFTER`
/// seconds, in which case it's killed). If it went without a clean quit, reopens Phosphor
/// (unless it has crashed more than `safe_start::LOOP` times in the last 2 minutes, to avoid a crash loop).
pub fn run_watchdog(pid: u32) {
    // Windows: a handle held from the start keeps the process's exit code readable after it's gone (how it ended).
    #[cfg(windows)]
    let held = Held::open(pid);
    let mut last_beat: Option<String> = None;
    let mut stale = 0.0f64;
    let mut noted_idle = false;
    // The last look at a stalled Phosphor couldn't see where it was (no new beat since).
    let mut looked_blind = false;
    let mut tick = std::time::Instant::now();
    let mut wall = std::time::SystemTime::now();
    let mut grace_until: Option<std::time::Instant> = None;
    // When the last new heartbeat was seen: how long before the end the last frame was.
    let mut beat_seen: Option<std::time::Instant> = None;
    // The last note of work in hand, and how long it has kept a Phosphor that draws nothing from being ended.
    let mut last_busy: Option<String> = None;
    let mut busy_for = 0.0f64;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(700));
        // Only count time we were awake ourselves: after the Mac sleeps, a stale heartbeat isn't a freeze.
        let dt = tick.elapsed().as_secs_f64();
        tick = std::time::Instant::now();
        // Just woke (the wall clock jumped while our own clock, which stops in sleep, didn't): the first frames after a
        // wake can take many seconds while memory comes back (reports 2026-11-22: 9 to 38 s frames overnight on an
        // Intel Mac, then restarted as "frozen"). A minute's grace before a stale heartbeat counts again.
        let wall_dt = wall.elapsed().map_or(dt, |d| d.as_secs_f64());
        wall = std::time::SystemTime::now();
        if woke(wall_dt, dt) {
            grace_until = Some(tick + std::time::Duration::from_secs(WAKE_GRACE));
            stale = 0.0;
        }
        let in_grace = grace_until.is_some_and(|g| tick < g);
        let alive = process_alive(pid);
        if alive {
            let beat = heartbeat_path(pid).and_then(|p| std::fs::read_to_string(p).ok());
            if beat.is_some() && beat != last_beat {
                last_beat = beat;
                beat_seen = Some(tick);
                stale = 0.0;
                noted_idle = false;
                looked_blind = false;
                busy_for = 0.0;
            } else if last_beat.is_some() && dt < 2.0 && !in_grace {
                stale += dt;
            }
            // Work in hand (a save being written, Quit finishing its files): not frozen, and never ended under it.
            let now_busy = busy_path(pid).and_then(|p| std::fs::read_to_string(p).ok());
            let moved = now_busy.is_some() && now_busy != last_busy;
            last_busy = now_busy;
            if moved {
                busy_for += dt;
                if busy::spares(moved, busy_for) {
                    stale = 0.0;
                }
            }
            let frozen_after = frozen_after(last_beat.as_deref());
            if stale < frozen_after {
                continue;
            }
            // Frozen: write down where it's stuck (for the report), then end it so it can be reopened with the last
            // settings.
            let stuck = stuck_at(pid);
            // Looking takes a second: a beat that came meanwhile means it's drawing again.
            let beat_moved = heartbeat_path(pid).and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|b| Some(&b) != last_beat.as_ref());
            match verdict(beat_moved, &stuck, looked_blind) {
                Verdict::Alive => {
                    // The next turn takes the new beat (and clears the counters).
                    continue;
                }
                // Not stuck: the main thread is waiting for events (nothing of Phosphor's own running), it just isn't
                // drawing frames. Ending it would only lose the show (reports 2026-11-22: five restarts in ten minutes
                // of an idle Phosphor). Noted once, left running.
                Verdict::Idle => {
                    if !noted_idle {
                        noted_idle = true;
                        let last = last_beat.as_deref().map(beat_state).filter(|s| !s.is_empty()).map_or(String::new(), |s| format!(" (last frame: {s})"));
                        log_line(&format!("[{}] no frames for {frozen_after} s, but not stuck (waiting for events): left running{last}\n", unix_now()));
                    }
                    stale = 0.0;
                    continue;
                }
                Verdict::LookAgain => {
                    let why = stuck.as_ref().err().map_or("", |e| e.as_str());
                    log_line(&format!("[{}] no frames for {frozen_after} s and couldn't see where ({why}): looking again in {frozen_after} s\n", unix_now()));
                    looked_blind = true;
                    stale = 0.0;
                    continue;
                }
                Verdict::Frozen => {}
            }
            let mut at = match &stuck {
                Ok(s) => format!("\n  stuck at: {s}"),
                Err(e) if !e.is_empty() => format!("\n  couldn't see where: {e}"),
                Err(_) => String::new(),
            };
            // What the window was doing at the last frame (minimized, focused…): a freeze report from Windows said
            // nothing else (2026-11-24). Kept out of the report's one-line summary.
            if let Some(s) = last_beat.as_deref().map(beat_state).filter(|s| !s.is_empty()) {
                at.push_str(&format!("\n  last frame: {s}"));
            }
            if let Some(log) = crash_log_path() {
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(log)
                    .and_then(|mut f| std::io::Write::write_all(&mut f, format!("[{}] froze (no heartbeat for {frozen_after} s); restarted by the watchdog{at}\n", unix_now()).as_bytes()));
            }
            kill_process(pid);
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        // Gone: its heartbeat goes too (the marker stays when it didn't quit cleanly: the next start sees the crash).
        for p in [heartbeat_path(pid), busy_path(pid)].into_iter().flatten() {
            let _ = std::fs::remove_file(p);
        }
        let Some(lock) = lock_path(pid) else { return };
        if !lock.exists() {
            return;
        }
        let now = unix_now();
        // Gone with nothing written down (no panic, no freeze, no crash signal): say so, with how long before the end
        // it last drew a frame (reports 2026-11-25: runs that ended this way said nothing at all).
        let log = crash_log_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        if !logged_since(&log, now.saturating_sub(JUST_LOGGED)) {
            let state = last_beat.as_deref().map(beat_state).unwrap_or("");
            #[cfg(windows)]
            let how = held.as_ref().and_then(Held::exit_code).map(crate::crash_signals::exit_words);
            #[cfg(not(windows))]
            let how: Option<String> = None;
            log_line(&ended_line(now, beat_seen.map(|t| t.elapsed().as_secs()), state, how.as_deref()));
        }
        let mut recent: Vec<u64> = crashes_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.lines().filter_map(|l| l.trim().parse().ok()).filter(|t| now.saturating_sub(*t) < 120).collect())
            .unwrap_or_default();
        recent.push(now);
        if let Some(p) = crashes_path() {
            let _ = std::fs::write(p, recent.iter().map(|t| t.to_string()).collect::<Vec<_>>().join("\n"));
        }
        // (The last one opens without the show and asks: `safe_start`.)
        if recent.len() > safe_start::LOOP {
            return;
        }
        // (Opened again by hand in the meantime: its show is already back.)
        if lock.exists() {
            relaunch();
        }
        return;
    }
}

/// A handle to the watched process, held so its exit code can still be read once it has ended.
#[cfg(windows)]
struct Held(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Held {
    fn open(pid: u32) -> Option<Held> {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // SAFETY: a query-only handle to the process we watch, closed on drop.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!h.is_null()).then_some(Held(h))
    }

    /// The exit code, once it has ended.
    fn exit_code(&self) -> Option<u32> {
        use windows_sys::Win32::Foundation::STILL_ACTIVE;
        use windows_sys::Win32::System::Threading::GetExitCodeProcess;
        let mut code = 0u32;
        // SAFETY: the handle is ours and open.
        let ok = unsafe { GetExitCodeProcess(self.0, &mut code) } != 0;
        (ok && code != STILL_ACTIVE as u32).then_some(code)
    }
}

#[cfg(windows)]
impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: closes the handle `open` made.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Is the watched process still running?
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks whether the process exists.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: a query-only handle to the process we watch, closed again.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

/// Where a frozen Phosphor's main thread is (macOS: one second of `sample`): the source lines along its busiest
/// stack, outermost first.
/// Err = why it couldn't be seen (reports 2026-11-23: two Macs on 0.5.20 were restarted with no "stuck at", a
/// minute after the same look had found them only idle).
#[cfg(target_os = "macos")]
fn stuck_at(pid: u32) -> Result<String, String> {
    // Read straight from its output, never through a file: on a full disk the file couldn't be written, so an idle
    // Phosphor couldn't be told from a frozen one and was ended (report 2026-12-04, 0.5.42).
    let out = crate::os::command("/usr/bin/sample")
        .args([&pid.to_string(), "1", "-mayDie", "-file", "/dev/stdout"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| format!("sample didn't run: {e}"))?;
    let said = || String::from_utf8_lossy(&out.stderr).split_whitespace().take(30).collect::<Vec<_>>().join(" ");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if text.trim().is_empty() {
        return Err(format!("sample wrote nothing ({}; {})", out.status, said()));
    }
    let path = main_thread_path(&text);
    if path.is_empty() {
        // The call graph's first lines go with it: what the threads were labelled when none could be read (a sample
        // format this parser doesn't know yet shows up in the next report instead of staying a guess).
        let head: String = text.lines().skip_while(|l| !l.contains("Call graph:")).skip(1).take(3).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" | ");
        return Err(format!("no main thread in the sample ({} bytes; {}; call graph: {})", text.len(), said(), head.chars().take(300).collect::<String>()));
    }
    Ok(path.join(" > "))
}

/// What `stuck_at` says on Windows when Phosphor's window still answers messages: waiting for events, not frozen.
const ANSWERS_WINDOWS: &str = "phosphor::main > in user32.dll: waiting for messages (its window answers)";

/// Windows has no `sample`: Phosphor's window is asked something empty (WM_NULL), as Windows itself does before it
/// calls a window "Not responding". An answer within 5 s = the main thread is handling messages (a freeze report on
/// Windows 2026-11-24 couldn't tell). Err("") when it has no window to ask (as before: no second look).
#[cfg(windows)]
fn stuck_at(pid: u32) -> Result<String, String> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_NULL,
    };
    struct Find {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> i32 {
        // SAFETY: `data` is the `Find` handed to EnumWindows below, alive for the whole call.
        let find = unsafe { &mut *(data as *mut Find) };
        let mut owner = 0u32;
        // SAFETY: plain queries on a window handle EnumWindows gave us.
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if owner == find.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            find.found = hwnd;
            return 0;
        }
        1
    }
    let mut find = Find { pid, found: std::ptr::null_mut() };
    // SAFETY: the callback only reads windows and writes `find`, which outlives the call.
    unsafe { EnumWindows(Some(each), &mut find as *mut Find as LPARAM) };
    if find.found.is_null() {
        return Err(String::new());
    }
    let mut result = 0usize;
    // SAFETY: an empty message with a timeout; nothing is read from or written to the other process.
    let answered = unsafe { SendMessageTimeoutW(find.found, WM_NULL, 0, 0, SMTO_ABORTIFHUNG | SMTO_BLOCK, 5000, &mut result) } != 0;
    Ok(if answered { ANSWERS_WINDOWS.to_string() } else { "phosphor::main > not answering window messages".to_string() })
}

/// Elsewhere there's no look: Err("") (nothing to say, and no second look).
#[cfg(not(any(target_os = "macos", windows)))]
fn stuck_at(_pid: u32) -> Result<String, String> {
    Err(String::new())
}

#[derive(Debug, PartialEq)]
enum Verdict {
    /// A beat came while it was being looked at.
    Alive,
    /// Only waiting for events: not frozen.
    Idle,
    /// Couldn't see where (the first time since the last beat): wait another stretch before ending it.
    LookAgain,
    Frozen,
}

/// What a stalled Phosphor is, from one look at it. `looked_blind` = the last look couldn't see either. An Err with no
/// words is "no way to look here" (not macOS): no second look.
fn verdict(beat_moved: bool, stuck: &Result<String, String>, looked_blind: bool) -> Verdict {
    match stuck {
        _ if beat_moved => Verdict::Alive,
        Ok(path) if waiting_for_events(path) => Verdict::Idle,
        // Nothing on the stack could be named (an Intel Mac, report 2026-12-05: "in libsystem_kernel.dylib: ???", two
        // minutes after the same look had found it only idle): as blind as no look at all, so one more stretch first.
        Ok(path) if unnamed(path) && !looked_blind => Verdict::LookAgain,
        Ok(_) => Verdict::Frozen,
        Err(why) if !why.is_empty() && !looked_blind => Verdict::LookAgain,
        Err(_) => Verdict::Frozen,
    }
}

/// From a `sample` report: the main thread's busiest stack (the first child at each level), outermost first, as
/// the Phosphor places on it: source lines ("frame.rs:289") when the build has them, else function names
/// ("PhosphorApp::render"; released builds carry no line tables). Ends with what the innermost frame waits in when
/// that's outside Phosphor ("in libsystem_kernel.dylib: __psynch_cvwait": a lock, the graphics card…).
fn main_thread_path(report: &str) -> Vec<String> {
    // The main thread is labelled by the dispatch queue it is running: while it waits inside another queue's work
    // (a freeze, report #352, 0.5.61) it carries that queue's name instead of com.apple.main-thread. `sample` always
    // lists it first, so the first thread of the call graph is taken when no thread says it's the main one.
    let main = if report.contains("com.apple.main-thread") { "com.apple.main-thread" } else { "Thread_" };
    let mut lines = report.lines().skip_while(|l| !l.contains("Call graph:")).skip_while(|l| !l.contains(main)).skip(1);
    let mut out: Vec<String> = Vec::new();
    let mut depth = 0;
    let mut innermost: Option<(String, String)> = None;
    // The frames since the last Phosphor place shown: where a wait outside Phosphor was entered from (a stall report
    // of 2026-12-04 said only "phosphor::main > __psynch_cvwait", nothing of the graphics or system calls between).
    let mut since: Vec<String> = Vec::new();
    for line in lines.by_ref() {
        let Some(d) = line.find(|c: char| c.is_ascii_digit()) else { break };
        if d <= depth {
            break;
        }
        depth = d;
        // "1287 name  (in image) + 3  [0x3]  frame.rs:289"
        let body = &line[d..];
        let rest = body.split_once(' ').map_or("", |(_, r)| r);
        let (symbol, after) = rest.split_once("  (in ").unwrap_or((rest, ""));
        // Newer Rust names ("_RNvNtCs…_8phosphor3app6render") come out of `sample` undecoded: decoded here.
        let decoded = rustc_demangle::try_demangle(symbol.trim()).map(|d| format!("{d:#}")).ok();
        let symbol = decoded.as_deref().unwrap_or(symbol);
        let image = after.split(')').next().unwrap_or("");
        innermost = Some((symbol.trim().to_string(), image.to_string()));
        let ours = symbol.contains("phosphor") || image.eq_ignore_ascii_case("phosphor");
        if let Some(f) = frame_words(symbol, image) {
            if since.last() != Some(&f) {
                since.push(f);
            }
        }
        if !ours {
            continue;
        }
        let at = match line.split_whitespace().last().filter(|w| w.contains(".rs:")) {
            Some(at) => {
                // Rust's own plumbing (closures, boxes, unwinding, sorting) says nothing about where.
                const PLUMBING: [&str; 9] = ["rt.rs", "backtrace.rs", "function.rs", "panic.rs", "panicking.rs", "unwind_safe.rs", "boxed.rs", "slice.rs", "mod.rs:135"];
                if PLUMBING.iter().any(|p| at.starts_with(p)) {
                    continue;
                }
                at.to_string()
            }
            None => match short_symbol(symbol) {
                Some(name) => name,
                None => continue,
            },
        };
        if out.last() != Some(&at) {
            out.push(at);
            since.clear();
        }
    }
    // The innermost dozen.
    let skip = out.len().saturating_sub(12);
    let mut out = out.split_off(skip);
    if let Some((symbol, image)) = innermost.filter(|(s, i)| !s.contains("phosphor") && !i.eq_ignore_ascii_case("phosphor") && !s.is_empty()) {
        // Up to three steps on the way in, then the wait itself.
        let wait = format!("in {image}: {symbol}");
        since.retain(|f| *f != wait);
        let skip = since.len().saturating_sub(3);
        out.extend(since.split_off(skip));
        out.push(wait);
    }
    out
}

/// A frame outside Phosphor's own code, short, always starting "in " (so `waiting_for_events` never counts it as
/// Phosphor's): "in Phosphor: wgpu_core::poll" for the libraries built into the app, "in AppKit: -[NSApp run]".
fn frame_words(symbol: &str, image: &str) -> Option<String> {
    let s = symbol.trim();
    if s.is_empty() || s.contains("phosphor") || s.starts_with("std::") || s.starts_with("core::") || s.starts_with("alloc::") || s.starts_with("0x") || s == "start" || s == "main" {
        return None;
    }
    if !image.eq_ignore_ascii_case("phosphor") {
        return Some(format!("in {image}: {s}"));
    }
    let s = match s.rsplit_once("::h") {
        Some((head, hash)) if hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()) => head,
        _ => s,
    };
    let parts: Vec<&str> = s.split("::").filter(|p| !p.is_empty() && !p.starts_with("{{closure") && !p.starts_with('_')).collect();
    let first = parts.first()?;
    let last = parts.last()?;
    Some(format!("in {image}: {first}::{last}"))
}

/// A Rust function name as `sample` prints it without line tables, made short: "phosphor::app::render::_$LT$impl$u20$
/// phosphor..app..PhosphorApp$GT$::render::h0123456789abcdef" → "PhosphorApp::render". None for Rust's own
/// plumbing (std / core / alloc, closures' call shims).
fn short_symbol(symbol: &str) -> Option<String> {
    let s = symbol.trim();
    if !s.contains("phosphor") || s.starts_with("std::") || s.starts_with("core::") || s.starts_with("alloc::") {
        return None;
    }
    let s = s.replace("$LT$", "<").replace("$GT$", ">").replace("$u20$", " ").replace("$u7b$", "{").replace("$u7d$", "}").replace("..", "::");
    // Without the hash on the end.
    let s = match s.rsplit_once("::h") {
        Some((head, hash)) if hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()) => head.to_string(),
        _ => s,
    };
    let parts: Vec<&str> = s.split("::").filter(|p| !p.is_empty() && !p.starts_with("{{closure")).collect();
    let n = parts.len();
    if n == 0 {
        return None;
    }
    let tail = parts[n.saturating_sub(2)..].join("::");
    let tail: String = tail.replace("_<impl ", "").replace(['<', '>'], "");
    Some(tail.trim_start_matches('_').to_string())
}

/// Seconds after the computer wakes before a stale heartbeat counts toward a freeze.
const WAKE_GRACE: u64 = 60;

/// The computer slept between two looks: more wall-clock time passed than our own (sleep-stopping) clock saw.
fn woke(wall_dt: f64, awake_dt: f64) -> bool {
    wall_dt - awake_dt > 5.0
}

/// A `stuck_at` path that is only the main thread waiting for the next event ("phosphor::main > in
/// libsystem_kernel.dylib: mach_msg2_trap"): idle, not frozen.
/// A look that named nothing: no Phosphor place, only a system call `sample` couldn't name ("???").
fn unnamed(path: &str) -> bool {
    path.split(" > ").all(|p| p.ends_with("???"))
}

fn waiting_for_events(path: &str) -> bool {
    let parts: Vec<&str> = path.split(" > ").collect();
    let ours = parts.iter().filter(|p| !p.starts_with("in ")).count();
    let last = parts.last().copied().unwrap_or("");
    path == ANSWERS_WINDOWS || (ours <= 1 && (last.ends_with("mach_msg2_trap") || last.ends_with("mach_msg_trap")))
}

/// Seconds back a crash.log entry counts as being about the end the watchdog has just seen.
const JUST_LOGGED: u64 = 30;

/// Does crash.log hold an entry stamped at `since` or later?
fn logged_since(log: &str, since: u64) -> bool {
    log.lines().any(|line| line.strip_prefix('[').and_then(|l| l.split_once(']')).and_then(|(t, _)| t.parse::<u64>().ok()).is_some_and(|t| t >= since))
}

/// What crash.log says for a run that went without quitting and without anything being logged. On Mac and Linux a
/// crash inside Phosphor logs its signal, so nothing logged means it was ended from outside; Windows can't tell yet.
fn ended_line(now: u64, last_frame_ago: Option<u64>, state: &str, how: Option<&str>) -> String {
    let what = if cfg!(unix) {
        "ended from outside (no panic, freeze or crash signal): Force Quit, the system, or the power".to_string()
    } else if let Some(how) = how {
        format!("ended without quitting: {how}")
    } else {
        "ended without quitting (no panic or freeze logged)".to_string()
    };
    let mut line = format!("[{now}] {what}\n");
    let ago = last_frame_ago.map(|s| format!("{s} s before the end"));
    let last: Vec<&str> = ago.as_deref().into_iter().chain((!state.is_empty()).then_some(state)).collect();
    if !last.is_empty() {
        line.push_str(&format!("  last frame: {}\n", last.join("; ")));
    }
    line
}

/// Appends a line to crash.log.
fn log_line(line: &str) {
    if let Some(log) = crash_log_path() {
        append_line(&log, line);
    }
}

/// On a line of its own: a crash that couldn't finish its own line leaves one open ("main thread at: ", report #517).
fn append_line(log: &std::path::Path, line: &str) {
    let open = std::fs::read(log).is_ok_and(|b| b.last().is_some_and(|c| *c != b'\n'));
    let line = format!("{}{line}", if open { "\n" } else { "" });
    let _ = std::fs::OpenOptions::new().create(true).append(true).open(log).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

/// Ends the frozen process we watch.
#[cfg(unix)]
fn kill_process(pid: u32) {
    // SAFETY: killing the frozen Phosphor process we're watching.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

#[cfg(windows)]
fn kill_process(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: a terminate handle to the frozen process we watch, closed again.
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !h.is_null() {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
}

fn relaunch() {
    let Ok(exe) = std::env::current_exe() else { return };
    let path = exe.to_string_lossy().to_string();
    match path.find(".app/Contents/MacOS/") {
        // Inside an app bundle: let macOS open it so it gets its Dock icon and permissions.
        Some(i) => {
            // A new one even while another copy runs: plain `open` only brought that one forward, and the copy that
            // ended never came back.
            crate::os::open_another(&path[..i + 4]);
        }
        None => {
            let _ = crate::os::command(exe).spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stale_locks;
    use super::{ended_line, logged_since};

    #[test]
    fn an_end_gets_a_line_of_its_own() {
        let log = std::env::temp_dir().join(format!("phosphor-own-line-{}.log", std::process::id()));
        std::fs::write(&log, "[5] crashed: SIGBUS\n  main thread at: ").unwrap();
        super::append_line(&log, "[9] ended\n");
        super::append_line(&log, "[12] ended\n");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "[5] crashed: SIGBUS\n  main thread at: \n[9] ended\n[12] ended\n");
        let _ = std::fs::remove_file(log);
    }

    /// The project brought back after a crash knows its own file, account copy and that it wasn't saved.
    #[test]
    fn a_snapshot_says_which_file_its_project_is() {
        use super::{ProjectOf, Snapshot, read_snapshot};
        let comp = phosphor_engine::Composition { width: 640, ..Default::default() };
        let of = ProjectOf { path: Some("/shows/B.phosphor".into()), cloud: Some(("7".into(), "B".into())), edited: true, led: false };
        let text = serde_json::to_string(&Snapshot { comp: Some(std::sync::Arc::new(comp)), of: Some(of.clone()), session: true, ..Default::default() }).unwrap();
        let back = read_snapshot(&text).unwrap();
        assert_eq!((back.of, back.comp.unwrap().width, back.session), (Some(of), 640, true));
        // One from 0.5.77 or older says nothing about it.
        assert!(read_snapshot(r#"{"comp":null,"session":true}"#).unwrap().of.is_none());
        // A number that was lost in the project doesn't lose the show.
        let hurt = text.replacen("\"width\":640", "\"width\":640,\"master_fade\":null", 1);
        assert!(read_snapshot(&hurt).unwrap().comp.is_some());
        assert!(read_snapshot("").is_none());
    }

    #[test]
    fn an_end_with_nothing_logged_gets_a_line_of_its_own() {
        // A panic, freeze or crash signal a moment ago is this end's cause: nothing to add.
        assert!(logged_since("[90] old\n[1000] crashed: SIGSEGV (touched memory it doesn't have)\n  at: a < b\n", 970));
        // Only old entries (or none): this end said nothing.
        assert!(!logged_since("[90] froze (no heartbeat for 20 s); restarted by the watchdog\n", 970));
        assert!(!logged_since("", 970));
        let line = ended_line(1000, Some(1), "window minimized=no focused=yes occluded=no fullscreen=no, 1 outputs open", None);
        assert!(line.starts_with("[1000] ended "), "{line}");
        assert!(line.ends_with("  last frame: 1 s before the end; window minimized=no focused=yes occluded=no fullscreen=no, 1 outputs open\n"), "{line}");
        assert_eq!(ended_line(5, None, "", None).lines().count(), 1);
        // The line it writes is found by the next look.
        assert!(logged_since(&line, 1000));
    }

    #[test]
    fn a_crash_report_carries_only_what_the_log_gained() {
        use super::{FRESH_SECS, unreported};
        let old = "[1000] panicked at a.rs:1:2:\nold crash\n";
        let new = "[900000] froze (no heartbeat for 20 s); restarted by the watchdog\n  stuck at: x\n";
        let log = format!("{old}{new}");
        // After a report, only what came later; nothing later = nothing.
        assert_eq!(unreported(&log, Some(old.len()), 900_010), new);
        assert_eq!(unreported(&log, Some(log.len()), 900_010), "");
        // A log that was started again (shorter than the mark): all of it.
        assert_eq!(unreported(new, Some(log.len()), 900_010), new);
        // No mark yet: the last week's entries with their following lines, and none of the old ones.
        assert_eq!(unreported(&log, None, 900_010), new);
        assert_eq!(unreported(&log, None, 900_000 + FRESH_SECS + 1), "");
        assert_eq!(unreported(old, None, 900_010), "");
    }
    #[test]
    fn ends_while_drawing_are_reported_once_a_day() {
        use super::within_a_day;
        assert!(!within_a_day(None, 1_000_000));
        assert!(within_a_day(Some(1_000_000), 1_000_000 + 3600));
        assert!(!within_a_day(Some(1_000_000), 1_000_000 + 24 * 3600));
        // A clock set back never blocks reports for good.
        assert!(within_a_day(Some(1_000_000), 999_000));
    }

    #[test]
    fn windows_ending_the_session_is_not_a_crash() {
        use super::only_session_ends;
        let end = "[100] ended by Windows shutting down, restarting or signing out (not a crash)\n";
        assert!(only_session_ends(end));
        assert!(only_session_ends(&format!("{end}{end}")));
        assert!(!only_session_ends(&format!("{end}[101] crashed: access violation (touched memory it doesn't have)\n  code 0xC0000005 at a.dll+0x1\n")));
        assert!(!super::only_session_ends_since("[100] ended by SIGTERM (told to end from outside, not by quitting)\n  last frame: 1 s before the end\n", None));
        assert!(!only_session_ends(""));
        // Ctrl+C in a terminal, in the watchdog's own words; not when the frames had stopped before it.
        let ctrl_c = |ago: u64| format!("[100] ended without quitting: ended by Ctrl+C or its console closing (0xC000013A)\n  last frame: {ago} s before the end; window minimized=no\n");
        assert!(only_session_ends(&ctrl_c(1)) && only_session_ends(&format!("{end}{}", ctrl_c(0))));
        assert!(!only_session_ends(&ctrl_c(20)));
    }

    /// The disk image was ejected with Phosphor running from it, and the next start sent a crash report (report #520).
    #[test]
    fn a_drive_that_went_is_not_a_crash() {
        use super::only_session_ends as ends;
        #[cfg(target_os = "macos")]
        assert!(super::DRIVE_WENT.ends_with(crate::crash_signals::drive::WENT));
        let went = format!("\n[1000{}\n", super::DRIVE_WENT);
        let silent = |at: u64| format!("[{at}] ended without a word, its watchdog too, while the computer kept running\n  last frame: window minimized=no, 1 outputs open\n");
        assert!(ends(&went) && ends(&format!("{went}{}", silent(1020))));
        // Another end, much later or with nothing about a drive, or a crash beside it: reported as before.
        assert!(!ends(&format!("{went}{}", silent(5000))) && !ends(&silent(1020)));
        assert!(!ends(&format!("{went}[1010] crashed: SIGSEGV (touched memory it doesn't have)\n")));
        assert!(super::drive_went_around(&went, 1020) && !super::drive_went_around(&went, 5000));
    }

    /// Linux: the computer was switched off with Phosphor open, and the next start called it a crash (report #508).
    #[test]
    fn a_computer_switched_off_is_not_a_crash() {
        use super::only_session_ends_since as ends;
        let term = |ago: u64| format!("[1000] ended by SIGTERM (told to end from outside, not by quitting)\n  last frame: {ago} s before the end\n  main thread at: ioctl < submit\n");
        let after = "[1009] ended together with the computer: it was started again since\n  last frame: window minimized=no\n  computer started: 2026-12-26 10:27 UTC\n";
        assert!(ends(&term(0), Some(5000)));
        assert!(ends(&format!("{}{after}", term(0)), Some(5000)));
        // The computer kept running (ended by hand), nobody knows, or its picture had stopped: reported as before.
        assert!(!ends(&term(0), Some(900)) && !ends(&term(0), None));
        assert!(!ends(&format!("{}{after}", term(20)), Some(5000)));
        // The computer went without telling Phosphor to end: that is no ordinary shutdown.
        assert!(!ends(after, Some(5000)));
        assert!(!ends(&format!("{}[1001] crashed: SIGSEGV\n", term(0)), Some(5000)));
    }

    #[test]
    fn an_end_from_outside_while_drawing_is_told_apart() {
        use super::only_live_ends;
        let live = "[100] ended by SIGTERM (told to end from outside, not by quitting)\n  last frame: 1 s before the end\n  main thread at: a < b\n";
        assert!(only_live_ends(live));
        assert!(only_live_ends(&format!("{live}{live}")));
        // Frames had stopped: someone gave up on a stuck window, which is worth a report.
        assert!(only_live_ends("[100] ended by SIGTERM (told to end from outside, not by quitting)\n  last frame: 1 s before the end\n  last click or key: 4 s before the end\n  main thread at: a < b\n"));
        assert!(!only_live_ends("[100] ended by SIGTERM (told to end from outside, not by quitting)\n  last frame: 21 s before the end\n"));
        // No frame line, a crash beside it, or nothing new at all: reported as before.
        assert!(!only_live_ends("[100] ended by SIGTERM (told to end from outside, not by quitting)\n  main thread at: a\n"));
        assert!(!only_live_ends(&format!("{live}[101] crashed: SIGSEGV (touched memory it doesn't have)\n")));
        assert!(!only_live_ends(""));
    }
    use std::path::PathBuf;

    /// The snapshot is written whole by the writer thread, only when it changed, and quitting waits for it.
    #[test]
    fn snapshots_are_written_off_the_ui_thread() {
        let dir = std::env::temp_dir().join(format!("phosphor-recovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("recovery.json");
        let mut saver = super::Saver { to: Some(path.clone()), ..Default::default() };
        let snap = |selected| super::Snapshot { selected: Some(selected), comp: Some(std::sync::Arc::new(phosphor_engine::Composition::default())), ..Default::default() };
        assert!(!saver.holds_project(), "nothing written yet");
        saver.save(0.0, snap(1));
        assert!(!saver.due(1.0) && saver.due(2.0));
        // Let the writer take it, then hand over a newer one.
        for k in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            saver.save(2.0 + k as f64, snap(7));
            if saver.holds_project() && std::fs::read_to_string(&path).is_ok_and(|t| t.contains("\"selected\":7")) {
                break;
            }
        }
        assert!(saver.holds_project(), "written, with the project in it");
        saver.finish();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"selected\":7"), "{text}");
        assert!(serde_json::from_str::<super::Snapshot>(&text).unwrap().comp.is_some());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no part files left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The project comes back from a snapshot exactly as from the settings' copy it replaces.
    #[test]
    fn the_project_reads_back_from_a_snapshot() {
        let mut comp = phosphor_engine::Composition::opening();
        comp.notes = "show notes".into();
        let snap = super::Snapshot { comp: Some(std::sync::Arc::new(comp.clone())), selected: Some(3), ..Default::default() };
        let text = serde_json::to_string(&snap).unwrap();
        assert_eq!(super::project_in(&text), phosphor_engine::Composition::from_json(&comp.to_json()).ok());
        assert_eq!(super::project_in(&text).map(|c| c.notes), Some("show notes".to_string()));
        let empty = serde_json::to_string(&super::Snapshot::default()).unwrap();
        assert!(super::project_in(&empty).is_none(), "no project in it");
        assert!(super::project_in("{cut off").is_none());
    }

    #[test]
    fn a_freeze_sample_reads_as_source_lines() {
        let report = "Call graph:\n    1290 Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n    + 1290 start  (in dyld) + 6992  [0x1]\n    + ! 1290 main  (in phosphor) + 36  [0x2]  main.rs:214\n    + !   1290 f  (in phosphor) + 3  [0x3]  function.rs:250\n    + !     1287 run  (in phosphor) + 3  [0x3]  frame.rs:289\n    + !     : 900 media  (in phosphor) + 60  [0x4]  media.rs:202\n    + !     : 387 other  (in phosphor) + 60  [0x5]  layers.rs:9\n    + !     3 idle  (in AppKit) + 1\n    1 Thread_2\n";
        assert_eq!(super::main_thread_path(report), ["main.rs:214", "frame.rs:289", "media.rs:202"]);
    }

    #[test]
    fn a_freeze_sample_from_a_released_build_reads_as_function_names() {
        // Released builds have no line tables: the names, and the system call it's waiting in.
        let report = "Call graph:\n    2600 Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n    + 2600 start  (in dyld) + 6992  [0x1]\n    + ! 2600 main  (in Phosphor) + 36  [0x2]\n    + !   2600 phosphor::app::render::_$LT$impl$u20$phosphor..app..PhosphorApp$GT$::render::h0123456789abcdef  (in Phosphor) + 3  [0x3]\n    + !     2600 core::ops::function::FnOnce::call_once::h0123456789abcdef  (in Phosphor) + 3  [0x3]\n    + !       2600 phosphor_engine::engine::encode::_$LT$impl$u20$phosphor_engine..engine..Engine$GT$::read_target::hfedcba9876543210  (in Phosphor) + 60  [0x4]\n    + !         2600 __psynch_cvwait  (in libsystem_kernel.dylib) + 8  [0x5]\n    1 Thread_2\n";
        assert_eq!(super::main_thread_path(report), ["PhosphorApp::render", "Engine::read_target", "in libsystem_kernel.dylib: __psynch_cvwait"]);
    }

    #[test]
    fn the_heartbeat_carries_the_window_state() {
        let hb = super::Heartbeat { window: [Some(true), Some(false), None, Some(false)], outputs: 2, ..Default::default() };
        let line = format!("7 {}", hb.state());
        assert_eq!(super::beat_state(&line), "window minimized=yes focused=no occluded=? fullscreen=no, 2 outputs open");
        assert_eq!(super::beat_state("7"), "", "an old heartbeat says nothing more");
        // A Phosphor drawing on the processor says so, and is given two minutes before it counts as frozen.
        let slow = super::Heartbeat { slow: true, ..Default::default() };
        let said = format!("3 {}", slow.state());
        assert!(said.len() <= super::BEAT_LEN, "the slow heartbeat still fits its file");
        assert_eq!(super::frozen_after(Some(&format!("{said:<160}"))), super::FROZEN_AFTER_SLOW);
        assert_eq!(super::frozen_after(Some(&line)), super::FROZEN_AFTER);
        // So does one whose frames take seconds, for a minute after the last such frame.
        let mut hb = super::Heartbeat::default();
        hb.beat(1.0);
        hb.beat(2.0);
        assert!(!hb.state().ends_with(super::SLOW_MARK));
        hb.beat(10.0);
        assert!(hb.state().ends_with(super::SLOW_MARK), "a frame of 8 s: the computer crawls");
        hb.beat(40.0);
        hb.beat(41.0);
        assert!(hb.state().ends_with(super::SLOW_MARK));
        for t in 42..=101 {
            hb.beat(t as f64);
        }
        assert!(!hb.state().ends_with(super::SLOW_MARK), "a minute of ordinary frames: back to 20 s");
        assert_eq!(super::frozen_after(Some("7")), super::FROZEN_AFTER);
        assert_eq!(super::frozen_after(None), super::FROZEN_AFTER);
    }

    #[test]
    fn the_heartbeat_is_written_over_in_place() {
        let dir = std::env::temp_dir().join(format!("phosphor-beat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("heartbeat");
        super::write_in_place(&p, "12 window minimized=no focused=yes occluded=no fullscreen=no, 1 outputs open").unwrap();
        super::write_in_place(&p, "13 window minimized=no focused=yes occluded=no fullscreen=no, 0 outputs open").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text.len(), super::BEAT_LEN, "always the same length, so nothing old is left at the end");
        assert_eq!(super::beat_state(&text), "window minimized=no focused=yes occluded=no fullscreen=no, 0 outputs open");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_markers_of_runs_that_are_gone_count_as_crashes() {
        let dir = std::env::temp_dir().join(format!("phosphor-locks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["running-100.lock", "running-200.lock", "heartbeat-100", "other.lock"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        // 100 is still running (another copy open at the same time: it holds its marker's lock); 200 crashed.
        let running = std::fs::File::open(dir.join("running-100.lock")).unwrap();
        running.try_lock().unwrap();
        let names = |v: Vec<PathBuf>| v.iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect::<Vec<_>>();
        assert_eq!(names(stale_locks(&dir, super::held)), ["running-200.lock"]);
        // The shared marker of 0.5.17 and before is an unclean end too.
        std::fs::write(dir.join("running.lock"), "1").unwrap();
        let mut stale = names(stale_locks(&dir, super::held));
        stale.sort();
        assert_eq!(stale, ["running-200.lock", "running.lock"]);
        // Once that copy is gone (however it ended), its marker counts.
        drop(running);
        assert_eq!(stale_locks(&dir, super::held).len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wake_from_sleep_is_noticed() {
        assert!(super::woke(3600.0, 0.7), "an hour on the wall clock, 0.7 s awake: slept");
        assert!(!super::woke(0.72, 0.7) && !super::woke(1.5, 0.7), "normal ticks and a little scheduling delay aren't");
    }

    #[test]
    fn a_stall_is_only_ended_when_it_is_seen_stuck_or_looked_at_twice() {
        use super::{Verdict, verdict};
        let stuck = Ok("phosphor::main > App::ui > in libsystem_kernel.dylib: __semwait_signal".to_string());
        let idle = Ok("phosphor::main > in libsystem_kernel.dylib: mach_msg2_trap".to_string());
        let blind = Err("sample wrote nothing".to_string());
        assert_eq!(verdict(true, &stuck, false), Verdict::Alive, "drew again while being looked at (M5, 0.5.20)");
        assert_eq!(verdict(false, &idle, false), Verdict::Idle);
        assert_eq!(verdict(false, &stuck, false), Verdict::Frozen);
        assert_eq!(verdict(false, &blind, false), Verdict::LookAgain, "couldn't see: one more stretch first");
        assert_eq!(verdict(false, &blind, true), Verdict::Frozen, "still couldn't see: end it");
        assert_eq!(verdict(false, &Err(String::new()), false), Verdict::Frozen, "no way to look (Windows): as before");
        let unnamed = Ok("in libsystem_kernel.dylib: ???".to_string());
        assert_eq!(verdict(false, &unnamed, false), Verdict::LookAgain, "nothing named: one more stretch first");
        assert_eq!(verdict(false, &unnamed, true), Verdict::Frozen);
    }

    #[test]
    fn an_idle_main_thread_is_not_a_freeze() {
        assert!(super::waiting_for_events("phosphor::main > in libsystem_kernel.dylib: mach_msg2_trap"));
        assert!(!super::waiting_for_events("phosphor::main > App::ui > in libsystem_kernel.dylib: __semwait_signal"));
        assert!(!super::waiting_for_events("phosphor::main > PhosphorApp::render > Engine::render > in libsystem_kernel.dylib: mach_msg2_trap"));
        assert!(super::waiting_for_events(super::ANSWERS_WINDOWS), "Windows: its window still answers");
        assert!(!super::waiting_for_events("phosphor::main > not answering window messages"));
    }

    #[test]
    fn newer_rust_names_in_a_freeze_sample_are_decoded() {
        let report = "Call graph:\n    2600 Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n    + 2600 start  (in dyld) + 6992  [0x1]\n    + ! 2600 _RNvNtCs1234_8phosphor3app6render  (in Phosphor) + 3  [0x3]\n    + !   2600 __psynch_cvwait  (in libsystem_kernel.dylib) + 8  [0x5]\n    1 Thread_2\n";
        assert_eq!(super::main_thread_path(report), ["app::render", "in libsystem_kernel.dylib: __psynch_cvwait"]);
        // The main thread waiting inside another queue's work is labelled with that queue (report #352).
        let other_queue = report.replace("DispatchQueue_1: com.apple.main-thread  (serial)", "DispatchQueue_57: com.apple.CoreAnimation.render  (serial)");
        assert_eq!(super::main_thread_path(&other_queue), ["app::render", "in libsystem_kernel.dylib: __psynch_cvwait"]);
    }

    #[test]
    fn a_wait_outside_phosphor_says_how_it_got_there() {
        let report = "Call graph:\n    2600 Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n    + 2600 start  (in dyld) + 6992  [0x1]\n    + ! 2600 main  (in Phosphor) + 36  [0x2]\n    + !   2600 phosphor::main::h0123456789abcdef  (in Phosphor) + 3  [0x3]\n    + !     2600 -[NSApplication run]  (in AppKit) + 4  [0x4]\n    + !       2600 wgpu_hal::metal::device::_$LT$impl$u20$wgpu_hal..Device$GT$::wait::h0123456789abcdef  (in Phosphor) + 5  [0x5]\n    + !         2600 -[_MTLCommandBuffer waitUntilCompleted]  (in Metal) + 6  [0x6]\n    + !           2600 __psynch_cvwait  (in libsystem_kernel.dylib) + 8  [0x7]\n    1 Thread_2\n";
        let path = super::main_thread_path(report);
        assert_eq!(path, ["phosphor::main", "in AppKit: -[NSApplication run]", "in Phosphor: wgpu_hal::wait", "in Metal: -[_MTLCommandBuffer waitUntilCompleted]", "in libsystem_kernel.dylib: __psynch_cvwait"]);
        assert!(!super::waiting_for_events(&path.join(" > ")));
        // An idle main thread still reads as idle with the steps shown.
        let idle = "Call graph:\n    2600 Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n    + 2600 start  (in dyld) + 6992  [0x1]\n    + ! 2600 phosphor::main::h0123456789abcdef  (in Phosphor) + 3  [0x3]\n    + !   2600 -[NSApplication run]  (in AppKit) + 4  [0x4]\n    + !     2600 CFRunLoopRunSpecific  (in CoreFoundation) + 5  [0x5]\n    + !       2600 mach_msg2_trap  (in libsystem_kernel.dylib) + 8  [0x7]\n    1 Thread_2\n";
        assert!(super::waiting_for_events(&super::main_thread_path(idle).join(" > ")));
    }
}

#[cfg(test)]
mod device_loss_tests {
    #[test]
    fn counts_only_recent_device_losses() {
        let log = "[100] the graphics card reset (graphics device lost); restarting to draw again\n[500] quit unexpectedly\n[900] the graphics card reset (graphics device lost); restarting to draw again\n";
        assert_eq!(super::device_losses_since(log, 0), 2);
        assert_eq!(super::device_losses_since(log, 600), 1);
        assert_eq!(super::device_losses_since(log, 1000), 0);
    }
}
