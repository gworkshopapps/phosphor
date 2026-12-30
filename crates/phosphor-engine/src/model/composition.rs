//! The whole project (`Composition`) and the media bin.

use serde::{Deserialize, Serialize};

use super::*;
use crate::mapping::Mapping;
use crate::shaders;

/// A file in the media bin. Paths are stored as given; thumbnails are rebuilt on load.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    pub name: String,
    pub path: String,
    /// Watched folder this came from (empty for files added one by one).
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub favorite: bool,
    /// Skipped: it stays in Media (dimmed) but Random, Shuffle, autopilot and collections never play it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip: bool,
    /// Your collections this item belongs to.
    #[serde(default)]
    pub collections: Vec<String>,
    /// How it last played (speed, direction, loop): it comes back with these when you use it again.
    #[serde(default)]
    pub settings: Option<crate::ClipSettings>,
    /// Last played without sound.
    #[serde(default)]
    pub muted: bool,
    /// The file's own effects: they come with it wherever it plays (before the layer's effects).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<EffectState>,
    /// Where it came from and its license, for files brought in from online libraries (the show's Credits list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<Credit>,
    /// How long a movie is (seconds), once looked at (View › Sort by Length asks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f32>,
}

/// Who made a file and how it may be used: shown in the Credits list and copied out for a show's credits.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credit {
    pub title: String,
    /// The maker (empty when the source doesn't say).
    pub author: String,
    /// Short license name ("CC BY 4.0", "Public domain", "CC0").
    pub licence: String,
    pub licence_url: String,
    /// The file's page on the site it came from.
    pub page: String,
    /// The library it came from ("NASA", "Openverse"…).
    pub source: String,
}

impl Credit {
    /// The license allows use in paid work (no "NC" = non-commercial clause).
    pub fn commercial(&self) -> bool {
        licence_commercial(&self.licence)
    }

    /// One line for a credits list: "Title" by Author (License), Source: page.
    pub fn line(&self) -> String {
        let by = if self.author.is_empty() { String::new() } else { format!(" by {}", self.author) };
        let page = if self.page.is_empty() { String::new() } else { format!(": {}", self.page) };
        format!("\"{}\"{by} ({}), {}{page}", self.title, self.licence, self.source)
    }
}

