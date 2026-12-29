//! Bench `--quick win_<name>`: opens one window or question box for a picture of it (`--ui-shot`), with something
//! to show in it. Changes nothing outside this run. `PHOSPHOR_BENCH_ZOOM=1.5` = the interface scale.

use super::PhosphorApp;
use super::guard::Guarded;
use crate::update::{Release, Status};
use eframe::egui;

/// Every window's name, for a script that takes them all (`--quick win_list` prints them).
const WINDOWS: &[&str] = &[
    "quit", "quit_named", "new", "outputs", "remove", "rename", "unsaved", "safe_start", "move_app", "intel", "update", "update_urgent", "ready", "update_failed", "update_offline", "update_idle", "look", "bug", "privacy", "lock", "unlock", "save_layout", "export", "templates",
    "welcome", "hello", "account", "projects", "shortcuts", "panels", "link", "shadertoy", "ai", "scan", "ledscan", "light", "effects", "sources", "convert", "fileinfo", "modulator", "import_avc", "import_mad", "follow", "pack_saving", "pack_saved", "pack_failed", "pack_opening", "pack_sending", "pack_receiving", "pack_offer",
];

impl PhosphorApp {
    /// True when `name` was one of these.
    pub(crate) fn bench_window(&mut self, ctx: &egui::Context, name: &str) -> bool {
        let Some(name) = name.strip_prefix("win_") else { return false };
        if let Some(zoom) = std::env::var("PHOSPHOR_BENCH_ZOOM").ok().and_then(|z| z.parse().ok()) {
            ctx.set_zoom_factor(zoom);
        }
        let release = Release {
            new_look: false,
            version: "9.9.9".into(),
            notes: "- Clips start at once, also from a slow drive.\n- Two outputs on two screens stay in step.\n- The Media panel remembers how it was sorted.".into(),
            page: "https://phosphorvj.com".into(),
            zip: Some("https://phosphorvj.com".into()),
            size: None,
            urgent: name == "update_urgent",
        };
        let asked = |app: &mut Self, g: Guarded| {
            app.state.comp.add_layer();
            app.bench_question(ctx, g);
        };
        let up = &mut self.state.updater;
        match name {
            "list" => println!("WINDOWS {}", WINDOWS.join(" ")),
            "quit" => asked(self, Guarded::Quit),
            "quit_named" => {
                self.state.project_path = Some("/Shows/Friday Night at the Warehouse.phosphor".into());
                asked(self, Guarded::Quit);
            }
            "new" => asked(self, Guarded::NewProject),
            "outputs" => asked(self, Guarded::OutputsOff),
            "remove" => crate::ui::ask_confirm(ctx, "bench_remove", "Delete page \"Drums\"?", "The page and all its widgets are deleted.", "Delete page"),
            "rename" => crate::ui::ask_rename(ctx, "bench_rename", "Layout 1"),
            "unsaved" => self.unsaved_at_start = Some("/Shows/Friday Night.phosphor".into()),
            #[cfg(target_os = "macos")]
            "move_app" => self.runs_from.bench_ask(super::runs_from::Ask::Move("/Volumes/Phosphor/Phosphor.app".into())),
            #[cfg(target_os = "macos")]
            "intel" => self.runs_from.bench_ask(super::runs_from::Ask::Intel),
            "safe_start" => {
                self.safe_start = Some(crate::recovery::safe_start::SafeStart { name: "Friday Night".into(), copy: "/Shows/Recovered/Friday Night 2026-12-22 16-14-48.phosphor".into() });
            }
            "update" | "update_urgent" => (up.window, up.status) = (true, Status::Available(release)),
            "ready" => (up.window, up.status) = (true, Status::Ready("/Applications/Phosphor.app".into())),
            "update_failed" => (up.window, up.status) = (true, Status::InstallFailed(release, "The Applications folder can't be written to.".into())),
            "update_offline" => (up.window, up.status) = (true, Status::Failed("Couldn't reach the update server.".into())),
            "update_idle" => up.window = true,
            "look" => (up.look_window, up.other, up.status) = (true, Some(release), Status::UpToDate),
            "bug" => self.state.bug.open = true,
            // (With PHOSPHOR_PRIVACY_NOTICE=1; `shadertoy`, `scan` and `ledscan` with `--tab` on the panel they belong to.)
            "privacy" => self.state.bug.notice_seen = false,
            "lock" => self.lock.window = true,
            "unlock" => {
                self.lock_now("secret".into());
                self.lock.window = true;
            }
            "save_layout" => self.layout_draft = Some(("My stage".into(), false)),
            "export" => self.state.export.open = true,
            "templates" => self.state.templates_open = true,
            "welcome" => self.welcome_open = true,
            "hello" => (self.state.account_hello, self.state.account.checked) = (true, true),
            "account" => self.state.account_window = true,
            "projects" => self.state.projects.open = true,
            "shortcuts" => self.keys_window.open = true,
            "panels" => self.state.panel_browser = true,
            "link" => self.state.link_import.open = true,
            "shadertoy" => crate::explorer::open_shadertoy(&mut self.state),
            "ai" => self.state.ai_shader.open = true,
            "scan" => {
                self.state.comp.ensure_outputs();
                if let Some(o) = self.state.comp.outputs.first() {
                    crate::panels::scanner::open_scan_window(ctx, o.id);
                }
            }
            "ledscan" => crate::panels::led_scan::open_led_scan_window(ctx),
            "light" => crate::panels::light_library::open_light_window(ctx),
            "effects" | "sources" => {
                let layer = self.state.comp.add_layer().id;
                self.state.fx_browser = Some(crate::explorer::FxBrowser::new(layer, name == "sources", None));
            }
            // (A real file to read: PHOSPHOR_BENCH_FILE.)
            "convert" | "fileinfo" => {
                let file = std::env::var("PHOSPHOR_BENCH_FILE").unwrap_or_default();
                if name == "convert" {
                    self.state.convert.open_for(&file, &crate::media::clip_name(&file));
                } else {
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new(crate::panels::FILE_INFO_REQUEST), file));
                }
            }
            "modulator" => {
                self.state.comp.add_modulators(vec![phosphor_engine::Modulator { name: "Slow wave".into(), ..Default::default() }]);
                if let Some(id) = self.state.comp.modulators.last().map(|m| m.id) {
                    crate::panels::open_modulator_window(&mut self.state, id);
                }
            }
            "import_avc" => {
                let deck = |name: &str, clips: usize| crate::import::resolume::AvcDeck {
                    name: name.into(),
                    columns: clips,
                    clips: (0..clips).map(|column| crate::import::resolume::AvcClip { layer: 0, column, name: format!("Clip {column}"), path: Some(format!("/footage/{column}.mov")), generator: None }).collect(),
                };
                let file = crate::import::resolume::AvcFile {
                    name: "Friday Night".into(),
                    width: 1920,
                    height: 1080,
                    bpm: Some(128.0),
                    layers: vec!["Backgrounds".into(), "Logos".into()],
                    decks: vec![deck("Warmup", 12), deck("Peak", 24), deck("Closing", 8)],
                    looks: Vec::new(),
                    master: Vec::new(),
                };
                self.state.avc_import = Some(super::import::AvcImport { file, chosen: vec![true, true, false], vdmx: false, screens: None, with_screens: false });
            }
            "import_mad" => {
                let visual = |id, kind: &str, name: &str| crate::import::madmapper::MadVisual { id, kind: kind.into(), url: format!("/footage/{name}"), name: name.into() };
                let surface = |visual| crate::import::madmapper::MadSurface {
                    kind: crate::import::madmapper::MadKind::Quad,
                    name: "Screen".into(),
                    visible: true,
                    opacity: 1.0,
                    points: Vec::new(),
                    uvs: Vec::new(),
                    visual,
                    parent: None,
                    flip: 0,
                    feather: 0.0,
                    inverted: false,
                    lines: Vec::new(),
                };
                self.state.mad_import = Some(crate::import::madmapper::MadFile {
                    name: "Theater".into(),
                    outputs: vec![crate::import::madmapper::MadOutput { name: "Projector".into(), centre: [0.0; 2], size: [3.2, 1.8], pixels: Some((1920, 1080)) }],
                    surfaces: vec![surface(1), surface(2), surface(3)],
                    visuals: vec![visual(1, "Movie", "loop.mov"), visual(2, "Image", "logo.png"), visual(3, "Live", "Camera")],
                    cues: 4,
                    mappings: 2,
                });
            }
            #[cfg(not(target_arch = "wasm32"))]
            "follow" => crate::panels::media_sources::bench_follow_problem(ctx),
            _ if name.starts_with("pack_") => crate::panels::bench_pack(&mut self.state, name),
            _ => println!("WINDOW_ERROR no window called {name}"),
        }
        true
    }
}
