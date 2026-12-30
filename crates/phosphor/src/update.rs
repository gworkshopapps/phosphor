//! In-app updates: checks GitHub releases (as soon as Phosphor opens, then every hour, and on request). With
//! "Install updates by themselves" (on by default) a newer version downloads and swaps itself in place in the
//! background, then the Update window offers to relaunch; otherwise the new version opens next time. Only the real
//! app (an .app bundle, not a bench run) installs by itself. `PHOSPHOR_UPDATE_URL` points the check elsewhere (tests use a local server).

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use eframe::egui;
use egui_phosphor::regular as icon;

// The repository moved from github.com/fillinthe to github.com/gworkshopapps on 2026-12-10. Copies released before
// that still ask the old addresses, which GitHub redirects for as long as nobody makes a new repository under the
// old name (`a_moved_repository_still_answers` below runs the same calls against a moved repository).
// (All of them, not only the latest: the old and the new look are released side by side, `crate::look`.)
pub const RELEASES_API: &str = "https://api.github.com/repos/gworkshopapps/phosphor/releases?per_page=100";
pub const RELEASES_PAGE: &str = "https://github.com/gworkshopapps/phosphor/releases";
/// Redirects to the newest release's page; no API rate limit (the fallback check reads the tag from where it lands).
pub const LATEST_PAGE: &str = "https://github.com/gworkshopapps/phosphor/releases/latest";
/// This build's download name (what `scripts/release-github.sh` uploads): Intel Macs have their own build; Linux has
/// an ARM package (Raspberry Pi) and one for Intel / AMD PCs. A system with no download of its own ("") is pointed to the release page.
pub const ASSET_NAME: &str = if cfg!(windows) {
    "Phosphor-windows.zip"
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    "Phosphor-mac-intel.zip"
} else if cfg!(target_os = "macos") {
    "Phosphor-mac.zip"
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    "Phosphor-linux-arm64.tar.gz"
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    "Phosphor-linux-x86_64.tar.gz"
} else {
    ""
};

/// The .deb of this build (Linux: Debian, Ubuntu, Raspberry Pi OS), "" elsewhere.
const DEB_NAME: &str = if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    "Phosphor-linux-arm64.deb"
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    "Phosphor-linux-x86_64.deb"
} else {
    ""
};

/// Phosphor was installed from the .deb (scripts/linux/package-deb.sh): the system owns its folder, so the next .deb
/// updates it, not files copied over it.
#[cfg(target_os = "linux")]
fn in_deb() -> bool {
    std::env::current_exe().is_ok_and(|e| e.starts_with("/opt/phosphor")) && std::path::Path::new("/var/lib/dpkg/info/phosphor-vj.list").exists()
}

#[cfg(not(target_os = "linux"))]
fn in_deb() -> bool {
    false
}

/// The download this copy updates itself with.
fn asset() -> &'static str {
    if in_deb() { DEB_NAME } else { ASSET_NAME }
}

/// This build's download of a given version.
pub fn zip_url(version: &str) -> String {
    format!("https://github.com/gworkshopapps/phosphor/releases/download/v{version}/{}", asset())
}

/// "…/releases/tag/v0.2.42" → "0.2.42".
fn version_from_url(url: &str) -> Option<String> {
    let tag = url.split("/releases/tag/").nth(1)?.split(['?', '#', '/']).next()?;
    let v = tag.trim_start_matches(['v', 'V']);
    (!parse_version(v).is_empty()).then(|| v.to_string())
}
const CHECK_EVERY: f64 = 60.0 * 60.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    /// This build's download (`ASSET_NAME`), if the release has one.
    pub zip: Option<String>,
    /// Its size in bytes, when GitHub says (for "12 of 40 MB" while it downloads).
    pub size: Option<u64>,
    /// This copy has a fault that can lose work, hurt or let somebody in, and this release fixes it (`is_urgent`).
    pub urgent: bool,
    /// It has the new look (`look::in_notes`).
    pub new_look: bool,
}

/// What a check found: the newest release with this program's look, and the newest with the other one.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Found {
    ours: Option<Release>,
    other: Option<Release>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release),
    /// The new app is in place at this path; relaunch to use it.
    Ready(PathBuf),
    /// Downloaded but not installed (not running from an .app): where it landed.
    Downloaded(PathBuf),
    /// The check failed (network, GitHub busy): tried again at the next daily check.
    Failed(String),
    /// A newer version exists but installing it here failed: the window sends the user to download it themselves.
    InstallFailed(Release, String),
}

pub struct Updater {
    pub status: Status,
    pub window: bool,
    /// The window popped out into its own OS window.
    pub detached: bool,
    /// Version the user chose to skip.
    pub skipped: String,
    next_check: f64,
    check_rx: Option<Receiver<Result<Found, String>>>,
    install_rx: Option<Receiver<Result<(PathBuf, bool), String>>>,
    progress: Arc<Mutex<String>>,
    /// Bench: install as soon as an update shows up, print `UPDATE_READY`, never relaunch.
    pub test: bool,
    /// Download and install new versions by themselves (setting; on by default).
    pub auto: bool,
    /// A show is on (an output window is open): nothing installs by itself and no window pops up over the controls
    /// until it's over (review 2026-11-15: an update could arrive a minute into a set). Set each frame by the app.
    pub in_show: bool,
    /// Something else carries the show out of here (a stream, a recording, Syphon / Spout / NDI being watched): the
    /// window doesn't open by itself then either. Set each frame by the app.
    pub on_air: bool,
    /// The update found is urgent (`Release::urgent`; kept past `Status::Ready`, which has no release).
    urgent: bool,
    /// The update window is owed once the show is over.
    window_later: bool,
    /// It has opened by itself once since Phosphor started: never again until the next start.
    popped: bool,
    /// The first check after opening hasn't answered yet / it found the update now waiting to install. That one
    /// installs even with outputs open: outputs that come back by themselves when Phosphor opens (after a crash, or
    /// the way it was left) would otherwise hold every update off for good (report 2026-11-22: an Intel Mac stuck on
    /// 0.5.12 through a dozen restarts whose fix was three versions old). Hourly checks after that wait for the show.
    first_check: bool,
    at_launch: bool,
    /// The newest release with the other look, once a check found one.
    pub other: Option<Release>,
    /// Asked about the other look and stays with this one (setting): never asked again, only offered.
    pub keeps_look: bool,
    /// Used the old look before this one: the way back is shown. (New people never had it.)
    pub knew_old: bool,
    /// The question about the other look is open.
    pub look_window: bool,
    /// It has opened by itself since Phosphor started.
    look_asked: bool,
    /// The other look is being put in, or is in place and opens at the next start.
    changing: bool,
    /// `in_show` for the install thread: a download that began before the show waits here before it swaps the app.
    show: Arc<std::sync::atomic::AtomicBool>,
}

impl Default for Updater {
    fn default() -> Self {
        Self { status: Status::Idle, window: false, detached: false, skipped: String::new(), next_check: 2.0, check_rx: None, install_rx: None, progress: Default::default(), test: false, auto: true, in_show: false, on_air: false, urgent: false, window_later: false, popped: false, first_check: true, at_launch: false, other: None, keeps_look: false, knew_old: false, look_window: false, look_asked: false, changing: false, show: Default::default() }
    }
}

impl Updater {
    /// The saved settings: the version skipped, whether updates install by themselves, and whether this look was chosen.
    pub fn with_settings(skipped: String, auto: bool, keeps_look: bool) -> Self {
        Self { skipped, auto, keeps_look, ..Default::default() }
    }

    /// Installs updates by itself here: the setting is on, it isn't a bench, and Phosphor runs from an app bundle that
    /// isn't a test build (Mac) or from the folder its installer made (Windows: the uninstaller sits beside it; a
    /// folder you unzipped or a build folder still asks first). Windows asked for a click before (owner, 2026-11-14).
    fn installs_by_itself(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.auto && std::env::var("PHOSPHOR_NO_UPDATE_CHECK").is_err() && !cfg!(target_os = "linux") && self.can_install_here();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Runs from where updates go in by themselves: an app bundle that isn't a test build, or an installer's folder.
    fn can_install_here(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return current_bundle().is_some_and(|b| test_build(&b).is_none()) || installed_by_setup() || cfg!(target_os = "linux");
        #[cfg(target_arch = "wasm32")]
        false
    }
}

/// "v0.2.1" → [0, 2, 1]
fn parse_version(v: &str) -> Vec<u32> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse::<u32>().ok()).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (a, b) = (parse_version(candidate), parse_version(current));
    !a.is_empty() && a > b
}

/// 0.5.98 and 0.5.120, but not 0.6.0: surely the same look.
fn same_line(a: &str, b: &str) -> bool {
    let (a, b) = (parse_version(a), parse_version(b));
    a.len() > 1 && b.len() > 1 && a[..2] == b[..2]
}

/// Release notes without their `<!-- … -->` marks: the page doesn't show those, so the update window doesn't either.
fn words_only(notes: &str) -> String {
    let mut out = String::new();
    let mut rest = notes;
    while let Some(at) = rest.find("<!--") {
        out.push_str(&rest[..at]);
        rest = rest[at..].find("-->").map_or("", |end| &rest[at + end + 3..]);
    }
    out + rest
}

/// Is a copy of version `mine` one the newest release's text calls faulty? Its line `<!-- urgent-since: 0.5.78 -->`
/// (`scripts/release-notes.sh`): every version older than that number has a fault that can lose work, hurt or let
/// somebody in. No such line, or one that isn't a plain version number: not urgent.
fn is_urgent(notes: &str, mine: &str) -> bool {
    let numbers = |v: &str| {
        let parts: Vec<u32> = v.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        <[u32; 3]>::try_from(parts).ok()
    };
    let since = notes.split("<!--").skip(1).find_map(|mark| mark.split_once("-->")?.0.trim().strip_prefix("urgent-since:"));
    matches!((since.and_then(|v| numbers(v.trim())), numbers(mine)), (Some(since), Some(mine)) if mine < since)
}

