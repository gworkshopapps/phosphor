use super::*;
use phosphor_engine::{ControlMap, LaunchTiming};

fn send(hub: &mut ControlHub, comp: &mut Composition, source: ControlSource, value: f32) {
    hub.inject(comp, Incoming { source, value });
    hub.apply(comp, 0.0);
}

#[test]
fn app_controls_and_toggles() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::default();
    let id = comp.add_layer().id;
    let osc = |a: &str| ControlSource::Osc { address: a.to_string() };

    // Built-in OSC addresses for app-wide controls.
    send(&mut hub, &mut comp, osc("/phosphor/launch/timing"), 0.5);
    assert_eq!(comp.launch.timing, LaunchTiming::Beat);
    send(&mut hub, &mut comp, osc("/phosphor/launch/fade"), 0.0);
    assert!(!comp.launch.fade);
    send(&mut hub, &mut comp, osc("/phosphor/tempo"), 0.5);
    assert_eq!(hub.triggers.pop(), Some(Deferred::App(AppControl::Tempo, 0.5)));
    send(&mut hub, &mut comp, osc(&format!("/phosphor/layer/{id}/speed")), 1.0);
    assert!((comp.layer_mut(id).unwrap().rate - 4.0).abs() < 1e-3);

    // A key mapped to an on/off control flips it on each press and ignores the release.
    let key = ControlSource::Key { key: "Q".into() };
    comp.control_maps.push(ControlMap::new(key.clone(), ControlTarget::LayerEnabled(id)));
    let before = comp.layer_mut(id).unwrap().enabled;
    send(&mut hub, &mut comp, key.clone(), 1.0);
    send(&mut hub, &mut comp, key.clone(), 0.0);
    assert_eq!(comp.layer_mut(id).unwrap().enabled, !before);
    send(&mut hub, &mut comp, key.clone(), 1.0);
    assert_eq!(comp.layer_mut(id).unwrap().enabled, before);

    // Learn: the next message binds to the chosen control.
    hub.learning = Some(ControlTarget::LayerOpacity(id));
    let cc = ControlSource::MidiCc { channel: 0, cc: 21 };
    send(&mut hub, &mut comp, cc.clone(), 0.25);
    assert!(hub.learning.is_none());
    assert!(comp.control_maps.iter().any(|m| m.source == cc && m.target == ControlTarget::LayerOpacity(id)));
    send(&mut hub, &mut comp, cc.clone(), 0.75);
    assert!((comp.layer_mut(id).unwrap().opacity - 0.75).abs() < 1e-3);

    // An OSC toggle (TouchOSC style 1/0) follows the value.
    comp.control_maps.push(ControlMap::new(osc("/t/bypass"), ControlTarget::LayerFxBypass(id)));
    send(&mut hub, &mut comp, osc("/t/bypass"), 1.0);
    assert!(comp.layer_mut(id).unwrap().fx_bypass);
    send(&mut hub, &mut comp, osc("/t/bypass"), 0.0);
    assert!(!comp.layer_mut(id).unwrap().fx_bypass);
}

