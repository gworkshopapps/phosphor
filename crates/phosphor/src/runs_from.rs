//! Mac: where this Phosphor runs from. Opened inside its disk image or from a USB drive, it can lose its own program
//! while it runs: macOS then can't load the next piece of it, and that ended a show with half a line in crash.log
//! (reports #516, #517, an app started that way repeats it) or, on Apple silicon, left it hanging at full load with its
//! watchdog. So Phosphor offers to move itself to Applications (`app/runs_from.rs`), and until then `guard` (macOS' own
//! shell, which doesn't live on that drive) ends it and says why.

use std::os::macos::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The app bundle this runs from, when that is on another drive or a disk image (looked at once).
pub fn other_drive() -> Option<&'static Path> {
    static PLACE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    PLACE.get_or_init(|| away(&original(&crate::update::current_bundle()?))).as_deref()
}

/// `bundle`, when it isn't on the disk macOS keeps this computer's own files on.
fn away(bundle: &Path) -> Option<PathBuf> {
    (device(bundle)? != device(Path::new("/private/var"))?).then(|| bundle.to_path_buf())
}

fn device(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.st_dev())
}

/// A downloaded app runs from a stand-in folder until it's moved (App Translocation): where it really is.
fn original(bundle: &Path) -> PathBuf {
    if !bundle.to_string_lossy().contains("/AppTranslocation/") {
        return bundle.to_path_buf();
    }
    mounted_from(bundle).filter(|p| p.is_absolute() && !p.starts_with("/dev") && p.exists()).unwrap_or_else(|| bundle.to_path_buf())
}

/// What is mounted where `path` is: a disk ("/dev/disk3s5"), or the folder a stand-in shows.
fn mounted_from(path: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statfs is valid, statfs only fills it, and the name in it ends with a zero.
    let name = unsafe {
        let mut fs: libc::statfs = std::mem::zeroed();
        if libc::statfs(path.as_ptr(), &mut fs) != 0 {
            return None;
        }
        std::ffi::CStr::from_ptr(fs.f_mntfromname.as_ptr()).to_owned()
    };
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(name.as_bytes())))
}

use crate::crash_signals::drive::WENT;

/// Looks once a second whether the bundle's drive is still there. (Gone = the app isn't there AND its folder is on another
/// disk than before, or is gone too: an update moves the app aside for a moment in the same folder.) Also once after
/// Phosphor ended: a missing piece of its program may have ended it first, and its crash handler (`crash_signals::drive`)
/// may have said so already; without the marker of a running Phosphor it was quit. The leading new line: a crash may
/// have begun a line it couldn't finish.
const GUARD: &str = r#"
while :; do
  kill -0 "$1" 2>/dev/null; ended=$?
  if [ ! -e "$3" ] && [ "$(/usr/bin/stat -f %d "$4" 2>/dev/null)" != "$5" ]; then
    kill -9 "$2" "$1" 2>/dev/null
    if [ -e "$8" ] && ! /usr/bin/tail -n 1 "$6" | /usr/bin/grep -qF "$7"; then
      printf '\n[%s] %s\n' "$(/bin/date +%s)" "$7" >> "$6"
    fi
    exit
  fi
  [ $ended = 0 ] || exit
  sleep 1
done
"#;

/// Ends this Phosphor and its watchdog when the drive it runs from goes away (nothing on the computer's own disk).
pub fn guard(watchdog: Option<u32>) {
    let (Some(bundle), Some(log), Some(marker)) = (other_drive(), crate::recovery::crash_log_path(), crate::recovery::lock_path(std::process::id())) else { return };
    crate::crash_signals::drive::watch(bundle);
    log::info!("Phosphor runs from another drive or a disk image");
    let _ = guard_command(std::process::id(), watchdog, bundle, &log, &marker).map(|mut c| c.spawn());
}

fn guard_command(pid: u32, watchdog: Option<u32>, bundle: &Path, log: &Path, marker: &Path) -> Option<std::process::Command> {
    let folder = bundle.parent()?;
    let mut c = crate::os::command("/bin/sh");
    // (Without a watchdog: the app's own number twice, never 0, which would mean "everything beside me".)
    c.args(["-c", GUARD, "phosphor-drive"]).arg(pid.to_string()).arg(watchdog.unwrap_or(pid).to_string());
    c.arg(bundle).arg(folder).arg(device(folder)?.to_string()).arg(log).arg(WENT).arg(marker);
    c.current_dir("/").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    Some(c)
}

