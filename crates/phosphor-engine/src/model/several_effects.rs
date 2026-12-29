//! One effect setting for several slices: what was changed on one slice's effects, done on the other picked ones
//! (a user with six slices had to set Rounded Corners up on each: ticket #521).
//! The same idea as `multi_edit` for layers and clips.

use super::{Composition, EffectState};

/// Where each effect of `from` is in `to`: the first Blur is the other's first Blur, the second its second.
fn matches(from: &[EffectState], to: &[EffectState]) -> Vec<Option<usize>> {
    let nth = |i: usize| from[..i].iter().filter(|e| e.effect == from[i].effect).count();
    (0..from.len()).map(|i| to.iter().enumerate().filter(|(_, e)| e.effect == from[i].effect).map(|(k, _)| k).nth(nth(i))).collect()
}

/// What changed between `was` and `now` (the same effect), done to `other` (that effect on another slice). Settings
/// that weren't touched stay as `other` has them.
fn follow(was: &EffectState, now: &EffectState, other: &mut EffectState) {
    // (A chain from an older project has fewer values than its shader has settings; the editor fills them in, and that
    // isn't a change.)
    let changed: Vec<usize> = (0..was.values.len().min(now.values.len())).filter(|i| was.values[*i] != now.values[*i]).collect();
    if let Some(last) = changed.last() {
        if other.values.len() <= *last {
            let defaults = crate::shaders::effect(&other.effect).map(|d| d.defaults()).unwrap_or_default();
            for i in other.values.len()..now.values.len() {
                other.values.push(defaults.get(i).copied().unwrap_or(now.values[i]));
            }
        }
        changed.iter().for_each(|i| other.values[*i] = now.values[*i]);
    }
    if was.mods != now.mods {
        let of = |fx: &EffectState, i: usize| fx.mods.iter().filter(|m| m.index == i).copied().collect::<Vec<_>>();
        let mut touched: Vec<usize> = was.mods.iter().chain(&now.mods).map(|m| m.index).collect();
        touched.sort_unstable();
        touched.dedup();
        for i in touched.into_iter().filter(|i| of(was, *i) != of(now, *i)) {
            other.mods.retain(|m| m.index != i);
            other.mods.extend(of(now, i));
        }
    }
    if was.enabled != now.enabled {
        other.enabled = now.enabled;
    }
    if was.mix != now.mix {
        other.mix = now.mix;
    }
    if was.blend != now.blend {
        other.blend = now.blend;
    }
}

impl Composition {
    /// Slice `from`'s effects were `was` before a change: the same change on the slices `to`. Effects are matched by
    /// kind; one added there comes to all, one removed goes from all, and a new order is followed where a slice had
    /// the same effects in the same order.
    pub fn copy_effect_changes(&mut self, from: u64, was: &[EffectState], to: &[u64]) {
        let Some(now) = self.slice(from).map(|s| s.effects.clone()) else { return };
        if now == was {
            return;
        }
        for id in to.iter().filter(|id| **id != from) {
            let Some(have) = self.slice_mut(*id).map(|s| std::mem::take(&mut s.effects)) else { continue };
            let place = matches(was, &have);
            let same = have.len() == was.len() && have.iter().zip(was).all(|(a, b)| a.effect == b.effect);
            let mut left: Vec<Option<EffectState>> = have.into_iter().map(Some).collect();
            // Every effect of the changed slice as this one has it now (None = this slice never had it).
            let mut followed: Vec<(Option<usize>, Option<EffectState>)> = Vec::new();
            for fx in &now {
                match was.iter().position(|w| w.id == fx.id) {
                    Some(i) => {
                        let at = place[i];
                        let mut mine = at.and_then(|k| left[k].take());
                        if let Some(m) = &mut mine {
                            follow(&was[i], fx, m);
                        }
                        followed.push((at, mine));
                    }
                    None => followed.push((None, Some(EffectState { id: self.new_id(), ..fx.clone() }))),
                }
            }
            for (i, w) in was.iter().enumerate() {
                if !now.iter().any(|f| f.id == w.id)
                    && let Some(k) = place[i]
                {
                    left[k] = None;
                }
            }
            let chain: Vec<EffectState> = if same {
                followed.into_iter().filter_map(|(_, fx)| fx).collect()
            } else {
                let mut new = Vec::new();
                for (at, fx) in followed {
                    match at {
                        Some(k) => left[k] = fx,
                        None => new.extend(fx),
                    }
                }
                left.into_iter().flatten().chain(new).collect()
            };
            if let Some(s) = self.slice_mut(*id) {
                s.effects = chain;
            }
        }
    }

