//! Bench `--quick win_<name>`: opens one window or question box for a picture of it (`--ui-shot`), with something
//! to show in it. Changes nothing outside this run. `PHOSPHOR_BENCH_ZOOM=1.5` = the interface scale.

use super::PhosphorApp;
use super::guard::Guarded;
use crate::update::{Release, Status};
use eframe::egui;

/// Every window's name, for a script that takes them all (`--quick win_list` prints them).
const WINDOWS: &[&str] = &[
    "quit", "quit_named", "new", "outputs", "remove", "rename", "unsaved", "update", "ready", "update_failed", "update_offline", "update_idle", "bug", "privacy", "lock", "unlock", "save_layout", "export", "templates",
    "welcome", "hello", "account", "projects", "shortcuts", "panels", "link", "shadertoy", "ai", "scan", "ledscan", "light", "effects", "sources",
];

impl PhosphorApp {
    /// True when `name` was one of these.
    pub(crate) fn bench_window(&mut self, ctx: &egui::Context, name: &str) -> bool {
        let Some(name) = name.strip_prefix("win_") else { return false };
        if let Some(zoom) = std::env::var("PHOSPHOR_BENCH_ZOOM").ok().and_then(|z| z.parse().ok()) {
            ctx.set_zoom_factor(zoom);
        }
        let release = Release {
            version: "9.9.9".into(),
            notes: "- Clips start at once, also from a slow drive.\n- Two outputs on two screens stay in step.\n- The Media panel remembers how it was sorted.".into(),
            page: "https://phosphorfx.com".into(),
            zip: Some("https://phosphorfx.com".into()),
            size: None,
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
            "update" => (up.window, up.status) = (true, Status::Available(release)),
            "ready" => (up.window, up.status) = (true, Status::Ready("/Applications/Phosphor.app".into())),
            "update_failed" => (up.window, up.status) = (true, Status::InstallFailed(release, "The Applications folder can't be written to.".into())),
            "update_offline" => (up.window, up.status) = (true, Status::Failed("Couldn't reach the update server.".into())),
            "update_idle" => up.window = true,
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
            _ => println!("WINDOW_ERROR no window called {name}"),
        }
        true
    }
}
