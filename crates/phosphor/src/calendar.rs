//! Calendar schedules (MadMapper's Calendar Scheduler): an `.ics` file's events start the cues with the same name.
//! Events can repeat daily, weekly, monthly or yearly (RRULE FREQ, INTERVAL, BYDAY for weeks, UNTIL, COUNT), and single
//! days can be taken out or moved (EXDATE, RECURRENCE-ID). Times are compared as local wall-clock seconds; a time ending
//! in Z (UTC) is moved to local time.

/// One event: when it first starts (local wall-clock seconds since 1970), its title, how it repeats.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub start: i64,
    pub title: String,
    pub repeat: Repeat,
    /// Every so many days / weeks / months / years (1 = each).
    pub every: i64,
    /// Repeats stop after this (local seconds), if set.
    pub until: Option<i64>,
    /// Only so many times, if set.
    pub count: Option<i64>,
    /// Single times taken out, called off or moved (local seconds).
    pub skip: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Repeat {
    Once,
    Daily,
    /// On these weekdays (0 = Sunday); empty = the start's own weekday.
    Weekly(Vec<u8>),
    /// On the start's day of the month.
    Monthly,
    /// On the start's date.
    Yearly,
}

/// Days since 1970-01-01 for a date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Days since 1970-01-01 → year, month, day (the other way round).
pub(crate) fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

fn weekday(days: i64) -> u8 {
    // 1970-01-01 was a Thursday.
    (days + 4).rem_euclid(7) as u8
}

/// "20261022T180000" / "20261022T180000Z" → seconds since 1970 (as written: local, or UTC when it ends in Z).
fn parse_time(v: &str, utc_offset: i64) -> Option<i64> {
    let v = v.trim();
    let (date, time) = v.split_once('T').unwrap_or((v, "000000"));
    if date.len() < 8 {
        return None;
    }
    // (By `get`: a damaged file may hold any letters here.)
    let num = |s: Option<&str>| s?.parse::<i64>().ok();
    let days = days_from_civil(num(date.get(0..4))?, num(date.get(4..6))?, num(date.get(6..8))?);
    let t = time.trim_end_matches('Z');
    let secs = if t.len() >= 6 { num(t.get(0..2))? * 3600 + num(t.get(2..4))? * 60 + num(t.get(4..6))? } else { 0 };
    let at = days * 86_400 + secs;
    Some(if time.ends_with('Z') { at + utc_offset } else { at })
}

/// "20261224T191240" (UTC) → seconds since 1970.
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn utc_seconds(v: &str) -> Option<i64> {
    parse_time(v, 0)
}

/// The events of an .ics file on disk (`parse`); an error when the file can't be read right now.
pub fn read(path: &std::path::Path, utc_offset: i64) -> std::io::Result<Vec<Event>> {
    Ok(parse(&String::from_utf8_lossy(&std::fs::read(path)?), utc_offset))
}

/// What a VEVENT said, until its END.
#[derive(Default)]
struct Raw {
    start: Option<i64>,
    title: String,
    rule: String,
    uid: String,
    /// The time this one stands for: a single day of a repeating event that was changed.
    instead_of: Option<String>,
    skip: Vec<String>,
    cancelled: bool,
}

