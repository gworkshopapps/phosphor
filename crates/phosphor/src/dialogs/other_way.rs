//! macOS sometimes gives a program no open / save panel, and goes on refusing until it's started again (reports #97,
//! #205, #231, #309, #547). The same question asked by the system's own script tool, a program of its own: Save as
//! works in the middle of a show.

use std::path::{Path, PathBuf};

/// What a dialog asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    File,
    Files,
    Folder,
    /// A place to save: the name offered, and the endings the file may have (the first one is added).
    Save { name: String, endings: Vec<String> },
}

/// The script for `ask`: every path ended by a zero byte, nothing on Cancel.
/// The name offered goes in as an argument, never as part of the script.
fn script(ask: &Ask) -> String {
    let choose = match ask {
        Ask::File => "set found to {choose file}",
        Ask::Files => "set found to (choose file with multiple selections allowed)",
        Ask::Folder => "set found to {choose folder}",
        Ask::Save { .. } => "set found to {choose file name default name (item 1 of argv)}",
    };
    format!(
        "on run argv\nactivate\ntry\n{choose}\non error number -128\nreturn \"\"\nend try\nset out to \"\"\nrepeat with f in found\nset out to out & POSIX path of f & (character id 0)\nend repeat\nreturn out\nend run"
    )
}

/// The paths in the script's answer.
fn paths(answer: &str) -> Vec<PathBuf> {
    answer.trim_end_matches('\n').split('\0').filter(|p| !p.is_empty()).map(PathBuf::from).collect()
}

/// The place to save with its ending. The window asked about replacing the name as it was typed: a file that already
/// has the longer name is left alone, and this one gets a number.
fn with_ending(path: PathBuf, endings: &[String], there: impl Fn(&Path) -> bool) -> PathBuf {
    let Some(ending) = endings.first() else { return path };
    if path.extension().is_some_and(|e| endings.iter().any(|want| e.eq_ignore_ascii_case(want))) {
        return path;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let first = path.with_file_name(format!("{name}.{ending}"));
    if !there(&first) {
        return first;
    }
    (2..).map(|n| path.with_file_name(format!("{name} {n}.{ending}"))).find(|p| !there(p)).unwrap_or(first)
}

/// Asks, and waits for the answer (never on the UI thread). None: this way didn't open either.
pub fn ask(ask: &Ask) -> Option<Vec<PathBuf>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let name = match ask {
        Ask::Save { name, .. } => name.as_str(),
        _ => "",
    };
    let done = crate::os::command("/usr/bin/osascript").args(["-e", &script(ask), name]).output().ok()?;
    if !done.status.success() {
        log::warn!("the file window asked for another way didn't open: {}", String::from_utf8_lossy(&done.stderr).trim());
        return None;
    }
    let found = paths(&String::from_utf8_lossy(&done.stdout));
    Some(match ask {
        Ask::Save { endings, .. } => found.into_iter().map(|p| with_ending(p, endings, |p| p.exists())).collect(),
        _ => found,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_paths() {
        assert_eq!(paths("/a/one two.mov\0/b/x\ny.mov\0\n"), [PathBuf::from("/a/one two.mov"), PathBuf::from("/b/x\ny.mov")]);
        assert!(paths("\n").is_empty() && paths("").is_empty());
    }

    #[test]
    fn a_saved_file_gets_its_ending_and_replaces_nothing_unasked() {
        let p = |s: &str| PathBuf::from(s);
        let with_ending = |path, ending: &str, there: fn(&Path) -> bool| super::with_ending(path, &[ending.to_string(), "other".into()], there);
        assert_eq!(with_ending(p("/a/Show.other"), "mov", |_| false), p("/a/Show.other"));
        assert_eq!(with_ending(p("/a/Show"), "phosphor", |_| false), p("/a/Show.phosphor"));
        assert_eq!(with_ending(p("/a/Show.Phosphor"), "phosphor", |_| true), p("/a/Show.Phosphor"));
        assert_eq!(with_ending(p("/a/Show 1.5"), "phosphor", |_| false), p("/a/Show 1.5.phosphor"));
        assert_eq!(with_ending(p("/a/Show"), "phosphor", |q| q == Path::new("/a/Show.phosphor")), p("/a/Show 2.phosphor"));
    }

    /// The system reads every script (compiled only: nothing is asked and no window opens).
    #[cfg(target_os = "macos")]
    #[test]
    fn the_scripts_are_understood() {
        let dir = std::env::temp_dir().join(format!("phosphor-ask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (i, a) in [Ask::File, Ask::Files, Ask::Folder, Ask::Save { name: "x".into(), endings: vec!["y".into()] }].iter().enumerate() {
            let out = dir.join(format!("{i}.scpt"));
            let done = std::process::Command::new("/usr/bin/osacompile").arg("-o").arg(&out).args(["-e", &script(a)]).output().unwrap();
            assert!(done.status.success(), "{a:?}: {}", String::from_utf8_lossy(&done.stderr));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rest of the script with an answer already there: names with quotes, spaces and other alphabets (accents come back as two characters, the same file to macOS), a file that
    /// doesn't exist yet, and Cancel.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_answers_come_back_whole() {
        let run = |choose: &str, name: &str| {
            let s = script(&Ask::Save { name: String::new(), endings: vec![] });
            let s = s.replace("set found to {choose file name default name (item 1 of argv)}", choose).replace("activate\n", "");
            assert!(!s.contains("choose") && !s.contains("activate"));
            let done = std::process::Command::new("/usr/bin/osascript").args(["-e", &s, name]).output().unwrap();
            assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
            paths(&String::from_utf8_lossy(&done.stdout))
        };
        let odd = "/tmp/Show \"one\" & \u{65e5}\u{672c}.phosphor";
        assert_eq!(run("set found to {POSIX file (item 1 of argv)}", odd), [PathBuf::from(odd)]);
        assert_eq!(run("set found to {POSIX file \"/tmp\" as alias, POSIX file (item 1 of argv)}", odd).len(), 2);
        assert!(run("error number -128", "x").is_empty());
    }
}
