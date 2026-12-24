//! What clips say they do, also when they play on another layer, in a copy, and after deleting columns.
use phosphor_engine::*;

fn movie(p: &str) -> SourceSpec {
    SourceSpec::Movie { path: Some(p.into()), name: p.into() }
}

fn show() -> (Composition, u64, u64) {
    let mut c = Composition::default();
    let (a, b) = (c.add_layer().id, c.add_layer().id);
    c.place_clips(a, 0, vec![("one".into(), movie("/a.mp4")), ("two".into(), movie("/b.mp4"))]);
    (c, a, b)
}

/// "This clip plays without sound, wherever it's triggered", "changes you make while it plays are saved into it".
#[test]
fn a_clip_on_another_layer_keeps_its_mute_ending_and_settings() {
    let (mut c, a, b) = show();
    let l = c.layer_mut(a).unwrap();
    let own = l.clip_settings();
    let k = &mut l.clips[0];
    (k.muted, k.at_end, k.own) = (true, ClipEnd::Black, Some(own));
    let k = k.clone();
    c.layer_mut(b).unwrap().play_clip(k, 0.0, 0.0);
    c.layer_mut(b).unwrap().rate = 2.0;
    c.expire_transitions(1.0);
    assert_eq!(c.sound_gain(c.layer(b).unwrap()), 0.0);
    assert_eq!(c.layer(b).unwrap().ending(), (false, true));
    assert_eq!(c.layer(a).unwrap().clips[0].own.as_ref().unwrap().rate, 2.0);
    c.layer_mut(b).unwrap().stop(1.0, 0.0);
    c.expire_transitions(2.0);
    assert_eq!(c.layer(b).unwrap().guest_end, ClipEnd::Layer);
}

#[test]
fn a_comp_thats_off_is_silent() {
    let (mut c, a, _) = show();
    c.press_clip(a, 0, 0.0);
    let other = c.add_comp("Two");
    assert!(c.sound_gain(c.layer(a).unwrap()) > 0.0);
    let own = c.comp_of(c.layer(a).unwrap()).unwrap();
    assert_ne!(own, other);
    let k = c.comps.iter_mut().find(|k| k.id == own).unwrap();
    k.opacity = 0.5;
    assert!((c.sound_gain(c.layer(a).unwrap()) - 0.5).abs() < 1e-6);
    c.comps.iter_mut().find(|k| k.id == own).unwrap().enabled = false;
    assert_eq!(c.sound_gain(c.layer(a).unwrap()), 0.0);
}

#[test]
fn a_copied_layer_goes_on_playing_its_clip() {
    let (mut c, a, _) = show();
    c.layer_mut(a).unwrap().clips[0].muted = true;
    c.press_clip(a, 0, 0.0);
    c.sync_clip_effects();
    let fx = c.new_effect("invert").unwrap();
    c.layer_mut(a).unwrap().clip_effects.push(fx);
    c.sync_clip_effects();
    let layer = c.layer(a).unwrap().clone();
    let copy = c.adopt_layer(layer);
    let id = copy.id;
    assert_eq!(copy.active_slot(), Some(0));
    assert_ne!(copy.active_clip, c.layer(a).unwrap().active_clip, "its own clip");
    c.layers.push(copy);
    c.sync_clip_effects();
    let copy = c.layer(id).unwrap();
    assert_eq!((copy.clip_effects.len(), c.sound_gain(copy)), (1, 0.0));
    assert_eq!(copy.clips[0].effects, copy.clip_effects);
}

#[test]
fn storing_the_current_source_makes_a_new_clip() {
    let (mut c, a, _) = show();
    let l = c.layer_mut(a).unwrap();
    (l.clips[1].muted, l.clips[1].thumb) = (true, "/old.png".into());
    l.source = SourceSpec::Generator("plasma".into());
    assert!(c.store_current_as_clip(a, 0) && c.store_current_as_clip(a, 1) && c.store_current_as_clip(a, 2));
    c.delete_columns(&[0]);
    assert!(c.store_current_as_clip(a, 2));
    let l = c.layer(a).unwrap();
    let mut ids: Vec<u64> = l.clips.iter().filter(|k| !k.is_empty()).map(|k| k.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3, "every clip has an id of its own");
    assert!(!l.clips[0].muted && l.clips[0].thumb.is_empty(), "nothing of the old clip stays");
    assert_eq!(l.active_slot(), Some(2));
}

/// Two flash pads held, both let go: back to what was on before the first.
#[test]
fn two_flashes_end_where_they_began() {
    let (mut c, a, _) = show();
    let l = c.layer_mut(a).unwrap();
    l.set_generator("plasma");
    l.clips[0].trigger = TriggerMode::Flash;
    l.clips[1].trigger = TriggerMode::Flash;
    l.press_clip(0, 0.0, 0.0);
    l.press_clip(1, 0.1, 0.0);
    l.release_clip(0, 0.2, 0.0);
    l.release_clip(1, 0.3, 0.0);
    assert_eq!(l.source, SourceSpec::Generator("plasma".into()));
}

/// A converted file takes the original's tile (one, not two), with its settings, star and collections.
#[test]
fn a_converted_file_takes_the_originals_place() {
    let mut c = Composition::default();
    c.add_media_to("a.mov", "/v/a.mov", Some("Set"));
    c.media_bin[0].favorite = true;
    c.add_layer().source = SourceSpec::Movie { name: "a.mov".into(), path: Some("/v/a.mov".into()) };
    c.swap_media("/v/a.mov", "/v/a_hap.mov", "a_hap.mov");
    assert_eq!(c.media_bin.len(), 1);
    let m = &c.media_bin[0];
    assert_eq!((m.name.as_str(), m.path.as_str(), m.favorite, m.collections.len()), ("a_hap.mov", "/v/a_hap.mov", true, 1));
    assert_eq!(c.media_paths(), ["/v/a_hap.mov"]);
}
