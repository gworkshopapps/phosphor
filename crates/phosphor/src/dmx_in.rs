//! DMX in: a lighting desk drives Phosphor. Listens for Art-Net (udp/6454) and sACN (udp/5568: universes 1 to `last`
//! by multicast, joined on every IPv4 adapter; unicast needs no joining) and sends each channel that changes as
//! controller input (`ControlSource::Dmx`, 0..1).
//!
//! Each port has a thread of its own that opens it, and keeps trying while something else has it: the listener before
//! this one lets go up to 0.2 s after it was told to stop, so changing the number of universes used to end with both
//! ports "busy" and nothing heard until DMX in was switched off and on (ticket #470). An adapter plugged in later (the
//! desk's cable) is joined when it shows up.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::dmx::{ARTNET_PORT, OWN_PORT, SACN_PORT, parse_dmx};

/// How often a waiting thread looks whether it should stop.
const TICK: Duration = Duration::from_millis(200);
/// A port in use is asked for again quickly at first (our own last listener letting go), and said to be busy after this.
const LETTING_GO: Duration = Duration::from_millis(1500);
/// How often the adapters are looked at again.
const ADAPTERS_EVERY: Duration = Duration::from_secs(5);
/// Nothing heard for this long on an open port: worth saying why that could be.
const SILENT_AFTER: Duration = Duration::from_secs(5);

/// How one port is doing.
#[derive(Default)]
struct Port {
    /// Why it can't be opened (it's tried again).
    busy: Option<String>,
    open: Option<Instant>,
    /// What sACN joined.
    joined: String,
    heard: BTreeSet<u16>,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    packets: AtomicU64,
    /// Every universe heard, as it is now (what the DMX recorder keeps when it records what comes in).
    frame: Mutex<BTreeMap<u16, [u8; 512]>>,
    ports: [Mutex<Port>; 2],
}

/// The ports listened to, in `Shared::ports` order.
const PORTS: [(u16, &str); 2] = [(ARTNET_PORT, "Art-Net"), (SACN_PORT, "sACN")];

/// Listens until dropped.
pub struct DmxListener {
    shared: Arc<Shared>,
}

impl DmxListener {
    pub fn start(tx: std::sync::mpsc::Sender<crate::control::Incoming>, last: u16) -> Self {
        let shared = Arc::new(Shared::default());
        for i in 0..PORTS.len() {
            let (shared, tx) = (shared.clone(), tx.clone());
            let _ = std::thread::Builder::new().name("phosphor-dmx-in".into()).spawn(move || listen(&shared, i, &tx, last));
        }
        Self { shared }
    }

    /// Every universe heard so far, as it is now (None before anything was heard).
    pub fn frame(&self) -> Option<BTreeMap<u16, [u8; 512]>> {
        self.shared.frame.lock().ok().filter(|f| !f.is_empty()).map(|f| f.clone())
    }

    /// DMX packets heard so far.
    pub fn packets(&self) -> u64 {
        self.shared.packets.load(Ordering::Relaxed)
    }

    /// A line for each port: what it hears, or why it can't listen.
    pub fn status(&self) -> Vec<String> {
        PORTS.iter().zip(&self.shared.ports).filter_map(|((port, name), p)| p.lock().ok().map(|p| port_words(name, *port, &p))).collect()
    }

    /// A port that's been open for a while with nothing heard on either: a firewall may be why.
    pub fn silent_port(&self) -> Option<u16> {
        if self.packets() > 0 {
            return None;
        }
        PORTS.iter().zip(&self.shared.ports).find(|(_, p)| p.lock().is_ok_and(|p| p.open.is_some_and(|t| t.elapsed() > SILENT_AFTER))).map(|((port, _), _)| *port)
    }
}

