//! Crash recovery: snapshot, restore and the recovered banner.

use super::*;
use crate::ui::{Answer, Answers};

/// The arrangement of panels in a snapshot.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn dock_of(s: &crate::recovery::Snapshot) -> Option<DockState<Tab>> {
    match s.dock.as_ref()? {
        serde_json::Value::String(text) => from_text(text),
        other => serde_json::from_value(other.clone()).ok(),
    }
}

impl PhosphorApp {
    /// The last show ended Phosphor again and again and was left out: open it once more, or go on without it. It's
    /// kept as a project file whatever the answer.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ask_safe_start(&mut self, ctx: &egui::Context) {
        let Some(safe) = &self.safe_start else { return };
        let words = Answers { main: Some("Start without it"), other: Some("Open it again"), ..Default::default() };
        let mut answer = crate::ui::question(ctx, "phosphor_safe_start", "Phosphor kept closing with this show", &words, |ui| {
            ui.label(format!("Phosphor closed by itself several times in a row soon after opening \"{}\", so it started without it this time. Nothing is lost: the show is kept in the file below, and in File › Open Recent.", safe.name));
            ui.add_space(6.0);
            crate::ui::hint(ui, safe.copy.to_string_lossy());
            ui.add_space(6.0);
            if crate::ui::command(ui, crate::ui::label(icon::FOLDER_OPEN, crate::os::SHOW_IN)).clicked() {
                crate::os::reveal(&safe.copy);
            }
        });
        // Another project opened meanwhile (a double-click in the Finder): that's an answer too.
        if answer.is_none() && self.state.project_path.is_some() {
            answer = Some(Answer::Main);
        }
        let Some(answer) = answer else { return };
        let Some(safe) = self.safe_start.take() else { return };
        crate::recovery::safe_start::answered();
        let copy = safe.copy.to_string_lossy().into_owned();
        self.state.recent.retain(|p| *p != copy);
        self.state.recent.insert(0, copy);
        let snapshot = if answer == Answer::Other { safe.snapshot() } else { None };
        log::info!("the show that was left out: {}", if snapshot.is_some() { "opened again" } else { "started without it" });
        match snapshot {
            Some(mut s) => {
                if let Some(comp) = s.comp.take() {
                    self.state.load_composition(std::sync::Arc::unwrap_or_clone(comp));
                    // (`restore` marks work that wasn't in its file as not saved.)
                    s.comp = Some(self.state.shared_comp());
                }
                let of = s.of.clone().unwrap_or_default();
                (self.state.project_path, self.state.cloud_project) = (of.path, of.cloud);
                self.state.set_led(of.led);
                if let Some(dock) = dock_of(&s) {
                    (self.dock, self.detached) = (dock, s.detached.clone());
                    super::layout::panels_of_ours(&mut self.dock, &mut self.detached);
                }
                self.restore(s);
            }
            None => self.report_last_end(),
        }
    }

    /// Once, a minute after the start: shows of other copies of Phosphor that ended by themselves and didn't come
    /// back are kept as project files (`recovery::copies`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn keep_left_shows(&mut self, now: f64) {
        let due = *self.keep_left_at.get_or_insert(now + 60.0);
        if now < due {
            return;
        }
        self.keep_left_at = Some(f64::INFINITY);
        let kept = crate::recovery::copies::keep_left();
        for (name, file) in &kept {
            log::info!("kept the show of a copy that didn't come back: {name}");
            self.state.add_recent(file);
        }
        if let Some((name, file)) = kept.first() {
            self.state.notice = Some(crate::ui::notice::problem(format!("Another open Phosphor ended by itself with unsaved work in \"{name}\". It's kept in File › Open Recent ({}).", file.display())));
        }
    }

    /// Puts the show back the way it was before an unexpected quit (and says so).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn restore(&mut self, s: crate::recovery::Snapshot) {
        let streaming = s.streaming;
        // Work the last run hadn't saved is still not saved: replacing it asks first. (Not known: taken as not saved.)
        if s.comp.is_some() && s.of.as_ref().is_none_or(|o| o.edited) {
            self.state.mark_unsaved();
        }
        log::info!("brought the show back after an unexpected end ({} layers)", s.comp.as_ref().map_or(0, |c| c.layers.len()));
        self.resume(s);
        self.recovered = Some(streaming);
        self.report_last_end();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn report_last_end(&mut self) {
        self.report_due = crate::recovery::last_end::looking();
        if self.report_due {
            return;
        }
        let st = &mut self.state;
        // "Send problem reports" on: the crash report goes by itself (once: this runs once per crash).
        // Not before the one-time notice has been answered: it waits for "Keep sharing".
        // An end from outside while it was still drawing: one report a day from a computer, not one each time.
        // Windows shutting down or signing out isn't a crash: never reported.
        let log = crate::recovery::unreported_crash_log();
        if crate::recovery::only_session_ends(&log) || (crate::recovery::only_live_ends(&log) && !crate::recovery::live_end_may_report()) {
            crate::recovery::mark_crash_log_reported();
        } else if st.bug.send_problems && st.bug.notice_seen {
            crate::support::send_crash_report(st);
        } else if st.bug.send_problems {
            st.bug.held_report = true;
        }
    }

    /// Back where it was when it last closed (a normal quit or a crash): outputs open on their screens, movies at
    /// the same place, the session and the audio input on. (The project itself comes back with the settings.)
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn resume(&mut self, s: crate::recovery::Snapshot) {
        let st = &mut self.state;
        st.comp.ensure_outputs();
        st.selected = s.selected.or(st.selected);
        for (layer, t) in &s.video_positions {
            st.core.lock().media.seek(*layer, *t);
        }
        {
            let mut map = st.output.lock().unwrap();
            for w in s.outputs.iter().filter(|w| w.open) {
                let e = map.entry(w.id).or_default();
                e.open = true;
                if let Some(d) = w.display.and_then(|id| st.displays.iter().find(|d| d.id == id)) {
                    e.display = Some(d.id);
                    if w.fullscreen {
                        e.place = Some((d.clone(), 0, 0));
                    }
                }
            }
        }
        if s.session && let Err(e) = st.net.start() {
            st.notice = Some(crate::ui::notice::problem(e));
        }
        if s.audio_open {
            st.audio.open_quietly(s.audio_device.as_deref());
        }
    }

    /// Before each turn of the loop: a graphics chip that can't keep up gets its next frame when it's through with the
    /// ones it has; one that finishes nothing gets no new frames (`Engine::gpu_pace`) and
    /// the interface slows down with it (its windows hand over work too); one that stays stopped means starting again
    /// with the show, before Metal blocks Phosphor for good (report #401). Not while rendering to a file: every frame
    /// of that is needed, however long it takes.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn watch_gpu(&mut self) {
        use phosphor_engine::GpuPace;
        let pace = match self.state.core.lock().engine.as_mut() {
            Some(engine) if self.state.offline.is_none() => engine.gpu_pace(),
            _ => GpuPace::Keeping,
        };
        let threaded = crate::render_thread::stalled::involved(self.render_thread.is_some(), self.render_thread_off.map(|t| t.elapsed()));
        let pace = if threaded && crate::render_thread::stalled::simulated() { GpuPace::Stopped } else { pace };
        // Slow, with frames waiting: this one is left out, the interface goes on (`render`).
        self.gpu_full = pace == GpuPace::Full;
        let behind = matches!(pace, GpuPace::Behind | GpuPace::Stopped);
        if behind != self.gpu_behind {
            self.gpu_behind = behind;
            log::warn!("{}", if behind { "the graphics chip has finished no frame for a moment: drawing waits for it" } else { "the graphics chip goes on: drawing again" });
        }
        if pace == GpuPace::Stopped && !self.bench_session {
            if threaded {
                crate::render_thread::stalled::note();
            }
            self.restart_to_draw_again("the graphics chip stopped finishing work", "its frames stopped coming back");
        }
        if self.gpu_behind {
            // (Windows and Linux: longer. The windows' own pictures pile up at a stuck card there until the driver resets it.)
            std::thread::sleep(std::time::Duration::from_millis(if cfg!(target_os = "macos") { 100 } else { 200 }));
        }
    }

    /// The graphics device was lost (a driver reset) or stopped (`watch_gpu`): the show is written down as it
    /// is and Phosphor ends without quitting, so the watchdog starts it again and it reopens where it was (`restore`). Recordings are finished
    /// first and saves in progress get a few seconds.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn restart_to_draw_again(&mut self, why: &str, detail: &str) {
        self.state.lasers.stop();
        log::error!("{why}: restarting Phosphor to draw again ({detail})");
        let _busy = crate::recovery::busy("restarting to draw again");
        for r in std::iter::once(&mut self.state.stream).chain(self.state.recorders.iter_mut()).filter(|r| r.busy()) {
            r.stop_and_wait();
        }
        self.state.project_saver.finish(std::time::Duration::from_secs(10));
        let snap = self.snapshot();
        self.saver.finish();
        if self.safe_start.is_none()
            && let Ok(json) = serde_json::to_string(&snap)
        {
            crate::recovery::write_now(&json);
        }
        // Lost again within 10 minutes of the last time: start next time through the card's next way in.
        if crate::recovery::recent_device_losses(600) > 0
            && let Some(rs) = &self.state.render_state
        {
            if let Some(next) = crate::gpu_pick::lost_again(&rs.adapter.get_info(), &rs.available_adapters) {
                log::error!("the graphics card was lost twice in 10 minutes: starting next time through {next}");
            }
        }
        crate::recovery::note_restart(why, detail);
        std::process::exit(3);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn snapshot(&mut self) -> crate::recovery::Snapshot {
        let comp = self.state.shared_comp();
        let st = &self.state;
        let outputs = st
            .output
            .lock()
            .unwrap()
            .iter()
            .map(|(id, o)| crate::recovery::OutputWindowState { id: *id, open: o.open, display: o.display, fullscreen: o.fullscreen })
            .collect();
        crate::recovery::Snapshot {
            comp: Some(comp),
            dock: to_text(self.own_panels().0).map(serde_json::Value::String),
            detached: self.own_panels().1.to_vec(),
            outputs,
            session: st.net.running(),
            audio_open: st.audio.is_open_or_clips() && !st.audio.is_network(),
            audio_device: st.audio.current().map(str::to_string),
            streaming: st.stream.running(),
            selected: st.selected,
            video_positions: st.core.lock().media.positions(),
            of: Some(crate::recovery::ProjectOf { path: st.project_path.clone(), cloud: st.cloud_project.clone(), edited: st.edited(), led: st.led() }),
        }
    }

    pub(crate) fn recovered_banner(&mut self, ctx: &egui::Context) {
        let Some(was_streaming) = self.recovered else { return };
        egui::Area::new(egui::Id::new("recovered_banner")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 44.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(crate::theme::good_fill()).show(ui, |ui| {
                crate::ui::toolbar(ui, |ui| {
                    ui.label(egui::RichText::new(format!("{} Recovered after an unexpected quit", icon::LIFEBUOY)).color(theme::accent()).strong());
                    crate::ui::help(ui, "project, layout, outputs, session and audio were restored");
                    if was_streaming && crate::ui::command(ui, format!("{} Resume stream", icon::BROADCAST)).clicked() {
                        let (w, h) = (self.state.comp.width, self.state.comp.height);
                        let now = ui.ctx().input(|i| i.time);
                        if let Err(e) = self.state.stream.start(w, h, now) {
                            self.state.notice = Some(crate::ui::notice::failure(e));
                        }
                        self.recovered = None;
                    }
                    match self.state.bug.sent.lock().unwrap().as_ref() {
                        Some(Ok(())) => {
                            crate::ui::hint(ui, "a crash report was sent");
                        }
                        Some(Err(e)) => {
                            crate::ui::hint(ui, format!("the crash report wasn't sent ({e})"));
                        }
                        None => {}
                    }
                    // Opt-in crash report: the bug window, filled in, with the end of crash.log in its diagnostics.
                    if crate::ui::command(ui, format!("{} Report it", icon::BUG)).on_hover_text("Opens Report a Bug with what happened filled in; nothing is sent until you send it").clicked() {
                        let bug = &mut self.state.bug;
                        bug.open = true;
                        bug.include_diagnostics = true;
                        if bug.text.trim().is_empty() {
                            bug.text = "Phosphor quit unexpectedly. What I was doing just before: ".into();
                        }
                        self.recovered = None;
                    }
                    if crate::ui::small_command(ui, "OK").clicked() {
                        self.recovered = None;
                    }
                });
            });
        });
    }
}
