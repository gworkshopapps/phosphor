//! The Convert window (right-click a media file > Convert…): pick a format, how much to compress and a size, see
//! what it will take on disk, convert, and (by default) use the new file in place of the old one in this project.

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;

use super::PhosphorApp;
use crate::convert::{Format, Quality, Size};
use crate::theme;

/// The window's state.
#[derive(Default)]
pub(crate) struct ConvertUi {
    pub open: bool,
    pub src: String,
    pub name: String,
    pub probe: Option<Result<crate::convert::Probe, String>>,
    pub format: Format,
    pub quality: Quality,
    pub size: Size,
    pub progress: Option<crate::convert::Shared>,
    /// Use the converted file in place of the original in this project when done.
    pub swap: bool,
    /// Every conversion that's going, whether its window is open or not: (original, use the new file in its place, how far).
    jobs: Vec<(String, bool, crate::convert::Shared)>,
    /// The finished file's size, read once (not from the disk every frame: it may be on a slow drive).
    done_size: Option<u64>,
    /// The folder the new file goes in (`convert::default_dir` until you pick another).
    pub dest: String,
}

impl ConvertUi {
    /// Opens the window for one file.
    pub fn open_for(&mut self, path: &str, name: &str) {
        // The one it's working on (or just finished): its progress, not a new start.
        if self.src == path && self.progress.is_some() && self.jobs.iter().any(|j| j.0 == path) {
            self.open = true;
            return;
        }
        let jobs = std::mem::take(&mut self.jobs);
        *self = ConvertUi { open: true, jobs, src: path.to_string(), name: name.to_string(), probe: Some(crate::convert::probe(path)), swap: true, dest: crate::convert::default_dir(path), ..Default::default() };
    }
}

impl ConvertUi {
    /// The conversions that just finished: (original, new file, use it in place of the original).
    fn take_finished(&mut self) -> Vec<(String, String, bool)> {
        // (The switch counts until it's done.)
        if let Some(j) = self.jobs.iter_mut().find(|j| j.0 == self.src) {
            j.1 = self.swap;
        }
        let mut done = Vec::new();
        self.jobs.retain(|(src, swap, p)| {
            let p = p.lock().unwrap();
            if p.finished && p.error.is_none() {
                done.push((src.clone(), p.output.clone(), *swap));
            }
            !p.finished
        });
        done
    }
}

impl super::State {
    /// Converted files go into the media bin (and in place of the original when asked), also with the window closed.
    /// Every frame.
    pub(crate) fn run_conversions(&mut self) {
        if self.convert.jobs.is_empty() {
            return;
        }
        for (src, out, swap) in self.convert.take_finished() {
            let name = std::path::Path::new(&out).file_name().map_or(out.clone(), |n| n.to_string_lossy().into_owned());
            if swap {
                self.comp.swap_media(&src, &out, &name);
                self.notice = Some(format!("Converted: this project now uses {name}"));
            } else {
                self.comp.add_media(&name, &out);
                self.notice = Some(format!("Converted: {name} is in the media bin"));
            }
        }
    }
}

/// The window's width (it never changes).
const WIDTH: f32 = 440.0;

fn mb(bytes: u64) -> String {
    if bytes >= 1 << 30 { format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64) } else { format!("{:.0} MB", bytes as f64 / (1u64 << 20) as f64) }
}

