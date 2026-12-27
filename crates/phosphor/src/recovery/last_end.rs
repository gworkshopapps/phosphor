//! How a run ended when nothing says so: neither Phosphor nor its watchdog wrote a word. Then the whole computer went
//! (a power cut, a blue screen) or both were ended at once, and the report only said "nothing in crash.log" (report
//! #489, 2026-12-24). The next start asks the system what happened and adds it to crash.log, before its report goes.
//! Only what kind of event and when: never a computer's or a person's name, or a path.

#[cfg(any(windows, test))]
use super::unix_now;
use super::{beat_state, log_line, logged_since};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The question is being looked into (on its own thread): the report waits for it.
static LOOKING: AtomicBool = AtomicBool::new(false);

pub fn looking() -> bool {
    LOOKING.load(Ordering::Acquire)
}

/// The last sign of life of runs that are gone.
#[derive(Debug, PartialEq)]
pub(super) struct Last {
    at: u64,
    state: String,
}

/// The newest heartbeat the runs with these markers left. None = their watchdog took it away, and said what it saw.
pub(super) fn last_beat(markers: &[PathBuf]) -> Option<Last> {
    let beat = |marker: &PathBuf| {
        let pid = marker.file_name()?.to_str()?.strip_prefix("running-")?.strip_suffix(".lock")?;
        let path = marker.with_file_name(format!("heartbeat-{pid}"));
        let at = path.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        Some(Last { at, state: beat_state(&std::fs::read_to_string(&path).unwrap_or_default()).to_string() })
    };
    markers.iter().filter_map(beat).max_by_key(|l| l.at)
}

/// Asks the system, on a thread of its own, and writes the answer to crash.log.
pub(super) fn look(last: Last) {
    LOOKING.store(true, Ordering::Release);
    let looked = std::thread::Builder::new().name("last-end".into()).spawn(move || {
        // (Started again by hand within a second: that run's watchdog may be about to say what it saw.)
        std::thread::sleep(std::time::Duration::from_millis(1500));
        if !said(super::crash_log_path().as_deref(), last.at) {
            let events = events_since(last.at);
            let line = line(&last, booted_at(), events.as_deref());
            if !said(super::crash_log_path().as_deref(), last.at) {
                log_line(&line);
            }
        }
        LOOKING.store(false, Ordering::Release);
    });
    if looked.is_err() {
        LOOKING.store(false, Ordering::Release);
    }
}

/// Does crash.log already say something about an end around then?
fn said(log: Option<&Path>, at: u64) -> bool {
    log.and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|log| logged_since(&log, at.saturating_sub(5)) || super::drive_went_around(&log, at))
}

