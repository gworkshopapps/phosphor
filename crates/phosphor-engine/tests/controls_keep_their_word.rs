//! Cues, dials, pages, presets and modulators do what their words say.
use phosphor_engine::*;

fn two_cues() -> (Composition, u64, u64) {
    let mut c = Composition::default();
    let a = c.add_layer().id;
    c.layer_mut(a).unwrap().set_generator("plasma");
    let one = c.record_cue("one".into());
    c.cues.cues.push(one);
    let fx = c.new_effect("strobe").or_else(|| c.new_effect("invert")).unwrap();
    let id = fx.id;
    c.layer_mut(a).unwrap().effects.push(fx);
    (c, a, id)
}

fn go(c: &mut Composition, i: usize) {
    c.cues.cues[i].fade = 0.0;
    let f = c.go_to_cue(i, 1.0).unwrap();
    c.step_cue(&f, 2.0);
}

/// Song 1, then a strobe for song 2: back at song 1 it doesn't strobe; song 2 does again.
#[test]
fn an_effect_for_another_cue_is_off_here() {
    let (mut c, a, fx) = two_cues();
    let on = |c: &Composition| c.layer(a).unwrap().effects.iter().find(|e| e.id == fx).unwrap().enabled;
    go(&mut c, 0);
    assert!(on(&c), "no cue knows it: put on for the whole show");
    let two = c.record_cue("two".into());
    c.cues.cues.push(two);
    go(&mut c, 0);
    assert!(!on(&c));
    go(&mut c, 1);
    assert!(on(&c));
}

/// "save how everything looks now into this cue": layers made since too, but not one switched off for the cue.
#[test]
fn recording_again_takes_new_layers() {
    let (mut c, a, _) = two_cues();
    let b = c.add_layer().id;
    c.rerecord_cue(0);
    assert_eq!(c.cues.cues[0].layers.iter().map(|l| l.id).collect::<Vec<_>>(), [a, b]);
    c.cues.cues[0].layers.retain(|l| l.id == b);
    c.cues.cues[0].left_out = vec![a];
    c.rerecord_cue(0);
    assert_eq!(c.cues.cues[0].layers.iter().map(|l| l.id).collect::<Vec<_>>(), [b]);
    // An older save doesn't say what was switched off: a layer older than the cue that isn't in it was.
    c.cues.cues[0].left_out.clear();
    c.rerecord_cue(0);
    assert_eq!(c.cues.cues[0].layers.len(), 1);
}

#[test]
fn a_cue_without_sources_leaves_another_generators_settings() {
    let (mut c, a, _) = two_cues();
    c.cues.cues[0].layers[0].generator_values = vec![9.0; 3];
    c.cues.cues[0].sets_sources = false;
    let l = c.layer_mut(a).unwrap();
    l.set_generator("solid");
    l.generator_values = vec![0.25; 3];
    go(&mut c, 0);
    assert_eq!(c.layer(a).unwrap().generator_values, [0.25; 3]);
}

#[test]
fn removing_a_dial_keeps_the_others_mapped() {
    let mut c = Composition::default();
    let a = c.add_layer().id;
    c.layer_mut(a).unwrap().dials = (1..=3).map(MacroDial::numbered).collect();
    let dial = |index| ControlTarget::Macro { owner: a, index };
    for i in 0..3 {
        c.control_maps.push(ControlMap::new(ControlSource::MidiCc { channel: 0, cc: i }, dial(i)));
    }
    c.follows.push(Follow { source: dial(2), to: Binding::new(ControlTarget::MasterFade) });
    c.remove_dial(a, 0);
    assert_eq!(c.control_maps.iter().map(|m| m.target.clone()).collect::<Vec<_>>(), [dial(0), dial(1)]);
    assert_eq!(c.follows[0].source, dial(1));
    assert_eq!(c.layer(a).unwrap().dials.len(), 2);
}

/// Guests keep the page they were given when one before it is deleted.
#[test]
fn deleting_a_page_keeps_the_guests_on_theirs() {
    let mut p = AudiencePlay { surface_page: Some(2), place_pages: vec![Some(0), None, Some(3), Some(1)], ..Default::default() };
    p.page_removed(1);
    assert_eq!((p.surface_page, p.place_pages.clone()), (Some(1), vec![Some(0), None, Some(2), None]));
}

#[test]
fn a_preset_keeps_a_colors_brightness() {
    let mut c = Composition::default();
    let id = c.surface.add(WidgetKind::Color);
    c.surface.widget_mut(id).unwrap().value_z = 0.2;
    let i = c.surface.save_preset("dim".into());
    c.surface.widget_mut(id).unwrap().value_z = 1.0;
    let step = c.surface.recall_steps(i).into_iter().find(|s| s.target == ControlTarget::SurfaceZ(id)).expect("brightness is in it");
    assert_eq!((step.value, step.glides), (0.2, true));
}

#[test]
fn clearing_a_color_track_makes_it_black() {
    let mut t = StepTrack { steps: vec![1.0; 4], ..Default::default() };
    t.set_colour(true);
    assert!(t.value_at(0.0) > 0.0);
    t.clear();
    assert_eq!(t.value_at(0.0), 0.0);
    assert!(t.is_colour(), "still a color track");
}

/// "Nothing follows it yet" only when nothing does.
#[test]
fn followers_on_the_surface_the_lasers_and_waiting_clips_count() {
    let mut c = Composition::default();
    let a = c.add_layer().id;
    let link = || Modulation { link: 9, ..Default::default() };
    c.surface.widgets.push(SurfaceWidget { id: 5, label: "Fader".into(), motion: Some(link()), ..Default::default() });
    assert_eq!(c.modulator_followers(9), ["Surface · Fader"]);
    c.layer_mut(a).unwrap().clips.push(Clip { name: "Plasma".into(), source: SourceSpec::Generator("plasma".into()), mods: vec![ParamMod { index: 0, m: link() }], ..Default::default() });
    let mut look = LaserLook::default();
    look.shapes.push(LaserShape { mods: LaserMods { x: Some(link()), ..Default::default() }, ..Default::default() });
    c.lasers.looks.push(look);
    assert_eq!(c.modulator_followers(9).len(), 3);
}

#[test]
fn a_widget_names_everything_it_drives() {
    let blue = SurfaceWidget { kind: WidgetKind::Color, bindings_z: vec![Binding::new(ControlTarget::MasterFade)], ..Default::default() };
    assert_eq!(ControlSurface::wires(&blue).iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), [Some("Blue".to_string())]);
}