impl Drop for DmxListener {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn port_words(name: &str, port: u16, p: &Port) -> String {
    if let Some(why) = &p.busy {
        return format!("{name} port {port}: {why}");
    }
    if p.open.is_none() {
        return format!("{name}: opening port {port}");
    }
    let joined = if p.joined.is_empty() { String::new() } else { format!(", {}", p.joined) };
    if p.heard.is_empty() {
        return format!("{name} on udp/{port}{joined}: nothing heard yet");
    }
    let mut list: Vec<String> = p.heard.iter().take(6).map(u16::to_string).collect();
    if p.heard.len() > 6 {
        list.push(format!("+{}", p.heard.len() - 6));
    }
    format!("{name} on udp/{port}{joined}: hearing universe {}", list.join(", "))
}

/// Opens port `i`, however long that takes. None = told to stop.
fn open_port(shared: &Shared, i: usize) -> Option<UdpSocket> {
    let (port, _) = PORTS[i];
    let since = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) {
        match UdpSocket::bind((crate::net_util::listen_on(), port)) {
            Ok(s) => {
                if let Ok(mut p) = shared.ports[i].lock() {
                    p.busy = None;
                    p.open = Some(Instant::now());
                }
                return Some(s);
            }
            Err(_) if since.elapsed() < LETTING_GO => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                let why = match crate::firewall::port_owner(port) {
                    Some(app) => format!("{app} is using it. Phosphor listens as soon as it's free"),
                    None if e.kind() == std::io::ErrorKind::AddrInUse => "another program is using it. Phosphor listens as soon as it's free".to_string(),
                    None => format!("can't be opened ({e})"),
                };
                if let Ok(mut p) = shared.ports[i].lock() {
                    p.busy = Some(why);
                }
                for _ in 0..5 {
                    if !shared.stop.load(Ordering::Relaxed) {
                        std::thread::sleep(TICK);
                    }
                }
            }
        }
    }
    None
}

fn listen(shared: &Shared, i: usize, tx: &std::sync::mpsc::Sender<crate::control::Incoming>, last: u16) {
    let Some(sock) = open_port(shared, i) else { return };
    let _ = sock.set_read_timeout(Some(TICK));
    let sacn = PORTS[i].0 == SACN_PORT;
    let mut adapters: Option<Vec<Ipv4Addr>> = None;
    let mut looked = Instant::now();
    let mut was: BTreeMap<u16, [u8; 512]> = BTreeMap::new();
    let mut buf = [0u8; 700];
    while !shared.stop.load(Ordering::Relaxed) {
        if sacn && (adapters.is_none() || looked.elapsed() > ADAPTERS_EVERY) {
            looked = Instant::now();
            let now: Vec<Ipv4Addr> = crate::net_adapters::ipv4().into_iter().map(|a| a.ip).collect();
            if adapters.as_ref() != Some(&now) {
                let joined = join_sacn(&sock, last, &now);
                if let Ok(mut p) = shared.ports[i].lock() {
                    p.joined = joined;
                }
                adapters = Some(now);
            }
        }
        let (n, from) = match sock.recv_from(&mut buf) {
            Ok(got) => got,
            Err(e) => {
                // (An error that isn't "nothing yet" could come back at once every time: never spin on it.)
                if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                continue;
            }
        };
        if from.port() == OWN_PORT.load(Ordering::Relaxed) {
            continue;
        }
        let Some((universe, slots)) = parse_dmx(&buf[..n]) else { continue };
        shared.packets.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut f) = shared.frame.lock() {
            f.entry(universe).or_insert([0; 512])[..slots.len()].copy_from_slice(slots);
        }
        // The first packet of a universe only sets where things are; changes after that are input.
        let fresh = !was.contains_key(&universe);
        let prev = was.entry(universe).or_insert([0; 512]);
        for (c, v) in slots.iter().enumerate() {
            if *v != prev[c] && !fresh {
                let source = phosphor_engine::ControlSource::Dmx { universe, channel: c as u16 + 1 };
                if tx.send(crate::control::Incoming { source, value: f32::from(*v) / 255.0 }).is_err() {
                    return;
                }
            }
            prev[c] = *v;
        }
        if fresh && let Ok(mut p) = shared.ports[i].lock() {
            p.heard.insert(universe);
        }
    }
}

