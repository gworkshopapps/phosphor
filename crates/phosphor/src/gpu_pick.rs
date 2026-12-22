//! Which graphics card renders (Macs and PCs with more than one): chosen in the Output panel, kept in a small file
//! next to the settings because it's needed before the window (and its settings) exist. Takes effect at the next start.
//! A card that has more than one way in (Windows: DirectX 12, Vulkan, OpenGL) is listed once for each, so an old card
//! whose DirectX 12 driver locks up can draw through OpenGL instead (report 2026-12-09, Intel HD Graphics 6000).

use std::path::PathBuf;

fn path() -> Option<PathBuf> {
    crate::show::storage_dir().map(|d| d.join("gpu.txt"))
}

/// The card asked for (its name as wgpu reports it), if one was.
pub fn wanted() -> Option<String> {
    std::fs::read_to_string(path()?).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Remembers a card picked by hand for the next start (None = let the system choose). A move Phosphor made by itself
/// is over with it. (An empty file, not none: when it was picked says which crashes came before.)
pub fn set(name: Option<&str>) -> std::io::Result<()> {
    let Some(p) = path() else { return Ok(()) };
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(p, name.unwrap_or(""))?;
    Moved::forget();
    Ok(())
}

/// Phosphor went to another way in by itself, after the driver failed again and again. Kept apart from the choice made
/// by hand, which stays as it is, and over as soon as a driver that failed is another one: it used to be written as if
/// picked by hand, and stayed for good (#447).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moved {
    pub to: String,
    /// What failed, in order (as `label`s), each with the driver it had.
    failed: Vec<(String, String)>,
}

impl Moved {
    fn path() -> Option<PathBuf> {
        path().map(|p| p.with_file_name("gpu-moved.txt"))
    }

    pub fn load() -> Option<Self> {
        Self::read(&std::fs::read_to_string(Self::path()?).ok()?)
    }

    fn read(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let to = lines.next().filter(|t| !t.is_empty())?.to_string();
        let failed: Vec<_> = lines.filter_map(|l| l.split_once('\t')).map(|(l, d)| (l.to_string(), d.to_string())).collect();
        (!failed.is_empty()).then_some(Self { to, failed })
    }

    fn text(&self) -> String {
        std::iter::once(self.to.clone()).chain(self.failed.iter().map(|(l, d)| format!("{l}\t{d}"))).collect::<Vec<_>>().join("\n")
    }

    fn save(&self) {
        if let Some(p) = Self::path() {
            let _ = std::fs::write(p, self.text());
        }
    }

