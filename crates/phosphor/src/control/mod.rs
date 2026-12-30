//! External control: MIDI (every input port) and OSC (UDP) in, with learn mode, applied to any
//! parameter each frame. The OSC port is advertised over Zeroconf (`_osc._udp`) so TouchOSC and
//! similar apps discover Phosphor by name.

use std::collections::HashMap;
use std::sync::mpsc;

use phosphor_engine::{AppControl, Choice, Composition, ControlMap, ControlSource, ControlTarget, EffectState, shaders};

/// Controller actions the composition can't carry out by itself; the app handles them.
#[derive(Clone, Debug, PartialEq)]
pub enum Deferred {
    Clip(u64, usize),
    /// A clip pad / key was let go (flash and piano clips react).
    ClipRelease(u64, usize),
    Column(usize),
    /// Value 0..1, or `FLIP` to toggle an on/off control.
    App(AppControl, f32),
    /// Jump a layer's movie to this fraction of its length.
    Scrub(u64, f32),
    /// Jump a layer's movie one step back / forward.
    Jump(u64, bool),
    /// Run a menu action (`ControlTarget::Menu`; its name, `menu::action_key`).
    Menu(String),
    /// Press a button on screen (`ControlTarget::Button`).
    Button(u64),
    /// Move a slider on screen to 0..1 of its range (`ControlTarget::Slider`).
    Slider(u64, f32),
    /// Switch an output to this layout (`ControlTarget::Layout`).
    Layout(u64),
    /// Stop a layer's clip (`MASTER_ID` = every layer's).
    Stop(u64),
    /// Make a layer the selected one.
    Select(u64),
}

/// Sent instead of a value when a pad or key press should flip an on/off control.
pub const FLIP: f32 = -1.0;

/// Pads and keys send press (1) / release (0); on/off targets toggle on press instead of following.
fn momentary(source: &ControlSource) -> bool {
    source.is_momentary()
}

fn is_toggle(comp: &Composition, target: &ControlTarget) -> bool {
    match target {
        ControlTarget::LayerEnabled(_) | ControlTarget::EffectEnabled(_) | ControlTarget::LayerFxBypass(_) | ControlTarget::SliceEnabled(_) | ControlTarget::MaskEnabled(_) | ControlTarget::MaskInvert(_) => true,
        ControlTarget::App(a) => a.is_toggle(),
        ControlTarget::Surface(id) => comp.surface.widget(*id).is_some_and(|w| w.kind == phosphor_engine::WidgetKind::Toggle),
        _ => false,
    }
}

/// Does a key on `target` work as a switch between two values (a fader, a level, a setting), unless its link says
/// "only while held"? Not on/off controls (they flip), presses (clips, columns, looks) or a surface button (it follows
/// the finger).
pub(crate) fn switches_value(comp: &Composition, target: &ControlTarget) -> bool {
    match target {
        ControlTarget::Slider { .. } => true,
        ControlTarget::LaserLook { .. } | ControlTarget::Layout(_) => false,
        ControlTarget::Surface(id) if comp.surface.widget(*id).is_some_and(|w| w.kind == phosphor_engine::WidgetKind::Button) => false,
        t => !is_toggle(comp, t) && get_target(comp, t).is_some(),
    }
}

/// Controls that only know "pressed" (a clip, a column, an on/off switch): any hit of a pad is a press, however soft.
fn takes_a_press(comp: &Composition, target: &ControlTarget) -> bool {
    is_toggle(comp, target)
        || match target {
            ControlTarget::LayerScrub(_) | ControlTarget::Slider { .. } => false,
            ControlTarget::LaserLook { .. } | ControlTarget::Layout(_) => true,
            t => get_target(comp, t).is_none(),
        }
}

/// The app-wide controls whose values the app keeps outside the project, filled once a frame (`State::share_app_values`)
/// so they can be read like any other: keyed on the timeline, followed, sent out, shown on controllers.
static APP_VALUES: std::sync::Mutex<Vec<(phosphor_engine::AppControl, f32)>> = std::sync::Mutex::new(Vec::new());

pub fn set_app_values(now: Vec<(phosphor_engine::AppControl, f32)>) {
    if let Ok(mut v) = APP_VALUES.lock() {
        *v = now;
    }
}

pub(crate) fn app_value(a: phosphor_engine::AppControl) -> Option<f32> {
    APP_VALUES.lock().ok()?.iter().find(|(x, _)| *x == a).map(|(_, v)| *v)
}

/// What a controller should show for `target` at `v`: the input that would set exactly that (limits, range and value
/// effects undone). None when an effect can't be undone (a formula, a drawn curve): better silent than wrong.
pub(crate) fn shown_on_controller(comp: &Composition, map: &ControlMap, v: f32) -> Option<f32> {
    use phosphor_engine::ValueFx as F;
    if momentary(&map.source) && is_toggle(comp, &map.target) {
        return Some(map.range.unapply(v));
    }
    let v = match comp.control_prefs.limits_of(&map.target) {
        Some((lo, hi)) if hi - lo > 1e-6 => ((v - lo) / (hi - lo)).clamp(0.0, 1.0),
        Some(_) => return None,
        None => v,
    };
    let mut v = map.range.unapply(v);
    for fx in map.fx.iter().rev() {
        match fx {
            F::Curve(p) if *p > 0.0 => v = v.clamp(0.0, 1.0).powf(1.0 / p),
            F::Formula(_) | F::Lookup(_) | F::Repeat(_) => return None,
            _ => {}
        }
    }
    Some(v)
}

fn toggled(current: bool, v: f32) -> bool {
    if v == FLIP { !current } else { v > 0.5 }
}

/// Messages of one pad or endless knob taken in one frame.
const MAX_ROUNDS: usize = 64;

pub const DEFAULT_OSC_PORT: u16 = 8000;
/// Where controllers listen for feedback (TouchOSC's default receive port).
pub const DEFAULT_FEEDBACK_PORT: u16 = 9000;
/// Feedback is checked this often (seconds); only changed values are sent.
const FEEDBACK_EVERY: f64 = 0.05;
/// OSC senders heard from within this long get feedback (seconds).
const FEEDBACK_SENDER_TTL: u64 = 600;

#[derive(Clone, Debug)]
pub struct Incoming {
    pub source: ControlSource,
    /// Normalized 0..1.
    pub value: f32,
}

/// For a color's red setting (an effect's or generator's "… R" with "… G", "… B" after it): its green and blue.
pub fn colour_siblings(comp: &Composition, target: &ControlTarget) -> Option<[ControlTarget; 2]> {
    let (desc, index, make): (&phosphor_engine::shaders::ShaderDesc, usize, Box<dyn Fn(usize) -> ControlTarget>) = match *target {
        ControlTarget::EffectParam { effect, index } => {
            let fx = comp.all_effects().find(|e| e.id == effect)?;
            (phosphor_engine::shaders::effect(&fx.effect)?, index, Box::new(move |i| ControlTarget::EffectParam { effect, index: i }))
        }
        ControlTarget::GeneratorParam { layer, index } => {
            let phosphor_engine::SourceSpec::Generator(g) = &comp.layers.iter().find(|l| l.id == layer)?.source else { return None };
            (phosphor_engine::shaders::generator(g)?, index, Box::new(move |i| ControlTarget::GeneratorParam { layer, index: i }))
        }
        _ => return None,
    };
    // "Tint R, Tint G, Tint B" (ISF colors) or "Red, Green, Blue" (with any name in front).
    let p = &desc.params;
    let name = p.get(index)?.name;
    let next = |k: usize, want: String| p.get(index + k).is_some_and(|q| q.name == want);
    let ok = if let Some(base) = name.strip_suffix(" R") {
        next(1, format!("{base} G")) && next(2, format!("{base} B"))
    } else if let Some(base) = name.strip_suffix("Red") {
        next(1, format!("{base}Green")) && next(2, format!("{base}Blue"))
    } else {
        false
    };
    ok.then(|| [make(index + 1), make(index + 2)])
}

/// An OSC sender seen on the network.
#[derive(Clone, Debug)]
pub struct OscSender {
    pub ip: String,
    pub count: u64,
    pub last_address: String,
    pub last_seen: web_time::Instant,
    /// Has used a built-in /phosphor/… address (its layout follows Phosphor's own addresses).
    pub uses_builtin: bool,
}

/// Who's talking to us, shared with the listener threads.
#[derive(Default)]
pub struct Activity {
    pub osc: std::collections::BTreeMap<String, OscSender>,
    pub osc_blocked: std::collections::BTreeSet<String>,
    pub midi_seen: std::collections::HashMap<String, web_time::Instant>,
}

/// MIDI clock and transport messages.
#[derive(Clone, Copy, Debug)]
pub enum ClockEvent {
    /// MIDI timecode quarter frame (its data byte).
    Quarter(u8),
    Tick,
    Start,
    Continue,
    Stop,
}


