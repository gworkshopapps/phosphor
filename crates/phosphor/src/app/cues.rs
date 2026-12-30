//! Running the cue list: GO / back / fire, fades (`Composition::step_cue`), follow-on cues, and cues on
//! timecode (Phosphor's show clock or MIDI timecode).

use phosphor_engine::{CueFade, TimecodeSource};

use super::*;

// "My times are in thy hand." Psalm 31:15 (KJV)
/// Phosphor's own show clock for timecoded cues: play, pause, back to zero.
#[derive(Default)]
pub struct ShowClock {
    running: Option<f64>,
    offset: f64,
}

impl ShowClock {
    pub fn time(&self, now: f64) -> f64 {
        self.offset + self.running.map_or(0.0, |start| now - start)
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    pub fn toggle(&mut self, now: f64) {
        match self.running.take() {
            Some(start) => self.offset += now - start,
            None => self.running = Some(now),
        }
    }

    pub fn reset(&mut self, now: f64) {
        self.offset = 0.0;
        if self.running.is_some() {
            self.running = Some(now);
        }
    }
}

impl CueRun {
    /// Another project's cues now: no current cue, fade or calendar from the old one (the idle clock carries on).
    pub fn project_opened(&mut self) {
        *self = CueRun { last_input: self.last_input, ..Default::default() };
    }

    /// The calendar file read again. One that can't be read right now (a share or a cloud folder that's gone for a
    /// moment) leaves the events known so far, and the time looked at so far stays: nothing due meanwhile is missed.
    #[cfg(not(target_arch = "wasm32"))]
    fn calendar_read(&mut self, look: CalendarLook, local: i64) {
        let (path, changed, Some(events)) = look else { return };
        if self.calendar.as_ref().is_none_or(|(p, _, _)| *p != path) {
            self.calendar_prev = local;
        }
        self.calendar = Some((path, changed, events));
    }
}

#[cfg(not(target_arch = "wasm32"))]
type CalendarLook = (String, Option<web_time::SystemTime>, Option<Vec<crate::calendar::Event>>);

/// The cue list while the show runs.
#[derive(Default)]
pub struct CueRun {
    /// The cue last gone to.
    pub current: Option<usize>,
    pub fade: Option<CueFade>,
    /// When the current cue finished fading in (for follow-on cues).
    landed: Option<f64>,
    tc_prev: Option<f32>,
    /// Local time of day when scheduled cues were last checked.
    sched_prev: Option<u32>,
    /// When someone last touched anything (mouse, keys, controllers), and whether the idle cue has gone since.
    pub(crate) last_input: f64,
    idle_done: bool,
    /// The project's opening cue has been gone to (cleared when a project loads).
    pub(crate) opened: bool,
    /// The calendar file's events, which file and when it changed (re-read when it does), and the last local time
    /// checked (local wall-clock seconds).
    #[cfg(not(target_arch = "wasm32"))]
    calendar: Option<(String, Option<web_time::SystemTime>, Vec<crate::calendar::Event>)>,
    /// The look at the calendar file under way (on its own thread: the file can be on a share that's slow to
    /// answer): which file, when it changed, and its events when they were read again.
    #[cfg(not(target_arch = "wasm32"))]
    calendar_look: Option<std::sync::mpsc::Receiver<CalendarLook>>,
    calendar_prev: i64,
    calendar_checked: f64,
    pub clock: ShowClock,
}

impl State {
    // "Let all things be done decently and in order." 1 Corinthians 14:40 (KJV)
    /// Goes to cue `index` (fading as the cue says).
    pub fn go_cue(&mut self, index: usize, now: f64) {
        if let Some(fade) = self.comp.go_to_cue(index, now as f32) {
            self.cue_run.current = Some(index);
            self.cue_run.fade = Some(fade);
            self.cue_run.landed = None;
        }
    }

    /// A step through the cues or songs pressed on screen: when there's nowhere to go, it says why (GO on an empty list
    /// or after the last cue seemed dead, 2026-12-27). Controllers step without a word: no messages over a show.
    pub(crate) fn step_pressed(&mut self, now: f64, step: fn(&mut Self, f64), empty: &str, end: &str) {
        let before = self.cue_run.current;
        step(self, now);
        if self.cue_run.current == before {
            let said = if self.comp.cues.cues.is_empty() { empty } else { end };
            self.notice = Some(said.into());
        }
    }

    /// GO: the next cue (the first one if none has run; from a last cue with Loop on, where it loops to).
    pub fn cue_next(&mut self, now: f64) {
        if let Some(next) = self.comp.cues.go_target(self.cue_run.current) {
            self.go_cue(next, now);
        }
    }

    pub fn cue_back(&mut self, now: f64) {
        if let Some(c) = self.cue_run.current.filter(|c| *c > 0) {
            self.go_cue(c - 1, now);
        }
    }