    fn forget() {
        if let Some(p) = Self::path() {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Still so: what we'd draw through otherwise is what failed first, and no driver that failed was changed since.
    fn holds(&self, otherwise: &str, driver_now: impl Fn(&str) -> Option<String>) -> bool {
        self.failed[0].0 == otherwise && self.failed.iter().all(|(l, d)| driver_now(l).is_none_or(|now| now == *d))
    }

    /// `failed` failed again and again: on to `to`, after the moves made before.
    fn on(before: Option<Self>, failed: (String, String), to: &str) -> Self {
        let mut list = before.filter(|m| m.to == failed.0).map_or(Vec::new(), |m| m.failed);
        list.push(failed);
        Self { to: to.to_string(), failed: list }
    }

    /// What it would draw through by itself.
    pub fn away_from(&self) -> &str {
        &self.failed[0].0
    }
}

/// A way in's driver, as it says itself (its version, in one of the two).
fn driver(i: &eframe::wgpu::AdapterInfo) -> String {
    format!("{} {}", i.driver, i.driver_info).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The graphics card was lost twice in ten minutes: the next start goes through its next way in (said if there is one).
pub fn lost_again(now: &eframe::wgpu::AdapterInfo, adapters: &[eframe::wgpu::Adapter]) -> Option<String> {
    let cards: Vec<_> = adapters.iter().map(|a| { let i = a.get_info(); (i.name, i.backend) }).collect();
    let before = Moved::load();
    let failed = label(&now.name, now.backend);
    // (After a move of our own the choice made by hand isn't what's drawing.)
    let hand = if before.as_ref().is_some_and(|m| m.to == failed) { None } else { wanted() };
    let next = next_way_in((&now.name, now.backend), &cards, hand.as_deref())?;
    Moved::on(before, (failed, driver(now)), &next).save();
    Some(next)
}

/// The card named `wanted` if it's there, else the best one: a separate GPU, then the built-in one, then anything. Of
/// the same card's ways in, the steadiest for this system (`backend_rank`).
pub fn pick<'a, T>(adapters: &'a [T], wanted: Option<&str>, info: impl Fn(&T) -> (String, eframe::wgpu::DeviceType, eframe::wgpu::Backend)) -> Option<&'a T> {
    let rank = |t: eframe::wgpu::DeviceType| match t {
        eframe::wgpu::DeviceType::DiscreteGpu => 0,
        eframe::wgpu::DeviceType::IntegratedGpu => 1,
        eframe::wgpu::DeviceType::VirtualGpu => 2,
        // Drawing on the processor comes last, after a real card of a kind the driver doesn't say (an old card
        // through OpenGL): Windows' Basic Render Driver was picked over one for being DirectX 12, at a frame a second
        // (report 2026-11-24).
        eframe::wgpu::DeviceType::Cpu => 4,
        _ => 3,
    };
    // The saved choice is a card ("Intel UHD") or a card and its way in ("Intel UHD · OpenGL").
    let named: Vec<&T> = adapters
        .iter()
        .filter(|a| {
            let (name, _, backend) = info(a);
            wanted.is_some_and(|w| name == w || label(&name, backend) == w)
        })
        .collect();
    let from: Vec<&T> = if named.is_empty() { adapters.iter().collect() } else { named };
    from.into_iter().min_by_key(|a| {
        let (_, kind, backend) = info(a);
        // Linux: a real card's Vulkan, then a real card's OpenGL, then the processor, whatever kind OpenGL says the
        // card is (it goes by words in the driver's name).
        let opengl_later = cfg!(target_os = "linux") && backend == eframe::wgpu::Backend::Gl && kind != eframe::wgpu::DeviceType::Cpu;
        (if opengl_later { 3 } else { rank(kind) }, backend_rank(backend))
    })
}

/// How a card is listed: its name, with its way in when the system has more than one (not on the Mac: Metal only).
pub fn label(name: &str, backend: eframe::wgpu::Backend) -> String {
    use eframe::wgpu::Backend as B;
    let way = match backend {
        B::Dx12 => "DirectX 12",
        B::Vulkan => "Vulkan",
        B::Gl => "OpenGL",
        _ => return name.to_string(),
    };
    if cfg!(target_os = "macos") { name.to_string() } else { format!("{name} · {way}") }
}

/// Windows: DirectX 12 before Vulkan. Lost-device crashes (reports 2026-11-20..22: "Device is lost", "driver
/// implementation is at fault") all came from Vulkan, on laptops with two graphics chips and on AMD integrated graphics;
/// DirectX 12 is what Windows itself and most programs draw with. Linux: Vulkan before OpenGL. The Mac has one way in.
fn backend_rank(b: eframe::wgpu::Backend) -> u8 {
    use eframe::wgpu::Backend as B;
    if cfg!(windows) {
        match b {
            B::Dx12 => 0,
            B::Vulkan => 1,
            _ => 2,
        }
    } else {
        u8::from(b == B::Gl)
    }
}

/// A card's name without what only some ways in add to it: NVIDIA's DirectX 12 says "NVIDIA Quadro T1000", its Vulkan
/// "Quadro T1000", its OpenGL "Quadro T1000/PCIe/SSE2" (found 2026-12-22: no next way in was ever found for one).
fn card(name: &str) -> &str {
    let name = name.split("/PCIe").next().unwrap_or(name).trim();
    name.strip_prefix("NVIDIA ").unwrap_or(name)
}

/// After the card was lost again soon after a restart: the same card through its next way in (DirectX 12, then
/// Vulkan, then OpenGL; `broken` ones left out), when the system chose by itself or the saved choice is the one that failed. An old Intel HD
/// 630 driver kept losing DirectX 12 a minute after each restart (reports #372, #373, #376, 2026-12-16).
pub fn next_way_in(failed: (&str, eframe::wgpu::Backend), cards: &[(String, eframe::wgpu::Backend)], wanted: Option<&str>) -> Option<String> {
    use eframe::wgpu::Backend as B;
    if !cfg!(windows) && !cfg!(test) {
        return None;
    }
    let (name, backend) = failed;
    if wanted.is_some_and(|w| w != label(name, backend) && w != name) {
        return None;
    }
    let order = [B::Dx12, B::Vulkan, B::Gl];
    let at = order.iter().position(|b| *b == backend)?;
    // Not Vulkan on Intel's HD and UHD chips: Intel's Vulkan driver for them damages memory and ends Phosphor at some
    // random moment (igvk64.dll, report #418; on a UHD 630, 2026-12-21, 6 of 7 short runs, most within 7 seconds,
    // though one ran on for 18). OpenGL and DirectX 12 draw at 60 fps there.
    let broken = |b: &B| *b == B::Vulkan && name.contains("Intel") && name.contains("HD Graphics");
    order[at + 1..].iter().filter(|b| !broken(b)).find_map(|b| cards.iter().find(|(n, cb)| card(n) == card(name) && cb == b)).map(|(n, b)| label(n, *b))
}

/// The way in a graphics driver's DLL draws through (None: not a graphics driver's). NVIDIA's one for
/// Vulkan also does OpenGL, which has no next way in anyway.
fn driver_way_in(dll: &str) -> Option<eframe::wgpu::Backend> {
    use eframe::wgpu::Backend as B;
    let dll = dll.to_lowercase();
    let is = |names: &[&str]| names.iter().any(|n| dll.starts_with(n));
    if is(&["igvk", "amdvlk", "nvoglv"]) {
        Some(B::Vulkan)
    } else if is(&["igd12", "igd10", "igc64", "nvwgf2", "nvldumd", "amdxx", "amdxc", "atidxx", "atiumd", "d3d12"]) {
        Some(B::Dx12)
    } else {
        None
    }
}

/// How many crashes inside the graphics driver of this way in crash.log holds from `since` on.
fn driver_crashes(log: &str, since: u64, way: eframe::wgpu::Backend) -> usize {
    let mut at = 0;
    let mut n = 0;
    for l in log.lines() {
        if let Some(t) = l.strip_prefix('[').and_then(|l| l.split(']').next()).and_then(|t| t.trim().parse::<u64>().ok()) {
            at = t;
        } else if at >= since && l.trim_start().starts_with("code 0x") && l.split(" at ").nth(1).and_then(|m| m.split('+').next()).and_then(driver_way_in) == Some(way) {
            n += 1;
        }
    }
    n
}

/// Windows, at the start: the driver we'd draw through ended Phosphor twice in the last hour, so this start goes
/// through the card's next way in, and stays there until its driver is another one (`Moved`). (An Intel HD 630 lost DirectX 12 twice, was moved to Vulkan, and
/// Intel's Vulkan driver then crashed again and again: report #418.) Crashes from before the choice was last changed
/// don't count: a way in picked by hand gets its chance.
fn after_driver_crashes(name: &str, backend: eframe::wgpu::Backend, cards: &[(String, eframe::wgpu::Backend)], wanted: Option<&str>) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let secs = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let chosen_at = [path(), Moved::path()].into_iter().flatten().filter_map(|p| std::fs::metadata(p).ok()?.modified().ok()).map(secs).max().unwrap_or(0);
    let log = std::fs::read_to_string(crate::recovery::crash_log_path()?).ok()?;
    let since = secs(std::time::SystemTime::now()).saturating_sub(3600).max(chosen_at);
    (driver_crashes(&log, since, backend) >= 2).then(|| next_way_in((name, backend), cards, wanted))?
}

