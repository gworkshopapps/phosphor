//! How clips play (Resolume-style): trigger modes (normal, toggle, flash, piano) and autopilot
//! (next / previous / random clip when one ends or after N beats). Pure rules; the app calls them.

use serde::{Deserialize, Serialize};

use super::*;

/// What pressing a clip does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TriggerMode {
    /// Press = play it.
    #[default]
    Normal,
    /// Press again = stop the layer.
    Toggle,
    /// Plays while held, then goes back to what was playing before.
    Flash,
    /// Plays while held, then stops the layer.
    Piano,
    /// Every press plays it from the start, also while it's playing (a drum pad; question 2026-12-09).
    Retrigger,
}

impl TriggerMode {
    pub const ALL: [TriggerMode; 5] = [TriggerMode::Normal, TriggerMode::Toggle, TriggerMode::Flash, TriggerMode::Piano, TriggerMode::Retrigger];

    pub fn name(self) -> &'static str {
        match self {
            TriggerMode::Normal => "Normal",
            TriggerMode::Toggle => "Toggle",
            TriggerMode::Flash => "Flash (while held, then back)",
            TriggerMode::Piano => "Piano (while held, then stop)",
            TriggerMode::Retrigger => "Retrigger (each press from the start)",
        }
    }
}

/// What a movie clip does when it ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipEnd {
    /// Whatever the layer's Loop and Black at end say (the default, and every older save).
    #[default]
    Layer,
    Loop,
    /// Plays once and holds its last picture.
    Hold,
    /// Plays once, then shows nothing.
    Black,
    /// Plays once, then the next clip in the row.
    Next,
}

impl ClipEnd {
    pub const ALL: [ClipEnd; 5] = [ClipEnd::Layer, ClipEnd::Loop, ClipEnd::Hold, ClipEnd::Black, ClipEnd::Next];

    pub fn name(self) -> &'static str {
        match self {
            ClipEnd::Layer => "As the layer",
            ClipEnd::Loop => "Loop",
            ClipEnd::Hold => "Stay on the last picture",
            ClipEnd::Black => "Go black",
            ClipEnd::Next => "Play the next clip",
        }
    }

    pub fn is_layer(&self) -> bool {
        *self == ClipEnd::Layer
    }

    /// A Loop switch and a Black at end switch in one.
    pub fn of(looping: bool, black: bool) -> Self {
        if looping { ClipEnd::Loop } else if black { ClipEnd::Black } else { ClipEnd::Hold }
    }
}

/// Where a layer's clips play: on the layer itself, or shared out over its neighbors (the layers in the same
/// group and comp), like voices on a synth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceMode {
    #[default]
    Own,
    /// Each clip on the next layer in turn.
    NextLayer,
    /// On the first layer with nothing playing (else the next in turn).
    NextFree,
}

impl VoiceMode {
    pub const ALL: [VoiceMode; 3] = [VoiceMode::Own, VoiceMode::NextLayer, VoiceMode::NextFree];

    pub fn name(self) -> &'static str {
        match self {
            VoiceMode::Own => "This layer",
            VoiceMode::NextLayer => "Next layer each time",
            VoiceMode::NextFree => "Next free layer",
        }
    }
}

/// What a layer plays next by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Autopilot {
    #[default]
    Off,
    Next,
    Previous,
    Random,
    /// Play once, then empty the layer (VDMX's "eject when done").
    Clear,
}

impl Autopilot {
    pub const ALL: [Autopilot; 5] = [Autopilot::Off, Autopilot::Next, Autopilot::Previous, Autopilot::Random, Autopilot::Clear];

    pub fn name(self) -> &'static str {
        match self {
            Autopilot::Off => "Off",
            Autopilot::Next => "Next clip",
            Autopilot::Previous => "Previous clip",
            Autopilot::Random => "Random clip",
            Autopilot::Clear => "Clear the layer",
        }
    }
}

/// Clips without an end (stills, generators, live) move on after this many beats when autopilot waits for the end.
pub const AUTOPILOT_DEFAULT_BEATS: f32 = 16.0;

impl Clip {
    fn keep_settings(&mut self, now: ClipSettings) {
        if self.own.as_ref() != Some(&now) {
            self.own = Some(now);
        }
    }
}