#[test]
fn surface_widgets_drive_bindings() {
    use phosphor_engine::{Binding, ValueRange, WidgetKind};
    let mut hub = ControlHub::new();
    let mut comp = Composition::default();
    let a = comp.add_layer().id;
    let b = comp.add_layer().id;
    // A fader driving two layers: one straight 0.2–0.8, one inverted.
    let fader = comp.surface.add(WidgetKind::Fader);
    let w = comp.surface.widget_mut(fader).unwrap();
    w.bindings.push(Binding { target: ControlTarget::LayerOpacity(a), range: ValueRange { min: 0.2, max: 0.8, invert: false }, ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    w.bindings.push(Binding { target: ControlTarget::LayerOpacity(b), range: ValueRange { min: 0.0, max: 1.0, invert: true }, ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    // A MIDI knob mapped to the fader.
    let cc = ControlSource::MidiCc { channel: 0, cc: 7 };
    comp.control_maps.push(ControlMap::new(cc.clone(), ControlTarget::Surface(fader)));
    send(&mut hub, &mut comp, cc.clone(), 0.5);
    assert!((comp.surface.widget(fader).unwrap().value - 0.5).abs() < 1e-3);
    assert!((comp.layer_mut(a).unwrap().opacity - 0.5).abs() < 1e-3);
    assert!((comp.layer_mut(b).unwrap().opacity - 0.5).abs() < 1e-3);
    send(&mut hub, &mut comp, cc.clone(), 1.0);
    assert!((comp.layer_mut(a).unwrap().opacity - 0.8).abs() < 1e-3);
    assert!(comp.layer_mut(b).unwrap().opacity < 1e-3);

    // A key flips a surface toggle, which switches a layer.
    let tog = comp.surface.add(WidgetKind::Toggle);
    comp.surface.widget_mut(tog).unwrap().bindings.push(Binding { target: ControlTarget::LayerEnabled(a), range: phosphor_engine::ValueRange::default(), ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    let key = ControlSource::Key { key: "T".into() };
    comp.control_maps.push(ControlMap::new(key.clone(), ControlTarget::Surface(tog)));
    send(&mut hub, &mut comp, key.clone(), 1.0);
    send(&mut hub, &mut comp, key.clone(), 0.0);
    assert_eq!(comp.surface.widget(tog).unwrap().value, 1.0);
    assert!(comp.layer_mut(a).unwrap().enabled);
    send(&mut hub, &mut comp, key.clone(), 1.0);
    assert!(!comp.layer_mut(a).unwrap().enabled);

    // Two widgets driving each other don't loop forever.
    let x = comp.surface.add(WidgetKind::Slider);
    let y = comp.surface.add(WidgetKind::Slider);
    comp.surface.widget_mut(x).unwrap().bindings.push(Binding { target: ControlTarget::Surface(y), range: phosphor_engine::ValueRange::default(), ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    comp.surface.widget_mut(y).unwrap().bindings.push(Binding { target: ControlTarget::Surface(x), range: phosphor_engine::ValueRange::default(), ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    let mut out = Vec::new();
    set_target(&mut comp, &ControlTarget::Surface(x), 0.3, &mut out);
    assert!((comp.surface.widget(y).unwrap().value - 0.3).abs() < 1e-3);

    // A switched-off mapping does nothing; Listen catches the next input.
    comp.control_maps.iter_mut().for_each(|m| m.enabled = false);
    send(&mut hub, &mut comp, cc.clone(), 0.0);
    assert!((comp.layer_mut(a).unwrap().opacity - 0.8).abs() < 1e-3);
    hub.listen_source = true;
    send(&mut hub, &mut comp, ControlSource::Osc { address: "/x".into() }, 0.4);
    assert_eq!(hub.heard, Some(ControlSource::Osc { address: "/x".into() }));
    assert!(!hub.listen_source);
}

/// Reading a control back gives what was set (feedback, surfaces and the remote rely on it).
#[test]
fn get_target_reads_back_what_set_target_wrote() {
    reads_back(Composition::starter());
}

#[path = "../../../phosphor-engine/tests/common/mod.rs"]
mod common;

/// The same with one of everything: slices, masks, groups, comps, lasers, every Control Surface widget.
#[test]
fn every_control_of_a_full_project_reads_back() {
    let mut comp = common::everything();
    comp.control_prefs = Default::default();
    reads_back(comp);
}

fn reads_back(mut comp: Composition) {
    let mut out = Vec::new();
    let mut checked = 0;
    for (t, name) in all_targets(&comp) {
        if get_target(&comp, &t).is_none() {
            continue;
        }
        for v in [0.0, 0.3, 1.0] {
            set_target(&mut comp, &t, v, &mut out);
            let back = get_target(&comp, &t).unwrap();
            let toggle = is_toggle(&comp, &t);
            let choice = matches!(t, ControlTarget::App(AppControl::LaunchTiming | AppControl::LaunchStyle | AppControl::SurfacePage) | ControlTarget::LayerDirection(_) | ControlTarget::LayerBlend(_))
                || matches!(t, ControlTarget::Surface(id) if comp.surface.widgets.iter().any(|w| w.id == id && w.kind == phosphor_engine::WidgetKind::Choices));
            let want = if toggle { if v > 0.5 { 1.0 } else { 0.0 } } else { v };
            if choice {
                let mut again = Vec::new();
                let before = comp.clone();
                set_target(&mut comp, &t, back, &mut again);
                assert_eq!(comp, before, "{name}: choice {v} read back as {back} picks another option");
            } else {
                assert!((back - want).abs() < 0.01, "{name}: set {v}, read back {back}");
            }
        }
        checked += 1;
    }
    assert!(checked > 10, "only {checked} targets checked");
}

/// A TouchOSC-style device that sent a built-in address gets changes made elsewhere, once each.
#[test]
fn osc_feedback_reaches_the_sender() {
    use std::net::UdpSocket;
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_571, feedback: true, feedback_port: 18_572, soft_takeover: false, dmx_in: false, ..Default::default() });
    let device = UdpSocket::bind("127.0.0.1:18572").unwrap();
    device.set_read_timeout(Some(std::time::Duration::from_millis(500))).unwrap();
    let msg = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage { addr: "/phosphor/master".into(), args: vec![rosc::OscType::Float(0.8)] })).unwrap();
    device.send_to(&msg, "127.0.0.1:18571").unwrap();
    let mut comp = Composition::starter();
    for _ in 0..50 {
        hub.poll(&mut comp);
        if hub.last.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    hub.apply(&mut comp, 0.0);
    assert!((comp.master_fade - 0.8).abs() < 1e-3, "controller moved master");
    hub.feedback(&comp, 1.0); // first contact: everything once
    let mut buf = [0u8; 4096];
    while device.recv(&mut buf).is_ok() {}
    comp.master_fade = 0.25; // moved with the mouse
    hub.feedback(&comp, 2.0);
    let n = device.recv(&mut buf).expect("feedback for the master fader");
    let (_, packet) = rosc::decoder::decode_udp(&buf[..n]).unwrap();
    let rosc::OscPacket::Message(m) = packet else { panic!("bundle") };
    assert_eq!(m.addr, "/phosphor/master");
    assert_eq!(m.args, vec![rosc::OscType::Float(0.25)]);
    hub.feedback(&comp, 3.0); // unchanged: nothing more
    assert!(device.recv(&mut buf).is_err(), "unchanged values must not be resent");
}

/// A Control Surface fader with a Send OSC address reaches another app when it moves, once per change.
#[test]
fn surface_widgets_send_osc_to_another_app() {
    use std::net::UdpSocket;
    let app = UdpSocket::bind("127.0.0.1:18573").unwrap();
    app.set_read_timeout(Some(std::time::Duration::from_millis(500))).unwrap();
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_574, feedback: false, feedback_port: 18_575, soft_takeover: false, dmx_in: false, ..Default::default() });
    let mut comp = Composition::starter();
    comp.surface.osc_host = "127.0.0.1".into();
    comp.surface.osc_port = 18_573;
    comp.surface.widgets.push(phosphor_engine::SurfaceWidget { id: 77, kind: phosphor_engine::WidgetKind::Fader, value: 0.4, osc_out: "/lights/dim".into(), ..Default::default() });
    hub.surface_osc(&comp);
    let mut buf = [0u8; 1024];
    let n = app.recv(&mut buf).expect("the fader's value");
    let (_, packet) = rosc::decoder::decode_udp(&buf[..n]).unwrap();
    let rosc::OscPacket::Message(m) = packet else { panic!("bundle") };
    assert_eq!(m.addr, "/lights/dim");
    assert_eq!(m.args, vec![rosc::OscType::Float(0.4)]);
    hub.surface_osc(&comp);
    assert!(app.recv(&mut buf).is_err(), "unchanged: not sent again");
    comp.surface.widgets.last_mut().unwrap().value = 0.9; // a phone moved it
    hub.surface_osc(&comp);
    let n = app.recv(&mut buf).expect("the new value");
    let (_, packet) = rosc::decoder::decode_udp(&buf[..n]).unwrap();
    let rosc::OscPacket::Message(m) = packet else { panic!("bundle") };
    assert_eq!(m.args, vec![rosc::OscType::Float(0.9)]);
}

/// A virtual MIDI device on this Mac sends 128 BPM clock with a Start; the hub's MIDI clock locks to it.
/// Only with PHOSPHOR_MIDI_TEST=1: the device is real for the whole Mac, so a Phosphor running at the same time sees it
/// come and go ("MIDI disconnected: Phosphor Test Clock").
#[cfg(target_os = "macos")]
#[test]
fn locks_to_midi_clock_from_a_real_midi_port() {
    use midir::os::unix::VirtualOutput;
    if std::env::var_os("PHOSPHOR_MIDI_TEST").is_none() {
        return;
    }
    let Ok(out) = midir::MidiOutput::new("phosphor-test") else { return };
    let Ok(mut port) = out.create_virtual("Phosphor Test Clock") else { return };
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_581, feedback: false, feedback_port: 18_582, soft_takeover: false, dmx_in: false, ..Default::default() });
    // (MIDI opens on another thread.)
    for _ in 0..200 {
        hub.watch_midi_devices();
        if !hub.midi_ports.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(hub.midi_ports.iter().any(|p| p.contains("Phosphor Test Clock")), "virtual port not opened: {:?}", hub.midi_ports);
    let start = std::time::Instant::now();
    let tick = std::time::Duration::from_secs_f64(60.0 / 128.0 / 24.0);
    port.send(&[0xFA]).unwrap();
    for i in 0..60u32 {
        port.send(&[0xF8]).unwrap();
        std::thread::sleep((start + tick * (i + 1)).saturating_duration_since(std::time::Instant::now()));
    }
    std::thread::sleep(std::time::Duration::from_millis(20));
    let now = 100.0;
    hub.poll_clock(now);
    let bpm = hub.midi_clock.bpm().expect("tempo from the ticks");
    assert!((bpm - 128.0).abs() < 2.0, "bpm {bpm}");
    assert!(hub.midi_clock.active(now));
    let (_, beats) = hub.midi_clock.position().expect("running after Start");
    assert!((beats - 59.0 / 24.0).abs() < 0.01, "beats {beats}");
}

/// A controller whose cable slips out and straight back in works again, also when it was gone for less than one look
/// at the list of devices. Only with PHOSPHOR_MIDI_TEST=1 (like the one above).
#[cfg(target_os = "macos")]
#[test]
fn a_midi_device_gone_for_a_moment_works_again() {
    use midir::os::unix::VirtualOutput;
    if std::env::var_os("PHOSPHOR_MIDI_TEST").is_none() {
        return;
    }
    let device = || midir::MidiOutput::new("phosphor-test").unwrap().create_virtual("Phosphor Test Knobs").unwrap();
    let mut port = device();
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_591, feedback: false, feedback_port: 18_592, soft_takeover: false, dmx_in: false, ..Default::default() });
    // The app asks every frame.
    let wait = |hub: &mut ControlHub, secs: f32| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs_f32(secs);
        while std::time::Instant::now() < end {
            hub.watch_midi_devices();
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    };
    let heard = |hub: &mut ControlHub, port: &mut midir::MidiOutputConnection| {
        while hub.rx.try_recv().is_ok() {}
        port.send(&[0xB0, 7, 100]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        hub.rx.try_recv().is_ok()
    };
    wait(&mut hub, 3.0);
    assert!(heard(&mut hub, &mut port), "works to begin with");
    drop(port);
    std::thread::sleep(std::time::Duration::from_millis(700));
    let mut port = device();
    wait(&mut hub, 5.0);
    assert!(heard(&mut hub, &mut port), "works again");
}

#[test]
fn groups_answer_layer_mix_targets() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::default();
    let a = comp.add_layer().id;
    let b = comp.add_layer().id;
    let g = comp.create_group(&[a, b]).unwrap();
    let osc = |a: String| ControlSource::Osc { address: a };

    send(&mut hub, &mut comp, osc(format!("/phosphor/layer/{g}/opacity")), 0.25);
    assert!((comp.group(g).unwrap().opacity - 0.25).abs() < 1e-6);
    assert_eq!(get_target(&comp, &ControlTarget::LayerOpacity(g)), Some(0.25));
    send(&mut hub, &mut comp, osc(format!("/phosphor/layer/{g}/on")), 0.0);
    assert!(!comp.group(g).unwrap().enabled);
    // Members are untouched, and the group is listed as a target.
    assert!(comp.layers.iter().all(|l| l.opacity == 1.0 && l.enabled));
    assert!(all_targets(&comp).iter().any(|(t, _)| *t == ControlTarget::LayerFxBypass(g)));
}

#[test]
fn colour_widget_sends_red_green_blue() {
    let mut comp = Composition::default();
    let a = comp.add_layer().id;
    let b = comp.add_layer().id;
    let id = comp.surface.add(phosphor_engine::WidgetKind::Color);
    let w = comp.surface.widget_mut(id).unwrap();
    w.bindings.push(phosphor_engine::Binding { target: ControlTarget::LayerOpacity(a), range: phosphor_engine::ValueRange::default(), ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    w.bindings_y.push(phosphor_engine::Binding { target: ControlTarget::LayerOpacity(b), range: phosphor_engine::ValueRange::default(), ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    let mut out = Vec::new();
    set_target(&mut comp, &ControlTarget::SurfaceY(id), 1.0, &mut out);
    // Hue 0, full saturation and brightness = pure red.
    set_target(&mut comp, &ControlTarget::Surface(id), 0.0, &mut out);
    assert_eq!((comp.layer_mut(a).unwrap().opacity, comp.layer_mut(b).unwrap().opacity), (1.0, 0.0));
    // A third of the way round = green.
    set_target(&mut comp, &ControlTarget::Surface(id), 1.0 / 3.0, &mut out);
    assert!(comp.layer_mut(a).unwrap().opacity < 0.01 && comp.layer_mut(b).unwrap().opacity > 0.99);
}

#[test]
fn a_knob_sets_a_hand_modulator_and_osc_has_an_address() {
    let mut comp = Composition::default();
    comp.modulators.push(phosphor_engine::Modulator { id: 7, name: "Knob".into(), signal: phosphor_engine::Modulation { source: phosphor_engine::ModSource::Hand, ..Default::default() }, chain: None, value: 0.0, looper: Default::default(), sequence: None, band: None, designer: false, data: None, event: None, ..Default::default() });
    let mut out = Vec::new();
    set_target(&mut comp, &ControlTarget::Modulator(7), 0.8, &mut out);
    assert_eq!(get_target(&comp, &ControlTarget::Modulator(7)), Some(0.8));
    assert!(all_targets(&comp).iter().any(|(t, name)| *t == ControlTarget::Modulator(7) && name.contains("Knob")));
    assert_eq!(default_osc_address(&ControlTarget::Modulator(7)), "/phosphor/modulator/7");
}

/// A dial is a control like any other: a knob or OSC sets it, it reads back, it's listed and has an address; a layer
/// duplicated with its dials keeps them driving the copy's own settings.
#[test]
fn a_dial_is_a_control_with_an_address() {
    let mut comp = Composition::default();
    let a = comp.add_layer().id;
    comp.layer_mut(a).unwrap().dials.push(phosphor_engine::MacroDial::numbered(1));
    let dial = ControlTarget::Macro { owner: a, index: 0 };
    let mut out = Vec::new();
    set_target(&mut comp, &dial, 0.6, &mut out);
    assert_eq!(get_target(&comp, &dial), Some(0.6));
    assert!(all_targets(&comp).iter().any(|(t, name)| *t == dial && name.contains("Dial 1")));
    assert_eq!(default_osc_address(&dial), format!("/phosphor/layer/{a}/dial/1"));
    assert_eq!(default_osc_address(&ControlTarget::Macro { owner: phosphor_engine::MASTER_ID, index: 2 }), "/phosphor/master/dial/3");
    // A copy's dial drives the copy.
    assert!(comp.link_driver(&dial, ControlTarget::LayerOpacity(a)));
    let copy = comp.layer(a).cloned().unwrap();
    let copy = comp.adopt_layer(copy);
    assert_ne!(copy.id, a);
    assert_eq!(copy.dials[0].targets[0].target, ControlTarget::LayerOpacity(copy.id));
}

/// Soft takeover: a fader far from the value doesn't jump it; once it passes the value it follows; a mouse move
/// in between makes it catch up again.
#[test]
fn faders_take_over_softly() {
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_576, feedback: false, feedback_port: 18_577, soft_takeover: true, dmx_in: false, ..Default::default() });
    let mut comp = Composition::starter();
    comp.master_fade = 0.5;
    let source = ControlSource::Osc { address: "/fader1".into() };
    comp.control_maps.push(phosphor_engine::ControlMap::new(source.clone(), ControlTarget::MasterFade));
    let send = |hub: &mut ControlHub, comp: &mut Composition, v: f32| {
        hub.keep_fresh(source.clone(), v, false);
        hub.apply(comp, 0.0);
    };
    send(&mut hub, &mut comp, 0.9);
    assert!((comp.master_fade - 0.5).abs() < 1e-6, "far away: no jump");
    send(&mut hub, &mut comp, 0.7);
    assert!((comp.master_fade - 0.5).abs() < 1e-6, "still above it");
    send(&mut hub, &mut comp, 0.45);
    assert!((comp.master_fade - 0.45).abs() < 1e-6, "passed the value: it follows");
    send(&mut hub, &mut comp, 0.3);
    assert!((comp.master_fade - 0.3).abs() < 1e-6);
    comp.master_fade = 0.8; // the mouse moved it
    send(&mut hub, &mut comp, 0.35);
    assert!((comp.master_fade - 0.8).abs() < 1e-6, "after a mouse move it has to catch up again");
    send(&mut hub, &mut comp, 0.79);
    assert!((comp.master_fade - 0.79).abs() < 1e-6, "near the value: caught");
}

/// The monitor keeps what came in (newest last), capped, and stops listing while paused.
#[test]
fn the_monitor_lists_incoming_messages() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::starter();
    let cc = ControlSource::MidiCc { channel: 0, cc: 7 };
    hub.inject(&mut comp, Incoming { source: cc.clone(), value: 0.25 });
    hub.inject(&mut comp, Incoming { source: ControlSource::Osc { address: "/1/fader1".into() }, value: 0.5 });
    assert_eq!(hub.recent.len(), 2);
    assert_eq!(hub.recent.back().unwrap().1, ControlSource::Osc { address: "/1/fader1".into() });
    hub.monitor_paused = true;
    hub.inject(&mut comp, Incoming { source: cc.clone(), value: 0.75 });
    assert_eq!(hub.recent.len(), 2, "paused: not listed");
    assert_eq!(hub.last.as_ref().unwrap().value, 0.75, "but still received");
    hub.monitor_paused = false;
    for i in 0..300 {
        hub.inject(&mut comp, Incoming { source: cc.clone(), value: i as f32 / 300.0 });
    }
    assert_eq!(hub.recent.len(), super::MONITOR_LEN);
}

/// A smoothed mapping glides to the new value over its time instead of jumping.
#[test]
fn smoothed_mappings_glide() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::starter();
    comp.master_fade = 0.0;
    let source = ControlSource::MidiCc { channel: 0, cc: 9 };
    let mut map = phosphor_engine::ControlMap::new(source.clone(), ControlTarget::MasterFade);
    map.fx.push(phosphor_engine::ValueFx::Smooth(1.0));
    comp.control_maps.push(map);
    hub.inject(&mut comp, Incoming { source, value: 1.0 });
    hub.apply(&mut comp, 10.0);
    assert!(comp.master_fade < 0.05, "starts where it was");
    hub.apply(&mut comp, 10.5);
    assert!(comp.master_fade > 0.5 && comp.master_fade < 0.9, "half way through: {}", comp.master_fade);
    hub.apply(&mut comp, 11.2);
    assert!((comp.master_fade - 1.0).abs() < 1e-6, "arrived");
}

#[test]
fn mask_transforms_are_controls() {
    let mut comp = Composition::default();
    let out = comp.add_output();
    let mid = comp.new_id();
    comp.outputs.iter_mut().find(|o| o.id == out).unwrap().mapping.add_mask(mid);
    let mut deferred = Vec::new();
    let x = ControlTarget::MaskTransform { mask: mid, part: 0 };
    let turn = ControlTarget::MaskTransform { mask: mid, part: 4 };
    assert_eq!(get_target(&comp, &x), Some(0.5), "centred");
    set_target(&mut comp, &x, 0.75, &mut deferred);
    set_target(&mut comp, &turn, 1.0, &mut deferred);
    let t = &comp.mask(mid).unwrap().transform;
    assert!((t.x - 0.5).abs() < 1e-5 && t.rotation == 180.0, "{t:?}");
    assert_eq!(get_target(&comp, &x), Some(0.75));
    assert_eq!(default_osc_address(&turn), format!("/phosphor/mask/{mid}/rotation"));
    assert!(all_targets(&comp).iter().any(|(t, name)| *t == x && name.ends_with("position x")));
    // Slices: the same five values.
    let sid = comp.new_id();
    comp.outputs.iter_mut().find(|o| o.id == out).unwrap().mapping.add_surface(sid);
    let sx = ControlTarget::SliceTransform { slice: sid, part: 2 };
    set_target(&mut comp, &sx, 1.0, &mut deferred);
    assert_eq!(comp.slice(sid).unwrap().transform.scale_x, 4.0);
    assert_eq!(default_osc_address(&sx), format!("/phosphor/slice/{sid}/scale_x"));
    assert!(all_targets(&comp).iter().any(|(t, _)| *t == sx));
}

#[test]
fn slices_are_controls() {
    let mut comp = Composition::default();
    let out = comp.add_output();
    let sid = comp.new_id();
    comp.outputs.iter_mut().find(|o| o.id == out).unwrap().mapping.add_surface(sid);
    let mut deferred = Vec::new();
    set_target(&mut comp, &ControlTarget::SliceOpacity(sid), 0.25, &mut deferred);
    assert_eq!(get_target(&comp, &ControlTarget::SliceOpacity(sid)), Some(0.25));
    set_target(&mut comp, &ControlTarget::SliceEnabled(sid), 0.0, &mut deferred);
    assert_eq!(get_target(&comp, &ControlTarget::SliceEnabled(sid)), Some(0.0), "0 = off");
    set_target(&mut comp, &ControlTarget::SliceEnabled(sid), FLIP, &mut deferred);
    assert_eq!(get_target(&comp, &ControlTarget::SliceEnabled(sid)), Some(1.0), "a button press flips it");
    assert_eq!(default_osc_address(&ControlTarget::SliceOpacity(sid)), format!("/phosphor/slice/{sid}/opacity"));
    assert!(all_targets(&comp).iter().any(|(t, _)| *t == ControlTarget::SliceEnabled(sid)));
    comp.control_prefs.set_locked(&ControlTarget::SliceOpacity(sid), true);
    set_target(&mut comp, &ControlTarget::SliceOpacity(sid), 1.0, &mut deferred);
    assert_eq!(comp.slice(sid).unwrap().opacity, 0.25, "locked");
}

#[test]
fn a_slice_group_is_one_control() {
    let mut comp = Composition::default();
    let out = comp.add_output();
    let (a, b, g) = (comp.new_id(), comp.new_id(), comp.new_id());
    let mapping = &mut comp.outputs.iter_mut().find(|o| o.id == out).unwrap().mapping;
    mapping.add_surface(a);
    mapping.add_surface(b);
    mapping.group_slices(g, &[a, b]);
    let mut deferred = Vec::new();
    set_target(&mut comp, &ControlTarget::SliceOpacity(g), 0.4, &mut deferred);
    // The group's own fade, on top of each slice's: both show at 40%.
    let m = &comp.outputs.iter().find(|o| o.id == out).unwrap().mapping;
    let shown = phosphor_engine::Mapping::animated(std::borrow::Cow::Borrowed(m), &Default::default(), 1.0);
    assert!(shown.surfaces.iter().all(|s| (s.opacity - 0.4).abs() < 1e-6));
    assert_eq!(comp.slice(a).unwrap().opacity, 1.0, "each slice keeps its own");
    set_target(&mut comp, &ControlTarget::SliceEnabled(g), FLIP, &mut deferred);
    let m = &comp.outputs.iter().find(|o| o.id == out).unwrap().mapping;
    assert_eq!(m.shown().count(), 0, "off: neither shows");
    assert!(all_targets(&comp).iter().any(|(t, _)| *t == ControlTarget::SliceOpacity(g)));
}

#[test]
fn a_glide_moves_a_target_over_time() {
    let mut comp = Composition::default();
    let mut hub = ControlHub::new();
    let xf = ControlTarget::App(AppControl::Crossfader);
    comp.crossfader = 0.0;
    hub.glide_to(xf.clone(), 0.0, 1.0, 10.0, 2.0);
    assert_eq!(hub.glide_target(&xf), Some(1.0));
    hub.apply(&mut comp, 11.0);
    assert!(comp.crossfader > 0.5 && comp.crossfader < 1.0, "half-way in time, eased past half: {}", comp.crossfader);
    hub.apply(&mut comp, 12.5);
    assert_eq!(comp.crossfader, 1.0);
    assert_eq!(hub.glide_target(&xf), None, "arrived");
}

#[test]
fn delayed_moves_land_later() {
    let mut hub = ControlHub::new();
    hub.soft_takeover = true;
    let mut comp = Composition::starter();
    comp.master_fade = 0.0;
    let source = ControlSource::MidiCc { channel: 0, cc: 10 };
    let mut map = phosphor_engine::ControlMap::new(source.clone(), ControlTarget::MasterFade);
    map.fx.push(phosphor_engine::ValueFx::Delay(0.5));
    comp.control_maps.push(map);
    hub.inject(&mut comp, Incoming { source, value: 0.8 });
    hub.apply(&mut comp, 10.0);
    assert_eq!(comp.master_fade, 0.0, "not yet");
    hub.apply(&mut comp, 10.4);
    assert_eq!(comp.master_fade, 0.0);
    hub.apply(&mut comp, 10.51);
    assert!((comp.master_fade - 0.8).abs() < 1e-6, "half a second later");
    // The fader keeps moving (soft takeover on): every move lands, late.
    hub.inject(&mut comp, Incoming { source: ControlSource::MidiCc { channel: 0, cc: 10 }, value: 0.9 });
    hub.apply(&mut comp, 10.6);
    hub.apply(&mut comp, 11.11);
    assert!((comp.master_fade - 0.9).abs() < 1e-6, "{}", comp.master_fade);
}

#[test]
fn slice_effects_are_controls_and_copies_get_their_own() {
    let mut comp = Composition::default();
    let out = comp.add_output();
    let sid = comp.new_id();
    comp.outputs.iter_mut().find(|o| o.id == out).unwrap().mapping.add_surface(sid);
    let fx = comp.new_effect("invert").unwrap();
    let fid = fx.id;
    comp.effects_mut(sid).expect("a slice has a chain").push(fx);
    let mut deferred = Vec::new();
    set_target(&mut comp, &ControlTarget::EffectMix(fid), 0.25, &mut deferred);
    assert_eq!(comp.effects(sid).unwrap()[0].mix, 0.25, "found through all_effects");
    assert!(all_targets(&comp).iter().any(|(t, _)| *t == ControlTarget::EffectMix(fid)));
    let copy = comp.duplicate_slice(sid).unwrap();
    let copied = comp.effects(copy).unwrap()[0].id;
    assert_ne!(copied, fid, "its own effect, not a second handle on the first");
    assert_eq!(comp.slice(copy).unwrap().name, "Surface 1 copy");
}

#[test]
fn corner_pin_corners_are_controls() {
    let mut comp = Composition::default();
    let id = comp.add_layer().id;
    let t = ControlTarget::LayerCorner { layer: id, point: 5 };
    assert!(!all_targets(&comp).iter().any(|(x, _)| *x == t), "only while pinned");
    comp.layer_mut(id).unwrap().transform.corners = Some([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    let mut deferred = Vec::new();
    set_target(&mut comp, &t, 0.7, &mut deferred);
    assert_eq!(comp.layer_mut(id).unwrap().transform.corners.unwrap()[2], [1.0, 0.7], "bottom-right y");
    assert_eq!(get_target(&comp, &t), Some(0.7));
    assert_eq!(default_osc_address(&t), format!("/phosphor/layer/{id}/corner/3/y"));
}

/// Scale X / Y, depth, tilts and crop are controls too (mappable, keyable on the timeline), with their own OSC address.
#[test]
fn transform_parts_are_controls() {
    let mut comp = Composition::default();
    let id = comp.add_layer().id;
    let tilt = ControlTarget::LayerTransform { layer: id, part: 3 };
    let crop = ControlTarget::LayerTransform { layer: id, part: 8 };
    assert!(all_targets(&comp).iter().any(|(x, _)| *x == tilt));
    let mut deferred = Vec::new();
    set_target(&mut comp, &tilt, 1.0, &mut deferred);
    set_target(&mut comp, &crop, 0.5, &mut deferred);
    let t = &comp.layer_mut(id).unwrap().transform;
    assert_eq!((t.tilt_x, t.crop[3]), (80.0, 0.25));
    assert_eq!(get_target(&comp, &crop), Some(0.5));
    assert_eq!(default_osc_address(&tilt), format!("/phosphor/layer/{id}/tilt_x"));
    assert_eq!(default_osc_address(&ControlTarget::LayerTransform { layer: id, part: 2 }), format!("/phosphor/layer/{id}/z_depth"));
}

/// Text size / outline / line spacing, a shader fade's settings and a mixer plugin's settings are controls too
/// (mappable, keyable on the timeline), each with its own OSC address.
#[test]
fn text_fade_and_mixer_settings_are_controls() {
    let mut comp = Composition::default();
    let id = comp.add_layer().id;
    comp.layer_mut(id).unwrap().source = phosphor_engine::SourceSpec::Text(crate::text::default_style());
    let size = ControlTarget::TextPart { layer: id, part: 0 };
    let spacing = ControlTarget::TextPart { layer: id, part: 2 };
    assert!(all_targets(&comp).iter().any(|(x, _)| *x == size));
    let mut deferred = Vec::new();
    set_target(&mut comp, &size, 1.0, &mut deferred);
    set_target(&mut comp, &spacing, 0.0, &mut deferred);
    let phosphor_engine::SourceSpec::Text(style) = &comp.layer_mut(id).unwrap().source else { panic!("text") };
    assert_eq!((style.size, style.line_spacing), (0.8, 0.6));
    assert_eq!(get_target(&comp, &size), Some(1.0));
    assert_eq!(default_osc_address(&spacing), format!("/phosphor/layer/{id}/text_line_spacing"));
    // A shader fade's setting (not its progress), when the layer fades with a shader that has one.
    if let Some(desc) = phosphor_engine::shaders::all_transitions().into_iter().find(|d| d.params.len() > 1) {
        let index = (0..desc.params.len()).find(|i| Some(*i) != phosphor_engine::shaders::progress_index(desc)).unwrap();
        let l = comp.layer_mut(id).unwrap();
        l.transition_kind = phosphor_engine::TransitionKind::Shader;
        l.transition_effect = desc.id.to_string();
        let t = ControlTarget::TransitionParam { layer: id, index };
        assert!(all_targets(&comp).iter().any(|(x, _)| *x == t));
        set_target(&mut comp, &t, 1.0, &mut deferred);
        assert_eq!(comp.layer_mut(id).unwrap().transition_values[index], desc.params[index].max);
        assert_eq!(get_target(&comp, &t), Some(1.0));
    }
    assert_eq!(default_osc_address(&ControlTarget::MixerParam { layer: id, index: 1 }), format!("/phosphor/layer/{id}/mixer/2"));
}

/// Lights are controls: a moving head's pan / tilt / dimmer / motion size and any light's brightness.
#[test]
fn lights_are_controls() {
    let mut comp = Composition::default();
    comp.dmx.fixtures.push(phosphor_engine::Fixture { id: 5, name: "Head".into(), shape: phosphor_engine::FixtureShape::MovingHead, ..Default::default() });
    comp.dmx.fixtures.push(phosphor_engine::Fixture { id: 6, name: "Strip".into(), ..Default::default() });
    let pan = ControlTarget::Fixture { fixture: 5, param: 0 };
    let mut deferred = Vec::new();
    set_target(&mut comp, &pan, 0.25, &mut deferred);
    assert_eq!(comp.dmx.fixtures[0].pan, 0.25);
    assert_eq!(get_target(&comp, &pan), Some(0.25));
    assert_eq!(default_osc_address(&ControlTarget::Fixture { fixture: 5, param: 3 }), "/phosphor/light/5/motion_size");
    let all = all_targets(&comp);
    assert_eq!(all.iter().filter(|(t, _)| matches!(t, ControlTarget::Fixture { fixture: 5, .. })).count(), 5);
    assert_eq!(all.iter().filter(|(t, _)| matches!(t, ControlTarget::Fixture { fixture: 6, .. })).count(), 1, "a strip: brightness only");
    comp.control_prefs.set_locked(&pan, true);
    set_target(&mut comp, &pan, 0.9, &mut deferred);
    assert_eq!(comp.dmx.fixtures[0].pan, 0.25, "locked");
}

/// A moving head's extra channels (gobo, zoom…) go out after its layout and are controls too.
#[test]
fn extra_light_channels() {
    let mut comp = Composition::default();
    let mut f = phosphor_engine::Fixture { id: 5, name: "Head".into(), shape: phosphor_engine::FixtureShape::MovingHead, universe: 0, channel: 1, ..Default::default() };
    f.extra = vec![phosphor_engine::ExtraChannel { name: "Gobo".into(), value: 0.0 }, phosphor_engine::ExtraChannel { name: "Zoom".into(), value: 0.0 }];
    comp.dmx.fixtures.push(f);
    let zoom = ControlTarget::Fixture { fixture: 5, param: 6 };
    set_target(&mut comp, &zoom, 0.5, &mut Vec::new());
    assert_eq!(get_target(&comp, &zoom), Some(0.5));
    assert!(all_targets(&comp).iter().any(|(t, n)| *t == zoom && n == "Light Head · Zoom"));
    assert_eq!(default_osc_address(&zoom), "/phosphor/light/5/extra/2");
    let mut universes = std::collections::BTreeMap::new();
    comp.dmx.fixtures[0].write(&[[255, 0, 0, 255]], &mut universes, 0.0);
    let u = universes[&0];
    // Rgb8 = 8 channels, then Gobo (0) and Zoom (128); nothing after.
    assert_eq!((u[8], u[9], u[10]), (0, 128, 0));
    assert_eq!(comp.dmx.fixtures[0].next_free(), (0, 11));
}

#[test]
fn soft_takeover_waits_or_glides() {
    let source = ControlSource::MidiCc { channel: 0, cc: 11 };
    let setup = || {
        let mut comp = Composition::starter();
        comp.master_fade = 0.2;
        comp.control_maps.push(phosphor_engine::ControlMap::new(source.clone(), ControlTarget::MasterFade));
        comp
    };
    // Waiting (the default): a fader far away does nothing until it comes within the distance.
    let mut hub = ControlHub::new();
    hub.soft_takeover = true;
    let mut comp = setup();
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.9 });
    hub.apply(&mut comp, 1.0);
    assert_eq!(comp.master_fade, 0.2);
    hub.pickup_near = 0.1;
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.28 });
    hub.apply(&mut comp, 1.1);
    assert!((comp.master_fade - 0.28).abs() < 1e-6, "caught within 10%: {}", comp.master_fade);
    // Glide: the value travels to the fader and then follows it.
    let mut hub = ControlHub::new();
    hub.soft_takeover = true;
    hub.takeover_glide = true;
    let mut comp = setup();
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.9 });
    hub.apply(&mut comp, 2.0);
    hub.apply(&mut comp, 2.15);
    assert!(comp.master_fade > 0.3 && comp.master_fade < 0.9, "on its way: {}", comp.master_fade);
    hub.apply(&mut comp, 2.5);
    assert!((comp.master_fade - 0.9).abs() < 1e-6, "arrived: {}", comp.master_fade);
    hub.inject(&mut comp, Incoming { source, value: 0.85 });
    hub.apply(&mut comp, 2.6);
    assert!((comp.master_fade - 0.85).abs() < 1e-6, "follows the fader once there: {}", comp.master_fade);
}