/// Up to 0.5.79 a move was saved as if picked by hand. One is told by its time: written within seconds of the graphics
/// driver's crash (or of the restart after a lost card), which nobody picks a card in.
fn moved_by_older(log: &str, saved_at: u64) -> bool {
    let mut at = 0;
    log.lines().any(|l| {
        if let Some(t) = l.strip_prefix('[').and_then(|l| l.split(']').next()).and_then(|t| t.trim().parse::<u64>().ok()) {
            at = t;
        }
        let graphics = l.contains("restarting to draw again") || (l.trim_start().starts_with("code 0x") && l.split(" at ").nth(1).and_then(|m| m.split('+').next()).and_then(driver_way_in).is_some());
        graphics && at.abs_diff(saved_at) <= 10
    })
}

/// That move as a `Moved` one, once: the choice by hand is Automatic again.
fn take_over_older(hand: &mut Option<String>, automatic: Option<eframe::wgpu::AdapterInfo>) {
    let (Some(to), Some(auto)) = (hand.as_deref(), automatic) else { return };
    let Some(file) = path() else { return };
    let saved_at = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let log = crate::recovery::crash_log_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let first = label(&auto.name, auto.backend);
    if to == first || to.split(" · ").next().is_none_or(|n| card(n) != card(&auto.name)) || !moved_by_older(&log, saved_at) {
        return;
    }
    log::info!("{to} was Phosphor's own move after the graphics driver failed: automatic again once the driver is updated");
    if std::fs::write(&file, "").is_ok() {
        Moved::on(None, (first, driver(&auto)), to).save();
        *hand = None;
    }
}