/// A license name allows commercial use: anything without a non-commercial clause.
pub fn licence_commercial(licence: &str) -> bool {
    let l = licence.to_ascii_uppercase().replace(['-', '_'], " ");
    // No license stated: not safe for paid work.
    if l.starts_with("UNKNOWN") {
        return false;
    }
    !l.split_whitespace().any(|w| w == "NC" || w.starts_with("NONCOMMERCIAL")) && !l.contains("NON COMMERCIAL")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Composition {
    pub version: u32,
    /// The Phosphor that saved it ("0.5.81"; `set_app_version`). None: 0.5.80 or older, or never saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_by: Option<String>,
    /// Which look the Phosphor had that saved it: "new", or None for the old one (`LOOK`).
    // (Missing in a file means the old look, not this one's own.)
    #[serde(default = "Option::default", skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    pub width: u32,
    pub height: u32,
    pub master_fade: f32,
    /// Blackout: the whole show (every output, slice and backdrop) fades to black and back, over `blackout_secs`.
    /// Not saved: a show always opens lit. `blackout` = how far it has gone (0 = lit, 1 = black).
    #[serde(skip)]
    pub blackout_on: bool,
    #[serde(skip)]
    pub blackout: f32,
    /// When `step_blackout` last ran (seconds).
    #[serde(skip)]
    pub blackout_clock: f64,
    pub blackout_secs: f32,
    /// Index 0 is the bottom of the stack.
    pub layers: Vec<LayerState>,
    /// Layer groups (members point at them with `LayerState::parent`).
    pub groups: Vec<LayerGroup>,
    /// Comps: canvases of their own, mixed into the master in order. Empty = one ("Main") holding every layer.
    pub comps: Vec<Comp>,
    /// The comp whose layers the Clips / Layers / Mixer panels show (None = the first).
    pub open_comp: Option<u64>,
    pub next_id: u64,
    /// Legacy single-output mapping; moved into `outputs[0]` on load.
    pub mapping: Mapping,
    pub outputs: Vec<OutputConfig>,
    /// The Stage layout's venue picture (where each output sits is on the output: `OutputConfig.stage`).
    pub stage: crate::StageLayout,
    /// Effects applied to the whole mix, after every layer has been blended.
    pub master_effects: Vec<EffectState>,
    /// MASTER's named dials (each drives settings anywhere).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub master_dials: Vec<MacroDial>,
    /// MIDI/OSC bindings.
    pub control_maps: Vec<ControlMap>,
    /// Controls that send their value out (MIDI / OSC) when it changes.
    pub control_sends: Vec<ControlSend>,
    /// Controls that follow other controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follows: Vec<Follow>,
    /// Locked controls and slider snap points.
    pub control_prefs: ControlPrefs,
    /// Video tracking (faces, hands, body) as modulators.
    #[serde(default)]
    pub tracking: Tracking,
    /// Weather, the ISS and earthquakes as modulators.
    #[serde(default)]
    pub live_data: LiveData,
    pub master_fx_bypass: bool,
    pub media_bin: Vec<MediaItem>,
    /// Columns shown in the Clips grid.
    pub clip_columns: usize,
    pub master_fade_mod: Option<Modulation>,
    pub launch: LaunchSettings,
    /// Publish the composition as a Syphon source named "Phosphor" (macOS; costs nothing while nobody receives).
    pub syphon: bool,
    /// Publish the composition as the Spout sender "Phosphor" (Windows). Separate from `syphon` and off by
    /// default: Spout can't tell whether anyone receives, so it copies every frame while on.
    pub spout: bool,
    /// Send the composition over the network as NDI.
    pub ndi: NdiSettings,
    /// Your own buttons, sliders and pads.
    pub surface: ControlSurface,
    /// Audience play (QR code, timed turns).
    #[serde(default)]
    pub play: AudiencePlay,
    /// The show runs itself: columns on the bar, Surprise on drops.
    #[serde(default)]
    pub auto_show: AutoShow,
    /// Shared modulators any control can follow (and chain into each other).
    #[serde(default)]
    pub modulators: Vec<Modulator>,
    /// Names of your media collections.
    pub media_collections: Vec<String>,
    /// Folders whose files belong to a collection (see `model::collections`).
    pub collection_folders: Vec<CollectionFolder>,
    /// Mixer crossfader: 0 = only A layers, 0.5 = both, 1 = only B (layers without a side ignore it).
    /// Deep color: layers are mixed and effects worked out at 16 bits a channel instead of 8 (no banding in dark
    /// gradients, feedback and long effect chains; more GPU memory). Outputs stay 8-bit.
    pub deep_color: bool,
    pub crossfader: f32,
    /// How the crossfader shares out A and B.
    pub fader_curve: FaderCurve,
    /// Every movie plays this much faster or slower (1 = as set on each layer).
    pub master_speed: f32,
    /// Notes kept with the project (the Notes panel).
    pub notes: String,
    /// Auto-fade: seconds the crossfader takes to glide across.
    /// How the crossfader's A / B / Auto fades move over their time.
    #[serde(default)]
    pub fade_ease: FadeEase,
    pub auto_fade_secs: f32,
    pub bpm: f32,
    /// Send outputs to their saved screens when this project opens (venue setups).
    pub outputs_on_open: bool,
    /// Master volume for movie sound.
    pub volume: f32,
    /// Every sound Phosphor sends out is silent (movies now; streams and recordings start without audio).
    pub sound_muted: bool,
    /// Even out the movies' loudness: each one is brought towards the same level as it plays.
    pub sound_auto_level: bool,
    /// Movie sound EQ: low, mid and high in dB (0 = flat).
    pub sound_eq: [f32; 3],
    /// The keyframe timeline: tracks of keys driving any control over time.
    pub timeline: Timeline,
    /// What video tracking read last: a QR code's contents and the text in the picture (not saved).
    #[serde(skip)]
    pub seen_code: String,
    #[serde(skip)]
    pub seen_text: String,
    /// Phones and browsers (remote and audience play) may not change anything: you have the controls.
    pub web_control_off: bool,
    /// LED / DMX pixel mapping (Art-Net, sACN).
    pub dmx: DmxSettings,
    /// Show control: cues to step through or fire on timecode.
    pub cues: CueList,
    /// Laser projectors and the looks drawn for them (Laser Designer).
    pub lasers: Lasers,
}

/// The project file format this Phosphor writes. Bump it (with a `migrate` step) when a saved project would
/// otherwise load wrongly; new fields with defaults don't need a bump.
pub const FORMAT: u32 = 1;

/// This Phosphor's look, written into the projects it saves (`Composition::look`).
pub const LOOK: Option<&str> = None;

/// This Phosphor's version, written into the projects it saves (the app sets it once, at its start).
static APP_VERSION: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

pub fn set_app_version(version: &'static str) {
    let _ = APP_VERSION.set(version);
}

/// `saved_by` is a later version than this one.
fn newer_app(saved_by: &str) -> bool {
    APP_VERSION.get().is_some_and(|ours| later(saved_by, ours))
}

/// Version `a` is later than `b` ("0.10.0" after "0.9.3").
fn later(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.split('.').map_while(|p| p.parse::<u32>().ok()).collect::<Vec<_>>();
    parts(a) > parts(b)
}

// (The version itself is set once for the whole process, so no test sets it: others compare whole projects.)
#[cfg(test)]
#[test]
fn versions_are_compared_by_number() {
    assert!(later("0.10.0", "0.9.3") && later("0.5.81", "0.5.80") && later("1.0", "0.9.9"));
    assert!(!later("0.5.81", "0.5.81") && !later("0.5.9", "0.5.81") && !later("", "0.5.81"));
    // A newer format says so even when the rest of the project doesn't open here.
    assert!(Composition::saved_by_newer(&format!("{{\"version\": {}, \"layers\": 7}}", FORMAT + 1)));
    assert!(!Composition::saved_by_newer("{\"version\": 1, \"layers\": 7}"));
}

impl Default for Composition {
    fn default() -> Self {
        Self { version: 1, saved_by: None, look: LOOK.map(Into::into), width: 1920, height: 1080, master_fade: 1.0, blackout_on: false, blackout: 0.0, blackout_clock: 0.0, blackout_secs: 1.0, layers: Vec::new(), groups: Vec::new(), comps: Vec::new(), open_comp: None, next_id: 1, mapping: Mapping::default(), outputs: Vec::new(), master_effects: Vec::new(), master_dials: Vec::new(), control_maps: Vec::new(), control_sends: Vec::new(), follows: Vec::new(), control_prefs: ControlPrefs::default(), tracking: Tracking::default(), live_data: LiveData::default(), master_fx_bypass: false, media_bin: Vec::new(), clip_columns: 8, bpm: 120.0, master_fade_mod: None, launch: LaunchSettings::default(), syphon: true, spout: false, ndi: NdiSettings::default(), surface: ControlSurface::default(), play: AudiencePlay::default(), auto_show: AutoShow::default(), modulators: Vec::new(), media_collections: Vec::new(), collection_folders: Vec::new(), deep_color: false, crossfader: 0.5, fader_curve: FaderCurve::default(), master_speed: 1.0, notes: String::new(), auto_fade_secs: 2.0, fade_ease: FadeEase::default(), outputs_on_open: false, volume: 1.0, sound_muted: false, sound_auto_level: false, sound_eq: [0.0; 3], timeline: Timeline::default(), seen_code: String::new(), seen_text: String::new(), web_control_off: false, dmx: DmxSettings::default(), cues: CueList::default(), lasers: Lasers::default(), stage: crate::StageLayout::default() }
    }
}

/// Puts 0 for each `null` in a list of numbers, and leaves out a setting that is `null` (it gets its default).
fn lost_numbers(v: &mut serde_json::Value) {
    use serde_json::Value;
    match v {
        Value::Array(a) => {
            if a.iter().all(|x| x.is_number() || x.is_null()) {
                a.iter_mut().filter(|x| x.is_null()).for_each(|x| *x = 0.0.into());
            }
            a.iter_mut().for_each(lost_numbers);
        }
        Value::Object(o) => {
            o.retain(|_, x| !x.is_null());
            o.values_mut().for_each(lost_numbers);
        }
        _ => {}
    }
}

/// Whole numbers another program wrote as decimals, whole again. A project that went through a tool that keeps every
/// number as a decimal (JavaScript, a JSON formatter) comes back with the fixed id of the whole mix, `u64::MAX`,
/// rounded up to 2^64, which no id can hold, and the project didn't open (report #522).
fn whole_numbers(v: &mut serde_json::Value) {
    use serde_json::Value;
    match v {
        Value::Number(n) if n.is_f64() => {
            if let Some(f) = n.as_f64().filter(|f| f.fract() == 0.0) {
                // (`as` stops at the ends of the range: 2^64 is `u64::MAX` again.)
                *v = if f >= 0.0 { (f as u64).into() } else { (f as i64).into() };
            }
        }
        Value::Array(a) => a.iter_mut().for_each(whole_numbers),
        Value::Object(o) => o.values_mut().for_each(whole_numbers),
        _ => {}
    }
}

impl Composition {
    /// A small starter project so a fresh launch shows something moving.
    pub fn starter() -> Self {
        let mut comp = Self::default();
        let base = comp.add_layer();
        base.set_generator("plasma");
        let top = comp.add_layer();
        top.set_generator("rings");
        top.blend = BlendMode::Screen;
        top.opacity = 0.6;
        comp
    }

    /// What someone opening Phosphor for the first time sees: the rainbow plasma with PHOSPHOR on top, in the logo font.
    pub fn opening() -> Self {
        let mut comp = Self::default();
        let base = comp.add_layer();
        base.set_generator("plasma");
        base.name = "Rainbow".into();
        let top = comp.add_layer();
        top.name = "PHOSPHOR".into();
        // Black letters on the moving colors (the owner's choice), no outline.
        top.source = SourceSpec::Text(TextStyle { text: "PHOSPHOR".into(), font: "builtin:logo".into(), size: 0.22, color: [0, 0, 0, 255], outline: 0.0, ..Default::default() });
        top.opacity = 1.0;
        // Normal, not new layers' Add: black letters add nothing and the logo vanished (review 2026-11-15).
        top.blend = BlendMode::Normal;
        comp
    }

    pub fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Adds a layer on top of the stack.
    /// Rewrites every file path the project holds (see `file_paths`; kept clip pictures too), e.g. to make a project
    /// portable or to resolve it against a new folder. Fields with no file are left alone.
    pub fn map_paths(&mut self, mut f: impl FnMut(&str) -> String) {
        self.each_path(&mut |p, _| {
            if !p.is_empty() {
                *p = f(p);
            }
        });
    }

    /// Every field that names a file on this computer (`true` = only a clip's kept picture: the show goes on without).
    /// A new setting with a file in it goes in here: Export Show, packed shows and Find Missing Media all go by it.
    fn each_path(&mut self, f: &mut dyn FnMut(&mut String, bool)) {
        fn spec(s: &mut SourceSpec, f: &mut dyn FnMut(&mut String, bool)) {
            match s {
                SourceSpec::Image { path: Some(p), .. } | SourceSpec::Movie { path: Some(p), .. } => f(p, false),
                // A 3D model shown as points: a live source with the file as its address.
                SourceSpec::Live { format, url, .. } if format == shaders::MODEL_POINTS => f(url, false),
                _ => {}
            }
        }
        for l in &mut self.layers {
            spec(&mut l.source, f);
            for c in &mut l.clips {
                spec(&mut c.source, f);
                f(&mut c.thumb, true);
            }
        }
        for l in self.cues.cues.iter_mut().flat_map(|c| &mut c.layers) {
            spec(&mut l.source, f);
        }
        for m in &mut self.media_bin {
            f(&mut m.path, false);
        }
        for o in &mut self.outputs {
            f(&mut o.background, false);
            f(&mut o.stage_photo, false);
            for m in o.mapping.surfaces.iter_mut().filter_map(|s| s.model.as_mut()) {
                f(&mut m.path, false);
            }
        }
        if let Some(s) = &mut self.timeline.sound {
            f(&mut s.path, false);
        }
        for d in self.modulators.iter_mut().filter_map(|m| m.data.as_mut()) {
            if let super::DataKind::Table { path, .. } = &mut d.kind {
                f(path, false);
            }
        }
        for look in &mut self.lasers.looks {
            f(&mut look.onion, false);
            for s in &mut look.shapes {
                f(&mut s.file, false);
                f(&mut s.image, false);
            }
        }
    }

    /// Every source in the project: each layer's current source and its clip slots.
    pub fn sources(&self) -> impl Iterator<Item = &SourceSpec> {
        self.layers.iter().flat_map(|l| std::iter::once(&l.source).chain(l.clips.iter().map(|c| &c.source)))
    }

    /// Every file the project needs (sources, clips, media bin, output backgrounds and stage photos, 3D models, the
    /// timeline's sound, tables, laser files), sorted, no repeats.
    pub fn media_paths(&self) -> Vec<String> {
        self.paths_where(false)
    }

    /// The pictures kept for clips' cells in the grid.
    pub fn clip_pictures(&self) -> Vec<String> {
        self.paths_where(true)
    }

    fn paths_where(&self, kept_picture: bool) -> Vec<String> {
        // (Asked for when a project is opened, packed or exported, not while it plays: a copy is fine, and there's
        // one list of the fields to keep right.)
        let mut paths = Vec::new();
        self.clone().each_path(&mut |p, kept| {
            if kept == kept_picture && !p.is_empty() {
                paths.push(p.clone());
            }
        });
        paths.sort();
        paths.dedup();
        paths
    }

    /// How many layers and clips use each media file (path → count).
    pub fn media_uses(&self) -> std::collections::HashMap<String, usize> {
        let mut uses = std::collections::HashMap::new();
        for s in self.sources() {
            if let SourceSpec::Image { path: Some(p), .. } | SourceSpec::Movie { path: Some(p), .. } = s {
                *uses.entry(p.clone()).or_insert(0) += 1;
            }
        }
        uses
    }

    /// Effect and generator ids in use (for packing shaders with a show).
    pub fn used_shader_ids(&self) -> Vec<String> {
        let effects = self.all_effects().chain(self.stored_effects()).map(|e| e.effect.clone());
        let in_cues = self.cues.cues.iter().flat_map(|c| &c.layers).map(|l| &l.source);
        let generators = self.sources().chain(in_cues).filter_map(|s| if let SourceSpec::Generator(g) = s { Some(g.clone()) } else { None });
        // Blend shaders and mixer plugins too.
        let mixers = self.layers.iter().filter_map(|l| l.mixer.clone());
        // What the fades go through: every layer's, and the one new layers get.
        let fades = self.layers.iter().map(|l| &l.transition_effect).chain([&self.launch.transition_effect]).filter(|e| !e.is_empty()).cloned();
        let mut ids: Vec<String> = effects.chain(generators).chain(mixers).chain(fades).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Adds a layer on top of the open comp's stack, blended Add (so a new layer visibly mixes with what's under it;
    /// the owner, 2026-11-14). Saved projects keep the blend each layer has.
    pub fn add_layer(&mut self) -> &mut LayerState {
        let id = self.new_id();
        let comp = self.open_comp();
        let name = format!("Layer {}", self.layers.iter().filter(|l| self.comp_of(l) == comp).count() + 1);
        let transition_kind = self.launch.style;
        // On top of its comp: after that comp's last layer (comps keep their layers together).
        let at = self.layers.iter().rposition(|l| self.comp_of(l) == comp).map_or(self.layers.len(), |i| i + 1);
        self.layers.insert(at, LayerState { id, name, transition_kind, comp, blend: crate::BlendMode::Add, ..Default::default() });
        &mut self.layers[at]
    }

    // "And the light shineth in darkness; and the darkness comprehended it not." John 1:5 (KJV)
    /// Moves the blackout along towards black (on) or lit (off); call once per frame with the time now (seconds).
    /// Blackout also stops the lasers (disarmed at once, not faded): they stay off until armed again by hand.
    pub fn step_blackout(&mut self, now: f64) {
        if self.blackout_on {
            self.lasers.armed = false;
        }
        let dt = ((now - self.blackout_clock) as f32).clamp(0.0, 0.25);
        self.blackout_clock = now;
        let to = if self.blackout_on { 1.0 } else { 0.0 };
        let step = if self.blackout_secs <= 0.0 { 1.0 } else { dt / self.blackout_secs };
        self.blackout = if self.blackout < to { (self.blackout + step).min(to) } else { (self.blackout - step).max(to) };
    }

    /// How loud a layer's movie sound plays: its volume × the master volume; silent while the layer or its
    /// group is off or another layer is soloed; follows opacity (layer, group, crossfader) unless turned off.
    pub fn sound_gain(&self, layer: &LayerState) -> f32 {
        let group = layer.parent.and_then(|g| self.group(g));
        // Solo works inside a comp.
        let soloed_out = !layer.solo && self.layers.iter().any(|l| l.enabled && l.solo && self.comp_of(l) == self.comp_of(layer));
        let clip_muted = self.clip_on(layer).is_some_and(|k| k.muted);
        // Its comp off = out of the show, sound too.
        let comp = self.comps.iter().find(|c| Some(c.id) == self.comp_of(layer));
        if comp.is_some_and(|c| !c.enabled) || self.sound_muted || !layer.enabled || soloed_out || group.is_some_and(|g| !g.enabled) || layer.muted || clip_muted {
            return 0.0;
        }
        let mut g = layer.volume * self.volume;
        if layer.volume_follows_opacity {
            g *= layer.opacity * layer.group.gain(self.crossfader, self.fader_curve) * group.map_or(1.0, |g| g.opacity) * comp.map_or(1.0, |c| c.opacity);
        }
        g.max(0.0)
    }

    /// Layers and groups whose finished picture another layer uses as its source.
    pub fn feed_sources(&self) -> impl Iterator<Item = u64> + '_ {
        self.layers
            .iter()
            .filter_map(|l| match &l.source {
                SourceSpec::Feed { id, before_fx: false, .. } if *id != crate::MASTER_ID => Some(*id),
                _ => None,
            })
            .chain(self.effect_layer_picks())
    }

    /// Layers an effect reads as a picture (a mask layer, `shaders::PassPlan::layer_images`).
    pub fn effect_layer_picks(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for fx in self.all_effects() {
            if fx.other != 0 && fx.enabled && self.layers.iter().any(|l| l.id == fx.other) {
                out.push(fx.other);
            }
            let Some(plan) = crate::shaders::effect(&fx.effect).and_then(|d| crate::shaders::pass_plan(d.entry)) else { continue };
            for &(_, param) in &plan.layer_images {
                let n = fx.values.get(param).copied().unwrap_or(0.0).round() as usize;
                if let Some(l) = n.checked_sub(1).and_then(|i| self.layers.get(i)) {
                    out.push(l.id);
                }
            }
        }
        out
    }

    /// Layers whose picture before their effects another layer shows.
    pub fn pre_fx_feed_sources(&self) -> impl Iterator<Item = u64> + '_ {
        self.layers.iter().filter_map(|l| match &l.source {
            SourceSpec::Feed { id, before_fx: true, .. } => Some(*id),
            _ => None,
        })
    }

    /// One fade style for every layer (and new ones).
    pub fn set_launch_style(&mut self, style: TransitionKind) {
        self.launch.style = style;
        for l in &mut self.layers {
            l.transition_kind = style;
        }
    }

    /// The effect every layer's "Through an effect" fade uses.
    pub fn set_transition_effect(&mut self, effect: &str) {
        self.launch.transition_effect = effect.to_string();
        for l in &mut self.layers {
            // (The old effect's settings mean nothing to the new one.)
            if l.transition_effect != effect {
                l.transition_values.clear();
            }
            l.transition_effect = effect.to_string();
        }
    }

    pub fn layer(&self, id: u64) -> Option<&LayerState> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: u64) -> Option<&mut LayerState> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    /// Effects from elsewhere (clipboard, a saved chain) with fresh ids for this project.
    pub fn adopt_effects(&mut self, mut effects: Vec<EffectState>) -> Vec<EffectState> {
        for fx in &mut effects {
            fx.id = self.new_id();
        }
        effects
    }

    /// A layer from elsewhere (a copy, a saved layer) with fresh ids for it, its effects and clips.
    pub fn adopt_layer(&mut self, mut layer: LayerState) -> LayerState {
        // Old id -> new id, so the copy's dials drive the copy's own settings.
        let mut ids: Vec<(u64, u64)> = Vec::new();
        let fresh = |comp: &mut Self, old: u64, ids: &mut Vec<(u64, u64)>| {
            let new = comp.new_id();
            ids.push((old, new));
            new
        };
        layer.id = fresh(self, layer.id, &mut ids);
        let adopt = |comp: &mut Self, fx: &mut Vec<EffectState>, ids: &mut Vec<(u64, u64)>| {
            for e in fx.iter_mut() {
                e.id = fresh(comp, e.id, ids);
            }
        };
        adopt(self, &mut layer.effects, &mut ids);
        for c in &mut layer.clips {
            c.id = fresh(self, c.id, &mut ids);
            if let Some(own) = &mut c.own {
                adopt(self, &mut own.effects, &mut ids);
            }
            adopt(self, &mut c.effects, &mut ids);
        }
        // (The playing clip's effects are on the layer and in the clip under the same ids: they stay the same ones.)
        for e in &mut layer.clip_effects {
            e.id = match ids.iter().find(|(old, _)| *old == e.id) {
                Some((_, new)) => *new,
                None => fresh(self, e.id, &mut ids),
            };
        }
        let new_id = |old: u64| ids.iter().find(|(o, _)| *o == old).map(|(_, n)| *n);
        for d in layer.dials.iter_mut().chain(layer.clips.iter_mut().flat_map(|c| c.dials.iter_mut())) {
            for b in &mut d.targets {
                b.target.remap_ids(new_id);
            }
        }
        // What it plays goes on in the copy, from the copy's own clip: that clip's mute, ending and effects count.
        // (A clip from another layer's row isn't in the copy: its effects stay as the layer's own, where they can be
        // seen and taken off.)
        let playing = layer.playing_clip();
        layer.active_clip = playing.and_then(new_id).filter(|id| layer.clips.iter().any(|c| c.id == *id));
        layer.clip_effects_from = match (layer.active_clip, &layer.clip_effects_from) {
            (Some(id), _) => crate::EffectsOwner::Clip(id),
            (None, crate::EffectsOwner::File(p)) => crate::EffectsOwner::File(p.clone()),
            (None, _) => {
                let mut fx = std::mem::take(&mut layer.clip_effects);
                fx.append(&mut layer.effects);
                layer.effects = fx;
                crate::EffectsOwner::None
            }
        };
        // Its own previous picture = the copy's own.
        if let SourceSpec::Feed { id, .. } = &mut layer.source
            && let Some(new) = new_id(*id)
        {
            *id = new;
        }
        layer.transition = None;
        layer
    }

    pub fn new_effect(&mut self, effect_id: &str) -> Option<EffectState> {
        let desc = shaders::effect(effect_id)?;
        Some(EffectState { id: self.new_id(), effect: effect_id.to_string(), enabled: true, values: desc.defaults(), mix: 1.0, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 })
    }

    /// Makes sure there is at least one output (older projects kept a single mapping instead).
    pub fn ensure_outputs(&mut self) {
        if self.outputs.is_empty() {
            let id = self.new_id();
            let mapping = std::mem::take(&mut self.mapping);
            self.outputs.push(OutputConfig { id, name: "Output 1".into(), mapping, ..Default::default() });
        }
    }

    /// A venue: every output with its mapping (surfaces, mesh, masks), size and color, as JSON to save by name.
    pub fn venue_json(&self) -> String {
        serde_json::to_string_pretty(&self.outputs).unwrap_or_default()
    }

    /// Recalls a saved venue: replaces the outputs. Outputs keep this project's ids in order (open projector
    /// windows stay where they are); extra outputs, slices, masks, slice groups and slice effects get fresh ids so
    /// nothing clashes, and everything that points at them (a mask attached to a slice, a slice in a group, a group
    /// in a group, the "show only" sets) follows.
    pub fn apply_venue(&mut self, json: &str) -> Result<(), String> {
        let mut outputs: Vec<OutputConfig> = serde_json::from_str(json).map_err(|e| format!("not a venue ({e})"))?;
        if outputs.is_empty() {
            return Err("that venue has no outputs".into());
        }
        let keep: Vec<u64> = self.outputs.iter().map(|o| o.id).collect();
        // (All of them first: a slice can show another output, by its id.)
        let ids: std::collections::HashMap<u64, u64> = outputs.iter().enumerate().map(|(i, o)| (o.id, keep.get(i).copied().unwrap_or_else(|| self.new_id()))).collect();
        for o in &mut outputs {
            o.id = ids[&o.id];
            let m = &mut o.mapping;
            m.masks_follow_curves();
            m.even_blends();
            // (Ids that only have to differ from the ones in this file: all of them are renewed just below.)
            let mut spare = m.surfaces.iter().map(|s| s.id).chain(m.masks.iter().map(|k| k.id)).chain(m.groups.iter().map(|g| g.id)).max().unwrap_or(0);
            m.repair_groups(|| {
                spare += 1;
                spare
            });
            let mut fresh = std::collections::HashMap::new();
            let old: Vec<u64> = m.surfaces.iter().map(|s| s.id).chain(m.masks.iter().map(|k| k.id)).chain(m.groups.iter().map(|g| g.id)).collect();
            for id in old {
                fresh.insert(id, self.new_id());
            }
            let renew = |id: &mut u64| *id = fresh.get(id).copied().unwrap_or(*id);
            let renew_opt = |id: &mut Option<u64>| {
                if let Some(i) = id {
                    *i = fresh.get(i).copied().unwrap_or(*i);
                }
            };
            for s in &mut m.surfaces {
                renew(&mut s.id);
                renew_opt(&mut s.group);
                if let Some(new) = s.layer.and_then(|l| ids.get(&l)) {
                    s.layer = Some(*new);
                }
            }
            for k in &mut m.masks {
                renew(&mut k.id);
                renew_opt(&mut k.group);
                renew_opt(&mut k.attached);
            }
            for g in &mut m.groups {
                renew(&mut g.id);
                renew_opt(&mut g.parent);
            }
            for (_, set) in &mut m.solo_sets {
                set.iter_mut().for_each(renew);
            }
            for s in &mut m.surfaces {
                s.effects = self.adopt_effects(std::mem::take(&mut s.effects));
            }
        }
        self.outputs = outputs;
        Ok(())
    }

    pub fn add_output(&mut self) -> u64 {
        let id = self.new_id();
        // (The first number that's free: with Output 1 deleted, the next one was a second "Output 2".)
        let name = (1..).map(|n| format!("Output {n}")).find(|n| self.outputs.iter().all(|o| o.name != *n)).unwrap_or_default();
        self.outputs.push(OutputConfig { id, name, ..Default::default() });
        id
    }

    pub fn output_mut(&mut self, id: u64) -> Option<&mut OutputConfig> {
        self.outputs.iter_mut().find(|o| o.id == id)
    }

    /// Triggers column `col` on every layer (in every comp) that has a clip there: a mapped column button does the
    /// same whichever comp is on screen.
    pub fn trigger_column(&mut self, col: usize, now: f32) {
        let secs = self.launch_secs();
        let before = self.before_launch();
        for l in &mut self.layers {
            l.trigger_clip(col, now, secs);
        }
        self.settle_cuts(&before);
        self.lasers.trigger_column(col);
    }

    /// Fade time for launches (0 = cut).
    pub fn launch_secs(&self) -> f32 {
        if self.launch.fade { self.launch.fade_secs } else { 0.0 }
    }

    pub fn trigger_clip(&mut self, layer: u64, slot: usize, now: f32) {
        let secs = self.launch_secs();
        let before = self.before_launch();
        if let Some(l) = self.layer_mut(layer) {
            l.trigger_clip(slot, now, secs);
        }
        self.settle_cuts(&before);
    }

    /// A clip button went down (its trigger mode decides: play, toggle off, flash…). A row with voices plays
    /// normal clips on the layer `voice_for` picks.
    pub fn press_clip(&mut self, layer: u64, slot: usize, now: f32) {
        let secs = self.launch_secs();
        let before = self.before_launch();
        let shared = self.layer(layer).and_then(|l| {
            let c = l.clips.get(slot).filter(|c| !c.is_empty() && c.trigger == TriggerMode::Normal)?;
            (l.voices != VoiceMode::Own).then(|| c.clone())
        });
        if let Some(clip) = shared {
            let to = self.voice_for(layer);
            if let Some(l) = self.layer_mut(to) {
                l.play_clip(clip, now, secs);
            }
        } else if let Some(l) = self.layer_mut(layer) {
            l.press_clip(slot, now, secs);
        }
        self.settle_cuts(&before);
    }

    /// The layer a clip from `layer`'s row plays on (its voice mode; the pool is the layers in the same group and
    /// comp, top to bottom). Moves the turn on.
    pub fn voice_for(&mut self, layer: u64) -> u64 {
        let Some(row) = self.layer(layer) else { return layer };
        let (mode, parent, comp, turn) = (row.voices, row.parent, row.comp, row.voice_turn);
        let pool: Vec<(u64, bool)> = self
            .layers
            .iter()
            .filter(|l| l.parent == parent && l.comp == comp)
            .map(|l| (l.id, l.source == SourceSpec::None || !l.playing || !l.enabled))
            .collect();
        if mode == VoiceMode::Own || pool.is_empty() {
            return layer;
        }
        let at = turn % pool.len();
        // Free: the first idle layer from this turn on; none free = the next in turn.
        let pick = match mode {
            VoiceMode::NextFree => (0..pool.len()).map(|k| (at + k) % pool.len()).find(|&k| pool[k].1).unwrap_or(at),
            _ => at,
        };
        if let Some(l) = self.layer_mut(layer) {
            l.voice_turn = pick + 1;
        }
        pool[pick].0
    }

    pub fn release_clip(&mut self, layer: u64, slot: usize, now: f32) {
        let secs = self.launch_secs();
        if let Some(l) = self.layer_mut(layer) {
            l.release_clip(slot, now, secs);
        }
    }

    /// Puts sources into a layer's clip slots from `start` on (replacing what's there), adding columns when the row
    /// runs out. Returns how many clips were placed.
    pub fn place_clips(&mut self, layer: u64, start: usize, items: Vec<(String, SourceSpec)>) -> usize {
        let items: Vec<_> = items.into_iter().filter(|(_, s)| *s != SourceSpec::None).collect();
        let ids: Vec<u64> = items.iter().map(|_| self.new_id()).collect();
        // A file you've used before comes with the settings it last played with.
        let memory: Vec<_> = items.iter().map(|(_, s)| self.media_memory(s)).collect();
        let Some(l) = self.layer_mut(layer) else { return 0 };
        let n = items.len();
        for (i, (((name, source), id), mem)) in items.into_iter().zip(ids).zip(memory).enumerate() {
            let (own, muted, effects) = mem.map_or((None, false, Vec::new()), |(s, m, fx)| (s, m, fx));
            *l.clip_slot_mut(start + i) = Clip { id, name, source, own, muted, effects, ..Default::default() };
        }
        self.clip_columns = self.clip_columns.max(start + n);
        n
    }

    /// A layer's clip row as a file (a bank: sources, names and each clip's settings).
    pub fn export_bank(&self, layer: u64) -> Option<String> {
        let clips: Vec<&Clip> = self.layer(layer)?.clips.iter().collect();
        serde_json::to_string_pretty(&clips).ok()
    }

    /// Replaces a layer's clip row with a bank file's clips (fresh ids). Returns how many came in.
    pub fn import_bank(&mut self, layer: u64, json: &str) -> Result<usize, String> {
        let mut clips: Vec<Clip> = serde_json::from_str(json).map_err(|e| format!("not a clip bank ({e})"))?;
        for c in &mut clips {
            // Old id -> new id, so the clip's dials go on driving its own effects.
            let mut ids: Vec<(u64, u64)> = Vec::new();
            for e in c.effects.iter_mut().chain(c.own.iter_mut().flat_map(|o| &mut o.effects)) {
                let new = self.new_id();
                ids.push((std::mem::replace(&mut e.id, new), new));
            }
            for b in c.dials.iter_mut().flat_map(|d| &mut d.targets) {
                b.target.remap_ids(|old| ids.iter().find(|(o, _)| *o == old).map(|(_, n)| *n));
            }
        }
        let ids: Vec<u64> = clips.iter().map(|_| self.new_id()).collect();
        let l = self.layer_mut(layer).ok_or("that layer is gone")?;
        l.clips = clips.into_iter().zip(ids).map(|(c, id)| Clip { id, ..c }).collect();
        let n = l.clips.len();
        let used = l.clips.iter().filter(|c| !c.is_empty()).count();
        self.clip_columns = self.clip_columns.max(n);
        Ok(used)
    }

    /// Puts a new source on a layer using the launch fade.
    pub fn set_layer_source(&mut self, layer: u64, source: SourceSpec, values: Vec<f32>, name: String, now: f32) {
        let secs = self.launch_secs();
        let before = self.before_launch();
        let memory = self.media_memory(&source);
        if let Some(l) = self.layer_mut(layer) {
            if let Some((Some(settings), ..)) = &memory {
                l.apply_clip_settings(settings);
            }
            l.start_transition(now, secs);
            l.source = source;
            l.generator_values = values;
            l.generator_mods.clear();
            l.active_clip = None;
            // A layer keeps its name whatever it plays (it took each file's name, so names kept changing and long file
            // names widened the panels: owner, 2026-11-14). The file's name is in its source picker.
            let _ = name;
            l.playing = true;
        }
        self.settle_cuts(&before);
    }

    /// Each movie playing on a layer remembers its settings in the media bin (call a few times a second).
    pub fn remember_media_settings(&mut self) {
        let muted: Vec<bool> = self.layers.iter().map(|l| l.muted || self.clip_on(l).is_some_and(|k| k.muted)).collect();
        for (i, l) in self.layers.iter().enumerate() {
            let SourceSpec::Movie { path: Some(path), .. } = &l.source else { continue };
            let Some(item) = self.media_bin.iter_mut().find(|m| m.path == *path) else { continue };
            // (Not its effects: a file dropped somewhere else shouldn't bring back an effect taken off here.)
            let settings = l.clip_settings_with(false);
            let muted = muted[i];
            if item.settings.as_ref() != Some(&settings) || item.muted != muted {
                item.settings = Some(settings);
                item.muted = muted;
            }
        }
        self.store_file_effects();
    }

    /// What a media file remembers (settings, muted, its own effects), for a clip or layer that's about to use it.
    pub fn media_memory(&self, source: &SourceSpec) -> Option<(Option<crate::ClipSettings>, bool, Vec<EffectState>)> {
        let path = crate::file_of(source)?;
        let item = self.media_bin.iter().find(|m| m.path == *path)?;
        // Settings are a movie's. Older saves remembered the layer's effects in them too: those stay behind.
        let settings = item.settings.clone().filter(|_| matches!(source, SourceSpec::Movie { .. })).map(|s| crate::ClipSettings { effects: Vec::new(), with_effects: false, ..s });
        Some((settings, item.muted, item.effects.clone()))
    }

    pub fn expire_transitions(&mut self, now: f32) {
        for l in &mut self.layers {
            l.expire_transition(now);
            l.keep_clip_settings();
        }
        self.keep_guest_clips();
    }

    /// Adds a file to the media bin (no duplicates). Returns true if it was new.
    /// A file the media bin says to skip (right-click › Skip): Random, Shuffle, autopilot and collections pass it by.
    pub fn is_skipped(&self, source: &SourceSpec) -> bool {
        match source {
            SourceSpec::Movie { path: Some(p), .. } | SourceSpec::Image { path: Some(p), .. } => self.media_bin.iter().any(|m| m.skip && &m.path == p),
            _ => false,
        }
    }

    pub fn add_media(&mut self, name: &str, path: &str) -> bool {
        if self.media_bin.iter().any(|m| m.path == path) {
            return false;
        }
        self.media_bin.push(MediaItem { name: name.to_string(), path: path.to_string(), ..Default::default() });
        true
    }

    /// A converted file takes the original's place everywhere; its tile in the bin keeps its settings, collections and star.
    pub fn swap_media(&mut self, from: &str, to: &str, name: &str) {
        self.media_bin.retain(|m| m.path != to);
        self.map_paths(|p| if p == from { to.to_string() } else { p.to_string() });
        match self.media_bin.iter_mut().find(|m| m.path == to) {
            // (A name of your own stays.)
            Some(m) if from.ends_with(m.name.as_str()) => m.name = name.to_string(),
            Some(_) => {}
            None => {
                self.add_media(name, to);
            }
        }
    }

    /// `add_media`, also putting the file in `collection` (the one the Media panel shows) when there is one, even if
    /// the file was already in the bin.
    pub fn add_media_to(&mut self, name: &str, path: &str, collection: Option<&str>) {
        self.add_media(name, path);
        if let (Some(c), Some(i)) = (collection, self.media_bin.iter().position(|m| m.path == path)) {
            self.add_to_collection(i, c);
        }
    }

    /// Adds a file from a watched folder (no duplicates). Returns true if it was new.
    pub fn add_folder_media(&mut self, name: &str, path: &str, folder: &str) -> bool {
        if let Some(m) = self.media_bin.iter_mut().find(|m| m.path == path) {
            m.folder = folder.to_string();
            return false;
        }
        self.media_bin.push(MediaItem { name: name.to_string(), path: path.to_string(), folder: folder.to_string(), ..Default::default() });
        true
    }

    /// Adds many files from watched folders at once, (name, path, folder) each: one look-up table for the bin
    /// instead of a search through it per file (a scan of thousands). Returns the indexes of the ones that were new.
    pub fn add_folder_media_many(&mut self, found: &[(String, String, String)]) -> Vec<usize> {
        let mut at: std::collections::HashMap<String, usize> = self.media_bin.iter().enumerate().map(|(i, m)| (m.path.clone(), i)).collect();
        let mut added = Vec::new();
        for (name, path, folder) in found {
            match at.get(path) {
                Some(&i) => {
                    if self.media_bin[i].folder != *folder {
                        self.media_bin[i].folder = folder.clone();
                    }
                }
                None => {
                    at.insert(path.clone(), self.media_bin.len());
                    added.push(self.media_bin.len());
                    self.media_bin.push(MediaItem { name: name.clone(), path: path.clone(), folder: folder.clone(), ..Default::default() });
                }
            }
        }
        added
    }

    /// Makes sure every file used by a layer is in the bin (covers Open…, drops and loaded projects).
    pub fn sync_media_bin(&mut self) {
        let used: Vec<(String, String)> = self
            .layers
            .iter()
            .filter_map(|l| match &l.source {
                SourceSpec::Image { name, path: Some(p) } | SourceSpec::Movie { name, path: Some(p) } => Some((name.clone(), p.clone())),
                _ => None,
            })
            .collect();
        for (name, path) in used {
            self.add_media(&name, &path);
        }
    }

    /// "Share the picture with other apps" on this platform: Syphon on the Mac, Spout on Windows.
    pub fn share_out(&self) -> bool {
        if cfg!(windows) { self.spout } else { self.syphon }
    }

    pub fn share_out_mut(&mut self) -> &mut bool {
        if cfg!(windows) { &mut self.spout } else { &mut self.syphon }
    }

    /// Saves in the current project format (`FORMAT`).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&*self.current_format()).expect("composition serializes")
    }

    /// `to_json` without the indentation (a third smaller, quicker to write): for copies no one reads by eye.
    pub fn to_json_compact(&self) -> String {
        serde_json::to_string(&*self.current_format()).expect("composition serializes")
    }

    fn current_format(&self) -> std::borrow::Cow<'_, Self> {
        let mut c = std::borrow::Cow::Borrowed(self);
        if c.version != FORMAT {
            c.to_mut().version = FORMAT;
        }
        if c.saved_by.as_deref() != APP_VERSION.get().copied() {
            c.to_mut().saved_by = APP_VERSION.get().map(|v| v.to_string());
        }
        if c.look.as_deref() != LOOK {
            c.to_mut().look = LOOK.map(Into::into);
        }
        c
    }

    /// Reads a project; older formats are brought up to date (`migrate`). A newer format still opens (unknown
    /// settings are dropped): check `made_by_newer` to warn.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        let mut comp: Self = match serde_json::from_str(json) {
            Ok(comp) => comp,
            // A number that wasn't one (a slice pulled into a triangle did that) is saved as `null`, and one of those
            // made the whole project unreadable. It's read as 0 instead, and a whole number written as a decimal is
            // whole again (`whole_numbers`); what's still wrong then is the first error.
            Err(e) => {
                let mut tree: serde_json::Value = serde_json::from_str(json)?;
                lost_numbers(&mut tree);
                whole_numbers(&mut tree);
                serde_json::from_value(tree).map_err(|_| e)?
            }
        };
        comp.migrate();
        comp.mapping.masks_follow_curves();
        comp.outputs.iter_mut().for_each(|o| o.mapping.masks_follow_curves());
        comp.normalize_groups();
        // Which clip each layer plays isn't in the file: known again from whose effects are on it, so its mute, its
        // ending and the autopilot go on as they were.
        for l in &mut comp.layers {
            l.active_clip = l.playing_clip();
        }
        // A file whose id counter is behind its ids (hand-edited, made by another tool, an old bug): new things
        // would get ids that are already taken. The counter moves past every id in the file.
        if let Ok(mut tree) = serde_json::from_str::<serde_json::Value>(json) {
            whole_numbers(&mut tree);
            let top = largest_id(&tree);
            if top >= comp.next_id {
                comp.next_id = top + 1;
            }
        }
        comp.repair_slice_groups();
        Ok(comp)
    }

    /// Slice groups from a damaged file, on every output (after the id counter is right: some get new ids).
    fn repair_slice_groups(&mut self) {
        let mut next = self.next_id;
        for m in std::iter::once(&mut self.mapping).chain(self.outputs.iter_mut().map(|o| &mut o.mapping)) {
            m.repair_groups(|| {
                next += 1;
                next - 1
            });
        }
        self.next_id = next;
    }

    /// Made by a newer Phosphor than this one (some of its settings may not survive a save here).
    pub fn made_by_newer(&self) -> bool {
        self.version > FORMAT || self.saved_by.as_deref().is_some_and(newer_app)
    }

    /// Last saved with the other look.
    pub fn from_other_look(&self) -> bool {
        self.look.as_deref() != LOOK
    }

    /// The same, from the text of a project that doesn't open.
    pub fn saved_by_newer(json: &str) -> bool {
        #[derive(Deserialize)]
        struct Head {
            #[serde(default)]
            version: u32,
            #[serde(default)]
            saved_by: Option<String>,
        }
        serde_json::from_str::<Head>(json).is_ok_and(|h| h.version > FORMAT || h.saved_by.as_deref().is_some_and(newer_app))
    }

    /// One step per format change, oldest first. Leaves newer files as they are.
    fn migrate(&mut self) {
        // Format 1 (0.1 to 0.2.53) needs nothing yet: every field added since has a default. Add steps like
        //   if self.version < 2 { …; self.version = 2; }
        // when a change can't be expressed as a new field with a default.
        if self.version < 1 {
            self.version = 1;
        }
        if self.saved_by.as_deref().is_none_or(|v| later("0.5.95", v)) {
            self.outputs.iter_mut().for_each(|o| o.mapping.even_blends());
        }
    }
}