#[test]
fn a_mappings_own_pickup_wins_over_the_app_setting() {
    use phosphor_engine::{Pickup, ValueFx};
    let source = ControlSource::MidiCc { channel: 0, cc: 12 };
    let setup = |p: Pickup| {
        let mut comp = Composition::starter();
        comp.master_fade = 0.2;
        let mut map = phosphor_engine::ControlMap::new(source.clone(), ControlTarget::MasterFade);
        map.fx.push(ValueFx::Pickup(p));
        comp.control_maps.push(map);
        comp
    };
    // App-wide soft takeover on, this mapping jumps.
    let mut hub = ControlHub::new();
    hub.soft_takeover = true;
    let mut comp = setup(Pickup::Jump);
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.9 });
    hub.apply(&mut comp, 1.0);
    assert!((comp.master_fade - 0.9).abs() < 1e-6, "jumps: {}", comp.master_fade);
    // App-wide off, this mapping waits.
    let mut hub = ControlHub::new();
    hub.soft_takeover = false;
    let mut comp = setup(Pickup::Wait);
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.9 });
    hub.apply(&mut comp, 1.0);
    assert_eq!(comp.master_fade, 0.2, "waits for the fader");
    // App-wide off, this mapping glides.
    let mut hub = ControlHub::new();
    hub.soft_takeover = false;
    let mut comp = setup(Pickup::Glide);
    hub.inject(&mut comp, Incoming { source, value: 0.9 });
    hub.apply(&mut comp, 2.0);
    hub.apply(&mut comp, 2.15);
    assert!(comp.master_fade > 0.3 && comp.master_fade < 0.9, "on its way: {}", comp.master_fade);
}

