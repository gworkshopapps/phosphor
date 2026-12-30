//! Opening and revealing files the platform's way: Finder on the Mac, Explorer on Windows, xdg-open elsewhere.
//! One place for it (it used to be `Command::new("open")` all over the app).

use std::path::Path;
use std::process::Command;

/// A child process (FFmpeg, yt-dlp, curl, …) that opens no window of its own. The Windows app has no console, so a
/// console program it starts would otherwise flash up a terminal window. Use this instead of `Command::new`.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Opens a file, folder or app with the system (a folder shows in Finder / Explorer).
pub fn open(path: impl AsRef<Path>) {
    let p = path.as_ref();
    let _ = if cfg!(target_os = "macos") {
        Command::new("open").arg(p).spawn()
    } else if cfg!(windows) {
        Command::new("explorer").arg(p).spawn()
    } else {
        Command::new("xdg-open").arg(p).spawn()
    };
}

/// Starts an app (macOS bundle) as a process of its own, whether or not it's running already.
pub fn open_another(app: impl AsRef<Path>) {
    let _ = Command::new("open").arg("-n").arg(app.as_ref()).spawn();
}

/// Opens a web page in one browser (`web_media::BROWSERS` names: "brave", "chrome"…), so a sign-in lands where
/// Phosphor reads it from; the default browser when that one can't be opened.
pub fn open_url_in(browser: &str, url: &str) {
    if cfg!(target_os = "macos") {
        let app = match browser {
            "safari" => "Safari",
            "chrome" => "Google Chrome",
            "brave" => "Brave Browser",
            "firefox" => "Firefox",
            "edge" => "Microsoft Edge",
            _ => "",
        };
        if !app.is_empty() {
            // (macOS may take its time, or ask something first: not the window's.)
            let url = url.to_string();
            let _ = std::thread::Builder::new().name("open-link".into()).spawn(move || {
                if !Command::new("open").args(["-a", app, &url]).status().is_ok_and(|s| s.success()) {
                    open(&url);
                }
            });
            return;
        }
    }
    open(url);
}

/// What a button for `reveal` says, in this system's own words.
pub const SHOW_IN: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in Explorer"
} else {
    "Show in its folder"
};

/// Shows a file selected in its folder.
pub fn reveal(path: impl AsRef<Path>) {
    let p = path.as_ref();
    let _ = if cfg!(target_os = "macos") {
        Command::new("open").arg("-R").arg(p).spawn()
    } else if cfg!(windows) {
        Command::new("explorer").arg(format!("/select,{}", p.display())).spawn()
    } else {
        Command::new("xdg-open").arg(p.parent().unwrap_or(p)).spawn()
    };
}

/// The macOS version this runs on (e.g. (13, 4)); (0, 0) elsewhere or when it can't tell. Read once.
pub fn macos_version() -> (u32, u32) {
    static VERSION: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *VERSION.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            let mut buf = [0u8; 32];
            let mut len = buf.len();
            // SAFETY: sysctlbyname writes at most `len` bytes into the buffer we own.
            let ok = unsafe { libc::sysctlbyname(c"kern.osproductversion".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
            if ok {
                return parse_version(&String::from_utf8_lossy(&buf[..len.saturating_sub(1)]));
            }
        }
        (0, 0)
    })
}

fn parse_version(s: &str) -> (u32, u32) {
    let mut parts = s.trim().trim_end_matches('\0').split('.').map(|p| p.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

/// Running on macOS `major.minor` or later (false on other systems).
pub fn macos_at_least(major: u32, minor: u32) -> bool {
    macos_version() >= (major, minor)
}

/// Lets this program have more files and connections open at once. A Mac app starts with 256 in all; each phone in the
/// audience takes two, so a room of about 100 left none for the next movie, the save or the operator's own remote.
/// (1024 as on Linux, and no more: some system calls can't take a number above it.) Returns how many it may have now.
#[cfg(unix)]
pub fn allow_more_files() -> u64 {
    const FILES: [libc::rlim_t; 3] = [1024, 768, 512];
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls only read or fill the struct we own.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) != 0 {
            return 0;
        }
        // (Refused: the next smaller number, else it goes on with what it has.)
        for n in FILES.into_iter().map(|n| n.min(l.rlim_max)).filter(|n| *n > l.rlim_cur) {
            let more = libc::rlimit { rlim_cur: n, rlim_max: l.rlim_max };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &more) == 0 {
                l = more;
                break;
            }
        }
    }
    l.rlim_cur as u64
}

#[cfg(test)]
mod tests {
    /// A full audience (256 connections, two files each) and a show's own files fit.
    #[cfg(unix)]
    #[test]
    fn a_full_room_leaves_files_for_the_show() {
        assert!(super::allow_more_files() >= 1024);
        let many: Vec<_> = (0..600).map_while(|_| std::fs::File::open("/dev/null").ok()).collect();
        assert_eq!(many.len(), 600);
        // The programs it starts (FFmpeg for recording and streams) get the same.
        let theirs = super::command("sh").args(["-c", "ulimit -n"]).output().unwrap();
        let theirs = String::from_utf8_lossy(&theirs.stdout).trim().to_string();
        assert!(theirs == "unlimited" || theirs.parse::<u64>().unwrap() >= 1024, "{theirs}");
    }

    #[test]
    fn versions_are_read() {
        assert_eq!(super::parse_version("10.15.7"), (10, 15));
        assert_eq!(super::parse_version("13.6"), (13, 6));
        #[cfg(target_os = "macos")]
        assert!(super::macos_version().0 >= 10, "{:?}", super::macos_version());
    }
}
