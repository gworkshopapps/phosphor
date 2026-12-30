//! File dialogs that never pause the show. On macOS they open as sheets on the main window while
//! rendering continues; the chosen paths arrive a frame later through `poll`.

pub(crate) mod other_way;

use other_way::{Ask, Kind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

/// What a dialog was opened for, so the app knows what to do with the answer.
#[derive(Clone, Debug)]
pub enum Purpose {
    LayerSource(u64),
    /// A laser file (.ild) for a Laser Designer shape.
    LaserFile(u64),
    /// An image a Video trace shape traces.
    LaserImage(u64),
    /// A laser look's onion skin (a picture behind the Designer's canvas).
    LaserOnion(u64),
    ImportFiles,
    WatchFolder,
    OpenProject,
    SaveProject,
    SaveSnapshot,
    /// Report a Bug › Save a snapshot: the program's state as a text file (`support::snapshot_text`).
    ReportSnapshot,
    StreamFile,
    /// Where Timeline › Render to a movie writes.
    RenderFile,
    /// Where extra recorder `i` writes.
    RecorderFile(usize),
    /// The timeline's sound track.
    TimelineSound,
    ExportShow,
    /// Where File › Save Packed Show writes the pack.
    SavePackedShow,
    /// A folder to unpack a packed show into (instead of beside it).
    UnpackInto,
    TouchOsc,
    /// A TouchOSC layout to bring in as Control Surface pages.
    ImportTouchOsc,
    ImportResolume,
    RelinkFolder,
    /// Where the Convert window saves the new file.
    ConvertFolder,
    /// A 3D model (OBJ) for this mapping surface.
    Model3d(u64),
    /// A 3D model (OBJ) whose vertices this layer shows as points.
    ModelPoints(u64),
    /// A table file (CSV) for this modulator's Data box.
    TableFile(u64),
    /// A stage photo for this output (mapping editor background).
    StagePhoto(u64),
    /// Stage › Venue picture: the picture behind the Stage layout.
    StageBackdrop,
    /// A picture or movie for this mapping slice to show (`Composition::show_file_on_slice`).
    SliceFile(u64),
    /// A folder for this collection to watch.
    CollectionFolder(String),
    /// Save the cue list's names and timings as CSV / read them back.
    ExportCues,
    ImportCues,
    /// A text file for this text layer (shown a part at a time).
    TextFile(u64),
    /// A calendar (.ics) whose events start cues.
    CueCalendar,
    /// A project to merge into this one.
    MergeProject,
    /// Where "Keep in my library" copies downloaded clips.
    LibraryFolder,
    /// A folder of clips: one layer per subfolder (Stack › + Layer).
    LayersFromFolder,
    /// A background picture for this output.
    OutputBackground(u64),
    /// A patch list (CSV) of LED fixtures.
    ImportFixtures,
    /// A reference picture: this layer's colors are matched to it.
    MatchColour(u64),
    /// Save / open a DMX recording.
    SaveDmxTake,
    OpenDmxTake,
    /// Save a layer's clip row as a bank file.
    ExportBank(u64),
    /// Replace a layer's clip row with a bank file.
    ImportBank(u64),
    /// Save this output's mapping as SVG.
    ExportMappingSvg(u64),
    /// Shapes from an SVG become masks on this output.
    ImportMasksSvg(u64),
}

pub struct Dialogs {
    tx: Sender<(Purpose, Vec<PathBuf>)>,
    rx: Receiver<(Purpose, Vec<PathBuf>)>,
    /// True while a dialog is showing (only one at a time).
    pub busy: bool,
    /// The system gave no file window (macOS handed back nothing for the open / save panel and the dialog library
    /// panicked: report 2026-11-25, Open then Save both did nothing). Taken by `take_failed` for a notice.
    failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The program showing the window asked another way, until it's in front (0: none).
    behind: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl Default for Dialogs {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, busy: false, failed: Default::default(), behind: Default::default() }
    }
}

/// Linux: a desktop with neither a file window service (xdg-desktop-portal) nor zenity answers at once, as if Cancel
/// had been pressed: Save and Import did nothing and said nothing. No person cancels that fast.
fn never_opened(paths: usize, after: std::time::Duration) -> bool {
    cfg!(target_os = "linux") && answered_too_fast(paths, after)
}

fn answered_too_fast(paths: usize, after: std::time::Duration) -> bool {
    paths == 0 && after.as_millis() < 150
}