/// The releases as GitHub lists them (or a single one: a test server's `latest.json`): the newest of each look.
fn parse_releases(text: &str) -> Result<Found, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let list = if let serde_json::Value::Array(all) = v { all } else { vec![v] };
    let public = |r: &&serde_json::Value| ["draft", "prerelease"].iter().all(|k| r.get(*k).and_then(|x| x.as_bool()) != Some(true));
    let mut all: Vec<Release> = list.iter().filter(public).filter_map(read_release).collect();
    // (By number, not by date: a fix for the old look can come out after a release of the new one.)
    all.sort_by_key(|r| std::cmp::Reverse(parse_version(&r.version)));
    let ours = all.iter().find(|r| r.new_look == crate::look::NEW).cloned();
    // (Going back: only to one that knows about the two looks.)
    let other = all.into_iter().find(|r| r.new_look != crate::look::NEW && r.zip.is_some() && (r.new_look || !is_newer(crate::look::BACK_TO, &r.version)));
    Ok(Found { ours, other })
}

fn read_release(v: &serde_json::Value) -> Option<Release> {
    let Some(tag) = v.get("tag_name").and_then(|t| t.as_str()) else {
        return None; // no releases yet
    };
    let asset = v.get("assets").and_then(|a| a.as_array()).and_then(|a| {
        // Exactly this build's download (an Intel Mac never gets the Apple Silicon zip, or the other way round).
        a.iter().find(|x| !asset().is_empty() && x.get("name").and_then(|n| n.as_str()) == Some(asset()))
    });
    let zip = asset.and_then(|x| x.get("browser_download_url").and_then(|u| u.as_str()).map(str::to_string));
    let size = asset.and_then(|x| x.get("size").and_then(|s| s.as_u64()));
    let body = v.get("body").and_then(|b| b.as_str()).unwrap_or("");
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        notes: words_only(body),
        urgent: is_urgent(body, env!("CARGO_PKG_VERSION")),
        page: v.get("html_url").and_then(|b| b.as_str()).unwrap_or(RELEASES_PAGE).to_string(),
        zip,
        size,
        new_look: crate::look::in_notes(body),
    })
}

impl Updater {
    /// Asks GitHub for the newest release (off the UI thread).
    pub fn check(&mut self, ctx: &egui::Context) {
        if matches!(self.status, Status::Checking | Status::Downloading(_)) {
            return;
        }
        self.status = Status::Checking;
        // PHOSPHOR_UPDATE_TEST_FALLBACK: the API "fails" (unreachable), so the release-page fallback runs (tests).
        let url = if std::env::var("PHOSPHOR_UPDATE_TEST_FALLBACK").is_ok() {
            "https://127.0.0.1:1/".to_string()
        } else {
            std::env::var("PHOSPHOR_UPDATE_URL").unwrap_or_else(|_| RELEASES_API.into())
        };
        let (tx, rx) = channel();
        self.check_rx = Some(rx);
        let ctx = ctx.clone();
        let mut req = ehttp::Request::get(url);
        req.headers = ehttp::Headers::new(&[("User-Agent", "Phosphor"), ("Accept", "application/vnd.github+json")]);
        let custom = std::env::var("PHOSPHOR_UPDATE_URL").is_ok();
        ehttp::fetch(req, move |res| {
            let out = match res {
                Ok(r) if r.ok => parse_releases(r.text().unwrap_or("")),
                Ok(r) if r.status == 404 => Ok(Found::default()),
                Ok(r) => Err(format!("Couldn't check for updates (HTTP {}). Try again later.", r.status)),
                Err(_) => Err("Couldn't reach the update server. Check the internet connection and try again.".into()),
            };
            // GitHub's API limits how often one address may ask; the release page itself doesn't. On a failed API
            // check, follow /releases/latest and read the version from where it lands.
            if out.is_err() && !custom {
                let mut req = ehttp::Request::get(LATEST_PAGE);
                req.headers = ehttp::Headers::new(&[("User-Agent", "Phosphor")]);
                let tx2 = tx.clone();
                let ctx2 = ctx.clone();
                ehttp::fetch(req, move |res| {
                    let fallback = match res {
                        Ok(r) if r.ok => match version_from_url(&r.url) {
                            // (The page's address doesn't say which look it is: taken only when it's plainly ours.)
                            Some(v) if same_line(&v, env!("CARGO_PKG_VERSION")) => {
                                Ok(Found { ours: Some(Release { zip: Some(zip_url(&v)), page: r.url.clone(), notes: String::new(), version: v, size: None, urgent: false, new_look: crate::look::NEW }), other: None })
                            }
                            _ => out,
                        },
                        _ => out,
                    };
                    let _ = tx2.send(fallback);
                    ctx2.request_repaint();
                });
                return;
            }
            let _ = tx.send(out);
            ctx.request_repaint();
        });
    }

    /// May a new version install by itself now? Not during a show, except the one found as Phosphor opened.
    fn may_install(in_show: bool, at_launch: bool) -> bool {
        !in_show || at_launch
    }

    /// The window opens by itself only for an urgent update, once per start, and never over a show: it waits until the
    /// outputs are closed and nothing is on the air. Any other update waits behind the top bar's button (owner,
    /// 2026-12-22: "Popup is fine if it is urgent but also have the chip that shows it is available").
    fn pop_window(&mut self) {
        self.window_later = self.urgent && !self.popped;
    }

    /// The window is waiting to open by itself.
    pub fn window_owed(&self) -> bool {
        self.window_later
    }

    /// Opens the window that's owed, when nothing is showing.
    fn pop_when_free(&mut self) {
        if self.window_later && !self.in_show && !self.on_air {
            (self.window, self.window_later, self.popped) = (true, false, true);
        }
    }

    /// Call every frame: the daily check, and results coming back from the threads.
    pub fn tick(&mut self, ctx: &egui::Context, now: f64) {
        self.show.store(self.in_show, std::sync::atomic::Ordering::Relaxed);
        if now >= self.next_check && !cfg!(target_arch = "wasm32") {
            self.next_check = now + CHECK_EVERY;
            if std::env::var("PHOSPHOR_NO_UPDATE_CHECK").is_err() && self.looks_again() {
                self.check(ctx);
            }
        }
        if let Some(rx) = &self.check_rx
            && let Ok(res) = rx.try_recv()
        {
            self.check_rx = None;
            if self.test {
                match &res {
                    Ok(Found { ours: Some(r), other }) => println!("UPDATE_CHECK latest {} (this is {}) zip {:?}, other look {:?}", r.version, env!("CARGO_PKG_VERSION"), r.zip, other.as_ref().map(|o| &o.version)),
                    Ok(_) => println!("UPDATE_CHECK no releases"),
                    Err(e) => println!("UPDATE_CHECK failed: {e}"),
                }
            }
            if let Ok(found) = &res {
                self.other.clone_from(&found.other);
            }
            self.status = match res.map(|f| f.ours) {
                Ok(Some(r)) if is_newer(&r.version, env!("CARGO_PKG_VERSION")) => Status::Available(r),
                Ok(_) => Status::UpToDate,
                Err(e) => Status::Failed(e),
            };
            self.at_launch = std::mem::take(&mut self.first_check) && matches!(self.status, Status::Available(_));
            self.urgent = matches!(&self.status, Status::Available(r) if r.urgent);
            // (Installing by itself: the window comes once it's in place, and asks for the relaunch.)
            if let Status::Available(r) = &self.status
                && r.version != self.skipped
                && !self.installs_by_itself()
            {
                self.pop_window();
            }
            // In the session log, so a report says whether an update was found and what became of it.
            match &self.status {
                Status::Available(r) => log::info!("update: {} is out{}{}", r.version, if r.urgent { " (urgent)" } else { "" }, if self.in_show && !self.at_launch { " (waits for the outputs to close)" } else { "" }),
                Status::Failed(e) => log::info!("update: check failed: {e}"),
                _ => {}
            }
        }
        // A new version installs by itself, but never during a show: it waits here until the outputs are closed.
        if let Status::Available(r) = &self.status
            && self.install_rx.is_none()
            && !self.look_window
            && !self.asks_about_look()
            && (self.test || (self.installs_by_itself() && r.version != self.skipped && Self::may_install(self.in_show, self.at_launch)))
        {
            self.install();
        }
        if let Some(rx) = &self.install_rx
            && let Ok(res) = rx.try_recv()
        {
            self.install_rx = None;
            let release = match &self.status {
                Status::Downloading(r) => Some(r.clone()),
                _ => None,
            };
            match &res {
                Ok((_, true)) => log::info!("update: installed (opens next time)"),
                Ok((_, false)) => log::info!("update: downloaded"),
                Err(e) => log::info!("update: not installed: {e}"),
            }
            self.status = match (res, release) {
                // Installed: say so (the window offers to relaunch; otherwise it opens next time).
                (Ok((path, true)), _) => {
                    if !self.test {
                        self.pop_window();
                    }
                    Status::Ready(path)
                }
                (Ok((path, false)), _) => Status::Downloaded(path),
                // Keep the release: the top bar still offers it and the window links its download.
                (Err(e), Some(r)) => {
                    self.pop_window();
                    Status::InstallFailed(r, e)
                }
                (Err(e), None) => Status::Failed(e),
            };
            if self.test {
                match &self.status {
                    Status::Ready(p) | Status::Downloaded(p) => println!("UPDATE_READY {}", p.display()),
                    Status::Failed(e) => println!("UPDATE_FAILED {e}"),
                    Status::InstallFailed(r, e) => println!("UPDATE_INSTALL_FAILED {} ({e}); download offered: {}", r.version, r.zip.clone().unwrap_or_else(|| r.page.clone())),
                    _ => {}
                }
            }
            ctx.request_repaint();
        }
        self.pop_when_free();
        // Tests: PHOSPHOR_TEST_LOOK=switch presses "Switch" / "Go back" by itself and quits once the other look is in.
        #[cfg(not(target_arch = "wasm32"))]
        if std::env::var("PHOSPHOR_TEST_LOOK").is_ok_and(|v| v == "switch") {
            if self.left_for_other_look() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if !self.look_asked && self.may_change_look() {
                self.change_look();
            }
            return;
        }
        if self.asks_about_look() && !self.in_show && !self.on_air {
            (self.look_window, self.look_asked) = (true, true);
        }
    }

