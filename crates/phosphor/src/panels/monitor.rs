//! Preview windows (VDMX's Preview plugin): as many as you like, each showing the output window, the mix, one
//! layer, one group / comp or one output after its mapping. Open one from the Preview bar, View › New Preview
//! Window, or any layer / group / output's right-click menu (`request_preview`).

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MonitorSource {
    /// Exactly what the output window shows (after master fade and mapping).
    Output,
    /// The mix after master effects, before mapping.
    Mix,
    /// One layer after its effects, before blending.
    Layer(u64),
    /// One group (comp) after its effects, before blending.
    Group(u64),
    /// One output after its mapping (what that projector shows).
    OneOutput(u64),
}

pub const PREVIEW_REQUEST: &str = "phosphor_preview_request";
pub const SNAPSHOT_REQUEST: &str = "phosphor_snapshot_request";

/// Saves a picture of one layer, group or comp at the canvas size (from any panel; the app asks where to save it).
pub(crate) fn request_snapshot(ui: &egui::Ui, id: u64) {
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(SNAPSHOT_REQUEST), id));
}

/// The monitor key a layer / group / comp snapshot is read through.
pub const SNAPSHOT_KEY: u8 = 254;
/// The Projects window's picture of a project, read back (small, without waiting) after a Save.
pub const PROJECT_PICTURE_KEY: u8 = 248;

/// Opens a new preview window showing `source` (from any panel; the app opens it after this frame).
pub(crate) fn request_preview(ui: &egui::Ui, source: MonitorSource) {
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(PREVIEW_REQUEST), source));
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct MonitorCfg {
    pub source: MonitorSource,
    pub grid: bool,
    /// Click / drag on the picture = X/Y data (two Hand modulators any control can follow), like VDMX's preview.
    #[serde(default)]
    pub xy: bool,
    /// Draw a new picture at most this often (0 = every frame): previews nobody needs smooth cost less.
    #[serde(default)]
    pub fps: f32,
}

impl Default for MonitorCfg {
    fn default() -> Self {
        Self { source: MonitorSource::Mix, grid: false, xy: false, fps: 0.0 }
    }
}

/// Frame-rate choices for a preview window (0 = every frame).
const PREVIEW_RATES: [(f32, &str); 4] = [(0.0, "Every frame"), (30.0, "30 fps"), (15.0, "15 fps"), (5.0, "5 fps")];

pub fn monitor_source_name(st: &State, n: u8) -> String {
    match st.monitors.get(&n).map(|c| c.source).unwrap_or(MonitorSource::Mix) {
        MonitorSource::Output => "Output".into(),
        MonitorSource::Mix => "Mix".into(),
        MonitorSource::Layer(id) => crate::ui::layer_name(&st.comp.layers, id),
        MonitorSource::Group(id) => st.comp.group(id).map(|g| g.name.clone()).or_else(|| st.comp.comp(id).map(|c| format!("Comp: {}", c.name))).unwrap_or_else(|| "(removed group)".into()),
        MonitorSource::OneOutput(id) => st.comp.outputs.iter().find(|o| o.id == id).map_or("(removed output)".into(), |o| o.name.clone()),
    }
}