#[cfg(test)]
#[test]
fn a_project_with_lost_numbers_opens() {
    let mut comp = Composition { width: 640, height: 480, ..Default::default() };
    comp.layers.push(LayerState { id: 1, name: "kept".into(), ..Default::default() });
    comp.outputs.push(OutputConfig { id: 2, ..Default::default() });
    comp.outputs[0].mapping.surfaces.push(crate::Surface { id: 3, corners: [[f32::NAN, 0.25], [1.0, 0.0], [f32::INFINITY, 1.0], [0.0, 1.0]], opacity: f32::NAN, ..Default::default() });
    let json = serde_json::to_string(&comp).unwrap();
    assert!(json.contains("null"));
    let back = Composition::from_json(&json).expect("opens");
    assert_eq!((back.width, back.layers[0].name.as_str()), (640, "kept"));
    let s = &back.outputs[0].mapping.surfaces[0];
    assert_eq!((s.corners[0], s.corners[2]), ([0.0, 0.25], [0.0, 1.0]));
    assert!(s.opacity.is_finite());
    assert!(Composition::from_json("{ not a project").is_err());
}

#[cfg(test)]
#[test]
fn old_projector_blends_come_out_even() {
    let edges = Some([0.0, 0.3, 0.0, 0.0]);
    let slice = |id, blend_gamma| crate::Surface { id, edges, blend_gamma, ..Default::default() };
    let mut comp = Composition::default();
    comp.outputs.push(OutputConfig { id: 1, ..Default::default() });
    let mut warped = slice(5, 2.2);
    warped.set_mesh(true, 2, 2);
    comp.outputs[0].mapping.surfaces = vec![slice(2, 2.2), slice(3, 1.4), crate::Surface { edges: None, ..slice(4, 2.2) }, warped];
    let read = |by: Option<&str>| {
        let c = Composition { saved_by: by.map(Into::into), ..comp.clone() };
        let back = Composition::from_json(&serde_json::to_string(&c).unwrap()).unwrap();
        back.outputs[0].mapping.surfaces.iter().map(|s| s.blend_gamma).collect::<Vec<_>>()
    };
    let even = vec![crate::mapping::PROJECTOR_BLEND, 1.4, 2.2, 2.2];
    assert_eq!(read(Some("0.5.94")), even);
    assert_eq!(read(None), even);
    assert_eq!(read(Some("0.5.95")), vec![2.2, 1.4, 2.2, 2.2], "set by hand since then: kept");
}