/// Device names that appeared and disappeared between two lists.
pub(crate) fn device_changes(had: &[String], now: &[String]) -> (Vec<String>, Vec<String>) {
    let came = now.iter().filter(|n| !had.contains(n)).cloned().collect();
    let went = had.iter().filter(|n| !now.contains(n)).cloned().collect();
    (came, went)
}
/// Words for a Learn of `source` onto `target` when that input already moves other controls (a clash), else None.
pub fn also_moves(comp: &Composition, source: &ControlSource, target: &ControlTarget) -> Option<String> {
    let others: Vec<String> = comp.control_maps.iter().filter(|m| m.enabled && m.source == *source && m.target != *target).map(|m| target_label(comp, &m.target)).collect();
    if others.is_empty() {
        return None;
    }
    let text = format!("{} also moves {} (one input, several controls: see MIDI / OSC › Mappings)", source.label(), others.join(", "));
    log::info!("mapping clash: {text}");
    Some(text)
}

/// A message of ours that comes back this soon is an echo, and how many are remembered (`ControlHub::came_back`).
#[cfg(not(target_arch = "wasm32"))]
const ECHO_WITHIN: std::time::Duration = std::time::Duration::from_millis(100);
#[cfg(not(target_arch = "wasm32"))]
const MIDI_SENT_LEN: usize = 512;

pub struct ControlHub {
    rx: mpsc::Receiver<Incoming>,
    tx: mpsc::Sender<Incoming>,
    clock_rx: mpsc::Receiver<(ClockEvent, web_time::Instant)>,
    clock_tx: mpsc::Sender<(ClockEvent, web_time::Instant)>,
    /// OSC messages that carry text: (address, the words), for text layers.
    text_rx: mpsc::Receiver<(String, String)>,
    text_tx: mpsc::Sender<(String, String)>,
    /// Queries, nudges and menu picks on built-in OSC addresses (`ask`).
    ask_rx: mpsc::Receiver<ask::OscAsk>,
    ask_tx: mpsc::Sender<ask::OscAsk>,
    /// Incoming MIDI clock (tempo and beat position); the app's clock follows it.
    pub midi_clock: crate::clock::MidiClock,
    /// MIDI timecode in (cue list).
    pub mtc: crate::clock::Mtc,
    /// Connected (enabled) MIDI inputs.
    pub midi_ports: Vec<String>,
    /// Every MIDI input on the system, enabled or not.
    pub midi_all: Vec<String>,
    /// MIDI inputs switched off in the Devices panel.
    pub midi_disabled: std::collections::BTreeSet<String>,
    /// The MIDI devices on the system, from a watcher thread, each list with whether it's a change: a controller
    /// unplugged and plugged back (a USB hub dropping it) is reopened by itself.
    #[cfg(not(target_arch = "wasm32"))]
    midi_watch: Option<mpsc::Receiver<(Vec<String>, bool)>>,
    /// MIDI connections being made on another thread after a device came or went: (what changed, the connections).
    #[cfg(not(target_arch = "wasm32"))]
    midi_reopen: Option<mpsc::Receiver<(String, native::MidiSet)>>,
    /// MIDI isn't open yet: it waits for the sound system (`sound_system::midi_may_open`).
    #[cfg(not(target_arch = "wasm32"))]
    midi_waits: bool,
    /// MIDI being opened on another thread (at the start, or after "reconnect").
    #[cfg(not(target_arch = "wasm32"))]
    midi_opening: Option<mpsc::Receiver<native::MidiSet>>,
    /// Another try at the devices that couldn't be opened, and when it began.
    #[cfg(not(target_arch = "wasm32"))]
    midi_retry: Option<(std::time::Instant, mpsc::Receiver<native::MidiSet>)>,
    pub activity: std::sync::Arc<std::sync::Mutex<Activity>>,
    pub osc_port: u16,
    /// More ports to listen on (apps that only send to their own port).
    pub osc_extra_ports: Vec<u16>,
    pub osc_status: String,
    pub local_ip: Option<String>,
    pub last: Option<Incoming>,
    /// Target waiting for the next message to bind to.
    pub learning: Option<ControlTarget>,
    /// Said once after a Learn whose input already moved something else (taken by the app for its notice).
    pub learn_clash: Option<String>,
    /// The layer selected in the app (set each frame): what `/phosphor/selected/layer/…` addresses reach.
    pub selected_layer: Option<u64>,
    /// Controls on screen last frame (for mappings that only work while theirs is showing).
    pub shown: Option<std::collections::HashSet<ControlTarget>>,
    /// Listen: catch the next input (any knob, pad, key or OSC message) into `heard`.
    pub listen_source: bool,
    pub heard: Option<ControlSource>,
    /// Clip/column launches and app-wide controls from controllers, for the app to carry out.
    pub triggers: Vec<Deferred>,
    /// Send current values back to controllers (OSC to every recent sender on `feedback_port`, MIDI to the
    /// outputs of the same devices) so faders, encoders and LEDs follow changes made anywhere else.
    pub feedback: bool,
    pub feedback_port: u16,
    /// "Send every change": the "host:port" every control's changes go to on their built-in addresses ("" = off).
    pub send_all: String,
    all_sent: HashMap<String, f32>,
    next_send_all: f64,
    /// Faders and knobs only change a value once they reach it (no jump when the hardware is elsewhere).
    pub soft_takeover: bool,
    /// How close (0..1 of the range) a fader must come to count as having reached the value.
    pub pickup_near: f32,
    /// Soft takeover glides the value to the fader instead of waiting for the fader to reach it.
    pub takeover_glide: bool,
    /// Pads mapped to clips light up: the note velocity for an empty slot, a loaded clip and a playing one (grid
    /// controllers pick a color by velocity).
    pub clip_lights: [u8; 3],
    /// MIDI clock goes out to this MIDI output ("" = none).
    pub clock_out_port: String,
    #[cfg(not(target_arch = "wasm32"))]
    clock_out: Option<clock_out::ClockOut>,
    /// Why clock out isn't going out (the device isn't there…).
    pub clock_out_error: Option<String>,
    /// MIDI timecode goes out to this MIDI output ("" = none): the show clock, or the time of day.
    pub mtc_out_port: String,
    pub mtc_time_of_day: bool,
    #[cfg(not(target_arch = "wasm32"))]
    mtc_out: Option<mtc_out::MtcOut>,
    pub mtc_out_error: Option<String>,
    /// LTC (timecode as audio) out on this pair of the sound output's channels (None = off); same time as MTC out.
    pub ltc_out_pair: Option<u8>,
    /// The last messages that came in, newest last (the MIDI / OSC monitor): when, from what, value.
    pub recent: std::collections::VecDeque<(web_time::Instant, ControlSource, f32)>,
    /// The monitor is paused (messages still work; the list stops moving).
    pub monitor_paused: bool,
    pickups: HashMap<String, Pickup>,
    /// Dead band: the last value each mapping let through.
    passed: HashMap<String, f32>,
    /// Keys and pads that work as a switch on a value (`ControlMap::held` off), while they're down: where the value
    /// was, and where the press put it.
    switched: HashMap<String, (f32, f32)>,
    /// Smoothed mappings on their way to a new value.
    glides: HashMap<String, Glide>,
    /// Moves waiting for their Delay: (when, target, value, smoothing seconds).
    delayed: Vec<(f32, ControlTarget, f32, f32)>,
    /// This frame's messages. The first list has the last value of every input; a pad, key or endless knob heard more
    /// than once gets each message, in order, in the lists after it (a quick tap is a press and a release).
    fresh: Vec<HashMap<ControlSource, f32>>,
    /// Last value sent to (or received from) each controller input: only changes go out, nothing echoes back.
    sent: HashMap<ControlSource, f32>,
    /// MIDI just sent out, by control: a virtual cable (IAC, loopMIDI) hands it straight back (`came_back`).
    #[cfg(not(target_arch = "wasm32"))]
    midi_sent: std::collections::VecDeque<(web_time::Instant, [u8; 3])>,
    feedback_ips: Vec<String>,
    next_feedback: f64,
    /// Control Surface OSC out: what each widget last sent.
    surface_sent: HashMap<u64, Vec<f32>>,
    /// Sends (`Composition::control_sends`): the value each last went out at.
    sends_sent: HashMap<String, f32>,
    #[cfg(not(target_arch = "wasm32"))]
    backend: native::Backend,
    /// OSC Query server (browse every address), with when it last got the project's controls.
    #[cfg(not(target_arch = "wasm32"))]
    pub oscquery: Option<oscquery::Server>,
    next_query: f64,
    /// DMX in (Art-Net / sACN) while it's switched on.
    #[cfg(not(target_arch = "wasm32"))]
    dmx_listener: Option<crate::dmx_in::DmxListener>,
    /// sACN universes DMX in listens to (1 to this); a change restarts the listener (`set_dmx_in_universes`).
    pub dmx_in_universes: u16,
    /// An Arduino board (Firmata) while one is chosen.
    #[cfg(not(target_arch = "wasm32"))]
    arduino: Option<crate::arduino::Arduino>,
    /// Stream Decks while switched on.
    #[cfg(not(target_arch = "wasm32"))]
    stream_deck: Option<crate::streamdeck::Decks>,
    /// "Scripts and AI tools": `Phosphor ctl` and AI assistants (`Phosphor --mcp`) may drive this Phosphor.
    scripts: bool,
}