/// Something the system wrote down: when, and what it means in words.
#[derive(Clone, Debug, PartialEq)]
struct Event {
    at: u64,
    kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    /// Someone or something asked Windows to shut down, restart or sign out.
    ShutdownAsked,
    /// Windows went down the ordinary way (its own note at the end of every shutdown and restart).
    ShutDown,
    /// Started again without having shut down (what Windows knows about how).
    WentDown(&'static str),
    /// Windows' stop code (" (0x116)": the graphics driver), when it was noted.
    BlueScreen(String),
    DriverReset,
    /// The person signed out of Windows (which ends every program of theirs).
    SignedOut,
    /// The computer went to sleep (menu, lid, on its own).
    Slept,
    /// Windows ran out of memory and said so.
    LowMemory,
    /// Windows' own note about Phosphor crashing (the module it happened in, the code) or not answering.
    Crashed(String),
    Hung,
}

impl Kind {
    fn words(&self) -> String {
        match self {
            Kind::ShutdownAsked => "a shutdown, restart or sign-out was asked for".into(),
            Kind::ShutDown => "Windows shut down the ordinary way".into(),
            Kind::WentDown(how) => format!("the computer had gone down without shutting down ({how})"),
            Kind::BlueScreen(code) => format!("Windows itself crashed (blue screen){code}"),
            Kind::DriverReset => "the graphics driver stopped answering and was restarted".into(),
            Kind::SignedOut => "signed out of Windows".into(),
            Kind::Slept => "the computer went to sleep".into(),
            Kind::LowMemory => "Windows was running out of memory".into(),
            Kind::Crashed(what) => format!("Windows noted a crash of Phosphor{what}"),
            Kind::Hung => "Windows noted Phosphor not answering".into(),
        }
    }
}

const UNKNOWN_HOW: &str = "power, reset button or a crash of Windows";

/// Seconds after the last sign of life within which a shutdown that was asked for is what ended Phosphor.
const SHUTDOWN_TAKES: u64 = 120;

/// The entry for crash.log. `events` = None: the system's own notes couldn't be read (which is said: silence there would
/// look like "nothing happened", reports #505 and #506).
fn line(last: &Last, booted: Option<u64>, events: Option<&[Event]>) -> String {
    let at = last.at;
    let unread = events.is_none();
    let events = events.unwrap_or_default();
    let went_down = events.iter().any(|e| matches!(e.kind, Kind::WentDown(_)));
    let blue = events.iter().any(|e| matches!(e.kind, Kind::BlueScreen(_)));
    let crashed = went_down || blue || events.iter().any(|e| matches!(e.kind, Kind::Crashed(_) | Kind::Hung));
    // (A few seconds: the clock is set right after a start.)
    let restarted = booted.is_some_and(|b| b > at + 5);
    // (A shutdown takes a while to reach Phosphor: 6 to 26 s on our own PC, drawing all along. So one asked for before the
    // last sign of life counts too, when the computer really was started again: report #510 said nothing of its restart.)
    let asked = events.iter().filter(|e| e.at <= at + SHUTDOWN_TAKES).any(|e| match e.kind {
        Kind::ShutdownAsked => e.at + 5 >= at || (restarted && e.at + SHUTDOWN_TAKES >= at),
        Kind::ShutDown | Kind::SignedOut => e.at + 5 >= at,
        _ => false,
    });
    let what = if asked && !crashed {
        // (Not a crash: `only_session_ends` knows these words, and no report goes.)
        "ended by Windows shutting down, restarting or signing out (not a crash)"
    } else if blue {
        "ended together with the computer: Windows crashed"
    } else if restarted || went_down {
        "ended together with the computer: it was started again since"
    } else if booted.is_some() {
        "ended without a word, its watchdog too, while the computer kept running"
    } else {
        "ended without a word, its watchdog too"
    };
    let mut out = format!("[{at}] {what}\n");
    if unread {
        out.push_str("  the computer's own notes about it couldn't be read\n");
    }
    if !last.state.is_empty() {
        out.push_str(&format!("  last frame: {}\n", last.state));
    }
    if let Some(b) = booted.filter(|_| restarted) {
        out.push_str(&format!("  computer started: {}\n", crate::backups::readable(b)));
    }
    // (Said out loud: a program ended from outside, by Task Manager or an antivirus, leaves no note at all. Reports #505
    // and #514 looked the same whether Windows had been asked or not.)
    if cfg!(any(windows, test)) && !unread && events.is_empty() && !restarted {
        out.push_str("  Windows noted nothing about it (no crash, driver reset, sleep or sign-out): ended from outside?\n");
    }
    for e in events.iter().take(8) {
        out.push_str(&format!("  {}: {}\n", crate::backups::readable(e.at), e.kind.words()));
    }
    out
}

/// When the computer was started (Unix seconds). On Windows a shutdown with Fast Startup doesn't count as one.
pub(super) fn booted_at() -> Option<u64> {
    #[cfg(windows)]
    {
        // SAFETY: only reads the time since the start.
        let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } / 1000;
        Some(unix_now().saturating_sub(up))
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: the system fills in a timeval of the size given.
        unsafe {
            let mut t: libc::timeval = std::mem::zeroed();
            let mut len = std::mem::size_of::<libc::timeval>();
            let ok = libc::sysctlbyname(c"kern.boottime".as_ptr(), (&raw mut t).cast(), &mut len, std::ptr::null_mut(), 0) == 0;
            (ok && t.tv_sec > 0).then_some(t.tv_sec as u64)
        }
    }
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        stat.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())
    }
}

