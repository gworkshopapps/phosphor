//! The session log: what happened while Phosphor ran (what you clicked, messages shown, warnings, errors), written
//! to `logs/session.log` in Phosphor's settings folder (the previous run is kept as `session-previous.log`). Only
//! on this computer; nothing is sent anywhere. Read it to see what went on in a run-through.
//!
//! A second copy running at the same time keeps its own (`session-2.log`…) and leaves the others alone: each start
//! used to set `session.log` aside, so opening Phosphor twice after a crash lost the crashed run's log and the crash
//! report carried the lines of the copy sending it (reports #406 and #408).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Copies of Phosphor running at once that each keep a log (one more than this keeps none).
const COPIES: usize = 4;

/// This run's log, and the lock that says it's in use: held until the process ends, however it ends.
static OURS: OnceLock<(PathBuf, std::fs::File)> = OnceLock::new();

fn folder() -> Option<PathBuf> {
    crate::show::storage_dir().map(|d| d.join("logs"))
}

/// Where this run's log goes (None in the browser or without a settings folder).
pub fn path() -> Option<PathBuf> {
    OURS.get().map(|(p, _)| p.clone()).or_else(|| folder().map(|d| d.join("session.log")))
}

/// The log of the run before this one.
pub fn previous() -> Option<PathBuf> {
    folder().map(|d| previous_in(&d, &path().unwrap_or_default()))
}

/// The newest log no running copy has, `ours` left out: the one set aside at the start, or one still marked as in use
/// then. Windows lets go of an ended program's locks a little after it's gone, so a copy started at once by the
/// watchdog kept a second log, and its report carried the log of the run before the one that ended (report #467).
fn previous_in(dir: &Path, ours: &Path) -> PathBuf {
    let aside = dir.join("session-previous.log");
    let written = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    (0..COPIES).map(|n| (n, log_of(dir, n))).filter(|(n, p)| p != ours && p.exists() && take(dir, *n).is_some()).map(|(_, p)| p).chain([aside.clone()]).max_by_key(written).unwrap_or(aside)
}

/// The log of copy `n` (0 = the only one, nearly always).
fn log_of(dir: &Path, n: usize) -> PathBuf {
    dir.join(if n == 0 { "session.log".to_string() } else { format!("session-{}.log", n + 1) })
}

/// Takes copy `n`'s log, unless a running copy has it. (The lock is a file of its own: on Windows a locked file can't
/// be read, and a report reads the log.)
fn take(dir: &Path, n: usize) -> Option<std::fs::File> {
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).read(true).open(log_of(dir, n).with_extension("lock")).ok()?;
    lock.try_lock().ok().map(|()| lock)
}

/// Starts this run's log in `dir`: the log, where it is, and its lock. The first copy sets the last run's log aside
/// (the newest one no running copy has); a copy started while another runs touches neither.
fn start_in(dir: &Path) -> Option<(std::fs::File, PathBuf, std::fs::File)> {
    std::fs::create_dir_all(dir).ok()?;
    let (n, lock) = (0..COPIES).find_map(|n| take(dir, n).map(|l| (n, l)))?;
    let path = log_of(dir, n);
    if n == 0 {
        // (The other logs' locks are kept until the newest is moved, so a copy starting now can't take that one.)
        let free: Vec<(usize, std::fs::File)> = (1..COPIES).filter(|n| log_of(dir, *n).exists()).filter_map(|n| take(dir, n).map(|l| (n, l))).collect();
        let written = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let last = std::iter::once(0).chain(free.iter().map(|(n, _)| *n)).map(|n| log_of(dir, n)).filter(|p| p.exists()).max_by_key(written);
        if let Some(last) = last {
            let _ = std::fs::rename(last, dir.join("session-previous.log"));
        }
    }
    let file = std::fs::File::create(&path).ok()?;
    Some((file, path, lock))
}

/// Writes every line to the terminal and the log file.
struct Tee(Mutex<Option<std::fs::File>>);

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        if let Some(f) = self.0.lock().unwrap().as_mut() {
            let _ = f.write_all(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(f) = self.0.lock().unwrap().as_mut() {
            let _ = f.flush();
        }
        Ok(())
    }
}