/// Report #522: a project another program had saved again ("floating point `1.8446744073709552e+19`, expected u64").
#[cfg(test)]
#[test]
fn a_project_saved_again_by_another_program_opens() {
    let mut comp = Composition { width: 3440, height: 800, ..Default::default() };
    comp.layers.push(LayerState { id: 7, name: "kept".into(), opacity: 0.5, ..Default::default() });
    comp.tracking.source = crate::MASTER_ID;
    comp.next_id = 8;
    let json = comp.to_json_compact();
    let max = u64::MAX.to_string();
    assert!(json.contains(&max), "Phosphor itself writes it whole");
    assert_eq!(Composition::from_json(&json).unwrap().tracking.source, crate::MASTER_ID);
    // As JavaScript writes it, as Python does, and as a plain 2^64.
    for rounded in ["18446744073709552000", "1.8446744073709552e+19", "18446744073709551616"] {
        let back = Composition::from_json(&json.replace(&max, rounded)).unwrap_or_else(|e| panic!("{rounded}: {e}"));
        assert_eq!(back, Composition::from_json(&json).unwrap(), "{rounded}: nothing lost");
        assert!(!back.to_json().contains(rounded), "saved whole again");
    }
    // Every whole number as a decimal, ids too: the id counter still goes past them.
    let ids = json.replace("\"id\":7", "\"id\":70.0").replace("\"next_id\":8", "\"next_id\":8.0");
    assert_ne!(ids, json);
    let back = Composition::from_json(&ids).expect("opens");
    assert_eq!((back.layers[0].id, back.layers[0].opacity, back.next_id), (70, 0.5, 71));
}

