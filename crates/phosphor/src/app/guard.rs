//! Show-ending actions ask first. Quitting or closing the output windows while they're showing, and replacing a
//! project that has unsaved edits or is on the outputs (New Project, a template, a project file opened by File ›
//! Open, Open Recent, the Projects window or the Finder, a project from the account), each
//! wait for an "are you sure?" (`ui::ask_confirm_always`): one slip of the hand at a show must never black out the
//! room or lose the night's work. Undo can't bring a replaced project back (`History::start_over`), so the question
//! is the only safety there is. Nothing is asked when nothing would be lost.

use super::*;
use crate::ui::{Answer, Answers};

/// An action waiting for its answer.
pub(crate) enum Guarded {
    Quit,
    /// Close every output window.
    OutputsOff,
    NewProject,
    /// `phosphor_engine::TEMPLATES[i]`.
    Template(usize),
    /// A project opened from the account: (id, name, the project).
    FromAccount(String, String, Box<Composition>),
    /// The Resolume, VDMX or MadMapper project waiting in its import window, as a new project.
    Import,
    /// A project file (File › Open, Open Recent, the Projects window, the Finder); `true` = from the Projects
    /// window, which comes back when the file couldn't be opened (so another can be picked).
    OpenFile(String, bool),
    /// The project of a packed show (or a Trace drawing) that was just unpacked: (its file, who sent it).
    #[cfg(not(target_arch = "wasm32"))]
    Unpacked(std::path::PathBuf, Option<String>),
    /// A project file picked in the browser: (its name, the project).
    #[cfg(target_arch = "wasm32")]
    Picked(String, Box<Composition>),
}

/// A bench (`PHOSPHOR_BENCH_ASK=1`) asks as the app does, so `--keys` can show the questions; otherwise a bench does
/// everything at once (nobody is there to answer).
fn bench_asks() -> bool {
    std::env::var_os("PHOSPHOR_BENCH_ASK").is_some()
}

/// The pop-up's id (one question at a time).
const ASK: &str = "show_guard";
/// Temp data while "Save changes before quitting?" is asked: how many outputs are showing.
const SAVE_ASK: &str = "save_before_quit";

/// What quitting does to a stream or a recording.
const ENDS: &str = "A stream or a recording is running: quitting ends it.";

/// What a question says: (title, body, the button that goes ahead). `showing` = outputs open, `edited` = unsaved edits,
/// `sending` = a stream or a recording is running.
fn question(g: &Guarded, showing: usize, edited: bool, sending: bool) -> (String, String, &'static str) {
    let replaced = |title: String, yes| {
        let mut body = Vec::new();
        if edited {
            body.push("The project open now has changes that aren't saved, and Undo can't bring it back.".to_string());
        }
        if showing > 0 {
            body.push(crate::ui::plural(showing, "Its output is showing: it changes at once.", "Its {0} outputs are showing: they change at once."));
        }
        if sending {
            body.push("It's being streamed or recorded: that picture changes at once.".to_string());
        }
        // (One a line: each is translated by itself.)
        (title, body.join("\n"), yes)
    };
    match g {
        Guarded::Quit if showing == 0 => ("Quit while streaming or recording?".into(), ENDS.into(), "Quit"),
        Guarded::Quit => (
            "Quit while the outputs are showing?".into(),
            {
                let mut body = crate::ui::plural(showing, "1 output is on screen: quitting turns it off and its screen goes dark.", "{0} outputs are on screen: quitting turns them off and their screens go dark.");
                if sending {
                    body.push('\n');
                    body.push_str(ENDS);
                }
                body
            },
            "Quit",
        ),
        Guarded::OutputsOff => (
            "Close the output windows?".into(),
            format!("Every screen they fill goes dark. Blackout ({}) fades the show to black instead and keeps the windows where they are.", crate::menu::shortcut_of(crate::menu::Action::Blackout)),
            "Close outputs",
        ),
        Guarded::NewProject => replaced("Start a new project?".into(), "New project"),
        Guarded::Import => replaced("Open the import as a new project?".into(), "Open"),
        Guarded::Template(k) => replaced(format!("New project from \"{}\"?", phosphor_engine::TEMPLATES.get(*k).map_or("", |t| t.0)), "New project"),
        Guarded::FromAccount(_, name, _) => replaced(format!("Open \"{name}\" from your account?"), "Open"),
        Guarded::OpenFile(path, _) => replaced(format!("Open \"{}\"?", std::path::Path::new(path).file_stem().map_or(path.as_str().into(), |n| n.to_string_lossy())), "Open"),
        #[cfg(not(target_arch = "wasm32"))]
        Guarded::Unpacked(path, _) => replaced(format!("Open \"{}\"?", path.file_stem().map_or_else(Default::default, |n| n.to_string_lossy())), "Open"),
        #[cfg(target_arch = "wasm32")]
        Guarded::Picked(name, _) => replaced(format!("Open \"{}\"?", name.trim_end_matches(".phosphor")), "Open"),
    }
}

