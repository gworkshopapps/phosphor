//! Safe start: a show that ends Phosphor within moments of every start isn't opened once more. It's kept as a project
//! file of its own first (never read here: reading it may be what goes wrong), then Phosphor opens without it and asks.

use super::{Snapshot, dir, read_snapshot, snapshot_path, unix_now};
use std::path::{Path, PathBuf};

/// This many ends in two minutes (the list the watchdog keeps in crashes.txt) and the show isn't opened by itself.
pub(super) const LOOP: usize = 4;

/// The show that was left out, while Phosphor asks what to do with it. recovery.json stays as it is until then.
pub struct SafeStart {
    /// Its name, for the question.
    pub name: String,
    /// The file it's kept in.
    pub copy: PathBuf,
}

impl SafeStart {
    /// The show after all, as the last run left it.
    pub fn snapshot(&self) -> Option<Snapshot> {
        read_snapshot(&std::fs::read_to_string(snapshot_path()?).ok()?)
    }
}

/// While this file is there the question hasn't been answered (it holds the copy's path): Phosphor closed before that
/// asks again on the next start.
fn asking() -> Option<PathBuf> {
    dir().map(|d| d.join("safe-start"))
}

/// The question is answered.
pub fn answered() {
    if let Some(p) = asking() {
        let _ = std::fs::remove_file(p);
    }
}

/// At the start: whether the last show is left out this time. `ended` = the last run ended without a quit, and when
/// it had started.
pub(super) fn begin(ended: Option<u64>) -> Option<SafeStart> {
    let marker = asking()?;
    let kept = std::fs::read_to_string(&marker).ok().map(|s| PathBuf::from(s.trim())).filter(|p| p.exists());
    if kept.is_none() && !ended.is_some_and(|started| in_a_loop(&crashes(), started)) {
        return None;
    }
    let text = std::fs::read_to_string(snapshot_path()?).ok()?;
    // (Couldn't be kept: the disk is full or read-only. Then the show opens as always, rather than being left out
    // with no copy of it.)
    let safe = keep(&text, &dir()?.join("Recovered"), unix_now(), kept)?;
    let _ = crate::project_files::write_whole(&marker, safe.copy.to_string_lossy().as_bytes());
    log::warn!("Phosphor ended {LOOP} times in a row soon after opening: started without the show, kept in the Recovered folder");
    Some(safe)
}

fn crashes() -> Vec<u64> {
    super::crashes_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|s| s.lines().filter_map(|l| l.trim().parse().ok()).collect()).unwrap_or_default()
}

/// Whether the run that just ended was one of a row of quick ends. The list only ever holds the ends of two minutes; one
/// from another day (this run ended with the computer, and its watchdog with it) is older than the run.
fn in_a_loop(crashes: &[u64], started: u64) -> bool {
    crashes.len() >= LOOP && crashes.last().is_some_and(|last| *last >= started)
}

/// The show in a snapshot's text as a project file in `folder` (or the `kept` one, from the last time it was asked).
fn keep(text: &str, folder: &Path, now: u64, kept: Option<PathBuf>) -> Option<SafeStart> {
    let snap: serde_json::Value = serde_json::from_str(text).ok()?;
    let comp = snap.get("comp").filter(|c| !c.is_null())?;
    let of = snap.get("of");
    let path = of.and_then(|o| o.get("path")).and_then(|p| p.as_str()).and_then(|p| Path::new(p).file_stem()).map(|n| n.to_string_lossy().into_owned());
    let account = || of.and_then(|o| o.get("cloud")).and_then(|c| c.get(1)).and_then(|n| n.as_str()).map(str::to_string);
    let name = path.or_else(account).unwrap_or_else(|| "My show".into());
    let copy = match kept {
        Some(copy) => copy,
        None => {
            std::fs::create_dir_all(folder).ok()?;
            let file: String = name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c }).take(80).collect();
            let copy = folder.join(format!("{file} {}.phosphor", crate::backups::stamp(now)));
            crate::project_files::write_whole(&copy, serde_json::to_vec(comp).ok()?).ok()?;
            copy
        }
    };
    Some(SafeStart { name, copy })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_row_of_quick_ends_leaves_the_show_out() {
        assert!(!in_a_loop(&[100, 110, 120], 115), "three: the watchdog still tries");
        assert!(in_a_loop(&[100, 110, 120, 130], 125));
        assert!(!in_a_loop(&[100, 110, 120, 130], 5_000), "a row from another day; this time the power went");
        assert!(!in_a_loop(&[], 0));
    }

    /// The show that's left out is a project file that opens, named after the show, and is written once.
    #[test]
    fn the_show_left_out_is_kept_as_a_project_file() {
        let folder = std::env::temp_dir().join(format!("phosphor-safe-start-{}", std::process::id()));
        let comp = phosphor_engine::Composition { width: 654, ..Default::default() };
        let of = super::super::ProjectOf { path: Some("/shows/Friday Night.phosphor".into()), cloud: None, edited: true };
        let text = serde_json::to_string(&Snapshot { comp: Some(std::sync::Arc::new(comp)), of: Some(of), ..Default::default() }).unwrap();
        let safe = keep(&text, &folder, 1_797_956_061, None).unwrap();
        assert_eq!(safe.name, "Friday Night");
        assert!(safe.copy.file_name().unwrap().to_string_lossy().starts_with("Friday Night 2026-"), "{:?}", safe.copy);
        let back = phosphor_engine::Composition::from_json(&std::fs::read_to_string(&safe.copy).unwrap()).unwrap();
        assert_eq!(back.width, 654);
        let again = keep(&text, &folder, 1_797_999_999, Some(safe.copy.clone())).unwrap();
        assert_eq!(again.copy, safe.copy);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(folder);
        assert!(keep("{\"comp\":null}", Path::new("/nowhere"), 0, None).is_none(), "no show in it: nothing to leave out");
    }
}