    /// The question about the new look is waiting for its moment: someone with the old look who hasn't answered yet,
    /// once per start, before anything else is put in. (Not in a test build or a copy that isn't installed.)
    pub fn asks_about_look(&self) -> bool {
        !crate::look::NEW
            && !self.keeps_look
            && !self.look_asked
            // (No new look published, or not yet with a file for this computer: nothing to ask about.)
            && self.other.as_ref().is_some_and(|r| r.zip.is_some())
            && self.install_rx.is_none()
            && matches!(self.status, Status::UpToDate | Status::Available(_))
            && (std::env::var_os("PHOSPHOR_TEST_LOOK").is_some() || self.can_install_here())
    }

    /// The other look can be put in now.
    pub fn may_change_look(&self) -> bool {
        self.other.as_ref().is_some_and(|r| r.zip.is_some()) && !matches!(self.status, Status::Checking | Status::Downloading(_) | Status::Ready(_))
    }

    /// Puts the other look in place of this one; it opens with the relaunch the Update window then offers.
    pub fn change_look(&mut self) {
        let Some(r) = self.other.clone().filter(|_| self.may_change_look()) else { return };
        log::info!("update: changing to the {} look, {}", if r.new_look { "new" } else { "old" }, r.version);
        (self.look_window, self.look_asked, self.window) = (false, true, true);
        (self.changing, self.keeps_look) = (true, false);
        self.status = Status::Available(r);
        self.install();
    }

    /// The other look is in place: what this one leaves in the settings is for it.
    pub fn left_for_other_look(&self) -> bool {
        self.changing && matches!(self.status, Status::Ready(_))
    }

    /// Time to look for a newer version: not while one is offered or on its way, but one you skipped doesn't hide the next.
    fn looks_again(&self) -> bool {
        match &self.status {
            Status::Idle | Status::UpToDate | Status::Failed(_) => true,
            Status::Available(r) => r.version == self.skipped,
            _ => false,
        }
    }

    /// The update is worth a button in the top bar (not skipped, not dismissed as up to date).
    pub fn pending(&self) -> Option<&Release> {
        match &self.status {
            Status::Available(r) | Status::Downloading(r) | Status::InstallFailed(r, _) if r.version != self.skipped => Some(r),
            _ => None,
        }
    }

    /// Downloads and installs in the background.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn install(&mut self) {
        let Status::Available(r) = self.status.clone() else { return };
        let Some(zip) = r.zip.clone() else {
            self.status = Status::Failed("This release has no download for this computer; get it from the releases page.".into());
            return;
        };
        // (Only while "Share problem reports and anonymous counts" is on.)
        if !self.test && std::env::var("PHOSPHOR_NO_UPDATE_CHECK").is_err() && crate::crash_report::sharing() {
            count_update(&r.version);
        }
        let (version, size) = (r.version.clone(), r.size);
        self.status = Status::Downloading(r);
        let (tx, rx) = channel();
        self.install_rx = Some(rx);
        let progress = self.progress.clone();
        // (The bench's update test has nothing to wait for.)
        // (…nor has the one found as Phosphor opened: it goes in with the outputs open.)
        let show = if self.test || std::mem::take(&mut self.at_launch) { Default::default() } else { self.show.clone() };
        *progress.lock().unwrap() = "Downloading…".into();
        std::thread::Builder::new()
            .name("phosphor-update".into())
            .spawn(move || {
                let _ = tx.send(download_and_install(&zip, &version, size, &progress, &show));
            })
            .ok();
    }

    #[cfg(target_arch = "wasm32")]
    pub fn install(&mut self) {}
}

/// Where an update starting is counted (GWorkshop's download numbers: "downloads N, of which updates M"; GitHub
/// can't tell an update from a new user fetching the same file).
const UPDATE_COUNT_URL: &str = "https://gcarve.app/api/app/update-click";

/// What the count is told: the app and the two versions, nothing about the person (no account, no id).
fn update_count_body(from: &str, to: &str) -> String {
    serde_json::json!({ "app": "phosphor", "from": from, "to": to }).to_string()
}

/// One anonymous request when an update starts downloading (the button or by itself): fire and forget on its own
/// thread with a short timeout; the update never waits for it or fails because of it.
#[cfg(not(target_arch = "wasm32"))]
fn count_update(to: &str) {
    let body = update_count_body(env!("CARGO_PKG_VERSION"), to);
    let _ = std::thread::Builder::new().name("phosphor-update-count".into()).spawn(move || {
        let _ = ureq::post(UPDATE_COUNT_URL).timeout(std::time::Duration::from_secs(5)).set("Content-Type", "application/json").send_string(&body);
    });
}

impl Updater {

    /// Bench (`--quick updateready`): the window as it is once a new version is in place, for pictures.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn show_ready(&mut self) {
        self.status = Status::Ready(PathBuf::from("/Applications/Phosphor.app"));
        self.window = true;
    }

    pub fn progress(&self) -> String {
        self.progress.lock().unwrap().clone()
    }

    /// Top bar: a button only while an update is waiting.
    /// `small`: no room for its words, the icon alone (they're in its hover text).
    pub fn top_bar_button(&mut self, ui: &mut egui::Ui, small: bool) {
        let text = match &self.status {
            Status::Ready(_) => Some(format!("{} Relaunch to update", icon::ARROW_CLOCKWISE)),
            Status::Downloaded(_) => Some(format!("{} Update", icon::ARROW_CIRCLE_UP)),
            _ => self.pending().map(|r| format!("{} Update {}", icon::ARROW_CIRCLE_UP, r.version)),
        };
        let text = match &self.status {
            Status::InstallFailed(r, _) if r.version != self.skipped => Some(format!("{} Download {}", icon::DOWNLOAD_SIMPLE, r.version)),
            _ => text,
        };
        // (Neutral while there's only news, not the accent: green means on / playing / go. Installed and waiting
        // for a relaunch IS a go, and was hard to tell from the news; owner 2026-11-30.)
        let fill = if matches!(self.status, Status::Ready(_)) { crate::theme::accent() } else { crate::theme::ON_PICTURE };
        let text = text.map(|t| if small { t.chars().take(1).collect() } else { t });
        if let Some(text) = text
            && ui
                .add(crate::ui::callout(text, fill))
                .on_hover_text(if matches!(self.status, Status::Ready(_)) { "The new Phosphor is installed: click to relaunch into it" } else { "A new Phosphor is out: click to see what's new and install it" })
                .clicked()
        {
            self.window = true;
        }
    }
}

/// The current app bundle, when running from one (…/Phosphor.app/Contents/MacOS/phosphor).
/// Windows: Phosphor runs from the folder its installer made (the uninstaller is beside Phosphor.exe).
fn installed_by_setup() -> bool {
    cfg!(windows) && std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("unins000.exe").exists())).unwrap_or(false)
}

pub(crate) fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension().is_some_and(|e| e == "app") && bundle.join("Contents/Info.plist").exists()).then(|| bundle.to_path_buf())
}

/// The branch a test build was made from (scripts/bundle-mac.sh marks builds that aren't from main): updates
/// wait for a click there, so a public release doesn't replace work that isn't released yet.
fn test_build(bundle: &std::path::Path) -> Option<String> {
    test_build_in(&std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?)
}

fn test_build_in(plist: &str) -> Option<String> {
    let rest = &plist[plist.find("<key>PhosphorTestBuild</key>")? + "<key>PhosphorTestBuild</key>".len()..];
    let value = rest.trim_start().strip_prefix("<string>")?;
    Some(value[..value.find("</string>")?].to_string())
}

/// What the folders updates are unpacked in are called.
const UNPACK: &str = "unpack-";

/// A new folder in `parent` that only this user can look into, with a name nobody can guess. (It was
/// /tmp/phosphor-update-<process id>: on a Linux computer several people use, somebody else could make it first and
/// swap the files in it before they were installed.)
#[cfg(not(target_arch = "wasm32"))]
fn private_folder(parent: &std::path::Path) -> Result<PathBuf, String> {
    use std::hash::{BuildHasher as _, Hasher as _};
    let any = std::collections::hash_map::RandomState::new().build_hasher().finish();
    let dir = parent.join(format!("{UNPACK}{:x}{any:016x}", std::process::id()));
    #[allow(unused_mut)]
    let mut make = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    // (`create` fails when it's there already: never somebody else's.)
    make.create(&dir).map_err(|e| format!("Couldn't make a folder to unpack in: {e}"))?;
    Ok(dir)
}

