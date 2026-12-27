//! Mac: asked once as Phosphor opens. It runs from a disk image or another drive: move it to Applications? It's the
//! Intel version on an Apple chip: get the other one? (See `crate::runs_from`.)

use super::*;
use crate::ui::{Answer, Answers};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

const DOWNLOAD: &str = "https://phosphorvj.com/download/";

#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Ask {
    Move(PathBuf),
    Intel,
}

impl Ask {
    /// How a question already answered is remembered (one a line in the settings).
    fn key(&self) -> String {
        match self {
            Ask::Move(p) => p.to_string_lossy().into_owned(),
            Ask::Intel => "intel".into(),
        }
    }
}

#[derive(Default)]
pub(crate) struct RunsFrom {
    ask: Option<Ask>,
    told: Vec<String>,
    /// Copying to Applications.
    moving: Option<Receiver<Result<PathBuf, String>>>,
    /// Copied: this one is quitting so the one in Applications opens (which may ask first).
    pub(crate) reopening: bool,
}

/// Said when that question is answered with no. (Report #520: the disk image was ejected two minutes later, with the
/// show still running from it.)
const STILL_HERE: &str = "Phosphor is in Applications now, but this one still runs from the disk image or the other drive. Keep that connected until you quit, then open Phosphor from Applications.";

impl RunsFrom {
    pub(crate) fn new(stored: Option<String>, asks: bool) -> Self {
        let told: Vec<String> = stored.unwrap_or_default().lines().map(str::to_string).collect();
        let ask = asks.then(|| next(crate::runs_from::other_drive().map(Into::into), crate::runs_from::translated(), &told)).flatten();
        if let Some(ask) = &ask {
            log::info!("asking at the start: {}", if *ask == Ask::Intel { "the Intel version on an Apple chip" } else { "move to Applications" });
        }
        Self { ask, told, ..Default::default() }
    }

    pub(crate) fn stored(&self) -> String {
        self.told.join("\n")
    }

    pub(crate) fn bench_ask(&mut self, ask: Ask) {
        self.ask = Some(ask);
    }
}

/// The question to ask at this start: one, and none twice.
fn next(drive: Option<PathBuf>, translated: bool, told: &[String]) -> Option<Ask> {
    drive.map(Ask::Move).into_iter().chain(translated.then_some(Ask::Intel)).find(|a| !told.contains(&a.key()))
}

impl PhosphorApp {
    pub(crate) fn ask_runs_from(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.runs_from.moving {
            match rx.try_recv() {
                Ok(Ok(app)) => {
                    self.runs_from.moving = None;
                    self.runs_from.reopening = true;
                    log::info!("Phosphor is in Applications: reopening from there");
                    crate::update::relaunch(ctx, &app);
                }
                Ok(Err(e)) => {
                    self.runs_from.moving = None;
                    log::warn!("moving to Applications: {e}");
                    self.state.notice = Some(crate::ui::notice::problem("Couldn't move Phosphor to Applications. Quit it, then drag Phosphor onto the Applications folder in the Finder."));
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            }
            return;
        }
        if self.runs_from.reopening && !crate::update::reopens() {
            self.runs_from.reopening = false;
            log::info!("not reopened: still running from the other drive");
            self.state.notice = Some(crate::ui::notice::problem(STILL_HERE));
        }
        let Some(ask) = self.runs_from.ask.clone() else { return };
        // (One question at a time.)
        if self.safe_start.is_some() || self.guarded.is_some() || self.unsaved_at_start.is_some() {
            return;
        }
        let (title, body, main) = match &ask {
            Ask::Move(_) => ("Move Phosphor to Applications?", "Phosphor is running from a disk image or another drive. If that is ejected or unplugged, the show ends. In Applications it's safe.", "Move and reopen"),
            Ask::Intel => (
                "This is Phosphor for Intel Macs",
                "This Mac has an Apple chip. The Apple silicon version runs faster on it, and it can also capture the screen, windows and the Mac's own sound, which this one can't. Your projects and settings stay. Keep this version if you use FFGL plugins made only for Intel.",
                "Get the faster version",
            ),
        };
        let words = Answers { main: Some(main), cancel: Some("Not now"), ..Default::default() };
        let Some(answer) = crate::ui::question(ctx, "phosphor_runs_from", title, &words, |ui| {
            ui.label(body);
        }) else {
            return;
        };
        self.runs_from.ask = None;
        // (Not remembered for a move that was wanted: it's asked again if it didn't work.)
        if answer != Answer::Main || ask == Ask::Intel {
            self.runs_from.told.push(ask.key());
        }
        if answer != Answer::Main {
            return;
        }
        match ask {
            Ask::Intel => ctx.open_url(egui::OpenUrl::new_tab(DOWNLOAD)),
            Ask::Move(_) => {
                let (tx, rx) = std::sync::mpsc::channel();
                self.runs_from.moving = Some(rx);
                self.state.notice = Some("Moving Phosphor to Applications…".into());
                std::thread::Builder::new().name("phosphor-move".into()).spawn(move || drop(tx.send(crate::update::move_to_applications()))).ok();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_question_is_asked_once() {
        let image = || Some(PathBuf::from("/Volumes/Phosphor/Phosphor.app"));
        assert_eq!(next(None, false, &[]), None);
        assert_eq!(next(image(), true, &[]), Some(Ask::Move(image().unwrap())));
        let told = vec!["/Volumes/Phosphor/Phosphor.app".to_string()];
        assert_eq!(next(image(), true, &told), Some(Ask::Intel));
        assert_eq!(next(image(), true, &[told[0].clone(), "intel".into()]), None);
    }
}