/// Starts logging: Phosphor's own messages from "info" up, other libraries' warnings and errors (RUST_LOG
/// overrides). `to_file` = also keep the session log (not for benchmarks).
pub fn init(to_file: bool) {
    let file = to_file.then(folder).flatten().and_then(|d| start_in(&d)).map(|(file, path, lock)| {
        let _ = OURS.set((path, lock));
        file
    });
    let mut b = env_logger::Builder::new();
    b.filter_level(log::LevelFilter::Warn).filter_module("phosphor", log::LevelFilter::Info);
    if let Ok(spec) = std::env::var("RUST_LOG") {
        b.parse_filters(&spec);
    }
    b.target(env_logger::Target::Pipe(Box::new(Tee(Mutex::new(file))))).format_timestamp_secs();
    let _ = b.try_init();
    log::info!("Phosphor {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    // (Windows are drawn and closed in different ways on the two: reports #543 to #545 didn't say which it was.)
    #[cfg(target_os = "linux")]
    log::info!("desktop: {}, {}", if ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"].iter().any(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty())) { "Wayland" } else { "X11" }, std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into()));
}

#[cfg(test)]
mod tests {
    use super::{previous_in, start_in};
    use std::io::Write;

    fn test_folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("phosphor-session-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Phosphor crashed and is opened twice: the crashed run's log is still the previous one, and each copy writes its own.
    #[test]
    fn a_second_copy_leaves_the_crashed_runs_log_alone() {
        let dir = test_folder("twice");
        let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap_or_default();
        let (mut log, _, lock) = start_in(&dir).unwrap();
        write!(log, "the run that crashed").unwrap();
        drop((log, lock));
        let (mut a, a_path, a_lock) = start_in(&dir).unwrap();
        write!(a, "first copy").unwrap();
        let (mut b, b_path, b_lock) = start_in(&dir).unwrap();
        write!(b, "second copy").unwrap();
        assert_eq!(read("session-previous.log"), "the run that crashed");
        assert_eq!((read("session.log"), read("session-2.log")), ("first copy".into(), "second copy".into()));
        assert_eq!((a_path, b_path), (dir.join("session.log"), dir.join("session-2.log")));
        // The first copy goes and comes back while the second still runs: its own last log is the previous one.
        drop((a, a_lock));
        let (c, _, c_lock) = start_in(&dir).unwrap();
        assert_eq!((read("session-previous.log"), read("session-2.log")), ("first copy".into(), "second copy".into()));
        drop((c, c_lock, b, b_lock));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Started while the last run was still closing (an update's restart): that run's log was the second one, and it's
    /// the newest at the next start.
    #[test]
    fn the_newest_log_is_the_previous_run() {
        let dir = test_folder("newest");
        let (old, _, old_lock) = start_in(&dir).unwrap();
        let (mut new, _, new_lock) = start_in(&dir).unwrap();
        drop((old, old_lock));
        std::thread::sleep(std::time::Duration::from_millis(30));
        write!(new, "the last run").unwrap();
        drop((new, new_lock));
        let _next = start_in(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("session-previous.log")).unwrap(), "the last run");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Report #467: the copy started right after a crash found the ended run's log still in use. Its report still
    /// carries that run's log, not the one before it; a copy that's running isn't "the run before".
    #[test]
    fn a_log_let_go_late_is_still_the_previous_run() {
        let dir = test_folder("late");
        let pause = || std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("session-previous.log"), "long ago").unwrap();
        pause();
        let (mut ended, _, late) = start_in(&dir).unwrap();
        std::fs::write(dir.join("session-previous.log"), "long ago").unwrap();
        pause();
        write!(ended, "the run that ended").unwrap();
        let (mut now, ours, _lock) = start_in(&dir).unwrap();
        write!(now, "this run").unwrap();
        let read = || std::fs::read_to_string(previous_in(&dir, &ours)).unwrap();
        assert_eq!(read(), "long ago", "still running, for all this copy knows");
        drop((ended, late));
        // (A program another test starts right now holds a copy of the lock until it's under way.)
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while read() == "long ago" && std::time::Instant::now() < until {
            pause();
        }
        assert_eq!(read(), "the run that ended");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The log file gets the start line and later messages (run with PHOSPHOR_PROFILE set so it's a test folder).
    #[test]
    fn writes_the_session_log() {
        if std::env::var("PHOSPHOR_PROFILE").is_err() {
            return; // never touch the real settings folder from tests
        }
        super::init(true);
        log::info!("notice: test line");
        log::logger().flush();
        let text = std::fs::read_to_string(super::path().unwrap()).unwrap();
        assert!(text.contains("Phosphor ") && text.contains("notice: test line"), "{text}");
    }
}