    /// The slices `to` get slice `from`'s effects in place of their own.
    pub fn give_effects(&mut self, from: u64, to: &[u64]) {
        let Some(effects) = self.slice(from).map(|s| s.effects.clone()) else { return };
        for id in to.iter().filter(|id| **id != from) {
            let fresh = self.adopt_effects(effects.clone());
            if let Some(s) = self.slice_mut(*id) {
                s.effects = fresh;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(chains: &[&[&str]]) -> (Composition, Vec<u64>) {
        let mut c = Composition::default();
        let ids: Vec<u64> = chains.iter().map(|_| c.new_id()).collect();
        if c.outputs.is_empty() {
            c.outputs.push(Default::default());
        }
        for (id, chain) in ids.iter().zip(chains) {
            c.outputs[0].mapping.add_surface(*id);
            let fx: Vec<EffectState> = chain.iter().map(|e| EffectState { id: 0, effect: e.to_string(), enabled: true, values: vec![0.1, 0.2, 0.3], mix: 1.0, mods: vec![], blend: Default::default(), other: 0, light: 0 }).collect();
            let fx = c.adopt_effects(fx);
            c.slice_mut(*id).unwrap().effects = fx;
        }
        (c, ids)
    }

    fn change(c: &mut Composition, ids: &[u64], how: impl FnOnce(&mut Vec<EffectState>)) {
        let was = c.slice(ids[0]).unwrap().effects.clone();
        how(&mut c.slice_mut(ids[0]).unwrap().effects);
        c.copy_effect_changes(ids[0], &was, ids);
    }

    fn kinds(c: &Composition, id: u64) -> Vec<&str> {
        c.slice(id).unwrap().effects.iter().map(|e| e.effect.as_str()).collect()
    }

    #[test]
    fn one_change_reaches_every_picked_slice_and_leaves_the_rest_alone() {
        let (mut c, ids) = comp(&[&["round", "chase"], &["round", "chase"], &["chase"], &[]]);
        // Each slice's own number stays while the speed is set for all.
        for (n, id) in ids[..3].iter().enumerate() {
            c.slice_mut(*id).unwrap().effects.last_mut().unwrap().values[0] = n as f32;
        }
        change(&mut c, &ids, |fx| fx[1].values[2] = 0.9);
        let last = |c: &Composition, i: usize| c.slice(ids[i]).unwrap().effects.last().map(|e| e.values.clone());
        assert_eq!((last(&c, 1), last(&c, 2), last(&c, 3)), (Some(vec![1.0, 0.2, 0.9]), Some(vec![2.0, 0.2, 0.9]), None));
        // Switched off, mixed: all of them.
        change(&mut c, &ids, |fx| (fx[1].enabled, fx[1].mix) = (false, 0.5));
        assert!(ids[..3].iter().all(|id| c.slice(*id).unwrap().effects.last().is_some_and(|e| !e.enabled && e.mix == 0.5)));
        assert!(c.slice(ids[1]).unwrap().effects[0].enabled);
    }

    #[test]
    fn effects_added_removed_and_moved_follow_with_ids_of_their_own() {
        let (mut c, ids) = comp(&[&["a", "b", "a"], &["a", "b", "a"], &["b", "x", "a"]]);
        c.slice_mut(ids[1]).unwrap().effects[2].values[0] = 0.7;
        change(&mut c, &ids, |fx| fx.swap(0, 2));
        assert_eq!(c.slice(ids[1]).unwrap().effects[0].values[0], 0.7, "the second a moved to the front, not the first");
        assert_eq!(kinds(&c, ids[2]), ["b", "x", "a"], "a slice with other effects keeps its order");
        change(&mut c, &ids, |fx| drop(fx.remove(1)));
        assert_eq!((kinds(&c, ids[1]), kinds(&c, ids[2])), (vec!["a", "a"], vec!["x", "a"]));
        let id = c.new_id();
        change(&mut c, &ids, |fx| {
            let new = EffectState { id, effect: "new".into(), ..fx[0].clone() };
            fx.insert(1, new);
        });
        assert_eq!((kinds(&c, ids[1]), kinds(&c, ids[2])), (vec!["a", "new", "a"], vec!["x", "a", "new"]));
        let mut all: Vec<u64> = ids.iter().flat_map(|id| c.slice(*id).unwrap().effects.iter().map(|e| e.id)).collect();
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n, "no two effects share an id");
        c.give_effects(ids[0], &ids);
        assert_eq!(kinds(&c, ids[2]), ["a", "new", "a"]);
    }

    #[test]
    fn settings_filled_in_by_the_editor_are_no_change() {
        let (mut c, ids) = comp(&[&["a"], &["a"]]);
        c.slice_mut(ids[0]).unwrap().effects[0].values = vec![];
        change(&mut c, &ids, |fx| fx[0].values = vec![9.0, 9.0, 9.0]);
        assert_eq!(c.slice(ids[1]).unwrap().effects[0].values, [0.1, 0.2, 0.3]);
    }
}