#[cfg(test)]
mod voice_tests {

    /// A first launch opens on the rainbow plasma with PHOSPHOR on top, in the logo font, and it saves and reopens.
    #[test]
    fn the_opening_is_plasma_and_the_logo() {
        let c = Composition::opening();
        assert_eq!(c.layers.len(), 2);
        assert_eq!(c.layers[0].source, SourceSpec::Generator("plasma".into()));
        match &c.layers[1].source {
            SourceSpec::Text(t) => assert_eq!((t.text.as_str(), t.font.as_str()), ("PHOSPHOR", "builtin:logo")),
            other => panic!("{other:?}"),
        }
        assert_eq!(c.layers[1].blend, BlendMode::Normal, "black letters vanish on Add");
        assert_eq!(Composition::from_json(&c.to_json()).unwrap(), c);
        let compact = c.to_json_compact();
        assert_eq!(Composition::from_json(&compact).unwrap(), c, "the compact form reads back the same");
        assert!(compact.len() < c.to_json().len() && !compact.contains('\n'));
    }

    use super::*;

    /// A clip's dial goes on driving the clip's own effect in a copied layer and in an imported bank.
    #[test]
    fn a_clips_dials_follow_its_effects_into_a_copy() {
        let mut c = Composition { next_id: 1000, ..Default::default() };
        let fx = EffectState { id: 501, effect: "invert".into(), enabled: true, values: vec![], mix: 1.0, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 };
        let dial = crate::MacroDial { targets: vec![crate::Binding::new(crate::ControlTarget::EffectMix(501))], ..Default::default() };
        let clip = Clip { id: 50, source: SourceSpec::Generator("plasma".into()), effects: vec![fx.clone()], dials: vec![dial], ..Default::default() };
        c.layers.push(LayerState { id: 1, clips: vec![clip], active_clip: Some(50), clip_effects: vec![fx], clip_effects_from: crate::EffectsOwner::Clip(50), ..Default::default() });
        let copy = c.adopt_layer(c.layers[0].clone());
        let k = &copy.clips[0];
        assert_ne!(k.effects[0].id, 501);
        assert_eq!(copy.clip_effects[0].id, k.effects[0].id, "live and saved are the same effect");
        assert_eq!(k.dials[0].targets[0].target, crate::ControlTarget::EffectMix(k.effects[0].id));
        let bank = c.export_bank(1).unwrap();
        c.import_bank(1, &bank).unwrap();
        let k = &c.layers[0].clips[0];
        assert_ne!(k.effects[0].id, 501);
        assert_eq!(k.dials[0].targets[0].target, crate::ControlTarget::EffectMix(k.effects[0].id));
    }

