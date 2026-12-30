//! Cache settings (brightness menu): how much Phosphor keeps on this computer, clearing it, and when what went
//! unused is cleaned up by itself. The housekeeping is `cache_store`.

use eframe::egui;
use egui_phosphor::regular as icon;

use crate::app::State;
use crate::ui::guarded;

pub(crate) fn cache_rows(ui: &mut egui::Ui, st: &mut State) {
    crate::ui::field(ui, &format!("{} Cache", icon::HARD_DRIVES), |ui| {
        let size = crate::cache_store::usage().map_or_else(|| "…".to_string(), crate::cache_store::size_text);
        ui.label(size).on_hover_text("What Phosphor keeps on this computer: copies of clips from other drives (they load fast, and play with the drive unplugged), thumbnails, and a copy of each project");
        if crate::ui::command(ui, format!("{} Clear", icon::BROOM)).on_hover_text("Removes the clip copies and thumbnails. Nothing of yours is lost: they're made again from your files as you use them. Project copies stay").clicked() {
            crate::cache_store::clear();
            st.notice = Some("Cache cleared: clip copies and thumbnails are made again as you use your files".into());
        }
    });
    crate::ui::field(ui, "Clean up after", |ui| {
        let mut days = crate::cache_store::days();
        if guarded!(ui, days, egui::DragValue::new(&mut days).range(0..=365).suffix(" days")).on_hover_text("Each time Phosphor starts, clip copies and thumbnails not used for this many days are removed. 0 = never").changed() {
            crate::cache_store::set_days(days);
        }
        let mut gb = crate::media::clip_cache::cap_gb();
        ui.label("Up to");
        if guarded!(ui, gb, egui::DragValue::new(&mut gb).range(1..=500).suffix(" GB")).on_hover_text("The most the clip copies may take. When it's full, the ones used longest ago make room").changed() {
            crate::media::clip_cache::set_cap_gb(gb);
        }
    });
}

/// The status bar's cache size (always in sight, so a full disk is never a surprise: owner, 2026-12-14, after clearing
/// 40 GB he didn't know was there). Amber when the clip copies are near their limit or the disk is nearly full; a
/// click opens the cache settings with the disk's free space.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn cache_status(ui: &mut egui::Ui, st: &mut State) {
    let Some(bytes) = crate::cache_store::usage_now_and_then() else { return };
    let free = crate::cache_store::disk_free();
    let cap = crate::media::clip_cache::cap_gb() as u64 * (1 << 30);
    let tight = bytes * 10 >= cap * 9 || free.is_some_and(|f| f < LOW_DISK);
    let text = egui::RichText::new(format!("{} {}", icon::HARD_DRIVES, crate::cache_store::size_text(bytes))).small().monospace();
    let text = if tight { text.color(crate::theme::warn_words()) } else { text.color(crate::theme::weak()) };
    crate::ui::field_menu(ui, text, |ui| {
        cache_rows(ui, st);
        if let Some(f) = free {
            crate::ui::field(ui, "Free on this disk", |ui| {
                ui.label(crate::cache_store::size_text(f));
            });
        }
    })
    .response
    .on_hover_text(if tight {
        "Phosphor's cache is nearly full, or the disk is: click to see it and clear it"
    } else {
        "Phosphor's cache (clip copies and thumbnails, made again from your files): click to see it or clear it"
    });
}

/// Under this much free space the disk counts as nearly full.
#[cfg(not(target_arch = "wasm32"))]
const LOW_DISK: u64 = 10 << 30;
