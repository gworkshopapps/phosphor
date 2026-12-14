//! Windows: `Phosphor.com`, the console twin of Phosphor.exe (installed beside it). Phosphor.exe is a window
//! program, so a terminal neither waits for it nor shows what it prints; typing `phosphor ctl list` finds this one
//! first (Windows tries .com before .exe), which runs Phosphor.exe with the same words, passes its output through,
//! waits, and ends with its exit code. With nothing after `phosphor` (or a project to open) it just starts the app.
//! Elsewhere it isn't used (the Mac and Linux program prints to the terminal itself).

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let Ok(me) = std::env::current_exe() else { std::process::exit(1) };
    let exe = me.with_file_name(if cfg!(windows) { "Phosphor.exe" } else { "phosphor" });
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&args);
    // Opening the app (nothing typed, or a file): start it and give the terminal back.
    let opens_app = args.first().is_none_or(|a| !a.to_string_lossy().starts_with('-') && a != "ctl");
    if opens_app {
        std::process::exit(if cmd.spawn().is_ok() { 0 } else { 1 });
    }
    match cmd.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("Couldn't start {}: {e}", exe.display());
            std::process::exit(1);
        }
    }
}
