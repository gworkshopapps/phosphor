//! The graphics chip stopped finishing work while the render thread was drawing, or right after it was turned off:
//! the next start leaves the thread off and says so (report #534: on an Intel Mac the chip stopped 14 seconds after
//! the switch went on, and the restart would have turned it on again: the settings aren't saved on that way out).
//! Kept in a small file beside the settings until they're saved again.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// A chip that stops this soon after the thread was turned off still counts as its doing.
const JUST_OFF: Duration = Duration::from_secs(60);

fn path() -> Option<PathBuf> {
    crate::show::storage_dir().map(|d| d.join("render-thread-stalled.txt"))
}

/// Was the thread part of it? `off_for` = how long ago it was turned off (None = not in this run).
pub fn involved(on: bool, off_for: Option<Duration>) -> bool {
    on || off_for.is_some_and(|t| t < JUST_OFF)
}

/// Tests (`PHOSPHOR_TEST_GPU_STOPPED=seconds`): that long after the first look the chip is taken for stopped, with no
/// stuck work given to it. (Only asked while the thread is involved, so the start after it isn't ended again.)
pub fn simulated() -> bool {
    static AT: std::sync::OnceLock<Option<web_time::Instant>> = std::sync::OnceLock::new();
    let at = AT.get_or_init(|| {
        let secs = std::env::var("PHOSPHOR_TEST_GPU_STOPPED").ok()?.parse::<u64>().ok()?;
        Some(web_time::Instant::now() + Duration::from_secs(secs))
    });
    at.is_some_and(|t| web_time::Instant::now() >= t)
}

/// The next start leaves the thread off.
pub fn note() {
    if let Some(p) = path()
        && let Err(e) = std::fs::write(p, "off")
    {
        log::warn!("couldn't note that the render thread stays off: {e}");
    }
}

/// What this start does with the saved switch: (on, the chip stopped last time). It's said whatever was saved: the
/// settings are written every few minutes only, so a switch turned on just before the stall is saved as off.
pub fn at_start(saved: bool) -> (bool, bool) {
    after(saved, path().as_deref())
}

fn after(saved: bool, file: Option<&Path>) -> (bool, bool) {
    let stalled = file.is_some_and(Path::exists);
    (saved && !stalled, stalled)
}

/// The settings hold the switch as it is now: the note has done its work.
pub fn settled() {
    if let Some(p) = path().filter(|p| p.exists()) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chip_that_stops_with_the_thread_on_or_just_off_is_put_down_to_it() {
        assert!(involved(true, None));
        assert!(involved(false, Some(Duration::from_secs(6))), "as in #534");
        assert!(!involved(false, Some(Duration::from_secs(600))));
        assert!(!involved(false, None), "never on in this run");
    }

    #[test]
    fn after_a_stall_the_saved_switch_stays_off_until_the_settings_are_saved() {
        let dir = std::env::temp_dir().join(format!("phosphor-stalled-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        assert_eq!(after(true, Some(&file)), (true, false), "nothing happened: as it was left");
        std::fs::write(&file, "off").unwrap();
        assert_eq!(after(true, Some(&file)), (false, true), "off, and said");
        assert_eq!(after(false, Some(&file)), (false, true), "turned on so lately that it wasn't saved: said too");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(after(false, Some(&file)), (false, false), "nothing to say");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
