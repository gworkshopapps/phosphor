//! Saving settings (brightness menu): autosave, the project file written compressed (for saves by hand and, apart,
//! for autosaves, so a show never pays for it), and the backup copies made before each save (`backups`).

use eframe::egui;
use egui_phosphor::regular as icon;

use crate::app::State;

pub(crate) fn saving_rows(ui: &mut egui::Ui, st: &mut State) {
    crate::ui::field(ui, &format!("{} Saving", icon::FLOPPY_DISK), |ui| {
        crate::ui::toggle(ui, &mut st.autosave, "Autosave")
            .on_hover_text(format!("The project saves itself every {} minutes when it has changed (after you've saved it once)", crate::app::AUTOSAVE_MINUTES));
        let mut gz = crate::backups::compress_file();
        if crate::ui::toggle(ui, &mut gz, "Compress the project file").on_hover_text("Save writes the project compressed: a fraction of the size, and it opens like any project. Off writes plain text (older Phosphor versions can only open plain files)").changed() {
            crate::backups::set_compress_file(gz);
        }
        let mut gz_auto = crate::backups::compress_autosave_file();
        if crate::ui::toggle(ui, &mut gz_auto, "Compress autosaves").on_hover_text("Autosave writes the project compressed too. Off leaves the processor alone during a show").changed() {
            crate::backups::set_compress_autosave_file(gz_auto);
        }
    });
    crate::ui::field(ui, "Backup copies", |ui| {
        let mut keep = crate::backups::keep_copies();
        if crate::ui::toggle(ui, &mut keep, "Keep").on_hover_text("Before each save, the file that's there is copied into a \"Backups\" folder next to the project (the last 10 saves and the last 10 autosaves)").changed() {
            crate::backups::set_keep_copies(keep);
        }
        // (Folded away while there are no copies.)
        if keep {
            let mut gz = crate::backups::compress();
            if crate::ui::toggle(ui, &mut gz, "Compress").on_hover_text("Copies made when you save are compressed").changed() {
                crate::backups::set_compress(gz);
            }
            let mut gz_auto = crate::backups::compress_auto();
            if crate::ui::toggle(ui, &mut gz_auto, "Compress autosave copies").on_hover_text("Copies made by autosave are compressed too. Off leaves the processor alone during a show").changed() {
                crate::backups::set_compress_auto(gz_auto);
            }
        }
    });
}
