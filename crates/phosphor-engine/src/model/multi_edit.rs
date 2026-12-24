//! Editing several layers at once: what changed on one layer is copied to the others.
use super::*;

/// Settings that belong to one layer and never copy over (who it is, what it plays, where it sits).
const OWN: &[&str] = &["id", "name", "source", "generator_values", "generator_mods", "clips", "parent", "comp", "collection", "autopilot_before", "effects", "clip_effects", "clip_effects_from", "dials"];
/// What launching a clip brings along: a launch isn't an edit.
const LAUNCHED: &[&str] = &["rate", "direction", "loop_in", "loop_out", "loop_beats", "sync_beats", "opacity", "playing"];

impl Composition {
    /// Copies every setting that differs between `before` and the layer with its id now onto the layers in `to`.
    /// Returns how many settings changed.
    pub fn copy_layer_changes(&mut self, before: &LayerState, to: &[u64]) -> usize {
        let Some(after) = self.layer(before.id) else { return 0 };
        let (Ok(serde_json::Value::Object(old)), Ok(serde_json::Value::Object(new))) = (serde_json::to_value(before), serde_json::to_value(after)) else {
            return 0;
        };
        let launched = before.active_clip != after.active_clip;
        // (A collection started or stopped sets its layer's autopilot itself.)
        let collection = before.collection != after.collection || before.autopilot_before != after.autopilot_before;
        let changed: Vec<(String, serde_json::Value)> =
            new.into_iter().filter(|(k, v)| !OWN.contains(&k.as_str()) && !(collection && k == "autopilot") && !(launched && LAUNCHED.contains(&k.as_str())) && old.get(k) != Some(v)).collect();
        if changed.is_empty() {
            return 0;
        }
        for l in self.layers.iter_mut().filter(|l| to.contains(&l.id) && l.id != before.id) {
            let Ok(serde_json::Value::Object(mut v)) = serde_json::to_value(&*l) else { continue };
            for (k, val) in &changed {
                // The place and size: only the parts that moved (a layer moved across keeps its own scale and pins).
                if let (true, Some(theirs), Some(was), Some(now)) = (k == "transform", v.get_mut(k).and_then(|t| t.as_object_mut()), old.get(k).and_then(|t| t.as_object()), val.as_object()) {
                    for (part, x) in now.iter().filter(|(part, x)| was.get(*part) != Some(*x)) {
                        theirs.insert(part.clone(), x.clone());
                    }
                    // (Parts left out of the file while they're at their default.)
                    for part in was.keys().filter(|p| !now.contains_key(*p)) {
                        theirs.remove(part);
                    }
                    continue;
                }
                v.insert(k.clone(), val.clone());
            }
            if let Ok(mut edited) = serde_json::from_value::<LayerState>(serde_json::Value::Object(v)) {
                // Not saved, so not in the JSON: keep what's playing.
                edited.active_clip = l.active_clip;
                edited.transition = l.transition.take();
                edited.flash_return = l.flash_return.take();
                edited.voice_turn = l.voice_turn;
                edited.source = std::mem::replace(&mut l.source, SourceSpec::None);
                *l = edited;
            }
        }
        changed.len()
    }
}