#[test]
fn fall_holds_peaks() {
    let mut hub = ControlHub::new();
    hub.soft_takeover = true;
    let mut comp = Composition::starter();
    comp.master_fade = 0.0;
    let source = ControlSource::MidiCc { channel: 0, cc: 12 };
    let mut map = phosphor_engine::ControlMap::new(source.clone(), ControlTarget::MasterFade);
    map.fx.push(phosphor_engine::ValueFx::Fall(1.0));
    comp.control_maps.push(map);
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.9 });
    hub.apply(&mut comp, 1.0);
    assert!((comp.master_fade - 0.9).abs() < 1e-6, "a rise lands at once (and skips soft takeover)");
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.1 });
    hub.apply(&mut comp, 1.0);
    hub.apply(&mut comp, 1.3);
    assert!(comp.master_fade > 0.2 && comp.master_fade < 0.9, "falling: {}", comp.master_fade);
    hub.inject(&mut comp, Incoming { source: source.clone(), value: 0.1 });
    hub.apply(&mut comp, 1.6);
    hub.apply(&mut comp, 2.1);
    assert!((comp.master_fade - 0.1).abs() < 1e-6, "down after the fall time (repeats didn't restart it): {}", comp.master_fade);
}

#[test]
fn endless_knobs_and_dead_bands() {
    let mut hub = ControlHub::new();
    hub.soft_takeover = true;
    let mut comp = Composition::starter();
    comp.master_fade = 0.5;
    let knob = ControlSource::MidiCc { channel: 0, cc: 13 };
    let mut map = phosphor_engine::ControlMap::new(knob.clone(), ControlTarget::MasterFade);
    map.fx.push(phosphor_engine::ValueFx::Endless(0.01));
    comp.control_maps.push(map);
    // Three clicks up (CC value 3), then two down (126).
    hub.inject(&mut comp, Incoming { source: knob.clone(), value: 3.0 / 127.0 });
    hub.apply(&mut comp, 1.0);
    assert!((comp.master_fade - 0.53).abs() < 1e-5, "{}", comp.master_fade);
    hub.inject(&mut comp, Incoming { source: knob, value: 126.0 / 127.0 });
    hub.apply(&mut comp, 1.1);
    assert!((comp.master_fade - 0.51).abs() < 1e-5, "{}", comp.master_fade);

    let fader = ControlSource::MidiCc { channel: 0, cc: 14 };
    let mut comp = Composition::starter();
    comp.crossfader = 0.0;
    let mut map = phosphor_engine::ControlMap::new(fader.clone(), ControlTarget::App(phosphor_engine::AppControl::Crossfader));
    map.fx.push(phosphor_engine::ValueFx::DeadBand(0.05));
    comp.control_maps.push(map);
    let mut hub = ControlHub::new();
    hub.soft_takeover = false;
    for (t, v, want) in [(1.0, 0.5, 0.5), (1.1, 0.52, 0.5), (1.2, 0.48, 0.5), (1.3, 0.56, 0.56)] {
        hub.inject(&mut comp, Incoming { source: fader.clone(), value: v });
        hub.apply(&mut comp, t);
        assert!((comp.crossfader - want).abs() < 1e-6, "{v} → {} (wanted {want})", comp.crossfader);
    }
}

#[test]
fn osc_wildcards_match_like_the_spec() {
    use super::osc_match as m;
    assert!(m("/fader/*", "/fader/12") && !m("/fader/*", "/fader/1/x"), "* stays inside one part");
    assert!(m("/btn/?", "/btn/3") && !m("/btn/?", "/btn/33"));
    assert!(m("/btn/[1-4]", "/btn/2") && !m("/btn/[1-4]", "/btn/5") && m("/btn/[!1-4]", "/btn/5"));
    assert!(m("/{deck,mixer}/x", "/mixer/x") && !m("/{deck,mixer}/x", "/fx/x"));
    assert!(m("/a*z", "/abcz") && m("/a*z", "/az") && !m("/a*z", "/abc"));
    assert!(m("/a**z", "/abcz") && m("/*", "/anything") && m("/*a*b*", "/xxaxxbxx"));
    // A pattern made to take forever gives up quickly (it counts as no match).
    let started = std::time::Instant::now();
    assert!(!m(&format!("/{}z", "*a".repeat(24)), &format!("/{}", "a".repeat(60))));
    assert!(started.elapsed() < std::time::Duration::from_millis(50), "{:?}", started.elapsed());
}

/// A value that isn't a number never lands in a control.
#[test]
fn not_a_number_is_dropped() {
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_796, feedback: false, soft_takeover: false, ..Default::default() });
    let mut comp = Composition::starter();
    comp.master_fade = 0.6;
    comp.control_maps.push(phosphor_engine::ControlMap::new(ControlSource::Osc { address: "/m".into() }, ControlTarget::MasterFade));
    for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        hub.inject(&mut comp, Incoming { source: ControlSource::Osc { address: "/m".into() }, value: v });
        hub.apply(&mut comp, 0.0);
        let mut out = Vec::new();
        crate::control::set_target(&mut comp, &ControlTarget::MasterFade, v, &mut out);
        assert_eq!(comp.master_fade, 0.6, "{v}");
    }
}

/// A mapping with a wildcard address catches matching messages; a second OSC port also listens.
#[test]
fn wildcard_mappings_and_extra_osc_ports() {
    use std::net::UdpSocket;
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_591, osc_extra_ports: vec![18_592], feedback: false, soft_takeover: false, ..Default::default() });
    assert!(hub.osc_status.contains("18592"), "{}", hub.osc_status);
    let mut comp = Composition::starter();
    comp.control_maps.push(phosphor_engine::ControlMap::new(ControlSource::Osc { address: "/deck/*/level".into() }, ControlTarget::MasterFade));
    let send = UdpSocket::bind("127.0.0.1:0").unwrap();
    let msg = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage { addr: "/deck/2/level".into(), args: vec![rosc::OscType::Float(0.35)] })).unwrap();
    send.send_to(&msg, "127.0.0.1:18592").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while (comp.master_fade - 0.35).abs() > 1e-6 && std::time::Instant::now() < deadline {
        hub.poll(&mut comp);
        hub.apply(&mut comp, 0.0);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!((comp.master_fade - 0.35).abs() < 1e-6, "{}", comp.master_fade);
}

#[test]
fn a_fader_covers_only_a_limited_slider() {
    let mut hub = ControlHub::new();
    hub.soft_takeover = false;
    let mut comp = Composition::starter();
    let source = ControlSource::MidiCc { channel: 0, cc: 15 };
    comp.control_maps.push(phosphor_engine::ControlMap::new(source.clone(), ControlTarget::MasterFade));
    comp.control_prefs.set_limit(&ControlTarget::MasterFade, true, Some(0.5));
    for (t, v, want) in [(1.0, 0.0, 0.5), (1.1, 1.0, 1.0), (1.2, 0.5, 0.75)] {
        hub.inject(&mut comp, Incoming { source: source.clone(), value: v });
        hub.apply(&mut comp, t);
        assert!((comp.master_fade - want).abs() < 1e-5, "{v} → {} (wanted {want})", comp.master_fade);
    }
}

#[test]
fn osc_words_reach_text_layers() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::starter();
    let id = comp.add_layer().id;
    comp.layer_mut(id).unwrap().source = phosphor_engine::SourceSpec::Text(crate::text::default_style());
    let text = |c: &Composition| match &c.layers.iter().find(|l| l.id == id).unwrap().source {
        phosphor_engine::SourceSpec::Text(t) => t.text.clone(),
        _ => String::new(),
    };
    hub.inject_text(&format!("/phosphor/layer/{id}/text"), "Hello");
    hub.apply(&mut comp, 1.0);
    assert_eq!(text(&comp), "Hello", "built-in address");
    comp.control_maps.push(phosphor_engine::ControlMap::new(ControlSource::Osc { address: "/lyrics/*".into() }, ControlTarget::LayerText(id)));
    hub.inject_text("/lyrics/line", "Second line");
    hub.apply(&mut comp, 1.1);
    assert_eq!(text(&comp), "Second line", "a mapped (wildcard) address");
}

/// A control with a send goes out over OSC when it changes, once per change.
#[test]
fn controls_send_their_value_out() {
    use std::net::UdpSocket;
    let app = UdpSocket::bind("127.0.0.1:18593").unwrap();
    app.set_read_timeout(Some(std::time::Duration::from_millis(500))).unwrap();
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_594, feedback: false, soft_takeover: false, ..Default::default() });
    let mut comp = Composition::starter();
    comp.surface.osc_host = "127.0.0.1".into();
    comp.surface.osc_port = 18_593;
    comp.master_fade = 0.25;
    comp.control_sends.push(phosphor_engine::ControlSend { target: ControlTarget::MasterFade, to: phosphor_engine::SendTo::Osc { address: "/lights/master".into() } });
    let mut buf = [0u8; 1024];
    let mut read = || {
        let n = app.recv(&mut buf).ok()?;
        match rosc::decoder::decode_udp(&buf[..n]).ok()?.1 {
            rosc::OscPacket::Message(m) => Some((m.addr, m.args)),
            _ => None,
        }
    };
    hub.sends(&comp);
    assert_eq!(read(), Some(("/lights/master".into(), vec![rosc::OscType::Float(0.25)])));
    hub.sends(&comp);
    assert_eq!(read(), None, "unchanged: not again");
    comp.master_fade = 0.9;
    hub.sends(&comp);
    assert_eq!(read(), Some(("/lights/master".into(), vec![rosc::OscType::Float(0.9)])));
}