impl PhosphorApp {
    pub(crate) fn convert_window(&mut self, ctx: &egui::Context) {
        let c = &mut self.state.convert;
        if !c.open {
            return;
        }
        let mut open = true;
        let mut pick_dest = false;
        crate::ui::dialog(ctx, format!("{} Convert", icon::FILM_STRIP)).open(&mut open).resizable(false).default_width(WIDTH).show(ctx, |ui| {
            // One width, and every row keeps its place whatever is picked: the window changed size with each format
            // (descriptions of different lengths, rows coming and going: owner, 2026-11-14).
            ui.set_width(WIDTH);
            crate::ui::heading(ui, &c.name);
            let probe = match &c.probe {
                Some(Ok(p)) => p.clone(),
                Some(Err(e)) => {
                    ui.colored_label(crate::theme::warn_words(), e);
                    return;
                }
                None => return,
            };
            crate::ui::hint(ui, format!("Now: {} · {}×{} · {:.0} fps · {:.1} s · {}", probe.codec, probe.width, probe.height, probe.fps, probe.seconds, mb(probe.bytes)));
            ui.add_space(6.0);
            let progress = c.progress.as_ref().map(|p| p.lock().unwrap().clone());
            let busy = progress.as_ref().is_some_and(|p| !p.finished);
            ui.add_enabled_ui(!busy, |ui| {
                crate::ui::field(ui, "Format", |ui| {
                    let formats: Vec<(Format, String)> = Format::ALL.into_iter().map(|f| (f, f.name().to_string())).collect();
                    crate::ui::segmented(ui, &mut c.format, &formats, |_, _, _| {});
                });
                // The description in room for two lines, wrapped.
                let (rect, _) = ui.allocate_exact_size(egui::vec2(WIDTH, 34.0), egui::Sense::hover());
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    ui.add(egui::Label::new(RichText::new(c.format.about()).color(ui.visuals().weak_text_color())).wrap());
                });
                // Quality is there for every format (grayed out where a format has none), so nothing below it moves.
                let has_quality = c.format.has_quality();
                ui.add_enabled_ui(has_quality, |ui| {
                    crate::ui::toolbar(ui, |ui| {
                        for q in Quality::ALL {
                            crate::ui::pick_value(ui, &mut c.quality, q, q.name());
                        }
                    });
                });
                crate::ui::toolbar(ui, |ui| {
                    for s in Size::ALL {
                        crate::ui::pick_value(ui, &mut c.size, s, s.name());
                    }
                });
            });
            ui.add_space(6.0);
            let estimate = crate::convert::estimate(&probe, c.format, c.quality, c.size);
            let (w, h) = c.size.apply(probe.width, probe.height);
            ui.label(RichText::new(format!("About {} ({}×{})", mb(estimate), w, h)).strong().size(14.0));
            // Where it goes: shown, and yours to change.
            crate::ui::field(ui, "Saves to", |ui| {
                let shown = c.dest.replace(&std::env::var("HOME").unwrap_or_default(), "~");
                ui.add(egui::Label::new(RichText::new(crate::ui::short_name(&shown, 38)).monospace().size(11.0)).truncate()).on_hover_text(&c.dest);
                if crate::ui::small_command(ui, "Change…").on_hover_text("Pick the folder the converted file goes in").clicked() {
                    pick_dest = true;
                }
            });
            match crate::convert::free_space(&c.dest) {
                Some(free) if free < estimate + (512 << 20) => {
                    ui.colored_label(crate::theme::warn_words(), format!("Only {} free on that disk", mb(free)));
                }
                Some(free) => {
                    crate::ui::hint(ui, format!("{} free on that disk", mb(free)));
                }
                None => {}
            };
            // (Its line is always there, empty when it doesn't apply, so the window doesn't jump.)
            let silent = probe.has_audio && c.format.hap().is_some();
            ui.add_sized([WIDTH, 16.0], egui::Label::new(RichText::new(if silent { "Hap has no sound: the converted file will be silent." } else { "" }).color(crate::theme::warn_words())));
            crate::ui::toggle(ui, &mut c.swap, "Use the converted file in this project (in place of the original)");
            ui.add_space(6.0);
            match progress {
                None => {
                    if crate::ui::answers(ui, &crate::ui::Answers { main: Some("Convert"), note: Some("The original stays as it is."), ..Default::default() }).is_some() {
                        let job = crate::convert::start(crate::convert::Job { src: c.src.clone(), dir: c.dest.clone(), format: c.format, quality: c.quality, size: c.size, probe: probe.clone() });
                        c.jobs.push((c.src.clone(), c.swap, job.clone()));
                        c.progress = Some(job);
                        c.done_size = None;
                    }
                }
                Some(p) if !p.finished => {
                    ui.add(crate::ui::meter(p.done).show_percentage());
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                Some(p) => match &p.error {
                    Some(e) => {
                        ui.colored_label(crate::theme::warn_words(), e);
                        if crate::ui::answers(ui, &crate::ui::Answers { main: Some("Try again"), ..Default::default() }).is_some() {
                            c.progress = None;
                        }
                    }
                    None => {
                        let size = *c.done_size.get_or_insert_with(|| std::fs::metadata(&p.output).map_or(0, |m| m.len()));
                        ui.label(RichText::new(format!("{} Done: {}", icon::CHECK_CIRCLE, mb(size))).color(theme::accent()));
                        crate::ui::hint(ui, &p.output);
                        match crate::ui::answers(ui, &crate::ui::Answers { main: Some("Show the file"), other: Some("Convert another way"), ..Default::default() }) {
                            Some(crate::ui::Answer::Main) => crate::os::reveal(&p.output),
                            Some(_) => c.progress = None,
                            None => {}
                        }
                    }
                },
            }
        });
        if !open {
            self.state.convert.open = false;
        }
        if pick_dest {
            self.state.dialogs.pick_folder(crate::dialogs::Purpose::ConvertFolder);
        }
    }
}

#[cfg(test)]
mod keep_tests {
    use super::*;

    #[test]
    fn a_conversion_finished_behind_a_closed_window_still_counts() {
        let job = |src: &str, out: &str, finished: bool| (src.to_string(), true, crate::convert::Shared::new(std::sync::Mutex::new(crate::convert::Progress { finished, output: out.into(), ..Default::default() })));
        let mut c = ConvertUi { src: "/b.mov".into(), swap: false, jobs: vec![job("/a.mov", "/a_hap.mov", true), job("/b.mov", "/b_hap.mov", false)], ..Default::default() };
        assert_eq!(c.take_finished(), [("/a.mov".to_string(), "/a_hap.mov".to_string(), true)]);
        assert!(c.take_finished().is_empty(), "once");
        c.jobs[0].2.lock().unwrap().finished = true;
        assert_eq!(c.take_finished(), [("/b.mov".to_string(), "/b_hap.mov".to_string(), false)], "the switch as it is now");
    }
}