/// curl → unzip → swap the bundle. Returns (path, installed?).
#[cfg(not(target_arch = "wasm32"))]
fn download_and_install(zip_url: &str, version: &str, size: Option<u64>, progress: &Arc<Mutex<String>>, show: &std::sync::atomic::AtomicBool) -> Result<(PathBuf, bool), String> {
    // Downloaded into the cache folder, kept until it's installed: quitting Phosphor halfway (a slow connection took
    // two minutes for 40 MB, report 2026-12-05) resumes there next time instead of starting again.
    let cache = crate::cache_store::folder("update").filter(|d| std::fs::create_dir_all(d).is_ok());
    let work = private_folder(cache.as_deref().unwrap_or(&std::env::temp_dir()))?;
    let keep = cache.unwrap_or_else(|| work.clone());
    let zip = keep.join(format!("{version}-{}", if asset().is_empty() { "Phosphor.zip" } else { asset() }));
    // Other versions' leftovers go.
    for e in std::fs::read_dir(&keep).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(UNPACK) {
            // (Left by an update that was cut short; another Phosphor's own is newer than a day.)
            if e.path() != work && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a.as_secs() > 86_400)) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        } else if !name.starts_with(&format!("{version}-")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let have = std::fs::metadata(&zip).map(|m| m.len()).ok();
    if !(have.is_some() && size.is_none_or(|s| have == Some(s))) {
        fetch(zip_url, &zip, size, progress)?;
    }
    let zip = &zip;
    if in_deb() {
        wait_for_the_show(progress, show);
        let done = install_deb(zip, version, progress);
        let _ = std::fs::remove_dir_all(&work);
        if done.is_ok() {
            let _ = std::fs::remove_file(zip);
        }
        return done;
    }
    *progress.lock().unwrap() = "Unpacking…".into();
    let unpacked = work.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
    // ditto on the Mac (keeps the bundle's attributes); Windows' tar reads zips; Linux's package is a .tar.gz.
    let out = if cfg!(target_os = "macos") {
        crate::os::command("ditto").args(["-x", "-k"]).arg(&zip).arg(&unpacked).output()
    } else if cfg!(windows) {
        crate::os::command("tar").arg("-xf").arg(&zip).arg("-C").arg(&unpacked).output()
    } else {
        crate::os::command("tar").arg("-xzf").arg(&zip).arg("-C").arg(&unpacked).output()
    }
    .map_err(|e| format!("unpack: {e}"))?;
    if !out.status.success() {
        // A damaged download isn't kept for next time.
        let _ = std::fs::remove_file(zip);
        return Err(format!("Unpack failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    wait_for_the_show(progress, show);
    *progress.lock().unwrap() = "Installing…".into();
    let installed = if cfg!(target_os = "macos") {
        install_mac(&unpacked)?
    } else {
        install_folder(&unpacked, &std::env::current_exe().map_err(|e| e.to_string())?)?
    };
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_file(zip);
    Ok(installed)
}

/// A show that began while the update was downloading: the app is not swapped under it. It waits for the outputs to close.
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_the_show(progress: &Arc<Mutex<String>>, show: &std::sync::atomic::AtomicBool) {
    use std::sync::atomic::Ordering::Relaxed;
    if show.load(Relaxed) {
        *progress.lock().unwrap() = "Waiting for the show to end…".into();
        while show.load(Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

/// Linux: the next .deb over this one, by the system's own installer. `pkexec` asks for the password in the desktop's
/// own window; Phosphor never sees it. What runs as root is our own small script, put there by the .deb: it installs
/// the file only if it's the one published for that version (scripts/linux/install-update).
#[cfg(not(target_arch = "wasm32"))]
fn install_deb(deb: &std::path::Path, version: &str, progress: &Arc<Mutex<String>>) -> Result<(PathBuf, bool), String> {
    // (Read first: once the file is replaced, Linux calls the running one "… (deleted)", and nothing would reopen.)
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    *progress.lock().unwrap() = "Installing (the system asks for your password)…".into();
    let out = crate::os::command("pkexec").arg("/opt/phosphor/install-update").arg(deb).arg(version.trim_start_matches('v')).output().map_err(|e| format!("Couldn't start the system's installer: {e}"))?;
    match out.status.code() {
        Some(0) => Ok((exe, true)),
        // pkexec's own answers: the question was closed, or nobody here may answer it.
        Some(126 | 127) => Err("The password question was closed: nothing was installed".into()),
        _ => Err(format!("Install failed: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// Downloads `url` to `to` with curl (it ships with macOS and with Windows 10 and later), going on from a part
/// downloaded before, and says how far it is ("Downloading… 12 of 40 MB"). Secure addresses only, redirects included
/// (a test server set by PHOSPHOR_UPDATE_URL may be plain http); `--`: the address is never read as an option.
#[cfg(not(target_arch = "wasm32"))]
fn fetch(url: &str, to: &std::path::Path, size: Option<u64>, progress: &Arc<Mutex<String>>) -> Result<(), String> {
    let protocols = if std::env::var("PHOSPHOR_UPDATE_URL").is_ok() { "=http,https" } else { "=https" };
    crate::download::to_file(protocols, url, to, size, &|got| *progress.lock().unwrap() = download_words(got, size))
}

/// Does something to a file, waiting up to 20 seconds for another program to let go of it. On Windows an antivirus
/// reads every new file for a moment: a fast download was "being used by another process" when it was renamed, and
/// the whole update gave up. (On an install thread: nothing on screen waits.)
pub(crate) fn when_free<T>(mut act: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        match act() {
            // 32 / 33 = in use or locked by another program; 5 = refused, which is also what a file being scanned says.
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) && std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(250)),
            done => return done,
        }
    }
}

/// "Downloading… 12 of 40 MB" (or "12 MB" when the size isn't known).
fn download_words(got: u64, size: Option<u64>) -> String {
    let mb = |b: u64| (b as f64 / 1_000_000.0).round() as u64;
    match size {
        Some(s) if s > 0 => format!("Downloading… {} of {} MB", mb(got), mb(s)),
        _ if got > 0 => format!("Downloading… {} MB", mb(got)),
        _ => "Downloading…".into(),
    }
}

/// Mac: swap the .app bundle we run from (or hand back the unpacked app when we don't run from one).
fn install_mac(unpacked: &std::path::Path) -> Result<(PathBuf, bool), String> {
    let new_app = find_app(unpacked).ok_or("The download has no Phosphor.app in it")?;
    if !new_app.join("Contents/MacOS/phosphor").exists() {
        return Err("The downloaded app is incomplete".into());
    }
    let Some(running) = current_bundle() else {
        return Ok((new_app, false));
    };
    same_signer(&running, &new_app)?;
    // Phosphor opened straight from the disk image or from Downloads runs from a read-only copy macOS makes ("App
    // Translocation"): it can't be replaced there, and before, every such update failed with "Couldn't replace …"
    // (problem reports from 0.5.20 to 0.5.33 stuck on old versions, 2026-12-08). Those copies, and any we can't
    // replace in place, get the new version in Applications instead; the relaunch opens it from there.
    let mut tried = None;
    if !runs_from_a_copy(&running) {
        match replace_app(&running, &new_app) {
            Ok(()) => return Ok((running, true)),
            Err(e) => tried = Some(e),
        }
    }
    for dest in applications_folders() {
        if dest.exists() && same_signer(&dest, &new_app).is_err() {
            continue;
        }
        if replace_app(&dest, &new_app).is_ok() {
            log::info!("update: installed in {} ({})", dest.parent().map_or(String::new(), |d| d.display().to_string()), tried.as_deref().unwrap_or("Phosphor ran from a read-only copy"));
            return Ok((dest, true));
        }
    }
    Err(tried.unwrap_or_else(|| "Couldn't install in Applications: drag Phosphor from the download into Applications".into()))
}

/// Running from where macOS put it to keep a downloaded app apart (App Translocation), or from a disk image.
fn runs_from_a_copy(bundle: &std::path::Path) -> bool {
    let path = bundle.to_string_lossy();
    path.contains("/AppTranslocation/") || (path.starts_with("/Volumes/") && !writable_folder(bundle.parent()))
}

fn writable_folder(dir: Option<&std::path::Path>) -> bool {
    dir.is_some_and(|d| {
        let probe = d.join(format!(".phosphor-write-test-{}", std::process::id()));
        let ok = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    })
}

/// Where an app goes when it can't stay where it ran: Applications, else the user's own Applications.
fn applications_folders() -> Vec<PathBuf> {
    // (Tests: a folder of their own.)
    if let Some(dir) = std::env::var_os("PHOSPHOR_TEST_APPLICATIONS") {
        return vec![PathBuf::from(dir).join("Phosphor.app")];
    }
    let mut out = vec![PathBuf::from("/Applications/Phosphor.app")];
    if let Some(home) = std::env::var_os("HOME") {
        out.push(PathBuf::from(home).join("Applications/Phosphor.app"));
    }
    out
}

/// Copies the Phosphor that runs (from its disk image or another drive) to Applications: where it is now. One there that
/// is as new or newer stays and is the answer.
#[cfg(target_os = "macos")]
pub(crate) fn move_to_applications() -> Result<PathBuf, String> {
    let running = current_bundle().ok_or("not an app bundle")?;
    let mut tried = None;
    for dest in applications_folders() {
        if dest.exists() {
            if let Err(e) = same_signer(&running, &dest) {
                tried = Some(e);
                continue;
            }
            if !bundle_version(&dest).is_some_and(|there| is_newer(env!("CARGO_PKG_VERSION"), &there)) {
                return Ok(dest);
            }
        }
        match replace_app(&dest, &running) {
            Ok(()) => return Ok(dest),
            Err(e) => tried = Some(e),
        }
    }
    Err(tried.unwrap_or_default())
}

#[cfg(target_os = "macos")]
fn bundle_version(app: &std::path::Path) -> Option<String> {
    let out = crate::os::command("/usr/bin/plutil").args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"]).arg(app.join("Contents/Info.plist")).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Put `new_app` at `dest` (an existing app there moves aside first and comes back if the copy fails).
fn replace_app(dest: &std::path::Path, new_app: &std::path::Path) -> Result<(), String> {
    if let Some(dir) = dest.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let old = dest.with_extension("old.app");
    let _ = std::fs::remove_dir_all(&old);
    let had = dest.exists();
    if had {
        std::fs::rename(dest, &old).map_err(|e| format!("Couldn't replace {}: {e}", dest.display()))?;
    }
    let copied = crate::os::command("ditto").arg(new_app).arg(dest).output().map_err(|e| e.to_string())?;
    if !copied.status.success() {
        let _ = std::fs::remove_dir_all(dest);
        if had {
            let _ = std::fs::rename(&old, dest);
        }
        return Err(format!("Install failed: {}", String::from_utf8_lossy(&copied.stderr).trim()));
    }
    let _ = crate::os::command("xattr").args(["-dr", "com.apple.quarantine"]).arg(dest).output();
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Mac: the download must be signed, unbroken, and from the same developer team as the app that's running, or it is
/// not installed (the quarantine mark is taken off below, so nothing else would check it). An app with no team
/// (a build made on this Mac without a certificate) has nothing to compare and installs as before.
fn same_signer(running: &std::path::Path, new_app: &std::path::Path) -> Result<(), String> {
    let Some(ours) = signing_team(running) else { return Ok(()) };
    let checked = crate::os::command("codesign").args(["--verify", "--deep", "--strict"]).arg(new_app).output().map_err(|e| format!("codesign: {e}"))?;
    if !checked.status.success() {
        return Err("The download's signature is broken: not installed".into());
    }
    match signing_team(new_app) {
        Some(theirs) if theirs == ours => Ok(()),
        _ => Err("The download isn't signed by Phosphor's developer: not installed".into()),
    }
}

/// The developer team an app is signed by (None: unsigned, or signed without a certificate).
fn signing_team(app: &std::path::Path) -> Option<String> {
    let out = crate::os::command("codesign").args(["-dv"]).arg(app).output().ok()?;
    team_in(&String::from_utf8_lossy(&out.stderr))
}

fn team_in(codesign_words: &str) -> Option<String> {
    let team = codesign_words.lines().find_map(|l| l.strip_prefix("TeamIdentifier="))?.trim();
    (!team.is_empty() && team != "not set").then(|| team.to_string())
}

/// Windows and Linux (folder installs): copy the new files over the folder Phosphor.exe / phosphor runs from. Files
/// in use (the exe, FFmpeg's DLLs) can't be overwritten but can be renamed, so each goes to "<name>.old" first; the
/// next update clears those. (Linux: a running program and its libraries keep the files they opened, so swapping
/// them under it is safe; the new ones are used from the relaunch.)
fn install_folder(unpacked: &std::path::Path, exe: &std::path::Path) -> Result<(PathBuf, bool), String> {
    let exe_name = if cfg!(windows) { "Phosphor.exe" } else { "phosphor" };
    let src = find_file(unpacked, exe_name).and_then(|p| p.parent().map(|d| d.to_path_buf())).ok_or("The download has no Phosphor.exe in it")?;
    let exe = exe.to_path_buf();
    let dest = exe.parent().ok_or("Can't tell where Phosphor is installed")?.to_path_buf();
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let undo = |moved: &[(PathBuf, PathBuf)]| {
        for (target, old) in moved.iter().rev() {
            let _ = std::fs::remove_file(target);
            let _ = std::fs::rename(old, target);
        }
    };
    for entry in std::fs::read_dir(&src).map_err(|e| e.to_string())?.flatten() {
        let from = entry.path();
        if !from.is_file() {
            continue;
        }
        let name = entry.file_name();
        let target = if name.to_string_lossy().eq_ignore_ascii_case(exe_name) { exe.clone() } else { dest.join(&name) };
        if target.exists() {
            let old = PathBuf::from(format!("{}.old", target.display()));
            let _ = std::fs::remove_file(&old);
            if let Err(e) = when_free(|| std::fs::rename(&target, &old)) {
                undo(&moved);
                return Err(format!("Couldn't replace {}: {e}", target.display()));
            }
            moved.push((target.clone(), old));
        }
        if let Err(e) = when_free(|| std::fs::copy(&from, &target)) {
            undo(&moved);
            return Err(format!("Install failed at {}: {e}", target.display()));
        }
    }
    // The folders beside it (the ISF shaders, LUTs and transitions Phosphor ships): before, only the files at the
    // top were copied, so an update never brought new or fixed shaders. Nothing holds these open, so each file is
    // copied beside its target and renamed over it (whole or not at all). A file that can't be replaced keeps the
    // old copy: the update itself still counts.
    for entry in std::fs::read_dir(&src).map_err(|e| e.to_string())?.flatten() {
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &dest.join(entry.file_name()));
        }
    }
    Ok((exe, true))
}

/// Copies a folder over another, file by file (new files added, changed ones replaced, nothing removed). Links stay
/// links (Linux's lib folder: libavcodec.so.62 → libavcodec.so.62.1.100), not a second copy of the library.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    let _ = std::fs::create_dir_all(to);
    for entry in entries.flatten() {
        let (src, target) = (entry.path(), to.join(entry.file_name()));
        #[cfg(unix)]
        if entry.file_type().is_ok_and(|t| t.is_symlink())
            && let Ok(points_to) = std::fs::read_link(&src)
        {
            let part = PathBuf::from(format!("{}.part", target.display()));
            let _ = std::fs::remove_file(&part);
            if let Err(e) = std::os::unix::fs::symlink(&points_to, &part).and_then(|_| std::fs::rename(&part, &target)) {
                let _ = std::fs::remove_file(&part);
                log::warn!("update: couldn't replace {}: {e}", target.display());
            }
            continue;
        }
        if src.is_dir() {
            copy_tree(&src, &target);
            continue;
        }
        let part = PathBuf::from(format!("{}.part", target.display()));
        if let Err(e) = std::fs::copy(&src, &part).and_then(|_| std::fs::rename(&part, &target)) {
            let _ = std::fs::remove_file(&part);
            log::warn!("update: couldn't replace {}: {e}", target.display());
        }
    }
}

fn find_file(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_file() && p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)) {
            return Some(p);
        }
        if p.is_dir()
            && let Some(found) = find_file(&p, name)
        {
            return Some(found);
        }
    }
    None
}

fn find_app(dir: &std::path::Path) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e == "app") {
            return Some(p);
        }
        if p.is_dir()
            && let Some(found) = find_app(&p)
        {
            return Some(found);
        }
    }
    None
}