/// A Choices widget picks one of a pick-one control's options (here a layer's four play directions).
#[test]
fn choices_widgets_pick_options() {
    let mut comp = Composition::starter();
    let layer = comp.add_layer().id;
    let id = comp.surface.add(phosphor_engine::WidgetKind::Choices);
    let w = comp.surface.widget_mut(id).unwrap();
    w.items = ["Fwd", "Rev", "Ping", "Rnd"].map(String::from).to_vec();
    w.bindings.push(phosphor_engine::Binding { target: ControlTarget::LayerDirection(layer), range: phosphor_engine::ValueRange::default(), ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    let pick = w.choice_value(3);
    let mut out = Vec::new();
    set_target(&mut comp, &ControlTarget::Surface(id), pick, &mut out);
    assert_eq!(comp.layers.iter().find(|l| l.id == layer).unwrap().direction, phosphor_engine::PlayDirection::Random);
    // A fader on it: anywhere in the second quarter = the second choice.
    set_target(&mut comp, &ControlTarget::Surface(id), 0.3, &mut out);
    assert_eq!(comp.layers.iter().find(|l| l.id == layer).unwrap().direction, phosphor_engine::PlayDirection::Reverse);
    assert_eq!(comp.surface.widget(id).unwrap().picked(), 1);
}

/// A multi-slider: each bar drives its own target; a controller on the widget moves every bar; the phone's
/// target reads back.
#[test]
fn multi_slider_bars_drive_their_own_targets() {
    let mut comp = Composition::starter();
    let (a, b) = (comp.add_layer().id, comp.add_layer().id);
    let id = comp.surface.add(phosphor_engine::WidgetKind::Multi);
    let w = comp.surface.widget_mut(id).unwrap();
    assert_eq!(w.bars.len(), phosphor_engine::DEFAULT_BARS);
    w.set_bar_count(2);
    assert_eq!((w.bar_at(0.2), w.bar_at(0.7), w.bar_at(1.0)), (0, 1, 1));
    for (bar, layer) in [(0, a), (1, b)] {
        w.bars[bar].bindings.push(phosphor_engine::Binding { target: ControlTarget::LayerOpacity(layer), range: phosphor_engine::ValueRange::default(), ..phosphor_engine::Binding::new(ControlTarget::MasterFade) });
    }
    let opacity = |comp: &Composition, id| comp.layers.iter().find(|l| l.id == id).unwrap().opacity;
    let mut out = Vec::new();
    let bar1 = ControlTarget::SurfaceBar { widget: id, bar: 1 };
    set_target(&mut comp, &bar1, 0.25, &mut out);
    assert_eq!(opacity(&comp, b), 0.25);
    assert_ne!(opacity(&comp, a), 0.25, "the other bar's target is left alone");
    assert_eq!(get_target(&comp, &bar1), Some(0.25));
    set_target(&mut comp, &ControlTarget::Surface(id), 0.6, &mut out);
    assert_eq!((opacity(&comp, a), opacity(&comp, b)), (0.6, 0.6), "the widget moves every bar");
    let names = all_targets(&comp);
    assert!(names.iter().any(|(t, n)| *t == bar1 && n.ends_with("bar 2")), "bars are in the target lists");
    // What the phone sends.
    let sent: ControlTarget = serde_json::from_str(r#"{"SurfaceBar":{"widget":1,"bar":1}}"#).unwrap();
    assert_eq!(sent, ControlTarget::SurfaceBar { widget: 1, bar: 1 });
    // OSC out sends every bar.
    comp.surface.osc_host = "127.0.0.1".into();
    comp.surface.widget_mut(id).unwrap().osc_out = "/eq".into();
    assert_eq!(comp.surface.osc_messages()[0].2, vec![0.6, 0.6]);
}

#[test]
fn clip_pads_show_empty_loaded_and_playing() {
    let mut comp = Composition::starter();
    let layer = comp.add_layer().id;
    let movie = phosphor_engine::SourceSpec::Movie { name: "a".into(), path: Some("/x/a.mp4".into()) };
    comp.place_clips(layer, 0, vec![("a".into(), movie.clone()), ("b".into(), movie)]);
    let lights = [0, 13, 21];
    let l = comp.layers.iter_mut().find(|l| l.id == layer).unwrap();
    l.active_clip = Some(l.clips[1].id);
    assert_eq!(super::clip_light(&comp, layer, 0, lights), Some(13), "loaded");
    assert_eq!(super::clip_light(&comp, layer, 1, lights), Some(21), "playing");
    assert_eq!(super::clip_light(&comp, layer, 5, lights), Some(0), "empty slot");
    assert_eq!(super::clip_light(&comp, 999, 0, lights), None);
}

#[test]
fn a_value_picks_a_clip() {
    let mut comp = Composition::starter();
    let layer = comp.add_layer().id;
    let movie = phosphor_engine::SourceSpec::Movie { name: "a".into(), path: Some("/x/a.mp4".into()) };
    // Clips in slots 0, 2 and 3 (slot 1 empty): a value picks among the three.
    comp.place_clips(layer, 0, vec![("a".into(), movie.clone())]);
    comp.place_clips(layer, 2, vec![("b".into(), movie.clone()), ("c".into(), movie)]);
    let mut out = Vec::new();
    set_target(&mut comp, &ControlTarget::LayerClipPick(layer), 0.5, &mut out);
    set_target(&mut comp, &ControlTarget::LayerClipPick(layer), 0.99, &mut out);
    let slots: Vec<usize> = out.iter().filter_map(|d| if let Deferred::Clip(_, s) = d { Some(*s) } else { None }).collect();
    assert_eq!(slots, vec![2, 3]);
}

/// Waits (10 s at most) until `there`.
#[cfg(target_os = "macos")]
fn wait_for(there: impl Fn() -> bool) {
    for _ in 0..1000 {
        if there() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// MIDI clock out reaches a MIDI destination at 24 pulses a beat (a virtual one made here).
#[cfg(target_os = "macos")]
#[test]
fn midi_clock_goes_out_at_the_tempo() {
    use midir::os::unix::VirtualInput;
    use std::sync::{Arc, Mutex};
    let Ok(input) = midir::MidiInput::new("phosphor-test-sink") else { return };
    let got: Arc<Mutex<Vec<u8>>> = Arc::default();
    let g = got.clone();
    let Ok(_sink) = input.create_virtual("Phosphor Clock Sink", move |_, msg, _| g.lock().unwrap().extend_from_slice(msg), ()) else { return };
    std::thread::sleep(std::time::Duration::from_millis(200));
    // One time line from the start on (a beat set back would make the clock wait for it, rightly).
    let started = std::time::Instant::now();
    let clock = super::clock_out::ClockOut::start("Phosphor Clock Sink", 0.0, 120.0).expect("a thread");
    let pulses = || got.lock().unwrap().iter().filter(|b| **b == 0xF8).count();
    wait_for(|| pulses() > 0);
    // How far the pulses are behind the beat, at best, over a while: a busy computer sends some
    // late, all at once, and a clock at the right tempo is always as close again afterwards.
    let behind = |ms: u128| {
        let (from, mut best) = (std::time::Instant::now(), f64::MAX);
        for i in 0.. {
            if i >= 15 && from.elapsed().as_millis() >= ms {
                break;
            }
            let beats = started.elapsed().as_secs_f64() * 2.0;
            clock.follow(beats, 120.0);
            best = best.min(beats * 24.0 - pulses() as f64);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        best
    };
    let (first, _, last) = (behind(250), behind(1500), behind(250));
    assert!((last - first).abs() <= 3.0, "24 pulses a beat at 120 BPM: {first:.1} pulses behind at first, {last:.1} later");
    drop(clock);
    wait_for(|| got.lock().unwrap().last() == Some(&0xFC));
    let msgs = got.lock().unwrap().clone();
    assert_eq!(msgs.first(), Some(&0xFA), "Start first");
    assert_eq!(msgs.last(), Some(&0xFC), "Stop when it ends");
}

/// Built-in OSC addresses by layer name, and with wildcards (every layer at once).
#[test]
fn osc_by_name_and_wildcard() {
    let mut hub = ControlHub::new();
    hub.soft_takeover = false;
    let mut comp = Composition::starter();
    let a = comp.add_layer().id;
    let b = comp.add_layer().id;
    comp.layer_mut(a).unwrap().name = "Intro Loop".into();
    comp.layer_mut(b).unwrap().name = "Drums".into();
    let op = |c: &Composition, id: u64| c.layers.iter().find(|l| l.id == id).unwrap().opacity;
    hub.inject(&mut comp, Incoming { source: ControlSource::Osc { address: "/phosphor/layer/intro_loop/opacity".into() }, value: 0.3 });
    hub.apply(&mut comp, 1.0);
    assert!((op(&comp, a) - 0.3).abs() < 1e-6 && op(&comp, b) == 1.0, "by name");
    hub.inject(&mut comp, Incoming { source: ControlSource::Osc { address: "/phosphor/layer/*/opacity".into() }, value: 0.6 });
    hub.apply(&mut comp, 1.1);
    assert!((op(&comp, a) - 0.6).abs() < 1e-6 && (op(&comp, b) - 0.6).abs() < 1e-6, "every layer");
}

/// MIDI timecode out reaches a MIDI destination and Phosphor's own MTC reader gets the time back.
#[cfg(target_os = "macos")]
#[test]
fn midi_timecode_goes_out() {
    use midir::os::unix::VirtualInput;
    use std::sync::{Arc, Mutex};
    // It counts quarter frames against the clock: GitHub's shared virtual Macs run it too slowly (28 in 0.6 s on
    // 2026-11-28, where a real Mac gets 60), so it runs on real Macs only.
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        return;
    }
    let Ok(input) = midir::MidiInput::new("phosphor-test-mtc") else { return };
    let mtc: Arc<Mutex<(crate::clock::Mtc, Vec<u8>)>> = Arc::default();
    let m = mtc.clone();
    let started = std::time::Instant::now();
    let Ok(_sink) = input.create_virtual("Phosphor MTC Sink", move |_, msg, _| {
        let mut m = m.lock().unwrap();
        m.1.push(msg[0]);
        if msg.len() == 2 && msg[0] == 0xF1 {
            m.0.quarter(msg[1], started.elapsed().as_secs_f64());
        }
    }, ()) else { return };
    std::thread::sleep(std::time::Duration::from_millis(200));
    let out = super::mtc_out::MtcOut::start("Phosphor MTC Sink", 3600.0).expect("a thread");
    wait_for(|| !mtc.lock().unwrap().1.is_empty());
    mtc.lock().unwrap().1.truncate(1);
    let t0 = std::time::Instant::now();
    while t0.elapsed().as_millis() < 600 {
        out.follow(3600.0 + t0.elapsed().as_secs_f64(), true);
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    drop(out);
    let m = mtc.lock().unwrap();
    assert_eq!(m.1.first(), Some(&0xF0), "a full-frame message first");
    let quarters = m.1.iter().filter(|b| **b == 0xF1).count();
    assert!((40..=70).contains(&quarters), "{quarters} quarter frames in 0.6 s (100 a second)");
    let tc = m.0.time(started.elapsed().as_secs_f64()).expect("decoded");
    assert!((tc - 3600.6).abs() < 0.3, "the time came through: {tc}");
}

/// Learning a color's red from OSC maps green and blue to the same message's next values; a color message sets all
/// three.
#[test]
fn a_colour_comes_from_one_osc_message() {
    let mut hub = ControlHub::new();
    hub.soft_takeover = false;
    let mut comp = Composition::starter();
    let layer = comp.add_layer().id;
    let desc = phosphor_engine::shaders::generator("solid").expect("solid");
    assert_eq!(desc.params[0].name, "Red", "solid has a color");
    let l = comp.layer_mut(layer).unwrap();
    l.source = phosphor_engine::SourceSpec::Generator("solid".into());
    l.generator_values = desc.defaults();
    hub.learning = Some(ControlTarget::GeneratorParam { layer, index: 0 });
    hub.inject(&mut comp, Incoming { source: ControlSource::Osc { address: "/tint".into() }, value: 0.0 });
    assert_eq!(comp.control_maps.len(), 3, "red, green and blue");
    for (addr, v) in [("/tint", 0.2), ("/tint/1", 0.5), ("/tint/2", 0.9)] {
        hub.inject(&mut comp, Incoming { source: ControlSource::Osc { address: addr.into() }, value: v });
    }
    hub.apply(&mut comp, 1.0);
    let vals = &comp.layer_mut(layer).unwrap().generator_values;
    assert!((vals[0] - 0.2).abs() < 1e-5 && (vals[1] - 0.5).abs() < 1e-5 && (vals[2] - 0.9).abs() < 1e-5, "{vals:?}");
}

/// A mapping "only while on screen" moves its control only while that control was drawn.
#[test]
fn only_while_on_screen() {
    let mut hub = ControlHub::new();
    hub.soft_takeover = false;
    let mut comp = Composition::starter();
    let src = ControlSource::Osc { address: "/knob".into() };
    let mut map = ControlMap::new(src.clone(), ControlTarget::MasterFade);
    map.only_shown = true;
    comp.control_maps.push(map);
    hub.shown = Some(Default::default());
    hub.inject(&mut comp, Incoming { source: src.clone(), value: 0.2 });
    hub.apply(&mut comp, 1.0);
    assert_eq!(comp.master_fade, 1.0, "hidden: ignored");
    hub.shown = Some([ControlTarget::MasterFade].into_iter().collect());
    hub.inject(&mut comp, Incoming { source: src, value: 0.2 });
    hub.apply(&mut comp, 1.1);
    assert!((comp.master_fade - 0.2).abs() < 1e-6, "on screen: it moves");
}

/// A controller dropped by a USB hub and plugged back: the watcher tells which came and which went.
#[test]
fn phosphors_own_midi_ports_are_no_devices() {
    for own in ["Phosphor:phosphor-out 132:0", "Phosphor:phosphor-in 129:0", "Phosphor clock:phosphor-clock 133:0", "Phosphor timecode:phosphor-mtc 134:0"] {
        assert_eq!(super::native::is_own_port(own), cfg!(target_os = "linux"), "{own}");
    }
    for device in ["nanoKONTROL2:nanoKONTROL2 _ SLIDER/KNOB 24:0", "Midi Through:Midi Through Port-0 14:0", "Phosphor Test Knobs"] {
        assert!(!super::native::is_own_port(device), "{device}");
    }
}

#[test]
fn midi_devices_coming_and_going_are_told_apart() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let (came, went) = super::device_changes(&s(&["IAC Bus", "nanoKONTROL2"]), &s(&["IAC Bus"]));
    assert!(came.is_empty() && went == s(&["nanoKONTROL2"]));
    let (came, went) = super::device_changes(&s(&["IAC Bus"]), &s(&["IAC Bus", "nanoKONTROL2"]));
    assert!(went.is_empty() && came == s(&["nanoKONTROL2"]));
}

/// "Random clip" plays another of the row's clips (never the one already playing), and only on the press.
#[test]
fn random_clip_picks_another_clip_on_the_press() {
    use phosphor_engine::{Clip, SourceSpec};
    let mut comp = Composition::default();
    let id = comp.add_layer().id;
    let l = comp.layer_mut(id).unwrap();
    for i in 0..3u64 {
        l.clips.push(Clip { id: 100 + i, source: SourceSpec::Generator("plasma".into()), ..Default::default() });
    }
    l.active_clip = Some(100);
    let mut out = Vec::new();
    crate::control::set_target(&mut comp, &ControlTarget::LayerRandomClip(id), 0.0, &mut out);
    assert!(out.is_empty(), "a release does nothing");
    for _ in 0..20 {
        out.clear();
        crate::control::set_target(&mut comp, &ControlTarget::LayerRandomClip(id), 1.0, &mut out);
        assert!(matches!(out.as_slice(), [crate::control::Deferred::Clip(l, s)] if *l == id && *s != 0), "{out:?}");
    }
}

/// Every menu item can be mapped: each has its own name, the name finds it again, and a press asks for it.
#[test]
fn menu_items_are_mappable_targets() {
    let items = crate::menu::mappable();
    assert!(items.len() > 30, "{}", items.len());
    let keys: std::collections::HashSet<String> = items.iter().map(|(a, _)| crate::menu::action_key(*a)).collect();
    assert_eq!(keys.len(), items.len(), "names are unique");
    for (a, _) in &items {
        assert_eq!(crate::menu::action_for(&crate::menu::action_key(*a)), Some(*a));
    }
    assert!(!items.iter().any(|(a, _)| *a == crate::menu::Action::Quit), "Quit can't be mapped");
    let mut comp = Composition::default();
    let target = ControlTarget::Menu(crate::menu::action_key(crate::menu::Action::AddLayer));
    assert!(crate::control::all_targets(&comp).iter().any(|(t, n)| *t == target && n.contains("Add Layer")));
    let mut out = Vec::new();
    crate::control::set_target(&mut comp, &target, 1.0, &mut out);
    assert_eq!(out, vec![crate::control::Deferred::Menu("AddLayer".into())]);
}

#[test]
fn soft_edges_mask_switches_and_colour_are_controls() {
    let mut comp = Composition::default();
    let out = comp.add_output();
    let (mid, sid) = (comp.new_id(), comp.new_id());
    let o = comp.outputs.iter_mut().find(|o| o.id == out).unwrap();
    o.mapping.add_mask(mid);
    o.mapping.add_surface(sid);
    let mut deferred = Vec::new();
    set_target(&mut comp, &ControlTarget::MaskFeather(mid), 0.5, &mut deferred);
    set_target(&mut comp, &ControlTarget::SliceFeather(sid), 1.0, &mut deferred);
    set_target(&mut comp, &ControlTarget::MaskInvert(mid), 1.0, &mut deferred);
    set_target(&mut comp, &ControlTarget::MaskEnabled(mid), 0.0, &mut deferred);
    let m = comp.mask(mid).unwrap();
    assert!((m.feather - 0.1).abs() < 1e-6 && m.invert && !m.enabled, "{m:?}");
    assert_eq!(comp.slice(sid).unwrap().feather, phosphor_engine::mapping::SLICE_FEATHER_MAX);
    assert_eq!(get_target(&comp, &ControlTarget::MaskFeather(mid)), Some(0.5));
    // Color of the output and of the slice: brightness centered, gamma on a log scale.
    let bright = ControlTarget::Color { owner: out, part: 0 };
    let gamma = ControlTarget::Color { owner: sid, part: 2 };
    assert_eq!(get_target(&comp, &bright), Some(0.5));
    set_target(&mut comp, &bright, 1.0, &mut deferred);
    set_target(&mut comp, &gamma, 1.0, &mut deferred);
    assert_eq!(comp.outputs.iter().find(|o| o.id == out).unwrap().color.brightness, 1.0);
    assert_eq!(comp.slice(sid).unwrap().color.gamma, 3.0);
    assert_eq!(default_osc_address(&bright), format!("/phosphor/color/{out}/brightness"));
    let names = all_targets(&comp);
    for t in [ControlTarget::MaskFeather(mid), ControlTarget::MaskInvert(mid), ControlTarget::SliceFeather(sid), gamma] {
        assert!(names.iter().any(|(x, _)| *x == t), "{t:?} is in the list");
    }
}

#[test]
fn groups_and_layouts_are_controls() {
    let mut comp = Composition::default();
    let out = comp.add_output();
    let (a, b, s1) = (comp.new_id(), comp.new_id(), comp.new_id());
    let o = comp.outputs.iter_mut().find(|o| o.id == out).unwrap();
    o.mapping.add_surface(s1).opacity = 0.8;
    o.mapping.add_layout(a);
    o.mapping.add_layout(b);
    let mut deferred = Vec::new();
    // A group's fader is its own (the slice keeps its 80%).
    set_target(&mut comp, &ControlTarget::SliceOpacity(a), 0.25, &mut deferred);
    assert_eq!(comp.slice_group(a).unwrap().opacity, 0.25);
    assert_eq!(comp.slice(s1).unwrap().opacity, 0.8);
    assert_eq!(get_target(&comp, &ControlTarget::SliceOpacity(a)), Some(0.25));
    set_target(&mut comp, &ControlTarget::SliceEnabled(a), 0.0, &mut deferred);
    assert!(!comp.slice_group(a).unwrap().enabled);
    // Switching to a layout is a press: the app fades.
    set_target(&mut comp, &ControlTarget::Layout(b), 1.0, &mut deferred);
    assert!(matches!(deferred.last(), Some(crate::control::Deferred::Layout(id)) if *id == b));
    assert_eq!(comp.sibling_layouts(a), vec![a, b]);
    assert_eq!(default_osc_address(&ControlTarget::Layout(b)), format!("/phosphor/layout/{b}"));
    assert!(all_targets(&comp).iter().any(|(t, name)| *t == ControlTarget::Layout(b) && name.contains("switch")));
}

/// A laser look button: a press switches the projector to the look, it's lit while showing it, a release does
/// nothing, an unknown look is ignored; it's listed and has an OSC address.
#[test]
fn laser_look_buttons_switch_looks() {
    let mut comp = Composition::default();
    comp.lasers.looks = vec![phosphor_engine::LaserLook { id: 11, ..Default::default() }, phosphor_engine::LaserLook { id: 12, ..Default::default() }];
    comp.lasers.projectors.push(phosphor_engine::LaserProjector { id: 5, look: 11, ..Default::default() });
    let to = |look| ControlTarget::LaserLook { projector: 5, look };
    let mut deferred = Vec::new();
    assert_eq!((get_target(&comp, &to(11)), get_target(&comp, &to(12))), (Some(1.0), Some(0.0)));
    set_target(&mut comp, &to(12), 1.0, &mut deferred);
    assert_eq!(comp.lasers.projectors[0].look, 12);
    set_target(&mut comp, &to(11), 0.0, &mut deferred);
    assert_eq!(comp.lasers.projectors[0].look, 12, "a release does nothing");
    set_target(&mut comp, &to(99), 1.0, &mut deferred);
    assert_eq!(comp.lasers.projectors[0].look, 12, "no such look");
    assert_eq!(default_osc_address(&to(12)), "/phosphor/laser/5/look/12");
    assert!(all_targets(&comp).iter().any(|(t, name)| *t == to(12) && name.contains("look")));
}

/// Moving one mixer / transition setting keeps the others: missing ones get their defaults, never 0.
#[test]
fn one_setting_keeps_the_others() {
    let mut v = vec![0.7];
    targets::fit_to_defaults(&mut v, vec![0.5, 0.25, 1.0]);
    assert_eq!(v, vec![0.7, 0.25, 1.0]);
    let mut long = vec![0.1, 0.2, 0.3, 0.4];
    targets::fit_to_defaults(&mut long, vec![0.5, 0.5]);
    assert_eq!(long, vec![0.1, 0.2, 0.3, 0.4], "extra values are left alone");
}

/// Resolume-style messages on a built-in address: "?" is answered, "+" / "-" nudge, a whole number or a name
/// picks a menu item, and a plain float still sets the value.
#[test]
fn osc_asks_query_nudge_and_pick() {
    use std::net::UdpSocket;
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_791, feedback: false, feedback_port: 18_792, soft_takeover: false, dmx_in: false, ..Default::default() });
    let device = UdpSocket::bind("127.0.0.1:18792").unwrap();
    device.set_read_timeout(Some(std::time::Duration::from_millis(500))).unwrap();
    let mut comp = Composition::default();
    let id = comp.add_layer().id;
    comp.layer_mut(id).unwrap().opacity = 0.5;
    let blend = format!("/phosphor/layer/{id}/blend");
    let send = |addr: &str, args: Vec<rosc::OscType>| {
        let msg = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage { addr: addr.into(), args })).unwrap();
        device.send_to(&msg, "127.0.0.1:18791").unwrap();
    };
    let text = |s: &str| rosc::OscType::String(s.into());
    // Everything sent lands within a few frames (UDP on this machine); `done` says when.
    let settle = |hub: &mut ControlHub, comp: &mut Composition, done: &dyn Fn(&Composition) -> bool| {
        for _ in 0..100 {
            hub.poll(comp);
            hub.apply(comp, 0.0);
            if done(comp) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the message never landed");
    };
    use phosphor_engine::BlendMode;
    // By name, whatever the case.
    send(&blend, vec![text("add")]);
    settle(&mut hub, &mut comp, &|c| c.layer(id).unwrap().blend == BlendMode::Add);
    // By number: item 0 is the first in the menu.
    send(&blend, vec![rosc::OscType::Int(0)]);
    settle(&mut hub, &mut comp, &|c| c.layer(id).unwrap().blend == <BlendMode as phosphor_engine::Choice>::OPTIONS[0]);
    // "+" on a menu = the next item.
    send(&blend, vec![text("+")]);
    settle(&mut hub, &mut comp, &|c| c.layer(id).unwrap().blend == <BlendMode as phosphor_engine::Choice>::OPTIONS[1]);
    // Nudges on a slider, by place too.
    send("/phosphor/layers/1/opacity", vec![text("+"), rosc::OscType::Float(0.2)]);
    settle(&mut hub, &mut comp, &|c| (c.layer(id).unwrap().opacity - 0.7).abs() < 1e-4);
    send(&format!("/phosphor/layer/{id}/opacity"), vec![text("*"), rosc::OscType::Float(0.5)]);
    settle(&mut hub, &mut comp, &|c| (c.layer(id).unwrap().opacity - 0.35).abs() < 1e-4);
    // A plain float still sets it; a whole number on a slider is just its value.
    send(&format!("/phosphor/layer/{id}/opacity"), vec![rosc::OscType::Int(1)]);
    settle(&mut hub, &mut comp, &|c| (c.layer(id).unwrap().opacity - 1.0).abs() < 1e-4);
    // "?" changes nothing and is answered on the address asked, on the feedback port; a menu adds its item's name.
    let mut buf = [0u8; 2048];
    let mut ask = |addr: &str, hub: &mut ControlHub, comp: &mut Composition| {
        send(addr, vec![text("?")]);
        for _ in 0..100 {
            hub.poll(comp);
            hub.apply(comp, 0.0);
            if let Ok(n) = device.recv(&mut buf) {
                let (_, packet) = rosc::decoder::decode_udp(&buf[..n]).unwrap();
                let rosc::OscPacket::Message(m) = packet else { panic!("bundle") };
                return m;
            }
        }
        panic!("no answer");
    };
    let m = ask("/phosphor/layers/1/opacity", &mut hub, &mut comp);
    assert_eq!(m.addr, "/phosphor/layers/1/opacity");
    assert_eq!(m.args, vec![rosc::OscType::Float(1.0)]);
    let m = ask(&blend, &mut hub, &mut comp);
    assert_eq!(m.args.get(1), Some(&rosc::OscType::String(<BlendMode as phosphor_engine::Choice>::OPTIONS[1].label().into())));
    assert!((comp.layer(id).unwrap().opacity - 1.0).abs() < 1e-4, "asking changes nothing");
}

#[test]
fn asks_are_told_from_plain_values() {
    use ask::{Arg, AskKind, parse};
    let t = |s: &str| Arg::Text(s.into());
    assert_eq!(parse("/phosphor/master", &[t("?")]), Some((AskKind::Query, true)));
    assert_eq!(parse("/phosphor/master", &[t("-"), Arg::Number(0.1)]), Some((AskKind::Nudge('-', Some(0.1)), true)));
    assert_eq!(parse("/phosphor/master", &[Arg::Number(0.4)]), None, "a float is just a value");
    assert_eq!(parse("/phosphor/master", &[Arg::Whole(2)]), Some((AskKind::Whole(2), false)), "also counts as a value");
    assert_eq!(parse("/phosphor/layer/3/text", &[t("?")]), None, "a text layer's words are words");
    assert_eq!(parse("/my/fader", &[t("?")]), None, "only built-in addresses");
    assert_eq!(parse("/phosphor/layer/3/blend", &[t("Screen")]), Some((AskKind::Name("Screen".into()), true)));
}

/// "Send every change": everything once, then only what changed, on built-in addresses.
#[test]
fn every_change_goes_out_when_asked() {
    use std::net::UdpSocket;
    let app = UdpSocket::bind("127.0.0.1:18793").unwrap();
    app.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_794, feedback: false, feedback_port: 18_795, soft_takeover: false, dmx_in: false, send_all: "127.0.0.1:18793".into(), ..Default::default() });
    let mut comp = Composition::default();
    comp.add_layer();
    hub.send_all_changes(&comp, 1.0);
    let mut buf = [0u8; 2048];
    let mut first = 0;
    while app.recv(&mut buf).is_ok() {
        first += 1;
    }
    assert!(first > 3, "everything once: {first}");
    hub.send_all_changes(&comp, 2.0);
    assert!(app.recv(&mut buf).is_err(), "nothing changed: nothing sent");
    comp.master_fade = 0.3;
    hub.send_all_changes(&comp, 3.0);
    let n = app.recv(&mut buf).expect("the master fade");
    let (_, packet) = rosc::decoder::decode_udp(&buf[..n]).unwrap();
    let rosc::OscPacket::Message(m) = packet else { panic!("bundle") };
    assert_eq!((m.addr.as_str(), m.args), ("/phosphor/master", vec![rosc::OscType::Float(0.3)]));
    assert_eq!(host_port("10.0.0.5", 9000), Some(("10.0.0.5".into(), 9000)));
    assert_eq!(host_port("  ", 9000), None);
}

