//! One thread that opens and closes sound devices, in the order asked, and the lists of devices (`Devices`).
//! The system can take minutes to answer (a driver or device that hangs: a Mac took ten and a half, twice, and
//! Phosphor showed no window all that time; reports #496 to #498, 2026-12-25). Nothing on the main thread may ever
//! wait for it: hand it over with `later`, or read a `Devices` list.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait as _, HostTrait as _};

type Job = Box<dyn FnOnce() + Send>;

static WORKER: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();

/// Runs `job` on the sound system's thread, after those handed over before it. (No thread to be had: it's left out.)
pub fn later(job: impl FnOnce() + Send + 'static) {
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let run = move || {
            for job in rx {
                // (One that panics doesn't take the thread with it.)
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
        };
        std::thread::Builder::new().name("sound-system".into()).spawn(run).ok().map(|_| Mutex::new(tx))
    });
    if let Some(tx) = worker {
        let _ = tx.lock().unwrap_or_else(PoisonError::into_inner).send(Box::new(job));
    }
}

/// A sound system in order answers in a few thousandths of a second.
const QUICK: Duration = Duration::from_millis(300);

/// Asks `ask` again and again, `pause` apart, until an answer comes within `quick`. (Waits: for a thread of its own.)
fn until_quick(ask: impl Fn(), quick: Duration, pause: Duration) {
    loop {
        let began = Instant::now();
        ask();
        if began.elapsed() < quick {
            return;
        }
        std::thread::sleep(pause);
    }
}

/// May MIDI be opened? On the Mac opening it makes macOS look at the computer's volume on the main thread by itself
/// (App Nap: "Application started playing MIDI"), which froze the window for as long as the sound system didn't
/// answer (#497). So MIDI waits there until the sound system answers quickly: one that took minutes for its first
/// answer takes as long for the next.
pub fn midi_may_open() -> bool {
    static ANSWERS: AtomicBool = AtomicBool::new(false);
    static ASK: std::sync::Once = std::sync::Once::new();
    if !cfg!(target_os = "macos") || cfg!(test) {
        return true;
    }
    ASK.call_once(|| {
        let _ = std::thread::Builder::new().name("sound-check".into()).spawn(|| {
            // (What macOS asks for: the output the volume belongs to.)
            let ask = || drop(catch_unwind(|| cpal::default_host().default_output_device().map(|d| d.description().is_ok())));
            until_quick(ask, QUICK, Duration::from_secs(3));
            keep_midi_current(|| ANSWERS.store(true, Ordering::SeqCst));
        });
    });
    ANSWERS.load(Ordering::SeqCst)
}

/// Opens MIDI for the whole program, says so (`opened`), and stays: for a thread of its own, before anything else uses
/// MIDI. macOS updates a program's list of MIDI devices through the thread that opened MIDI first, and only while that
/// thread runs its event loop. When it was a thread that ended (0.5.89), a controller plugged in later was never seen.
#[cfg(target_os = "macos")]
pub fn keep_midi_current(opened: impl FnOnce()) {
    let _first = midir::MidiInput::new("Phosphor").ok();
    opened();
    loop {
        objc2_core_foundation::CFRunLoop::run();
        // (It only comes back when there's nothing to wait for: MIDI couldn't be opened.)
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(not(target_os = "macos"))]
pub fn keep_midi_current(opened: impl FnOnce()) {
    opened();
}

/// The system owes an answer for this long: it hangs, and the person is told.
pub const NO_ANSWER: Duration = Duration::from_secs(15);

/// How old a list may get while a menu shows it.
const FRESH: Duration = Duration::from_secs(2);

/// How often something missing is looked for again.
const AGAIN: Duration = Duration::from_secs(10);

/// A list of devices (sound, cameras) or installed tools the system may take long to give: the last one it gave.
pub struct Devices<T: 'static> {
    list: Mutex<Vec<T>>,
    asking: AtomicBool,
    answers: AtomicUsize,
    asked: Mutex<Option<Instant>>,
    ask: fn() -> Vec<T>,
}