/// Joins sACN universes 1..=`last` on every IPv4 adapter (a rig on its own network as well as the Wi-Fi), or on the
/// default one when there are none listed. Says what's joined (a system may refuse some: Linux allows 20 groups a
/// socket unless raised). One joined already (the adapters changed) stays joined.
fn join_sacn(s: &UdpSocket, last: u16, adapters: &[Ipv4Addr]) -> String {
    let last = last.clamp(1, crate::control::DMX_IN_MAX_UNIVERSES);
    let on = if adapters.is_empty() { &[Ipv4Addr::UNSPECIFIED][..] } else { adapters };
    let mut refused = 0usize;
    for ip in on {
        for u in 1..=last {
            // (Joined already = "in use" on Windows, macOS and Linux.)
            refused += usize::from(s.join_multicast_v4(&Ipv4Addr::new(239, 255, (u >> 8) as u8, u as u8), ip).is_err_and(|e| e.kind() != std::io::ErrorKind::AddrInUse));
        }
    }
    let mut out = format!("universes 1\u{2013}{last} on {} adapter{}", on.len(), if on.len() == 1 { "" } else { "s" });
    if refused > 0 {
        out = format!("{out} ({refused} of {} refused by the system)", on.len() * last as usize);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dmx::{artnet_packet, sacn_packet};

    /// One test at a time on the real ports.
    static TURN: Mutex<()> = Mutex::new(());

    fn wait(what: &str, mut ok: impl FnMut() -> bool) {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(5), "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Both ports are free on this computer (another lighting program may hold them).
    fn free() -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(2) {
            if PORTS.iter().all(|(p, _)| UdpSocket::bind((crate::net_util::listen_on(), *p)).is_ok()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn send(packet: &[u8], port: u16) {
        UdpSocket::bind("127.0.0.1:0").unwrap().send_to(packet, ("127.0.0.1", port)).unwrap();
    }

    /// Unicast Art-Net and sACN: a fader that moves is controller input, the first packet isn't.
    #[test]
    fn a_desk_fader_becomes_controller_input() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        if !free() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = DmxListener::start(tx, 32);
        wait("both ports open", || listener.status().join(" ").matches("nothing heard yet").count() == 2);
        for (universe, port) in [(2u16, ARTNET_PORT), (3, SACN_PORT)] {
            let packet = |v: u8| {
                let mut data = [0u8; 512];
                data[4] = v;
                if port == ARTNET_PORT { artnet_packet(universe, 1, &data) } else { sacn_packet(&[9; 16], universe, 1, &data) }
            };
            // (Sent again and again, as a desk does: UDP may lose a packet, and this test sent each only once. It
            // failed once on GitHub's Linux, 2026-12-27, the way it fails when that packet is lost.)
            wait("the universe is heard", || {
                send(&packet(10), port);
                listener.status().join(" ").contains(&format!("hearing universe {universe}"))
            });
            // (A lighting network on this computer's other adapters may be heard too.)
            let want = phosphor_engine::ControlSource::Dmx { universe, channel: 5 };
            let mut got = None;
            wait("the fader arrives", || {
                send(&packet(255), port);
                got = rx.try_iter().find(|m| m.source == want);
                got.is_some()
            });
            let got = got.unwrap();
            assert_eq!(got.value, 1.0, "the first packet only says where the faders are");
        }
        assert!(listener.packets() >= 4 && listener.silent_port().is_none());
    }

    /// Ticket #470: listening again at once (another number of universes) opens the ports the last listener still holds.
    #[test]
    fn listening_again_at_once_gets_the_ports_back() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        if !free() {
            return;
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut listener = DmxListener::start(tx.clone(), 1);
        for last in 2..8 {
            wait("open", || listener.status().join(" ").matches("on udp/").count() == 2);
            drop(listener);
            listener = DmxListener::start(tx.clone(), last);
        }
        wait("open after the last change", || listener.status().join(" ").matches("on udp/").count() == 2 && listener.status().join(" ").contains("universes 1\u{2013}7"));
    }

    /// A port another program has: said, and listened to as soon as that program lets go.
    #[test]
    fn a_busy_port_is_opened_once_its_free() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        if !free() {
            return;
        }
        let other = UdpSocket::bind((crate::net_util::listen_on(), ARTNET_PORT)).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let listener = DmxListener::start(tx, 1);
        wait("it says so", || listener.status().join(" ").contains("Phosphor listens as soon as it's free"));
        assert!(listener.status().join(" ").contains("sACN on udp/5568"), "the other one works: {}", listener.status().join(" "));
        drop(other);
        wait("open", || listener.status().join(" ").contains("Art-Net on udp/6454"));
    }
}
