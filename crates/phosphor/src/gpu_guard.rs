//! GPU errors don't end the show: wgpu's default for an error nobody caught is to stop the app; here it's written to
//! the log (and said once on screen) and the frame carries on. A lost device (driver reset, eGPU unplugged) is
//! logged and said too: Phosphor can't draw again without restarting, and the watchdog + reopen-as-it-was cover that.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use phosphor_engine::wgpu;

#[derive(Clone, Default)]
pub struct GpuGuard {
    /// The first error since the last log line, and how many came in all.
    errors: Arc<Mutex<(Option<String>, u64)>>,
    /// When the log was last written (an error repeating every frame is one line a second).
    logged: Arc<Mutex<Option<std::time::Instant>>>,
    lost: Arc<AtomicBool>,
    /// Already said on screen (once per run is enough).
    told: Arc<AtomicBool>,
    /// The device is gone for good this run (a driver reset, not our own `destroy`): stays set.
    gone: Arc<AtomicBool>,
    /// What the driver said when it went, and when this run's device was made.
    said: Arc<Mutex<String>>,
    since: Option<std::time::Instant>,
}

impl GpuGuard {
    pub fn install(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        #[cfg(target_os = "macos")]
        stick_for_tests(device, queue);
        #[cfg(not(target_os = "macos"))]
        let _ = queue;
        let guard = GpuGuard { since: Some(std::time::Instant::now()), ..Default::default() };
        let errors = guard.errors.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            if let Ok(mut errs) = errors.lock() {
                if errs.0.is_none() {
                    errs.0 = Some(e.to_string());
                }
                errs.1 += 1;
            }
        }));
        let (lost, gone, said) = (guard.lost.clone(), guard.gone.clone(), guard.said.clone());
        device.set_device_lost_callback(move |reason, message| {
            log::error!(target: "phosphor::gpu", "graphics device lost ({reason:?}): {message}");
            lost.store(true, Ordering::Relaxed);
            // Destroyed = the device was let go on purpose (quitting): not a reset.
            if reason != wgpu::DeviceLostReason::Destroyed {
                if let Ok(mut s) = said.lock() {
                    *s = one_line(&message);
                }
                gone.store(true, Ordering::Relaxed);
            }
        });
        // Tests: act as if the device were lost after this many seconds (`PHOSPHOR_TEST_LOSE_DEVICE`): the restart and
        // reopen that follow can be checked without making a driver reset.
        if let Some(secs) = std::env::var("PHOSPHOR_TEST_LOSE_DEVICE").ok().and_then(|s| s.parse::<u64>().ok()) {
            let gone = guard.gone.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(secs));
                log::error!(target: "phosphor::gpu", "graphics device lost (test: PHOSPHOR_TEST_LOSE_DEVICE)");
                gone.store(true, Ordering::Relaxed);
            });
        }
        guard
    }

    /// The graphics device was lost this run (a driver reset, the card switched off): nothing can be drawn again
    /// until Phosphor starts again.
    pub fn device_gone(&self) -> bool {
        self.gone.load(Ordering::Relaxed)
    }

    /// For crash.log: what the driver said when the device was lost, and how long Phosphor had been drawing.
    pub fn loss(&self) -> String {
        let said = self.said.lock().map(|s| s.clone()).unwrap_or_default();
        let secs = self.since.map_or(0, |t| t.elapsed().as_secs());
        let card = crate::card_memory::now().map_or(String::new(), |(used, budget)| format!("; card memory {used} of {budget} MB"));
        format!("after {secs} s; the driver said: {}{card}", if said.trim().is_empty() { "nothing" } else { said.trim() })
    }

    /// Errors since the last look, written to the log; the first one ever (or a lost device) as a notice.
    pub fn poll(&self) -> Option<String> {
        if let Some(note) = phosphor_engine::take_made_smaller() {
            log::warn!(target: "phosphor::gpu", "{note}");
        }
        let lost = self.lost.swap(false, Ordering::Relaxed);
        let mut logged = self.logged.lock().ok()?;
        if logged.is_some_and(|t| t.elapsed().as_secs_f32() < 1.0) && !lost {
            return None;
        }
        let (first, count) = self.errors.lock().map(|mut e| std::mem::take(&mut *e)).unwrap_or_default();
        if let Some(e) = &first {
            *logged = Some(std::time::Instant::now());
            let more = if count > 1 { format!(" ({} like it in the last second)", count - 1) } else { String::new() };
            // The whole message on one line: wgpu's first line is only "Validation Error"; what failed is in the
            // "Caused by" lines (reports 2026-11-23 said nothing more).
            log::warn!(target: "phosphor::gpu", "skipped a GPU error: {}{more}", one_line(e));
        }
        let first = first.map(|e| e.lines().next().unwrap_or_default().to_string());
        if lost {
            return Some("The graphics card reset. Save and restart Phosphor (it reopens where you were).".into());
        }
        if let Some(e) = first
            && !self.told.swap(true, Ordering::Relaxed)
        {
            return Some(format!("A GPU error was skipped (the show goes on; details in Help › Report a Bug): {e}"));
        }
        None
    }
}

/// Tests (`PHOSPHOR_TEST_STICK_GPU=seconds:pieces`): after that many seconds the chip gets work it can never finish, as
/// in report #401. macOS gives up on each piece after about 5 s, so one piece = a chip that goes on by itself, several
/// = one that stays stopped.
#[cfg(target_os = "macos")]
fn stick_for_tests(device: &wgpu::Device, queue: &wgpu::Queue) {
    use objc2_metal::{MTLCommandBuffer, MTLCommandQueue, MTLDevice};
    let Ok(asked) = std::env::var("PHOSPHOR_TEST_STICK_GPU") else { return };
    let Some((secs, pieces)) = asked.split_once(':').and_then(|(s, n)| Some((s.parse::<u64>().ok()?, n.parse::<u32>().ok()?))) else { return };
    let (device, queue) = (device.clone(), queue.clone());
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        // SAFETY: only adds command buffers of our own to wgpu's queue; they touch none of its resources.
        let (Some(d), Some(q)) = (unsafe { device.as_hal::<wgpu::hal::api::Metal>() }, unsafe { queue.as_hal::<wgpu::hal::api::Metal>() }) else { return };
        let Some(never) = d.raw_device().newEvent() else { return };
        log::error!(target: "phosphor::gpu", "test: {pieces} pieces of work the graphics chip can't finish");
        for _ in 0..pieces {
            if let Some(c) = q.as_raw().commandBuffer() {
                c.encodeWaitForEvent_value(&never, 1);
                c.commit();
            }
        }
        // (Kept: the waiting work needs it.)
        std::mem::forget(never);
    });
}

/// A multi-line wgpu error as one log line (its words, spaces squeezed).
fn one_line(e: &str) -> String {
    e.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GPU mistake (a buffer that can't exist) is logged and said once, and doesn't stop the app.
    #[test]
    fn a_gpu_error_is_caught_not_fatal() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else { return };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default())) else { return };
        let guard = GpuGuard::install(&device, &queue);
        for _ in 0..2 {
            // MAP_READ with STORAGE isn't allowed: a validation error (would end the app without the guard).
            let _ = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        }
        let said = guard.poll();
        assert!(said.is_some_and(|s| s.contains("GPU error")));
        let _ = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        assert_eq!(guard.poll(), None, "said once");
    }

    #[test]
    fn the_whole_error_fits_one_log_line() {
        assert_eq!(one_line("Validation Error\n\nCaused by:\n  Surface is not configured"), "Validation Error Caused by: Surface is not configured");
    }
}