pub(crate) fn monitor(ui: &mut egui::Ui, st: &mut State, n: u8) {
    let mut cfg = st.monitors.get(&n).copied().unwrap_or_default();
    let canvas = (st.comp.width, st.comp.height);
    let shape = |(w, h): (u32, u32)| w as f32 / h.max(1) as f32;
    let aspect = match cfg.source {
        MonitorSource::OneOutput(id) => st.comp.outputs.iter().find(|o| o.id == id).map_or(st.aspect(), |o| {
            let (w, h) = o.size(canvas);
            w as f32 / h.max(1) as f32
        }),
        // (A comp, or a layer in one, with a size of its own.)
        MonitorSource::Layer(id) => st.comp.layer(id).map_or(st.aspect(), |l| shape(st.comp.layer_canvas(l))),
        MonitorSource::Group(id) => match (st.comp.comp(id), st.comp.layers.iter().find(|l| l.parent == Some(id))) {
            (Some(c), _) => shape(c.size(canvas)),
            (None, Some(l)) => shape(st.comp.layer_canvas(l)),
            _ => st.aspect(),
        },
        _ => st.aspect(),
    };
    crate::ui::toolbar(ui, |ui| {
        let current = monitor_source_name(st, n);
        crate::ui::dropdown(ui, ("monitor_src", n), 180.0).selected_text(current).show_ui(ui, |ui| {
            crate::ui::pick_value(ui, &mut cfg.source, MonitorSource::Output, "Output (what the projector sees)");
            crate::ui::pick_value(ui, &mut cfg.source, MonitorSource::Mix, "Mix (before mapping)");
            ui.separator();
            crate::ui::layer_items(ui, &st.comp.layers, &mut cfg.source, MonitorSource::Layer);
            if !st.comp.groups.is_empty() {
                ui.separator();
                for g in &st.comp.groups {
                    crate::ui::pick_value(ui, &mut cfg.source, MonitorSource::Group(g.id), format!("Group: {}", g.name));
                }
            }
            if st.comp.comps.len() > 1 {
                ui.separator();
                for c in &st.comp.comps {
                    crate::ui::pick_value(ui, &mut cfg.source, MonitorSource::Group(c.id), format!("Comp: {}", c.name));
                }
            }
            ui.separator();
            for o in &st.comp.outputs {
                crate::ui::pick_value(ui, &mut cfg.source, MonitorSource::OneOutput(o.id), format!("Output: {} (mapped)", o.name));
            }
        });
        toggle(ui, &mut cfg.grid, label(icon::GRID_FOUR, "Guides")).on_hover_text("Thirds and center guides");
        let rate = PREVIEW_RATES.iter().find(|r| r.0 == cfg.fps).map_or("Every frame", |r| r.1);
        crate::ui::dropdown(ui, ("monitor_fps", n), 90.0).selected_text(rate).show_ui(ui, |ui| {
            for (v, name) in PREVIEW_RATES {
                crate::ui::pick_value(ui, &mut cfg.fps, v, name);
            }
        })
        .response
        .on_hover_text("How often this preview draws a new picture (lower saves the graphics card)");
        toggle(ui, &mut cfg.xy, label(icon::CURSOR_CLICK, "XY")).on_hover_text(format!("Click or drag on the picture to set two modulators, \"Preview {n} X\" and \"Preview {n} Y\": any slider can follow them (right-click › Modulate)"));
        help(ui, &format!("Drag the tab anywhere, or right-click it {} Detach for its own window", icon::ARROW_RIGHT));
    });
    st.monitors.insert(n, cfg);
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 4.0, crate::theme::PICTURE_BG);
    let frame = fit_rect(rect.shrink(4.0), aspect);
    let tex = match cfg.source {
        MonitorSource::Output => st.texture,
        _ => {
            let ppp = ui.ctx().pixels_per_point();
            let w = ((frame.width() * ppp) as u32).clamp(64, st.comp.width);
            let h = ((w as f32 / aspect) as u32).clamp(16, 4096);
            let src = match cfg.source {
                MonitorSource::Layer(id) | MonitorSource::Group(id) | MonitorSource::OneOutput(id) => id,
                _ => MASTER_ID,
            };
            st.monitor_wants.push((n, src, w, h));
            // Capped: keep the last picture until the next one is due.
            let now = ui.input(|i| i.time);
            let last = st.monitor_drawn.get(&n).copied().unwrap_or(f64::MIN);
            if cfg.fps > 0.0 && now - last < 1.0 / cfg.fps as f64 && st.monitor_tex(n).is_some() {
                st.monitor_held.push(n);
            } else {
                st.monitor_drawn.insert(n, now);
            }
            st.monitor_tex(n)
        }
    };
    match tex {
        Some(t) => paint_texture(ui.painter(), t, frame),
        None => {
            ui.painter().text(frame.center(), egui::Align2::CENTER_CENTER, "no picture (layer off?)", egui::FontId::proportional(13.0), crate::theme::ON_PICTURE_WEAK);
        }
    }
    if cfg.grid {
        let p = ui.painter();
        let stroke = Stroke::new(1.0, crate::theme::over_picture(60));
        for k in 1..3 {
            let x = frame.left() + frame.width() * k as f32 / 3.0;
            let y = frame.top() + frame.height() * k as f32 / 3.0;
            p.line_segment([egui::pos2(x, frame.top()), egui::pos2(x, frame.bottom())], stroke);
            p.line_segment([egui::pos2(frame.left(), y), egui::pos2(frame.right(), y)], stroke);
        }
        p.circle_stroke(frame.center(), 6.0, Stroke::new(1.0, accent()));
    }
    if cfg.xy {
        let r = ui.interact(frame, egui::Id::new(("monitor_xy", n)), Sense::click_and_drag());
        if (r.dragged() || r.clicked())
            && let Some(p) = r.interact_pointer_pos()
        {
            let x = ((p.x - frame.left()) / frame.width()).clamp(0.0, 1.0);
            let y = (1.0 - (p.y - frame.top()) / frame.height()).clamp(0.0, 1.0);
            st.comp.set_hand(&format!("Preview {n} X"), x);
            st.comp.set_hand(&format!("Preview {n} Y"), y);
        }
        // Where the pointer last was: a crosshair from the two modulators.
        let get = |name: &str| st.comp.modulators.iter().find(|m| m.name == name).map(|m| m.value);
        if let (Some(x), Some(y)) = (get(&format!("Preview {n} X")), get(&format!("Preview {n} Y"))) {
            let at = egui::pos2(frame.left() + x * frame.width(), frame.bottom() - y * frame.height());
            let stroke = Stroke::new(1.0, accent());
            ui.painter().line_segment([egui::pos2(at.x, frame.top()), egui::pos2(at.x, frame.bottom())], stroke);
            ui.painter().line_segment([egui::pos2(frame.left(), at.y), egui::pos2(frame.right(), at.y)], stroke);
            ui.painter().circle_stroke(at, 6.0, Stroke::new(2.0, accent()));
        }
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
    }
    // A movie layer (XY off): drag across the picture to scrub; its position shows along the bottom.
    if let (MonitorSource::Layer(id), false) = (cfg.source, cfg.xy) {
        scrub_picture(ui, &st.core, n, id, frame);
    }
    ui.allocate_rect(rect, Sense::hover());
}

