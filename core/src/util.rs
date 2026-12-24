use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Server clock minus phone clock, in ms. The server compares timestamps when it merges
/// progress, so a phone with a slow clock would otherwise have its listening ignored.
pub static CLOCK_SKEW_MS: AtomicI64 = AtomicI64::new(0);
/// Local time zone offset, set by the platform layer.
pub static TZ_OFFSET_SECS: AtomicI64 = AtomicI64::new(0);

/// True when running on a computer rather than a phone.
pub static PC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Words written for a phone, put right for a computer.
pub fn dev(s: &str) -> String { if PC.load(Ordering::Relaxed) { s.replace("phone", "computer").replace("Android", "The computer") } else { s.into() } }

pub fn local_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
/// Now, in the server's clock.
pub fn now_ms() -> i64 {
    local_ms() + CLOCK_SKEW_MS.load(Ordering::Relaxed)
}
pub fn uuid() -> String {
    // Single sign-on's secrets come from here too, so it must be the system's own strong randomness.
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system has no random numbers");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}
/// (year, month, day, weekday 0=Sunday, hour, minute) in local time.
pub fn civil(ms: i64) -> (i64, u32, u32, usize, u32, u32) {
    let s = ms.div_euclid(1000) + TZ_OFFSET_SECS.load(Ordering::Relaxed);
    let days = s.div_euclid(86400);
    let sod = s.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + (m <= 2) as i64;
    (y, m, d, (days + 4).rem_euclid(7) as usize, (sod / 3600) as u32, (sod % 3600 / 60) as u32)
}
pub const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

pub fn ymd(ms: i64) -> String {
    let c = civil(ms);
    format!("{:04}-{:02}-{:02}", c.0, c.1, c.2)
}
pub fn hhmm(ms: i64) -> String {
    let c = civil(ms);
    format!("{:02}:{:02}", c.4, c.5)
}
/// "Today, 07:42", "Yesterday, 18:10", "Monday, 09:00", "3 Dec 2026"
pub fn when(ms: i64) -> String {
    let day = |m: i64| (m.div_euclid(1000) + TZ_OFFSET_SECS.load(Ordering::Relaxed)).div_euclid(86400);
    let c = civil(ms);
    match day(now_ms()) - day(ms) {
        0 => format!("Today, {}", hhmm(ms)),
        1 => format!("Yesterday, {}", hhmm(ms)),
        2..=6 => format!("{}, {}", DAYS[c.3], hhmm(ms)),
        _ => format!("{} {} {}", c.2, MONTHS[c.1 as usize - 1], c.0),
    }
}
/// 1:22:24
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.) as i64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}
/// "1 h 36 min", "17 min", "40 s"
pub fn human(secs: f64) -> String {
    let s = secs.max(0.).round() as i64;
    let m = (s + 30) / 60;
    if s < 60 { format!("{s} s") } else if m < 60 { format!("{m} min") } else { format!("{} h {} min", m / 60, m % 60) }
}
pub fn bytes(n: u64) -> String {
    if n >= 1 << 30 { format!("{:.1} GB", n as f64 / (1u64 << 30) as f64) } else if n >= 1 << 20 { format!("{} MB", (n + (1 << 19)) >> 20) } else { format!("{} KB", (n + 1023) >> 10) }
}
pub fn esc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}
/// Descriptions arrive as HTML from Audible. Reduce them to readable plain text.
pub fn plain(html: &str) -> String {
    let mut o = String::with_capacity(html.len());
    let mut tag: Option<String> = None;
    for c in html.chars() {
        match (&mut tag, c) {
            (None, '<') => tag = Some(String::new()),
            (Some(t), '>') => {
                let t = t.trim_start_matches('/').to_ascii_lowercase();
                if t.starts_with('p') || t.starts_with("br") || t.starts_with("li") || t.starts_with("div") {
                    if !o.is_empty() && !o.ends_with("\n") { o.push('\n') }
                }
                tag = None;
            }
            (Some(t), c) => t.push(c),
            (None, c) => o.push(c),
        }
    }
    for (a, b) in [("&nbsp;", " "), ("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&rsquo;", "’"), ("&lsquo;", "‘"), ("&ldquo;", "“"), ("&rdquo;", "”"), ("&mdash;", "—"), ("&ndash;", "–"), ("&hellip;", "…"), ("&amp;", "&")] {
        if o.contains(a) { o = o.replace(a, b) }
    }
    o.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        assert_eq!(ymd(1798012775164), "2026-12-23");
        assert_eq!(DAYS[civil(1798012775164).3], "Wednesday");
        assert_eq!(ymd(951782400000), "2000-02-29");
        assert_eq!(clock(4944.), "1:22:24");
        assert_eq!(human(5760.), "1 h 36 min");
        assert_eq!(plain("<p>A &amp; B</p><p>C<br>D</p>"), "A & B\nC\nD");
        assert_eq!(uuid().len(), 36);
    }
}
