//! "From a link…" (Media panel): the video or GIF in a post on X, Instagram, TikTok… into Phosphor
//! (`crate::web_media`): downloaded into the media bin, or played live from the link.

use crate::web_media::{BROWSERS, Job, Status};

use super::*;

/// The window's state (in `State::link_import`).
#[derive(Default)]
pub struct LinkImport {
    pub open: bool,
    url: String,
    /// Use this browser's sign-in (`BROWSERS`), for Instagram and private posts.
    browser: Option<usize>,
    /// Put what comes in on the selected layer too.
    onto_layer: bool,
    job: Option<Job>,
    /// The layer it's for: the one selected when it started, not whatever is by the time it's done.
    target: Option<u64>,
    /// The last job was "play from the link".
    live: bool,
}

impl LinkImport {
    /// Bench `--quick link` (PHOSPHOR_LINK_URL): downloads that link onto the top layer, like the window does.
    pub fn bench_download(&mut self, url: &str) {
        self.url = url.to_string();
        self.onto_layer = true;
        self.job = Some(if std::env::var_os("PHOSPHOR_LINK_LIVE").is_some() { Job::stream(url, None) } else { Job::download(url, None) });
    }

    /// What the last job did (bench LINK line).
    pub fn status(&self) -> Option<&Status> {
        self.job.as_ref().map(|j| &j.status)
    }
}

/// The layer "the selected layer" means: none with MASTER, a group or nothing selected (it gets a new one).
fn target(selected: Option<u64>, layers: &[phosphor_engine::LayerState]) -> Option<u64> {
    selected.filter(|id| layers.iter().any(|l| l.id == *id))
}