/// The events in an .ics file. `utc_offset` = local time minus UTC, in seconds (for times written in UTC).
pub fn parse(text: &str, utc_offset: i64) -> Vec<Event> {
    // Long lines are folded: a line starting with a space continues the one before.
    let mut lines: Vec<String> = Vec::new();
    for l in text.lines() {
        match (l.starts_with([' ', '\t']), lines.last_mut()) {
            (true, Some(last)) => last.push_str(&l[1..]),
            _ => lines.push(l.trim_end_matches('\r').to_string()),
        }
    }
    let mut raws: Vec<Raw> = Vec::new();
    let mut cur: Option<Raw> = None;
    for l in &lines {
        let Some((key, value)) = l.split_once(':') else { continue };
        let name = key.split(';').next().unwrap_or("");
        match (name, cur.as_mut()) {
            ("BEGIN", _) if value == "VEVENT" => cur = Some(Raw::default()),
            ("END", Some(_)) if value == "VEVENT" => raws.extend(cur.take()),
            // All-day events (VALUE=DATE) have no time to start a cue at: skipped.
            ("DTSTART", Some(e)) if !key.contains("VALUE=DATE") || key.contains("DATE-TIME") => e.start = parse_time(value, utc_offset),
            ("SUMMARY", Some(e)) => e.title = value.replace("\\,", ",").replace("\\;", ";").trim().to_string(),
            ("RRULE", Some(e)) => e.rule = value.to_string(),
            ("UID", Some(e)) => e.uid = value.to_string(),
            ("RECURRENCE-ID", Some(e)) => e.instead_of = Some(value.to_string()),
            ("EXDATE", Some(e)) => e.skip.extend(value.split(',').map(str::to_string)),
            ("STATUS", Some(e)) => e.cancelled = value.trim().eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }
    raws.iter()
        .filter(|r| !r.cancelled && !r.title.is_empty())
        .filter_map(|r| {
            let start = r.start?;
            let part = |k: &str| r.rule.split(';').find_map(|p| p.strip_prefix(k));
            let number = |k: &str| part(k).and_then(|n| n.trim().parse::<i64>().ok()).filter(|n| *n > 0);
            let by_day = part("BYDAY=");
            let repeat = match part("FREQ=") {
                Some("DAILY") => Repeat::Daily,
                Some("WEEKLY") => Repeat::Weekly(by_day.map_or(Vec::new(), |d| {
                    d.split(',').filter_map(|w| ["SU", "MO", "TU", "WE", "TH", "FR", "SA"].iter().position(|x| w.ends_with(x)).map(|i| i as u8)).collect()
                })),
                // ("The last Saturday" isn't understood: such an event starts once, on its own day.)
                Some("MONTHLY") if by_day.is_none() => Repeat::Monthly,
                Some("YEARLY") if by_day.is_none() => Repeat::Yearly,
                _ => Repeat::Once,
            };
            // A day without a time: all of it for the end, the event's own time for a day taken out.
            let until = part("UNTIL=").and_then(|u| Some(parse_time(u, utc_offset)? + if u.contains('T') { 0 } else { 86_399 }));
            let skipped = |v: &String| Some(parse_time(v, utc_offset)? + if v.contains('T') { 0 } else { start.rem_euclid(86_400) });
            let mut skip: Vec<i64> = r.skip.iter().filter_map(skipped).collect();
            if r.instead_of.is_none() && !r.uid.is_empty() {
                skip.extend(raws.iter().filter(|o| o.uid == r.uid).filter_map(|o| skipped(o.instead_of.as_ref()?)));
            }
            Some(Event { start, title: r.title.clone(), repeat, every: number("INTERVAL=").unwrap_or(1), until, count: number("COUNT="), skip })
        })
        .collect()
}

impl Event {
    /// Does it start in (`prev`, `now`] (local seconds)? Repeats are checked for today and yesterday.
    pub fn starts_between(&self, prev: i64, now: i64) -> bool {
        let tod = self.start.rem_euclid(86_400);
        let today = now.div_euclid(86_400);
        [today, today - 1].iter().any(|day| {
            let t = day * 86_400 + tod;
            t > prev && t <= now && self.until.is_none_or(|u| t <= u) && self.on(*day) && !self.skip.contains(&t) && self.count.is_none_or(|n| self.times_until(*day) <= n)
        })
    }

    /// Is this one of its days (days since 1970)?
    fn on(&self, day: i64) -> bool {
        let first = self.start.div_euclid(86_400);
        let (y, m, d) = civil_from_days(day);
        let (y0, m0, d0) = civil_from_days(first);
        let nth = |n: i64| n % self.every == 0;
        // (Weeks start on Monday; day 0 was a Thursday.)
        let week = |day: i64| (day + 3).div_euclid(7);
        day >= first
            && match &self.repeat {
                Repeat::Once => day == first,
                Repeat::Daily => nth(day - first),
                Repeat::Weekly(days) => nth(week(day) - week(first)) && if days.is_empty() { weekday(day) == weekday(first) } else { days.contains(&weekday(day)) },
                Repeat::Monthly => d == d0 && nth((y - y0) * 12 + m - m0),
                Repeat::Yearly => (m, d) == (m0, d0) && nth(y - y0),
            }
    }

    /// How many of its days have come up to and with `day`.
    fn times_until(&self, day: i64) -> i64 {
        (self.start.div_euclid(86_400)..=day).filter(|d| self.on(*d)).count() as i64
    }
}

/// Now as local wall-clock seconds since 1970, and the local offset from UTC (seconds; up to 14 hours in the Pacific).
#[cfg(not(target_arch = "wasm32"))]
pub fn local_now() -> (i64, i64) {
    let utc = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let offset = offset_at(utc);
    (utc + offset, offset)
}

/// Local time minus UTC now (`utc` = now).
#[cfg(windows)]
fn offset_at(utc: i64) -> i64 {
    // SAFETY: GetLocalTime only fills the struct we pass.
    let t = unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    let local = days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86_400 + t.wHour as i64 * 3600 + t.wMinute as i64 * 60 + t.wSecond as i64;
    // (Whole minutes: the second may have turned between the two clocks.)
    (local - utc + 30).div_euclid(60) * 60
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn offset_at(utc: i64) -> i64 {
    // SAFETY: localtime_r fills the struct we own.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let t = utc as libc::time_t;
        if libc::localtime_r(&t, &mut tm).is_null() { 0 } else { tm.tm_gmtoff as i64 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICS: &str = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20261022T180000\r\nSUMMARY:Lights up\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;TZID=Europe/Paris:20261023T020000\r\nSUMMARY:Night\r\n  mode\r\nRRULE:FREQ=WEEKLY;BYDAY=FR,SA\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART:20261024T120000Z\r\nSUMMARY:Noon UTC\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20261025\r\nSUMMARY:All day\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn events_and_repeats() {
        let ev = parse(ICS, 3600);
        assert_eq!(ev.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), vec!["Lights up", "Night mode", "Noon UTC"], "folded title; all-day skipped");
        let at = |d: i64, h: i64| days_from_civil(2026, 10, d) * 86_400 + h * 3600;
        // Daily at 18:00 from the 22nd: fires on the 25th as it passes 18:00, not before the start date.
        assert!(ev[0].starts_between(at(25, 18) - 1, at(25, 18)));
        assert!(!ev[0].starts_between(at(21, 18) - 1, at(21, 18)));
        // Weekly Fri / Sat at 02:00: the 23rd is a Friday, the 25th a Sunday.
        assert_eq!(weekday(days_from_civil(2026, 10, 23)), 5);
        assert!(ev[1].starts_between(at(24, 2) - 5, at(24, 2)), "Saturday");
        assert!(!ev[1].starts_between(at(25, 2) - 5, at(25, 2)), "not Sunday");
        // 12:00 UTC at UTC+1 = 13:00 local.
        assert!(ev[2].starts_between(at(24, 13) - 1, at(24, 13)));
    }

    /// Do the events start at this time on this day?
    fn starts(events: &[Event], y: i64, m: i64, d: i64, h: i64) -> Vec<&str> {
        let t = days_from_civil(y, m, d) * 86_400 + h * 3600;
        events.iter().filter(|e| e.starts_between(t - 1, t)).map(|e| e.title.as_str()).collect()
    }

    fn event(lines: &str) -> Vec<Event> {
        parse(&format!("BEGIN:VEVENT\nSUMMARY:Cue\n{lines}\nEND:VEVENT\n"), 0)
    }

    #[test]
    fn a_yearly_event_runs_every_year() {
        let ev = event("DTSTART:20230101T000000\nRRULE:FREQ=YEARLY");
        assert_eq!(starts(&ev, 2027, 1, 1, 0).len(), 1, "midnight on January 1");
        assert!(starts(&ev, 2027, 1, 2, 0).is_empty());
        assert!(starts(&ev, 2022, 1, 1, 0).is_empty(), "not before it began");
        let ev = event("DTSTART:20261031T220000\nRRULE:FREQ=MONTHLY");
        assert_eq!(starts(&ev, 2026, 12, 31, 22).len(), 1);
        assert!(starts(&ev, 2026, 12, 30, 22).is_empty());
        let ev = event("DTSTART:20261031T220000\nRRULE:FREQ=MONTHLY;BYDAY=-1SA");
        assert!(starts(&ev, 2026, 12, 31, 22).is_empty(), "the last Saturday isn't the 31st: only its own day");
    }

    #[test]
    fn until_a_day_means_that_day_too() {
        let ev = event("DTSTART:20261201T200000\nRRULE:FREQ=DAILY;UNTIL=20261231");
        assert_eq!(starts(&ev, 2026, 12, 31, 20).len(), 1);
        assert!(starts(&ev, 2027, 1, 1, 20).is_empty());
    }

    #[test]
    fn every_second_time_and_so_many_times() {
        let ev = event("DTSTART:20261230T200000\nRRULE:FREQ=DAILY;INTERVAL=2");
        assert!(starts(&ev, 2026, 12, 31, 20).is_empty());
        assert_eq!(starts(&ev, 2027, 1, 1, 20).len(), 1);
        // Thursdays every other week, over the new year (weeks start on Monday).
        let ev = event("DTSTART:20261224T200000\nRRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=TH");
        assert!(starts(&ev, 2026, 12, 31, 20).is_empty());
        assert_eq!(starts(&ev, 2027, 1, 7, 20).len(), 1);
        let ev = event("DTSTART:20261229T200000\nRRULE:FREQ=DAILY;COUNT=2");
        assert_eq!(starts(&ev, 2026, 12, 30, 20).len(), 1);
        assert!(starts(&ev, 2026, 12, 31, 20).is_empty());
    }

    #[test]
    fn a_day_taken_out_or_moved_doesnt_run_at_the_old_time() {
        let ev = event("DTSTART:20261201T200000\nRRULE:FREQ=DAILY\nEXDATE;TZID=Europe/Paris:20261224T200000,20261231T200000");
        assert!(starts(&ev, 2026, 12, 31, 20).is_empty());
        assert_eq!(starts(&ev, 2026, 12, 30, 20).len(), 1);
        let moved = "BEGIN:VEVENT\nUID:a1\nSUMMARY:Doors\nDTSTART:20261201T200000\nRRULE:FREQ=DAILY\nEND:VEVENT\n\
            BEGIN:VEVENT\nUID:a1\nRECURRENCE-ID:20261231T200000\nSUMMARY:Doors\nDTSTART:20261231T210000\nEND:VEVENT\n\
            BEGIN:VEVENT\nUID:a1\nRECURRENCE-ID:20261225T200000\nSTATUS:CANCELLED\nSUMMARY:Doors\nDTSTART:20261225T200000\nEND:VEVENT\n";
        let ev = parse(moved, 0);
        assert!(starts(&ev, 2026, 12, 31, 20).is_empty());
        assert_eq!(starts(&ev, 2026, 12, 31, 21), ["Doors"]);
        assert!(starts(&ev, 2026, 12, 25, 20).is_empty(), "called off");
        assert_eq!(starts(&ev, 2026, 12, 30, 20), ["Doors"]);
    }

    /// New Zealand is 13 hours ahead in summer: taken for 11 behind, its events ran a day late.
    /// (Run again as a program of its own, with the time zone set.)
    #[test]
    #[cfg(unix)]
    fn the_date_is_right_far_ahead_of_utc() {
        if let Ok(want) = std::env::var("PHOSPHOR_TEST_OFFSET") {
            assert_eq!(local_now().1, want.parse::<i64>().unwrap());
            return;
        }
        for (zone, hours) in [("NZDT-13", 13), ("LINT-14", 14), ("CST6", -6), ("AOE12", -12)] {
            let ok = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "calendar::tests::the_date_is_right_far_ahead_of_utc"])
                .env("TZ", zone)
                .env("PHOSPHOR_TEST_OFFSET", (hours * 3600).to_string())
                .output()
                .unwrap();
            assert!(ok.status.success(), "{zone}: {}", String::from_utf8_lossy(&ok.stdout));
        }
    }
}