    #[test]
    fn a_bank_goes_out_and_comes_back_with_new_ids() {
        let mut c = Composition::default();
        c.layers.push(LayerState { id: 1, ..Default::default() });
        c.layers.push(LayerState { id: 2, ..Default::default() });
        c.layers[0].clips = vec![Clip { id: 50, name: "A".into(), source: SourceSpec::Generator("plasma".into()), ..Default::default() }, Clip::default()];
        let bank = c.export_bank(1).unwrap();
        assert_eq!(c.import_bank(2, &bank), Ok(1));
        assert_eq!(c.layers[1].clips.len(), 2);
        assert_eq!(c.layers[1].clips[0].name, "A");
        assert_ne!(c.layers[1].clips[0].id, 50, "fresh id");
        assert!(c.import_bank(2, "{}").is_err());
    }

    #[test]
    fn clips_share_out_over_the_layers() {
        let mut c = Composition::default();
        for id in 1..=3 {
            c.layers.push(LayerState { id, ..Default::default() });
        }
        c.layers[0].voices = VoiceMode::NextLayer;
        c.layers[0].clips = vec![Clip { id: 50, name: "Kick".into(), source: SourceSpec::Generator("plasma".into()), ..Default::default() }];
        let played: Vec<u64> = (0..4)
            .map(|_| {
                c.press_clip(1, 0, 0.0);
                c.layers.iter().filter(|l| l.active_clip == Some(50)).map(|l| l.id).last().unwrap()
            })
            .collect();
        assert_eq!(&played[..3], &[1, 2, 3], "each on the next layer");
        // Free: layer 1 stops, so it's the one picked.
        for l in &mut c.layers {
            l.active_clip = None;
        }
        c.layers[0].voices = VoiceMode::NextFree;
        c.layers[0].playing = false;
        c.layers[0].voice_turn = 1;
        c.press_clip(1, 0, 0.0);
        assert_eq!(c.layers[0].active_clip, Some(50), "the free layer");
    }
}

