//! Windows' firewall, read only: does it let messages from the network reach this program? Windows asks once, when a
//! program first listens; "Cancel" there leaves a rule that blocks it for good, and "Allow" may cover private networks
//! only, while a lighting desk's own network (no internet) usually counts as public. Either way the port opens and
//! nothing ever arrives, though Wireshark shows the packets (ticket #470). The rules are read from the registry, where
//! any user may read them; Phosphor never changes them. Nothing to say on the Mac and Linux.

use eframe::egui;

/// Which networks may reach Phosphor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach {
    pub private: bool,
    pub public: bool,
}

/// One active inbound rule, as far as it matters here.
#[cfg(any(windows, test))]
struct Rule<'a> {
    block: bool,
    private: bool,
    public: bool,
    app: Option<&'a str>,
    /// Only for a service, a store app or one user: not about this program.
    other: bool,
    ports: Vec<&'a str>,
}

/// Reads "v2.10|Action=Block|Active=TRUE|Dir=In|Protocol=17|Profile=Private|App=C:\…|…" (None: not an active inbound UDP rule).
#[cfg(any(windows, test))]
fn rule(text: &str) -> Option<Rule<'_>> {
    let mut r = Rule { block: false, private: false, public: false, app: None, other: false, ports: Vec::new() };
    let (mut active, mut inbound, mut udp, mut domain) = (false, false, true, false);
    for (key, value) in text.split('|').filter_map(|f| f.split_once('=')) {
        match key {
            r"Action" => r.block = value.eq_ignore_ascii_case(r"Block"),
            r"Active" => active = value.eq_ignore_ascii_case(r"TRUE"),
            r"Dir" => inbound = value.eq_ignore_ascii_case(r"In"),
            r"Protocol" => udp = value == r"17" || value == r"256",
            r"Profile" => match value {
                r"Private" => r.private = true,
                r"Public" => r.public = true,
                _ => domain = true,
            },
            r"App" => r.app = Some(value),
            r"Svc" | r"AppPkgId" | r"LUOwn" => r.other = true,
            r"LPort" | r"LPort2_10" => r.ports.push(value),
            _ => {}
        }
    }
    // (No profile named = every one.)
    if !r.private && !r.public && !domain {
        (r.private, r.public) = (true, true);
    }
    (active && inbound && udp).then_some(r)
}

/// What the rules say about UDP `port` for the program `exe`; `on` = where the firewall is switched on.
#[cfg(any(windows, test))]
fn reach<'a>(rules: impl Iterator<Item = &'a str>, exe: &str, port: u16, on: Reach) -> Reach {
    let same = |app: &str| app.replace('/', "\\").to_lowercase() == exe.replace('/', "\\").to_lowercase();
    let covers = |p: &str| match p.split_once('-') {
        Some((a, b)) => a.parse::<u16>().is_ok_and(|a| a <= port) && b.parse::<u16>().is_ok_and(|b| port <= b),
        None => p.parse::<u16>() == Ok(port),
    };
    let (mut allowed, mut blocked) = (Reach { private: false, public: false }, Reach { private: false, public: false });
    for r in rules.filter_map(rule) {
        // A rule for this program (every port or this one), or one for this port and any program.
        let ours = !r.other && if let Some(app) = r.app { same(app) && (r.ports.is_empty() || r.ports.iter().any(|p| covers(p))) } else { r.ports.iter().any(|p| covers(p)) };
        if ours {
            let to = if r.block { &mut blocked } else { &mut allowed };
            to.private |= r.private;
            to.public |= r.public;
        }
    }
    // Blocking wins over allowing; no rule at all = kept out.
    Reach { private: !on.private || (allowed.private && !blocked.private), public: !on.public || (allowed.public && !blocked.public) }
}

/// What to tell someone who hears nothing (None = the firewall isn't why).
fn words(r: Reach) -> Option<&'static str> {
    match (r.private, r.public) {
        (true, true) => None,
        (true, false) => Some("Windows lets Phosphor hear private networks only. A lighting desk's own network usually counts as public: allow both."),
        (false, true) => Some("Windows lets Phosphor hear public networks only. Allow private ones too."),
        (false, false) => Some("Windows Firewall blocks Phosphor: nothing from the network can reach it. Allow it for private and public networks."),
    }
}