    /// A random cue, never the one on now.
    pub fn cue_random(&mut self, now: f64) {
        let n = self.comp.cues.cues.len();
        if n == 0 {
            return;
        }
        let mut pick = super::quick::dice().below(n);
        if n > 1 && Some(pick) == self.cue_run.current {
            pick = (pick + 1) % n;
        }
        self.go_cue(pick, now);
    }

    /// The next cue that will fire by itself, and in how many seconds: a "then next" after the current cue, or the
    /// next timecoded cue while the timecode runs.
    pub fn next_cue_in(&self, now: f64) -> Option<(usize, f64)> {
        let follow = self.cue_run.current.and_then(|c| {
            let cue = self.comp.cues.cues.get(c)?;
            let target = self.comp.cues.follow_target(c)?;
            // Still fading in: the follow time starts once it lands.
            let left = match (self.cue_run.landed, &self.cue_run.fade) {
                (Some(landed), _) => cue.follow as f64 - (now - landed),
                (None, Some(f)) => (f.secs - (now as f32 - f.start)).max(0.0) as f64 + cue.follow as f64,
                (None, None) => return None,
            };
            Some((target, left.max(0.0)))
        });
        let timed = self.timecode(now).and_then(|tc| {
            self.comp.cues.cues.iter().enumerate().filter_map(|(i, c)| c.at.filter(|a| *a as f64 > tc).map(|a| (i, a as f64 - tc))).min_by(|a, b| a.1.total_cmp(&b.1))
        });
        match (follow, timed) {
            (Some(a), Some(b)) => Some(if a.1 <= b.1 { a } else { b }),
            (a, b) => a.or(b),
        }
    }

    /// The cue list's timecode now (seconds), if it follows one.
    pub fn timecode(&self, now: f64) -> Option<f64> {
        match self.comp.cues.timecode {
            TimecodeSource::Off => None,
            TimecodeSource::ShowClock => Some(self.cue_run.clock.time(now)),
            TimecodeSource::Midi => self.control.mtc.time(now),
            TimecodeSource::Ltc => self.audio.ltc_time(),
        }
    }

    /// Calendar events start the cues with their names (checked once a second; the file re-read when it changes).
    #[cfg(not(target_arch = "wasm32"))]
    fn run_calendar(&mut self, now: f64) {
        let path = self.comp.cues.calendar.clone();
        if path.is_empty() {
            self.cue_run.calendar = None;
            return;
        }
        match self.cue_run.calendar_look.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(look)) => {
                self.cue_run.calendar_look = None;
                self.cue_run.calendar_read(look, crate::calendar::local_now().0);
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => self.cue_run.calendar_look = None,
            _ => {}
        }
        if now - self.cue_run.calendar_checked < 1.0 {
            return;
        }
        self.cue_run.calendar_checked = now;
        let (local, offset) = crate::calendar::local_now();
        // Has the file changed? Asked off the UI thread; read again only when it has.
        if self.cue_run.calendar_look.is_none() {
            let known = self.cue_run.calendar.as_ref().filter(|(p, _, _)| *p == path).map(|(_, m, _)| *m);
            let (tx, rx) = std::sync::mpsc::channel();
            let file = path.clone();
            if std::thread::Builder::new()
                .name("calendar-file".into())
                .spawn(move || {
                    let changed = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                    let events = (known != Some(changed)).then(|| crate::calendar::read(std::path::Path::new(&file), offset).ok()).flatten();
                    let _ = tx.send((file, changed, events));
                })
                .is_ok()
            {
                self.cue_run.calendar_look = Some(rx);
            }
        }
        if self.cue_run.calendar.as_ref().is_none_or(|(p, _, _)| *p != path) {
            return;
        }
        let prev = self.cue_run.calendar_prev;
        // (Put back a little by time sync: looked at again from where it was, so nothing starts twice.)
        if (1..=120).contains(&(prev - local)) {
            return;
        }
        self.cue_run.calendar_prev = local;
        // A jump (the Mac slept, the clock was set): nothing fires for the time in between.
        if local < prev || local - prev > 120 {
            return;
        }
        let due: Vec<String> = self.cue_run.calendar.as_ref().map_or(Vec::new(), |(_, _, ev)| ev.iter().filter(|e| e.starts_between(prev, local)).map(|e| e.title.to_lowercase()).collect());
        for title in due {
            if let Some(i) = self.comp.cues.cues.iter().position(|c| c.name.trim().to_lowercase() == title) {
                self.go_cue(i, now);
            }
        }
    }

