//! THE way a file comes from the internet by curl (updates, "From a link"): it goes on after a line that stops, and says
//! so plainly when it can't.

/// Seconds without one byte before a download is given up.
const STALLED: &str = if cfg!(test) { "2" } else { "15" };
/// Tries in a row that bring nothing new before it's called off.
const TRIES: u32 = 4;

/// Fetches `url` into `to` (written beside it as `.download` until it's whole), going on from what came before. `said` =
/// the bytes so far, a few times a second. A line that goes quiet or drops is tried again by itself, from where it
/// stopped. Blocking: a thread's job.
///
/// curl hands the bytes to Phosphor, which writes the file: when Phosphor quits halfway, curl ends with it. Before,
/// curl wrote the file and went on alone; the next Phosphor then found it in use, and every update failed
/// (2026-12-21). The file is locked while it's written, so two copies of Phosphor never write into one download.
pub fn to_file(protocols: &str, url: &str, to: &std::path::Path, size: Option<u64>, said: &dyn Fn(u64)) -> Result<(), String> {
    use std::io::{Read as _, Seek as _, Write as _};
    // (Not ".part": a curl left behind by 0.5.75 or older may still be writing that one.)
    let part = to.with_extension("download");
    let cannot = |e: std::io::Error| format!("Couldn't keep the download: {e}");
    let mut file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&part).map_err(cannot)?;
    if file.try_lock().is_err() {
        return Err("Another open Phosphor is downloading this file".into());
    }
    let mut run = |from: u64| -> Result<std::process::Output, String> {
        let mut cmd = crate::os::command("curl");
        cmd.args(["-L", "-f", "-s", "-S", "--proto", protocols, "--proto-redir", protocols]);
        // (Not one byte for so long: the network died without a word. It said "Downloading…" until Phosphor was closed.)
        cmd.args(["--connect-timeout", "15", "--speed-limit", "1", "--speed-time", STALLED]);
        if from > 0 {
            cmd.args(["-C", &from.to_string()]);
        }
        file.set_len(from).and_then(|_| file.seek(std::io::SeekFrom::Start(from))).map_err(cannot)?;
        let mut child = cmd.arg("--").arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().map_err(|e| format!("curl: {e}"))?;
        let mut bytes = child.stdout.take().ok_or("curl: no output")?;
        let (mut got, mut told, mut buf) = (from, None::<std::time::Instant>, vec![0u8; 256 * 1024]);
        loop {
            if told.is_none_or(|t| t.elapsed().as_millis() >= 300) {
                said(got);
                told = Some(std::time::Instant::now());
            }
            let step = bytes.read(&mut buf).and_then(|n| file.write_all(&buf[..n]).map(|_| n));
            match step {
                Ok(0) => break,
                Ok(n) => got += n as u64,
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(cannot(e));
                }
            }
        }
        child.wait_with_output().map_err(|e| e.to_string())
    };
    let have = || std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    // The size it should have (curl calls a part that's too long finished: it was unpacked, damaged).
    let whole = || size.is_none_or(|s| have() == s);
    // The network went, by curl's own numbers: what came so far is kept.
    let lost = |out: &std::process::Output| matches!(out.status.code(), Some(5 | 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56));
    let (mut idle, mut anew) = (0, false);
    let out = loop {
        let had = have();
        let out = run(had)?;
        if lost(&out) {
            // (Counted only while nothing new comes: a bad line that brings a bit each time gets there.)
            idle = if have() > had { 0 } else { idle + 1 };
            if idle < TRIES {
                std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 20 } else { 1000 }));
                continue;
            }
            return Err("Download failed: the internet connection keeps stopping".into());
        }
        // A part the server won't go on from (the file was replaced), or that didn't come out whole: once from the start.
        if had > 0 && !anew && !(out.status.success() && whole()) {
            anew = true;
            std::fs::OpenOptions::new().write(true).open(&part).and_then(|f| f.set_len(0)).map_err(cannot)?;
            continue;
        }
        break out;
    };
    if !out.status.success() {
        return Err(format!("Download failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if !whole() {
        return Err("Download failed: the file isn't complete".into());
    }
    drop(file);
    crate::update::when_free(|| std::fs::rename(&part, to)).map_err(cannot)
}

#[cfg(test)]
pub(crate) mod tests {
    /// A download starts, goes on from a part, starts again over a part that's no use, and is never written by two at once.
    #[test]
    fn a_download_goes_on_and_is_written_once() {
        use std::io::{BufRead as _, Write as _};
        let whole: Vec<u8> = (0..700_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/new.zip", server.local_addr().unwrap());
        let served = whole.clone();
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let mut out = stream.try_clone().unwrap();
                let from = std::io::BufReader::new(stream).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).filter_map(|l| l.to_lowercase().strip_prefix("range: bytes=")?.trim_end_matches('-').parse::<usize>().ok()).last();
                let _ = match from {
                    Some(f) if f >= served.len() => write!(out, "HTTP/1.1 416 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    Some(f) => write!(out, "HTTP/1.1 206 Part\r\nContent-Length: {}\r\nContent-Range: bytes {f}-{}/{}\r\nConnection: close\r\n\r\n", served.len() - f, served.len() - 1, served.len()).and_then(|_| out.write_all(&served[f..])),
                    None => write!(out, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", served.len()).and_then(|_| out.write_all(&served)),
                };
            }
        });
        let dir = std::env::temp_dir().join(format!("phosphor-fetch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (to, part) = (dir.join("new.zip"), dir.join("new.download"));
        let get = || super::to_file("=http", &url, &to, Some(700_000), &|_| ());
        // Nothing yet; a third of it; all of it already; more than there is (two programs wrote into it).
        for start in [0, 233_333, 700_000, 700_123] {
            let mut had = whole.clone();
            had.resize(start, 1);
            std::fs::write(&part, &had).unwrap();
            get().unwrap();
            assert!(std::fs::read(&to).unwrap() == whole, "from {start} bytes");
            assert!(!part.exists());
            std::fs::remove_file(&to).unwrap();
        }
        // Another Phosphor is at it: this one leaves the file alone.
        let other = std::fs::File::create(&part).unwrap();
        other.lock().unwrap();
        assert!(get().unwrap_err().contains("Another open Phosphor"));
        drop(other);
        // (A program another test starts at this moment holds a copy of the lock until it runs: a second go.)
        let mut end = get();
        for _ in 0..50 {
            if !end.as_ref().is_err_and(|e| e.contains("Another open")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            end = get();
        }
        end.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A server that sends `each` bytes a time from where it's asked, then keeps the line open and says no more.
    pub(crate) fn stalling(size: usize, each: usize) -> String {
        use std::io::{BufRead as _, Write as _};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/new.zip", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            for mut s in server.incoming().flatten() {
                let from = std::io::BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).filter_map(|l| l.to_lowercase().strip_prefix("range: bytes=")?.trim_end_matches('-').parse::<usize>().ok()).last().unwrap_or(0);
                let code = if from == 0 { "200 OK".into() } else { format!("206 Part\r\nContent-Range: bytes {from}-{}/{size}", size - 1) };
                let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\n\r\n", size - from).and_then(|_| s.write_all(&vec![7; each.min(size - from)]));
                kept.push(s);
            }
        });
        url
    }

    /// The line goes quiet again and again: the download goes on by itself until it's whole.
    #[test]
    fn a_download_that_stalls_goes_on_by_itself() {
        let dir = std::env::temp_dir().join(format!("phosphor-stall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let to = dir.join("new.zip");
        super::to_file("=http", &stalling(1000, 400), &to, None, &|_| ()).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), [7; 1000]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nothing comes at all: it ends with a word, and keeps what it had.
    #[test]
    fn a_dead_line_is_said_and_keeps_its_part() {
        let dir = std::env::temp_dir().join(format!("phosphor-dead-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (to, part) = (dir.join("new.zip"), dir.join("new.download"));
        std::fs::write(&part, [7; 100]).unwrap();
        let from = std::time::Instant::now();
        let end = super::to_file("=http", &stalling(1000, 0), &to, Some(1000), &|_| ());
        assert_eq!(end.unwrap_err(), "Download failed: the internet connection keeps stopping");
        assert!(from.elapsed().as_secs() < 30);
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 100, "kept for the next try");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
