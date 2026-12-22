//! Copies of Phosphor running at once: each keeps a recovery snapshot of its own (`recovery.json`, `recovery-2.json`…).
//! They used to share one, so when the first of two ended by itself it came back with the other one's show, and its
//! own was gone (seen in 0.5.80, 2026-12-22).

use super::{dir, held, stale_locks, unix_now};
use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// More than anyone runs at once (one more than this shares the first one's snapshot).
const COPIES: usize = 16;

/// Which copy this is (0 = the only one, nearly always) and the lock that says so: held until the process ends,
/// however it ends.
static OURS: Mutex<Option<(usize, File)>> = Mutex::new(None);

pub(super) fn number() -> usize {
    OURS.lock().unwrap().as_ref().map_or(0, |(n, _)| *n)
}

/// Another copy was already running when this one started: it opens empty, never the other one's show a second time.
pub fn second() -> bool {
    number() > 0
}

/// `recovery.json` for the first copy, `recovery-2.json` for the second…; the same for other files each copy has.
pub(super) fn named(dir: &Path, stem: &str, n: usize, ext: &str) -> PathBuf {
    dir.join(if n == 0 { format!("{stem}{ext}") } else { format!("{stem}-{}{ext}", n + 1) })
}

pub(super) fn snapshot_of(dir: &Path, n: usize) -> PathBuf {
    named(dir, "recovery", n, ".json")
}

/// Takes copy `n`'s place, unless a running copy has it. (The lock is a file of its own: on Windows a locked file
/// can't be read.)
fn take(dir: &Path, n: usize) -> Option<File> {
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).read(true).open(named(dir, "recovery", n, ".lock")).ok()?;
    lock.try_lock().ok().map(|()| lock)
}

/// Beside a run's marker (`running-<pid>.lock`): which copy it was.
fn note_of(marker: &Path) -> Option<PathBuf> {
    let name = marker.file_name()?.to_str()?;
    Some(marker.with_file_name(format!("copy-{}", name.strip_prefix("running-")?.strip_suffix(".lock")?)))
}

