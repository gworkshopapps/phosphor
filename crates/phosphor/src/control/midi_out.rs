//! The MIDI output something is sent to all the time (clock, timecode), by its device's name. A thread of its own looks
//! for the device and opens it, now or when it's plugged in, and again after its cable was out; the sender goes on
//! meanwhile and never waits for the system.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// Often enough to see a cable that slips out and straight back in.
const LOOK: Duration = Duration::from_millis(500);

/// Every MIDI output on the system, by name (for menus).
pub static OUTPUTS: crate::sound_system::Devices<String> = crate::sound_system::Devices::new(|| {
    if !crate::sound_system::midi_may_open() {
        return Vec::new();
    }
    midir::MidiOutput::new("Phosphor").map(|o| o.ports().iter().filter_map(|p| o.port_name(p).ok()).filter(|n| !super::native::is_own_port(n)).collect()).unwrap_or_default()
});

pub struct Port {
    news: Receiver<Option<midir::MidiOutputConnection>>,
    conn: Option<midir::MidiOutputConnection>,
    /// The thread that looks for the device ends when this is gone.
    _alive: Arc<()>,
}

impl Port {
    /// The output named `name`, and whether it was looked for and isn't there. `client` = Phosphor's name for what it sends.
    pub fn new(client: &'static str, name: &str) -> Result<(Self, Arc<AtomicBool>), String> {
        let (tx, news) = channel();
        let (alive, away) = (Arc::new(()), Arc::new(AtomicBool::new(false)));
        let (watched, away_now, name) = (Arc::downgrade(&alive), away.clone(), name.to_string());
        std::thread::Builder::new().name("midi-out-device".into()).spawn(move || watch(client, &name, &watched, &away_now, |n| tx.send(n).is_ok())).map_err(|e| e.to_string())?;
        Ok((Self { news, conn: None, _alive: alive }, away))
    }

    /// Takes in what came or went; true = the device is there anew (tell it where things are from the start).
    pub fn came(&mut self) -> bool {
        let mut came = false;
        while let Ok(conn) = self.news.try_recv() {
            came = conn.is_some();
            self.conn = conn;
        }
        came
    }

    pub fn is_there(&self) -> bool {
        self.conn.is_some()
    }

    pub fn send(&mut self, message: &[u8]) {
        if let Some(c) = &mut self.conn {
            let _ = c.send(message);
        }
    }
}

fn watch(client: &'static str, name: &str, alive: &Weak<()>, away: &AtomicBool, tell: impl Fn(Option<midir::MidiOutputConnection>) -> bool) {
    // One client, asked again and again (a new one each time would leak system resources).
    let mut probe = None;
    let mut open: Option<String> = None;
    while alive.strong_count() > 0 {
        if probe.is_none() {
            probe = midir::MidiOutput::new("Phosphor devices").ok();
        }
        let ports: Vec<_> = probe.iter().flat_map(|p| p.ports().into_iter().filter_map(|port| Some((p.port_name(&port).ok()?, port)))).collect();
        let found = pick(name, ports.iter().map(|(n, _)| n.as_str())).map(|i| &ports[i].1);
        if open.is_some() && open != found.map(|p| p.id()) {
            open = None;
            if !tell(None) {
                return;
            }
        } else if open.is_none()
            && let Some(port) = found
            && let Ok(conn) = midir::MidiOutput::new(client).map_err(|_| ()).and_then(|o| o.connect(port, client).map_err(|_| ()))
        {
            open = Some(port.id());
            if !tell(Some(conn)) {
                return;
            }
        }
        away.store(open.is_none(), Ordering::Relaxed);
        std::thread::sleep(LOOK);
    }
}

/// Which of `names` is the device chosen as `name`. (Linux ends a name with the device's number, " 20:0", another one
/// each time it's plugged in.)
fn pick<'a>(name: &str, mut names: impl Iterator<Item = &'a str> + Clone) -> Option<usize> {
    names.clone().position(|n| n == name).or_else(|| names.position(|n| cfg!(any(target_os = "linux", test)) && plain(n) == plain(name)))
}

fn plain(name: &str) -> &str {
    let Some((device, number)) = name.rsplit_once(' ') else { return name };
    let numbered = number.split_once(':').is_some_and(|(a, b)| [a, b].iter().all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())));
    if numbered { device } else { name }
}

#[cfg(test)]
mod tests {
    use super::pick;

    #[test]
    fn a_device_is_found_under_its_new_number() {
        let now = ["Midi Through:Midi Through Port-0 14:0", "Desk:Desk MIDI 1 24:0", "Desk:Desk MIDI 2 24:1"];
        assert_eq!(pick("Desk:Desk MIDI 1 20:0", now.into_iter()), Some(1), "plugged in again");
        assert_eq!(pick("Desk:Desk MIDI 2 24:1", now.into_iter()), Some(2), "as it was");
        assert_eq!(pick("Lights 3", now.into_iter()), None);
    }
}