/// The most sACN universes DMX in listens to.
pub const DMX_IN_MAX_UNIVERSES: u16 = 256;

/// Controller settings kept between launches.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ControlSettings {
    pub osc_port: u16,
    pub osc_extra_ports: Vec<u16>,
    pub feedback: bool,
    pub feedback_port: u16,
    pub soft_takeover: bool,
    pub pickup_near: f32,
    pub takeover_glide: bool,
    pub clip_lights: [u8; 3],
    pub clock_out_port: String,
    pub mtc_out_port: String,
    pub mtc_time_of_day: bool,
    pub ltc_out_pair: Option<u8>,
    /// Listen for DMX (Art-Net / sACN) from a lighting desk as controller input.
    pub dmx_in: bool,
    /// sACN universes DMX in listens to: 1 to this.
    pub dmx_in_universes: u16,
    /// An Arduino board's USB port ("" = none).
    pub arduino_port: String,
    /// Use an Elgato Stream Deck (keys as input, key pictures as feedback).
    pub stream_deck: bool,
    /// Every control's changes go out as OSC to this "host:port" on their built-in addresses ("" = off).
    pub send_all: String,
    /// The command line (`Phosphor ctl`) and AI assistants (`Phosphor --mcp`) may drive Phosphor (on unless switched off).
    pub scripts: bool,
    /// MIDI devices switched off, and addresses whose OSC is refused (Devices panel).
    pub midi_disabled: std::collections::BTreeSet<String>,
    pub osc_blocked: std::collections::BTreeSet<String>,
}

impl Default for ControlSettings {
    fn default() -> Self {
        Self { osc_port: DEFAULT_OSC_PORT, osc_extra_ports: Vec::new(), feedback: true, feedback_port: DEFAULT_FEEDBACK_PORT, soft_takeover: true, pickup_near: PICKUP_NEAR, takeover_glide: false, clip_lights: CLIP_LIGHTS[0].1, clock_out_port: String::new(), mtc_out_port: String::new(), mtc_time_of_day: false, ltc_out_pair: None, dmx_in: false, dmx_in_universes: 32, arduino_port: String::new(), stream_deck: false, send_all: String::new(), scripts: true, midi_disabled: Default::default(), osc_blocked: Default::default() }
    }
}

/// Soft takeover for one mapping: has the controller caught the value, and what it last set.
#[derive(Clone, Copy, Default)]
struct Pickup {
    caught: bool,
    /// The controller's last value (mapped to the target's range), to see it pass the current value.
    last_in: Option<f32>,
    /// What this mapping last set the target to (if the target is different now, something else moved it).
    last_set: Option<f32>,
}

/// A smoothed value gliding from `from` to `to` over `secs` (app seconds from `start`).
struct Glide {
    target: ControlTarget,
    from: f32,
    to: f32,
    start: f32,
    secs: f32,
    ease: phosphor_engine::FadeEase,
}

/// Messages the MIDI / OSC monitor keeps.
pub(crate) const MONITOR_LEN: usize = 200;
/// Values remembered per address at most (`sent`).
const SENT_LEN: usize = 4096;

/// Ready-made clip pad colors (empty, loaded, playing velocities) for common grid controllers.
pub(crate) const CLIP_LIGHTS: [(&str, [u8; 3]); 2] = [("Launchpad / APC mini mk2", [0, 13, 21]), ("APC mini (first)", [0, 5, 1])];

/// Within this of the current value (0..1), a fader counts as caught (the default; `pickup_near`).
pub(crate) const PICKUP_NEAR: f32 = 0.03;

/// Soft takeover's glide (`takeover_glide`): how long the value takes to reach the fader.
const TAKEOVER_GLIDE_SECS: f32 = 0.3;

impl ControlHub {
    /// Opens MIDI and OSC with saved settings.
    pub fn with_settings(s: ControlSettings) -> Self {
        let mut hub = Self::new_unopened();
        hub.osc_port = s.osc_port;
        hub.osc_extra_ports = s.osc_extra_ports;
        hub.feedback = s.feedback;
        hub.feedback_port = s.feedback_port;
        hub.soft_takeover = s.soft_takeover;
        hub.pickup_near = s.pickup_near.clamp(0.005, 0.5);
        hub.takeover_glide = s.takeover_glide;
        hub.clip_lights = s.clip_lights;
        hub.clock_out_port = s.clock_out_port;
        hub.mtc_out_port = s.mtc_out_port;
        hub.mtc_time_of_day = s.mtc_time_of_day;
        hub.ltc_out_pair = s.ltc_out_pair;
        hub.send_all = s.send_all;
        hub.set_scripts(s.scripts);
        hub.midi_disabled = s.midi_disabled;
        hub.activity.lock().unwrap().osc_blocked = s.osc_blocked;
        hub.reconnect();
        hub.dmx_in_universes = s.dmx_in_universes.clamp(1, DMX_IN_MAX_UNIVERSES);
        hub.set_dmx_in(s.dmx_in);
        hub.set_arduino(&s.arduino_port);
        hub.set_stream_deck(s.stream_deck);
        hub
    }

    pub fn settings(&self) -> ControlSettings {
        ControlSettings { osc_port: self.osc_port, osc_extra_ports: self.osc_extra_ports.clone(), feedback: self.feedback, feedback_port: self.feedback_port, soft_takeover: self.soft_takeover, pickup_near: self.pickup_near, takeover_glide: self.takeover_glide, clip_lights: self.clip_lights, clock_out_port: self.clock_out_port.clone(), mtc_out_port: self.mtc_out_port.clone(), mtc_time_of_day: self.mtc_time_of_day, ltc_out_pair: self.ltc_out_pair, dmx_in: self.dmx_in(), dmx_in_universes: self.dmx_in_universes, arduino_port: self.arduino_port(), stream_deck: self.stream_deck_on(), send_all: self.send_all.clone(), scripts: self.scripts, midi_disabled: self.midi_disabled.clone(), osc_blocked: self.activity.lock().unwrap().osc_blocked.clone() }
    }

