//! `Phosphor ctl …`: the open Phosphor driven from a terminal or a script. The same tools AI assistants get
//! (mcp.rs: OSC Query to list controls, OSC to set and press them, the Session's picture to look), so anything a
//! controller can reach is reachable here, and the "Scripts and AI tools" switch turns both away.

use serde_json::{Value, json};

const USAGE: &str = "Phosphor ctl: control the open Phosphor from a terminal or a script.

  Phosphor ctl list [words…] [--json]   controls: address · what it is · value (0 to 1); words narrow it down
  Phosphor ctl get <address>            one control's value
  Phosphor ctl set <address> <value> …  set controls (0 to 1, 50%, on / off); several pairs at once
  Phosphor ctl press <address>          press a button (a clip, a column, a cue, Surprise…)
  Phosphor ctl clip <layer> <slot>      play a clip (layer: its name, or its number from the bottom)
  Phosphor ctl column <n>               play a column of clips
  Phosphor ctl master <value>           the master fade
  Phosphor ctl blackout                 Blackout on / off
  Phosphor ctl look <file.jpg>          save a picture of the output (needs the Session on)

Addresses look like /phosphor/master or /phosphor/layer/intro/opacity (a layer's name or id); * reaches many.
`Phosphor ctl list` shows them all. Turn this off in Phosphor: MIDI / OSC panel › Scripts and AI tools.";

/// Runs one command; the process's exit code (0 done, 1 failed, 2 not understood).
pub fn run(args: &[String]) -> i32 {
    match command(args) {
        Ok(Some(text)) => {
            println!("{text}");
            0
        }
        Ok(None) => {
            println!("{USAGE}");
            0
        }
        Err(Problem::Usage(e)) => {
            eprintln!("{e}\n\n{USAGE}");
            2
        }
        Err(Problem::Failed(e)) => {
            eprintln!("{e}");
            1
        }
    }
}

enum Problem {
    Usage(String),
    Failed(String),
}

fn usage<T>(text: &str) -> Result<T, Problem> {
    Err(Problem::Usage(text.to_string()))
}

/// What a command prints (None = the usage text).
fn command(args: &[String]) -> Result<Option<String>, Problem> {
    let Some((verb, rest)) = args.split_first() else { return Ok(None) };
    let tool = |name: &str, args: Value| crate::mcp::call(name, &args, &crate::mcp::read_link).map_err(Problem::Failed);
    let text = |content: Value| content.get(0).and_then(|c| c.get("text")).and_then(Value::as_str).unwrap_or("").to_string();
    let words: Vec<&str> = rest.iter().map(String::as_str).filter(|w| *w != "--json").collect();
    match verb.as_str() {
        "help" | "-h" | "--help" => Ok(None),
        "list" => {
            let listed = tool("list_controls", json!({ "search": words.join(" "), "limit": 100_000 }))?;
            let listed = text(listed);
            if rest.iter().any(|a| a == "--json") {
                return Ok(Some(serde_json::to_string_pretty(&as_json(&listed)).unwrap_or_default()));
            }
            Ok(Some(listed))
        }
        "get" => {
            let [address] = words[..] else { return usage("get: one address") };
            let listed = text(tool("list_controls", json!({ "search": address, "limit": 100_000 }))?);
            let found = as_json(&listed).into_iter().find(|c| c["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(address)));
            match found {
                Some(c) if c["value"].is_null() => Err(Problem::Failed(format!("{address} is a button: it has no value (press it)."))),
                Some(c) => Ok(Some(format!("{:.3}", c["value"].as_f64().unwrap_or(0.0)))),
                None => Err(Problem::Failed(format!("No control at {address} (addresses by id: `Phosphor ctl list` shows them)."))),
            }
        }
        "set" => {
            if words.is_empty() || words.len() % 2 != 0 {
                return usage("set: an address and a value (or several pairs)");
            }
            let mut changes = Vec::new();
            for pair in words.chunks(2) {
                let value = value(pair[1]).ok_or_else(|| Problem::Usage(format!("{}: a value from 0 to 1, a percentage, or on / off", pair[1])))?;
                changes.push(json!({ "address": pair[0], "value": value }));
            }
            Ok(Some(text(tool("set_controls", json!({ "changes": changes }))?)))
        }
        "press" => {
            let [address] = words[..] else { return usage("press: one address") };
            Ok(Some(text(tool("trigger", json!({ "address": address }))?)))
        }
        "clip" => {
            let [layer, slot] = words[..] else { return usage("clip: a layer and a slot") };
            let slot: usize = slot.parse().ok().filter(|s| *s >= 1).ok_or_else(|| Problem::Usage("clip: the slot is a number from 1".into()))?;
            let address = match layer.parse::<usize>() {
                Ok(n) => format!("/phosphor/layers/{n}/clip/{slot}"),
                Err(_) => format!("/phosphor/layer/{layer}/clip/{slot}"),
            };
            Ok(Some(text(tool("trigger", json!({ "address": address }))?)))
        }
        "column" => {
            let [n] = words[..] else { return usage("column: a number") };
            let n: usize = n.parse().ok().filter(|n| *n >= 1).ok_or_else(|| Problem::Usage("column: a number from 1".into()))?;
            Ok(Some(text(tool("trigger", json!({ "address": format!("/phosphor/column/{n}") }))?)))
        }
        "master" => {
            let [v] = words[..] else { return usage("master: a value") };
            let v = value(v).ok_or_else(|| Problem::Usage(format!("{v}: a value from 0 to 1, or a percentage")))?;
            Ok(Some(text(tool("set_controls", json!({ "changes": [{ "address": "/phosphor/master", "value": v }] }))?)))
        }
        "blackout" => Ok(Some(text(tool("trigger", json!({ "address": "/phosphor/blackout" }))?))),
        "look" => {
            let [file] = words[..] else { return usage("look: the file to save the picture in (.jpg)") };
            let content = tool("look", json!({}))?;
            let data = content.get(0).and_then(|c| c.get("data")).and_then(Value::as_str).unwrap_or("");
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| Problem::Failed(e.to_string()))?;
            std::fs::write(file, &bytes).map_err(|e| Problem::Failed(format!("{file}: {e}")))?;
            Ok(Some(format!("Saved the output in {file}.")))
        }
        other => usage(&format!("Phosphor ctl doesn't know \"{other}\".")),
    }
}

/// What the last "Add phosphor command" said (the panel shows it); filled in by its thread.
static INSTALLED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Where `phosphor` goes so a terminal finds it: a three-line launcher script, not a link (the app's libraries are
/// found next to the real program).
#[cfg(not(windows))]
fn command_path() -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        "/usr/local/bin/phosphor".into()
    } else {
        std::env::var_os("HOME").map_or_else(|| "/usr/local/bin".into(), std::path::PathBuf::from).join(".local/bin/phosphor")
    }
}

/// Puts the `phosphor` command in place on its own thread (on the Mac /usr/local/bin may ask for the user's
/// password, as VS Code's "code" command does; on Windows the folder goes on the user's PATH, as the installer
/// does); `install_status` says how it went.
pub fn install_command() {
    *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = Some("Adding the phosphor command…".into());
    std::thread::spawn(|| {
        let said = match install() {
            Ok(path) => format!("Done: type phosphor ctl in a new terminal window ({path})."),
            Err(e) => format!("Couldn't add the phosphor command: {e}"),
        };
        *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = Some(said);
    });
}

/// Windows: Phosphor's folder (where Phosphor.com is) on the user's PATH, once; new terminals see it.
#[cfg(windows)]
fn install() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("can't tell Phosphor's folder")?.display().to_string();
    if !exe.with_file_name("Phosphor.com").is_file() {
        return Err("this copy has no Phosphor.com beside it (update Phosphor first)".into());
    }
    // (PowerShell sets it and tells running programs, as the installer does; the folder is passed as an argument.)
    let script = "$d = $args[0]; $p = [Environment]::GetEnvironmentVariable('Path', 'User'); \
        if ((';' + $p + ';') -inotlike ('*;' + $d + ';*')) { [Environment]::SetEnvironmentVariable('Path', ($p.TrimEnd(';') + ';' + $d).TrimStart(';'), 'User') }";
    let done = crate::os::command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &format!("& {{ {script} }}"), &dir])
        .output()
        .map_err(|e| e.to_string())?;
    if done.status.success() { Ok(dir) } else { Err(String::from_utf8_lossy(&done.stderr).trim().to_string()) }
}