/// One control follows another: only when the source moves, through the follower's own part, effects and range;
/// between moves the follower stays wherever it was put by hand.
#[test]
fn a_control_follows_another_control() {
    let mut comp = Composition::default();
    let a = comp.add_layer().id;
    let b = comp.add_layer().id;
    let mut to = phosphor_engine::Binding::new(ControlTarget::LayerOpacity(b));
    to.range.invert = true;
    to.part = phosphor_engine::FaderPart { from: 0.0, to: 0.5 };
    comp.follows.push(phosphor_engine::Follow { source: ControlTarget::LayerOpacity(a), to });
    let mut seen = HashMap::new();
    let mut out = Vec::new();
    comp.layer_mut(b).unwrap().opacity = 0.9;
    assert!(follow_sends(&comp, &mut seen).is_empty(), "first sight (project just opened): nothing pushed");
    assert!(follow_sends(&comp, &mut seen).is_empty(), "nothing moved");
    set_target(&mut comp, &ControlTarget::LayerOpacity(a), 0.25, &mut out);
    let sends = follow_sends(&comp, &mut seen);
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].0, ControlTarget::LayerOpacity(b));
    assert!((sends[0].1 - 0.5).abs() < 1e-5, "a quarter = half of its part, inverted: {}", sends[0].1);
    set_target(&mut comp, &sends[0].0, sends[0].1, &mut out);
    comp.layer_mut(b).unwrap().opacity = 0.1; // moved by hand
    assert!(follow_sends(&comp, &mut seen).is_empty(), "the source didn't move: the follower keeps the hand's value");
    // Saved with the project, and a project from before follows existed still opens.
    let text = serde_json::to_string(&comp).unwrap();
    assert_eq!(serde_json::from_str::<Composition>(&text).unwrap().follows, comp.follows);
    assert!(!serde_json::to_string(&Composition::default()).unwrap().contains("follows"));
}