impl ClipSettings {
    /// Whatever differs between `was` and `now`, taken over; the rest stays.
    pub fn take_changes(&mut self, was: &ClipSettings, now: &ClipSettings) {
        macro_rules! take {
            ($($f:ident),*) => { $(if was.$f != now.$f { self.$f.clone_from(&now.$f); })* };
        }
        take!(rate, direction, loop_in, loop_out, loop_beats, sync_beats, effects, with_effects);
    }
}

impl Composition {
    /// What `layer` shows now (source, values, motion, the clip effects on it) as a new clip in `slot`, which is the
    /// one playing then. Nothing of a clip that was in the slot stays (its mute, picture, ending). False = no source.
    pub fn store_current_as_clip(&mut self, layer: u64, slot: usize) -> bool {
        let id = self.new_id();
        let Some(l) = self.layer(layer).filter(|l| l.source != SourceSpec::None) else { return false };
        let k = Clip { id, name: l.name.clone(), source: l.source.clone(), generator_values: l.generator_values.clone(), mods: l.generator_mods.clone(), effects: l.clip_effects.clone(), ..Default::default() };
        let effects = self.adopt_effects(k.effects.clone());
        let Some(l) = self.layer_mut(layer) else { return false };
        *l.clip_slot_mut(slot) = Clip { effects: effects.clone(), ..k };
        l.active_clip = Some(id);
        l.clip_effects = effects;
        l.clip_effects_from = EffectsOwner::Clip(id);
        true
    }

    /// The clip playing on `layer`, whichever layer's row it's in (Plays on: Next layer / Next free layer).
    pub fn clip_on<'a>(&'a self, layer: &'a LayerState) -> Option<&'a Clip> {
        let id = layer.playing_clip()?;
        layer.clips.iter().chain(self.layers.iter().flat_map(|l| &l.clips)).find(|k| k.id == id)
    }

    /// Each frame, for clips playing on another layer than their row's: changes made while one plays are saved into
    /// it, and what it does at its end counts there too. ("Play the next clip" needs the row: not there.)
    pub(crate) fn keep_guest_clips(&mut self) {
        for i in 0..self.layers.len() {
            let id = self.layers[i].active_clip.filter(|id| self.layers[i].clips.iter().all(|k| k.id != *id));
            let home = id.and_then(|id| self.layers.iter().enumerate().find_map(|(li, l)| l.clips.iter().position(|k| k.id == id).map(|s| (li, s))));
            let set = std::mem::take(&mut self.layers[i].guest_end_set);
            let Some((li, slot)) = home else {
                self.layers[i].guest_end = ClipEnd::Layer;
                continue;
            };
            if set {
                self.layers[li].clips[slot].at_end = self.layers[i].guest_end;
            }
            let k = &self.layers[li].clips[slot];
            let (end, keeps) = (k.at_end, k.own.as_ref().map(|o| o.with_effects));
            self.layers[i].guest_end = if end == ClipEnd::Next { ClipEnd::Layer } else { end };
            if let Some(with_effects) = keeps {
                let now = self.layers[i].clip_settings_with(with_effects);
                self.layers[li].clips[slot].keep_settings(now);
            }
        }
    }
}

impl LayerState {
    /// The layer's playback settings, as a clip keeps them (a clip's effects are its own chain, `Clip::effects`).
    pub fn clip_settings(&self) -> ClipSettings {
        self.clip_settings_with(false)
    }

    /// The layer's settings to save into a clip; without effects when `with_effects` is false.
    pub fn clip_settings_with(&self, with_effects: bool) -> ClipSettings {
        ClipSettings {
            rate: self.rate,
            direction: self.direction,
            loop_in: self.loop_in,
            loop_out: self.loop_out,
            loop_beats: self.loop_beats,
            sync_beats: self.sync_beats,
            effects: if with_effects { self.effects.clone() } else { Vec::new() },
            with_effects,
        }
    }