/// Which copy a run was. (No note: 0.5.80 or older, which all used `recovery.json`.)
fn copy_of(marker: &Path) -> usize {
    note_of(marker).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

pub(super) fn forget(marker: &Path) {
    let _ = std::fs::remove_file(marker);
    if let Some(note) = note_of(marker) {
        let _ = std::fs::remove_file(note);
    }
}

/// A Phosphor from before 0.5.81 is running: it writes `recovery.json` and holds no place.
fn older_one_running(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().map(|e| e.path()).any(|p| note_of(&p).is_some_and(|note| !note.exists()) && held(&p))
}

/// Takes a place for this run: that of a copy that ended by itself first (its show comes back), else the first free
/// one. Returns the markers of the runs that had the place before (empty = nothing ended by itself).
pub(super) fn begin(dir: &Path, marker: &Path) -> Vec<PathBuf> {
    let stale = stale_locks(dir, held);
    let ended: BTreeSet<usize> = stale.iter().map(|m| copy_of(m)).collect();
    let first_taken = older_one_running(dir);
    let found = ended.iter().copied().chain(0..COPIES).filter(|n| *n > 0 || !first_taken).find_map(|n| take(dir, n).map(|l| (n, l)));
    let Some((n, lock)) = found else { return Vec::new() };
    // (Before the marker itself: a marker with no note reads as an older Phosphor.)
    if let Some(note) = note_of(marker) {
        let _ = std::fs::write(note, n.to_string());
    }
    *OURS.lock().unwrap() = Some((n, lock));
    stale.into_iter().filter(|m| copy_of(m) == n).collect()
}

/// The place is free again (a normal quit).
pub(super) fn end(marker: &Path) {
    *OURS.lock().unwrap() = None;
    forget(marker);
}

/// Shows of copies that ended by themselves and never came back (the power went with two open: one is started
/// again): kept as project files, when they hold work that isn't in their own. (name, file)
pub fn keep_left() -> Vec<(String, PathBuf)> {
    dir().map_or(Vec::new(), |d| keep_left_in(&d, unix_now()))
}

fn keep_left_in(dir: &Path, now: u64) -> Vec<(String, PathBuf)> {
    let mut kept = Vec::new();
    let mut done = BTreeSet::new();
    for marker in stale_locks(dir, held) {
        let n = copy_of(&marker);
        if !done.contains(&n) {
            // (Taken: it's just coming back.)
            let Some(_lock) = take(dir, n) else { continue };
            let snapshot = snapshot_of(dir, n);
            match keep_if_unsaved(&snapshot, &dir.join("Recovered"), now) {
                Ok(Some(k)) => kept.push(k),
                Ok(None) => {}
                // (Couldn't be written: tried again next time, nothing is removed.)
                Err(()) => continue,
            }
            if n > 0 {
                let _ = std::fs::remove_file(snapshot);
            }
            done.insert(n);
        }
        forget(&marker);
    }
    kept
}

/// The show in a snapshot as a project file in `folder`, unless its own file has it all.
fn keep_if_unsaved(snapshot: &Path, folder: &Path, now: u64) -> Result<Option<(String, PathBuf)>, ()> {
    let Ok(text) = std::fs::read_to_string(snapshot) else { return Ok(None) };
    let Ok(snap) = serde_json::from_str::<serde_json::Value>(&text) else { return Ok(None) };
    let Some(comp) = snap.get("comp").filter(|c| !c.is_null()) else { return Ok(None) };
    let of = snap.get("of");
    let saved = of.and_then(|o| o.get("edited")).and_then(|e| e.as_bool()) == Some(false)
        && of.and_then(|o| o.get("path")).and_then(|p| p.as_str()).is_some_and(|p| Path::new(p).exists());
    if saved {
        return Ok(None);
    }
    let name = super::safe_start::name_in(&snap);
    let data = serde_json::to_vec(comp).map_err(|_| ())?;
    super::keep_in(folder, &name, now, &data).map(|copy| Some((name, copy))).ok_or(())
}

/// The last snapshot, on a normal quit. The next start opens `recovery.json`, so a second copy that quits last writes
/// it too; while the first one runs (or is coming back) that file is its own, and `unsaved` work goes into a project
/// file instead of being left where nothing reads it.
pub fn write_last(json: &str, unsaved: bool) {
    if let Some(d) = dir() {
        write_last_in(&d, number(), json, unsaved, unix_now());
    }
}

fn write_last_in(dir: &Path, n: usize, json: &str, unsaved: bool, now: u64) {
    let ours = snapshot_of(dir, n);
    let written = crate::project_files::write_whole(&ours, json).is_ok();
    if n == 0 {
        return;
    }
    let first_ended = stale_locks(dir, held).iter().any(|m| copy_of(m) == 0);
    let first = if first_ended || older_one_running(dir) { None } else { take(dir, 0) };
    let safe = match first {
        Some(_lock) => crate::project_files::write_whole(&snapshot_of(dir, 0), json).is_ok(),
        None => !unsaved || (written && keep_if_unsaved(&ours, &dir.join("Recovered"), now).is_ok()),
    };
    if safe {
        let _ = std::fs::remove_file(ours);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("phosphor-copies-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn snapshot(width: u32, path: &Path, edited: bool) -> String {
        let comp = phosphor_engine::Composition { width, ..Default::default() };
        let of = super::super::ProjectOf { path: Some(path.to_string_lossy().into_owned()), edited, ..Default::default() };
        serde_json::to_string(&super::super::Snapshot { comp: Some(std::sync::Arc::new(comp)), of: Some(of), ..Default::default() }).unwrap()
    }

    /// A run that ended by itself as copy `n`.
    fn ended(dir: &Path, pid: u32, n: usize) -> PathBuf {
        let marker = dir.join(format!("running-{pid}.lock"));
        std::fs::write(&marker, "").unwrap();
        std::fs::write(note_of(&marker).unwrap(), n.to_string()).unwrap();
        marker
    }

    /// (`begin` sets this process's place, so everything about it is one test.)
    #[test]
    fn each_copy_comes_back_with_its_own_show() {
        let dir = folder("place");
        let me = dir.join("running-1.lock");
        // Alone: the first place. A 0.5.80 that ended by itself left no note: also the first.
        assert!(begin(&dir, &me).is_empty());
        assert_eq!(number(), 0);
        end(&me);
        std::fs::write(dir.join("running-7.lock"), "").unwrap();
        assert_eq!(begin(&dir, &me), [dir.join("running-7.lock")]);
        assert_eq!(number(), 0);
        end(&me);
        forget(&dir.join("running-7.lock"));
        // The first one runs: the second place.
        let first = take(&dir, 0).unwrap();
        assert!(begin(&dir, &me).is_empty());
        assert_eq!((number(), std::fs::read_to_string(dir.join("copy-1")).unwrap().as_str()), (1, "1"));
        end(&me);
        assert!(!dir.join("copy-1").exists());
        // The second one ended by itself while the first runs: its own place again.
        let gone = ended(&dir, 8, 1);
        assert_eq!(begin(&dir, &me), std::slice::from_ref(&gone));
        assert_eq!(number(), 1);
        end(&me);
        // The first one runs and is an older Phosphor: it holds no place, only its marker.
        drop(first);
        forget(&gone);
        let old = File::create(dir.join("running-9.lock")).unwrap();
        old.try_lock().unwrap();
        assert!(begin(&dir, &me).is_empty());
        assert_eq!(number(), 1);
        end(&me);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_show_that_never_came_back_is_kept() {
        let dir = folder("left");
        let own = dir.join("Saved.phosphor");
        std::fs::write(&own, "x").unwrap();
        std::fs::write(snapshot_of(&dir, 0), snapshot(100, &own, true)).unwrap();
        std::fs::write(snapshot_of(&dir, 1), snapshot(222, Path::new("/shows/Late.phosphor"), true)).unwrap();
        std::fs::write(snapshot_of(&dir, 2), snapshot(333, &own, false)).unwrap();
        ended(&dir, 21, 1);
        ended(&dir, 22, 2);
        let kept = keep_left_in(&dir, 1_797_956_061);
        assert_eq!(kept.len(), 1, "the third has it all in its own file");
        assert_eq!(kept[0].0, "Late");
        assert_eq!(phosphor_engine::Composition::from_json(&std::fs::read_to_string(&kept[0].1).unwrap()).unwrap().width, 222);
        assert!(snapshot_of(&dir, 0).exists() && !snapshot_of(&dir, 1).exists() && stale_locks(&dir, held).is_empty());
        assert!(keep_left_in(&dir, 1_797_956_062).is_empty(), "once");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_second_copy_that_quits_leaves_the_first_ones_show_alone() {
        let dir = folder("quit");
        let (one, two) = (snapshot(1, Path::new("/a"), true), snapshot(2, Path::new("/b"), true));
        std::fs::write(snapshot_of(&dir, 0), &one).unwrap();
        let first = take(&dir, 0).unwrap();
        write_last_in(&dir, 1, &two, true, 1_797_956_061);
        assert_eq!(std::fs::read_to_string(snapshot_of(&dir, 0)).unwrap(), one);
        assert!(!snapshot_of(&dir, 1).exists());
        assert_eq!(std::fs::read_dir(dir.join("Recovered")).unwrap().count(), 1, "its unsaved work is kept");
        // The first one has quit: the next start opens this one.
        drop(first);
        write_last_in(&dir, 1, &two, true, 1_797_956_062);
        assert_eq!(std::fs::read_to_string(snapshot_of(&dir, 0)).unwrap(), two);
        // The first one just ended by itself and is coming back: its show stays.
        std::fs::write(snapshot_of(&dir, 0), &one).unwrap();
        ended(&dir, 31, 0);
        write_last_in(&dir, 1, &two, false, 1_797_956_063);
        assert_eq!(std::fs::read_to_string(snapshot_of(&dir, 0)).unwrap(), one);
        let _ = std::fs::remove_dir_all(dir);
    }
}