/// A `"?"` on a pattern that reaches every layer answers a bounded number of controls, not one packet each.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_wildcard_question_gets_a_bounded_answer() {
    let listener = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    listener.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
    let mut hub = ControlHub::new();
    hub.feedback_port = listener.local_addr().unwrap().port();
    let mut comp = Composition::default();
    for _ in 0..(ask::MAX_ANSWERS_PER_ASK + 30) {
        comp.add_layer();
    }
    let _ = hub.ask_tx.send(ask::OscAsk { address: "/phosphor/layer/*/opacity".into(), from: "127.0.0.1".into(), kind: ask::AskKind::Query });
    hub.apply(&mut comp, 0.0);
    let mut buf = [0u8; 1024];
    let mut got = 0;
    while listener.recv(&mut buf).is_ok() {
        got += 1;
    }
    assert_eq!(got, ask::MAX_ANSWERS_PER_ASK);
}

/// Two controls following each other (here at half: A → B halves, B → A halves) settle after one move instead of
/// chasing each other down frame after frame; a chain A → B → C goes through in one frame.
#[test]
fn controls_following_each_other_settle() {
    let mut comp = Composition::default();
    let a = comp.add_layer().id;
    let b = comp.add_layer().id;
    let c = comp.add_layer().id;
    let half = |t| {
        let mut to = phosphor_engine::Binding::new(t);
        to.range.max = 0.5;
        to
    };
    comp.follows.push(phosphor_engine::Follow { source: ControlTarget::LayerOpacity(a), to: half(ControlTarget::LayerOpacity(b)) });
    comp.follows.push(phosphor_engine::Follow { source: ControlTarget::LayerOpacity(b), to: half(ControlTarget::LayerOpacity(a)) });
    comp.follows.push(phosphor_engine::Follow { source: ControlTarget::LayerOpacity(b), to: phosphor_engine::Binding::new(ControlTarget::LayerOpacity(c)) });
    let mut seen = HashMap::new();
    let mut out = Vec::new();
    assert!(follow_sends(&comp, &mut seen).is_empty());
    set_target(&mut comp, &ControlTarget::LayerOpacity(a), 0.8, &mut out);
    let sends = follow_sends(&comp, &mut seen);
    assert_eq!(sends.len(), 2, "B and C, not A again: {sends:?}");
    for (t, v) in &sends {
        set_target(&mut comp, t, *v, &mut out);
    }
    assert!((comp.layer(c).unwrap().opacity - 0.4).abs() < 1e-4, "C took B's new value the same frame");
    for frame in 0..5 {
        assert!(follow_sends(&comp, &mut seen).is_empty(), "frame {frame}: nothing moves by itself");
    }
    assert!((comp.layer(a).unwrap().opacity - 0.8).abs() < 1e-4);
}

#[test]
fn a_surface_preset_glides_faders_and_drives_their_targets() {
    use phosphor_engine::{Binding, WidgetKind};
    let mut hub = ControlHub::new();
    let mut comp = Composition::default();
    let a = comp.add_layer().id;
    let fader = comp.surface.add(WidgetKind::Fader);
    comp.surface.widget_mut(fader).unwrap().bindings.push(Binding::new(ControlTarget::LayerOpacity(a)));
    let toggle = comp.surface.add(WidgetKind::Toggle);
    comp.surface.widget_mut(fader).unwrap().value = 0.8;
    comp.surface.widget_mut(toggle).unwrap().value = 1.0;
    let p = comp.surface.save_preset("Bright".into());
    let mut out = Vec::new();
    set_target(&mut comp, &ControlTarget::Surface(fader), 0.0, &mut out);
    set_target(&mut comp, &ControlTarget::Surface(toggle), 0.0, &mut out);
    // What `State::recall_surface_preset` does with a 1 s fade.
    for step in comp.surface.recall_steps(p) {
        let from = get_target(&comp, &step.target).unwrap();
        if step.glides {
            hub.glide_to(step.target, from, step.value, 5.0, 1.0);
        } else {
            set_target(&mut comp, &step.target, step.value, &mut out);
        }
    }
    assert_eq!(comp.surface.widget(toggle).unwrap().value, 1.0, "the switch lands at once");
    hub.apply(&mut comp, 5.5);
    let mid = comp.layer_mut(a).unwrap().opacity;
    assert!(mid > 0.05 && mid < 0.8, "on its way, and the fader's target follows: {mid}");
    hub.apply(&mut comp, 6.1);
    assert!((comp.surface.widget(fader).unwrap().value - 0.8).abs() < 1e-4);
    assert!((comp.layer_mut(a).unwrap().opacity - 0.8).abs() < 1e-4);
}

/// Next / previous clip: a press steps through the row's filled cells and wraps round; a release does nothing.
#[test]
fn step_clip_walks_the_row_and_wraps() {
    use phosphor_engine::{Clip, Composition, ControlTarget, SourceSpec};
    let mut comp = Composition::default();
    let id = comp.add_layer().id;
    let l = comp.layer_mut(id).unwrap();
    for i in 0..4u64 {
        let c = l.clip_slot_mut((i * 2) as usize);
        *c = Clip { id: 200 + i, source: SourceSpec::Generator("plasma".into()), ..Default::default() };
    }
    l.active_clip = Some(203);
    let mut out = Vec::new();
    crate::control::set_target(&mut comp, &ControlTarget::LayerStepClip { layer: id, forward: true }, 0.0, &mut out);
    assert!(out.is_empty(), "a release does nothing");
    crate::control::set_target(&mut comp, &ControlTarget::LayerStepClip { layer: id, forward: true }, 1.0, &mut out);
    assert!(matches!(out.as_slice(), [crate::control::Deferred::Clip(l, 0)] if *l == id), "after the last: the first {out:?}");
    out.clear();
    comp.layer_mut(id).unwrap().active_clip = Some(200);
    crate::control::set_target(&mut comp, &ControlTarget::LayerStepClip { layer: id, forward: false }, 1.0, &mut out);
    assert!(matches!(out.as_slice(), [crate::control::Deferred::Clip(l, 6)] if *l == id), "before the first: the last {out:?}");
    out.clear();
    crate::control::set_target(&mut comp, &ControlTarget::LayerStepClip { layer: id, forward: true }, 1.0, &mut out);
    assert!(matches!(out.as_slice(), [crate::control::Deferred::Clip(l, 2)] if *l == id), "empty cells are skipped {out:?}");
}

/// An OSC bundle holding `levels` bundles inside each other.
fn nested_bundle(levels: usize) -> Vec<u8> {
    let mut inner: Vec<u8> = b"/a\0\0,\0\0\0".to_vec();
    for _ in 0..levels {
        let mut b = b"#bundle\0\0\0\0\0\0\0\0\x01".to_vec();
        b.extend_from_slice(&(inner.len() as u32).to_be_bytes());
        b.extend_from_slice(&inner);
        inner = b;
    }
    inner
}

/// One packet with thousands of bundles inside each other used to run the listener out of stack and end the show.
#[test]
fn bundles_nested_too_deep_are_refused() {
    use super::native::decode_osc;
    assert!(decode_osc(&nested_bundle(0)).is_some() && decode_osc(&nested_bundle(1)).is_some() && decode_osc(&nested_bundle(8)).is_some());
    assert!(decode_osc(&nested_bundle(9)).is_none());
    let deep = nested_bundle(3200);
    assert!(deep.len() < 65_507, "fits one packet");
    assert!(std::thread::spawn(move || decode_osc(&deep).is_none()).join().unwrap());
    assert!(decode_osc(b"#bundle\0").is_none() && decode_osc(b"").is_none(), "cut short: no packet, no panic");
}

/// Every control in the list, and the plain buttons and sliders, answer at the address their menu shows.
#[test]
fn the_address_in_the_menu_reaches_the_control() {
    let mut comp = Composition::starter();
    let id = comp.layers[0].id;
    let all = all_targets(&comp);
    for t in [ControlTarget::StopLayer(id), ControlTarget::StopLayer(phosphor_engine::MASTER_ID)] {
        assert!(all.iter().any(|(x, _)| *x == t), "{t:?} can be picked and has a name");
    }
    let mut hub = ControlHub::new();
    for t in [ControlTarget::StopLayer(id), ControlTarget::Button { key: 0xabc, name: "x".into() }, ControlTarget::Slider { key: 0xdef, name: "y".into() }] {
        hub.keep_fresh(ControlSource::Osc { address: default_osc_address(&t) }, 1.0, false);
        hub.apply(&mut comp, 0.0);
        assert_eq!(std::mem::take(&mut hub.triggers).len(), 1, "{t:?}");
    }
}

/// A tap that comes and goes within one frame is a press; three clicks of an endless knob are three.
#[test]
fn quick_taps_and_clicks_all_count() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::starter();
    let (pad, knob) = (ControlSource::MidiNote { channel: 0, note: 40 }, ControlSource::MidiCc { channel: 0, cc: 9 });
    comp.control_maps = vec![ControlMap::new(pad.clone(), ControlTarget::App(phosphor_engine::AppControl::Blackout)), ControlMap { fx: vec![phosphor_engine::ValueFx::Endless(0.1)], ..ControlMap::new(knob.clone(), ControlTarget::MasterFade) }];
    comp.master_fade = 0.2;
    for (source, value) in [(&pad, 1.0), (&knob, 1.0 / 127.0), (&pad, 0.0), (&knob, 1.0 / 127.0), (&knob, 1.0 / 127.0)] {
        hub.inject(&mut comp, Incoming { source: source.clone(), value });
    }
    hub.apply(&mut comp, 0.0);
    assert!(comp.blackout_on, "the press counted");
    assert!((comp.master_fade - 0.5).abs() < 1e-4, "{}", comp.master_fade);
    hub.apply(&mut comp, 0.1);
    assert!((comp.master_fade - 0.5).abs() < 1e-4, "once");
}

#[test]
fn a_pad_turns_a_mask_over() {
    let mut comp = Composition::starter();
    comp.ensure_outputs();
    comp.outputs[0].mapping.masks.push(phosphor_engine::mapping::Mask { id: 77, enabled: false, ..Default::default() });
    let pad = ControlSource::MidiNote { channel: 0, note: 41 };
    comp.control_maps = vec![ControlMap::new(pad.clone(), ControlTarget::MaskEnabled(77))];
    let mut hub = ControlHub::new();
    for v in [1.0, 0.0] {
        hub.inject(&mut comp, Incoming { source: pad.clone(), value: v });
        hub.apply(&mut comp, 0.0);
    }
    assert!(comp.mask_mut(77).unwrap().enabled, "on after the pad is let go");
}