impl<T: Clone + Send + 'static> Devices<T> {
    /// `ask` = asks the system (on a thread of its own, so one list that hangs holds up nothing else).
    pub const fn new(ask: fn() -> Vec<T>) -> Self {
        Self { list: Mutex::new(Vec::new()), asking: AtomicBool::new(false), answers: AtomicUsize::new(0), asked: Mutex::new(None), ask }
    }

    /// Asks the system again (unless it still owes an answer).
    pub fn refresh(&'static self) {
        if self.asking.swap(true, Ordering::SeqCst) {
            return;
        }
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        let asked = std::thread::Builder::new().name("device-list".into()).spawn(move || {
            let list = catch_unwind(self.ask).unwrap_or_default();
            *self.list.lock().unwrap_or_else(PoisonError::into_inner) = list;
            self.answers.fetch_add(1, Ordering::SeqCst);
            self.asking.store(false, Ordering::SeqCst);
        });
        if asked.is_err() {
            self.asking.store(false, Ordering::SeqCst);
        }
    }

    /// The system hasn't answered for `NO_ANSWER`.
    pub fn stuck(&self) -> bool {
        self.asking.load(Ordering::SeqCst) && self.asked.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|t| t.elapsed() >= NO_ANSWER)
    }

    /// No list has come yet ("Looking…", not "None found").
    pub fn waiting(&self) -> bool {
        self.answers.load(Ordering::SeqCst) == 0
    }

    /// Asks once; the list as it is now.
    pub fn first(&'static self) -> Vec<T> {
        if self.waiting() {
            self.refresh();
        }
        self.get()
    }

    /// Asked, and there's nothing (a tool that isn't installed): for a panel, each frame. Asks again every
    /// `AGAIN` while there's nothing, so one installed meanwhile is noticed.
    pub fn missing(&'static self, ctx: &eframe::egui::Context) -> bool {
        if !self.get().is_empty() {
            return false;
        }
        if self.asked.lock().unwrap_or_else(PoisonError::into_inner).is_none_or(|t| t.elapsed() >= AGAIN) {
            self.refresh();
        }
        ctx.request_repaint_after(if self.waiting() { Duration::from_millis(100) } else { AGAIN });
        !self.waiting()
    }

    /// The last list (empty until the first answer).
    pub fn get(&self) -> Vec<T> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// For a menu, each frame it's open: the list, asked for again when it's a while old (headphones plugged in…).
    pub fn in_menu(&'static self, ctx: &eframe::egui::Context) -> Vec<T> {
        if self.asked.lock().unwrap_or_else(PoisonError::into_inner).is_none_or(|t| t.elapsed() >= FRESH) {
            self.refresh();
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        self.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device list that takes long never holds up whoever wants it, and is there once the system answers.
    #[test]
    fn a_slow_list_is_not_waited_for() {
        static SLOW: Devices<u8> = Devices::new(|| {
            std::thread::sleep(Duration::from_millis(400));
            vec![7]
        });
        let began = Instant::now();
        SLOW.refresh();
        SLOW.refresh();
        assert!(SLOW.waiting() && SLOW.get().is_empty() && began.elapsed() < Duration::from_millis(200), "waited {:?}", began.elapsed());
        while SLOW.get().is_empty() && began.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(SLOW.get(), [7]);
        assert!(!SLOW.waiting());
    }

    /// A sound system that answers, but slowly, is asked again until it's quick.
    #[test]
    fn a_slow_answer_does_not_count() {
        let asked = AtomicUsize::new(0);
        let ask = || {
            if asked.fetch_add(1, Ordering::SeqCst) < 2 {
                std::thread::sleep(Duration::from_millis(600));
            }
        };
        until_quick(ask, Duration::from_millis(500), Duration::from_millis(1));
        assert_eq!(asked.load(Ordering::SeqCst), 3);
    }

    /// A panel asks every frame whether a tool is there: it's looked for once (starting it to see took a second, and
    /// was done every frame), never waited for, and only said to be missing after a look.
    #[test]
    fn a_missing_tool_is_looked_for_once() {
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        static TOOL: Devices<u8> = Devices::new(|| {
            LOOKS.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            Vec::new()
        });
        let ctx = eframe::egui::Context::default();
        let began = Instant::now();
        assert!(!TOOL.missing(&ctx) && began.elapsed() < Duration::from_millis(200), "still looking, not waited for");
        while !TOOL.missing(&ctx) && began.elapsed() < Duration::from_secs(8) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(TOOL.missing(&ctx) && LOOKS.load(Ordering::SeqCst) == 1);
    }

    /// Jobs run in order (a device is closed before it's opened again), also after one that panics.
    #[test]
    fn jobs_run_in_order() {
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..5 {
            let tx = tx.clone();
            later(move || {
                tx.send(i).unwrap();
                assert!(i != 2, "a test's panic");
            });
        }
        drop(tx);
        assert_eq!(rx.iter().collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
    }
}
