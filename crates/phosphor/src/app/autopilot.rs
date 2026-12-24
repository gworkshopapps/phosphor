//! Autopilot: layers that play their next / previous / a random clip by themselves, when the clip ends
//! or after a number of beats (rules: `LayerState::autopilot_next`).

use super::*;

/// What autopilot remembers about a layer's current clip.
#[derive(Default)]
pub struct AutoRun {
    clip: Option<u64>,
    /// Collection layers: the file playing.
    file: Option<String>,
    /// Collection layers: the file the collection itself last put on (anything else = you picked something).
    launched: Option<String>,
    started_beats: f64,
    passes: Option<u64>,
}

/// You put something else on this layer (a clip, a file): the collection doesn't own it any more. (While its own next
/// file waits for the beat or the bar, the old one still shows: that isn't taking over.)
fn taken_over(file: Option<&str>, launched: Option<&str>, waiting: bool) -> bool {
    !waiting && launched.is_some() && file != launched
}

impl AutoRun {
    /// Has the movie come to its end since this clip started? None = there's no movie to ask (a picture, or one still
    /// opening). A movie opens a moment after its clip starts, so its count begins when it's first seen; one opened
    /// again (its file moved) begins at nothing again. (Counted from the clip's first frame, "next" waited 16 beats
    /// however short the movie was, and cut a longer one off: 2026-12-23.)
    fn movie_ended(&mut self, passes: Option<u64>) -> Option<bool> {
        let now = passes?;
        let from = self.passes.map_or(now, |p| p.min(now));
        self.passes = Some(from);
        Some(now > from)
    }
}

/// The file a layer is showing, if it's a movie or picture.
fn source_file(layer: &phosphor_engine::LayerState) -> Option<&str> {
    match &layer.source {
        phosphor_engine::SourceSpec::Movie { path, .. } | phosphor_engine::SourceSpec::Image { path, .. } => path.as_deref(),
        _ => None,
    }
}

impl State {
    /// Moves autopilot layers on when their clip is done. Call once per frame.
    pub(crate) fn run_autopilot(&mut self, now: f64) {
        let beats = self.clock.beats(now);
        let mut fire: Vec<(u64, usize, bool)> = Vec::new();
        let mut clear: Vec<u64> = Vec::new();
        self.run_collections(now, beats);
        for layer in self.comp.layers.iter().filter(|l| l.goes_on() != phosphor_engine::Autopilot::Off && l.collection.is_none()) {
            let passes = self.core.lock().media.passes(layer.id, &layer.source);
            let run = self.autopilot.entry(layer.id).or_default();
            if run.clip != layer.active_clip {
                *run = AutoRun { clip: layer.active_clip, file: None, launched: None, started_beats: beats, passes };
            }
            // Only moves on from a clip it (or you) started; an empty layer waits for you.
            if layer.active_clip.is_none() || !layer.enabled {
                continue;
            }
            // The bar moved back under it (AUTO finding beat one): count from here rather than wait those beats out.
            if beats < run.started_beats {
                run.started_beats = beats;
            }
            let played = beats - run.started_beats;
            let ended = run.movie_ended(passes);
            let due = if layer.autopilot != phosphor_engine::Autopilot::Off && layer.autopilot_beats > 0.0 {
                played >= layer.autopilot_beats as f64
            } else if let Some(ended) = ended {
                ended
            } else {
                played >= phosphor_engine::AUTOPILOT_DEFAULT_BEATS as f64
            };
            if !due {
                continue;
            }
            if layer.autopilot == phosphor_engine::Autopilot::Clear {
                clear.push(layer.id);
                continue;
            }
            // A cheap random number is plenty for "pick another clip".
            let pick = ((now * 7919.0).fract() * 0.618_034 + (beats * 0.137).fract()).fract() as f32;
            if let Some(slot) = layer.autopilot_next_but(pick, |c| self.comp.is_skipped(&c.source)) {
                fire.push((layer.id, slot, ended == Some(true) && !layer.ending().0));
            }
            // Wait for the new clip (or, if the same one is picked again, a fresh count).
            *run = AutoRun { clip: layer.active_clip, file: None, launched: None, started_beats: beats, passes: self.core.lock().media.passes(layer.id, &layer.source) };
        }
        for (layer, slot, at_its_end) in fire {
            let before = self.comp.layer(layer).map(|l| l.source.clone());
            self.comp.trigger_clip(layer, slot, now as f32);
            // The next clip shows the same movie (or is the only one): that stands at its end, so it starts again.
            if at_its_end && before.as_ref() == self.comp.layer(layer).map(|l| &l.source) {
                self.restart_movie(layer);
            }
        }
        // Played once: empty the layer (with the launch fade, if Fade is on).
        let secs = if self.comp.launch.fade { self.comp.launch.fade_secs } else { 0.0 };
        for id in clear {
            if let Some(l) = self.comp.layer_mut(id) {
                l.stop(now as f32, secs);
            }
        }
        let live: std::collections::HashSet<u64> = self.comp.layers.iter().map(|l| l.id).collect();
        self.autopilot.retain(|id, _| live.contains(id));
    }