#[cfg(not(windows))]
fn install() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script = launcher(&exe.display().to_string());
    let path = command_path();
    let plain = || -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        std::fs::write(&path, &script)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
    };
    match plain() {
        Ok(()) => Ok(path.display().to_string()),
        // The Mac's /usr/local/bin belongs to the system: macOS asks for the password, then it's written.
        #[cfg(target_os = "macos")]
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied || e.kind() == std::io::ErrorKind::NotFound => {
            let tmp = std::env::temp_dir().join(format!("phosphor-command-{}", std::process::id()));
            std::fs::write(&tmp, &script).map_err(|e| e.to_string())?;
            let dest = path.display().to_string();
            let shell = format!("mkdir -p /usr/local/bin && cp {} {} && chmod 755 {}", quoted(&tmp.display().to_string()), quoted(&dest), quoted(&dest));
            let apple = format!("do shell script \"{}\" with administrator privileges", shell.replace('\\', "\\\\").replace('"', "\\\""));
            let done = crate::os::command("osascript").args(["-e", &apple]).output().map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&tmp);
            let said = String::from_utf8_lossy(&done.stderr);
            match () {
                _ if done.status.success() => Ok(dest),
                // (-128: Cancel in the password window.)
                _ if said.contains("-128") => Err("not allowed (the password was cancelled)".into()),
                _ => Err(said.trim().to_string()),
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The launcher: runs this Phosphor with whatever was typed.
#[cfg(not(windows))]
fn launcher(exe: &str) -> String {
    format!("#!/bin/sh\n# Phosphor's command (added from Phosphor's MIDI / OSC panel): phosphor ctl help\nexec {} \"$@\"\n", quoted(exe))
}

/// A path in single quotes for sh.
#[cfg(not(windows))]
fn quoted(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// What the last "Add phosphor command" said, if anything.
pub fn install_status() -> Option<String> {
    INSTALLED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// "0.5", "50%", "on", "off" … as 0..1.
fn value(text: &str) -> Option<f64> {
    let t = text.trim().to_ascii_lowercase();
    match t.as_str() {
        "on" | "true" | "yes" => return Some(1.0),
        "off" | "false" | "no" => return Some(0.0),
        _ => {}
    }
    let v = match t.strip_suffix('%') {
        Some(pct) => pct.trim().parse::<f64>().ok()? / 100.0,
        None => t.parse::<f64>().ok()?,
    };
    v.is_finite().then(|| v.clamp(0.0, 1.0))
}

/// The listing's lines ("address · name · value") as JSON objects (a button's value is null).
fn as_json(listed: &str) -> Vec<Value> {
    listed
        .lines()
        .filter(|l| l.starts_with('/'))
        .filter_map(|l| {
            let (address, rest) = l.split_once(" · ")?;
            let (name, value) = rest.rsplit_once(" · ")?;
            Some(json!({ "address": address, "name": name, "value": value.parse::<f64>().ok() }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_people_type_them() {
        assert_eq!(value("0.25"), Some(0.25));
        assert_eq!(value("50%"), Some(0.5));
        assert_eq!(value("ON"), Some(1.0));
        assert_eq!(value("off"), Some(0.0));
        assert_eq!(value("3"), Some(1.0));
        assert_eq!(value("loud"), None);
        assert_eq!(value("NaN"), None);
    }

    #[test]
    fn listing_lines_become_json() {
        let j = as_json("/phosphor/master · Master fade · 0.800\n/phosphor/column/1 · Column 1 · (button)\n… and 3 more");
        assert_eq!(j.len(), 2);
        assert_eq!(j[0]["value"], json!(0.8));
        assert!(j[1]["value"].is_null());
        assert_eq!(j[1]["name"], json!("Column 1"));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_launcher_passes_everything_on() {
        let dir = std::env::temp_dir().join(format!("phosphor-launcher-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("phosphor");
        std::fs::write(&script, launcher("/bin/echo")).unwrap();
        let out = std::process::Command::new("sh").arg(&script).args(["ctl", "set", "/phosphor/layer/it's/opacity", "50%"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ctl set /phosphor/layer/it's/opacity 50%");
        assert_eq!(quoted("/Applications/Phosphor VJ.app/x"), "'/Applications/Phosphor VJ.app/x'");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_words_are_usage_problems() {
        assert!(matches!(command(&["dance".into()]), Err(Problem::Usage(_))));
        assert!(matches!(command(&["set".into(), "/phosphor/master".into()]), Err(Problem::Usage(_))));
        assert!(matches!(command(&[]), Ok(None)));
    }
}
