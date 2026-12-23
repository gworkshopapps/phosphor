//! One camera, one opening at a time. A player that was dropped closes its camera on its own thread, a moment later
//! (`reaper`): setting the same camera again right then opened it while it was still being closed, and cameras answer
//! that with an error or no picture (reports #475, #476). `enter` waits for both: another opening of that camera, and
//! a closing one. Two layers showing the same camera at once still work: a camera in use that isn't closing is no
//! reason to wait.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Waited at most for the camera's last use to end (then it's tried anyway: the camera says why it can't).
const WAIT: Duration = Duration::from_secs(12);

/// One use of a camera, from the start of its opening until its input is closed (the last clone is dropped).
pub(super) struct CameraUse {
    device: String,
    opening: AtomicBool,
    closing: AtomicBool,
}

static USES: Mutex<Vec<Weak<CameraUse>>> = Mutex::new(Vec::new());

/// Waits for the camera's turn. Never on the UI thread: live inputs open on their own.
pub(super) fn enter(device: &str) -> Arc<CameraUse> {
    let until = Instant::now() + WAIT;
    loop {
        {
            let mut uses = USES.lock().unwrap_or_else(|e| e.into_inner());
            uses.retain(|u| u.strong_count() > 0);
            let busy = uses.iter().filter_map(Weak::upgrade).any(|u| u.device == device && (u.opening.load(Ordering::SeqCst) || u.closing.load(Ordering::SeqCst)));
            if !busy || Instant::now() >= until {
                let mine = Arc::new(CameraUse { device: device.to_string(), opening: AtomicBool::new(true), closing: AtomicBool::new(false) });
                uses.push(Arc::downgrade(&mine));
                return mine;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl CameraUse {
    /// It's open: others may open it too.
    pub(super) fn opened(&self) {
        self.opening.store(false, Ordering::SeqCst);
    }

    /// Its player is gone: whoever wants the camera next waits until this use has ended.
    pub(super) fn closing(&self) {
        self.closing.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_set_again_waits_until_its_last_use_has_closed() {
        let ms = Duration::from_millis;
        let first = enter("gate test cam");
        first.opened();
        // In use and staying: a second layer opens it at once. Another camera never waits.
        let t = Instant::now();
        let second = enter("gate test cam");
        second.opened();
        drop(second);
        drop(enter("gate test other"));
        assert!(t.elapsed() < ms(15), "{:?}", t.elapsed());
        // Closing: the next one waits until it has closed.
        first.closing();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(ms(200));
            drop(first);
        });
        let t = Instant::now();
        let third = enter("gate test cam");
        assert!(t.elapsed() >= ms(150), "{:?}", t.elapsed());
        closer.join().unwrap();
        // Still opening: the next one waits for that too.
        let opener = std::thread::spawn(move || {
            std::thread::sleep(ms(200));
            third.opened();
            third
        });
        let t = Instant::now();
        drop(enter("gate test cam"));
        assert!(t.elapsed() >= ms(150), "{:?}", t.elapsed());
        drop(opener.join().unwrap());
    }
}
