//! Changing between the two looks: the question, and the way back.

use super::*;
use egui_phosphor::regular as icon;

impl PhosphorApp {
    /// The question about the other look (`Updater::look_window`): with the old look it opens once by itself, with the
    /// new one it's how to go back.
    pub(crate) fn look_window(&mut self, ctx: &egui::Context) {
        // (One window at a time: questions about your work come first.)
        if !self.state.updater.look_window || self.busy_with_a_start_window() {
            return;
        }
        let ready = self.state.updater.may_change_look();
        let mut open = true;
        let mut answer = None;
        let title = if crate::look::NEW { "Go back to the old look?" } else { "Phosphor has a new look" };
        crate::ui::dialog(ctx, title).with(|w| w.anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])).resizable(false).open(&mut open).show(ctx, |ui| {
            ui.set_width(440.0);
            let rows: &[(&str, &str)] = if crate::look::NEW {
                ui.label("Phosphor closes and opens again with the look it had before.");
                &[
                    (icon::SQUARES_FOUR, "Your panels come back the way they were before the new look"),
                    (icon::FILE, "Your projects open in both looks. Effects that only the new look has stay in the project, but don't draw in the old one"),
                    (icon::ARROWS_CLOCKWISE, "The old look stays as it is: updates and fixes are for the new one. You can switch again there (Help, Check for Updates)"),
                ]
            } else {
                ui.label("Would you like to switch, or keep the one you know?");
                &[
                    (icon::STACK, "Layers and their clips in one list, every output on one page, and new effects"),
                    (icon::FILE, "Your projects, panels and keys stay as they are"),
                    (icon::ARROW_COUNTER_CLOCKWISE, "You can go back if you miss the old one: Settings, the gear at the top"),
                    (icon::ARROWS_CLOCKWISE, "Updates and fixes are for the new look. The old one stays as it is and gets no more"),
                ]
            };
            ui.add_space(8.0);
            for (glyph, words) in rows {
                ui.horizontal_top(|ui| {
                    ui.label(egui::RichText::new(*glyph).size(18.0).color(crate::theme::accent()));
                    ui.add(egui::Label::new(*words).wrap());
                });
            }
            if !ready {
                ui.add_space(8.0);
                crate::ui::hint(ui, "It can't be downloaded right now. Check the internet connection and try again in a moment.");
            }
            let words = if crate::look::NEW {
                crate::ui::Answers { main: Some("Stay with the new look"), other: ready.then_some("Go back to the old look"), ..Default::default() }
            } else {
                crate::ui::Answers { main: Some("Switch to the new look"), main_off: !ready, cancel: Some("Keep the old look"), tip: Some("Downloads it, then asks before it opens again"), ..Default::default() }
            };
            answer = crate::ui::answers(ui, &words);
        });
        let up = &mut self.state.updater;
        match answer {
            Some(crate::ui::Answer::Main) if !crate::look::NEW => up.change_look(),
            Some(crate::ui::Answer::Other) => up.change_look(),
            Some(_) => {
                up.look_window = false;
                up.keeps_look = !crate::look::NEW;
            }
            // (Shut without an answer: the old look asks again at the next start.)
            None => up.look_window &= open,
        }
    }
}