    /// Layers playing a collection: start on its first file, then step through it (next / previous / random) when
    /// the file is done (end of the movie, or the autopilot's beats; pictures after 16 beats). Autopilot off on such
    /// a layer means "next".
    fn run_collections(&mut self, now: f64, beats: f64) {
        use phosphor_engine::{Autopilot, CollectionStep};
        let mut launch: Vec<(u64, usize)> = Vec::new();
        let mut stop: Vec<u64> = Vec::new();
        for layer in self.comp.layers.iter().filter(|l| l.collection.is_some() && l.enabled) {
            let Some(name) = layer.collection.as_deref() else { continue };
            let file = source_file(layer).map(str::to_string);
            let passes = self.core.lock().media.passes(layer.id, &layer.source);
            let run = self.autopilot.entry(layer.id).or_default();
            // (Its next file comes on the beat or the bar: nothing to do until it's there.)
            let waiting = self.pending_triggers.iter().any(|t| matches!(t, Trigger::Source { layer: l, .. } if *l == layer.id));
            if taken_over(file.as_deref(), run.launched.as_deref(), waiting) {
                stop.push(layer.id);
                continue;
            }
            if waiting {
                continue;
            }
            if run.file != file {
                *run = AutoRun { clip: None, file: file.clone(), launched: run.launched.clone(), started_beats: beats, passes };
            }
            let in_it = file.as_deref().is_some_and(|f| self.comp.collection_items(name).iter().any(|&i| self.comp.media_bin[i].path == f));
            let ended = run.movie_ended(passes);
            let due = if !in_it {
                // Not showing one of its files yet (just picked, or the collection changed): start now.
                true
            } else if layer.autopilot_beats > 0.0 {
                beats - run.started_beats >= layer.autopilot_beats as f64
            } else if let Some(ended) = ended {
                ended
            } else {
                beats - run.started_beats >= phosphor_engine::AUTOPILOT_DEFAULT_BEATS as f64
            };
            if !due {
                continue;
            }
            let step = match layer.autopilot {
                Autopilot::Random => CollectionStep::Random,
                Autopilot::Previous => CollectionStep::Previous,
                _ => CollectionStep::Next,
            };
            let pick = ((now * 7919.0).fract() * 0.618_034 + (beats * 0.137).fract()).fract() as f32;
            if let Some(i) = self.comp.collection_next(name, if in_it { file.as_deref() } else { None }, step, pick) {
                launch.push((layer.id, i));
                run.launched = Some(self.comp.media_bin[i].path.clone());
            }
            run.file = None;
            run.started_beats = beats;
            run.passes = None;
        }
        for id in stop {
            if let Some(l) = self.comp.layer_mut(id) {
                l.stop_collection();
            }
            self.autopilot.remove(&id);
            self.notice = Some("You took over that layer: it stopped playing its collection".into());
        }
        for (layer, i) in launch {
            let Some(item) = self.comp.media_bin.get(i).cloned() else { continue };
            let Some(keep) = self.comp.layer_mut(layer).map(|l| {
                l.active_clip = None;
                l.name.clone()
            }) else {
                continue;
            };
            self.launch_source(layer, crate::media::spec_for_path(&item.path), Vec::new(), item.name, now);
            // The layer is the collection's (named after it), not each file's.
            if let Some(l) = self.comp.layer_mut(layer) {
                l.name = keep;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_movies_end_counts_from_when_it_opened() {
        let mut run = AutoRun::default();
        // Still opening: nothing to say.
        assert_eq!(run.movie_ended(None), None);
        assert_eq!(run.movie_ended(Some(0)), Some(false));
        assert_eq!(run.movie_ended(Some(1)), Some(true));
        // One that has been playing already (its clip pressed again): only its next end counts.
        let mut run = AutoRun::default();
        assert_eq!(run.movie_ended(Some(3)), Some(false));
        assert_eq!(run.movie_ended(Some(4)), Some(true));
        // Opened again: from nothing.
        let mut run = AutoRun { passes: Some(5), ..AutoRun::default() };
        assert_eq!(run.movie_ended(Some(0)), Some(false));
        assert_eq!(run.movie_ended(Some(1)), Some(true));
    }
}

#[cfg(test)]
mod keep_tests {
    use super::*;
    #[test]
    fn a_collection_waiting_for_the_bar_isnt_taken_over() {
        assert!(!taken_over(Some("/a.mov"), Some("/b.mov"), true), "its own next file is on its way");
        assert!(taken_over(Some("/x.mov"), Some("/b.mov"), false), "you played something else");
        assert!(!taken_over(Some("/b.mov"), Some("/b.mov"), false));
        assert!(!taken_over(Some("/x.mov"), None, false), "it hasn't started yet");
    }
}