/// The app to open once this one has quit (`relaunch`).
#[cfg(not(target_arch = "wasm32"))]
static OPEN_AFTER: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Quits, and opens the (new) app when that's done (`open_after_quit`). Quitting may ask first (unsaved changes, an
/// output on screen) and may take long (a recording being finished): opened on a timer, the new one started beside
/// the old, or on a Mac only brought the old one forward and nothing opened afterwards.
#[cfg(not(target_arch = "wasm32"))]
pub fn relaunch(ctx: &egui::Context, app: &std::path::Path) {
    *OPEN_AFTER.lock().unwrap() = Some(app.to_path_buf());
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
}

/// The question before quitting was answered with no: quitting later is an ordinary quit.
#[cfg(not(target_arch = "wasm32"))]
pub fn stay_open() {
    *OPEN_AFTER.lock().unwrap() = None;
}

/// Is another Phosphor to be opened once this one has quit?
#[cfg(target_os = "macos")]
pub(crate) fn reopens() -> bool {
    OPEN_AFTER.lock().unwrap().is_some()
}

/// The last thing a quitting Phosphor does.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_after_quit() {
    if let Some(app) = OPEN_AFTER.lock().unwrap().take() {
        open_later(&app);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open_later(app: &std::path::Path) {
    let path = app.to_string_lossy().to_string();
    if cfg!(windows) {
        let _ = start_later(&path).spawn();
    } else if cfg!(target_os = "macos") {
        let _ = crate::os::command("sh").arg("-c").arg(format!("sleep 1.5; open \"{path}\"")).spawn();
    } else {
        // Linux: through the folder's Phosphor.sh (it points the program at its own FFmpeg libraries). The path goes
        // in as an argument, never into the command's words.
        let start = linux_launcher(app);
        let _ = crate::os::command("sh").args(["-c", "sleep 1.5; exec \"$0\" >/dev/null 2>&1"]).arg(&start).spawn();
    }
}

/// Windows: opens `path` a moment from now, whatever happens to this program.
#[cfg(not(target_arch = "wasm32"))]
fn start_later(path: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = crate::os::command("cmd");
    // ping is cmd's portable "wait a moment". The line goes to cmd as it is written here: passed as an ordinary
    // argument its quotes became \", and Windows said it couldn't find "\\" instead of opening the new Phosphor.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::raw_arg(&mut cmd, format!("/D /S /C \"ping -n 3 127.0.0.1 >nul & start \"\" \"{path}\"\""));
    let _ = path;
    cmd
}

/// Linux: what starts the installed Phosphor: the Phosphor.sh beside the program when the package has one.
#[cfg(not(target_arch = "wasm32"))]
fn linux_launcher(exe: &std::path::Path) -> PathBuf {
    exe.parent().map(|d| d.join("Phosphor.sh")).filter(|s| s.is_file()).unwrap_or_else(|| exe.to_path_buf())
}

/// Installing by hand, on this system (when installing by itself failed).
const MANUAL_STEPS: &[&str] = if cfg!(windows) {
    &["1. Download Phosphor (button below).", "2. Quit this Phosphor, then run the installer (or unzip it over the old Phosphor folder).", "3. Open Phosphor."]
} else if cfg!(target_os = "macos") {
    &[
        "1. Download Phosphor (button below) and open the zip in Downloads.",
        "2. Quit this Phosphor, drag the new Phosphor into Applications and choose Replace.",
        "3. Open it. If macOS warns, go to System Settings > Privacy & Security and click Open Anyway.",
    ]
} else {
    &["1. Download Phosphor (button below).", "2. Quit this Phosphor. A .deb: open it with your software installer. A .tar.gz: unpack it over the old Phosphor folder (tar -xzf).", "3. Open Phosphor (Phosphor.sh in the folder, or the menu entry)."]
};

/// The Update window (Help › Check for Updates, or the top bar button).
/// Why this one opened by itself.
fn urgent_line(ui: &mut egui::Ui, urgent: bool) {
    if urgent {
        ui.colored_label(crate::theme::warn_words(), "Please install this one soon: your version has a serious fault that it fixes.");
    }
}

/// The other look, for whoever wants to change over after all.
fn other_look_row(ui: &mut egui::Ui, up: &mut Updater) {
    if !up.may_change_look() || (crate::look::NEW && !up.knew_old) {
        return;
    }
    crate::ui::toolbar(ui, |ui| {
        ui.label(if crate::look::NEW { "The look from before is still there." } else { "Phosphor also comes with a new look." });
        if ui.link(if crate::look::NEW { "Go back to the old look…" } else { "Switch to the new look…" }).clicked() {
            (up.look_window, up.window) = (true, false);
        }
    });
}

pub fn update_window(ctx: &egui::Context, up: &mut Updater) {
    let (mut open, mut detached) = (up.window, up.detached);
    let placed = crate::ui::Placed { centred: true, decide: matches!(up.status, Status::Available(_) | Status::Ready(_) | Status::Downloaded(_) | Status::InstallFailed(..)) };
    crate::ui::tool_window_placed(ctx, &format!("{} Update Phosphor", icon::ARROW_CIRCLE_UP), &mut open, &mut detached, 560.0, placed, |ui| {
        ui.label(format!("You have Phosphor {}.", env!("CARGO_PKG_VERSION")));
        crate::ui::toggle(ui, &mut up.auto, "Install updates by themselves").on_hover_text("Phosphor checks when it opens and every hour; a new version downloads and installs in the background, and opens when you relaunch");
        #[cfg(not(target_arch = "wasm32"))]
        if current_bundle().and_then(|b| test_build(&b)).is_some() {
            crate::ui::hint(ui, "A test build: updates wait for you to install them.");
        }
        match up.status.clone() {
            Status::Idle => {
                if crate::ui::answers(ui, &crate::ui::Answers { main: Some("Check now"), ..Default::default() }).is_some() {
                    up.check(ctx);
                }
            }
            Status::Checking => {
                crate::ui::toolbar(ui, |ui| {
                    ui.spinner();
                    ui.label("Checking…");
                });
            }
            Status::UpToDate => {
                ui.colored_label(crate::theme::accent(), "You're up to date.");
                other_look_row(ui, up);
                if crate::ui::answers(ui, &crate::ui::Answers { other: Some("Check again"), ..Default::default() }).is_some() {
                    up.check(ctx);
                }
            }
            Status::Available(r) => {
                ui.colored_label(crate::theme::accent(), format!("Phosphor {} is out.", r.version));
                urgent_line(ui, r.urgent);
                if !r.notes.trim().is_empty() {
                    crate::ui::column_scroll(ui).max_height(220.0).show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(r.notes.trim()).small()).wrap());
                    });
                }
                if r.zip.is_none() {
                    crate::ui::hint(ui, "This release has no download for this computer: see its page.");
                }
                let here = r.zip.is_some() && cfg!(not(target_arch = "wasm32"));
                let words = crate::ui::Answers { main: Some(if here { "Download and install" } else { "Release page" }), other: here.then_some("Release page"), cancel: Some("Skip this version"), note: Some("Your projects, layouts and settings stay as they are."), ..Default::default() };
                match crate::ui::answers(ui, &words) {
                    #[cfg(not(target_arch = "wasm32"))]
                    Some(crate::ui::Answer::Main) if here => up.install(),
                    Some(crate::ui::Answer::Cancel) => {
                        if !up.changing {
                            up.skipped = r.version.clone();
                        }
                        up.window = false;
                    }
                    Some(_) => ctx.open_url(egui::OpenUrl::new_tab(r.page.clone())),
                    None => {}
                }
            }
            Status::Downloading(r) => {
                crate::ui::toolbar(ui, |ui| {
                    ui.spinner();
                    ui.label(format!("{} Phosphor {}", up.progress(), r.version));
                });
            }
            Status::Ready(path) => {
                // Ready is the one moment this window asks for something: said as a badge and one big button.
                crate::ui::toolbar(ui, |ui| {
                    crate::ui::state_badge(ui, format!("{} READY", icon::CHECK_CIRCLE), crate::theme::accent());
                    ui.label(egui::RichText::new(if !up.changing { "The new Phosphor is installed." } else if crate::look::NEW { "The old look is back." } else { "The new look is installed." }).strong());
                });
                urgent_line(ui, up.urgent);
                crate::ui::hint(ui, "Or keep playing; the new version opens next time.");
                let words = crate::ui::Answers { main: Some("Relaunch now"), cancel: Some("Later"), tip: Some("Closes Phosphor and opens the new version (the show stops for a few seconds)"), ..Default::default() };
                match crate::ui::answers(ui, &words) {
                    #[cfg(not(target_arch = "wasm32"))]
                    Some(crate::ui::Answer::Main) => relaunch(ctx, &path),
                    Some(_) => up.window = false,
                    None => {}
                }
                #[cfg(target_arch = "wasm32")]
                let _ = path;
            }
            Status::Downloaded(path) => {
                ui.label("Downloaded. Phosphor isn't running from an app bundle, so drag the new app to Applications yourself.");
                #[cfg(not(target_arch = "wasm32"))]
                if crate::ui::answers(ui, &crate::ui::Answers { main: Some(crate::os::SHOW_IN), ..Default::default() }).is_some() {
                    crate::os::reveal(&path);
                }
                #[cfg(target_arch = "wasm32")]
                let _ = path;
            }
            Status::InstallFailed(r, e) => {
                ui.colored_label(crate::theme::accent(), format!("Phosphor {} is out, but it couldn't install itself here.", r.version));
                urgent_line(ui, r.urgent);
                crate::ui::hint(ui, e);
                ui.add_space(4.0);
                ui.label("Download it and install it by hand, it takes a minute:");
                for step in MANUAL_STEPS {
                    ui.label(*step);
                }
                let get = format!("Download Phosphor {}", r.version);
                let words = crate::ui::Answers { main: Some(&get), other: Some("Release page"), cancel: Some("Try again"), note: Some("Your projects, layouts and settings stay as they are."), ..Default::default() };
                match crate::ui::answers(ui, &words) {
                    Some(crate::ui::Answer::Main) => ctx.open_url(egui::OpenUrl::new_tab(r.zip.clone().unwrap_or_else(|| r.page.clone()))),
                    Some(crate::ui::Answer::Other) => ctx.open_url(egui::OpenUrl::new_tab(r.page.clone())),
                    Some(_) => {
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            up.status = Status::Available(r.clone());
                            up.install();
                        }
                    }
                    None => {}
                }
            }
            Status::Failed(e) => {
                ui.colored_label(crate::theme::warn_words(), e);
                match crate::ui::answers(ui, &crate::ui::Answers { main: Some("Try again"), other: Some("Release page"), ..Default::default() }) {
                    Some(crate::ui::Answer::Main) => up.check(ctx),
                    Some(_) => ctx.open_url(egui::OpenUrl::new_tab(RELEASES_PAGE)),
                    None => {}
                }
            }
        }
    });
    // (Also shut from inside: Skip this version, Later.)
    up.window &= open;
    up.detached = detached;
}