#[cfg(not(windows))]
fn events_since(_at: u64) -> Option<Vec<Event>> {
    Some(Vec::new())
}

/// What Windows' event log has since then (None = it gave no answer, asked twice: a computer that has just started is
/// busy).
#[cfg(windows)]
fn events_since(at: u64) -> Option<Vec<Event>> {
    let from = at.saturating_sub(SHUTDOWN_TAKES);
    let query = |log: &str, which: &str| {
        let ask = || asked(log, &format!("*[System[({which}) and TimeCreated[timediff(@SystemTime) <= {}]]]", unix_now().saturating_sub(from) * 1000));
        ask().or_else(ask).map(|out| parse(&out))
    };
    let mut events = query("System", "EventID=41 or EventID=42 or EventID=506 or EventID=1001 or EventID=13 or EventID=1074 or EventID=2004 or EventID=4101 or EventID=6006 or EventID=6008 or EventID=7002")?;
    events.extend(query("Application", "EventID=1000 or EventID=1002")?);
    events.sort_by_key(|e| e.at);
    Some(around(events, at))
}

/// What happened from just before the last sign of life on; earlier than that, only a shutdown being asked for.
#[cfg_attr(not(windows), allow(dead_code))]
fn around(events: Vec<Event>, at: u64) -> Vec<Event> {
    events.into_iter().filter(|e| e.at + 5 >= at || e.kind == Kind::ShutdownAsked).collect()
}

