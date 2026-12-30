//! macOS sometimes gives a program no open / save panel, and goes on refusing until it's started again (reports #97,
//! #205, #231, #309, #547). A freshly started program gets one: Phosphor's own, started a second time just for the file
//! window (`--file-window`), so Save as works in the middle of a show.

use std::path::PathBuf;

/// What a dialog asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    File,
    Files,
    Folder,
    /// A place to save: the name offered.
    Save(String),
}

/// A question for a file window: what for, and the files it's about ("Movies": mov, mp4).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub kind: Kind,
    pub filter: Option<(String, Vec<String>)>,
}

impl Ask {
    /// As words for the second program's command line, and back.
    fn to_args(&self) -> Vec<String> {
        let (kind, name) = match &self.kind {
            Kind::File => ("file", ""),
            Kind::Files => ("files", ""),
            Kind::Folder => ("folder", ""),
            Kind::Save(name) => ("save", name.as_str()),
        };
        let mut args = vec![kind.to_string(), name.to_string()];
        if let Some((label, endings)) = &self.filter {
            args.push(label.clone());
            args.extend(endings.iter().cloned());
        }
        args
    }

    #[cfg(any(target_os = "macos", test))]
    fn from_args(args: &[String]) -> Option<Ask> {
        let kind = match args.first()?.as_str() {
            "file" => Kind::File,
            "files" => Kind::Files,
            "folder" => Kind::Folder,
            "save" => Kind::Save(args.get(1)?.clone()),
            _ => return None,
        };
        Some(Ask { kind, filter: args.get(2).map(|label| (label.clone(), args[3..].to_vec())) })
    }
}

/// The paths in the second program's answer: each one ended by a zero byte, none on Cancel.
fn paths(answer: &[u8]) -> Vec<PathBuf> {
    answer.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| PathBuf::from(String::from_utf8_lossy(p).into_owned())).collect()
}

/// `--file-window …`: this Phosphor only asks, prints the answer and ends.
#[cfg(target_os = "macos")]
pub fn main(args: &[String]) {
    use std::io::Write as _;
    let Some(ask) = Ask::from_args(args) else { std::process::exit(2) };
    // The Phosphor that asked is gone: nobody waits for the answer.
    let asked_by = std::os::unix::process::parent_id();
    std::thread::spawn(move || {
        while std::os::unix::process::parent_id() == asked_by {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        std::process::exit(0);
    });
    // SAFETY: AppKit calls on the main thread, with the types its headers give.
    unsafe {
        use objc2::rc::Retained;
        use objc2::runtime::{AnyObject, Bool};
        use objc2::{class, msg_send};
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        // (1 = accessory: a window and the keyboard, but no second Phosphor in the Dock.)
        let _: Bool = msg_send![&*app, setActivationPolicy: 1isize];
        let _: () = msg_send![&*app, activateIgnoringOtherApps: Bool::YES];
    }
    let dialog = super::Dialogs::dialog_here(&ask.filter);
    let found = match ask.kind {
        Kind::File => dialog.pick_file().map(|p| vec![p]),
        Kind::Files => dialog.pick_files(),
        Kind::Folder => dialog.pick_folder().map(|p| vec![p]),
        Kind::Save(name) => dialog.set_file_name(name).save_file().map(|p| vec![p]),
    };
    let mut out = std::io::stdout().lock();
    for p in found.unwrap_or_default() {
        let _ = out.write_all(std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str())).and_then(|_| out.write_all(&[0]));
    }
    let _ = out.flush();
}

/// Lets the program `pid` come to the front, and asks for it: since macOS 14 no program takes the front by itself, the
/// one in front has to give it. True once it's there. UI thread only.
#[cfg(target_os = "macos")]
pub fn to_front(pid: u32) -> bool {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, sel};
    // SAFETY: AppKit calls with the types its headers give; the newer ones only where the system has them.
    unsafe {
        let app: Option<Retained<AnyObject>> =
            msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid as i32];
        // (Not known to the system yet: it's still starting.)
        let Some(app) = app else { return false };
        let active: Bool = msg_send![&*app, isActive];
        if active.as_bool() {
            return true;
        }
        let ours: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        // (Somebody went on to another program meanwhile: it keeps the front.)
        let ours_in_front: Bool = msg_send![&*ours, isActive];
        if !ours_in_front.as_bool() {
            return false;
        }
        let gives: Bool = msg_send![&*ours, respondsToSelector: sel!(yieldActivationToApplication:)];
        if gives.as_bool() {
            let _: () = msg_send![&*ours, yieldActivationToApplication: &*app];
            let us: Retained<AnyObject> = msg_send![class!(NSRunningApplication), currentApplication];
            let _: Bool = msg_send![&*app, activateFromApplication: &*us, options: 0usize];
        } else {
            let _: Bool = msg_send![&*app, activateWithOptions: 0usize];
        }
    }
    false
}

#[cfg(not(target_os = "macos"))]
pub fn to_front(_pid: u32) -> bool {
    true
}

/// Asks, and waits for the answer (never on the UI thread). None: this way didn't open either.
/// `started` hears the process id of the program that shows the window.
pub fn ask(ask: &Ask, started: impl FnOnce(u32)) -> Option<Vec<PathBuf>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let child = crate::os::command(std::env::current_exe().ok()?)
        .arg("--file-window")
        .args(ask.to_args())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    started(child.id());
    let done = child.wait_with_output().ok()?;
    if !done.status.success() {
        log::warn!("the file window asked for another way didn't open ({}): {}", done.status, String::from_utf8_lossy(&done.stderr).trim());
        return None;
    }
    Some(paths(&done.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_paths() {
        assert_eq!(paths(b"/a/one two.mov\0/b/x\ny.mov\0"), [PathBuf::from("/a/one two.mov"), PathBuf::from("/b/x\ny.mov")]);
        assert!(paths(b"").is_empty());
    }

    #[test]
    fn questions_come_through_the_command_line() {
        let movies = Some(("Movies".to_string(), vec!["mov".to_string(), "mp4".to_string()]));
        for ask in [
            Ask { kind: Kind::File, filter: movies.clone() },
            Ask { kind: Kind::Files, filter: None },
            Ask { kind: Kind::Folder, filter: None },
            Ask { kind: Kind::Save("--My \"show\".phosphor".into()), filter: movies },
        ] {
            assert_eq!(Ask::from_args(&ask.to_args()), Some(ask));
        }
        assert_eq!(Ask::from_args(&[]), None);
        assert_eq!(Ask::from_args(&["else".into()]), None);
    }
}
