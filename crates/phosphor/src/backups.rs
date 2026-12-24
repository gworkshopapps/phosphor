//! Project backups and autosave: every save first copies the file that's there into "<name> Backups" next to it
//! (the newest `KEEP` stay), and a project that has a file can save itself every few minutes when it changed.
//! The project file itself is written gzip-compressed (owner 2026-12-17: small saves, for everyone; switch off in
//! Saving), autosaves plain unless chosen (no extra work mid-show). Copies can be compressed too. Same `.phosphor`
//! name either way: `project_files::read_project` opens plain and compressed alike, and a file may change between
//! them from one save to the next. All of it happens on the save thread. Settings (brightness menu › Saving): copies on
//! / off (off for new users: owner 2026-12-17, don't fill their disk), compressed for saves by hand / for autosaves.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static COMPRESS_FILE: AtomicBool = AtomicBool::new(true);
static COMPRESS_AUTOSAVE_FILE: AtomicBool = AtomicBool::new(false);
static KEEP_COPIES: AtomicBool = AtomicBool::new(true);

/// Save writes the project file compressed.
pub fn compress_file() -> bool {
    COMPRESS_FILE.load(Ordering::Relaxed)
}
pub fn set_compress_file(on: bool) {
    COMPRESS_FILE.store(on, Ordering::Relaxed);
}
/// Autosave writes the project file compressed.
pub fn compress_autosave_file() -> bool {
    COMPRESS_AUTOSAVE_FILE.load(Ordering::Relaxed)
}
pub fn set_compress_autosave_file(on: bool) {
    COMPRESS_AUTOSAVE_FILE.store(on, Ordering::Relaxed);
}
/// Whether a save (`auto` = by autosave) writes the project file compressed.
pub fn compress_file_for(auto: bool) -> bool {
    if auto { compress_autosave_file() } else { compress_file() }
}

/// `text` gzip-compressed.
pub fn gzip(text: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut gz = flate2::write::GzEncoder::new(Vec::with_capacity(text.len() / 4), flate2::Compression::default());
    std::io::Write::write_all(&mut gz, text)?;
    gz.finish()
}

/// A project file's text from its contents, plain or gzip-compressed.
pub fn project_text(bytes: Vec<u8>) -> std::io::Result<String> {
    if bytes.starts_with(&GZIP) {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&bytes[..]), &mut text)?;
        Ok(text)
    } else {
        String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

static COMPRESS: AtomicBool = AtomicBool::new(true);
static COMPRESS_AUTO: AtomicBool = AtomicBool::new(false);

/// Backup copies are made at all.
pub fn keep_copies() -> bool {
    KEEP_COPIES.load(Ordering::Relaxed)
}
pub fn set_keep_copies(on: bool) {
    KEEP_COPIES.store(on, Ordering::Relaxed);
}
/// Copies made by a save by hand are compressed.
pub fn compress() -> bool {
    COMPRESS.load(Ordering::Relaxed)
}
pub fn set_compress(on: bool) {
    COMPRESS.store(on, Ordering::Relaxed);
}
/// Copies made by autosave are compressed.
pub fn compress_auto() -> bool {
    COMPRESS_AUTO.load(Ordering::Relaxed)
}
pub fn set_compress_auto(on: bool) {
    COMPRESS_AUTO.store(on, Ordering::Relaxed);
}

/// Whether copies are kept, from the stored setting: as chosen, else off for a new user and on for someone who had
/// Phosphor before the setting existed (an update never changes what they had).
pub fn keep_copies_default(stored: Option<&str>, fresh_install: bool) -> bool {
    stored.map_or(!fresh_install, |v| v == "1")
}

/// Backups kept per project.
pub const KEEP: usize = 10;

/// The folder a project's backups go in: "Show Backups" next to "Show.phosphor".
pub fn folder(project: &Path) -> PathBuf {
    let stem = project.file_stem().map_or_else(|| "Project".into(), |s| s.to_string_lossy().into_owned());
    project.with_file_name(format!("{stem} Backups"))
}

/// What an autosave's backup has at the end of its name: autosaves keep their own `KEEP`, so they never push out
/// the backups of saves made by hand.
const AUTO: &str = " autosave";

/// Copies the file at `project` (if any) into its backups folder, named by the time (UTC), and drops the oldest
/// beyond `KEEP` of its kind (`auto` = made by autosave). Returns the copy's path.
pub fn back_up(project: &Path, unix_secs: u64, auto: bool) -> std::io::Result<Option<PathBuf>> {
    if !keep_copies() {
        return Ok(None);
    }
    back_up_as(project, unix_secs, auto, if auto { compress_auto() } else { compress() })
}

/// `back_up` with compression chosen here (tests; the settings are read by `back_up`).
pub fn back_up_as(project: &Path, unix_secs: u64, auto: bool, compressed: bool) -> std::io::Result<Option<PathBuf>> {
    if !project.exists() {
        return Ok(None);
    }
    let dir = folder(project);
    std::fs::create_dir_all(&dir)?;
    let stem = project.file_stem().map_or_else(|| "Project".into(), |s| s.to_string_lossy().into_owned());
    let ext = project.extension().map_or_else(|| "phosphor".into(), |e| e.to_string_lossy().into_owned());
    let kind = if auto { AUTO } else { "" };
    let copy = dir.join(format!("{stem} {}{kind}.{ext}", stamp(unix_secs)));
    if compressed {
        let text = std::fs::read(project)?;
        if text.starts_with(&GZIP) {
            std::fs::copy(project, &copy)?;
        } else {
            std::fs::write(&copy, gzip(&text)?)?;
        }
    } else {
        std::fs::copy(project, &copy)?;
    }
    // Oldest first by name (the stamp sorts by time), this kind only.
    let mut all: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.to_string_lossy() == ext))
        .filter(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().ends_with(AUTO)) == auto)
        .collect();
    all.sort();
    let extra = all.len().saturating_sub(KEEP);
    for old in &all[..extra] {
        let _ = std::fs::remove_file(old);
    }
    Ok(Some(copy))
}

