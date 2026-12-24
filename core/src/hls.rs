//! Plays audio the phone can't decode by having the server convert it on the fly.
use crate::api::{Api, Err as ApiErr};
use serde_json::json;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::Arc;
use std::time::Duration;

/// Length of every piece the server cuts, in seconds.
pub const PIECE: f64 = 6.;
/// One conversion running on the server. Dropping it tells the server to stop.
pub struct Conversion { api: Arc<Api>, id: String, base: String, pieces: usize }
impl Conversion {
    pub fn start(api: Arc<Api>, item: &str, ep: &str, device: &str) -> Result<Arc<Self>, String> {
        let p = if ep.is_empty() { format!("/api/items/{item}/play") } else { format!("/api/items/{item}/play/{ep}") };
        let v = api.post(&p, json!({"deviceInfo": {"deviceId": format!("{device}-convert"), "clientName": "RustyAudiobooks"}, "mediaPlayer": "RustyAudiobooks", "forceTranscode": true, "supportedMimeTypes": []})).map_err(|e| e.to_string())?;
        let (id, url) = (v["id"].as_str().unwrap_or("").to_string(), v["audioTracks"][0]["contentUrl"].as_str().unwrap_or("").to_string());
        let base = url.strip_suffix("output.m3u8").ok_or("The server couldn't convert this book.")?.to_string();
        Ok(Arc::new(Self { api, id, base, pieces: (v["duration"].as_f64().unwrap_or(0.) / PIECE).ceil() as usize }))
    }
    fn piece(&self, n: usize, stop: &AtomicBool) -> Result<Vec<u8>, String> {
        // The server may still be working on this piece, or restarting nearer to it.
        for t in 0..80 {
            if stop.load(Ordering::Relaxed) { return Err("interrupted".into()) }
            match self.api.bytes(&format!("{}output-{n}.ts", self.base), 32 << 20) { Ok(b) if !b.is_empty() => return Ok(b), Ok(_) | Err(ApiErr::Http(404, _)) => (), Err(e) if t > 3 => return Err(e.to_string()), Err(_) => () }
            std::thread::sleep(Duration::from_millis(if t < 10 { 250 } else { 600 }));
        }
        Err("The server couldn't convert this book. Its log will say why.".into())
    }
}
impl Drop for Conversion { fn drop(&mut self) { let (a, p) = (self.api.clone(), format!("/api/session/{}/close", self.id)); std::thread::spawn(move || { let _ = a.post(&p, json!({})); }); } }

pub struct HlsSource { /** the stream's own time for its first sound, once known */ pub first: Arc<std::sync::Mutex<Option<f64>>>, rx: std::sync::Mutex<Receiver<Result<Vec<u8>, String>>>, cur: Vec<u8>, at: usize, pos: u64, stop: Arc<AtomicBool>, interrupt: Arc<AtomicBool>, waiting: Arc<AtomicBool> }
impl HlsSource {
    pub fn open(c: Arc<Conversion>, first: usize, interrupt: Arc<AtomicBool>, waiting: Arc<AtomicBool>) -> Self {
        let (tx, rx) = sync_channel(10); let stop = Arc::new(AtomicBool::new(false)); let s2 = stop.clone(); let first_at = Arc::new(std::sync::Mutex::new(None)); let f2 = first_at.clone();
        std::thread::Builder::new().name("convert".into()).stack_size(256 * 1024).spawn(move || {
            let mut pid = None;
            for n in first..c.pieces.max(first + 1) {
                let r = c.piece(n, &s2).map(|b| { let (d, t) = adts(&b, &mut pid); if n == first { *f2.lock().unwrap() = t } d }); let bad = r.is_err();
                if tx.send(r).is_err() || bad { return }
            }
        }).ok();
        Self { first: first_at, rx: std::sync::Mutex::new(rx), cur: vec![], at: 0, pos: 0, stop, interrupt, waiting }
    }
}
impl Drop for HlsSource { fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed) } }
impl Read for HlsSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.cur.len() {
            if self.interrupt.load(Ordering::Relaxed) { return Err(io::Error::other("interrupted")) }
            match self.rx.lock().unwrap().recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(b)) => { self.waiting.store(false, Ordering::Relaxed); self.cur = b; self.at = 0 }
                Ok(Err(e)) => { self.waiting.store(false, Ordering::Relaxed); return Err(io::Error::other(e)) }
                Err(RecvTimeoutError::Timeout) => self.waiting.store(true, Ordering::Relaxed),
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
        let n = out.len().min(self.cur.len() - self.at);
        out[..n].copy_from_slice(&self.cur[self.at..self.at + n]); self.at += n; self.pos += n as u64; Ok(n)
    }
}
impl Seek for HlsSource { fn seek(&mut self, _: SeekFrom) -> io::Result<u64> { Err(io::ErrorKind::Unsupported.into()) } }
impl symphonia::core::io::MediaSource for HlsSource { fn is_seekable(&self) -> bool { false } fn byte_len(&self) -> Option<u64> { None } }

