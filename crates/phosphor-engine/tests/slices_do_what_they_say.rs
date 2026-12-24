//! What the mapping tools say they do to a slice, on every kind of slice (corners, mesh, curved edges, line).
use phosphor_engine::Composition;
use phosphor_engine::mapping::{Align, Mapping, Mask, Mesh, Surface, mask_to_output, output_to_mask, surface_to_output};

fn near(a: [f32; 2], b: [f32; 2], within: f32) -> bool {
    (a[0] - b[0]).abs() < within && (a[1] - b[1]).abs() < within
}

fn slice(id: u64) -> Surface {
    Surface { id, corners: [[0.2, 0.2], [0.6, 0.2], [0.6, 0.6], [0.2, 0.6]], ..Default::default() }
}

fn bent(id: u64) -> Surface {
    let mut s = slice(id);
    s.set_bend(true);
    s.bend.as_mut().unwrap().handles[0] = [[0.0, -0.1], [0.0, -0.1]];
    s
}

#[test]
fn a_mask_on_a_slice_follows_its_curved_edge() {
    let s = bent(1);
    assert!(near(surface_to_output(&s, [0.5, 0.0]), s.warp_at(0.5, 0.0), 1e-5));
    assert!(s.warp_at(0.5, 0.0)[1] < 0.15, "the edge is bent");
}

/// A mask point put on a warped slice stays where it was put.
#[test]
fn a_mask_put_on_a_warped_slice_doesnt_jump() {
    let mut meshed = slice(1);
    meshed.set_mesh(true, 3, 3);
    let k = 5; // An inner point, pulled a good way over.
    meshed.mesh.as_mut().unwrap().points[k][0] += 0.05;
    for s in [meshed, bent(1)] {
        let m = Mask { attached: Some(1), ..Default::default() };
        let all = [s];
        for p in [[0.35, 0.35], [0.4, 0.3], [0.3, 0.5]] {
            let back = mask_to_output(&all, &m, output_to_mask(&all, &m, p));
            assert!(near(back, p, 1e-3), "{p:?} came back as {back:?}");
        }
    }
}

/// Mirror flips the shape; the picture stays the right way round, also on a mesh, and curves flip along.
#[test]
fn mirror_keeps_a_mesh_slices_picture_the_right_way_round() {
    let mut s = slice(1);
    s.set_mesh(true, 3, 2);
    let mesh = s.mesh.as_mut().unwrap();
    mesh.points[1][0] += 0.05;
    let before: Vec<_> = mesh.points.clone();
    let mut m = Mapping { surfaces: vec![s], ..Default::default() };
    assert!(m.mirror_shape(1, true, 1.0));
    let mesh = m.surfaces[0].mesh.as_ref().unwrap();
    assert!(mesh.point(0, 0)[0] < mesh.point(3, 0)[0], "the first column is still on the left");
    assert!(near(mesh.point(2, 0), [0.8 - before[1][0], 0.2], 1e-5), "the pulled point is mirrored");
    m.mirror_shape(1, true, 1.0);
    for (a, b) in m.surfaces[0].mesh.as_ref().unwrap().points.iter().zip(&before) {
        assert!(near(*a, *b, 1e-5), "twice = as it was");
    }
}

#[test]
fn mirror_and_a_typed_size_take_the_curves_along() {
    let mut s = slice(1);
    s.set_bend(true);
    s.bend.as_mut().unwrap().handles[0] = [[0.0, -0.1], [0.0, 0.0]]; // Bulges near the left end of the top edge.
    let was = s.clone();
    let mut m = Mapping { surfaces: vec![s], ..Default::default() };
    m.mirror_shape(1, true, 1.0);
    for t in [0.0, 0.25, 0.7] {
        for x in [0.0, 0.2, 0.5, 0.9] {
            let (a, b) = (m.surfaces[0].warp_at(x, t), was.warp_at(1.0 - x, t));
            assert!(near(a, [0.8 - b[0], b[1]], 1e-5), "across: ({x}, {t}) {a:?} {b:?}");
        }
    }
    let mut m = Mapping { surfaces: vec![was.clone()], ..Default::default() };
    m.mirror_shape(1, false, 1.0);
    let (a, b) = (m.surfaces[0].warp_at(0.2, 1.0), was.warp_at(0.2, 0.0));
    assert!(near(a, [b[0], 0.8 - b[1]], 1e-5), "up and down: {a:?} {b:?}");
    // Half as high: the bulge is half as high too.
    let mut m = Mapping { surfaces: vec![was.clone()], ..Default::default() };
    assert!(m.set_shape_box(1, [0.2, 0.2, 0.4, 0.2], 1.0));
    let (a, b) = (0.2 - m.surfaces[0].warp_at(0.2, 0.0)[1], 0.2 - was.warp_at(0.2, 0.0)[1]);
    assert!((a - b / 2.0).abs() < 1e-5, "{a} {b}");
}