    /// Live text layers (clock, countdown, stopwatch): their words follow the time. Every frame; a layer only
    /// redraws when its words change (once a second).
    pub(crate) fn run_live_text(&mut self, now: f64) {
        use phosphor_engine::LiveText;
        let (tod, _) = crate::clock::local_time();
        let (utc, _) = crate::clock::utc_time();
        let (code, read) = (&self.comp.seen_code, &self.comp.seen_text);
        let aspect = self.comp.width as f32 / self.comp.height.max(1) as f32;
        for l in &mut self.comp.layers {
            if let phosphor_engine::SourceSpec::Text(style) = &mut l.source {
                let words = match style.live {
                    LiveText::Code => Some(code.clone()).filter(|c| !c.is_empty()),
                    LiveText::Read => Some(read.clone()).filter(|c| !c.is_empty()),
                    LiveText::ClockAt(offset) => Some(LiveText::clock_at(utc, offset)),
                    // One headline after another, each for `secs`.
                    #[cfg(not(target_arch = "wasm32"))]
                    LiveText::Headlines(secs) if !style.live_source.is_empty() => {
                        let titles = self.feeds.headlines(&style.live_source, now);
                        let i = ((now - style.live_start).max(0.0) / secs.max(1) as f64) as usize;
                        // Letters are about half as wide as they're tall: as many as fit across, with a margin.
                        let fit = (aspect / (style.size.max(0.01) * 0.55) * 0.9) as usize;
                        titles.get(i % titles.len().max(1)).map(|t| wrap_words(t, fit))
                    }
                    // A number's words from its template (a Designer Text box fed by a Number).
                    LiveText::Number(mid) => {
                        let value = self.mod_inputs.shared.iter().find(|(id, _)| *id == mid).map_or(0.0, |x| x.1);
                        let live = self.comp.modulators.iter().find(|m| m.id == mid).map(|m| m.live.clone()).unwrap_or_default();
                        let words = phosphor_engine::fill_template(&style.live_source, value, &live);
                        // A long one (a headline from a Web list) wraps like the headlines do; lines typed stay.
                        let fit = (aspect / (style.size.max(0.01) * 0.55) * 0.9) as usize;
                        Some(if !words.contains('\n') && words.chars().count() > fit.max(8) { wrap_words(&words, fit) } else { words })
                    }
                    live => live.words(tod, now - style.live_start),
                };
                if let Some(words) = words
                    && style.text != words
                {
                    style.text = words;
                }
            }
        }
    }

    /// Before the panels are drawn: the selected layer and clip as they are. Only what changes while they're drawn is
    /// an edit by hand; cues, pads, the timeline and controllers move the layer they're meant for and no other.
    pub(crate) fn begin_multi_edit(&mut self) {
        self.also_selected.retain(|id| self.comp.layers.iter().any(|l| l.id == *id));
        self.multi_selection = (self.selected, self.also_selected.clone());
        self.multi_before = self.selected.filter(|_| !self.also_selected.is_empty()).and_then(|id| self.comp.layer(id)).cloned();
        self.clip_before = self.selected_clip.filter(|_| !self.also_clips.is_empty()).and_then(|(l, c)| self.comp.layer(l)?.clips.get(c)).cloned();
    }

    /// After the panels: several layers selected, and whatever was changed on the selected one goes to the others too.
    pub(crate) fn run_multi_edit(&mut self) {
        // Another layer picked without Shift, in any panel: just that one (Shift-click leaves `selected` as it is).
        if self.selected != self.multi_selection.0 && self.also_selected == self.multi_selection.1 {
            self.also_selected.clear();
        }
        self.run_clip_multi_edit();
        let Some(before) = self.multi_before.take().filter(|b| self.selected == Some(b.id) && !self.also_selected.is_empty()) else { return };
        if self.comp.layer(before.id).is_some_and(|now| *now != before) {
            let to = self.also_selected.clone();
            self.comp.copy_layer_changes(&before, &to);
        }
    }

    /// Several clips selected: what changed in how the selected clip plays goes to the others too.
    fn run_clip_multi_edit(&mut self) {
        let (Some(from), Some(before)) = (self.selected_clip.filter(|_| !self.also_clips.is_empty()), self.clip_before.take()) else { return };
        if self.comp.layer(from.0).and_then(|l| l.clips.get(from.1)).is_some_and(|now| now.id == before.id && *now != before) {
            let to = self.also_clips.clone();
            self.comp.copy_clip_changes(&before, from, &to);
        }
    }

    /// Someone touched something (the idle cue waits again).
    pub(crate) fn touched(&mut self, now: f64) {
        self.cue_run.last_input = now;
        self.cue_run.idle_done = false;
    }