    pub fn apply_clip_settings(&mut self, s: &ClipSettings) {
        self.rate = s.rate;
        self.direction = s.direction;
        self.loop_in = s.loop_in;
        self.loop_out = s.loop_out;
        self.loop_beats = s.loop_beats;
        self.sync_beats = s.sync_beats;
        if s.with_effects {
            self.effects = s.effects.clone();
        }
    }

    /// How many of this layer's clips put their own effects back on the layer when they play.
    pub fn clips_with_effects(&self) -> usize {
        self.clips.iter().filter(|k| !k.is_empty() && k.own.as_ref().is_some_and(|o| o.with_effects)).count()
    }

    /// This layer's clips stop bringing effects back (they keep their speed and loop). Returns how many changed.
    pub fn clips_forget_effects(&mut self) -> usize {
        let mut n = 0;
        for o in self.clips.iter_mut().filter_map(|k| k.own.as_mut()).filter(|o| o.with_effects) {
            o.with_effects = false;
            o.effects.clear();
            n += 1;
        }
        n
    }

    /// The clip playing now, when it's one of this layer's own row.
    fn own_playing_clip(&self) -> Option<&Clip> {
        self.playing_clip().and_then(|id| self.clips.iter().find(|k| k.id == id))
    }

    /// What the movie clip playing now does at its end, by its own choice (`Layer` = it has none).
    pub fn clip_end(&self) -> ClipEnd {
        if !matches!(self.source, SourceSpec::Movie { .. }) {
            return ClipEnd::Layer;
        }
        self.own_playing_clip().map_or(self.guest_end, |k| k.at_end)
    }

    /// Does the movie playing now loop, and if not, does it go black at its end: (loop, black). The clip's own
    /// choice first, else the layer's switches.
    pub fn ending(&self) -> (bool, bool) {
        match self.clip_end() {
            ClipEnd::Layer => (self.looping, self.black_at_end),
            ClipEnd::Loop => (true, false),
            ClipEnd::Hold | ClipEnd::Next => (false, false),
            ClipEnd::Black => (false, true),
        }
    }

    /// The Loop / Black at end switches were used while this layer plays: a clip with its own "At the end" takes it,
    /// else the layer does. (Not every clip with its own settings: Auto-match gives those to each movie dropped in,
    /// and the layer's Loop switch must go on counting for all of them.)
    pub fn set_ending(&mut self, looping: bool, black: bool) {
        let id = self.playing_clip();
        if let Some(k) = self.clips.iter_mut().find(|k| Some(k.id) == id && !k.at_end.is_layer()) {
            k.at_end = ClipEnd::of(looping, black);
        } else if !self.guest_end.is_layer() && self.own_playing_clip().is_none() {
            // A clip from another layer's row: `keep_guest_clips` writes it there.
            self.guest_end = ClipEnd::of(looping, black);
            self.guest_end_set = true;
        } else {
            (self.looping, self.black_at_end) = (looping, black);
        }
    }

    /// How this layer goes on by itself: its autopilot, or the playing clip's "Play the next clip".
    pub fn goes_on(&self) -> Autopilot {
        if self.autopilot == Autopilot::Off && self.clip_end() == ClipEnd::Next { Autopilot::Next } else { self.autopilot }
    }

    /// While a clip with its own settings plays, changes made on the layer are saved into the clip.
    pub fn keep_clip_settings(&mut self) {
        let Some(slot) = self.active_slot() else { return };
        let Some(with_effects) = self.clips[slot].own.as_ref().map(|o| o.with_effects) else { return };
        let now = self.clip_settings_with(with_effects);
        self.clips[slot].keep_settings(now);
    }

    /// The slot of the clip on the layer now.
    pub fn active_slot(&self) -> Option<usize> {
        let id = self.active_clip?;
        self.clips.iter().position(|c| c.id == id && !c.is_empty())
    }