    /// "Scripts and AI tools" on or off: the link file the command line and assistants read says so at once.
    pub fn set_scripts(&mut self, on: bool) {
        self.scripts = on;
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test) {
            crate::mcp::set_allowed(on);
        }
    }

    pub fn scripts_on(&self) -> bool {
        self.scripts
    }

    /// Connects to an Arduino board on this USB port ("" = none); its pins become controller input.
    pub fn set_arduino(&mut self, port: &str) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.arduino.as_ref().map_or("", |a| a.path.as_str()) == port {
                return;
            }
            self.arduino = None;
            if !port.is_empty() {
                match crate::arduino::Arduino::open(port, self.tx.clone()) {
                    Ok(a) => self.arduino = Some(a),
                    Err(e) => log::warn!("Arduino: {e}"),
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = port;
    }

    /// Starts / stops using Stream Decks.
    pub fn set_stream_deck(&mut self, on: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        if on != self.stream_deck.is_some() {
            self.stream_deck = on.then(|| crate::streamdeck::Decks::start(self.tx.clone()));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = on;
    }

    pub fn stream_deck_on(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.stream_deck.is_some();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// What the deck connection is doing ("Stream Deck MK.2: 15 keys", "no Stream Deck found…").
    pub fn stream_deck_status(&self) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        return self.stream_deck.as_ref().map_or_else(String::new, |d| d.status());
        #[cfg(target_arch = "wasm32")]
        String::new()
    }

    pub fn arduino_port(&self) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        return self.arduino.as_ref().map_or_else(String::new, |a| a.path.clone());
        #[cfg(target_arch = "wasm32")]
        String::new()
    }

    /// How the board is doing ("connected", "waiting for the board…", or what went wrong).
    pub fn arduino_status(&self) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        return self.arduino.as_ref().map_or_else(String::new, |a| a.status());
        #[cfg(target_arch = "wasm32")]
        String::new()
    }

    /// Starts or stops listening for DMX (Art-Net on udp/6454, sACN on udp/5568) as controller input.
    pub fn set_dmx_in(&mut self, on: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        if on != self.dmx_listener.is_some() {
            self.dmx_listener = on.then(|| crate::dmx_in::DmxListener::start(self.tx.clone(), self.dmx_in_universes));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = on;
    }

    /// Listen to sACN universes 1 to `last` (listening again now when on).
    pub fn set_dmx_in_universes(&mut self, last: u16) {
        let last = last.clamp(1, DMX_IN_MAX_UNIVERSES);
        if last == self.dmx_in_universes {
            return;
        }
        self.dmx_in_universes = last;
        if self.dmx_in() {
            self.set_dmx_in(false);
            self.set_dmx_in(true);
        }
    }

    pub fn dmx_in(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.dmx_listener.is_some();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// DMX packets heard so far (0 while not listening).
    pub fn dmx_packets(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        return self.dmx_listener.as_ref().map_or(0, |l| l.packets());
        #[cfg(target_arch = "wasm32")]
        0
    }

    /// Every DMX universe heard (DMX in), as it is now: what the DMX recorder keeps when it records what comes in.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn dmx_in_frame(&self) -> Option<std::collections::BTreeMap<u16, [u8; 512]>> {
        self.dmx_listener.as_ref().and_then(|l| l.frame())
    }

    /// A DMX port that's open and has heard nothing for a while (where a firewall may be why).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn dmx_silent_port(&self) -> Option<u16> {
        self.dmx_listener.as_ref().and_then(|l| l.silent_port())
    }

    /// What the DMX listener has heard, or why it can't listen: a line for Art-Net and one for sACN.
    pub fn dmx_status(&self) -> Vec<String> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.dmx_listener.as_ref().map_or_else(Vec::new, |l| l.status());
        #[cfg(target_arch = "wasm32")]
        Vec::new()
    }

    /// A hub for tests: values apply at once (soft takeover off; its own test turns it on).
    #[cfg(test)]
    pub fn new() -> Self {
        let mut hub = Self::new_unopened();
        hub.soft_takeover = false;
        hub.reconnect();
        hub
    }

    fn new_unopened() -> Self {
        let (tx, rx) = mpsc::channel();
        let (clock_tx, clock_rx) = mpsc::channel();
        let (text_tx, text_rx) = mpsc::channel();
        let (ask_tx, ask_rx) = mpsc::channel();
        Self {
            rx,
            tx,
            clock_rx,
            clock_tx,
            text_rx,
            text_tx,
            ask_rx,
            ask_tx,
            midi_clock: Default::default(),
            mtc: Default::default(),
            midi_ports: Vec::new(),
            midi_all: Vec::new(),
            midi_disabled: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            midi_watch: None,
            #[cfg(not(target_arch = "wasm32"))]
            midi_reopen: None,
            #[cfg(not(target_arch = "wasm32"))]
            midi_waits: false,
            #[cfg(not(target_arch = "wasm32"))]
            midi_opening: None,
            #[cfg(not(target_arch = "wasm32"))]
            midi_retry: None,
            activity: Default::default(),
            osc_port: DEFAULT_OSC_PORT,
            osc_extra_ports: Vec::new(),
            osc_status: "OSC off".into(),
            local_ip: None,
            last: None,
            learning: None,
            learn_clash: None,
            selected_layer: None,
            shown: None,
            listen_source: false,
            heard: None,
            triggers: Vec::new(),
            feedback: true,
            feedback_port: DEFAULT_FEEDBACK_PORT,
            send_all: String::new(),
            all_sent: HashMap::new(),
            next_send_all: 0.0,
            soft_takeover: true,
            pickup_near: PICKUP_NEAR,
            takeover_glide: false,
            clip_lights: CLIP_LIGHTS[0].1,
            clock_out_port: String::new(),
            mtc_out_port: String::new(),
            mtc_time_of_day: false,
            #[cfg(not(target_arch = "wasm32"))]
            mtc_out: None,
            mtc_out_error: None,
            ltc_out_pair: None,
            #[cfg(not(target_arch = "wasm32"))]
            clock_out: None,
            clock_out_error: None,
            recent: std::collections::VecDeque::new(),
            monitor_paused: false,
            pickups: HashMap::new(),
            passed: HashMap::new(),
            switched: HashMap::new(),
            glides: HashMap::new(),
            delayed: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            dmx_listener: None,
            dmx_in_universes: 32,
            #[cfg(not(target_arch = "wasm32"))]
            arduino: None,
            #[cfg(not(target_arch = "wasm32"))]
            stream_deck: None,
            scripts: true,
            fresh: Vec::new(),
            sent: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            midi_sent: Default::default(),
            feedback_ips: Vec::new(),
            next_feedback: 0.0,
            surface_sent: HashMap::new(),
            sends_sent: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            backend: native::Backend::default(),
            #[cfg(not(target_arch = "wasm32"))]
            oscquery: None,
            next_query: 0.0,
        }
    }

    /// Hands the OSC Query server the project's controls (about once a second).
    pub fn publish_query(&mut self, comp: &Composition, now: f64) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(q) = &self.oscquery
            && now >= self.next_query
        {
            self.next_query = now + 1.0;
            q.publish(&oscquery::entries(comp));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (comp, now);
    }

    /// (Re)opens every MIDI input and the OSC listener.
    pub fn reconnect(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            (self.midi_reopen, self.midi_retry) = (None, None);
            (self.midi_waits, self.midi_opening) = (true, None);
            self.open_waiting_midi();
            self.local_ip = local_ip();
            self.osc_status = match self.backend.open_osc(self.osc_port, &self.osc_extra_ports, self.tx.clone(), self.text_tx.clone(), self.ask_tx.clone(), self.local_ip.as_deref(), self.activity.clone()) {
                Ok(failed) => {
                    let also: Vec<String> = self.osc_extra_ports.iter().filter(|p| **p != self.osc_port).map(|p| p.to_string()).collect();
                    // Pieces joined by " · " (each one translates by itself).
                    let mut status = vec![format!("OSC listening on udp/{} at {}", self.osc_port, self.local_ip.clone().unwrap_or_else(|| "this machine".into()))];
                    if !also.is_empty() {
                        status.push(format!("Also on {}", also.join(", ")));
                    }
                    if !failed.is_empty() {
                        status.push(format!("Couldn't open {}", failed.join("; ")));
                    }
                    status.join(" · ")
                }
                Err(e) => format!("OSC failed: {e}"),
            };
            self.oscquery = None;
            self.oscquery = oscquery::Server::start(self.osc_port, self.local_ip.as_deref()).ok();
            native::start_gamepads(self.tx.clone());
            self.next_query = 0.0;
            if let Some(q) = &self.oscquery {
                // Where AI assistants (`Phosphor --mcp`) find this Phosphor.
                if !cfg!(test) {
                    crate::mcp::write_link(&crate::mcp::Link { osc_port: self.osc_port, query_port: q.port, session_port: None, off: false });
                }
                self.osc_status.push_str(" · ");
                self.osc_status.push_str(&format!("OSC Query on http://{}:{}", self.local_ip.clone().unwrap_or_else(|| "localhost".into()), q.port));
            }
        }
    }

    /// Opens MIDI once it may be, on another thread (true = it's open).
    #[cfg(not(target_arch = "wasm32"))]
    fn open_waiting_midi(&mut self) -> bool {
        if self.midi_waits && crate::sound_system::midi_may_open() {
            self.midi_waits = false;
            // (The old connections close first: a device can't be opened twice.)
            let old = self.backend.take_midi();
            let (tx, clock_tx, disabled, activity) = (self.tx.clone(), self.clock_tx.clone(), self.midi_disabled.clone(), self.activity.clone());
            let (done_tx, done_rx) = mpsc::channel();
            self.midi_opening = Some(done_rx);
            let _ = std::thread::Builder::new().name("midi-open".into()).spawn(move || {
                drop(old);
                let _ = done_tx.send(native::connect_midi(tx, clock_tx, &disabled, None, activity));
            });
        }
        match self.midi_opening.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(set)) => {
                let (all, open) = self.backend.install_midi(set);
                self.midi_all = all;
                self.midi_ports = open;
                self.midi_opening = None;
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.midi_opening = None,
            _ => {}
        }
        self.midi_is_open()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn midi_is_open(&self) -> bool {
        !self.midi_waits && self.midi_opening.is_none()
    }

    /// Drains incoming messages; binds the learning target if one is waiting.
    /// Takes in what controllers sent; true if anything came (someone's there: the idle cue waits).
    /// MIDI devices that came or went since last time: reopens MIDI (the mappings carry on) and says what changed.
    /// Cheap: the system is asked on a thread of its own, and connections are made on one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn watch_midi_devices(&mut self) -> Option<String> {
        if !self.open_waiting_midi() {
            return None;
        }
        let rx = self.midi_watch.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let _ = std::thread::Builder::new().name("midi-devices".into()).spawn(move || {
                // One client, asked again and again (a new one each time would leak system resources).
                let Ok(probe) = midir::MidiInput::new("Phosphor devices") else { return };
                let mut last: Option<Vec<(String, String)>> = None;
                loop {
                    let mut ports: Vec<_> = probe.ports().iter().filter_map(|p| Some((probe.port_name(p).ok()?, p.id()))).filter(|(n, _)| !native::is_own_port(n)).collect();
                    ports.sort();
                    if last.as_ref() != Some(&ports) {
                        let names = ports.iter().map(|(n, _)| n.clone()).collect();
                        if tx.send((names, last.is_some())).is_err() {
                            return;
                        }
                        last = Some(ports);
                    }
                    // (Often enough to see a cable that slips out and straight back in: the device is there again
                    // under the same name, but its old connection is dead for good.)
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            });
            rx
        });
        let mut had = self.midi_all.clone();
        had.sort();
        let mut newest = None;
        let mut gone_meanwhile = std::collections::BTreeSet::new();
        while let Ok((names, changed)) = rx.try_recv() {
            gone_meanwhile.extend(had.iter().filter(|n| !names.contains(n)).cloned());
            if changed || names != had {
                newest = Some(names);
            }
        }
        let Some(names) = newest else {
            // Connections made on the helper thread: swapped in now, the old ones close.
            if let Some((text, set)) = self.midi_reopen.as_ref().and_then(|r| r.try_recv().ok()) {
                self.midi_reopen = None;
                let (all, open) = self.backend.install_midi(set);
                self.midi_all = all;
                self.midi_ports = open;
                log::info!("{text}");
                return Some(text);
            }
            return self.retry_midi();
        };
        let (came, went) = device_changes(&had, &names);
        let mut parts = Vec::new();
        if !came.is_empty() {
            parts.push(format!("connected: {}", came.join(", ")));
        }
        if !went.is_empty() {
            parts.push(format!("disconnected: {}", went.join(", ")));
        }
        let again: Vec<String> = gone_meanwhile.into_iter().filter(|n| names.contains(n)).collect();
        if !again.is_empty() {
            parts.push(format!("connected again: {}", again.join(", ")));
        }
        let text = if parts.is_empty() { "MIDI connected again".to_string() } else { format!("MIDI {}", parts.join(" · ")) };
        // The new connections are made on a thread of their own (making them can take a moment). On the Mac a device
        // can be opened twice, so the old ones keep working meanwhile; elsewhere they must close first.
        #[cfg(not(target_os = "macos"))]
        let old = self.backend.take_midi();
        let (tx, clock_tx, disabled, activity) = (self.tx.clone(), self.clock_tx.clone(), self.midi_disabled.clone(), self.activity.clone());
        let (done_tx, done_rx) = mpsc::channel();
        self.midi_reopen = Some(done_rx);
        self.midi_retry = None;
        let _ = std::thread::Builder::new().name("midi-reopen".into()).spawn(move || {
            #[cfg(not(target_os = "macos"))]
            drop(old);
            let _ = done_tx.send((text, native::connect_midi(tx, clock_tx, &disabled, None, activity)));
        });
        // (Until it's done, the list says what's there.)
        self.midi_all = names;
        None
    }

    /// Devices that are there but couldn't be opened (just plugged in and not ready yet, or another program had them)
    /// are tried again every few seconds.
    #[cfg(not(target_arch = "wasm32"))]
    fn retry_midi(&mut self) -> Option<String> {
        if self.midi_reopen.is_some() {
            return None;
        }
        if let Some((at, rx)) = &self.midi_retry {
            match rx.try_recv() {
                Ok(set) => {
                    let opened = self.backend.add_midi(set);
                    self.midi_retry = None;
                    if opened.is_empty() {
                        return None;
                    }
                    let text = format!("MIDI connected: {}", opened.join(", "));
                    self.midi_ports.extend(opened);
                    log::info!("{text}");
                    return Some(text);
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) if at.elapsed().as_secs() < 4 => return None,
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.midi_retry = None;
        let shut: std::collections::BTreeSet<String> = self.midi_all.iter().filter(|n| !self.midi_ports.contains(n) && !self.midi_disabled.contains(*n)).cloned().collect();
        if shut.is_empty() {
            return None;
        }
        let (tx, clock_tx, disabled, activity) = (self.tx.clone(), self.clock_tx.clone(), self.midi_disabled.clone(), self.activity.clone());
        let (done_tx, done_rx) = mpsc::channel();
        self.midi_retry = Some((std::time::Instant::now(), done_rx));
        let _ = std::thread::Builder::new().name("midi-retry".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let set = native::connect_midi(tx, clock_tx, &disabled, Some(&shut), activity);
            let _ = done_tx.send(set);
        });
        None
    }

    pub fn poll(&mut self, comp: &mut Composition) -> bool {
        let mut any = false;
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(comp, msg);
            any = true;
        }
        any
    }

    /// Feeds clock messages into `midi_clock`, timed in app seconds (`now`) from when they arrived.
    pub fn poll_clock(&mut self, now: f64) {
        let instant_now = web_time::Instant::now();
        while let Ok((e, at)) = self.clock_rx.try_recv() {
            let t = now - instant_now.saturating_duration_since(at).as_secs_f64();
            match e {
                ClockEvent::Quarter(d) => self.mtc.quarter(d, t),
                ClockEvent::Tick => self.midi_clock.tick(t),
                ClockEvent::Start => self.midi_clock.start(t),
                ClockEvent::Continue => self.midi_clock.resume(),
                ClockEvent::Stop => self.midi_clock.stop(),
            }
        }
    }

    /// Feeds a message from inside the app (keyboard) through the same path as MIDI/OSC.
    pub fn inject(&mut self, comp: &mut Composition, msg: Incoming) {
        self.handle(comp, msg);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn send_midi(&mut self, msg: [u8; 3]) {
        self.midi_sent.push_back((web_time::Instant::now(), msg));
        if self.midi_sent.len() > MIDI_SENT_LEN {
            self.midi_sent.pop_front();
        }
        self.backend.send_midi(&msg);
    }

    /// Our own message (a pad's light, a fader's place) back from a virtual cable, not someone's press: pads' lights
    /// started clips by themselves over IAC / loopMIDI. Each message sent is taken for an echo once, and only right
    /// after it went out, so a real press of the same pad still counts.
    #[cfg(not(target_arch = "wasm32"))]
    fn came_back(&mut self, msg: &Incoming) -> bool {
        while self.midi_sent.front().is_some_and(|(at, _)| at.elapsed() > ECHO_WITHIN) {
            self.midi_sent.pop_front();
        }
        let value = (msg.value * 127.0).round() as u8;
        let same = |m: &[u8; 3]| match &msg.source {
            ControlSource::MidiCc { channel, cc } => m[0] == 0xB0 | channel && m[1] == *cc && m[2] == value,
            ControlSource::MidiNote { channel, note } => (m[0] == 0x90 | channel || m[0] == 0x80 | channel) && m[1] == *note && m[2] == value,
            _ => false,
        };
        let Some(i) = self.midi_sent.iter().position(|(_, m)| same(m)) else { return false };
        self.midi_sent.remove(i);
        true
    }

    fn handle(&mut self, comp: &mut Composition, msg: Incoming) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.came_back(&msg) {
            return;
        }
        // (A value that isn't a number, from OSC or a broken device: dropped before it reaches pickup, glides or a control.)
        if !msg.value.is_finite() {
            return;
        }
        let mut only_links = false;
        if self.listen_source {
            self.listen_source = false;
            self.heard = Some(msg.source.clone());
        } else if let Some(target) = self.learning.take() {
            // A color's red learned from OSC: green and blue come from the same message's next values (`/1`, `/2`).
            let siblings = match &msg.source {
                ControlSource::Osc { address } => colour_siblings(comp, &target).map(|gb| (address.clone(), gb)),
                _ => None,
            };
            self.learn_clash = also_moves(comp, &msg.source, &target);
            // (The press that links a key to a fader only links it: the show stays as it is.)
            only_links = momentary(&msg.source) && switches_value(comp, &target);
            comp.control_maps.retain(|m| m.target != target);
            comp.control_maps.push(ControlMap::new(msg.source.clone(), target));
            if let Some((address, [g, b])) = siblings {
                for (k, t) in [(1, g), (2, b)] {
                    comp.control_maps.retain(|m| m.target != t);
                    comp.control_maps.push(ControlMap::new(ControlSource::Osc { address: format!("{address}/{k}") }, t));
                }
            }
        }
        if !self.monitor_paused {
            self.recent.push_back((web_time::Instant::now(), msg.source.clone(), msg.value));
            while self.recent.len() > MONITOR_LEN {
                self.recent.pop_front();
            }
        }
        let each = momentary(&msg.source) || comp.control_maps.iter().any(|m| m.source == msg.source && m.endless().is_some());
        if !only_links {
            self.keep_fresh(msg.source.clone(), msg.value, each);
        }
        // (A sender that puts a counter in its address makes a new one each time: they never pile up.)
        if self.sent.len() >= SENT_LEN && !self.sent.contains_key(&msg.source) {
            self.sent.clear();
        }
        self.sent.insert(msg.source.clone(), msg.value);
        self.last = Some(msg);
    }

    /// Notes a message for this frame's `apply`; `each` = every one counts, not only the last.
    fn keep_fresh(&mut self, source: ControlSource, v: f32, each: bool) {
        let at = if each { self.fresh.iter().rposition(|f| f.contains_key(&source)).map_or(0, |i| (i + 1).min(MAX_ROUNDS)) } else { 0 };
        if self.fresh.len() <= at {
            self.fresh.push(HashMap::new());
        }
        self.fresh[at].insert(source, v);
    }

    /// One OSC message to `host:port` (the audience game pad's presses to a 3D project); never blocks.
    pub fn send_out(&mut self, host: &str, port: u16, address: &str, values: &[f32]) {
        #[cfg(not(target_arch = "wasm32"))]
        if !host.trim().is_empty() {
            self.backend.send_osc_args(&[host.trim().to_string()], port, address, values);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (host, port, address, values);
    }

    /// Control Surface widgets with an OSC address send their value to the surface's OSC host when it changes
    /// (whoever moved it: the Mac, a phone, MIDI, a modulator).
    pub fn surface_osc(&mut self, comp: &Composition) {
        let messages = comp.surface.osc_messages();
        if messages.is_empty() {
            self.surface_sent.clear();
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let host = vec![comp.surface.osc_host.trim().to_string()];
            for (id, address, values) in messages {
                if self.surface_sent.get(&id) != Some(&values) {
                    self.backend.send_osc_args(&host, comp.surface.osc_port, &address, &values);
                    self.surface_sent.insert(id, values);
                }
            }
        }
    }

    /// MIDI clock out: started / stopped as the chosen port changes, told where the beat is. Call every frame.
    pub fn tick_clock_out(&mut self, beats: f64, bpm: f32) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.clock_out_port.is_empty() {
                self.clock_out = None;
                self.clock_out_error = None;
                return;
            }
            if self.clock_out.as_ref().is_none_or(|c| c.port != self.clock_out_port) && self.midi_is_open() {
                match clock_out::ClockOut::start(&self.clock_out_port, beats, bpm as f64) {
                    Ok(c) => self.clock_out = Some(c),
                    Err(e) => self.clock_out_error = Some(e),
                }
            }
            if let Some(c) = &self.clock_out {
                self.clock_out_error = c.away().then(|| not_there(&c.port));
                c.follow(beats, bpm as f64);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (beats, bpm);
    }

    /// MIDI timecode out: started / stopped as the chosen port changes, told the time. Call every frame with the
    /// show clock (seconds, running) and the time of day (seconds since midnight).
    pub fn tick_mtc_out(&mut self, show: f64, running: bool, time_of_day: f64) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.mtc_out_port.is_empty() {
                self.mtc_out = None;
                self.mtc_out_error = None;
                return;
            }
            let (secs, run) = if self.mtc_time_of_day { (time_of_day, true) } else { (show, running) };
            if self.mtc_out.as_ref().is_none_or(|m| m.port != self.mtc_out_port) && self.midi_is_open() {
                match mtc_out::MtcOut::start(&self.mtc_out_port, secs) {
                    Ok(m) => self.mtc_out = Some(m),
                    Err(e) => self.mtc_out_error = Some(e),
                }
            }
            if let Some(m) = &self.mtc_out {
                self.mtc_out_error = m.away().then(|| not_there(&m.port));
                m.follow(secs, run);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (show, running, time_of_day);
    }

    /// Controls that send out (MIDI / OSC): the ones whose value changed since last time. Call every frame.
    pub fn sends(&mut self, comp: &Composition) {
        if comp.control_sends.is_empty() {
            self.sends_sent.clear();
            return;
        }
        for s in &comp.control_sends {
            let Some(v) = get_target(comp, &s.target) else { continue };
            let key = format!("{:?}{:?}", s.target, s.to);
            if self.sends_sent.get(&key).is_some_and(|last| (last - v).abs() < 1.0 / 254.0) {
                continue;
            }
            self.sends_sent.insert(key, v);
            self.send_to(comp, &s.to, v);
        }
    }

    /// Sends one value (0..1) out: OSC (to the Control Surface's OSC-out host, or another app) or MIDI.
    pub fn send_to(&mut self, comp: &Composition, to: &phosphor_engine::SendTo, v: f32) {
        #[cfg(not(target_arch = "wasm32"))]
        match to {
            phosphor_engine::SendTo::Osc { address } if !comp.surface.osc_host.trim().is_empty() => {
                self.backend.send_osc(&[comp.surface.osc_host.trim().to_string()], comp.surface.osc_port, address, v);
            }
            phosphor_engine::SendTo::Osc { .. } => {}
            phosphor_engine::SendTo::OscTo { host, port, address, min, max } => self.backend.send_osc(std::slice::from_ref(host), *port, address, min + v * (max - min)),
            phosphor_engine::SendTo::MidiCc { channel, cc } => self.send_midi([0xB0 | (channel & 15), cc & 127, (v.clamp(0.0, 1.0) * 127.0).round() as u8]),
            phosphor_engine::SendTo::MidiNote { channel, note } => {
                let on = v > 0.5;
                self.send_midi([if on { 0x90 } else { 0x80 } | (channel & 15), note & 127, if on { 127 } else { 0 }]);
            }
            phosphor_engine::SendTo::Arduino { pin } => {
                if let Some(a) = &mut self.arduino {
                    a.send(*pin, v);
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (comp, to, v);
    }

    /// Sends values that changed since the last check back to controllers. Cheap when nothing listens.
    pub fn feedback(&mut self, comp: &Composition, now: f64) {
        if !self.feedback || now < self.next_feedback {
            return;
        }
        self.next_feedback = now + FEEDBACK_EVERY;
        #[cfg(not(target_arch = "wasm32"))]
        self.deck_feedback(comp);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (ips, builtin): (Vec<String>, bool) = {
                let a = self.activity.lock().unwrap();
                let live: Vec<&OscSender> = a.osc.values().filter(|s| s.last_seen.elapsed().as_secs() < FEEDBACK_SENDER_TTL && !a.osc_blocked.contains(&s.ip)).collect();
                (live.iter().map(|s| s.ip.clone()).collect(), live.iter().any(|s| s.uses_builtin))
            };
            if ips != self.feedback_ips {
                // A device joined (or left): send it everything once.
                self.sent.clear();
                self.feedback_ips = ips;
            }
            let midi = self.backend.has_midi_out() || cfg!(test);
            if self.feedback_ips.is_empty() && !midi {
                return;
            }
            let mut out: Vec<(ControlSource, f32)> = Vec::new();
            for map in comp.control_maps.iter().filter(|m| m.enabled) {
                if matches!(map.source, ControlSource::Key { .. }) {
                    continue;
                }
                // A pad on a clip: lit by the clip's state (the velocity picks the pad's color).
                if let (ControlTarget::TriggerClip { layer, slot }, ControlSource::MidiNote { .. }) = (&map.target, &map.source) {
                    if let Some(vel) = clip_light(comp, *layer, *slot, self.clip_lights) {
                        out.push((map.source.clone(), vel as f32 / 127.0 + CLIP_LIGHT));
                    }
                    continue;
                }
                if let Some(v) = get_target(comp, &map.target) {
                    if let Some(v) = shown_on_controller(comp, map, v) {
                        out.push((map.source.clone(), v));
                    }
                }
            }
            if builtin {
                for (t, _) in all_targets(comp) {
                    if let Some(v) = get_target(comp, &t) {
                        out.push((ControlSource::Osc { address: default_osc_address(&t) }, v));
                    }
                }
            }
            for (source, v) in out {
                if self.sent.get(&source).is_some_and(|old| (old - v).abs() < 0.002) {
                    continue;
                }
                self.sent.insert(source.clone(), v);
                match &source {
                    ControlSource::Osc { address } => self.backend.send_osc(&self.feedback_ips, self.feedback_port, address, v),
                    ControlSource::MidiCc { channel, cc } => self.send_midi([0xB0 | channel, *cc, (v * 127.0).round() as u8]),
                    // (Clip lights carry their own velocity, marked by `CLIP_LIGHT`.)
                    ControlSource::MidiNote { channel, note } if v >= CLIP_LIGHT => self.send_midi([0x90 | channel, *note, ((v - CLIP_LIGHT) * 127.0).round() as u8]),
                    ControlSource::MidiNote { channel, note } => self.send_midi([0x90 | channel, *note, if v > 0.5 { 127 } else { 0 }]),
                    ControlSource::Key { .. } | ControlSource::Gamepad { .. } | ControlSource::Dmx { .. } | ControlSource::Arduino { .. } | ControlSource::StreamDeck { .. } | ControlSource::StreamDeckDial { .. } => {}
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = comp;
    }

    /// "Send every change" (Resolume's output-all): every control whose value changed goes out on its built-in
    /// address to `send_all`. The first pass sends everything once. Does nothing while it's off.
    pub fn send_all_changes(&mut self, comp: &Composition, now: f64) {
        let Some((host, port)) = host_port(&self.send_all, DEFAULT_FEEDBACK_PORT) else {
            self.all_sent.clear();
            return;
        };
        if now < self.next_send_all {
            return;
        }
        self.next_send_all = now + FEEDBACK_EVERY;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let to = [host];
            for (t, _) in all_targets(comp) {
                let Some(v) = get_target(comp, &t) else { continue };
                let address = default_osc_address(&t);
                if self.all_sent.get(&address).is_some_and(|old| (old - v).abs() < 0.002) {
                    continue;
                }
                self.backend.send_osc(&to, port, &address, v);
                self.all_sent.insert(address, v);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (comp, host, port);
    }

    /// Stream Deck keys show what they're mapped to: the control's name, lit while it's on (a clip key while its clip
    /// plays).
    #[cfg(not(target_arch = "wasm32"))]
    fn deck_feedback(&mut self, comp: &Composition) {
        let Some(deck) = self.stream_deck.as_mut().filter(|d| d.connected()) else { return };
        for map in comp.control_maps.iter().filter(|m| m.enabled) {
            let ControlSource::StreamDeck { key } = map.source else { continue };
            let on = match &map.target {
                ControlTarget::TriggerClip { layer, slot } => clip_light(comp, *layer, *slot, [0, 1, 127]).is_some_and(|v| v == 127),
                t => get_target(comp, t).and_then(|v| shown_on_controller(comp, map, v)).is_some_and(|v| v > 0.5),
            };
            deck.show(key, crate::streamdeck::Look { label: crate::control::target_label(comp, &map.target), on });
        }
    }

    /// Writes this frame's values into their targets, then forgets them so the UI stays in charge
    /// until the controller moves again.
    pub fn apply(&mut self, comp: &mut Composition, now: f32) {
        self.apply_texts(comp);
        self.glide(comp, now);
        self.land_delayed(comp, now);
        for fresh in std::mem::take(&mut self.fresh) {
            self.apply_fresh(comp, &fresh, now);
        }
        // (After the plain values: a whole number on a menu picks that item, not "full".)
        self.apply_asks(comp);
    }

    fn apply_fresh(&mut self, comp: &mut Composition, fresh: &HashMap<ControlSource, f32>, now: f32) {
        for map in comp.control_maps.clone() {
            if !map.enabled {
                continue;
            }
            // "Only while on screen" and its control isn't: this message isn't for it.
            if map.only_shown && self.shown.as_ref().is_some_and(|s| !s.contains(&map.target)) {
                continue;
            }
            let v = match &map.source {
                // An OSC address with wildcards (`/fader/*`, `/btn/[1-4]`, `/{a,b}/x`) takes any matching message.
                ControlSource::Osc { address } if is_osc_pattern(address) => fresh
                    .iter()
                    .find_map(|(s, v)| matches!(s, ControlSource::Osc { address: a } if osc_match(address, a)).then_some(*v)),
                s => fresh.get(s).copied(),
            };
            let Some(v) = v else { continue };
            // Endless knob: the message is a turn (clicks up / down), added to where the value is now.
            if let Some(step) = map.endless() {
                let clicks = phosphor_engine::encoder_clicks(v);
                if clicks != 0
                    && let Some(current) = get_target(comp, &map.target)
                {
                    set_target(comp, &map.target, (current + clicks as f32 * step).clamp(0.0, 1.0), &mut self.triggers);
                }
                continue;
            }
            // Dead band: too small a change from the last value let through is ignored.
            let band = map.dead_band();
            if band > 0.0 {
                let key = format!("{:?}|{:?}", map.source, map.target);
                if self.passed.get(&key).is_some_and(|last| (v - last).abs() < band) {
                    continue;
                }
                self.passed.insert(key, v);
            }
            // (A pad hit softly is still a press: clips and switches used to ignore the lower half of its strength.)
            let v = if v > 0.0 && matches!(map.source, ControlSource::MidiNote { .. }) && map.fx.is_empty() && takes_a_press(comp, &map.target) { 1.0 } else { v };
            let v = if momentary(&map.source) && is_toggle(comp, &map.target) {
                if v <= 0.5 {
                    continue;
                }
                FLIP
            } else if !map.held && momentary(&map.source) && switches_value(comp, &map.target) {
                // (Letting go does nothing.)
                if v <= 0.0 {
                    continue;
                }
                self.switch(comp, &map)
            } else {
                // A slider with limits: the controller's whole travel is spread over them.
                comp.control_prefs.within_limits(&map.target, map.range.apply(map.shape(v)))
            };
            // (A smoothed mapping glides instead of jumping, so it doesn't need soft takeover.)
            // (Delayed moves land later, so the takeover check would never see them arrive; they skip it too.)
            // A mapping's own Pickup step wins over the app-wide setting.
            let pickup = map.pickup().unwrap_or(match (self.soft_takeover, self.takeover_glide) {
                (false, _) => phosphor_engine::Pickup::Jump,
                (true, false) => phosphor_engine::Pickup::Wait,
                (true, true) => phosphor_engine::Pickup::Glide,
            });
            if pickup != phosphor_engine::Pickup::Jump && v != FLIP && map.smoothing() == 0.0 && map.delay() == 0.0 && map.fall() == 0.0 && !momentary(&map.source) && !is_toggle(comp, &map.target) && !self.picked_up(comp, &map, v) {
                // Glide: the value comes to the fader (caught once it gets there) instead of waiting for it.
                if pickup == phosphor_engine::Pickup::Glide {
                    let from = get_target(comp, &map.target).unwrap_or(v);
                    self.glide_to(map.target.clone(), from, v, now, TAKEOVER_GLIDE_SECS);
                }
                continue;
            }
            if map.delay() > 0.0 {
                self.delayed.push((now + map.delay(), map.target.clone(), v, map.smoothing()));
                continue;
            }
            // Fall: a drop glides down over its seconds; a rise lands at once (and stops the fall).
            let fall = map.fall();
            if fall > 0.0 && v != FLIP {
                let from = get_target(comp, &map.target).unwrap_or(v);
                let key = format!("{:?}", map.target);
                if v < from {
                    // Keep a fall that's already on its way down to this value (each message would restart it).
                    if self.glides.get(&key).is_none_or(|g| (g.to - v).abs() > 1e-6) {
                        self.glides.insert(key, Glide { target: map.target.clone(), from, to: v, start: now, secs: fall, ease: phosphor_engine::FadeEase::EaseOut });
                    }
                } else {
                    self.glides.remove(&key);
                    set_target(comp, &map.target, v, &mut self.triggers);
                }
                continue;
            }
            let secs = map.smoothing();
            if secs > 0.0 && v != FLIP {
                // Glide there over `secs` (from where it is now), frame by frame in `glide`.
                let from = get_target(comp, &map.target).unwrap_or(v);
                self.glides.insert(format!("{:?}", map.target), Glide { target: map.target.clone(), from, to: v, start: now, secs, ease: phosphor_engine::FadeEase::EaseOut });
                continue;
            }
            // A value set directly ends a glide on the same control (a fader moved during an A / B / Auto fade used
            // to be pulled back by the fade until it finished).
            self.glides.remove(&format!("{:?}", map.target));
            set_target(comp, &map.target, v, &mut self.triggers);
        }
        // Built-in addresses work without any mapping: /phosphor/master, /phosphor/layer/3/opacity…
        let osc: Vec<(String, f32)> = fresh
            .iter()
            .filter_map(|(s, v)| match s {
                // (By place first: /phosphor/layers/2/…, /phosphor/selected/layer/… become the address by id.)
                ControlSource::Osc { address } if address.starts_with("/phosphor/") => Some((placed_address(comp, self.selected_layer, address).unwrap_or_else(|| address.clone()), *v)),
                _ => None,
            })
            .collect();
        if !osc.is_empty() {
            // By id (/phosphor/layer/3/opacity) or by name (/phosphor/layer/intro/opacity); wildcards reach many.
            let builtin = ask::Builtin::new(comp);
            for (address, v) in osc {
                let hits: Vec<ControlTarget> = builtin.hits(&address).into_iter().map(|(t, _)| t.clone()).collect();
                for t in hits.into_iter().chain(targets::keyed_target(&address)) {
                    set_target(comp, &t, v, &mut self.triggers);
                }
            }
        }
    }
}

impl ControlHub {
    /// A press of a key that works as a switch: the value goes to the end of its range that's further away, and the next
    /// press puts it back where it was (unless something else moved it meanwhile: then it's a first press again).
    fn switch(&mut self, comp: &Composition, map: &ControlMap) -> f32 {
        let key = format!("{:?}|{:?}", map.source, map.target);
        let end = |v: f32| comp.control_prefs.within_limits(&map.target, map.range.apply(map.shape(v)));
        let (low, high) = (end(0.0), end(1.0));
        let now = get_target(comp, &map.target);
        if let Some((was, put)) = self.switched.remove(&key)
            && (now.is_none_or(|n| (n - put).abs() < 0.01) || self.glide_target(&map.target).is_some_and(|to| (to - put).abs() < 0.01))
        {
            return was;
        }
        // (A slider that can't be read counts as standing at its low end.)
        let was = now.unwrap_or(low);
        let put = if (was - low).abs() > (high - was).abs() { low } else { high };
        self.switched.insert(key, (was, put));
        put
    }

    /// Delayed moves whose time has come land now (gliding when their mapping is smoothed).
    fn land_delayed(&mut self, comp: &mut Composition, now: f32) {
        if self.delayed.is_empty() {
            return;
        }
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.delayed).into_iter().partition(|d| d.0 <= now);
        self.delayed = later;
        for (_, target, v, secs) in due {
            if secs > 0.0 && v != FLIP {
                let from = get_target(comp, &target).unwrap_or(v);
                self.glide_to(target, from, v, now, secs);
            } else {
                set_target(comp, &target, v, &mut self.triggers);
            }
        }
    }

    /// Glides `target` from `from` to `to` over `secs` (eased; replaces a glide already moving it).
    pub fn glide_to(&mut self, target: ControlTarget, from: f32, to: f32, now: f32, secs: f32) {
        self.glide_eased(target, from, to, now, secs, phosphor_engine::FadeEase::EaseOut);
    }

    /// `glide_to` with a chosen easing (the crossfader's A / B / Auto fades).
    pub fn glide_eased(&mut self, target: ControlTarget, from: f32, to: f32, now: f32, secs: f32, ease: phosphor_engine::FadeEase) {
        self.glides.insert(format!("{target:?}"), Glide { target, from, to, start: now, secs: secs.max(0.0), ease });
    }

    /// Where `target` is gliding to, while it is.
    pub fn glide_target(&self, target: &ControlTarget) -> Option<f32> {
        self.glides.get(&format!("{target:?}")).map(|g| g.to)
    }

    /// Moves smoothed mappings along (ease out), and drops the ones that arrived.
    fn glide(&mut self, comp: &mut Composition, now: f32) {
        if self.glides.is_empty() {
            return;
        }
        let mut done = Vec::new();
        for (key, g) in &self.glides {
            let t = ((now - g.start) / g.secs.max(1e-3)).clamp(0.0, 1.0);
            let eased = g.ease.apply(t);
            set_target(comp, &g.target, g.from + (g.to - g.from) * eased, &mut self.triggers);
            if t >= 1.0 {
                done.push(key.clone());
            }
        }
        for k in done {
            self.glides.remove(&k);
        }
    }

    /// Soft takeover: may this fader / knob (at `v`, the target's 0..1) change its target now? Only once it has
    /// caught the current value (near it, or passed it), and until something else moves the value.
    fn picked_up(&mut self, comp: &Composition, map: &phosphor_engine::ControlMap, v: f32) -> bool {
        let Some(current) = get_target(comp, &map.target) else { return true };
        let p = self.pickups.entry(format!("{:?}|{:?}", map.source, map.target)).or_default();
        // Moved by something else since we last set it (mouse, phone, modulator, Surprise): catch it again.
        if p.last_set.is_some_and(|s| (s - current).abs() > 0.005) {
            p.caught = false;
        }
        let near = (v - current).abs() <= self.pickup_near;
        let passed = p.last_in.is_some_and(|last| (last - current) * (v - current) <= 0.0);
        if !p.caught && (near || passed) {
            p.caught = true;
        }
        p.last_in = Some(v);
        p.last_set = if p.caught { Some(v) } else { None };
        p.caught
    }
}

impl ControlHub {
    /// Words from OSC: `/phosphor/layer/<id>/text "…"`, or any address mapped to a layer's text.
    fn apply_texts(&mut self, comp: &mut Composition) {
        let texts: Vec<(String, String)> = self.text_rx.try_iter().collect();
        for (address, words) in texts {
            let mut layers: Vec<u64> = address.strip_prefix("/phosphor/layer/").and_then(|r| r.strip_suffix("/text")).and_then(|id| id.parse().ok()).into_iter().collect();
            for m in comp.control_maps.iter().filter(|m| m.enabled) {
                if let (ControlSource::Osc { address: a }, ControlTarget::LayerText(id)) = (&m.source, &m.target)
                    && (*a == address || (is_osc_pattern(a) && osc_match(a, &address)))
                {
                    layers.push(*id);
                }
            }
            for id in layers {
                if !comp.control_locked(&ControlTarget::LayerText(id))
                    && let Some(phosphor_engine::SourceSpec::Text(style)) = comp.layer_mut(id).map(|l| &mut l.source)
                {
                    style.text = words.clone();
                }
            }
        }
    }

    /// Sends words as if they came in over OSC (tests).
    #[cfg(test)]
    pub(crate) fn inject_text(&self, address: &str, words: &str) {
        let _ = self.text_tx.send((address.into(), words.into()));
    }
}

/// Added to a clip light's 0..1 velocity in the feedback list, so it's sent as that velocity (not on / off).
const CLIP_LIGHT: f32 = 10.0;

/// "host:port" (or just a host, on `default_port`) taken apart; None when there's no host.
pub(crate) fn host_port(text: &str, default_port: u16) -> Option<(String, u16)> {
    let text = text.trim();
    let (host, port) = match text.rsplit_once(':') {
        Some((h, p)) => (h.trim(), p.trim().parse().ok()?),
        None => (text, default_port),
    };
    (!host.is_empty()).then(|| (host.to_string(), port))
}

/// The note velocity that shows a clip slot's state: empty, loaded, or playing now. None for a missing layer.
pub(crate) fn clip_light(comp: &Composition, layer: u64, slot: usize, lights: [u8; 3]) -> Option<u8> {
    let l = comp.layers.iter().find(|l| l.id == layer)?;
    Some(match l.clips.get(slot) {
        None => lights[0],
        Some(c) if c.is_empty() => lights[0],
        Some(c) if l.enabled && l.active_clip == Some(c.id) => lights[2],
        Some(_) => lights[1],
    })
}

/// Names for OSC addresses by id: layers, groups, comps and slices, as lowercase slugs ("Intro loop" → intro_loop).
pub(crate) fn osc_names(comp: &Composition) -> HashMap<u64, String> {
    let slug = |n: &str| phosphor_engine::custom::slug(n.trim());
    let mut names = HashMap::new();
    for l in &comp.layers {
        names.insert(l.id, slug(&l.name));
    }
    for g in &comp.groups {
        names.insert(g.id, slug(&g.name));
    }
    for c in &comp.comps {
        names.insert(c.id, slug(&c.name));
    }
    for s in comp.outputs.iter().flat_map(|o| o.mapping.surfaces.iter()) {
        names.insert(s.id, slug(&s.name));
    }
    names
}

/// An address with its ids swapped for names (`/phosphor/layer/3/opacity` → `/phosphor/layer/intro/opacity`),
/// lowercase.
pub(crate) fn named_address(by_id: &str, names: &HashMap<u64, String>) -> String {
    by_id
        .split('/')
        .map(|part| part.parse::<u64>().ok().and_then(|id| names.get(&id)).map_or_else(|| part.to_lowercase(), |n| n.clone()))
        .collect::<Vec<_>>()
        .join("/")
}

/// An OSC address with OSC 1.0 pattern characters in it.
pub(crate) fn is_osc_pattern(address: &str) -> bool {
    address.contains(['*', '?', '[', '{'])
}

/// OSC 1.0 address matching: `*` any run within a part, `?` one character, `[abc]` / `[a-z]` / `[!a]` one of a set,
/// `{one,two}` one of the words. Parts (between `/`) match one by one.
pub(crate) fn osc_match(pattern: &str, address: &str) -> bool {
    let (p, a): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), address.split('/').collect());
    // (A budget of steps per match: a pattern full of stars from the network must not tie the app up.)
    let mut steps = MATCH_STEPS;
    p.len() == a.len() && p.iter().zip(&a).all(|(p, a)| part_match(p.as_bytes(), a.as_bytes(), &mut steps))
}

/// How much work one address match may take before it counts as "no match".
const MATCH_STEPS: u32 = 4096;

fn part_match(p: &[u8], a: &[u8], steps: &mut u32) -> bool {
    if *steps == 0 {
        return false;
    }
    *steps -= 1;
    match p.first() {
        None => a.is_empty(),
        Some(b'*') => {
            // (A run of stars means the same as one.)
            let rest = &p[p.iter().position(|c| *c != b'*').unwrap_or(p.len())..];
            rest.is_empty() || (0..=a.len()).any(|k| part_match(rest, &a[k..], steps))
        }
        Some(b'?') => !a.is_empty() && part_match(&p[1..], &a[1..], steps),
        Some(b'[') => {
            let Some(end) = p.iter().position(|c| *c == b']') else { return false };
            let Some(&c) = a.first() else { return false };
            let set = &p[1..end];
            let (negate, set) = if set.first() == Some(&b'!') { (true, &set[1..]) } else { (false, set) };
            let mut hit = false;
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == b'-' {
                    hit |= (set[i]..=set[i + 2]).contains(&c);
                    i += 3;
                } else {
                    hit |= set[i] == c;
                    i += 1;
                }
            }
            hit != negate && part_match(&p[end + 1..], &a[1..], steps)
        }
        Some(b'{') => {
            let Some(end) = p.iter().position(|c| *c == b'}') else { return false };
            p[1..end].split(|c| *c == b',').any(|w| a.starts_with(w) && part_match(&p[end + 1..], &a[w.len()..], steps))
        }
        Some(c) => a.first() == Some(c) && part_match(&p[1..], &a[1..], steps),
    }
}

pub fn local_ip() -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        native::local_ip()
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

/// What's said beside an output that's chosen and not there.
#[cfg(not(target_arch = "wasm32"))]
fn not_there(port: &str) -> String {
    format!("{port} isn't connected. It starts when it's back")
}

mod targets;
pub mod ask;
pub use targets::*;
pub use ask::follow_sends;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub mod midi_out;
#[cfg(not(target_arch = "wasm32"))]
pub mod clock_out;
#[cfg(not(target_arch = "wasm32"))]
pub mod mtc_out;
#[cfg(not(target_arch = "wasm32"))]
pub mod oscquery;
#[cfg(not(target_arch = "wasm32"))]
pub mod oscquery_client;
#[cfg(not(target_arch = "wasm32"))]
pub mod discovery;
#[cfg(test)]
mod tests;
