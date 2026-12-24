//! When a shader's parameters change (a patch gains or loses a block, a user shader is edited), everything already
//! using it keeps its settings by name: values, modulations and controller mappings follow their parameter to its
//! new place, new parameters start at their default and removed ones are let go.

use std::collections::HashMap;

use super::*;

impl Composition {
    /// Lets go of every setting that fires (an ISF event: "Off / Fire") once it has been drawn: `held` counts the
    /// frames each has been on. Call once a frame.
    pub fn let_go_events(&mut self, held: &mut HashMap<(u64, usize), u8>) {
        // (Two frames, so the frame on its way to the graphics card when it was pressed doesn't take it along unseen.)
        const FRAMES: u8 = 2;
        let mut on: HashMap<(u64, usize), u8> = HashMap::new();
        let mut settle = |id: u64, desc: Option<&'static crate::shaders::ShaderDesc>, values: &mut Vec<f32>| {
            let Some(d) = desc else { return };
            for (i, p) in d.params.iter().enumerate().filter(|(_, p)| p.labels == crate::shaders::EVENT) {
                let Some(v) = values.get_mut(i).filter(|v| **v > 0.5) else { continue };
                let n = held.get(&(id, i)).map_or(1, |n| n + 1);
                if n > FRAMES {
                    *v = p.min;
                } else {
                    on.insert((id, i), n);
                }
            }
        };
        for e in self.all_effects_mut().filter(|e| e.effect.starts_with(crate::shaders::ISF_EFFECT)) {
            settle(e.id, crate::shaders::effect(&e.effect), &mut e.values);
        }
        for l in &mut self.layers {
            if let SourceSpec::Generator(g) = &l.source
                && g.starts_with(crate::shaders::ISF_GENERATOR)
            {
                settle(l.id, crate::shaders::generator(g), &mut l.generator_values);
            }
        }
        *held = on;
    }

    /// Shader `id` had parameters `old` (names, in order) and now has `new` (name, default): move every effect,
    /// generator layer, clip and MIDI/OSC mapping that uses it over by name.
    pub fn remap_params(&mut self, id: &str, old: &[&str], new: &[(&str, f32)]) {
        if old.len() == new.len() && old.iter().zip(new).all(|(a, (b, _))| a == b) {
            return;
        }
        // Old index → new index: the same name, else the same name in American spelling (patch settings are named
        // after their blocks, and "Colour split Amount" became "Color split Amount": an old patch edited after the
        // update kept its settings only by this).
        let to: Vec<Option<usize>> = old
            .iter()
            .map(|n| new.iter().position(|(m, _)| m == n).or_else(|| new.iter().position(|(m, _)| *m == american(n))))
            .collect();
        let values = |v: &[f32]| -> Vec<f32> {
            let mut out: Vec<f32> = new.iter().map(|(_, d)| *d).collect();
            for (i, j) in to.iter().enumerate() {
                if let (Some(j), Some(x)) = (j, v.get(i)) {
                    out[*j] = *x;
                }
            }
            out
        };
        let mods = |m: &mut Vec<ParamMod>| {
            m.retain_mut(|p| match to.get(p.index).copied().flatten() {
                Some(j) => {
                    p.index = j;
                    true
                }
                None => false,
            })
        };
        let mut effects: Vec<u64> = Vec::new();
        for e in self.all_effects_mut().filter(|e| e.effect == id) {
            e.values = values(&e.values);
            mods(&mut e.mods);
            effects.push(e.id);
        }
        // The chains kept in clips and media files too (a playing clip's live chain is above; its saved one is here).
        for e in self.stored_effects_mut().filter(|e| e.effect == id) {
            e.values = values(&e.values);
            mods(&mut e.mods);
            effects.push(e.id);
        }
        let mut layers: Vec<u64> = Vec::new();
        for l in &mut self.layers {
            if matches!(&l.source, SourceSpec::Generator(g) if g == id) {
                l.generator_values = values(&l.generator_values);
                mods(&mut l.generator_mods);
                layers.push(l.id);
            }
            for c in l.clips.iter_mut().filter(|c| matches!(&c.source, SourceSpec::Generator(g) if g == id)) {
                c.generator_values = values(&c.generator_values);
                mods(&mut c.mods);
            }
        }
        self.retain_controls(&mut |t| {
            let index = match t {
                ControlTarget::EffectParam { effect, index } if effects.contains(effect) => index,
                ControlTarget::GeneratorParam { layer, index } if layers.contains(layer) => index,
                _ => return true,
            };
            match to.get(*index).copied().flatten() {
                Some(j) => {
                    *index = j;
                    true
                }
                None => false,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_follow_their_parameter_by_name() {
        let mut c = Composition::default();
        let l = c.add_layer().id;
        let fx = EffectState { id: 50, effect: "custom:p".into(), enabled: true, values: vec![0.1, 0.2, 0.3], mix: 1.0, mods: vec![ParamMod { index: 2, m: Modulation::default() }, ParamMod { index: 0, m: Modulation::default() }], blend: Default::default(), other: 0, light: 0 };
        c.layer_mut(l).unwrap().effects.push(fx);
        c.control_maps.push(ControlMap::new(ControlSource::MidiCc { channel: 0, cc: 1 }, ControlTarget::EffectParam { effect: 50, index: 2 }));
        c.control_maps.push(ControlMap::new(ControlSource::MidiCc { channel: 0, cc: 1 }, ControlTarget::EffectParam { effect: 50, index: 0 }));
        // "Blur Size" (first) went away; a new "Glow Amount" came in at the end.
        c.remap_params("custom:p", &["Blur Size", "Hue Shift", "Hue Spin"], &[("Hue Shift", 0.0), ("Hue Spin", 0.0), ("Glow Amount", 0.7)]);
        let e = &c.layers[0].effects[0];
        assert_eq!(e.values, vec![0.2, 0.3, 0.7]);
        assert_eq!(e.mods.iter().map(|m| m.index).collect::<Vec<_>>(), vec![1], "Hue Spin's modulation moved, Blur Size's went");
        assert_eq!(c.control_maps.len(), 1);
        assert_eq!(c.control_maps[0].target, ControlTarget::EffectParam { effect: 50, index: 1 });
    }

    /// Effects kept in a clip (not playing) and in a media file follow a shader edit too, and count as used.
    #[test]
    fn clip_and_file_effects_follow_and_count() {
        let mut c = Composition::default();
        let fx = |id| EffectState { id, effect: "custom:p".into(), enabled: true, values: vec![0.1, 0.2], mix: 1.0, mods: Vec::new(), blend: Default::default(), other: 0, light: 0 };
        let l = c.add_layer();
        l.clips.push(crate::Clip { effects: vec![fx(60)], ..Default::default() });
        c.media_bin.push(crate::MediaItem { path: "/a.mov".into(), effects: vec![fx(61)], ..Default::default() });
        assert!(c.used_shader_ids().contains(&"custom:p".to_string()), "a packed show takes the clip's shader");
        c.remap_params("custom:p", &["A", "B"], &[("B", 0.0), ("A", 0.0)]);
        assert_eq!(c.layers[0].clips[0].effects[0].values, vec![0.2, 0.1]);
        assert_eq!(c.media_bin[0].effects[0].values, vec![0.2, 0.1]);
    }
}

/// A setting name in American spelling (colour → color, centre → center, grey → gray), any case.
fn american(name: &str) -> String {
    let mut s = name.to_string();
    for (gb, us) in [("colour", "color"), ("Colour", "Color"), ("COLOUR", "COLOR"), ("centre", "center"), ("Centre", "Center"), ("grey", "gray"), ("Grey", "Gray")] {
        s = s.replace(gb, us);
    }
    s
}

#[cfg(test)]
mod spelling_tests {
    use super::*;

    /// An old patch's "Colour split Amount" keeps its value, modulation and mapping when it's recompiled as "Color split Amount".
    #[test]
    fn renamed_settings_keep_their_values() {
        let mut c = Composition::default();
        let l = c.add_layer();
        l.set_generator("user:p");
        l.generator_values = vec![0.3, 0.7];
        let id = l.id;
        c.remap_params("user:p", &["Speed", "Colour split Amount"], &[("Speed", 0.0), ("Color split Amount", 0.0)]);
        assert_eq!(c.layer(id).unwrap().generator_values, vec![0.3, 0.7]);
    }

    /// Deleting the first of two Blurs leaves the second one's settings with the second.
    #[test]
    fn a_patchs_settings_follow_their_block() {
        let mut p = crate::patch::Patch::new("t", false);
        let (input, out) = (p.nodes.iter().find(|n| n.block == "input").unwrap().id, p.nodes.iter().find(|n| n.block == "output").unwrap().id);
        let (a, b) = (p.add("blur", [0.0; 2]), p.add("blur", [0.0; 2]));
        assert!(p.connect(input, a, 0) && p.connect(a, b, 0) && p.connect(b, out, 0));
        let old = p.setting_keys();
        p.remove(a);
        assert!(p.connect(input, b, 0));
        let new = p.setting_keys();
        let mut c = Composition::default();
        let l = c.add_layer().id;
        let values: Vec<f32> = old.iter().map(|k| if k.starts_with(&format!("{a} ")) { 1.0 } else { 9.0 }).collect();
        c.layer_mut(l).unwrap().effects.push(EffectState { id: 50, effect: "custom:p".into(), enabled: true, values, mix: 1.0, mods: vec![], blend: Default::default(), other: 0, light: 0 });
        let old: Vec<&str> = old.iter().map(String::as_str).collect();
        let new: Vec<(&str, f32)> = new.iter().map(|k| (k.as_str(), 0.0)).collect();
        c.remap_params("custom:p", &old, &new);
        assert!(!new.is_empty() && c.layers[0].effects[0].values.iter().all(|v| *v == 9.0));
    }

    /// "Fire" fires, and is off again by itself.
    #[test]
    fn an_event_lets_go() {
        const D: &crate::shaders::ShaderDesc = &crate::shaders::ShaderDesc { id: "isf:let_go_test", name: "t", entry: "t", params: &[crate::shaders::Param { name: "Reset", min: 0.0, max: 1.0, default: 0.0, labels: crate::shaders::EVENT }, crate::shaders::Param::new("Size", 0.0, 1.0, 1.0)] };
        crate::shaders::register_custom(D);
        let mut c = Composition::default();
        c.master_effects.push(EffectState { id: 50, effect: D.id.into(), enabled: true, values: vec![1.0, 1.0], mix: 1.0, mods: vec![], blend: Default::default(), other: 0, light: 0 });
        let mut held = HashMap::new();
        c.let_go_events(&mut held);
        assert_eq!(c.master_effects[0].values, [1.0, 1.0], "drawn first");
        for _ in 0..3 {
            c.let_go_events(&mut held);
        }
        assert_eq!(c.master_effects[0].values, [0.0, 1.0]);
        crate::shaders::unregister_custom(D.id);
    }
}
