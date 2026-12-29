//! First launch: three things to try, shown once (then only from Help).

use super::*;

impl PhosphorApp {
    /// A window of the start that comes before anything else: a question about your work, the welcome, the projects.
    pub(crate) fn busy_with_a_start_window(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let asking = self.safe_start.is_some() || self.unsaved_at_start.is_some();
        #[cfg(target_arch = "wasm32")]
        let asking = false;
        asking || self.welcome_open || self.state.account_window || self.state.projects.open
    }

    /// File › New from Template: the ready-made starting points, one click each.
    pub(crate) fn templates_window(&mut self, ctx: &egui::Context) {
        if !self.state.templates_open {
            return;
        }
        let mut open = true;
        let mut pick: Option<usize> = None;
        crate::ui::dialog(ctx, "New from a template").resizable(false).open(&mut open).show(ctx, |ui| {
            ui.set_width(480.0);
            for (k, (name, about, _)) in phosphor_engine::TEMPLATES.iter().enumerate() {
                ui.horizontal(|ui| {
                    if crate::ui::wide_button(ui, *name, 130.0).clicked() {
                        pick = Some(k);
                    }
                    // (Whole: cut with "…" it said nothing about what you get.)
                    crate::ui::empty_note(ui, about);
                });
            }
            crate::ui::hint(ui, "It replaces the project open now (you're asked first when that has unsaved changes).");
        });
        if let Some(k) = pick {
            self.guard(ctx, super::guard::Guarded::Template(k));
            open = false;
        }
        self.state.templates_open = open;
    }

    /// The welcome card. `self.welcome_open` is set on the very first launch (no saved settings yet).
    pub(crate) fn welcome_window(&mut self, ctx: &egui::Context) {
        if !self.welcome_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        let mut action: Option<super::Tab> = None;
        let mut go: Option<crate::menu::Action> = None;
        crate::ui::dialog(ctx, "Welcome to Phosphor")
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label("Free live visuals that find the beat by themselves. Three things to try:");
                ui.add_space(6.0);
                ui.label(egui::RichText::new("1. Drop movies, pictures or a track onto the grid").strong());
                ui.label(format!("They become clips. Press 1–{} or click a cell to play them. Each movie's own rhythm is locked to the tempo as it lands.", crate::panels::CLIP_PAGE_SIZE));
                ui.add_space(4.0);
                ui.label(egui::RichText::new("2. Let it run: AUTO and Auto show").strong());
                ui.label("The tempo follows the music by itself (your mic, an input, or the clips' own sound). Auto show plays the next column every few bars and a Surprise on drops.");
                ui.add_space(4.0);
                ui.label(egui::RichText::new("3. Map it, and hand out the controls").strong());
                ui.label("Output › send to your projector, drag the corners in Mapping. The Session panel's QR code makes a phone the remote, and a second one lets the crowd play.");
                // The panels for later, then the two ways to start: your own media, or a set made for you.
                ui.add_space(8.0);
                crate::ui::toolbar(ui, |ui| {
                    if crate::ui::command(ui, "Open the Session panel").clicked() {
                        action = Some(super::Tab::Network);
                        close = true;
                    }
                    if crate::ui::command(ui, "Show the Mapping panel").clicked() {
                        action = Some(super::Tab::Mapping);
                        close = true;
                    }
                    crate::ui::help(ui, "Help › What's New has everything else. This card shows once.");
                });
                let words = crate::ui::Answers { main: Some("Import media…"), other: Some("Instant set"), other_tip: Some("Layers and clips made for you, ready to play to the music"), cancel: Some("Close"), tip: Some("Movies, pictures or a track: they become clips"), ..Default::default() };
                match crate::ui::answers(ui, &words) {
                    Some(crate::ui::Answer::Main) => go = Some(crate::menu::Action::Import),
                    Some(crate::ui::Answer::Other) => go = Some(crate::menu::Action::Quick(super::Quick::InstantSet)),
                    Some(_) => close = true,
                    None => {}
                }
                close |= go.is_some();
            });
        if let Some(a) = go {
            self.state.menu_requests.push(a);
        }
        if let Some(tab) = action {
            self.show_tab(tab);
        }
        if close || !open {
            self.welcome_open = false;
        }
    }
}

/// The windows a start can open by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartWindow {
    Welcome,
    ProblemReports,
    Account,
}

/// Which of them shows now: one at a time, the next once the one before is closed.
pub(crate) fn start_window(welcome_open: bool, notice_seen: bool, account_hello: bool) -> Option<StartWindow> {
    if welcome_open {
        Some(StartWindow::Welcome)
    } else if !notice_seen {
        Some(StartWindow::ProblemReports)
    } else {
        account_hello.then_some(StartWindow::Account)
    }
}

#[cfg(test)]
mod tests {
    use super::{StartWindow, start_window};

    /// The first start opened three windows over each other (2026-12-25).
    #[test]
    fn a_start_shows_one_window_at_a_time() {
        assert_eq!(start_window(true, false, true), Some(StartWindow::Welcome));
        assert_eq!(start_window(false, false, true), Some(StartWindow::ProblemReports), "after the welcome card");
        assert_eq!(start_window(false, true, true), Some(StartWindow::Account), "after both");
        assert_eq!(start_window(false, true, false), None);
    }
}