/// `wevtutil`'s answer (None when it fails or takes longer than 45 s).
#[cfg(windows)]
fn asked(log: &str, query: &str) -> Option<String> {
    use std::io::Read as _;
    let child = crate::os::command("wevtutil").args(["qe", log, &format!("/q:{query}"), "/f:xml", "/c:50"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn();
    let mut child = child.ok()?;
    let mut pipe = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    let Ok(bytes) = rx.recv_timeout(std::time::Duration::from_secs(45)) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    child.wait().ok()?.success().then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// The events in `wevtutil … /f:xml`. Only the kinds above, from the parts of Windows that mean them.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse(xml: &str) -> Vec<Event> {
    let between = |text: &str, from: &str, to: char| text.split_once(from).and_then(|(_, r)| r.split_once(to)).map(|(v, _)| v.to_string());
    // (Attributes come in ' or ".)
    let attribute = |text: &str, name: &str| between(text, &format!("{name}='"), '\'').or_else(|| between(text, &format!("{name}=\""), '"'));
    xml.split("<Event ").skip(1).filter_map(|e| {
        let source = attribute(e.split_once("<Provider")?.1, "Name")?;
        let id: u32 = e.split_once("<EventID")?.1.split_once('>')?.1.split_once('<')?.0.trim().parse().ok()?;
        let at = unix_of(&attribute(e.split_once("<TimeCreated")?.1, "SystemTime")?)?;
        let data: Vec<&str> = e.split("<Data").skip(1).filter_map(|d| d.split_once('>')?.1.split_once('<').map(|(v, _)| v)).collect();
        let number = |name: &str| e.split("<Data").skip(1).find(|d| attribute(d, "Name").as_deref() == Some(name)).and_then(|d| between(d, ">", '<')).and_then(|v| v.trim().parse::<u64>().ok());
        let ours = data.first().is_some_and(|app| ["phosphor.exe", "phosphor.com"].contains(&app.to_lowercase().as_str()));
        let kind = match (id, source.as_str()) {
            // Its own words on how: a stop code, the power button held down, or neither (which Windows also says when it
            // had no time left to write one: Microsoft's notes on event 41).
            (41, "Microsoft-Windows-Kernel-Power") => match (number("BugcheckCode"), number("PowerButtonTimestamp")) {
                (Some(code), _) if code != 0 => Kind::BlueScreen(format!(" (0x{code:x})")),
                (_, Some(held)) if held != 0 => Kind::WentDown("the power button was held down"),
                (Some(_), _) => Kind::WentDown("no stop code noted: power, reset button or a hang"),
                _ => Kind::WentDown(UNKNOWN_HOW),
            },
            (6008, _) => Kind::WentDown(UNKNOWN_HOW),
            (1001, s) if s.contains("BugCheck") || s.contains("WER-SystemErrorReporting") => {
                // ("0x00000116 (0xffff…, …)": the code alone, never the addresses.)
                let code = data.first().and_then(|d| d.split_whitespace().next()?.strip_prefix("0x")).and_then(|c| u32::from_str_radix(c, 16).ok());
                Kind::BlueScreen(code.map_or(String::new(), |c| format!(" (0x{c:x})")))
            }
            (1074, _) => Kind::ShutdownAsked,
            (13, "Microsoft-Windows-Kernel-General") | (6006, "EventLog") => Kind::ShutDown,
            (4101, _) => Kind::DriverReset,
            (7002, "Microsoft-Windows-Winlogon") => Kind::SignedOut,
            (42 | 506, "Microsoft-Windows-Kernel-Power") => Kind::Slept,
            (2004, "Microsoft-Windows-Resource-Exhaustion-Detector") => Kind::LowMemory,
            (1000, "Application Error") if ours => {
                // The module's file name and the exception's code (application, version, stamp, module, version, stamp, code).
                let module = data.get(3).map(|m| m.rsplit(['\\', '/']).next().unwrap_or(m)).filter(|m| !m.is_empty());
                let code = data.get(6).filter(|c| !c.is_empty() && c.chars().all(|c| c.is_ascii_hexdigit() || c == 'x'));
                Kind::Crashed(format!("{}{}", module.map_or(String::new(), |m| format!(" in {m}")), code.map_or(String::new(), |c| format!(" (0x{})", c.trim_start_matches("0x")))))
            }
            (1002, "Application Hang") if ours => Kind::Hung,
            _ => return None,
        };
        Some(Event { at, kind })
    }).collect()
}

/// "2026-12-24T19:12:40.123Z" (UTC) → seconds since 1970.
#[cfg_attr(not(windows), allow(dead_code))]
fn unix_of(time: &str) -> Option<u64> {
    let digits: String = time.split('.').next()?.chars().filter(|c| c.is_ascii_digit() || *c == 'T').collect();
    crate::calendar::utc_seconds(&digits).and_then(|t| u64::try_from(t).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u64 = 1_798_139_560; // 2026-12-24 19:12:40 UTC

    fn event(source: &str, id: u32, time: &str, data: &[&str]) -> String {
        let data: String = data.iter().map(|d| format!("<Data>{d}</Data>")).collect();
        format!("<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='{source}'/><EventID Qualifiers='0'>{id}</EventID><TimeCreated SystemTime='{time}'/><Computer>JANES-PC</Computer></System><EventData>{data}</EventData></Event>\n")
    }

    fn last() -> Last {
        Last { at: AT, state: "window minimized=no, 1 outputs open".into() }
    }

    #[test]
    fn windows_events_say_what_happened_and_no_names() {
        let xml = event("Microsoft-Windows-Kernel-Power", 41, "2026-12-24T19:20:00.1234567Z", &["159"])
            + &event("Microsoft-Windows-WER-SystemErrorReporting", 1001, "2026-12-24T19:20:20.0Z", &["0x9f", r"C:\Windows\MEMORY.DMP"])
            + &event("Application Error", 1000, "2026-12-24T19:12:41.0Z", &["Phosphor.exe", "0.5.88.0", "abc", "ig9icd64.dll", "27.20", "def", "c0000005", "0001", "12", "x", r"C:\Users\Jane\Phosphor.exe"])
            + &event("Application Error", 1000, "2026-12-24T19:12:42.0Z", &["other.exe"])
            + &event("Something else", 41, "2026-12-24T19:12:42.0Z", &[]);
        let events = parse(&xml);
        assert_eq!(events.iter().map(|e| e.kind.clone()).collect::<Vec<_>>(), [Kind::WentDown(UNKNOWN_HOW), Kind::BlueScreen(" (0x9f)".into()), Kind::Crashed(" in ig9icd64.dll (0xc0000005)".into())]);
        assert_eq!(events[2].at, AT + 1);
        let text = line(&last(), Some(AT + 400), Some(&events));
        assert!(text.starts_with(&format!("[{AT}] ended together with the computer: Windows crashed\n")), "{text}");
        assert!(text.contains("ig9icd64.dll") && !text.contains("Jane") && !text.contains("JANE") && !text.contains(r"C:\"), "{text}");
        assert!(!super::super::only_session_ends(&text));
    }

    /// Report #514: ended while the computer kept running. Each thing Windows can do to a program is told apart, and so
    /// is Windows knowing nothing.
    #[test]
    fn an_end_while_the_computer_kept_running_says_what_windows_knew() {
        let told = |xml: &str| line(&last(), Some(AT - 9000), Some(&around(parse(xml), AT)));
        let noted = |source: &str, id: u32| told(&event(source, id, "2026-12-24T19:12:43.0Z", &[]));
        assert!(told("").contains("Windows noted nothing about it"), "{}", told(""));
        for (source, id, words) in [
            ("Microsoft-Windows-Kernel-Power", 42, "went to sleep"),
            ("Microsoft-Windows-Kernel-Power", 506, "went to sleep"),
            ("Microsoft-Windows-Resource-Exhaustion-Detector", 2004, "out of memory"),
            ("Display", 4101, "graphics driver stopped answering"),
        ] {
            let text = noted(source, id);
            assert!(text.contains(words) && text.contains("ended without a word") && !text.contains("noted nothing"), "{text}");
            assert!(!super::super::only_session_ends(&text), "still reported: {text}");
        }
        assert!(super::super::only_session_ends(&noted("Microsoft-Windows-Winlogon", 7002)), "signing out is no crash");
        // Not read at all is not the same as nothing noted.
        assert!(!line(&last(), Some(AT - 9000), None).contains("noted nothing"));
    }

    /// An ordinary restart as our own PC noted it: asked for 14 s before the end, Phosphor drawing for most of them.
    #[test]
    fn a_restart_asked_for_a_while_before_is_no_crash() {
        let ends = super::super::only_session_ends;
        let asked = event("User32", 1074, "2026-12-24T19:12:25.4Z", &["x"]);
        let done = event("EventLog", 6006, "2026-12-24T19:12:51.6Z", &[]) + &event("Microsoft-Windows-Kernel-General", 13, "2026-12-24T19:12:59.5Z", &[]);
        let told = |xml: &str, booted: u64| line(&last(), Some(booted), Some(&around(parse(xml), AT)));
        for xml in [asked.clone(), done.clone(), asked.clone() + &done] {
            assert!(ends(&told(&xml, AT + 60)), "{}", told(&xml, AT + 60));
        }
        // Called off (the computer kept running), or long before: not what ended Phosphor.
        assert!(!ends(&told(&asked, AT - 9000)));
        assert!(!ends(&told(&event("User32", 1074, "2026-12-24T19:02:00.0Z", &[]), AT + 60)));
        // An earlier shutdown's end says nothing about this one, and a computer that went down hard is still reported.
        assert!(!ends(&told(&event("EventLog", 6006, "2026-12-24T19:11:40.0Z", &[]), AT + 60)));
        let hard = event("Microsoft-Windows-Kernel-Power", 41, "2026-12-24T19:14:00.0Z", &[]);
        assert!(!ends(&told(&(asked + &hard), AT + 60)));
        assert!(!ends(&told("", AT + 60)), "nothing noted at all: still reported");
    }

    /// Windows' note about a hard stop says how it came about, when it knows.
    #[test]
    fn a_hard_stop_says_how() {
        let note = |code: &str, button: &str| {
            let xml = event("Microsoft-Windows-Kernel-Power", 41, "2026-12-24T19:20:00.0Z", &[]);
            let data = format!("<EventData><Data Name='BugcheckCode'>{code}</Data><Data Name='BugcheckParameter1'>0xffffe00012345678</Data><Data Name='PowerButtonTimestamp'>{button}</Data></EventData>");
            line(&last(), Some(AT + 400), Some(&parse(&xml.replace("<EventData></EventData>", &data))))
        };
        assert!(note("278", "0").contains("Windows crashed\n") && note("278", "0").contains("(blue screen) (0x116)"), "{}", note("278", "0"));
        assert!(!note("278", "0").contains("ffffe000"));
        assert!(note("0", "133111111111111111").contains("power button was held down"));
        assert!(note("0", "0").contains("no stop code noted") && note("0", "0").contains("started again since"));
    }

    #[test]
    fn a_shutdown_is_no_crash_and_the_rest_is_told_apart() {
        let asked = |after: u64| Event { at: AT + after, kind: Kind::ShutdownAsked };
        assert!(super::super::only_session_ends(&line(&last(), Some(AT + 60), Some(&[asked(3)]))));
        // Hours later, or after Phosphor crashed: that shutdown isn't what ended it.
        assert!(!super::super::only_session_ends(&line(&last(), Some(AT), Some(&[asked(7200)]))));
        assert!(!super::super::only_session_ends(&line(&last(), Some(AT + 60), Some(&[Event { at: AT, kind: Kind::Crashed(String::new()) }, asked(3)]))));
        assert!(line(&last(), Some(AT + 60), Some(&[])).contains("started again since"));
        assert!(line(&last(), Some(AT - 60), Some(&[])).contains("the computer kept running"));
        assert!(!line(&last(), None, Some(&[])).contains("computer"));
    }

    /// Nothing noted and nothing readable are told apart (and an end nobody can explain is still reported).
    #[test]
    fn notes_that_could_not_be_read_are_said() {
        let unread = line(&last(), Some(AT + 60), None);
        assert!(unread.contains("couldn't be read") && unread.contains("started again since"), "{unread}");
        assert!(!super::super::only_session_ends(&unread));
        assert!(!line(&last(), Some(AT + 60), Some(&[])).contains("couldn't be read"));
    }

    #[test]
    fn the_newest_heartbeat_counts_and_a_log_that_says_it_already_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("phosphor-last-end-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("running-77.lock");
        assert_eq!(last_beat(std::slice::from_ref(&marker)), None, "its watchdog took the heartbeat away");
        std::fs::write(dir.join("heartbeat-77"), "12 window minimized=no   ").unwrap();
        let found = last_beat(&[marker, dir.join("running.lock")]).unwrap();
        assert_eq!(found.state, "window minimized=no");
        assert!(unix_now().abs_diff(found.at) < 5);
        let log = dir.join("crash.log");
        assert!(!said(Some(&log), found.at));
        std::fs::write(&log, format!("[{}] froze\n", found.at - 100)).unwrap();
        assert!(!said(Some(&log), found.at));
        std::fs::write(&log, format!("[{}] ended without quitting\n", found.at + 1)).unwrap();
        assert!(said(Some(&log), found.at));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real system answers: it was started before now, and its events (if any) can be read.
    #[test]
    fn this_computer_answers() {
        let booted = booted_at().unwrap();
        assert!(booted > 1_600_000_000 && booted <= unix_now() + 1, "{booted}");
        let events = events_since(unix_now() - 30 * 86_400).expect("the system's notes can be read");
        println!("LAST_END started {}, {} events: {:?}", crate::backups::readable(booted), events.len(), events.iter().take(6).collect::<Vec<_>>());
        assert!(events.iter().all(|e| e.at <= unix_now() + 1));
    }
}