/// Lines under something that listens and hears nothing, when Windows' firewall may be why, with the way there.
/// (Asked again every few seconds, on a thread of its own: they go as soon as the setting is right.) `desk` = a
/// lighting desk, whose own network may count as public: said when only private ones are let through. For anything
/// else (a phone on the Wi-Fi) only a firewall that keeps everything out is worth a word.
pub fn warning(ui: &mut egui::Ui, port: u16, desk: bool) {
    let Some(r) = cached(port).filter(|r| desk || !(r.private || r.public)) else { return };
    let Some(text) = words(r) else { return };
    ui.colored_label(crate::theme::warn_words(), format!("{} {text}", egui_phosphor::regular::WARNING));
    if crate::ui::command(ui, "Open Windows' settings").on_hover_text("Choose Change settings, find Phosphor in the list and tick both boxes. It works at once").clicked() {
        open_settings();
    }
}

#[cfg(not(windows))]
fn cached(_port: u16) -> Option<Reach> {
    None
}
#[cfg(not(windows))]
fn open_settings() {}
/// The program that has a UDP port open.
#[cfg(not(windows))]
pub fn port_owner(_port: u16) -> Option<String> {
    None
}

#[cfg(windows)]
pub use here::port_owner;
#[cfg(windows)]
use here::{cached, open_settings};

#[cfg(windows)]
mod here {
    use super::{Reach, reach};
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Registry::*;

    const POLICY: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy";
    /// Rules an administrator hands out.
    const MANAGED: &str = r"SOFTWARE\Policies\Microsoft\WindowsFirewall";
    const EVERY: Duration = Duration::from_secs(4);

    #[derive(Default)]
    struct Asked {
        at: Option<Instant>,
        got: Option<Reach>,
    }
    static ASKED: LazyLock<Mutex<HashMap<u16, Asked>>> = LazyLock::new(Default::default);

    /// What was last read (None before the first answer); reads again in the background when that's a while ago.
    pub fn cached(port: u16) -> Option<Reach> {
        let mut all = ASKED.lock().ok()?;
        let a = all.entry(port).or_default();
        if a.at.is_none_or(|t| t.elapsed() > EVERY) {
            a.at = Some(Instant::now());
            let _ = std::thread::Builder::new().name("firewall-rules".into()).spawn(move || {
                let got = read(port);
                if let Ok(mut all) = ASKED.lock()
                    && let Some(a) = all.get_mut(&port)
                {
                    if a.got != got {
                        log::info!("Windows Firewall, udp/{port}: {got:?}");
                    }
                    a.got = got;
                }
            });
        }
        a.got
    }