impl Composition {
    /// Copies how a clip plays (its trigger mode, mute, opacity, end and own settings) from `before` → the clip at `from` now, onto
    /// the clips at `to` (layer, slot), for whatever changed. Returns how many settings changed.
    pub fn copy_clip_changes(&mut self, before: &Clip, from: (u64, usize), to: &[(u64, usize)]) -> usize {
        let Some(after) = self.layer(from.0).and_then(|l| l.clips.get(from.1)).cloned() else { return 0 };
        let (trigger, muted, own, at_end) = (after.trigger != before.trigger, after.muted != before.muted, after.own != before.own, after.at_end != before.at_end);
        let opacity = after.opacity != before.opacity;
        for &(layer, slot) in to.iter().filter(|t| **t != from) {
            if let Some(k) = self.layer_mut(layer).and_then(|l| l.clips.get_mut(slot)).filter(|k| !k.is_empty()) {
                if trigger {
                    k.trigger = after.trigger;
                }
                if muted {
                    k.muted = after.muted;
                }
                if opacity {
                    k.opacity = after.opacity;
                }
                if own {
                    match (&before.own, &after.own, &mut k.own) {
                        // One setting changed: that one (each clip's own loop points and speed stay its own).
                        (Some(was), Some(now), Some(theirs)) => theirs.take_changes(was, now),
                        _ => k.own.clone_from(&after.own),
                    }
                }
                if at_end && matches!(k.source, SourceSpec::Movie { .. }) {
                    k.at_end = after.at_end;
                }
            }
        }
        [trigger, muted, own, at_end, opacity].iter().filter(|c| **c).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_changes_go_to_the_selected_clips() {
        let mut c = Composition::default();
        let clip = |id| Clip { id, name: format!("C{id}"), source: SourceSpec::Generator("plasma".into()), ..Default::default() };
        c.layers.push(LayerState { id: 1, clips: vec![clip(10), clip(11), Clip::default()], ..Default::default() });
        let before = c.layers[0].clips[0].clone();
        c.layers[0].clips[0].trigger = TriggerMode::Flash;
        c.layers[0].clips[0].name = "Renamed".into();
        assert_eq!(c.copy_clip_changes(&before, (1, 0), &[(1, 1), (1, 2)]), 1);
        assert_eq!((c.layers[0].clips[1].trigger, c.layers[0].clips[1].name.as_str()), (TriggerMode::Flash, "C11"), "names stay");
        assert!(c.layers[0].clips[2].is_empty(), "empty slots stay empty");
    }

    #[test]
    fn one_changed_setting_leaves_the_other_clips_theirs() {
        let mut c = Composition::default();
        let own = |rate, loop_in| Some(ClipSettings { rate, loop_in, ..LayerState::default().clip_settings() });
        let clip = |id, own| Clip { id, source: SourceSpec::Generator("plasma".into()), own, ..Default::default() };
        c.layers.push(LayerState { id: 1, clips: vec![clip(10, own(1.0, 0.1)), clip(11, own(1.0, 0.6))], ..Default::default() });
        let before = c.layers[0].clips[0].clone();
        c.layers[0].clips[0].opacity = Some(0.5);
        c.layers[0].clips[0].own.as_mut().unwrap().rate = 2.0;
        assert_eq!(c.copy_clip_changes(&before, (1, 0), &[(1, 1)]), 2);
        let k = &c.layers[0].clips[1];
        assert_eq!(k.opacity, Some(0.5));
        assert_eq!((k.own.as_ref().unwrap().rate, k.own.as_ref().unwrap().loop_in), (2.0, 0.6), "its loop point stays");
    }

    /// "names, sources, clips and effects stay each layer's own", and only the part of the place that moved goes over.
    #[test]
    fn effects_and_the_rest_of_the_place_stay_each_layers_own() {
        let mut c = Composition::default();
        let fx = |id| EffectState { id, effect: "invert".into(), enabled: true, values: vec![], mix: 1.0, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 };
        for id in 1..=2 {
            c.layers.push(LayerState { id, clip_effects: vec![fx(id * 10)], clip_effects_from: EffectsOwner::Clip(id * 100), active_clip: Some(id * 100), rate: id as f32, ..Default::default() });
        }
        c.layers[1].transform.scale = 0.5;
        c.layers[1].transform.corners = Some([[0.1, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        let before = c.layers[0].clone();
        c.layers[0].clip_effects[0].mix = 0.3;
        c.layers[0].transform.x = 0.2;
        c.copy_layer_changes(&before, &[2]);
        assert_eq!((c.layers[1].clip_effects[0].id, c.layers[1].clip_effects[0].mix), (20, 1.0));
        assert_eq!((c.layers[1].transform.x, c.layers[1].transform.scale), (0.2, 0.5));
        assert!(c.layers[1].transform.corners.is_some(), "its pins stay");
        // A clip launched on the first: its speed isn't an edit of the second.
        let before = c.layers[0].clone();
        c.layers[0].active_clip = Some(101);
        c.layers[0].rate = 4.0;
        c.copy_layer_changes(&before, &[2]);
        assert_eq!(c.layers[1].rate, 2.0);
    }

    #[test]
    fn a_change_goes_to_every_selected_layer() {
        let mut c = Composition::default();
        for id in 1..=3 {
            c.layers.push(LayerState { id, name: format!("L{id}"), opacity: 1.0, ..Default::default() });
        }
        let before = c.layers[0].clone();
        c.layers[0].opacity = 0.25;
        c.layers[0].blend = BlendMode::Add;
        c.layers[0].name = "Renamed".into();
        assert_eq!(c.copy_layer_changes(&before, &[2]), 2);
        assert_eq!((c.layers[1].opacity, c.layers[1].blend, c.layers[1].name.as_str()), (0.25, BlendMode::Add, "L2"), "names stay");
        assert_eq!(c.layers[2].opacity, 1.0, "not selected");
    }

    /// Stopping (or starting) a collection on one layer sets that layer's autopilot: the others go on by themselves.
    #[test]
    fn a_collection_stopped_leaves_the_others_autopilot() {
        let mut c = Composition::default();
        for id in 1..=2 {
            c.layers.push(LayerState { id, autopilot: Autopilot::Next, ..Default::default() });
        }
        c.layers[0].collection = Some("Loops".into());
        let before = c.layers[0].clone();
        c.layers[0].collection = None;
        c.layers[0].autopilot = Autopilot::Off;
        c.copy_layer_changes(&before, &[2]);
        assert_eq!(c.layers[1].autopilot, Autopilot::Next);
        let before = c.layers[1].clone();
        c.layers[1].autopilot = Autopilot::Random;
        c.copy_layer_changes(&before, &[1]);
        assert_eq!(c.layers[0].autopilot, Autopilot::Random, "picked by hand: it goes to both");
    }
}