/// The Intel version on a Mac with an Apple chip: macOS translates it as it runs (Rosetta).
pub fn translated() -> bool {
    let (mut on, mut len) = (0i32, std::mem::size_of::<i32>());
    // SAFETY: sysctlbyname writes at most `len` bytes into the number we own.
    let ok = unsafe { libc::sysctlbyname(c"sysctl.proc_translated".as_ptr(), (&raw mut on).cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
    ok && on == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_own_disk_is_not_another_drive() {
        assert_eq!(away(&std::env::temp_dir()), None);
        assert_eq!(away(Path::new("/no such place/Phosphor.app")), None);
        // (/dev is a file system of its own, on every Mac.)
        assert_eq!(away(Path::new("/dev")), Some("/dev".into()));
        assert_eq!(original(Path::new("/Applications/Phosphor.app")), Path::new("/Applications/Phosphor.app"));
        assert!(mounted_from(Path::new("/private/var")).is_some_and(|p| p.starts_with("/dev")));
    }

    /// A pretend drive with an app on it, and a crash.log a crash began to write.
    struct Pretend {
        dir: PathBuf,
        folder: PathBuf,
        bundle: PathBuf,
        log: PathBuf,
        marker: PathBuf,
    }

    fn pretend(name: &str) -> Pretend {
        let dir = std::env::temp_dir().join(format!("phosphor-runs-from-{name}-{}", std::process::id()));
        let folder = dir.join("drive");
        let p = Pretend { bundle: folder.join("Phosphor.app"), log: dir.join("crash.log"), marker: dir.join("running-1.lock"), dir, folder };
        std::fs::create_dir_all(&p.bundle).unwrap();
        std::fs::write(&p.log, "[5] crashed: SIGBUS\n  main thread at: ").unwrap();
        std::fs::write(&p.marker, "").unwrap();
        p
    }

    fn sleeper() -> std::process::Child {
        std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap()
    }

    /// Really run: an update moving the app aside is left alone, a drive that went ends both and says why.
    #[test]
    fn a_drive_that_went_ends_both_and_says_why() {
        let p = pretend("went");
        let (mut app, mut dog) = (sleeper(), sleeper());
        let mut guard = guard_command(app.id(), Some(dog.id()), &p.bundle, &p.log, &p.marker).unwrap().spawn().unwrap();
        std::fs::rename(&p.bundle, p.folder.join("Phosphor.old.app")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1600));
        assert!(app.try_wait().unwrap().is_none(), "an update in the same folder isn't a drive that went");
        std::fs::remove_dir_all(&p.folder).unwrap();
        guard.wait().unwrap();
        app.wait().unwrap();
        dog.wait().unwrap();
        let said = std::fs::read_to_string(&p.log).unwrap();
        let last = said.lines().last().unwrap();
        assert!(last.starts_with('[') && last.ends_with(WENT), "{said}");
        let _ = std::fs::remove_dir_all(p.dir);
    }

    /// The missing program ended Phosphor before the helper looked (the Intel version, 2026-12-26): said all the same,
    /// once, and not after an ordinary quit.
    #[test]
    fn an_end_before_the_helper_looked_is_said_once() {
        for (name, quit, said_already, times) in [("first", false, false, 1), ("said", false, true, 1), ("quit", true, false, 0)] {
            let p = pretend(name);
            if quit {
                std::fs::remove_file(&p.marker).unwrap();
            }
            if said_already {
                std::fs::write(&p.log, format!("[9] {WENT}\n")).unwrap();
            }
            let (mut app, mut dog) = (sleeper(), sleeper());
            let mut guard = guard_command(app.id(), Some(dog.id()), &p.bundle, &p.log, &p.marker).unwrap();
            app.kill().unwrap();
            app.wait().unwrap();
            std::fs::remove_dir_all(&p.folder).unwrap();
            guard.status().unwrap();
            dog.wait().unwrap();
            assert_eq!(std::fs::read_to_string(&p.log).unwrap().matches(WENT).count(), times, "{name}");
            let _ = std::fs::remove_dir_all(p.dir);
        }
    }
}