/// Takes the AAC stream out of an MPEG transport stream.
pub fn adts(ts: &[u8], pid: &mut Option<u16>) -> (Vec<u8>, Option<f64>) {
    let mut out = Vec::with_capacity(ts.len()); let (mut pmt, mut first) = (None, None);
    for p in ts.chunks_exact(188) {
        if p[0] != 0x47 { continue }
        let (id, start, afc) = ((p[1] as u16 & 0x1f) << 8 | p[2] as u16, p[1] & 0x40 != 0, p[3] >> 4 & 3);
        if afc & 1 == 0 { continue }
        let at = if afc & 2 != 0 { 5 + p[4] as usize } else { 4 };
        if at >= 188 { continue }
        let d = &p[at..];
        if start && (id == 0 || Some(id) == pmt) {
            let s = d.get(1 + d[0] as usize..).unwrap_or(&[]); if s.len() < 12 { continue }
            let end = (3 + ((s[1] as usize & 0xf) << 8 | s[2] as usize)).min(s.len()).saturating_sub(4);
            if id == 0 { let mut i = 8; while i + 4 <= end { if (s[i], s[i + 1]) != (0, 0) { pmt = Some((s[i + 2] as u16 & 0x1f) << 8 | s[i + 3] as u16) } i += 4 } }
            else { let mut i = 12 + ((s[10] as usize & 0xf) << 8 | s[11] as usize); while i + 5 <= end { if s[i] == 0x0f { *pid = Some((s[i + 1] as u16 & 0x1f) << 8 | s[i + 2] as u16); break } i += 5 + ((s[i + 3] as usize & 0xf) << 8 | s[i + 4] as usize) } }
        } else if Some(id) == *pid {
            if start { if d.len() > 9 && d[..3] == [0, 0, 1] { if first.is_none() && d[7] & 0x80 != 0 && d.len() > 14 { let b = |i: usize| d[i] as u64; first = Some(((b(9) >> 1 & 7) << 30 | b(10) << 22 | (b(11) >> 1) << 15 | b(12) << 7 | b(13) >> 1) as f64 / 90_000.) } out.extend_from_slice(d.get(9 + d[8] as usize..).unwrap_or(&[])) } } else { out.extend_from_slice(d) }
        }
    }
    (out, first)
}
/// Where in the book a piece really starts. The server's pieces drift from their nominal places, but
/// their timestamps are true: ten seconds ahead, counted from the start of one of the book's files.
pub fn place(first: Option<f64>, n: usize, starts: &[f64]) -> f64 {
    let want = n as f64 * PIECE; let Some(t) = first else { return want };
    starts.iter().map(|s| s + t - 10.).filter(|x| (x - want).abs() < 8.).min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs())).unwrap_or(want).max(0.)
}

/// HE-AAC is ordinary AAC with an extra layer for the highest notes. This rewrites its description
/// so the ordinary part can be decoded, which for speech is nearly all there is to hear.
pub fn plain_aac(asc: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0usize;
    let mut bits = |n: usize| -> Option<u32> { let mut v = 0; for _ in 0..n { v = v << 1 | (*asc.get(at / 8)? >> (7 - at % 8) & 1) as u32; at += 1 } Some(v) };
    let mut kind = bits(5)?; if kind == 31 { kind = 32 + bits(6)? }
    let rate = bits(4)?; if rate == 15 { return None }
    let mut ch = bits(4)?;
    if kind == 5 || kind == 29 { if kind == 29 { ch = 1 } if bits(4)? == 15 { bits(24)?; } kind = bits(5)? }
    if kind != 2 || ch == 0 { return None }
    let v = (2u16 << 11) | (rate as u16) << 7 | (ch as u16) << 3;
    Some(v.to_be_bytes().to_vec())
}
#[cfg(test)]
mod tests {
    #[test]
    fn he() { assert_eq!(super::plain_aac(&[0x2b, 0x92, 0x08, 0x00]), Some(vec![0x13, 0x90])); assert_eq!(super::plain_aac(&[0x12, 0x10, 0x56, 0xe5, 0x00]), Some(vec![0x12, 0x10])); }
}