    /// Fades, follow-on cues and timecode. Call once per frame.
    pub(crate) fn run_cues(&mut self, now: f64) {
        // The opening cue, once per project.
        if !self.cue_run.opened {
            self.cue_run.opened = true;
            self.cue_run.last_input = now;
            if let Some(i) = self.comp.cues.open_cue_index() {
                self.go_cue(i, now);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.run_calendar(now);
        // The idle cue, once each time things go quiet.
        if !self.cue_run.idle_done
            && let Some(i) = self.comp.cues.idle_cue_index(now - self.cue_run.last_input)
        {
            self.cue_run.idle_done = true;
            self.go_cue(i, now);
        }
        self.audio.set_ltc(self.comp.cues.timecode == TimecodeSource::Ltc);
        if let Some(fade) = self.cue_run.fade.take() {
            self.comp.step_cue(&fade, now as f32);
            if fade.done(now as f32) {
                self.cue_run.landed = Some(now);
            } else {
                self.cue_run.fade = Some(fade);
            }
        }
        if let (Some(cur), Some(landed)) = (self.cue_run.current, self.cue_run.landed)
            && let Some(cue) = self.comp.cues.cues.get(cur)
            && cue.follow > 0.0
            && now - landed >= cue.follow as f64
        {
            self.cue_run.landed = None;
            if let Some(target) = self.comp.cues.follow_target(cur) {
                self.go_cue(target, now);
            }
        }
        // Daily schedules (installations), checked against the wall clock.
        if self.comp.cues.cues.iter().any(|c| c.daily.is_some()) {
            let (secs, weekday) = crate::clock::local_time();
            if let Some(prev) = self.cue_run.sched_prev
                && prev != secs
                && let Some(i) = self.comp.scheduled_cue(prev, secs, weekday)
            {
                self.go_cue(i, now);
            }
            self.cue_run.sched_prev = Some(self.cue_run.sched_prev.map_or(secs, |prev| phosphor_engine::schedule_from(prev, secs)));
        } else {
            // (A schedule switched on later looks from then on, not back over the time there was none.)
            self.cue_run.sched_prev = None;
        }
        match self.timecode(now).map(|t| t as f32) {
            Some(tc) => {
                let prev = self.cue_run.tc_prev.unwrap_or(tc - 1e-3);
                if let Some(i) = self.comp.timecoded_cue(prev, tc, self.cue_run.current) {
                    self.go_cue(i, now);
                }
                self.cue_run.tc_prev = Some(tc);
            }
            // (Kept: a timecode that starts again somewhere else catches up with the cue that should be on there.)
            None => {}
        }
    }
}

/// "01:02:03.4" for timecodes.
pub fn format_tc(secs: f64) -> String {
    let s = secs.max(0.0);
    format!("{:02}:{:02}:{:04.1}", (s / 3600.0) as u32, ((s / 60.0) as u32) % 60, s % 60.0)
}

/// `text` cut into lines of at most `width` characters at spaces (a longer word gets a line of its own).
pub(crate) fn wrap_words(text: &str, width: usize) -> String {
    let width = width.max(8);
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod run_tests {
    #[test]
    fn a_new_project_starts_with_no_current_cue() {
        let mut run = super::CueRun { current: Some(3), last_input: 12.5, ..Default::default() };
        run.project_opened();
        assert_eq!(run.current, None);
        assert!(run.fade.is_none());
        assert_eq!(run.last_input, 12.5, "the idle clock carries on, or the idle cue would fire at once");
    }

    #[test]
    fn a_calendar_file_gone_for_a_moment_keeps_its_events() {
        let events = |title: &str| Some(crate::calendar::parse(&format!("BEGIN:VEVENT\nDTSTART:20261231T235900\nSUMMARY:{title}\nEND:VEVENT"), 0));
        let mut run = super::CueRun::default();
        run.calendar_read(("show.ics".into(), Some(web_time::UNIX_EPOCH), events("Midnight")), 100);
        assert_eq!(run.calendar_prev, 100);
        run.calendar_read(("show.ics".into(), None, None), 105);
        let title = |run: &super::CueRun| run.calendar.as_ref().unwrap().2[0].title.clone();
        assert_eq!((title(&run).as_str(), run.calendar_prev), ("Midnight", 100), "the file couldn't be read");
        run.calendar_read(("show.ics".into(), Some(web_time::SystemTime::now()), events("New")), 106);
        assert_eq!((title(&run).as_str(), run.calendar_prev), ("New", 100), "changed: nothing due meanwhile is skipped");
        run.calendar_read(("other.ics".into(), None, events("Other")), 200);
        assert_eq!(run.calendar_prev, 200, "another calendar starts from now");
    }
}

#[cfg(test)]
mod wrap_tests {
    #[test]
    fn long_text_wraps_at_spaces() {
        assert_eq!(super::wrap_words("one two three four", 9), "one two\nthree\nfour");
        assert_eq!(super::wrap_words("short", 40), "short");
        assert_eq!(super::wrap_words("a verylongwordindeed b", 8), "a\nverylongwordindeed\nb");
    }
}