    /// A clip button went down (mouse, key, pad). Returns true if something changed.
    pub fn press_clip(&mut self, slot: usize, now: f32, secs: f32) -> bool {
        let Some(clip) = self.clips.get(slot).filter(|c| !c.is_empty()) else { return false };
        let is_active = self.active_clip == Some(clip.id);
        match clip.trigger {
            TriggerMode::Toggle if is_active => {
                self.stop(now, secs);
                true
            }
            // A second flash while one is held: what was on before the first comes back at the end, not the first flash.
            TriggerMode::Flash if !is_active && self.flash_return.is_some() && self.active_slot().is_some_and(|s| self.clips[s].trigger == TriggerMode::Flash) => {
                // (The first one may have left the opacity alone: this one gives back what it changes.)
                let opacity = clip.opacity.map(|_| self.opacity);
                if let Some(back) = &mut self.flash_return {
                    back.opacity = back.opacity.or(opacity);
                }
                self.trigger_clip(slot, now, secs)
            }
            TriggerMode::Flash if !is_active => {
                self.flash_return = Some(Box::new(Clip {
                    id: self.active_clip.unwrap_or(0),
                    name: self.name.clone(),
                    source: self.source.clone(),
                    generator_values: self.generator_values.clone(),
                    mods: self.generator_mods.clone(),
                    trigger: TriggerMode::Normal,
                    // Speed, loop and effects come back too when the flash ends (its clip's effects come with its id).
                    own: Some(self.clip_settings_with(true)),
                    muted: false,
                    at_end: ClipEnd::Layer,
                    // (A flashing clip that sets the opacity gives the old one back when it's let go.)
                    opacity: clip.opacity.map(|_| self.opacity),
                    thumb: String::new(),
                    effects: Vec::new(),
                    dials: Vec::new(),
                }));
                self.trigger_clip(slot, now, secs)
            }
            _ => self.trigger_clip(slot, now, secs),
        }
    }

    /// A clip button came up: flash clips go back to what played before, piano clips stop.
    pub fn release_clip(&mut self, slot: usize, now: f32, secs: f32) {
        let Some(clip) = self.clips.get(slot).filter(|c| !c.is_empty()) else { return };
        if self.active_clip != Some(clip.id) {
            return;
        }
        match clip.trigger {
            TriggerMode::Flash => match self.flash_return.take() {
                Some(back) if !back.is_empty() => {
                    self.start_transition(now, secs);
                    if let Some(own) = &back.own {
                        self.apply_clip_settings(own);
                    }
                    if let Some(o) = back.opacity {
                        self.opacity = o;
                    }
                    self.source = back.source;
                    self.generator_values = back.generator_values;
                    self.generator_mods = back.mods;
                    self.active_clip = (back.id != 0).then_some(back.id);
                    self.playing = true;
                }
                _ => self.stop(now, secs),
            },
            TriggerMode::Piano => self.stop(now, secs),
            _ => {}
        }
    }

    /// Empties the layer (fading out over `secs`).
    pub fn stop(&mut self, now: f32, secs: f32) {
        self.start_transition(now, secs);
        self.source = SourceSpec::None;
        self.generator_values.clear();
        self.generator_mods.clear();
        self.active_clip = None;
    }

    /// The slot autopilot plays after the current one (`pick` in 0..1 chooses the random one), or None.
    pub fn autopilot_next(&self, pick: f32) -> Option<usize> {
        self.autopilot_next_but(pick, |_| false)
    }