#[cfg(test)]
mod tests {

    /// An app opened from Downloads or a disk image runs from a read-only copy: the update goes to Applications.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_macos_made_is_never_replaced_in_place() {
        use std::path::Path;
        assert!(super::runs_from_a_copy(Path::new("/private/var/folders/qq/x/T/AppTranslocation/4F50/d/Phosphor.app")));
        assert!(!super::runs_from_a_copy(Path::new("/Applications/Phosphor.app")));
        assert!(super::runs_from_a_copy(Path::new("/Volumes/NoSuchDiskImage-phosphor-test/Phosphor.app")));
        // replace_app puts the new app where there was none, and over an old one.
        let dir = std::env::temp_dir().join(format!("phosphor-replace-{}", std::process::id()));
        let (new_app, dest) = (dir.join("new/Phosphor.app"), dir.join("Apps/Phosphor.app"));
        std::fs::create_dir_all(new_app.join("Contents")).unwrap();
        std::fs::write(new_app.join("Contents/v"), "2").unwrap();
        super::replace_app(&dest, &new_app).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("Contents/v")).unwrap(), "2");
        std::fs::write(new_app.join("Contents/v"), "3").unwrap();
        super::replace_app(&dest, &new_app).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("Contents/v")).unwrap(), "3");
        assert!(!dest.with_extension("old.app").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    use super::*;

    /// Builds from a branch other than main say so in Info.plist; release builds don't.
    /// Outputs open hold an update off, except the one found as Phosphor opened (outputs that reopen by themselves
    /// would otherwise hold every update off for good).
    #[test]
    fn a_download_says_how_far_it_is() {
        assert_eq!(super::download_words(12_400_000, Some(40_421_186)), "Downloading… 12 of 40 MB");
        assert_eq!(super::download_words(3_000_000, None), "Downloading… 3 MB");
        assert_eq!(super::download_words(0, None), "Downloading…");
        let text = r#"{"tag_name":"v0.5.44","assets":[{"name":"Phosphor-mac.zip","browser_download_url":"https://x/arm.zip","size":40421186},{"name":"Phosphor-mac-intel.zip","browser_download_url":"https://x/intel.zip","size":5},{"name":"Phosphor-windows.zip","browser_download_url":"https://x/win.zip","size":6},{"name":"Phosphor-linux-arm64.tar.gz","browser_download_url":"https://x/pi.tar.gz","size":7},{"name":"Phosphor-linux-x86_64.tar.gz","browser_download_url":"https://x/pc.tar.gz","size":8}]}"#;
        let r = parse_one(text).unwrap();
        assert!(r.size.is_some(), "the size of this build's download is read");
    }

    /// A download another program is still reading (an antivirus) is waited for, not given up on.
    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = std::env::temp_dir().join(format!("phosphor-in-use-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (part, zip) = (dir.join("new.part"), dir.join("new.zip"));
        std::fs::write(&part, "download").unwrap();
        // Held open, shared with nobody, for a second and a half.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&part).unwrap();
        assert_eq!(std::fs::rename(&part, &zip).unwrap_err().raw_os_error(), Some(32), "the fault as users met it");
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            drop(held);
        });
        super::when_free(|| std::fs::rename(&part, &zip)).unwrap();
        letting_go.join().unwrap();
        assert_eq!(std::fs::read_to_string(&zip).unwrap(), "download");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Updates are unpacked where nobody else on the computer can look or make the folder first.
    #[test]
    fn updates_are_unpacked_in_a_folder_of_our_own() {
        let parent = std::env::temp_dir();
        let (a, b) = (super::private_folder(&parent).unwrap(), super::private_folder(&parent).unwrap());
        assert_ne!(a, b, "never a name to guess");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(super::private_folder(&a.join("missing")).is_err());
        let _ = (std::fs::remove_dir(&a), std::fs::remove_dir(&b));
    }

    /// The new Phosphor is opened from a folder with a space in its name ("Program Files"), as cmd really runs it.
    #[cfg(windows)]
    #[test]
    fn windows_opens_the_new_version() {
        let dir = std::env::temp_dir().join(format!("phosphor start later {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (script, mark) = (dir.join("new one.cmd"), dir.join("opened.txt"));
        std::fs::write(&script, "@echo opened> \"%~dp0opened.txt\"\r\n@exit\r\n").unwrap();
        assert!(super::start_later(&script.to_string_lossy()).status().unwrap().success());
        for _ in 0..50 {
            if mark.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(mark.exists(), "the new version wasn't opened");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_update_found_at_launch_installs_with_outputs_open() {
        assert!(Updater::may_install(false, false) && Updater::may_install(false, true));
        assert!(!Updater::may_install(true, false), "an hourly check mid-show waits");
        assert!(Updater::may_install(true, true), "the launch check goes in");
        let u = Updater::default();
        assert!(u.first_check && !u.at_launch);
    }

    #[test]
    fn test_builds_are_marked() {
        assert_eq!(test_build_in("<dict>\n  <key>PhosphorTestBuild</key><string>next</string>\n</dict>").as_deref(), Some("next"));
        assert_eq!(test_build_in("<dict>\n  <key>CFBundleName</key><string>Phosphor</string>\n</dict>"), None);
    }

    #[test]
    fn the_signing_team_is_read_from_codesign() {
        assert_eq!(team_in("Identifier=app.x\nTeamIdentifier=ABCDE12345\nSealed Resources version=2").as_deref(), Some("ABCDE12345"));
        assert_eq!(team_in("Identifier=app.x\nTeamIdentifier=not set\n"), None);
        assert_eq!(team_in("code object is not signed at all"), None);
    }

    /// The app this Mac runs is signed; a copy with one byte changed, or signed by nobody, must be refused.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_download_signed_by_someone_else_or_broken_is_refused() {
        let installed = std::path::Path::new("/Applications/Phosphor.app");
        if signing_team(installed).is_none() {
            return;
        }
        let root = std::env::temp_dir().join(format!("phosphor-signer-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let copy = root.join("Phosphor.app");
        assert!(crate::os::command("ditto").arg(installed).arg(&copy).status().unwrap().success());
        assert_eq!(same_signer(installed, &copy), Ok(()), "an untouched copy passes");
        // One file inside changed: the seal is broken.
        std::fs::write(copy.join("Contents/Info.plist"), "changed").unwrap();
        assert!(same_signer(installed, &copy).is_err(), "a changed app is refused");
        // A fresh copy signed again, by nobody.
        let _ = std::fs::remove_dir_all(&copy);
        assert!(crate::os::command("ditto").arg(installed).arg(&copy).status().unwrap().success());
        assert!(crate::os::command("codesign").args(["--force", "--deep", "-s", "-"]).arg(&copy).output().unwrap().status.success());
        assert!(same_signer(installed, &copy).is_err(), "another signer is refused");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn versions_compare() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn the_update_count_says_only_the_app_and_versions() {
        let v: serde_json::Value = serde_json::from_str(&update_count_body("0.5.11", "0.5.12")).unwrap();
        assert_eq!(v, serde_json::json!({ "app": "phosphor", "from": "0.5.11", "to": "0.5.12" }));
    }

    #[test]
    fn folder_install_keeps_the_old_files_aside() {
        let root = std::env::temp_dir().join(format!("phosphor-install-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (unpacked, dest) = (root.join("unpacked/Phosphor"), root.join("installed"));
        std::fs::create_dir_all(&unpacked).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let exe_name = if cfg!(windows) { "Phosphor.exe" } else { "phosphor" };
        std::fs::write(unpacked.join(exe_name), "new exe").unwrap();
        std::fs::write(unpacked.join("avcodec.dll"), "new dll").unwrap();
        // Installed under a lower-case name (cargo's), the way a dev build runs.
        let exe = dest.join(exe_name.to_lowercase());
        std::fs::write(&exe, "old exe").unwrap();
        std::fs::write(dest.join("avcodec.dll"), "old dll").unwrap();
        let (path, swapped) = super::install_folder(&root.join("unpacked"), &exe).unwrap();
        assert!(swapped && path == exe);
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new exe");
        assert_eq!(std::fs::read_to_string(dest.join("avcodec.dll")).unwrap(), "new dll");
        assert_eq!(std::fs::read_to_string(format!("{}.old", exe.display())).unwrap(), "old exe");
        // The shipped folders come along too (new files added, changed ones replaced).
        std::fs::create_dir_all(unpacked.join("isf/sub")).unwrap();
        std::fs::write(unpacked.join("isf/new.fs"), "new shader").unwrap();
        std::fs::write(unpacked.join("isf/sub/fixed.fs"), "fixed").unwrap();
        std::fs::create_dir_all(dest.join("isf/sub")).unwrap();
        std::fs::write(dest.join("isf/sub/fixed.fs"), "broken").unwrap();
        assert!(super::install_folder(&root.join("unpacked"), &exe).is_ok());
        assert_eq!(std::fs::read_to_string(dest.join("isf/new.fs")).unwrap(), "new shader");
        assert_eq!(std::fs::read_to_string(dest.join("isf/sub/fixed.fs")).unwrap(), "fixed");
        assert!(!dest.join("isf/sub/fixed.fs.part").exists());
        // A second update replaces the leftovers of the first.
        assert!(super::install_folder(&root.join("unpacked"), &exe).is_ok());
        // Linux's libraries are links to one file each: they stay links (no second copy of FFmpeg).
        #[cfg(unix)]
        {
            std::fs::create_dir_all(unpacked.join("lib")).unwrap();
            std::fs::write(unpacked.join("lib/libavcodec.so.62.1"), "lib").unwrap();
            std::os::unix::fs::symlink("libavcodec.so.62.1", unpacked.join("lib/libavcodec.so.62")).unwrap();
            assert!(super::install_folder(&root.join("unpacked"), &exe).is_ok());
            assert_eq!(std::fs::read_link(dest.join("lib/libavcodec.so.62")).unwrap(), std::path::Path::new("libavcodec.so.62.1"));
            assert_eq!(std::fs::read_to_string(dest.join("lib/libavcodec.so.62")).unwrap(), "lib");
            assert!(super::install_folder(&root.join("unpacked"), &exe).is_ok(), "a link over a link");
            // Relaunching goes through the package's Phosphor.sh when there is one.
            assert_eq!(super::linux_launcher(&exe), exe);
            std::fs::write(dest.join("Phosphor.sh"), "#!/bin/sh").unwrap();
            assert_eq!(super::linux_launcher(&exe), dest.join("Phosphor.sh"));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The update check after the repository moves to another GitHub owner: GitHub answers the old addresses with
    /// a 301 to the new ones (then its usual 302 to the file). Run against a repository that HAS moved, through the
    /// same calls the updater makes. Needs the internet: `cargo test -p phosphor moved_repository -- --ignored`.
    #[test]
    #[ignore = "needs the internet"]
    fn a_moved_repository_still_answers() {
        // 1. The API check (`check`): ehttp with the updater's headers.
        let mut req = ehttp::Request::get("https://api.github.com/repos/fillinthe/unreal-videoshare/releases");
        req.headers = ehttp::Headers::new(&[("User-Agent", "Phosphor"), ("Accept", "application/vnd.github+json")]);
        let r = ehttp::fetch_blocking(&req).expect("the API answers");
        println!("MOVED api: status {} ok {} final {}", r.status, r.ok, r.url);
        assert!(r.ok, "the API's 301 is followed (HTTP {})", r.status);
        let list: serde_json::Value = serde_json::from_str(r.text().unwrap_or("")).expect("JSON");
        let first = serde_json::to_string(&list[0]).unwrap();
        let rel = parse_one(&first).expect("a release");
        println!("MOVED api: newest listed {} at {}", rel.version, rel.page);
        // 2. The fallback (`check`, when the API fails): follow a release page and read the version from where it
        // lands. The landing address names the NEW owner.
        let mut req = ehttp::Request::get("https://github.com/fillinthe/unreal-videoshare/releases/tag/v0.2.0");
        req.headers = ehttp::Headers::new(&[("User-Agent", "Phosphor")]);
        let r = ehttp::fetch_blocking(&req).expect("the page answers");
        println!("MOVED page: status {} final {} version {:?}", r.status, r.url, version_from_url(&r.url));
        assert!(r.ok && !r.url.contains("/fillinthe/"), "landed on the new owner's page: {}", r.url);
        assert_eq!(version_from_url(&r.url).as_deref(), Some("0.2.0"));
        // 3. The download (`fetch`: the system's curl) from the OLD address.
        let to = std::env::temp_dir().join(format!("phosphor-moved-{}.zip", std::process::id()));
        let progress = Arc::new(Mutex::new(String::new()));
        fetch("https://github.com/fillinthe/unreal-videoshare/releases/download/v0.2.0/VideoShare-0.2.0.zip", &to, None, &progress).expect("the download follows 301 then 302");
        let size = std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0);
        let _ = std::fs::remove_file(&to);
        println!("MOVED download: {size} bytes");
        assert!(size > 10_000, "a whole file came ({size} bytes)");
    }

    #[test]
    fn version_from_the_latest_redirect() {
        assert_eq!(version_from_url("https://github.com/gworkshopapps/phosphor/releases/tag/v0.2.42").as_deref(), Some("0.2.42"));
        assert_eq!(version_from_url("https://github.com/gworkshopapps/phosphor/releases"), None);
        assert_eq!(zip_url("0.2.42"), format!("https://github.com/gworkshopapps/phosphor/releases/download/v0.2.42/{ASSET_NAME}"));
    }

    #[test]
    fn urgent_only_for_versions_older_than_the_line_says() {
        let notes = |line: &str| format!("## What's new\n- a thing\n\n{line}\n");
        let line = notes("<!-- urgent-since: 0.5.78 -->");
        assert!(super::is_urgent(&line, "0.5.77") && super::is_urgent(&line, "0.4.99"));
        assert!(!super::is_urgent(&line, "0.5.78") && !super::is_urgent(&line, "0.5.100") && !super::is_urgent(&line, "0.6.0"));
        for broken in ["", "urgent-since: 9.9.9", "<!-- urgent-since: -->", "<!-- urgent-since: soon -->", "<!-- urgent-since: 9.9 -->", "<!-- urgent-since: 9.9.9", "<!-- something else -->"] {
            assert!(!super::is_urgent(&notes(broken), "0.5.77"), "{broken}");
        }
        assert!(super::is_urgent(&notes("<!-- other --><!--urgent-since:0.5.78-->"), "0.5.77"));
    }

    /// One release, whatever its look.
    fn parse_one(text: &str) -> Option<Release> {
        read_release(&serde_json::from_str(text).unwrap())
    }

    /// GitHub's list with both looks in it: each copy updates itself within its own, and is offered the other.
    #[test]
    fn the_two_looks_are_kept_apart() {
        let one = |v: &str, new: bool, extra: &str| format!(r#"{{"tag_name":"v{v}","body":"words{}"{extra},"assets":[{{"name":"{}","browser_download_url":"https://x/{v}"}}]}}"#, if new { "\\n<!-- look: new -->" } else { "" }, asset());
        let list = |all: &[String]| parse_releases(&format!("[{}]", all.join(","))).unwrap();
        let of = |f: &Found, new: bool| if new == crate::look::NEW { f.ours.clone() } else { f.other.clone() }.map(|r| r.version);
        let all = list(&[one("0.5.99", false, ""), one("0.6.1", true, ""), one("0.6.0", true, ""), one("0.5.120", false, ""), one("0.7.0", true, r#","prerelease":true"#), one("0.8.0", true, r#","draft":true"#)]);
        assert_eq!((of(&all, false).as_deref(), of(&all, true).as_deref()), (Some("0.5.120"), Some("0.6.1")));
        // Before there is a new look: nothing is offered.
        assert_eq!(of(&list(&[one("0.5.98", false, "")]), true), None);
        // The new look never offers an old one that would put the new look straight in again.
        let early = list(&[one("0.6.0", true, ""), one("0.5.97", false, "")]);
        assert_eq!(early.other.is_some(), !crate::look::NEW);
        assert_eq!(list(&[]), Found::default());
        assert!(same_line("0.5.99", "0.5.120") && !same_line("0.6.0", "0.5.99") && !same_line("", ""));
    }

    /// Until a new look is published, the old one says nothing about it: no question, no row in the Update window, no
    /// way to change (0.5.98 goes out before there is one).
    #[test]
    fn nothing_is_said_about_a_look_that_is_not_out() {
        let one = |v: &str, extra: &str, file: &str| format!(r#"{{"tag_name":"v{v}","body":"words{extra}","assets":[{{"name":"{file}","browser_download_url":"https://x/{v}"}}]}}"#);
        let new = "\\n<!-- look: new -->";
        let quiet = [
            format!("[{},{}]", one("0.5.98", "", asset()), one("0.5.97", "", asset())),
            // Still a draft, and one without a file for this computer yet.
            format!("[{},{}]", one("0.6.0", new, asset()).replace("{\"tag", "{\"draft\":true,\"tag"), one("0.5.98", "", asset())),
            format!("[{},{}]", one("0.6.0", new, "other.txt"), one("0.5.98", "", asset())),
            "[]".to_string(),
        ];
        for list in quiet {
            let found = parse_releases(&list).unwrap();
            let mut up = Updater { status: Status::UpToDate, other: if crate::look::NEW { None } else { found.other }, ..Default::default() };
            assert!(!up.may_change_look() && !up.asks_about_look(), "{list}");
            up.change_look();
            assert!(matches!(up.status, Status::UpToDate), "nothing starts");
        }
    }

    /// The question about the new look: with the old one only, not over a show, once per start, never after "keep".
    #[test]
    fn the_new_look_is_asked_about_not_put_in() {
        if asset().is_empty() {
            return;
        }
        let r = |v: &str, new_look| Release { version: v.into(), notes: String::new(), page: String::new(), zip: Some("https://x".into()), size: None, urgent: false, new_look };
        let mut up = Updater { status: Status::UpToDate, other: Some(r("9.0.0", !crate::look::NEW)), ..Default::default() };
        assert!(up.may_change_look(), "it can be chosen from the Update window");
        // (On Linux a copy is installed wherever it was unpacked.)
        assert_eq!(up.asks_about_look(), cfg!(target_os = "linux") && !crate::look::NEW, "a copy that isn't installed never asks");
        up.status = Status::Ready(PathBuf::from("/x"));
        assert!(!up.may_change_look() && !up.left_for_other_look(), "an update is waiting for its relaunch");
        up.changing = true;
        assert!(up.left_for_other_look());
        // Another look's release never comes as an update.
        assert!(Updater::default().other.is_none());
    }

    #[test]
    fn the_window_opens_by_itself_once_and_never_over_a_show() {
        let mut up = Updater::default();
        up.pop_window();
        up.pop_when_free();
        assert!(!up.window, "an update that isn't urgent only has its button");
        (up.urgent, up.in_show) = (true, true);
        up.pop_window();
        up.pop_when_free();
        assert!(!up.window, "an output is open");
        (up.in_show, up.on_air) = (false, true);
        up.pop_when_free();
        assert!(!up.window, "a stream or a recording is running");
        up.on_air = false;
        up.pop_when_free();
        assert!(up.window);
        up.window = false;
        up.pop_window();
        up.pop_when_free();
        assert!(!up.window, "once per start");
    }

    #[test]
    fn release_json() {
        let json = format!(
            r#"{{"tag_name":"v0.3.0","body":"notes","html_url":"https://x/y","assets":[{{"name":"Phosphor-mac-intel.zip","browser_download_url":"https://x/intel.zip"}},{{"name":"Phosphor-mac.zip","browser_download_url":"https://x/arm.zip"}},{{"name":"Phosphor-windows.zip","browser_download_url":"https://x/win.zip"}},{{"name":"Phosphor-linux-arm64.tar.gz","browser_download_url":"https://x/pi.tar.gz"}},{{"name":"Phosphor-linux-x86_64.tar.gz","browser_download_url":"https://x/pc.tar.gz"}}]}}"#
        );
        let r = parse_one(&json).unwrap();
        assert_eq!(r.version, "0.3.0");
        assert_eq!(super::words_only("new\n<!-- urgent-since: 0.5.78 -->\nmore"), "new\n\nmore");
        assert_eq!(super::words_only("new <!-- never closed"), "new ");
        let want = match ASSET_NAME {
            "Phosphor-mac-intel.zip" => Some("https://x/intel.zip"),
            "Phosphor-mac.zip" => Some("https://x/arm.zip"),
            "Phosphor-windows.zip" => Some("https://x/win.zip"),
            "Phosphor-linux-arm64.tar.gz" => Some("https://x/pi.tar.gz"),
            "Phosphor-linux-x86_64.tar.gz" => Some("https://x/pc.tar.gz"),
            _ => None,
        };
        assert_eq!(r.zip.as_deref(), want, "this build's own download (none for a system without one)");
        let only_arm = r#"{"tag_name":"v0.3.1","assets":[{"name":"Phosphor-mac.zip","browser_download_url":"https://x/arm.zip"}]}"#;
        assert_eq!(parse_one(only_arm).unwrap().zip.is_some(), ASSET_NAME == "Phosphor-mac.zip", "never another build's zip");
        assert!(parse_one(r#"{"message":"Not Found"}"#).is_none());
    }
}