#[cfg(test)]
mod media_memory_tests {
    use super::*;

    #[test]
    fn a_movie_comes_back_with_its_settings() {
        let mut c = Composition::default();
        let movie = SourceSpec::Movie { name: "a.mp4".into(), path: Some("/x/a.mp4".into()) };
        c.add_media("a.mp4", "/x/a.mp4");
        let id = c.add_layer().id;
        c.set_layer_source(id, movie.clone(), Vec::new(), String::new(), 0.0);
        c.layers[0].rate = 0.5;
        c.layers[0].direction = crate::PlayDirection::PingPong;
        c.layers[0].muted = true;
        c.remember_media_settings();
        // Into a clip slot elsewhere: the clip keeps those settings.
        let other = c.add_layer().id;
        c.place_clips(other, 0, vec![("a.mp4".into(), movie.clone())]);
        let clip = &c.layers.iter().find(|l| l.id == other).unwrap().clips[0];
        assert_eq!(clip.own.as_ref().map(|s| (s.rate, s.direction)), Some((0.5, crate::PlayDirection::PingPong)));
        assert!(clip.muted);
        // Straight onto a fresh layer: the layer takes them.
        let third = c.add_layer().id;
        c.set_layer_source(third, movie, Vec::new(), String::new(), 0.0);
        assert_eq!(c.layers.iter().find(|l| l.id == third).unwrap().rate, 0.5);
    }

    #[test]
    fn a_movie_doesnt_bring_back_effects() {
        let mut c = Composition::default();
        let movie = SourceSpec::Movie { name: "a.mp4".into(), path: Some("/x/a.mp4".into()) };
        c.add_media("a.mp4", "/x/a.mp4");
        let id = c.add_layer().id;
        c.set_layer_source(id, movie.clone(), Vec::new(), String::new(), 0.0);
        c.layers[0].effects.push(crate::EffectState { id: 9, effect: "kaleido".into(), enabled: true, values: Vec::new(), mix: 1.0, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 });
        c.remember_media_settings();
        // (An older save that did remember them.)
        c.media_bin[0].settings.as_mut().unwrap().effects = c.layers[0].effects.clone();
        c.media_bin[0].settings.as_mut().unwrap().with_effects = true;
        let other = c.add_layer().id;
        c.place_clips(other, 0, vec![("a.mp4".into(), movie.clone())]);
        c.press_clip(other, 0, 0.0);
        assert!(c.layers.iter().find(|l| l.id == other).unwrap().effects.is_empty());
        let third = c.add_layer().id;
        c.set_layer_source(third, movie, Vec::new(), String::new(), 0.0);
        assert!(c.layers.iter().find(|l| l.id == third).unwrap().effects.is_empty());
    }

    #[test]
    fn media_uses_count_layers_and_clips() {
        let mut c = Composition::default();
        let movie = SourceSpec::Movie { name: "a.mp4".into(), path: Some("/x/a.mp4".into()) };
        let id = c.add_layer().id;
        c.set_layer_source(id, movie.clone(), Vec::new(), String::new(), 0.0);
        c.place_clips(id, 0, vec![("a".into(), movie.clone()), ("a again".into(), movie)]);
        let uses = c.media_uses();
        assert_eq!(uses.get("/x/a.mp4"), Some(&3));
        assert_eq!(uses.get("/x/b.mp4"), None);
    }

    #[test]
    fn jump_steps_in_beats_or_seconds() {
        let mut l = LayerState::default();
        l.jump = 2.0;
        // 2 beats at 120 BPM, normal speed = 1 s of movie; at half speed, half that.
        assert!((l.jump_secs(Some(10.0), 120.0) - 1.0).abs() < 1e-9);
        l.rate = 0.5;
        assert!((l.jump_secs(Some(10.0), 120.0) - 0.5).abs() < 1e-9);
        l.jump_in_seconds = true;
        assert_eq!(l.jump_secs(Some(10.0), 120.0), 2.0);
    }
}

#[cfg(test)]
mod mute_tests {
    use super::*;

    #[test]
    fn muting_a_layer_or_its_playing_clip_silences_it() {
        let mut c = Composition::default();
        let layer = c.add_layer();
        layer.clips = vec![Clip { id: 9, ..Default::default() }];
        layer.active_clip = Some(9);
        let l = c.layers[0].clone();
        assert!(c.sound_gain(&l) > 0.0);
        c.layers[0].muted = true;
        let l = c.layers[0].clone();
        assert_eq!(c.sound_gain(&l), 0.0);
        c.layers[0].muted = false;
        c.layers[0].clips[0].muted = true;
        let l = c.layers[0].clone();
        assert_eq!(c.sound_gain(&l), 0.0, "the playing clip is muted");
        c.layers[0].active_clip = None;
        let l = c.layers[0].clone();
        assert!(c.sound_gain(&l) > 0.0, "another clip plays with sound");
        c.sound_muted = true;
        assert_eq!(c.sound_gain(&l), 0.0, "mute all silences every layer");
    }
}

#[cfg(test)]
mod format_tests {
    use super::*;

    #[test]
    fn projects_carry_their_format() {
        let json = Composition::default().to_json();
        assert!(json.contains(&format!("\"version\": {FORMAT}")));
        let old = json.replace(&format!("\"version\": {FORMAT}"), "\"version\": 0");
        assert_eq!(Composition::from_json(&old).unwrap().version, FORMAT, "old files are brought up to date");
        let newer = json.replace(&format!("\"version\": {FORMAT}"), &format!("\"version\": {}", FORMAT + 1));
        let c = Composition::from_json(&newer).unwrap();
        assert!(c.made_by_newer());
        // Saved here, it's written as this format.
        assert!(c.to_json().contains(&format!("\"version\": {FORMAT}")));
    }