/// "The shape doesn't change": also when points were bent by hand.
#[test]
fn a_new_mesh_column_or_row_keeps_curves_bent_by_hand() {
    let mut m = Mesh::from_corners(&slice(1).corners, 3, 3);
    m.set_direction(5, 0, [0.15, 0.08]);
    m.set_direction(5, 1, [-0.05, 0.12]);
    for (name, more) in [("column", m.with_column_after(1).unwrap()), ("column before", m.with_column_after(0).unwrap()), ("row", m.with_row_after(1).unwrap()), ("row before", m.with_row_after(0).unwrap())] {
        let far = (0..=40)
            .flat_map(|j| (0..=40).map(move |i| (i as f32 / 40.0, j as f32 / 40.0)))
            .map(|(s, t)| {
                // The same place on the finer grid.
                let split = |v: f32, n: f32, at: f32| {
                    let x = v * n;
                    let y = if x <= at { x } else if x <= at + 1.0 { at + (x - at) * 2.0 } else { x + 1.0 };
                    y / (n + 1.0)
                };
                let (a, b) = match name {
                    "column" => (split(s, 3.0, 1.0), t),
                    "column before" => (split(s, 3.0, 0.0), t),
                    "row" => (s, split(t, 3.0, 1.0)),
                    _ => (s, split(t, 3.0, 0.0)),
                };
                let (p, q) = (m.eval(s, t), more.eval(a, b));
                (p[0] - q[0]).abs().max((p[1] - q[1]).abs())
            })
            .fold(0.0f32, f32::max);
        println!("{name} {far}");
        assert!(far < 0.008, "{name}: the shape moved by {far}");
    }
}

#[test]
fn fill_the_output_fills_it_whatever_the_slice_is() {
    let full = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut meshed = slice(1);
    meshed.set_mesh(true, 3, 3);
    let mut moved = slice(1);
    moved.transform.x = 0.2;
    for mut s in [slice(1), meshed, moved, bent(1)] {
        assert!(s.fill_output());
        s.sync_corners();
        assert_eq!(s.corners, full);
        assert!(s.transform.is_identity());
        assert!(near(s.warp_at(0.5, 0.0), [0.5, 0.0], 1e-5) && near(s.warp_at(1.0, 0.5), [1.0, 0.5], 1e-5), "straight edges");
    }
    let mut locked = slice(1);
    locked.locked = true;
    assert!(!locked.fill_output() && locked.corners == slice(1).corners, "a locked slice stays");
}

/// "Centre in the output": where it's seen, so with its Transform.
#[test]
fn centre_counts_the_slices_transform() {
    let mut s = slice(1);
    s.transform.x = 0.2;
    let mut m = Mapping { surfaces: vec![s], ..Default::default() };
    assert_eq!(m.align(&[1], Align::CenterOutput, 1.0), 1);
    let shown = Mapping::animated(std::borrow::Cow::Borrowed(&m), &Default::default(), 1.0);
    assert!(near(shown.surfaces[0].center(), [0.5, 0.5], 1e-5), "{:?}", shown.surfaces[0].center());
}

#[test]
fn copy_its_look_takes_the_soft_edges_motion_along() {
    let mut a = slice(1);
    a.feather = 0.2;
    a.feather_mod = Some(Default::default());
    let mut b = slice(2);
    b.copy_look_from(&a);
    assert!(b.feather_mod.is_some());
}

/// A venue with one output mirroring another, loaded into a project whose outputs have other ids.
#[test]
fn a_venue_keeps_an_output_that_shows_another_one() {
    let mut a = Composition::default();
    a.ensure_outputs();
    let first = a.outputs[0].id;
    let second = a.add_output();
    let sid = a.new_id();
    a.output_mut(second).unwrap().mapping.surfaces.push(Surface { layer: Some(first), ..slice(sid) });
    let mut b = Composition { next_id: 500, ..Default::default() };
    b.ensure_outputs();
    b.apply_venue(&a.venue_json()).unwrap();
    assert_ne!(b.outputs[0].id, first);
    assert_eq!(b.outputs[1].mapping.surfaces[0].layer, Some(b.outputs[0].id));
}

/// The Soft edges button gives each side its own edge and leaves the plain one at 0: the blend curve still shapes them.
#[test]
fn the_blend_curve_is_there_for_soft_sides() {
    use phosphor_engine::mapping::SliceShape;
    let mut s = slice(1);
    assert!(!s.has_soft_edge());
    s.edges = Some([0.0, 0.2, 0.0, 0.0]);
    assert!(s.has_soft_edge());
    s.shape = SliceShape::Ellipse;
    assert!(!s.sides_apply() && !s.has_soft_edge(), "an ellipse has no sides");
    s.feather = 0.1;
    assert!(s.has_soft_edge());
}

#[test]
fn filling_the_output_works_on_a_mesh_and_not_on_a_locked_slice() {
    let mut s = slice(1);
    s.mesh = Some(Mesh::from_corners(&s.corners, 3, 3));
    s.transform.x = 0.2;
    assert!(s.fill_output());
    s.sync_corners();
    assert_eq!(s.corners, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    assert!(s.transform.is_identity());
    let mut l = slice(2);
    l.locked = true;
    assert!(!l.fill_output());
    assert_eq!(l.corners, slice(2).corners);
}