    fn read(port: u16) -> Option<Reach> {
        let exe = std::env::current_exe().ok()?.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        let mut rules = values(&format!(r"{POLICY}\FirewallRules"))?;
        rules.extend(values(&format!(r"{MANAGED}\FirewallRules")).unwrap_or_default());
        let on = |profile: &str, policy: &str| number(&format!(r"{MANAGED}\{policy}"), r"EnableFirewall").or_else(|| number(&format!(r"{POLICY}\{profile}"), r"EnableFirewall")) != Some(0);
        let on = Reach { private: on(r"StandardProfile", r"PrivateProfile"), public: on(r"PublicProfile", r"PublicProfile") };
        Some(reach(rules.iter().map(String::as_str), &exe, port, on))
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn number(key: &str, name: &str) -> Option<u32> {
        let (mut out, mut size) = (0u32, 4u32);
        // SAFETY: both names end in a zero; `size` is the size of `out`.
        let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut out).cast(), &mut size) };
        (r == 0).then_some(out)
    }

    /// Every text value in a key.
    fn values(key: &str) -> Option<Vec<String>> {
        let mut k: HKEY = std::ptr::null_mut();
        // SAFETY: the name ends in a zero; `k` is closed below.
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), 0, KEY_READ, &mut k) } != 0 {
            return None;
        }
        let mut out = Vec::new();
        let (mut name, mut data) = (vec![0u16; 16384], vec![0u16; 32768]);
        for i in 0.. {
            let (mut n, mut d, mut kind) = (name.len() as u32, (data.len() * 2) as u32, 0u32);
            // SAFETY: the lengths given are the buffers' own.
            let r = unsafe { RegEnumValueW(k, i, name.as_mut_ptr(), &mut n, std::ptr::null(), &mut kind, data.as_mut_ptr().cast(), &mut d) };
            match r {
                0 if kind == REG_SZ => out.push(String::from_utf16_lossy(&data[..d as usize / 2]).trim_end_matches('\0').to_string()),
                // (0 = another kind; 234 = one longer than the buffer: not a rule.)
                0 | 234 => {}
                _ => break,
            }
        }
        // SAFETY: opened above.
        unsafe { RegCloseKey(k) };
        Some(out)
    }

    /// Windows' own "Allow an app through the firewall" page.
    pub fn open_settings() {
        if let Err(e) = crate::os::command("control.exe").args(["/name", "Microsoft.WindowsFirewall", "/page", "pageConfigureApps"]).spawn() {
            log::warn!("couldn't open the firewall settings: {e}");
        }
    }

    pub fn port_owner(port: u16) -> Option<String> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedUdpTable, MIB_UDPROW_OWNER_PID, UDP_TABLE_OWNER_PID};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
        const IPV4: u32 = 2;
        let mut size = 0u32;
        // SAFETY: a null table only asks for the size.
        unsafe { GetExtendedUdpTable(std::ptr::null_mut(), &mut size, 0, IPV4, UDP_TABLE_OWNER_PID, 0) };
        // (Room for sockets opened in between; u32s, so the rows are aligned.)
        let mut table = vec![0u32; size as usize / 4 + 256];
        size = (table.len() * 4) as u32;
        // SAFETY: `size` is the table's own size.
        if unsafe { GetExtendedUdpTable(table.as_mut_ptr().cast(), &mut size, 0, IPV4, UDP_TABLE_OWNER_PID, 0) } != 0 {
            return None;
        }
        // A count, then rows of (address, port in network order, process).
        let row = size_of::<MIB_UDPROW_OWNER_PID>() / 4;
        let rows = table.get(1..1 + table[0] as usize * row)?;
        let pid = rows.chunks_exact(row).find(|r| u16::from_be(r[1] as u16) == port).map(|r| r[2])?;
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        // SAFETY: the handle is checked and closed; `n` is the buffer's length.
        let ok = unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                return None;
            }
            let ok = QueryFullProcessImageNameW(p, 0, path.as_mut_ptr(), &mut n);
            CloseHandle(p);
            ok
        };
        (ok != 0).then(|| String::from_utf16_lossy(&path[..n as usize]).rsplit('\\').next().unwrap_or_default().to_string()).filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\Someone\AppData\Local\Programs\Phosphor\Phosphor.exe";
    const ON: Reach = Reach { private: true, public: true };

    fn ask(rules: &[&str]) -> (bool, bool) {
        let r = reach(rules.iter().copied(), EXE, 5568, ON);
        (r.private, r.public)
    }

    /// The rules Windows itself wrote on a PC (the names changed), and what they do there.
    #[test]
    fn windows_own_rules_are_understood() {
        let allow = r"v2.10|Action=Allow|Active=TRUE|Dir=In|Protocol=17|Profile=Private|App=C:\users\someone\appdata\local\programs\phosphor\phosphor.exe|Name=phosphor.exe|Desc=phosphor.exe|Defer=User|";
        let block = r"v2.10|Action=Block|Active=TRUE|Dir=In|Protocol=17|Profile=Private|Profile=Public|App=C:\users\someone\appdata\local\programs\phosphor\phosphor.exe|Name=phosphor.exe|Desc=phosphor.exe|";
        let tcp = block.replace("Protocol=17", "Protocol=6");
        let port = "v2.32|Action=Allow|Active=TRUE|Dir=In|Protocol=17|LPort=5568|Name=sACN|";
        let range = "v2.32|Action=Allow|Active=TRUE|Dir=In|Protocol=17|Profile=Public|LPort2_10=5000-6000|Name=x|";
        assert_eq!(ask(&[]), (false, false), "never asked: kept out");
        assert_eq!(ask(&[allow]), (true, false));
        assert_eq!(ask(&[allow, &tcp]), (true, false), "a TCP rule says nothing about UDP");
        assert_eq!(ask(&[port]), (true, true), "a port opened by hand, every network");
        assert_eq!(ask(&[allow, range]), (true, true));
        assert_eq!(ask(&[port, block]), (false, false), "blocking wins over the port opened by hand");
        assert_eq!(ask(&[&block.replace("Active=TRUE", "Active=FALSE"), port]), (true, true));
        assert_eq!(ask(&[&block.replace("phosphor.exe|Name", "other.exe|Name"), port]), (true, true), "another program's");
        assert_eq!(ask(&[r"v2.10|Action=Allow|Active=TRUE|Dir=In|App=%SystemRoot%\system32\svchost.exe|Svc=x|Name=y|"]), (false, false));
        assert_eq!(reach([allow].into_iter(), EXE, 5568, Reach { private: true, public: false }), ON, "switched off for public networks");
    }

    #[test]
    fn it_only_speaks_when_something_is_kept_out() {
        assert!(words(ON).is_none());
        assert!(words(Reach { private: true, public: false }).unwrap().contains("private networks only"));
        assert!(words(Reach { private: false, public: false }).unwrap().contains("blocks Phosphor"));
    }
}