/// The same for quitting so the Phosphor in Applications opens (`app/runs_from.rs`): "Quit while the outputs are
/// showing?" right after "Move and reopen" read as a slip, and was answered with Cancel (report #520).
#[cfg(target_os = "macos")]
fn reopen_question(showing: usize, sending: bool) -> (String, String, &'static str) {
    let mut body = String::new();
    if showing > 0 {
        body = crate::ui::plural(showing, "Phosphor is in Applications now. 1 output is on screen: it goes dark for a few seconds, then comes back.", "Phosphor is in Applications now. {0} outputs are on screen: they go dark for a few seconds, then come back.");
    }
    if sending {
        body.push_str(if body.is_empty() { "" } else { "\n" });
        body.push_str(ENDS);
    }
    ("Reopen Phosphor from Applications?".into(), body, "Reopen")
}

/// Does `g` need asking? (Outputs open, edits not saved, a stream or a recording running.)
fn needs_asking(g: &Guarded, showing: usize, edited: bool, sending: bool) -> bool {
    match g {
        Guarded::OutputsOff => showing > 0,
        _ if sending => true,
        Guarded::Quit => showing > 0 || edited,
        Guarded::NewProject | Guarded::Import | Guarded::Template(_) | Guarded::FromAccount(..) | Guarded::OpenFile(..) => showing > 0 || edited,
        #[cfg(not(target_arch = "wasm32"))]
        Guarded::Unpacked(..) => showing > 0 || edited,
        #[cfg(target_arch = "wasm32")]
        Guarded::Picked(..) => showing > 0 || edited,
    }
}

impl PhosphorApp {
    /// Does `g` now, or asks first when it would end the show or lose edits (it's done once the answer is yes).
    pub(crate) fn guard(&mut self, ctx: &egui::Context, g: Guarded) {
        let showing = self.state.output.lock().map_or(0, |m| m.values().filter(|o| o.open).count());
        let edited = self.state.edited();
        if (self.bench_session && !bench_asks()) || !needs_asking(&g, showing, edited, self.state.sending()) {
            self.perform(ctx, g);
            return;
        }
        self.ask_first(ctx, g, showing, edited);
    }

    /// The question for `g` as it's asked with one output showing and edits not saved (bench pictures).
    pub(crate) fn bench_question(&mut self, ctx: &egui::Context, g: Guarded) {
        self.ask_first(ctx, g, 1, true);
    }