    #[test]
    fn share_out_is_off_on_windows_by_default() {
        let c = Composition::default();
        assert_eq!(c.share_out(), !cfg!(windows));
    }
}

/// The largest "id" anywhere in a saved project (fixed ids like MASTER's, at the top of the range, left out).
fn largest_id(v: &serde_json::Value) -> u64 {
    match v {
        serde_json::Value::Object(map) => map
            .iter()
            .map(|(k, v)| {
                let own = if k == "id" { v.as_u64().filter(|id| *id < u64::MAX / 2).unwrap_or(0) } else { 0 };
                own.max(largest_id(v))
            })
            .max()
            .unwrap_or(0),
        serde_json::Value::Array(items) => items.iter().map(largest_id).max().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod id_tests {
    use super::*;

    /// Many folder files at once: new ones join (once), known ones take their folder, the same as one by one.
    #[test]
    fn folder_files_join_in_one_go() {
        let mut c = Composition::default();
        c.add_folder_media("a.mov", "/f/a.mov", "/f");
        let found: Vec<(String, String, String)> = ["a.mov", "b.mov", "b.mov", "c.png"].iter().map(|n| (n.to_string(), format!("/f/{n}"), "/g".to_string())).collect();
        assert_eq!(c.add_folder_media_many(&found), vec![1, 2]);
        assert_eq!(c.media_bin.iter().map(|m| (m.path.as_str(), m.folder.as_str())).collect::<Vec<_>>(), [("/f/a.mov", "/g"), ("/f/b.mov", "/g"), ("/f/c.png", "/g")]);
    }

    /// A file whose id counter is behind its ids: new layers and effects never take an id that's in use.
    #[test]
    fn a_low_id_counter_moves_past_the_files_ids() {
        let mut c = Composition::default();
        c.next_id = 500;
        let l = c.add_layer();
        l.effects.push(EffectState { id: 900, effect: "x".into(), enabled: true, values: Vec::new(), mix: 1.0, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 });
        let mut text: serde_json::Value = serde_json::from_str(&c.to_json()).unwrap();
        text["next_id"] = 1.into();
        let back = Composition::from_json(&text.to_string()).unwrap();
        assert_eq!(back.next_id, 901);
        // A right counter stays as it is.
        c.next_id = 1000;
        assert_eq!(Composition::from_json(&c.to_json()).unwrap().next_id, 1000);
    }
}

#[cfg(test)]
mod venue_tests {
    use super::*;

    #[test]
    fn a_venue_comes_back_with_fresh_ids() {
        let mut a = Composition::default();
        a.ensure_outputs();
        let sid = a.new_id();
        a.outputs[0].mapping.add_surface(sid);
        let mid = a.new_id();
        a.outputs[0].mapping.add_mask(mid).feather = 0.05;
        let json = a.venue_json();
        let mut b = Composition::default();
        for _ in 0..10 {
            b.new_id();
        }
        b.apply_venue(&json).unwrap();
        assert_eq!(b.outputs.len(), 1);
        assert_eq!(b.outputs[0].mapping.masks[0].feather, 0.05);
        let ids = [b.outputs[0].id, b.outputs[0].mapping.surfaces[0].id, b.outputs[0].mapping.masks[0].id];
        assert!(ids.iter().all(|i| *i >= 10), "renumbered past b's ids: {ids:?}");
        // An existing output keeps its id (its projector window stays open).
        let mut c = Composition::default();
        c.ensure_outputs();
        let before = c.outputs[0].id;
        c.apply_venue(&json).unwrap();
        assert_eq!(c.outputs[0].id, before);
        assert!(b.apply_venue("{}").is_err());
    }

    /// A mask attached to a slice, slices in a group (in a group) and a "show only" set still point at the right
    /// things after the recall renumbers them.
    #[test]
    fn a_venue_keeps_what_points_at_its_slices() {
        let mut a = Composition::default();
        a.ensure_outputs();
        let sid = a.new_id();
        let mid = a.new_id();
        let (outer, inner) = (a.new_id(), a.new_id());
        let m = &mut a.outputs[0].mapping;
        m.add_surface(sid).group = Some(inner);
        let mask = m.add_mask(mid);
        mask.attached = Some(sid);
        mask.group = Some(inner);
        m.groups.push(crate::mapping::SliceGroup { id: outer, ..Default::default() });
        m.groups.push(crate::mapping::SliceGroup { id: inner, parent: Some(outer), ..Default::default() });
        m.solo_sets.push(("Front".into(), vec![sid, mid]));
        let json = a.venue_json();
        let mut b = Composition::default();
        for _ in 0..50 {
            b.new_id();
        }
        b.apply_venue(&json).unwrap();
        let m = &b.outputs[0].mapping;
        let (s, k) = (&m.surfaces[0], &m.masks[0]);
        assert!(s.id >= 50 && k.id >= 50);
        assert_eq!(k.attached, Some(s.id), "the mask stays on its slice");
        let inner = m.groups.iter().find(|g| g.parent.is_some()).unwrap();
        let outer = m.groups.iter().find(|g| g.parent.is_none()).unwrap();
        assert_eq!(inner.parent, Some(outer.id));
        assert!(inner.id >= 50 && outer.id >= 50);
        assert_eq!((s.group, k.group), (Some(inner.id), Some(inner.id)));
        assert_eq!(m.solo_sets[0].1, vec![s.id, k.id]);
    }
}

#[cfg(test)]
mod adopt_tests {
    use super::*;

    #[test]
    fn adopted_layers_get_fresh_ids_everywhere() {
        let mut comp = Composition::starter();
        let mut layer = comp.layers[0].clone();
        layer.effects = vec![comp.new_effect("invert").unwrap(), comp.new_effect("blur").unwrap()];
        layer.clips = vec![Clip { id: 7, ..Default::default() }];
        let before: Vec<u64> = comp.layers.iter().map(|l| l.id).collect();
        let copy = comp.adopt_layer(layer.clone());
        assert!(!before.contains(&copy.id));
        assert!(copy.effects.iter().zip(&layer.effects).all(|(a, b)| a.id != b.id));
        assert_ne!(copy.clips[0].id, 7);
        assert_eq!(copy.effects.len(), 2);
    }

    #[test]
    fn place_clips_fills_a_row_and_grows_the_grid() {
        let mut comp = Composition::default();
        let id = comp.add_layer().id;
        let items: Vec<_> = (0..10).map(|i| (format!("m{i}"), SourceSpec::Movie { name: format!("m{i}.mov"), path: Some(format!("/m{i}.mov")) })).collect();
        assert_eq!(comp.place_clips(id, 3, items), 10);
        let l = &comp.layers[0];
        assert!(l.clips[..3].iter().all(|c| c.is_empty()));
        assert_eq!(l.clips[12].name, "m9");
        assert_eq!(comp.clip_columns, 13);
        assert_ne!(l.clips[3].id, l.clips[4].id);
    }
}

#[cfg(test)]
#[test]
fn a_packed_show_takes_the_shaders_its_fades_go_through() {
    let mut comp = Composition::default();
    comp.add_layer().transition_effect = "isf:mine".into();
    comp.launch.transition_effect = "custom:new_layers".into();
    let ids = comp.used_shader_ids();
    assert!(ids.contains(&"isf:mine".to_string()) && ids.contains(&"custom:new_layers".to_string()), "{ids:?}");
}

/// A project says which look saved it last, whoever opened it before.
#[cfg(test)]
#[test]
fn a_project_says_which_look_saved_it() {
    for before in [None, Some("new".to_string())] {
        let text = Composition { look: before, ..Default::default() }.to_json();
        let back = Composition::from_json(&text).unwrap();
        assert!(back.look.as_deref() == LOOK && !back.from_other_look());
        assert_eq!(text.contains("\"look\""), LOOK.is_some());
    }
}

/// A project from a Phosphor with more effects (the new look has some of its own) opens, and saved here it still has
/// them with their settings: whoever goes back and forth between the two loses nothing.
#[cfg(test)]
#[test]
fn an_effect_not_known_here_stays_in_the_project() {
    let mut comp = Composition::default();
    let fx = EffectState { id: 9, effect: "from_a_later_phosphor".into(), enabled: true, values: vec![0.25, 0.75], mix: 0.5, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 };
    comp.layers.push(LayerState { id: 1, source: SourceSpec::Generator("also_later".into()), generator_values: vec![0.4], effects: vec![fx], ..Default::default() });
    let back = Composition::from_json(&Composition::from_json(&comp.to_json()).unwrap().to_json()).unwrap();
    let l = &back.layers[0];
    assert_eq!((l.source.clone(), l.generator_values.as_slice()), (SourceSpec::Generator("also_later".into()), &[0.4][..]));
    assert_eq!((l.effects[0].effect.as_str(), l.effects[0].values.as_slice(), l.effects[0].mix), ("from_a_later_phosphor", &[0.25, 0.75][..], 0.5));
}