/// For eframe: picks the saved card (when one was saved); on Windows always (to prefer DirectX 12, see `backend_rank`),
/// and on Linux (wgpu takes any Vulkan over OpenGL, also the one that draws on the processor: a card with only an
/// OpenGL driver was left unused, 2026-12-22).
pub fn selector() -> Option<eframe::egui_wgpu::NativeAdapterSelectorMethod> {
    let hand = wanted();
    if hand.is_none() && !cfg!(any(windows, target_os = "linux")) {
        return None;
    }
    Some(std::sync::Arc::new(move |adapters: &[eframe::wgpu::Adapter], surface: Option<&eframe::wgpu::Surface<'_>>| {
        // Linux: only what can draw to this window (another card's driver may not reach the desktop's display).
        let reach: Vec<_> = adapters.iter().filter(|a| surface.is_none_or(|s| a.is_surface_supported(s))).cloned().collect();
        let adapters = if cfg!(target_os = "linux") && !reach.is_empty() { &reach[..] } else { adapters };
        let info = |a: &eframe::wgpu::Adapter| {
            let i = a.get_info();
            (i.name, i.device_type, i.backend)
        };
        let mut wanted = hand.clone();
        if cfg!(windows) && Moved::load().is_none() {
            take_over_older(&mut wanted, pick(adapters, None, info).map(|a| a.get_info()));
        }
        let mut chosen = pick(adapters, wanted.as_deref(), info).cloned();
        let mut moved = Moved::load();
        if let (Some(m), Some(a)) = (&moved, &chosen) {
            let i = a.get_info();
            let driver_now = |l: &str| adapters.iter().map(|a| a.get_info()).find(|i| label(&i.name, i.backend) == l).map(|i| driver(&i));
            if m.holds(&label(&i.name, i.backend), driver_now) {
                wanted = Some(m.to.clone());
                chosen = pick(adapters, wanted.as_deref(), info).cloned();
            } else {
                log::info!("the graphics driver changed since Phosphor went to {} by itself: drawing through {} again", m.to, m.away_from());
                moved = None;
                // (Emptied, not deleted: crashes from before now don't count against the new driver.)
                if let Some(p) = Moved::path() {
                    let _ = std::fs::write(p, "");
                }
            }
        }
        if let Some(now) = chosen.as_ref().map(|a| a.get_info()) {
            let cards: Vec<_> = adapters.iter().map(|a| { let i = a.get_info(); (i.name, i.backend) }).collect();
            if let Some(next) = after_driver_crashes(&now.name, now.backend, &cards, wanted.as_deref()) {
                log::error!("the graphics driver of {} crashed twice in the last hour: starting through {next}", label(&now.name, now.backend));
                Moved::on(moved, (label(&now.name, now.backend), driver(&now)), &next).save();
                chosen = pick(adapters, Some(&next), info).cloned();
                wanted = Some(next);
            }
        }
        // In the log, so a report says which ways in a computer offered and which one was taken.
        let all: Vec<String> = adapters.iter().map(|a| { let i = a.get_info(); label(&i.name, i.backend) }).collect();
        let used = chosen.as_ref().map(|a| { let i = a.get_info(); label(&i.name, i.backend) });
        log::info!("graphics cards: {} · asked for {} · using {}", all.join(", "), wanted.as_deref().unwrap_or("automatic"), used.as_deref().unwrap_or("none"));
        chosen.ok_or_else(|| "no graphics card found".to_string())
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_lost_card_moves_to_its_next_way_in() {
        use eframe::wgpu::Backend as B;
        let hd = "Intel(R) HD Graphics 630";
        let cards = vec![(hd.to_string(), B::Dx12), (hd.to_string(), B::Vulkan), (hd.to_string(), B::Gl), ("Microsoft Basic Render Driver".to_string(), B::Dx12)];
        // (The names are the same for every way in on a Mac: what tells them apart is checked on Windows.)
        assert_eq!(super::next_way_in((hd, B::Dx12), &cards, None).as_deref(), Some(super::label(hd, B::Gl).as_str()), "never Intel HD's Vulkan");
        let amd = "AMD Radeon(TM) Graphics";
        let amds = vec![(amd.to_string(), B::Dx12), (amd.to_string(), B::Vulkan), (amd.to_string(), B::Gl)];
        assert_eq!(super::next_way_in((amd, B::Dx12), &amds, None).as_deref(), Some(super::label(amd, B::Vulkan).as_str()));
        assert_eq!(super::next_way_in((hd, B::Vulkan), &cards, Some(&super::label(hd, B::Vulkan))).as_deref(), Some(super::label(hd, B::Gl).as_str()));
        assert_eq!(super::next_way_in((hd, B::Gl), &cards, None), None, "nothing after OpenGL");
        let nvidia = vec![("NVIDIA Quadro T1000".to_string(), B::Dx12), ("Quadro T1000".to_string(), B::Vulkan), ("Quadro T1000/PCIe/SSE2".to_string(), B::Gl)];
        assert_eq!(super::next_way_in(("NVIDIA Quadro T1000", B::Dx12), &nvidia, None).as_deref(), Some(super::label("Quadro T1000", B::Vulkan).as_str()));
        assert_eq!(super::next_way_in(("Quadro T1000", B::Vulkan), &nvidia, None).as_deref(), Some(super::label("Quadro T1000/PCIe/SSE2", B::Gl).as_str()));
        assert_eq!(super::next_way_in((hd, B::Dx12), &cards, Some("Other card")), None, "a card picked by hand stays");
    }

    /// A move Phosphor made by itself: kept until a driver that failed is another one, and never over the choice made
    /// by hand (#447).
    #[test]
    fn a_move_lasts_until_the_driver_changes() {
        use super::Moved;
        let is = |v: &'static [(&str, &str)]| move |l: &str| v.iter().find(|(n, _)| *n == l).map(|(_, d)| d.to_string());
        let first = Moved::on(None, ("RX · DirectX 12".into(), "31.0".into()), "RX · Vulkan");
        assert_eq!(Moved::read(&first.text()), Some(first.clone()));
        assert!(first.holds("RX · DirectX 12", is(&[("RX · DirectX 12", "31.0")])));
        assert!(!first.holds("RX · DirectX 12", is(&[("RX · DirectX 12", "32.0")])), "a new driver: back to it");
        assert!(!first.holds("Other · DirectX 12", is(&[("RX · DirectX 12", "31.0")])), "another card is picked or put in");
        let second = Moved::on(Some(first), ("RX · Vulkan".into(), "2.0".into()), "RX · OpenGL");
        assert_eq!((second.away_from(), second.to.as_str()), ("RX · DirectX 12", "RX · OpenGL"));
        assert!(second.holds("RX · DirectX 12", is(&[("RX · DirectX 12", "31.0"), ("RX · Vulkan", "2.0")])));
        assert!(!second.holds("RX · DirectX 12", is(&[("RX · DirectX 12", "31.0"), ("RX · Vulkan", "2.1")])));
        assert_eq!(Moved::read(""), None, "over");
        let log = "[1000] the graphics card reset (graphics device lost); restarting to draw again\n[2000] crashed: access violation\n  code 0xC0000005 at igvk64.dll+0x1\n[3000] crashed\n  code 0xC0000005 at ntdll.dll+0x1\n";
        assert!(super::moved_by_older(log, 999) && super::moved_by_older(log, 2004));
        assert!(!super::moved_by_older(log, 1500) && !super::moved_by_older(log, 3001), "picked by hand");
    }

    /// crash.log as report #418 had it: a driver's crash counts for its own way in, from the given time on.
    #[test]
    fn crashes_inside_the_graphics_driver_are_counted() {
        use super::{driver_crashes, label, next_way_in};
        use eframe::wgpu::Backend as B;
        let log = "[100] the graphics card reset (graphics device lost); restarting to draw again\n\
            [200] crashed: access violation (touched memory it doesn't have)\n  code 0xC0000005 at igvk64.dll+0x503B86, writing 0x234EC40D0D0\n  main thread at: <unknown> < memset\n\
            [300] crashed: access violation (touched memory it doesn't have)\n  code 0xC0000005 at igvk64.dll+0x48B8F0, reading 0x2003007E490\n\
            [400] crashed: access violation (touched memory it doesn't have)\n  code 0xC0000005 at ntdll.dll+0x1\n\
            [500] crashed: access violation (touched memory it doesn't have)\n  code 0xC0000005 at igd12umd64.dll+0x2\n";
        assert_eq!(driver_crashes(log, 0, B::Vulkan), 2);
        assert_eq!(driver_crashes(log, 250, B::Vulkan), 1, "older ones don't count");
        assert_eq!(driver_crashes(log, 0, B::Dx12), 1);
        assert_eq!(driver_crashes(log, 0, B::Gl), 0);
        let cards = [("HD 630".to_string(), B::Dx12), ("HD 630".to_string(), B::Vulkan), ("HD 630".to_string(), B::Gl)];
        assert_eq!(next_way_in(("HD 630", B::Vulkan), &cards, Some(&label("HD 630", B::Vulkan))).as_deref(), Some(label("HD 630", B::Gl).as_str()), "Vulkan's next is OpenGL");
    }

    #[test]
    fn the_named_card_else_the_strongest() {
        use eframe::wgpu::DeviceType as D;
        use eframe::wgpu::Backend as B;
        let cards = [("Intel UHD", D::IntegratedGpu, B::Vulkan), ("Radeon Pro", D::DiscreteGpu, B::Vulkan), ("Software", D::Cpu, B::Gl)];
        let info = |c: &(&str, D, B)| (c.0.to_string(), c.1, c.2);
        assert_eq!(super::pick(&cards, Some("Intel UHD"), info).map(|c| c.0), Some("Intel UHD"));
        assert_eq!(super::pick(&cards, Some("gone"), info).map(|c| c.0), Some("Radeon Pro"));
        assert_eq!(super::pick(&cards, None, info).map(|c| c.0), Some("Radeon Pro"));
    }

    #[test]
    fn a_real_card_before_drawing_on_the_processor() {
        use eframe::wgpu::{Backend as B, DeviceType as D};
        let cards = [("Microsoft Basic Render Driver", D::Cpu, B::Dx12), ("GeForce 210", D::Other, B::Gl)];
        let info = |c: &(&str, D, B)| (c.0.to_string(), c.1, c.2);
        assert_eq!(super::pick(&cards, None, info).map(|c| c.0), Some("GeForce 210"));
        assert_eq!(super::pick(&cards[..1], None, info).map(|c| c.0), Some("Microsoft Basic Render Driver"), "alone: still used");
    }

    #[test]
    fn linux_takes_a_real_card_through_opengl_before_the_processor() {
        use eframe::wgpu::{Backend as B, DeviceType as D};
        let info = |c: &(&str, D, B)| (c.0.to_string(), c.1, c.2);
        let cards = [("llvmpipe", D::Cpu, B::Vulkan), ("Intel UHD", D::IntegratedGpu, B::Gl)];
        assert_eq!(super::pick(&cards, None, info).map(|c| c.0), Some("Intel UHD"));
        // OpenGL may call a built-in card a separate one: its Vulkan is still what's used.
        let cards = [("Radeon", D::DiscreteGpu, B::Gl), ("Radeon", D::IntegratedGpu, B::Vulkan), ("llvmpipe", D::Cpu, B::Vulkan)];
        if cfg!(target_os = "linux") {
            assert_eq!(super::pick(&cards, None, info).map(|c| c.2), Some(B::Vulkan));
        }
    }

    #[test]
    fn windows_draws_with_directx_12_when_the_card_has_it() {
        use eframe::wgpu::{Backend as B, DeviceType as D};
        let cards = [("RTX 4070", D::DiscreteGpu, B::Vulkan), ("RTX 4070", D::DiscreteGpu, B::Dx12), ("Intel UHD", D::IntegratedGpu, B::Dx12)];
        let info = |c: &(&str, D, B)| (c.0.to_string(), c.1, c.2);
        let picked = super::pick(&cards, None, info).unwrap();
        assert_eq!(picked.0, "RTX 4070", "still the stronger card");
        assert_eq!(picked.2, if cfg!(windows) { B::Dx12 } else { B::Vulkan }, "its DirectX 12 way in on Windows");
    }

    /// An old card whose DirectX 12 driver locks up can be told to draw through OpenGL; a saved plain name still works.
    #[test]
    fn a_card_and_its_way_in_can_be_chosen() {
        use eframe::wgpu::{Backend as B, DeviceType as D};
        let cards = [("Intel HD 6000", D::IntegratedGpu, B::Dx12), ("Intel HD 6000", D::IntegratedGpu, B::Gl)];
        let info = |c: &(&str, D, B)| (c.0.to_string(), c.1, c.2);
        let gl = super::label("Intel HD 6000", B::Gl);
        assert!(super::pick(&cards, Some("Intel HD 6000"), info).is_some());
        // (The Mac lists cards by name alone: it has one way in.)
        if !cfg!(target_os = "macos") {
            assert_eq!(gl, "Intel HD 6000 · OpenGL");
            assert_eq!(super::pick(&cards, Some(&gl), info).map(|c| c.2), Some(B::Gl));
        }
    }
}