    fn ask_first(&mut self, ctx: &egui::Context, g: Guarded, showing: usize, edited: bool) {
        // Quitting with changes not saved: Save / Quit without saving / Cancel (owner, 2026-12-05).
        if matches!(g, Guarded::Quit) && edited {
            log::info!(target: "phosphor::action", "asking first: save changes before quitting?");
            if self.bench.is_some() {
                println!("ASK Save changes before quitting?");
            }
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(SAVE_ASK), showing));
            return;
        }
        #[allow(unused_mut)]
        let mut words = question(&g, showing, edited, self.state.sending());
        #[cfg(target_os = "macos")]
        if matches!(g, Guarded::Quit) && self.runs_from.reopening {
            words = reopen_question(showing, self.state.sending());
        }
        let (title, body, yes) = words;
        log::info!(target: "phosphor::action", "asking first: {title}");
        if self.bench.is_some() {
            println!("ASK {title} | {body}");
        }
        crate::ui::ask_confirm_always(ctx, ASK, &title, &body, yes);
        self.guarded = Some(g);
    }

    /// Each frame: the answer to a question `guard` asked (yes = it's done now; no = it's dropped).
    pub(crate) fn guard_answers(&mut self, ctx: &egui::Context) {
        self.save_before_quit(ctx);
        self.finish_save_and_quit(ctx);
        // (Not while another question waits: its answer would be taken for this one's.)
        #[cfg(not(target_arch = "wasm32"))]
        if self.guarded.is_none()
            && let Some((project, from)) = self.state.packs.take_unpacked()
        {
            self.guard(ctx, Guarded::Unpacked(project, from));
        }
        self.unsaved_from_last_time(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        self.ask_safe_start(ctx);
        #[cfg(target_os = "macos")]
        self.ask_runs_from(ctx);
        if self.guarded.is_none() {
            return;
        }
        if crate::ui::confirmed(ctx, ASK) {
            if let Some(g) = self.guarded.take() {
                self.perform(ctx, g);
            }
        } else if !crate::ui::asking(ctx, ASK) {
            self.guarded = None;
            #[cfg(not(target_arch = "wasm32"))]
            crate::update::stay_open();
        }
    }

    /// The main window asked to close (⌘Q, the red button, the Dock): while outputs are showing it waits for a yes.
    pub(crate) fn guard_close(&mut self, ctx: &egui::Context) {
        // An installer (Windows) closes Phosphor without asking: nobody may be there to answer.
        #[cfg(windows)]
        if !self.quit_confirmed && crate::crash_signals::close_asked() {
            log::info!("closing for an installer");
            self.quit_confirmed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if !ctx.input(|i| i.viewport().close_requested()) || self.quit_confirmed || (self.bench_session && !bench_asks()) || !(self.state.output_open() || self.state.edited() || self.state.sending()) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // (Quitting is the question now, whatever was being asked before.)
        if !matches!(self.guarded, Some(Guarded::Quit)) {
            self.guard(ctx, Guarded::Quit);
        }
    }

    /// "Save and quit": quits once the file is written. A save that failed says so and Phosphor stays open.
    fn finish_save_and_quit(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.quit_when_saved {
            if self.state.project_saver.busy() {
                ctx.request_repaint();
                return;
            }
            self.quit_when_saved = false;
            // (Not `edited()`: a timeline or a fader moving the project makes it edited again at once.)
            if self.state.save_failed {
                crate::update::stay_open();
                return;
            }
            self.quit_confirmed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
    }

    /// "Save changes before quitting?" while it's asked: Save (and quit), Quit without saving, Cancel. A project with
    /// no file yet: Save… asks where (quit again afterwards).
    fn save_before_quit(&mut self, ctx: &egui::Context) {
        let Some(showing) = ctx.data(|d| d.get_temp::<usize>(egui::Id::new(SAVE_ASK))) else { return };
        let name = self.state.project_path.as_deref().and_then(|p| std::path::Path::new(p).file_stem()).map(|n| n.to_string_lossy().into_owned());
        let mut body = match &name {
            Some(n) => format!("\"{n}\" has changes that aren't saved."),
            None => "This project has never been saved.".to_string(),
        };
        if showing > 0 {
            // (A line of its own: each is translated by itself.)
            body.push('\n');
            body.push_str(&crate::ui::plural(showing, "Its output is on screen and goes dark.", "Its {0} outputs are on screen and go dark."));
        }
        if self.state.sending() {
            body.push('\n');
            body.push_str(ENDS);
        }
        let words = Answers { main: Some(if name.is_some() { "Save and quit" } else { "Save…" }), danger: Some("Quit without saving"), cancel: Some("Cancel"), ..Default::default() };
        let Some(answer) = crate::ui::question(ctx, "phosphor_save_before_quit", "Save changes before quitting?", &words, |ui| {
            ui.label(body);
        }) else {
            ctx.request_repaint();
            return;
        };
        let (save, discard) = (answer == Answer::Main, answer == Answer::Danger);
        ctx.data_mut(|d| d.remove::<usize>(egui::Id::new(SAVE_ASK)));
        if save {
            if name.is_some() {
                self.state.save_project();
                self.quit_when_saved = true;
            } else {
                self.state.save_project_as();
                #[cfg(not(target_arch = "wasm32"))]
                crate::update::stay_open();
            }
        } else if discard {
            self.discard_on_quit = true;
            self.quit_confirmed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            crate::update::stay_open();
        }
    }

    /// At launch, when the last run ended with changes not saved to its file: keep them, or open the saved file.
    fn unsaved_from_last_time(&mut self, ctx: &egui::Context) {
        let Some(path) = self.unsaved_at_start.clone() else { return };
        let name = std::path::Path::new(&path).file_stem().map_or(path.clone(), |n| n.to_string_lossy().into_owned());
        let words = Answers { main: Some("Keep the changes"), danger: Some("Open the saved file"), ..Default::default() };
        let answer = crate::ui::question(ctx, "phosphor_unsaved_last_time", "Changes from last time weren't saved", &words, |ui| {
            ui.label(format!("Phosphor closed with changes to \"{name}\" that aren't in its file. Go on with them, or open the file as it was saved?"));
        });
        let (keep, saved) = (answer == Some(Answer::Main), answer == Some(Answer::Danger));
        if keep {
            self.state.mark_unsaved();
            self.unsaved_at_start = None;
        } else if saved {
            self.state.open_project_file(&path);
            self.unsaved_at_start = None;
        }
    }

    fn perform(&mut self, ctx: &egui::Context, g: Guarded) {
        let st = &mut self.state;
        match g {
            Guarded::Quit => {
                self.quit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Guarded::OutputsOff => {
                if st.output_open() {
                    st.toggle_output();
                }
            }
            Guarded::NewProject => {
                st.load_composition(Composition::starter());
                st.project_path = None;
                st.cloud_project = None;
                st.notice = Some("New project".into());
            }
            // (Only the desktop app reads other programs' projects.)
            #[cfg(target_arch = "wasm32")]
            Guarded::Import => {}
            #[cfg(not(target_arch = "wasm32"))]
            Guarded::Import => {
                if st.mad_import.is_some() {
                    st.finish_mad_import(true);
                } else {
                    st.finish_avc_import();
                }
            }
            Guarded::Template(k) => {
                let Some((name, _, make)) = phosphor_engine::TEMPLATES.get(k).copied() else { return };
                st.load_composition(make());
                st.project_path = None;
                st.cloud_project = None;
                st.notice = Some(format!("New project from \"{name}\""));
            }
            Guarded::FromAccount(id, name, comp) => {
                let newer = comp.made_by_newer().then(|| super::newer_words(&comp));
                st.load_composition(*comp);
                st.project_path = None;
                st.account_ui.name = name.clone();
                st.notice = Some(if let Some(words) = newer { crate::ui::notice::problem(words) } else { format!("Opened {name} from your account") });
                st.cloud_project = Some((id, name));
            }
            Guarded::OpenFile(path, from_projects) => {
                if !st.open_project_file(&path) && from_projects {
                    st.projects.open = true;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Guarded::Unpacked(project, from) => crate::panels::open_unpacked(st, &project, from.as_deref()),
            #[cfg(target_arch = "wasm32")]
            Guarded::Picked(name, comp) => {
                let newer = comp.made_by_newer().then(|| super::newer_words(&comp));
                st.load_composition(*comp);
                st.cloud_project = None;
                st.notice = Some(if let Some(words) = newer { crate::ui::notice::problem(words) } else { format!("Opened {name}") });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asked only when something would be lost: an output showing, or edits not saved.
    #[test]
    fn asks_only_when_the_show_or_edits_are_at_stake() {
        assert!(!needs_asking(&Guarded::OutputsOff, 0, true, false), "nothing showing: nothing goes dark");
        assert!(needs_asking(&Guarded::OutputsOff, 1, false, false));
        assert!(needs_asking(&Guarded::Quit, 1, false, false));
        assert!(needs_asking(&Guarded::Quit, 0, true, false), "quitting with unsaved changes asks to save (owner, 2026-12-05)");
        assert!(!needs_asking(&Guarded::Quit, 0, false, false));
        #[cfg(not(target_arch = "wasm32"))]
        assert!(needs_asking(&Guarded::Unpacked("/shows/Club/project.phosphor".into(), None), 0, true, false), "a packed show too");
        for g in [Guarded::NewProject, Guarded::Import, Guarded::Template(0), Guarded::OpenFile("/shows/Club.phosphor".into(), false)] {
            assert!(!needs_asking(&g, 0, false, false), "a saved project with no output open is replaced at once");
            assert!(needs_asking(&g, 0, true, false), "unsaved edits");
            assert!(needs_asking(&g, 2, false, false), "on the outputs");
        }
    }

    /// A stream or a recording with no output window open is a show too.
    #[test]
    fn asks_while_streaming_or_recording() {
        for g in [Guarded::Quit, Guarded::NewProject, Guarded::Template(0), Guarded::OpenFile("/shows/Club.phosphor".into(), false)] {
            assert!(needs_asking(&g, 0, false, true));
            let (title, body, _) = question(&g, 0, false, true);
            assert!(body.contains("record") && !title.contains("outputs"), "{title}: {body}");
        }
        assert!(!needs_asking(&Guarded::OutputsOff, 0, false, true), "closing no windows ends nothing");
        assert!(question(&Guarded::Quit, 1, false, true).1.contains(ENDS));
    }

    /// The words never promise an Undo that doesn't exist, and say what's at stake.
    #[test]
    fn questions_say_what_is_lost() {
        let (_, body, yes) = question(&Guarded::NewProject, 0, true, false);
        assert!(body.contains("aren't saved") && body.contains("can't bring it back"), "{body}");
        assert_eq!(yes, "New project");
        let (_, body, _) = question(&Guarded::Template(0), 2, false, false);
        assert!(body.contains("2 outputs") && !body.contains("saved"), "{body}");
        let (title, body, yes) = question(&Guarded::OpenFile("/shows/Club night.phosphor".into(), true), 0, true, false);
        assert_eq!(title, "Open \"Club night\"?");
        assert!(body.contains("aren't saved"), "{body}");
        assert_eq!(yes, "Open");
        let (title, body, _) = question(&Guarded::Quit, 1, false, false);
        assert!(title.starts_with("Quit") && body.contains("1 output"), "{body}");
        #[cfg(target_os = "macos")]
        {
            let (title, body, yes) = reopen_question(2, true);
            assert!(title.contains("Applications") && body.contains("2 outputs") && body.ends_with(ENDS) && yes == "Reopen", "{body}");
            assert_eq!(reopen_question(0, true).1, ENDS);
        }
    }
}