/// The first bytes of a gzip file.
pub const GZIP: [u8; 2] = [0x1f, 0x8b];

/// "2026-10-22 14-05-33" (UTC) from Unix seconds: sorts by time, and is safe in a file name.
pub fn stamp(unix_secs: u64) -> String {
    let (date, secs) = civil(unix_secs);
    format!("{date} {:02}-{:02}-{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// "2026-10-22 14:05 UTC" from Unix seconds: when something happened, for a person to read.
pub fn readable(unix_secs: u64) -> String {
    let (date, secs) = civil(unix_secs);
    format!("{date} {:02}:{:02} UTC", secs / 3600, secs / 60 % 60)
}

/// The UTC date ("2026-10-22") and the seconds into that day.
fn civil(unix_secs: u64) -> (String, u64) {
    let days = (unix_secs / 86_400) as i64;
    let secs = unix_secs % 86_400;
    // Days since 1970-01-01 → civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (format!("{y:04}-{m:02}-{d:02}"), secs)
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_dates() {
        assert_eq!(stamp(0), "1970-01-01 00-00-00");
        assert_eq!(stamp(1_792_677_933), "2026-10-22 14-05-33");
        assert_eq!(stamp(951_782_400), "2000-02-29 00-00-00");
        assert_eq!(readable(1_796_464_775), "2026-12-05 09:59 UTC");
    }

    #[test]
    fn saves_keep_the_last_ten_versions() {
        let dir = std::env::temp_dir().join(format!("phosphor-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("Show.phosphor");
        assert_eq!(back_up_as(&project, 1, false, false).unwrap(), None, "nothing to back up yet");
        for k in 0..13u64 {
            std::fs::write(&project, format!("version {k}")).unwrap();
            back_up_as(&project, 1_792_677_933 + k, false, false).unwrap();
        }
        let mut kept: Vec<String> = std::fs::read_dir(folder(&project)).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
        kept.sort();
        assert_eq!(kept.len(), KEEP);
        assert!(!kept.contains(&"version 0".to_string()) && kept.contains(&"version 12".to_string()), "{kept:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Autosaves keep their own ten: a long night of autosaves leaves the saves made by hand alone.
    #[test]
    fn autosaves_dont_push_out_saves_by_hand() {
        let dir = std::env::temp_dir().join(format!("phosphor-autobackups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("Show.phosphor");
        for k in 0..3u64 {
            std::fs::write(&project, format!("hand {k}")).unwrap();
            back_up_as(&project, 1_792_677_933 + k, false, false).unwrap();
        }
        for k in 0..30u64 {
            std::fs::write(&project, format!("auto {k}")).unwrap();
            back_up_as(&project, 1_792_680_000 + k, true, false).unwrap();
        }
        let kept: Vec<String> = std::fs::read_dir(folder(&project)).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
        assert_eq!(kept.iter().filter(|k| k.starts_with("hand")).count(), 3, "{kept:?}");
        assert_eq!(kept.iter().filter(|k| k.starts_with("auto")).count(), KEEP, "{kept:?}");
        assert!(kept.contains(&"auto 29".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A compressed copy is smaller, opens as the project it was, and counts toward the same ten as plain ones
    /// (copies made before compression existed are still pruned with them).
    #[test]
    fn compressed_copies_open_and_count() {
        let dir = std::env::temp_dir().join(format!("phosphor-gzbackups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("Show.phosphor");
        let json = phosphor_engine::Composition::opening().to_json();
        for k in 0..13u64 {
            std::fs::write(&project, format!("{}{}", json, " ".repeat(k as usize))).unwrap();
            let copy = back_up_as(&project, 1_792_677_933 + k, false, k % 2 == 0).unwrap().unwrap();
            let read = crate::project_files::read_project(&copy).unwrap();
            assert_eq!(read.trim_end(), json, "copy {k} reads back");
            if k % 2 == 0 {
                assert!(std::fs::read(&copy).unwrap().starts_with(&GZIP));
                assert!(std::fs::metadata(&copy).unwrap().len() * 2 < json.len() as u64, "compressed");
                assert!(phosphor_engine::Composition::from_json(&read).is_ok());
            }
        }
        assert_eq!(std::fs::read_dir(folder(&project)).unwrap().count(), KEEP);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copies_off_for_new_users_only() {
        assert!(!keep_copies_default(None, true), "a new user starts without copies");
        assert!(keep_copies_default(None, false), "someone who had Phosphor keeps them");
        assert!(keep_copies_default(Some("1"), true));
        assert!(!keep_copies_default(Some("0"), false));
    }
}