/// The window, while open; also finishes a job that's running (call every frame).
pub(crate) fn link_window(ctx: &egui::Context, st: &mut State) {
    let now = ctx.input(|i| i.time);
    // A finished job: files into the media bin (and onto the layer), or the live link onto the layer.
    if let Some(job) = st.link_import.job.as_mut()
        && job.poll()
    {
        let status = job.status.clone();
        let wanted = match &status {
            Status::Downloaded(files) => st.link_import.onto_layer && !files.is_empty(),
            Status::Playable { .. } => true,
            _ => false,
        };
        let target = wanted.then(|| target(st.link_import.target, &st.comp.layers).unwrap_or_else(|| st.add_layer()));
        match status {
            Status::Downloaded(files) => {
                for f in &files {
                    let name = std::path::Path::new(f).file_name().map_or_else(|| f.clone(), |n| n.to_string_lossy().to_string());
                    st.comp.add_media(&name, f);
                }
                if st.link_import.onto_layer
                    && let (Some(layer), Some(f)) = (target, files.first())
                {
                    let name = std::path::Path::new(f).file_stem().map_or_else(|| f.clone(), |n| n.to_string_lossy().to_string());
                    st.launch_source(layer, crate::media::spec_for_path(f), Vec::new(), name, now);
                }
                st.notice = Some(format!("Downloaded {} video{} into the media bin", files.len(), if files.len() == 1 { "" } else { "s" }));
            }
            Status::Playable { url, name } => {
                // A movie read straight from the site (FFmpeg opens web addresses): it loops like any clip.
                if let Some(layer) = target {
                    let spec = SourceSpec::Movie { name: format!("{name} (from the link)"), path: Some(url) };
                    st.launch_source(layer, spec, Vec::new(), name, now);
                }
            }
            _ => {}
        }
    }
    let selected = target(st.selected, &st.comp.layers);
    let li = &mut st.link_import;
    if !li.open {
        return;
    }
    let mut open = true;
    let have_tool = !crate::web_media::YTDLP.missing(ctx);
    crate::ui::dialog(ctx, label(icon::LINK, "From a link")).open(&mut open).default_width(460.0).help("Paste the link to a post on X, Instagram, TikTok, Vimeo… Its video or GIF comes into Phosphor. Only use clips you have the right to show.").show(ctx, |ui| {
        crate::ui::text_field(ui, &mut li.url, "https://x.com/…/status/…", None);
        crate::ui::toolbar(ui, |ui| {
            let current = li.browser.map_or("No sign-in".to_string(), |i| format!("Sign-in from {}", BROWSERS[i]));
            crate::ui::dropdown(ui, "link_browser", 170.0).selected_text(current).show_ui(ui, |ui| {
                crate::ui::pick_value(ui, &mut li.browser, None, "No sign-in");
                for (i, b) in BROWSERS.iter().enumerate() {
                    crate::ui::pick_value(ui, &mut li.browser, Some(i), format!("Sign-in from {b}"));
                }
            })
            .response
            .on_hover_text("Instagram and private posts need you signed in: yt-dlp then uses that browser's sign-in (only for this link)");
            toggle(ui, &mut li.onto_layer, "Onto the selected layer");
        });
        let busy = li.job.as_ref().is_some_and(|j| matches!(j.status, Status::Working(_)));
        let ready = have_tool && !busy && li.url.trim().starts_with("http");
        if busy {
            ui.spinner();
        }
        match li.job.as_ref().map(|j| &j.status) {
            Some(Status::Working(s)) => hint(ui, s.as_str()),
            Some(Status::Downloaded(f)) => ui.colored_label(accent(), format!("{} Downloaded: {}", icon::CHECK, f.iter().filter_map(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().to_string()).collect::<Vec<_>>().join(", "))),
            Some(Status::Playable { name, .. }) => ui.colored_label(accent(), format!("{} Playing {name} from the link", icon::CHECK)),
            Some(Status::Failed(e)) => ui.colored_label(crate::theme::warn_words(), e.as_str()),
            None => ui.label(""),
        };
        if !have_tool {
            ytdlp_help(ui);
        }
        if let Some(d) = crate::web_media::downloads_dir()
            && crate::ui::small_command(ui, label(icon::FOLDER_OPEN, "Downloads folder")).clicked()
        {
            let _ = std::fs::create_dir_all(&d);
            crate::os::open(&d);
        }
        let words = crate::ui::Answers { main: Some("Download"), other: Some("Play from the link"), other_tip: Some("Plays it live on the selected layer without saving it (the site's link stops working after a while)"), main_off: !ready, tip: Some("Into Phosphor's downloads folder and the media bin: a clip that loops and works offline"), ..Default::default() };
        let answer = crate::ui::answers(ui, &words).filter(|_| ready);
        let browser = li.browser.map(|i| BROWSERS[i]);
        if answer == Some(crate::ui::Answer::Main) {
            li.target = selected;
            li.job = Some(Job::download(&li.url, browser));
            li.live = false;
        } else if answer == Some(crate::ui::Answer::Other) {
            li.target = selected;
            li.job = Some(Job::stream(&li.url, browser));
            li.live = true;
        }
    });
    if !open {
        li.open = false;
    }
}

/// yt-dlp isn't there: what it takes, the download, and the folder it goes in (made when it isn't there yet).
pub(crate) fn ytdlp_help(ui: &mut egui::Ui) {
    use crate::web_media::{YTDLP_FILE, YTDLP_PAGE, get_ytdlp, tools_dir};
    ui.colored_label(crate::theme::warn_words(), get_ytdlp());
    if YTDLP_FILE.is_empty() {
        return;
    }
    crate::ui::toolbar(ui, |ui| {
        if crate::ui::small_command(ui, label(icon::DOWNLOAD_SIMPLE, "Get yt-dlp")).on_hover_text(YTDLP_PAGE).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(YTDLP_PAGE));
        }
        if let Some(d) = tools_dir()
            && crate::ui::small_command(ui, label(icon::FOLDER_OPEN, "Open its folder")).on_hover_text(d.display().to_string()).clicked()
        {
            let _ = std::fs::create_dir_all(&d);
            crate::os::open(&d);
        }
    });
}

#[cfg(test)]
mod keep_tests {
    use super::*;
    #[test]
    fn a_link_goes_to_a_layer_never_to_a_group_or_master() {
        let mut c = phosphor_engine::Composition::default();
        let a = c.add_layer().id;
        let g = c.create_group(&[a]).unwrap();
        assert_eq!(target(Some(a), &c.layers), Some(a));
        assert_eq!(target(Some(g), &c.layers), None);
        assert_eq!(target(Some(phosphor_engine::MASTER_ID), &c.layers), None);
        assert_eq!(target(None, &c.layers), None);
    }
}
