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

/// Remembers a card for the next start (None = let the system choose).
pub fn set(name: Option<&str>) -> std::io::Result<()> {
    let Some(p) = path() else { return Ok(()) };
    match name {
        Some(n) => {
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(p, n)
        }
        None => std::fs::remove_file(p).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    }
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
        (rank(kind), backend_rank(backend))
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
/// DirectX 12 is what Windows itself and most programs draw with. Elsewhere each system has one way in.
fn backend_rank(b: eframe::wgpu::Backend) -> u8 {
    use eframe::wgpu::Backend as B;
    if cfg!(windows) {
        match b {
            B::Dx12 => 0,
            B::Vulkan => 1,
            _ => 2,
        }
    } else {
        0
    }
}

/// After the card was lost again soon after a restart: the same card through its next way in (DirectX 12, then
/// Vulkan, then OpenGL), when the system chose by itself or the saved choice is the one that failed. An old Intel HD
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
    order[at + 1..].iter().find(|b| cards.iter().any(|(n, cb)| n == name && cb == *b)).map(|b| label(name, *b))
}

/// For eframe: picks the saved card (when one was saved); on Windows always (to prefer DirectX 12, see `backend_rank`).
pub fn selector() -> Option<eframe::egui_wgpu::NativeAdapterSelectorMethod> {
    let wanted = wanted();
    if wanted.is_none() && !cfg!(windows) {
        return None;
    }
    Some(std::sync::Arc::new(move |adapters: &[eframe::wgpu::Adapter], _surface: Option<&eframe::wgpu::Surface<'_>>| {
        let chosen = pick(adapters, wanted.as_deref(), |a| {
            let i = a.get_info();
            (i.name, i.device_type, i.backend)
        })
        .cloned();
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
        assert_eq!(super::next_way_in((hd, B::Dx12), &cards, None).as_deref(), Some(super::label(hd, B::Vulkan).as_str()));
        assert_eq!(super::next_way_in((hd, B::Vulkan), &cards, Some(&super::label(hd, B::Vulkan))).as_deref(), Some(super::label(hd, B::Gl).as_str()));
        assert_eq!(super::next_way_in((hd, B::Gl), &cards, None), None, "nothing after OpenGL");
        assert_eq!(super::next_way_in((hd, B::Dx12), &cards, Some("Other card")), None, "a card picked by hand stays");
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