impl Dialogs {
    /// Opens the dialog `make` builds. A dialog the system won't give (building or showing it panics) is noted in
    /// `failed` and answers with no paths, so the next one can still open. On the Mac it's first asked another way.
    fn run<F>(&mut self, purpose: Purpose, ask: Ask, make: impl FnOnce() -> F)
    where
        F: std::future::Future<Output = Vec<PathBuf>> + Send + 'static,
    {
        if self.busy {
            return;
        }
        // (`PHOSPHOR_TEST_NO_PANEL=1`: as if the system gave none.)
        let refused = std::env::var_os("PHOSPHOR_TEST_NO_PANEL").is_some();
        let made = if refused { None } else { std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).ok() };
        self.busy = true;
        let tx = self.tx.clone();
        let failed = self.failed.clone();
        let Some(future) = made else {
            log::warn!("the system gave no file window: asking another way");
            let behind = self.behind.clone();
            std::thread::spawn(move || {
                let started = |pid| behind.store(pid, std::sync::atomic::Ordering::Relaxed);
                let paths = other_way::ask(&ask, started).unwrap_or_else(|| {
                    failed.store(true, std::sync::atomic::Ordering::Relaxed);
                    Vec::new()
                });
                behind.store(0, std::sync::atomic::Ordering::Relaxed);
                let _ = tx.send((purpose, paths));
            });
            return;
        };
        std::thread::spawn(move || {
            let asked = std::time::Instant::now();
            let paths = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pollster::block_on(future))).unwrap_or_else(|_| {
                failed.store(true, std::sync::atomic::Ordering::Relaxed);
                Vec::new()
            });
            if never_opened(paths.len(), asked.elapsed()) {
                failed.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            let _ = tx.send((purpose, paths));
        });
    }

    /// Did a dialog fail to open since this was last asked?
    pub fn take_failed(&mut self) -> bool {
        self.failed.swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    /// (On this thread, for the second program's window.)
    #[cfg(target_os = "macos")]
    fn dialog_here(filter: &Option<(String, Vec<String>)>) -> rfd::FileDialog {
        let d = rfd::FileDialog::new();
        match filter {
            Some((name, exts)) => d.add_filter(name, exts),
            None => d,
        }
    }

    fn dialog_owned(filter: &Option<(String, Vec<String>)>) -> rfd::AsyncFileDialog {
        let d = rfd::AsyncFileDialog::new();
        match filter {
            Some((name, exts)) => d.add_filter(name, exts),
            None => d,
        }
    }

    pub fn pick_file(&mut self, purpose: Purpose, filter: Option<(&str, &[&str])>) {
        let filter = filter.map(|(n, e)| (n.to_string(), e.iter().map(|e| e.to_string()).collect::<Vec<_>>()));
        self.run(purpose, Ask { kind: Kind::File, filter: filter.clone() }, move || {
            let f = Self::dialog_owned(&filter).pick_file();
            async move { f.await.map(|h| vec![h.path().to_path_buf()]).unwrap_or_default() }
        });
    }

    pub fn pick_files(&mut self, purpose: Purpose, filter: Option<(&str, &[&str])>) {
        let filter = filter.map(|(n, e)| (n.to_string(), e.iter().map(|e| e.to_string()).collect::<Vec<_>>()));
        self.run(purpose, Ask { kind: Kind::Files, filter: filter.clone() }, move || {
            let f = Self::dialog_owned(&filter).pick_files();
            async move { f.await.map(|v| v.iter().map(|h| h.path().to_path_buf()).collect()).unwrap_or_default() }
        });
    }

    pub fn pick_folder(&mut self, purpose: Purpose) {
        self.run(purpose, Ask { kind: Kind::Folder, filter: None }, || {
            let f = rfd::AsyncFileDialog::new().pick_folder();
            async move { f.await.map(|h| vec![h.path().to_path_buf()]).unwrap_or_default() }
        });
    }

    pub fn save_file(&mut self, purpose: Purpose, filter: (&str, &[&str]), name: &str) {
        let filter = Some((filter.0.to_string(), filter.1.iter().map(|e| e.to_string()).collect::<Vec<_>>()));
        let name = name.to_string();
        let ask = Ask { kind: Kind::Save(name.clone()), filter: filter.clone() };
        self.run(purpose, ask, move || {
            let f = Self::dialog_owned(&filter).set_file_name(name).save_file();
            async move { f.await.map(|h| vec![h.path().to_path_buf()]).unwrap_or_default() }
        });
    }

    /// Finished dialogs (canceled ones come back with no paths).
    pub fn poll(&mut self) -> Vec<(Purpose, Vec<PathBuf>)> {
        let behind = self.behind.load(std::sync::atomic::Ordering::Relaxed);
        if behind != 0 && other_way::to_front(behind) {
            // (Only this one: another may have been asked for since.)
            let _ = self.behind.compare_exchange(behind, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed);
        }
        let done: Vec<_> = self.rx.try_iter().collect();
        if !done.is_empty() {
            self.busy = false;
        }
        done.into_iter().filter(|(_, p)| !p.is_empty()).collect()
    }
}

#[cfg(test)]
mod tests {
    /// No file window on the computer isn't a Cancel.
    #[test]
    fn an_answer_no_person_gives_is_a_window_that_never_opened() {
        let ms = std::time::Duration::from_millis;
        assert!(super::answered_too_fast(0, ms(4)));
        assert!(!super::answered_too_fast(0, ms(400)) && !super::answered_too_fast(1, ms(4)));
    }
}
