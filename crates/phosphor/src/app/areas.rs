//! The three areas (Show, Outputs, Control): each is its own arrangement of panels that you can change freely (drag
//! a tab anywhere, split, stack, pop out into a window). Each area remembers its arrangement, also across restarts
//! (`workspace_docks`); View > Reset Layout puts the current one back to its default (`layout::LAYOUTS`). Every
//! panel's home area is `area_of`; asking for a panel opens its area. The Library (media, effects, presets) is
//! opened and closed as a column on the left (`toggle_library`).

use egui_dock::{DockState, NodeIndex};

use super::PhosphorApp;
use crate::panels::Tab;

/// The Library's panels (opened together by the Library button).
// (Online is inside Media now: its sources' Search libraries. The tab still opens in saved layouts.)
pub(crate) const LIBRARY: &[Tab] = &[Tab::Media, Tab::Inputs, Tab::Library, Tab::Presets];

/// The area a panel belongs to by default (None: any area, e.g. the Library or rarely used panels).
pub(crate) fn area_of(tab: Tab) -> Option<usize> {
    // The Library is a column in any area (open in Show by default), not a panel that belongs to one.
    if LIBRARY.contains(&tab) {
        return None;
    }
    let (_, areas) = super::layout::LAYOUTS.iter().enumerate().fold((0, None), |(i, found), (_, (_, make))| {
        let here = make().iter_all_tabs().any(|(_, t)| *t == tab);
        (i + 1, found.or(here.then_some(i)))
    });
    areas
}

/// The area a whole arrangement belongs to: the home area of most of its panels (None: only panels of any area, e.g.
/// the Library). A layout saved in Show opens in Show at startup, whichever area Phosphor was left in (#382: a
/// startup layout went into the area open at Quit, which then lost its own panels and showed Show's twice).
pub(crate) fn area_of_layout(dock: &DockState<Tab>, detached: &[Tab]) -> Option<usize> {
    let mut counts = vec![0usize; super::layout::LAYOUTS.len()];
    for tab in dock.iter_all_tabs().map(|(_, t)| *t).chain(detached.iter().copied()) {
        if let Some(a) = area_of(tab) {
            counts[a] += 1;
        }
    }
    let best = counts.iter().copied().max().unwrap_or(0);
    (best > 0).then(|| counts.iter().position(|&c| c == best)).flatten()
}

/// Is the Library open in this arrangement?
pub(crate) fn library_open(dock: &DockState<crate::panels::Tab>) -> bool {
    dock.iter_all_tabs().any(|(_, t)| LIBRARY.contains(t))
}

/// Puts the Library in as a column on the left. An area with every panel closed has nothing to split (egui_dock
/// panics on it: report 2026-12-01, "index out of bounds: the len is 0"): the Library becomes its only panels.
pub(crate) fn open_library(dock: &mut DockState<crate::panels::Tab>) {
    let surface = dock.main_surface_mut();
    if surface.is_empty() {
        *surface = egui_dock::Tree::new(LIBRARY.to_vec());
    } else {
        surface.split_left(NodeIndex::root(), 0.2, LIBRARY.to_vec());
    }
}

impl PhosphorApp {
    /// Opens the Library as a column on the left of the current area, or closes it.
    pub(crate) fn toggle_library(&mut self) {
        if library_open(&self.dock) {
            for t in LIBRARY {
                if let Some(path) = self.dock.find_tab(t) {
                    self.dock.remove_tab(path);
                }
            }
            self.detached.retain(|t| !LIBRARY.contains(t));
        } else {
            open_library(&mut self.dock);
        }
    }

    /// Something asked for a panel: show it where it is; if this area doesn't have it, go to the area whose panel
    /// it is (or add it here when it has no home area, e.g. the Library).
    pub(crate) fn show_tab_anywhere(&mut self, tab: Tab) {
        let here = self.dock.find_tab(&tab).is_some() || self.detached.contains(&tab);
        if !here && let Some(a) = area_of(tab).filter(|a| Some(*a) != self.workspace) {
            self.switch_workspace(a);
        }
        if LIBRARY.contains(&tab) && !library_open(&self.dock) {
            self.toggle_library();
        }
        self.show_tab(tab);
    }

    /// The current area's default arrangement (View > Reset Layout).
    pub(crate) fn reset_area_layout(&mut self) {
        let i = self.workspace.unwrap_or(0);
        if let Some((_, make)) = super::layout::LAYOUTS.get(i) {
            self.dock = make();
            self.detached.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_layout_knows_its_area() {
        for (i, (name, make)) in super::super::layout::LAYOUTS.iter().enumerate() {
            assert_eq!(area_of_layout(&make(), &[]), Some(i), "{name}");
        }
        let library = DockState::new(LIBRARY.to_vec());
        assert_eq!(area_of_layout(&library, &[]), None, "only the Library: any area");
        // Show's arrangement with the Mixer floating is still Show's.
        let mut show = super::super::layout::layout_show();
        let path = show.find_tab(&Tab::Mixer).unwrap();
        show.remove_tab(path);
        show.add_window(vec![Tab::Mixer]);
        assert_eq!(area_of_layout(&show, &[]), Some(0));
    }

    #[test]
    fn panels_find_their_area() {
        assert_eq!(area_of(Tab::Clips), Some(0));
        assert_eq!(area_of(Tab::Stack), None, "the Stack (a trial) opens in any area");
        assert_eq!(area_of(Tab::Studio), Some(1));
        assert_eq!(area_of(Tab::Surface), Some(2));
        assert_eq!(area_of(Tab::Media), None, "the Library opens in any area");
    }

    #[test]
    fn the_library_opens_in_an_area_with_every_panel_closed() {
        let mut dock = DockState::new(vec![Tab::Preview]);
        let path = dock.find_tab(&Tab::Preview).unwrap();
        dock.remove_tab(path);
        assert!(dock.main_surface().is_empty(), "closing the last panel leaves nothing to split");
        open_library(&mut dock);
        assert!(library_open(&dock));
        // And beside what's there, as before.
        let mut dock = DockState::new(vec![Tab::Preview]);
        open_library(&mut dock);
        assert!(library_open(&dock) && dock.find_tab(&Tab::Preview).is_some());
    }
}