    /// `autopilot_next` passing by the clips `skip` says (files marked Skip in Media).
    pub fn autopilot_next_but(&self, pick: f32, skip: impl Fn(&Clip) -> bool) -> Option<usize> {
        let filled: Vec<usize> = self.clips.iter().enumerate().filter(|(_, c)| !c.is_empty() && !skip(c)).map(|(i, _)| i).collect();
        if filled.is_empty() {
            return None;
        }
        let at = self.active_slot().and_then(|s| filled.iter().position(|f| *f == s));
        let n = filled.len();
        let i = match (self.goes_on(), at) {
            (Autopilot::Off | Autopilot::Clear, _) => return None,
            (Autopilot::Next, Some(a)) => (a + 1) % n,
            (Autopilot::Previous, Some(a)) => (a + n - 1) % n,
            (Autopilot::Next | Autopilot::Previous, None) => 0,
            (Autopilot::Random, Some(a)) if n > 1 => {
                // Any clip but this one.
                let r = ((pick.clamp(0.0, 0.999) * (n - 1) as f32) as usize).min(n - 2);
                if r >= a { r + 1 } else { r }
            }
            (Autopilot::Random, _) => ((pick.clamp(0.0, 0.999) * n as f32) as usize).min(n - 1),
        };
        Some(filled[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer_with(n: usize) -> LayerState {
        let mut l = LayerState::default();
        for i in 0..n {
            let c = l.clip_slot_mut(i * 2); // gaps between clips are skipped
            c.id = 100 + i as u64;
            c.source = SourceSpec::Generator(format!("g{i}"));
        }
        l
    }

    #[test]
    fn autopilot_walks_filled_slots_and_random_never_repeats() {
        let mut l = layer_with(3);
        l.autopilot = Autopilot::Next;
        assert_eq!(l.autopilot_next(0.0), Some(0));
        l.trigger_clip(4, 0.0, 0.0);
        assert_eq!(l.autopilot_next(0.0), Some(0));
        l.autopilot = Autopilot::Previous;
        assert_eq!(l.autopilot_next(0.0), Some(2));
        l.autopilot = Autopilot::Random;
        for k in 0..10 {
            assert_ne!(l.autopilot_next(k as f32 / 10.0), Some(4));
        }        // Clear: nothing plays next; stopping empties the layer.
        l.autopilot = Autopilot::Clear;
        assert_eq!(l.autopilot_next(0.5), None);
        l.stop(1.0, 0.0);
        assert!(l.active_slot().is_none() && matches!(l.source, SourceSpec::None));
    }

    /// A Retrigger clip pressed again keeps playing (the app puts its movie back at the start point).
    #[test]
    fn retrigger_keeps_playing_and_starts_at_the_in_point() {
        let mut l = layer_with(2);
        l.clips[2].trigger = TriggerMode::Retrigger;
        l.press_clip(2, 0.0, 0.0);
        l.press_clip(2, 1.0, 0.0);
        assert_eq!(l.active_slot(), Some(2));
        assert!(l.playing);
        l.loop_in = 0.25;
        assert!((l.start_point(8.0, 120.0) - 2.0).abs() < 1e-9);
        l.direction = crate::PlayDirection::Reverse;
        assert!((l.start_point(8.0, 120.0) - 7.95).abs() < 1e-9);
    }

    #[test]
    fn toggle_flash_and_piano() {
        let mut l = layer_with(2);
        l.trigger_clip(0, 0.0, 0.0);
        l.clips[2].trigger = TriggerMode::Flash;
        l.press_clip(2, 1.0, 0.0);
        assert_eq!(l.active_slot(), Some(2));
        l.release_clip(2, 2.0, 0.0);
        assert_eq!(l.active_slot(), Some(0), "flash goes back");
        l.clips[0].trigger = TriggerMode::Toggle;
        l.press_clip(0, 3.0, 0.0);
        assert_eq!(l.source, SourceSpec::None, "toggle stops");
        l.clips[2].trigger = TriggerMode::Piano;
        l.press_clip(2, 4.0, 0.0);
        l.release_clip(2, 5.0, 0.0);
        assert_eq!(l.source, SourceSpec::None, "piano stops on release");
    }

    /// Two clips on one layer, one looping and one playing once (question #435); the layer's switch stays its own.
    #[test]
    fn each_clip_can_have_its_own_end() {
        let movie = |n: &str| SourceSpec::Movie { name: n.into(), path: Some(format!("/m/{n}.mov")) };
        let mut l = layer_with(3);
        for (slot, n) in [(0, "a"), (2, "b"), (4, "c")] {
            l.clips[slot].source = movie(n);
        }
        l.trigger_clip(0, 0.0, 0.0);
        assert_eq!(l.ending(), (true, false), "as the layer: it loops");
        l.set_ending(false, true);
        assert_eq!((l.ending(), l.looping, l.clips[0].at_end), ((false, true), false, ClipEnd::Layer), "an ordinary clip: the layer's switch");
        l.set_ending(true, false);
        // Auto-match gave it a speed of its own: the layer's switch still counts for it, as before 0.5.85.
        l.clips[0].own = Some(l.clip_settings());
        l.set_ending(false, false);
        assert_eq!((l.looping, l.clips[0].at_end), (false, ClipEnd::Layer));
        l.set_ending(true, false);
        l.clips[0].at_end = ClipEnd::Hold;
        l.clips[2].at_end = ClipEnd::Loop;
        assert_eq!(l.ending(), (false, false));
        l.trigger_clip(2, 1.0, 0.0);
        assert_eq!(l.ending(), (true, false));
        // The switch while a clip with its own choice plays changes that clip only.
        l.set_ending(false, true);
        assert_eq!((l.clips[2].at_end, l.clips[0].at_end, l.looping), (ClipEnd::Black, ClipEnd::Hold, true));
        // A clip without one is never left with the last clip's.
        l.trigger_clip(4, 2.0, 0.0);
        assert_eq!(l.ending(), (true, false));
        // Next: goes on by itself, only while that clip plays.
        assert_eq!((l.goes_on(), l.autopilot_next(0.0)), (Autopilot::Off, None));
        l.clips[4].at_end = ClipEnd::Next;
        assert_eq!((l.goes_on(), l.autopilot_next(0.0)), (Autopilot::Next, Some(0)));
        // Saved with the clip; a clip without a choice is saved as before.
        let text = serde_json::to_string(&l.clips[0]).unwrap();
        assert_eq!(serde_json::from_str::<Clip>(&text).unwrap().at_end, ClipEnd::Hold);
        assert!(!serde_json::to_string(&Clip::default()).unwrap().contains("at_end"));
        // A picture or generator has no end.
        l.clips[0].source = SourceSpec::Generator("g".into());
        l.trigger_clip(0, 3.0, 0.0);
        assert_eq!(l.clip_end(), ClipEnd::Layer);
    }

    #[test]
    fn a_clip_can_set_the_layers_opacity() {
        let mut l = layer_with(3);
        l.opacity = 0.8;
        // Off by default: playing a clip leaves the opacity alone.
        l.trigger_clip(0, 0.0, 0.0);
        assert_eq!(l.opacity, 0.8);
        l.clips[2].opacity = Some(0.25);
        l.trigger_clip(2, 1.0, 0.0);
        assert_eq!(l.opacity, 0.25);
        // Back to a clip that stores none: it stays where it is.
        l.trigger_clip(0, 2.0, 0.0);
        assert_eq!(l.opacity, 0.25);
        // Out of range is held to 0..1.
        l.clips[4].opacity = Some(3.0);
        l.trigger_clip(4, 3.0, 0.0);
        assert_eq!(l.opacity, 1.0);
        // A flash clip gives the old opacity back with the old clip.
        l.opacity = 0.6;
        l.clips[2].trigger = TriggerMode::Flash;
        l.press_clip(2, 4.0, 0.0);
        assert_eq!(l.opacity, 0.25);
        l.release_clip(2, 5.0, 0.0);
        assert_eq!(l.opacity, 0.6);
    }

    #[test]
    fn older_saves_have_no_clip_opacity_and_a_none_is_not_saved() {
        let old = r#"{"id":5,"name":"x","source":{"Generator":"plasma"},"generator_values":[],"mods":[],"trigger":"Normal","own":null,"muted":false,"thumb":""}"#;
        let c: Clip = serde_json::from_str(old).expect("an older clip opens");
        assert_eq!(c.opacity, None);
        assert!(!serde_json::to_string(&c).unwrap().contains("opacity"), "off = not written");
        let with = Clip { opacity: Some(0.5), ..c };
        let back: Clip = serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.opacity, Some(0.5));
    }

    #[test]
    fn clips_keep_their_own_settings() {
        let mut l = layer_with(2);
        l.clips[0].own = Some(ClipSettings { rate: 2.0, ..l.clip_settings() });
        l.trigger_clip(0, 0.0, 0.0);
        assert_eq!(l.rate, 2.0, "triggering brings the clip's speed");
        l.rate = 3.0;
        l.keep_clip_settings();
        l.trigger_clip(2, 1.0, 0.0);
        assert_eq!(l.rate, 3.0, "a clip without its own settings leaves the layer as is");
        l.rate = 1.0;
        l.trigger_clip(0, 2.0, 0.0);
        assert_eq!(l.rate, 3.0, "the change made while it played was kept");
    }

    #[test]
    fn a_clip_can_leave_the_effects_alone() {
        let kaleido = || crate::EffectState { id: 9, effect: "kaleido".into(), enabled: true, values: Vec::new(), mix: 1.0, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 };
        let mut l = layer_with(2);
        l.effects = vec![kaleido()];
        l.clips[0].own = Some(l.clip_settings_with(true));
        l.clips[2].own = Some(ClipSettings { rate: 2.0, ..l.clip_settings_with(false) });
        assert_eq!(l.clips_with_effects(), 1);
        l.effects.clear();
        l.trigger_clip(2, 0.0, 0.0);
        assert!(l.effects.is_empty() && l.rate == 2.0, "speed comes back, the effect doesn't");
        l.keep_clip_settings();
        assert!(l.clips[2].own.as_ref().is_some_and(|o| !o.with_effects && o.effects.is_empty()), "and isn't saved into it while it plays");
        l.trigger_clip(0, 1.0, 0.0);
        assert_eq!(l.effects.len(), 1, "a clip that brings its effects still does");
        assert_eq!(l.clips_forget_effects(), 1);
        l.effects.clear();
        l.trigger_clip(2, 2.0, 0.0);
        l.trigger_clip(0, 3.0, 0.0);
        assert!(l.effects.is_empty(), "forgotten");
        // Saves from before: a clip's own settings brought its effects.
        let old: ClipSettings = serde_json::from_str(r#"{"rate":1.0,"effects":[]}"#).unwrap();
        assert!(old.with_effects);
    }
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    #[test]
    fn bpm_sync_fits_the_clip_to_beats() {
        let mut l = LayerState { sync_beats: 8.0, ..Default::default() };
        // A 4 s clip over 8 beats at 120 BPM (4 s) plays at normal speed; at 240 BPM twice as fast.
        assert!((l.play_rate(Some(4.0), 120.0) - 1.0).abs() < 1e-4);
        assert!((l.play_rate(Some(4.0), 240.0) - 2.0).abs() < 1e-4);
        l.sync_beats = 0.0;
        l.rate = 0.5;
        assert_eq!(l.play_rate(Some(4.0), 240.0), 0.5);
    }

    /// Two flashes over each other, only the second sets the opacity: letting go gives the old opacity back.
    #[test]
    fn a_second_flash_gives_the_opacity_back() {
        let clip = |id, trigger, opacity| Clip { id, trigger, opacity, source: SourceSpec::Generator("plasma".into()), ..Default::default() };
        let mut l = LayerState { id: 1, opacity: 1.0, clips: vec![clip(10, TriggerMode::Normal, None), clip(11, TriggerMode::Flash, None), clip(12, TriggerMode::Flash, Some(0.3))], ..Default::default() };
        l.press_clip(0, 0.0, 0.0);
        l.press_clip(1, 1.0, 0.0);
        l.press_clip(2, 2.0, 0.0);
        assert_eq!(l.opacity, 0.3);
        l.release_clip(1, 3.0, 0.0);
        l.release_clip(2, 4.0, 0.0);
        assert_eq!((l.active_clip, l.opacity), (Some(10), 1.0));
    }

    /// The Loop switch of a layer playing a clip of another layer's row changes that clip's own ending.
    #[test]
    fn the_loop_switch_reaches_a_clip_from_another_row() {
        let mut c = Composition::default();
        let movie = SourceSpec::Movie { name: "a".into(), path: Some("a.mp4".into()) };
        c.layers.push(LayerState { id: 1, clips: vec![Clip { id: 10, source: movie.clone(), at_end: ClipEnd::Hold, ..Default::default() }], ..Default::default() });
        c.layers.push(LayerState { id: 2, source: movie, active_clip: Some(10), looping: false, ..Default::default() });
        c.keep_guest_clips();
        assert_eq!(c.layers[1].ending(), (false, false));
        c.layers[1].set_ending(true, false);
        c.keep_guest_clips();
        c.keep_guest_clips();
        assert_eq!(c.layers[1].ending(), (true, false), "it stays on");
        assert_eq!((c.layers[0].clips[0].at_end, c.layers[1].looping), (ClipEnd::Loop, false));
    }
}
