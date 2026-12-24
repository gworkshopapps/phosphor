//! A project with one of everything in it: what the save, undo and "keeps what it says" tests work on. A new part of
//! a project goes in here, so it's checked too.

use phosphor_engine::*;

pub fn everything() -> Composition {
    let mut c = Composition::default();
    for (_, _, make) in TEMPLATES {
        c.merge(make());
    }
    let target = ControlTarget::MasterFade;
    let bind = || Binding::new(ControlTarget::MasterFade);
    let sway = Modulation::default();
    let dial = || MacroDial { name: "Heat".into(), value: 0.3, targets: vec![Binding::new(ControlTarget::MasterFade)] };
    // Layers: a movie with clips that have settings of their own, a picture, in a group, in a second comp.
    c.add_media("a.mov", "/media/a.mov");
    c.create_collection("Loops");
    c.add_to_collection(0, "Loops");
    c.add_collection_folder("Loops", "/media/loops");
    let fx = |c: &mut Composition| {
        let mut e = c.new_effect("blur").or_else(|| c.new_effect("fx_blur")).unwrap_or_else(|| {
            let id = c.layers.iter().flat_map(|l| &l.effects).map(|e| e.effect.clone()).next().expect("a template has an effect");
            c.new_effect(&id).expect("that effect")
        });
        e.mix = 0.6;
        e
    };
    let movie = SourceSpec::Movie { name: "a.mov".into(), path: Some("/media/a.mov".into()) };
    let (e1, e2, e3, e4, e5) = (fx(&mut c), fx(&mut c), fx(&mut c), fx(&mut c), fx(&mut c));
    let clip_ids = (c.new_id(), c.new_id());
    let l = c.add_layer();
    let first = l.id;
    l.source = movie.clone();
    l.opacity_mod = Some(sway);
    l.dials = vec![dial()];
    l.effects = vec![e1];
    l.sound_device = Some("Speakers".into());
    l.collection = Some("Loops".into());
    l.clips = vec![
        Clip { id: clip_ids.0, name: "one".into(), source: movie.clone(), own: Some(l.clip_settings()), opacity: Some(0.4), effects: vec![e2], dials: vec![dial()], thumb: "/t.png".into(), at_end: ClipEnd::Next, ..Default::default() },
        Clip { id: clip_ids.1, name: "two".into(), source: SourceSpec::Image { name: "b.png".into(), path: Some("/media/b.png".into()) }, ..Default::default() },
    ];
    let second = c.add_layer().id;
    let g = c.create_group(&[first, second]).expect("a group");
    let group = c.groups.iter_mut().find(|x| x.id == g).expect("it");
    group.opacity_mod = Some(sway);
    group.effects = vec![e3];
    group.dials = vec![dial()];
    let comp = c.add_comp("Second");
    c.comps.iter_mut().find(|x| x.id == comp).expect("it").opacity_mod = Some(sway);
    c.open_comp = Some(comp);
    let mut there = LayerState { id: c.new_id(), name: "There".into(), comp: Some(comp), ..Default::default() };
    there.set_generator("plasma");
    c.layers.push(there);
    c.master_effects = vec![e4];
    c.master_dials = vec![dial()];
    c.master_fade_mod = Some(sway);
    // An output with slices (a mesh, a bend, a group, effects), masks and a projector.
    let out = c.add_output();
    let (s1, s2, m1, sg) = (c.new_id(), c.new_id(), c.new_id(), c.new_id());
    let o = c.outputs.iter_mut().find(|o| o.id == out).expect("it");
    o.projector = Some(Projector::default());
    o.guides = vec![(true, 0.25)];
    o.stage = Some(StagePlace { x: 0.1, y: 0.2, w: 0.3 });
    o.mapping.add_surface(s1).set_mesh(true, 3, 2);
    let s = o.mapping.add_surface(s2);
    s.set_bend(true);
    s.effects = vec![e5];
    s.feather_mod = Some(sway);
    s.edges = Some([0.1; 4]);
    s.group = Some(sg);
    o.mapping.groups.push(mapping::SliceGroup { id: sg, name: "Wall".into(), ..Default::default() });
    let m = o.mapping.add_mask(m1);
    m.handles = vec![Some([0.1, 0.0]); m.points.len()];
    m.corners = vec![true; m.points.len()];
    m.feather_mod = Some(sway);
    // Control: mappings, sends, follows, locks, limits, a surface with every widget, modulators.
    c.control_maps.push(ControlMap::new(ControlSource::MidiCc { channel: 1, cc: 7 }, target.clone()));
    c.control_prefs.set_locked(&target, true);
    c.control_prefs.add_snap(&target, 0.5);
    c.control_prefs.set_limit(&target, true, Some(0.1));
    for kind in WidgetKind::ALL {
        let id = c.surface.add(kind);
        let w = c.surface.widgets.iter_mut().find(|w| w.id == id).expect("it");
        w.bindings = vec![bind()];
        w.motion = Some(sway);
        w.inputs = vec![target.clone()];
        w.items = vec!["x".into()];
    }
    c.surface.save_preset("Drop".into());
    let mid = c.new_id();
    c.modulators.push(Modulator { id: mid, name: "Slow".into(), band: Some([0.1, 0.4]), sequence: Some(StepTrack::default()), data: Some(DataFeed::default()), event: Some(Trigger::default()), ..Default::default() });
    // The timeline, cues, lasers.
    c.timeline.tracks.push(Track { target: target.clone(), keys: Vec::new(), enabled: true });
    c.timeline.tracks[0].set_key(1.0, 0.5);
    c.timeline.set_look(7, 1.0, 3);
    let cue = c.record_cue("Opening".into());
    c.cues.cues.push(cue);
    c.lasers.projectors.push(LaserProjector { id: 7, name: "Left".into(), ..Default::default() });
    c.add_song("First song");
    // As it opens: ids and order settled.
    Composition::from_json(&c.to_json()).expect("it opens")
}