/// Drag or click across the picture of a movie layer: jumps there. Its position is drawn along the bottom.
fn scrub_picture(ui: &mut egui::Ui, core: &crate::app::render_core::Core, n: u8, id: u64, frame: egui::Rect) {
    // (Read on a line of its own: a lock taken inside an `if let` is held to the end of its block, and the jump
    // below takes it again: the whole app stood still, outputs too.)
    let at = core.lock().media.position(id);
    let Some((pos, dur)) = at.filter(|(_, d)| *d > 0.0) else { return };
    let r = ui.interact(frame, egui::Id::new(("monitor_scrub", n)), Sense::click_and_drag());
    if (r.dragged() || r.clicked())
        && let Some(p) = r.interact_pointer_pos()
    {
        core.lock().media.scrub(id, ((p.x - frame.left()) / frame.width()).clamp(0.0, 1.0) as f64 * dur);
    }
    let x = frame.left() + frame.width() * (pos / dur).clamp(0.0, 1.0) as f32;
    let bar = egui::Rect::from_min_max(egui::pos2(frame.left(), frame.bottom() - 3.0), egui::pos2(x, frame.bottom()));
    ui.painter().rect_filled(bar, 0.0, accent());
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    r.on_hover_text("Drag across the picture to scrub the movie");
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod scrub_tests {
    use super::*;

    /// The test clip (made on developers' computers, not in the repository: without it these tests have nothing to do).
    const CLIP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../media/test/h264.mp4");

    fn no_clip() -> bool {
        let missing = !std::path::Path::new(CLIP).exists();
        if missing {
            eprintln!("skipped: no {CLIP}");
        }
        missing
    }

    /// Runs `steps` (pointer place, button down) over a movie's preview picture on a thread of its own and says where
    /// the movie then is; None = it never came back.
    fn after(steps: &'static [(f32, bool)]) -> Option<(f64, f64)> {
        let (done, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let core = crate::app::render_core::Core::new(None);
            core.lock().media.with_movie(7, CLIP);
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 100.0));
            let mut was = false;
            let mut time = 0.0;
            // (A first frame without the mouse: egui knows the picture's place from the frame before.)
            for step in std::iter::once(None).chain(steps.iter().map(Some)) {
                let mut events = Vec::new();
                if let Some(&(x, down)) = step {
                    let pos = egui::pos2(x, 50.0);
                    events.push(egui::Event::PointerMoved(pos));
                    if down != was {
                        events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() });
                        was = down;
                    }
                }
                time += 0.05;
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
                ctx.run_ui(input, |ui| scrub_picture(ui, &core, 1, 7, screen)).textures_delta.clear();
            }
            let _ = done.send(core.lock().media.position(7));
        });
        answer.recv_timeout(std::time::Duration::from_secs(10)).ok()?
    }

    #[test]
    fn a_click_on_a_movies_preview_jumps_and_never_hangs() {
        if no_clip() {
            return;
        }
        let (at, long) = after(&[(150.0, false), (150.0, true), (150.0, false)]).expect("the click never came back");
        assert!((at / long - 0.75).abs() < 0.05, "{at} of {long}");
    }

    #[test]
    fn a_drag_let_go_outside_a_movies_preview_never_hangs() {
        if no_clip() {
            return;
        }
        let steps = &[(20.0, false), (20.0, true), (60.0, true), (100.0, true), (190.0, true), (260.0, true), (260.0, false), (260.0, false)];
        let (at, long) = after(steps).expect("the drag never came back");
        assert!(at / long > 0.9, "{at} of {long}");
    }
}

// Mixer: one vertical fader strip per layer, plus master.

