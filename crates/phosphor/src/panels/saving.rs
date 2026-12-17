//! Saving settings (brightness menu): autosave, and the backup copies made before each save (`backups`): kept or
//! not, and compressed or not, apart for autosaves so a show never pays for it.

use eframe::egui;
use egui_phosphor::regular as icon;

use crate::app::State;

pub(crate) fn saving_rows(ui: &mut egui::Ui, st: &mut State) {
    crate::ui::field(ui, &format!("{} Saving", icon::FLOPPY_DISK), |ui| {
        crate::ui::toggle(ui, &mut st.autosave, "Autosave")
            .on_hover_text(format!("The project saves itself every {} minutes when it has changed (after you've saved it once)", crate::app::AUTOSAVE_MINUTES));
        let mut keep = crate::backups::keep_copies();
        if crate::ui::toggle(ui, &mut keep, "Backup copies").on_hover_text("Before each save, the file that's there is copied into a \"Backups\" folder next to the project (the last 10 saves and the last 10 autosaves)").changed() {
            crate::backups::set_keep_copies(keep);
        }
    });
    ui.add_enabled_ui(crate::backups::keep_copies(), |ui| {
        crate::ui::field(ui, "Compress copies", |ui| {
            let mut gz = crate::backups::compress();
            if crate::ui::toggle(ui, &mut gz, "Saves").on_hover_text("Copies made when you save are compressed: a fraction of the size, and they open like any project").changed() {
                crate::backups::set_compress(gz);
            }
            let mut gz_auto = crate::backups::compress_auto();
            if crate::ui::toggle(ui, &mut gz_auto, "Autosaves").on_hover_text("Copies made by autosave are compressed too. Off leaves the processor alone during a show").changed() {
                crate::backups::set_compress_auto(gz_auto);
            }
        });
    });
}
