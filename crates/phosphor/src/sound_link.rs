//! Sound streams that end by themselves: a device unplugged, its format changed, another default device picked, the
//! computer's sound service started again. The system says so once and then never calls again, so whoever opened the
//! stream has to open it again (report 2026-12-24: an input that went silent for good).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Whether this error means the stream is over (or no longer the right one) and must be opened again. The others
/// are hiccups: a block that came late, no priority for the sound thread, a stream the system moved by itself.
fn ends_it(kind: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind as K;
    !matches!(kind, K::Xrun | K::RealtimeDenied | K::DeviceChanged)
}

/// Set by a stream's error callback once the stream is over.
#[derive(Clone, Default)]
pub struct Ended(Arc<AtomicBool>);

impl Ended {
    pub fn is(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Takes note of an error; true if it ends the stream.
    pub fn note(&self, kind: cpal::ErrorKind) -> bool {
        let over = ends_it(kind);
        if over {
            self.0.store(true, Ordering::Relaxed);
        }
        over
    }
}

/// Call first on every thread that opens a sound stream: Windows gives each thread a mode (COM), cpal picks the one
/// for windows, and after its sound service was started again Windows refused streams on such threads for good
/// ("Cannot change thread mode after it is set", 2026-12-24). The mode is never given back: with no thread left in
/// it Windows would take it down under the streams of the others.
pub fn sound_thread() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        // (A thread that has a mode already keeps it.)
        let _ = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
    }
}

/// How long to wait before the next try to open a stream again, after `tries` that didn't last: at once, then 1, 2
/// and 4 seconds, then every 5.
pub fn wait_before(tries: u32) -> Duration {
    match tries {
        0 => Duration::ZERO,
        1..=3 => Duration::from_secs(1 << (tries - 1)),
        _ => Duration::from_secs(5),
    }
}

/// A stream that ran this long was really back: the next time it ends counts as the first.
pub const LASTED: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::ErrorKind as K;

    #[test]
    fn hiccups_dont_end_a_stream_and_a_device_that_went_does() {
        let e = Ended::default();
        for k in [K::Xrun, K::RealtimeDenied, K::DeviceChanged] {
            assert!(!e.note(k) && !e.is(), "{k:?}");
        }
        for k in [K::DeviceNotAvailable, K::StreamInvalidated, K::HostUnavailable, K::BackendError] {
            let e = Ended::default();
            assert!(e.note(k) && e.is(), "{k:?}");
        }
    }

    #[test]
    fn the_first_try_is_at_once_and_the_wait_stays_short() {
        assert_eq!(wait_before(0), Duration::ZERO);
        assert!((1..100).all(|n| wait_before(n) >= Duration::from_secs(1) && wait_before(n) <= Duration::from_secs(5)));
    }
}
