//! Reads a remote audio file as if it were local, keeping only a small window in memory.
use crate::api::{Api, Err as ApiErr};
use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const BLOCK: u64 = 128 * 1024;
const AHEAD: u64 = 24; // 3 MB: several minutes of speech
const BEHIND: u64 = 4;

#[derive(Default)]
struct State { blocks: BTreeMap<u64, Arc<Vec<u8>>>, want: u64, err: Option<String>, closed: bool, len: u64 }
struct Shared { m: Mutex<State>, cv: Condvar }

pub struct HttpSource { sh: Arc<Shared>, pos: u64, len: u64, cur: Option<(u64, Arc<Vec<u8>>)>, interrupt: Arc<AtomicBool>, waiting: Arc<AtomicBool> }

impl HttpSource {
    pub fn open(api: Arc<Api>, path: String, size: u64, interrupt: Arc<AtomicBool>, waiting: Arc<AtomicBool>) -> io::Result<Self> {
        let sh = Arc::new(Shared { m: Mutex::new(State { len: size, ..Default::default() }), cv: Condvar::new() });
        let s2 = sh.clone();
        std::thread::Builder::new().name("fetch".into()).stack_size(256 * 1024).spawn(move || fetch(api, path, s2))?;
        let mut me = Self { sh, pos: 0, len: size, cur: None, interrupt, waiting };
        // The size in the library can be out of date (writing tags changes it, for one), and a
        // wrong length makes an MP4 unreadable, so take the length from the file itself.
        me.block(0)?;
        me.len = me.sh.m.lock().unwrap().len;
        Ok(me)
    }
    fn block(&mut self, i: u64) -> io::Result<Arc<Vec<u8>>> {
        if let Some((n, b)) = &self.cur && *n == i { return Ok(b.clone()) }
        let mut g = self.sh.m.lock().unwrap();
        if g.want != i { g.want = i; self.sh.cv.notify_all() }
        // An earlier failure (a tunnel, say) may be over by now, so give the network another go.
        if !g.blocks.contains_key(&i) && g.err.take().is_some() { self.sh.cv.notify_all() }
        loop {
            if let Some(b) = g.blocks.get(&i) { let b = b.clone(); self.waiting.store(false, Ordering::Relaxed); self.cur = Some((i, b.clone())); return Ok(b) }
            if let Some(e) = g.err.take() { self.waiting.store(false, Ordering::Relaxed); return Err(io::Error::other(e)) }
            if self.interrupt.load(Ordering::Relaxed) { self.waiting.store(false, Ordering::Relaxed); return Err(io::Error::other("interrupted")) }
            self.waiting.store(true, Ordering::Relaxed);
            g = self.sh.cv.wait_timeout(g, Duration::from_millis(100)).unwrap().0;
        }
    }
}
impl Drop for HttpSource { fn drop(&mut self) { self.sh.m.lock().unwrap().closed = true; self.sh.cv.notify_all() } }
impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || out.is_empty() { return Ok(0) }
        let b = self.block(self.pos / BLOCK)?;
        let o = (self.pos % BLOCK) as usize;
        if o >= b.len() { return Ok(0) }
        let n = out.len().min(b.len() - o);
        out[..n].copy_from_slice(&b[o..o + n]);
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for HttpSource {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        let t = match p { SeekFrom::Start(x) => x as i64, SeekFrom::End(x) => self.len as i64 + x, SeekFrom::Current(x) => self.pos as i64 + x };
        if t < 0 { return Err(io::ErrorKind::InvalidInput.into()) }
        self.pos = t as u64;
        Ok(self.pos)
    }
}
impl symphonia::core::io::MediaSource for HttpSource {
    fn is_seekable(&self) -> bool { true }
    fn byte_len(&self) -> Option<u64> { Some(self.len) }
}

fn missing(g: &State) -> Option<u64> {
    let last = if g.len == 0 { 0 } else { (g.len - 1) / BLOCK };
    (g.want..=(g.want + AHEAD).min(last)).find(|i| !g.blocks.contains_key(i))
}
fn fetch(api: Arc<Api>, path: String, sh: Arc<Shared>) {
    let mut fails = 0u32;
    loop {
        let mut next = {
            let mut g = sh.m.lock().unwrap();
            loop {
                if g.closed { return }
                if g.err.is_none() && let Some(i) = missing(&g) { break i }
                g = sh.cv.wait(g).unwrap();
            }
        };
        let r = (|| -> Result<(), (bool, String)> {
            let (mut rd, start, total) = api.open_range(&path, next * BLOCK, u64::MAX).map_err(|e| (matches!(e, ApiErr::Offline(_) | ApiErr::Http(500.., _)), e.to_string()))?;
            { let mut g = sh.m.lock().unwrap(); if g.len == 0 || total > 0 { g.len = total } }
            if start != next * BLOCK {
                // A proxy that ignores Range: skip forward to where we need to be.
                io::copy(&mut (&mut rd).take(next * BLOCK - start), &mut io::sink()).map_err(|e| (true, e.to_string()))?;
            }
            loop {
                let len = sh.m.lock().unwrap().len;
                let sz = BLOCK.min(len.saturating_sub(next * BLOCK)) as usize;
                if sz == 0 { return Ok(()) }
                let mut b = vec![0u8; sz];
                rd.read_exact(&mut b).map_err(|e| (true, e.to_string()))?;
                fails = 0;
                let mut g = sh.m.lock().unwrap();
                g.blocks.insert(next, Arc::new(b));
                let w = g.want;
                g.blocks.retain(|i, _| *i + BEHIND >= w && *i <= w + AHEAD + 1);
                sh.cv.notify_all();
                next += 1;
                // The window is full: keep the connection for a while instead of reopening it.
                let mut waited = 0;
                loop {
                    if g.closed { return Ok(()) }
                    match missing(&g) {
                        Some(i) if i == next => break,
                        Some(_) => return Ok(()),
                        None if waited >= 40 => return Ok(()),
                        None => { let (h, t) = sh.cv.wait_timeout(g, Duration::from_millis(500)).unwrap(); g = h; waited += t.timed_out() as u32 }
                    }
                }
            }
        })();
        if let Err((retry, e)) = r {
            fails += 1;
            let mut g = sh.m.lock().unwrap();
            if !retry || fails > 4 { g.err = Some(e); fails = 0; sh.cv.notify_all(); }
            else { let _ = sh.cv.wait_timeout(g, Duration::from_millis(400 << fails.min(4))).unwrap(); }
        }
    }
}