/// What goes back to a motor fader is where it would have to stand, limits and curve included.
#[test]
fn feedback_undoes_limits_and_curves() {
    let mut comp = Composition::starter();
    let cc = ControlSource::MidiCc { channel: 0, cc: 1 };
    let mut map = ControlMap::new(cc, ControlTarget::MasterFade);
    comp.control_prefs.set_limit(&ControlTarget::MasterFade, false, Some(0.5));
    assert_eq!(shown_on_controller(&comp, &map, 0.5), Some(1.0));
    map.fx = vec![phosphor_engine::ValueFx::Curve(2.0)];
    let set = comp.control_prefs.within_limits(&map.target, map.range.apply(map.shape(0.6)));
    assert!((shown_on_controller(&comp, &map, set).unwrap() - 0.6).abs() < 1e-4);
    map.fx = vec![phosphor_engine::ValueFx::Formula("1 - $VAL".into())];
    assert_eq!(shown_on_controller(&comp, &map, 0.5), None);
}

#[test]
fn a_colors_brightness_is_a_control() {
    let mut comp = Composition::starter();
    let id = comp.surface.add(phosphor_engine::WidgetKind::Color);
    comp.surface.widget_mut(id).unwrap().bindings = vec![phosphor_engine::Binding::new(ControlTarget::MasterFade)];
    let t = ControlTarget::SurfaceZ(id);
    set_target(&mut comp, &t, 0.0, &mut Vec::new());
    assert_eq!((get_target(&comp, &t), comp.master_fade), (Some(0.0), 0.0), "black: red's target is at 0");
    assert!(all_targets(&comp).iter().any(|(x, _)| *x == t));
}

/// A MIDI device switched off and a blocked OSC address stay so at the next start.
#[test]
fn devices_switched_off_stay_off() {
    let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_583, dmx_in: false, ..Default::default() });
    hub.midi_disabled.insert("Pads".into());
    hub.activity.lock().unwrap().osc_blocked.insert("10.0.0.9".into());
    let json = serde_json::to_string(&hub.settings()).unwrap();
    drop(hub);
    let s: ControlSettings = serde_json::from_str(&json).unwrap();
    let hub = ControlHub::with_settings(ControlSettings { osc_port: 18_584, ..s });
    assert!(hub.midi_disabled.contains("Pads"));
    assert!(hub.activity.lock().unwrap().osc_blocked.contains("10.0.0.9"));
}

/// A sender that puts a counter in its OSC address never fills the memory.
#[test]
fn addresses_that_never_repeat_dont_pile_up() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::default();
    for i in 0..10_000 {
        send(&mut hub, &mut comp, ControlSource::Osc { address: format!("/at/{i}") }, 0.5);
    }
    assert!(hub.sent.len() <= 4096, "{}", hub.sent.len());
}

/// A key linked to a fader is a switch: a press moves it to its other end, the next press brings it back, and letting go
/// does nothing (0.5.89: linking a key to MASTER left the show dark as soon as the key was let go).
#[test]
fn a_key_on_a_fader_never_leaves_it_down_when_let_go() {
    let key = ControlSource::Key { key: "Y".into() };
    let mut hub = ControlHub::new();
    let mut comp = Composition { master_fade: 0.8, ..Default::default() };
    // Linking it (the press that's learned, and its release).
    hub.learning = Some(ControlTarget::MasterFade);
    let mut hit = |comp: &mut Composition, v: f32| {
        hub.inject(comp, Incoming { source: key.clone(), value: v });
        hub.apply(comp, 0.0);
        comp.master_fade
    };
    assert_eq!((hit(&mut comp, 1.0), hit(&mut comp, 0.0)), (0.8, 0.8), "linking a key doesn't move the show");
    assert_eq!((hit(&mut comp, 1.0), hit(&mut comp, 0.0)), (0.0, 0.0), "pressed: down, and it stays there");
    assert_eq!((hit(&mut comp, 1.0), hit(&mut comp, 0.0)), (0.8, 0.8), "pressed again: back where it was");
    // Moved by hand in between: a first press again, never a jump to an old place.
    hit(&mut comp, 1.0);
    comp.master_fade = 0.3;
    assert_eq!(hit(&mut comp, 1.0), 1.0);
    // Only while held.
    comp.control_maps[0].held = true;
    assert_eq!((hit(&mut comp, 1.0), hit(&mut comp, 0.0)), (1.0, 0.0));
    // A link saved before 0.5.90 keeps what it did.
    let old: ControlMap = serde_json::from_str(r#"{"source":{"Key":{"key":"Y"}},"target":"MasterFade"}"#).unwrap();
    assert!(old.held && !ControlMap::new(key.clone(), ControlTarget::MasterFade).held);
}

/// A pad hit softly still plays its clip and flips its switch (the lower half of its strength did nothing).
#[test]
fn a_soft_hit_is_still_a_press() {
    let pad = |note| ControlSource::MidiNote { channel: 0, note };
    let mut hub = ControlHub::new();
    let mut comp = Composition::default();
    comp.add_layer();
    let layer = comp.layers[0].id;
    comp.control_maps = vec![ControlMap::new(pad(1), ControlTarget::TriggerClip { layer, slot: 0 }), ControlMap::new(pad(2), ControlTarget::LayerEnabled(layer))];
    for n in [1, 2] {
        hub.inject(&mut comp, Incoming { source: pad(n), value: 20.0 / 127.0 });
    }
    hub.apply(&mut comp, 0.0);
    assert!(hub.triggers.contains(&Deferred::Clip(layer, 0)), "{:?}", hub.triggers);
    assert!(!comp.layers[0].enabled);
}

/// The test `name` run by a second copy of this program (which finds `PHOSPHOR_TEST_MIDI_CHILD` = `how`), and the
/// "MIDI …" lines it says.
#[cfg(target_os = "macos")]
fn second_program(name: &str, how: &str) -> (std::process::Child, std::sync::mpsc::Receiver<String>) {
    use std::io::BufRead as _;
    let mut child = crate::os::command(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture"])
        .env("PHOSPHOR_TEST_MIDI_CHILD", how)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in std::io::BufReader::new(out).lines().map_while(Result::ok).filter(|l| l.starts_with("MIDI ")) {
            let _ = tx.send(l);
        }
    });
    (child, rx)
}

/// MIDI opened for this program the way Phosphor opens it.
#[cfg(target_os = "macos")]
fn midi_as_in_the_app() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || crate::sound_system::keep_midi_current(move || tx.send(()).unwrap()));
    rx.recv().unwrap();
}

/// A controller plugged in while Phosphor runs works, and again after its cable was out (0.5.89 on the Mac: neither, until
/// Phosphor was started again). Done with a second program, as in life: devices a program makes itself are always in its
/// own list.
#[cfg(target_os = "macos")]
#[test]
fn a_controller_plugged_in_later_works() {
    use midir::os::unix::VirtualOutput as _;
    use std::time::{Duration, Instant};
    const NAME: &str = "Phosphor Test Plugged Later";
    if let Ok(how) = std::env::var("PHOSPHOR_TEST_MIDI_CHILD") {
        // The program that's running: it says which knob values it hears.
        if how == "fixed" {
            midi_as_in_the_app();
        }
        let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_595, feedback: false, feedback_port: 18_596, soft_takeover: false, dmx_in: false, ..Default::default() });
        let (began, mut ready, mut open) = (Instant::now(), false, Vec::new());
        while began.elapsed() < Duration::from_secs(40) {
            hub.watch_midi_devices();
            if !ready && began.elapsed() > Duration::from_secs(2) {
                ready = true;
                println!("\nMIDI ready");
            }
            if hub.midi_ports != open {
                open.clone_from(&hub.midi_ports);
                eprintln!("open now: {open:?}");
            }
            while let Ok(m) = hub.rx.try_recv() {
                if m.source == (ControlSource::MidiCc { channel: 0, cc: 119 }) {
                    println!("\nMIDI {}", (m.value * 127.0).round());
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        return;
    }
    let plug = || midir::MidiOutput::new("phosphor-test").ok().and_then(|o| o.create_virtual(NAME).ok());
    // (No MIDI on this computer: nothing to test.)
    let Some(first) = plug() else {
        println!("no MIDI here: not tested");
        return;
    };
    drop(first);
    let how = std::env::var("PHOSPHOR_TEST_MIDI_HOW").unwrap_or_else(|_| "fixed".into());
    let (mut child, rx) = second_program("control::tests::a_controller_plugged_in_later_works", &how);
    // Turns the knob to `v` until that's heard (it takes a moment to be connected).
    let heard = |device: &mut Option<midir::MidiOutputConnection>, v: u8| {
        (0..40).any(|_| {
            let _ = device.as_mut().map(|d| d.send(&[0xB0, 119, v]));
            std::thread::sleep(Duration::from_millis(200));
            rx.try_iter().any(|l| l == format!("MIDI {v}"))
        })
    };
    let started = rx.recv_timeout(Duration::from_secs(20));
    let mut device = plug();
    let later = heard(&mut device, 10);
    drop(device);
    std::thread::sleep(Duration::from_secs(2));
    let mut device = plug();
    let again = heard(&mut device, 20);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!((started.is_ok(), later, again), (true, true, true), "started, plugged in later, pulled and plugged in again");
}

/// MIDI clock and timecode go out to a device that's plugged in after Phosphor started, and again after its cable was
/// out (until 2026-12-26: neither, until the device was chosen again).
#[cfg(target_os = "macos")]
#[test]
fn clock_and_timecode_find_their_device_again() {
    use midir::os::unix::VirtualInput as _;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    const NAME: &str = "Phosphor Test Clock Listener";
    if std::env::var_os("PHOSPHOR_TEST_MIDI_CHILD").is_some() {
        // The program that's running: it sends both.
        midi_as_in_the_app();
        let mut hub = ControlHub::with_settings(ControlSettings { osc_port: 18_597, feedback: false, feedback_port: 18_598, dmx_in: false, clock_out_port: NAME.into(), mtc_out_port: NAME.into(), ..Default::default() });
        let (began, mut away) = (Instant::now(), false);
        while began.elapsed() < Duration::from_secs(60) {
            let t = began.elapsed().as_secs_f64();
            hub.watch_midi_devices();
            hub.tick_clock_out(t * 2.0, 120.0);
            hub.tick_mtc_out(t, true, 0.0);
            let now = hub.clock_out_error.is_some() && hub.mtc_out_error.is_some();
            if now != away {
                away = now;
                println!("\nMIDI {}", if away { "away" } else { "there" });
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        return;
    }
    let got: Arc<Mutex<Vec<u8>>> = Arc::default();
    let plug = || {
        got.lock().unwrap().clear();
        let g = got.clone();
        midir::MidiInput::new("phosphor-test").ok().and_then(|i| i.create_virtual(NAME, move |_, msg, _| g.lock().unwrap().push(msg[0]), ()).ok())
    };
    // (No MIDI on this computer: nothing to test.)
    let Some(first) = plug() else {
        println!("no MIDI here: not tested");
        return;
    };
    drop(first);
    let (mut child, says) = second_program("control::tests::clock_and_timecode_find_their_device_again", "send");
    let said = |what: &str| says.recv_timeout(Duration::from_secs(20)).is_ok_and(|l| l == format!("MIDI {what}"));
    // Start, clock pulses, the whole time and its quarters.
    let heard = || {
        wait_for(|| [0xFA, 0xF8, 0xF0, 0xF1].iter().all(|b| got.lock().unwrap().contains(b)));
        let g = got.lock().unwrap();
        [0xFA, 0xF8, 0xF0, 0xF1].map(|b| g.contains(&b))
    };
    let missing = said("away");
    let device = plug();
    let later = (heard(), said("there"));
    drop(device);
    let pulled = said("away");
    let device = plug();
    let again = (heard(), said("there"));
    drop(device);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!((missing, later, pulled, again), (true, ([true; 4], true), true, ([true; 4], true)));
}

/// A virtual cable (IAC, loopMIDI) hands Phosphor's own pad lights straight back: they're not presses. Two mapped
/// clips on a layer replaced each other for ever, with nobody touching anything. A real press still counts.
#[test]
fn pad_lights_coming_back_start_nothing() {
    let mut hub = ControlHub::new();
    let mut comp = Composition::default();
    let layer = comp.add_layer().id;
    let clip = |c: &mut Composition| {
        let id = c.new_id();
        let clip = phosphor_engine::Clip { id, name: "c".into(), source: phosphor_engine::SourceSpec::Generator("plasma".into()), ..Default::default() };
        c.layer_mut(layer).unwrap().clips.push(clip);
    };
    clip(&mut comp);
    clip(&mut comp);
    let pad = |n: u8| ControlSource::MidiNote { channel: 0, note: 40 + n };
    for slot in 0..2 {
        comp.control_maps.push(ControlMap::new(pad(slot as u8), ControlTarget::TriggerClip { layer, slot }));
    }
    comp.control_maps.push(ControlMap::new(pad(2), ControlTarget::LayerEnabled(layer)));
    let mut echoes = 0;
    for frame in 0..40 {
        let before = hub.midi_sent.len();
        hub.feedback(&comp, frame as f64 * 0.06);
        let out: Vec<[u8; 3]> = hub.midi_sent.iter().skip(before).map(|(_, m)| *m).collect();
        for m in out {
            echoes += 1;
            hub.inject(&mut comp, native::parse_midi(&m).unwrap());
        }
        hub.apply(&mut comp, frame as f32 * 0.06);
        assert!(hub.triggers.is_empty(), "nobody pressed anything: {:?}", hub.triggers);
        assert!(comp.layer_mut(layer).unwrap().enabled);
    }
    assert_eq!(echoes, 3, "each light goes out once, not over and over");
    send(&mut hub, &mut comp, pad(0), 1.0);
    assert_eq!(hub.triggers.len(), 1, "a press is a press");
}
