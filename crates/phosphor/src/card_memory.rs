//! How much of the graphics card's memory this program uses, and how much Windows lets it have (report #532: a card
//! with 4 GB reset while 4K clips opened). Unlike wgpu's own count (`Stats::watch_gpu_memory`) this one also holds the
//! movie decoders: on Windows each open movie has a Direct3D 11 decoder of its own on the card.
//!
//! Read once a second on a thread of its own (`start`), never on the UI thread.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What one more movie may take on the card, in MB: a 4K H.264 clip measured 335 (its decoder's pictures).
const MOVIE_MB: u64 = 350;
/// Clips are only kept ready up to this much of what Windows allows (the rest is for the clips that play: a fade has
/// two of them open on a layer), and the ones kept ready are let go one by one past `FULL`. In percent.
const READY_UP_TO: u64 = 75;
const FULL: u64 = 90;
/// The person is told when the card has been past `FULL` this many readings (seconds) on end.
const TELL_AFTER: u64 = 10;

/// The fullest card's memory now, in MB: used by this program, and what Windows lets it have (0 = not known).
static USED: AtomicU64 = AtomicU64::new(0);
static BUDGET: AtomicU64 = AtomicU64::new(0);
/// Readings so far, and how many of the last ones on end found the card full.
static READINGS: AtomicU64 = AtomicU64::new(0);
static FULL_FOR: AtomicU64 = AtomicU64::new(0);

/// How many clips may be kept ready (`media::preload`). On a card with little memory, six 4K clips kept ready filled it
/// far past what Windows allows (5.0 of 3.3 GB, measured on a Quadro T1000).
#[derive(Default)]
pub struct Room {
    reading: u64,
    /// How many more may open before the next reading, and how many were ready or opening when last asked.
    left: usize,
    kept: usize,
}

impl Room {
    /// The most clips to keep ready now: `ready` are, `opening` are on their way (not on the card yet), and `most` are
    /// wanted at best.
    pub fn for_ready(&mut self, ready: usize, opening: usize, most: usize) -> usize {
        self.update(now(), READINGS.load(Relaxed), ready, opening, most)
    }

    fn update(&mut self, card: Option<(u64, u64)>, reading: u64, ready: usize, opening: usize, most: usize) -> usize {
        // (Not known: a Mac, Linux, or the first second. As many as wanted.)
        let Some((used, budget)) = card else { return most };
        let mut kept = ready + opening;
        if reading != self.reading {
            self.reading = reading;
            if used * 100 > budget * FULL {
                self.left = 0;
                kept = kept.saturating_sub(1);
            } else {
                self.left = ((budget * READY_UP_TO / 100).saturating_sub(used + opening as u64 * MOVIE_MB) / MOVIE_MB) as usize;
            }
        } else {
            // What opened since the reading shows only in the next one. (One taken by a layer makes no room: it plays.)
            self.left = self.left.saturating_sub(kept.saturating_sub(self.kept));
        }
        self.kept = kept;
        (kept + self.left).min(most)
    }
}

/// True once in a run: the card has been full for a while, although no more clips are kept ready.
pub fn tell_full() -> bool {
    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    FULL_FOR.load(Relaxed) >= TELL_AFTER && !TOLD.swap(true, Relaxed)
}

/// (used, allowed) in MB on the card that's fullest, once it has been read.
pub fn now() -> Option<(u64, u64)> {
    let budget = BUDGET.load(Relaxed);
    (budget > 0).then(|| (USED.load(Relaxed), budget))
}

/// The card with the least room for this program among `cards` (used, allowed; bytes).
#[cfg_attr(not(windows), allow(dead_code))]
fn fullest(cards: impl IntoIterator<Item = (u64, u64)>) -> Option<(u64, u64)> {
    cards.into_iter().filter(|(_, budget)| *budget > 0).max_by(|a, b| (a.0 as f64 / a.1 as f64).total_cmp(&(b.0 as f64 / b.1 as f64)))
}

/// Is this reading worth a line in the session log? Each eighth of what's allowed, going up.
#[cfg_attr(not(windows), allow(dead_code))]
fn step(used: u64, budget: u64) -> u64 {
    used * 8 / budget.max(1)
}

#[cfg(not(windows))]
pub fn start() {}

#[cfg(windows)]
pub fn start() {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter3, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO};
    use windows::core::Interface;
    let _ = std::thread::Builder::new().name("card memory".into()).spawn(|| {
        // SAFETY: DXGI objects made, used and let go on this thread; the info struct is ours.
        let cards: Vec<IDXGIAdapter3> = unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return };
            (0..).map_while(|i| factory.EnumAdapters1(i).ok()).filter(|a| a.GetDesc1().is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)).filter_map(|a| a.cast().ok()).collect()
        };
        let mut logged = 0;
        while !cards.is_empty() {
            let read = cards.iter().filter_map(|c| {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                // SAFETY: as above.
                unsafe { c.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
                Some((info.CurrentUsage, info.Budget))
            });
            if let Some((used, budget)) = fullest(read) {
                USED.store(used >> 20, Relaxed);
                BUDGET.store(budget >> 20, Relaxed);
                READINGS.fetch_add(1, Relaxed);
                if used / 100 > budget / 10_000 * FULL {
                    FULL_FOR.fetch_add(1, Relaxed);
                } else {
                    FULL_FOR.store(0, Relaxed);
                }
                let at = step(used, budget);
                if at > logged {
                    log::info!(target: "phosphor::gpu", "card memory: {} of {} MB, movies' decoders included", used >> 20, budget >> 20);
                }
                logged = at;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_with_the_least_room_counts() {
        assert_eq!(fullest([(1, 10), (3, 4), (5, 0), (9, 100)]), Some((3, 4)));
        assert_eq!(fullest([]), None);
        assert_eq!((step(0, 4000), step(499, 4000), step(3600, 4000), step(5000, 4000), step(5, 0)), (0, 0, 7, 10, 40));
    }

    #[test]
    fn a_small_card_keeps_fewer_clips_ready_and_never_swings() {
        // 4 GB card as measured: 3347 allowed, the playing clips take 2317, 335 each for a clip kept ready.
        let used = |kept: usize| 2317 + 335 * kept as u64;
        let mut room = Room::default();
        let mut kept = 6;
        let mut seen = Vec::new();
        for reading in 1..20 {
            // (Asked 60 times a second, read once.)
            for _ in 0..60 {
                kept = room.update(Some((used(kept), 3347)), reading, kept, 0, 6);
            }
            seen.push(kept);
        }
        assert_eq!(seen[..4], [5, 4, 3, 2], "let go one by one");
        assert!(used(kept) * 100 <= 3347 * FULL && seen[6..].iter().all(|k| *k == kept), "{seen:?}");
        // Two 4K clips playing on the same card: three more have room.
        let mut room = Room::default();
        assert_eq!(room.update(Some((1300, 3347)), 1, 0, 0, 6), 3);
        assert_eq!(room.update(Some((1300, 3347)), 1, 0, 3, 6), 3);
        // A column change takes them: no new ones before the card has been read again, and those on their way count.
        assert_eq!(room.update(Some((1300, 3347)), 1, 0, 0, 6), 0);
        assert_eq!(room.update(Some((1300, 3347)), 2, 0, 3, 6), 3);
        // A big card, or one that can't be read: all of them.
        assert_eq!(Room::default().update(Some((2317, 7300)), 1, 0, 0, 6), 6);
        assert_eq!(Room::default().update(None, 0, 0, 0, 6), 6);
    }
}
