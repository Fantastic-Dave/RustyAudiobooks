//! Decodes and plays a book's audio files as one continuous timeline.
use crate::api::Api;
use crate::hls::{self, Conversion, HlsSource};
use crate::model::Track;
use crate::source::HttpSource;
use crate::stretch::Stretch;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error as SErr;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::units::{Time, Timestamp};

/// Where decoded audio goes: AAudio on a phone, a recorder in tests.
pub trait Sink: Send {
    /// Blocks until the samples are queued.
    fn write(&mut self, s: &[f32]) -> Result<(), String>;
    /// Seconds queued but not yet heard.
    fn latency(&self) -> f64;
    fn pause(&mut self);
    fn resume(&mut self);
    fn flush(&mut self);
}
pub type MakeSink = Box<dyn Fn(u32, usize) -> Result<Box<dyn Sink>, String> + Send + Sync>;
pub static SINK: OnceLock<MakeSink> = OnceLock::new();

#[derive(Clone)]
pub struct Src { pub track: Track, pub file: Option<PathBuf>, pub url: String, /** "item|episode", for asking the server to convert it */ pub convert: String }
pub enum Cmd { Load { api: Option<Arc<Api>>, srcs: Vec<Src>, at: f64, play: bool }, Play, Pause, Seek(f64), Speed(f64), Gain(f32), Fade(f32), Stop }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status { pub pos: f64, pub playing: bool, pub buffering: bool, pub ended: bool, pub error: Option<String>, pub loaded: bool }

#[derive(Clone)]
pub struct Engine { tx: Sender<Cmd>, st: Arc<Mutex<Status>>, interrupt: Arc<AtomicBool>, waiting: Arc<AtomicBool> }
impl Engine {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        let (st, interrupt, waiting) = (Arc::new(Mutex::new(Status::default())), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let w = Worker { rx, st: st.clone(), interrupt: interrupt.clone(), waiting: waiting.clone(), api: None, srcs: vec![], dec: None, sink: None, st_rate: (0, 0), stretch: None, speed: 1., gain: 1., fade: 1., cur_gain: 1., pos: 0., playing: false, want: None, out: vec![], conv: None, starts: vec![] };
        std::thread::Builder::new().name("audio".into()).spawn(move || w.run()).unwrap();
        Self { tx, st, interrupt, waiting }
    }
    pub fn send(&self, c: Cmd) {
        // Break the engine out of a stalled network read for anything that makes that read moot.
        if matches!(c, Cmd::Load { .. } | Cmd::Seek(_) | Cmd::Stop) { self.interrupt.store(true, Ordering::Relaxed) }
        // Reflect the intent at once so the button doesn't lag behind the finger.
        match &c { Cmd::Play => self.st.lock().unwrap().playing = true, Cmd::Pause | Cmd::Stop => self.st.lock().unwrap().playing = false, Cmd::Seek(p) => { let mut s = self.st.lock().unwrap(); s.pos = *p; s.ended = false } Cmd::Load { at, play, .. } => *self.st.lock().unwrap() = Status { pos: *at, playing: *play, buffering: true, ..Default::default() }, _ => () }
        let _ = self.tx.send(c);
    }
    pub fn status(&self) -> Status { let mut s = self.st.lock().unwrap().clone(); s.buffering |= s.playing && self.waiting.load(Ordering::Relaxed); s }
}

struct Dec { idx: usize, fmt: Box<dyn FormatReader>, dec: Box<dyn AudioDecoder>, tid: u32, tb: f64, rate: u32, ch: usize, buf: Vec<f32>, skip_to: f64, mp3: bool, base: f64 }
struct Worker { rx: Receiver<Cmd>, st: Arc<Mutex<Status>>, interrupt: Arc<AtomicBool>, waiting: Arc<AtomicBool>, api: Option<Arc<Api>>, srcs: Vec<Src>, dec: Option<Dec>, sink: Option<Box<dyn Sink>>, st_rate: (u32, usize), stretch: Option<Stretch>, speed: f64, gain: f32, fade: f32, cur_gain: f32, pos: f64, playing: bool, want: Option<f64>, out: Vec<f32>, conv: Option<Arc<Conversion>>, starts: Vec<f64> }

fn codecs() -> &'static CodecRegistry {
    static R: OnceLock<CodecRegistry> = OnceLock::new();
    R.get_or_init(|| { let mut r = CodecRegistry::new(); symphonia::default::register_enabled_codecs(&mut r); r.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback); r })
}

impl Worker {
    fn run(mut self) {
        loop {
            // Sleep fully while idle; poll between packets while playing.
            let busy = self.playing && !self.srcs.is_empty();
            let mut next = if busy || self.want.is_some() { self.rx.try_recv().ok() } else { match self.rx.recv() { Ok(c) => Some(c), Err(_) => return } };
            while let Some(c) = next { self.handle(c); next = self.rx.try_recv().ok() }
            if self.srcs.is_empty() { continue }
            if let Some(p) = self.want.take() && let Err(e) = self.go(p) { if !self.interrupted(&e) { self.fail(e) } else { self.want = Some(p) } continue }
            if !self.playing { continue }
            let r = self.step();
            // A read that was cut off to make way for a new command proves nothing about the file.
            let r = if self.interrupt.load(Ordering::Relaxed) && !matches!(r, Ok(true)) { Err("interrupted".to_string()) } else { r };
            match r { Ok(true) => (), Ok(false) => self.finish(), Err(e) => if self.interrupted(&e) { self.dec = None; if self.want.is_none() { self.want = Some(self.pos) } } else { self.fail(e) } }
        }
    }
    fn interrupted(&self, e: &str) -> bool { e.contains("interrupted") }
    fn set(&self, f: impl FnOnce(&mut Status)) { f(&mut self.st.lock().unwrap()) }
    fn fail(&mut self, e: String) {
        // Keep the decoder closed so pressing play retries from the same place.
        self.playing = false; self.dec = None; self.want = None;
        if let Some(s) = &mut self.sink { s.pause() }
        self.set(|s| { s.playing = false; s.buffering = false; s.error = Some(e) });
    }
    fn finish(&mut self) {
        while self.sink.as_ref().is_some_and(|s| s.latency() > 0.02) { std::thread::sleep(Duration::from_millis(20)) }
        self.playing = false;
        self.dec = None; // A reader that has hit the end can't be rewound.
        if let Some(s) = &mut self.sink { s.pause() }
        let end = self.srcs.last().map(|s| s.track.start + s.track.duration).unwrap_or(0.);
        // Running out of audio long before the end is a fault, not a finished book.
        if end - self.pos > 45. { return self.fail("The audio stopped earlier than it should have. Press play to try again.".into()) }
        self.pos = end;
        self.set(|s| { s.playing = false; s.ended = true; s.pos = end; s.buffering = false });
    }
    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Load { api, srcs, at, play } => {
                self.interrupt.store(false, Ordering::Relaxed);
                if let Some(s) = &mut self.sink { s.pause(); s.flush() }
                self.api = api; self.srcs = srcs; self.dec = None; self.conv = None; self.playing = play; self.pos = at; self.want = Some(at); self.fade = 1.; self.cur_gain = 0.;
                self.set(|s| *s = Status { pos: at, playing: play, buffering: true, ..Default::default() });
            }
            Cmd::Seek(p) => { self.interrupt.store(false, Ordering::Relaxed); if let Some(s) = &mut self.sink { s.pause(); s.flush() } self.pos = p; self.want = Some(p); self.cur_gain = 0.; let play = self.playing; self.set(|s| { s.ended = false; s.pos = p; s.playing = play }); }
            Cmd::Play => { if self.srcs.is_empty() { self.set(|s| s.playing = false); return } self.playing = true; self.fade = 1.; self.cur_gain = 0.; if self.dec.is_none() { self.want = Some(self.pos) } if let Some(s) = &mut self.sink { s.resume() } self.set(|s| { s.playing = true; s.ended = false; s.error = None }) }
            Cmd::Pause => { self.playing = false; let p = self.heard(); if let Some(s) = &mut self.sink { s.pause() } self.set(|s| { s.playing = false; s.pos = p; s.buffering = false }) }
            Cmd::Speed(v) => { self.speed = v; if let Some(s) = &mut self.stretch { s.set_speed(v) } }
            Cmd::Gain(g) => self.gain = g,
            Cmd::Fade(g) => self.fade = g,
            Cmd::Stop => { self.interrupt.store(false, Ordering::Relaxed); self.playing = false; self.srcs.clear(); self.dec = None; self.conv = None; self.sink = None; self.stretch = None; self.out = vec![]; self.want = None; self.api = None; self.set(|s| *s = Status::default()) }
        }
    }
    fn heard(&self) -> f64 { (self.pos - self.sink.as_ref().map_or(0., |s| s.latency()) * self.speed).max(0.) }

    fn go(&mut self, p: f64) -> Result<(), String> {
        let total = self.srcs.last().map(|s| s.track.start + s.track.duration).unwrap_or(0.);
        let p = p.clamp(0., (total - 0.05).max(0.));
        let i = self.srcs.iter().rposition(|s| s.track.start <= p + 0.001).unwrap_or(0);
        if self.conv.is_none() && self.dec.as_ref().is_none_or(|d| d.idx != i) { self.set(|s| s.buffering = true); self.dec = None; self.open(i)? }
        if self.conv.is_some() { self.set(|s| s.buffering = true); self.open_converted(p)? } else {
        let d = self.dec.as_mut().unwrap();
        let t = (p - self.srcs[i].track.start).max(0.);
        // Finding an exact spot in an MP3 means reading all of it from the start, which over a
        // network is far too slow, so MP3 seeks are estimated from the bitrate instead.
        let mode = if d.mp3 && t > 20. { SeekMode::Coarse } else { SeekMode::Accurate };
        match d.fmt.seek(mode, SeekTo::Time { time: Time::try_from_secs_f64(t).unwrap_or(Time::ZERO), track_id: Some(d.tid) }) {
            Ok(to) => { let at = to.actual_ts.get() as f64 * d.tb; d.skip_to = if at <= t + 0.5 && t - at < 30. { t } else { 0. }; }
            Err(SErr::IoError(e)) => return Err(e.to_string()),
            Err(e) => { if t > 1. { return Err(format!("Couldn't skip to that point ({e}).")) } self.dec = None; self.open(i)?; }
        } }
        self.dec.as_mut().unwrap().dec.reset();
        if let Some(s) = &mut self.stretch { s.clear() }
        self.pos = p;
        if self.playing && let Some(s) = &mut self.sink { s.resume() }
        self.set(|s| { s.loaded = true; s.buffering = false; s.pos = p; s.error = None });
        Ok(())
    }
    /// Opens a track, handing the whole book to the server to convert if the phone can't decode it.
    fn open(&mut self, i: usize) -> Result<(), String> {
        let Err(e) = self.open_direct(i) else { return Ok(()) };
        let (Some(api), Some((item, ep))) = (self.api.clone(), self.srcs[i].convert.clone().split_once('|').map(|x| (x.0.to_string(), x.1.to_string()))) else { return Err(e) };
        if !(e.starts_with("This book uses") || e.starts_with("This file's format")) { return Err(e) }
        if !api.is_online() { return Err(format!("{e} It plays when your server can be reached, because the server converts it.")) }
        self.waiting.store(true, Ordering::Relaxed);
        self.conv = Some(Conversion::start(api, &item, &ep, "rustyaudiobooks")?);
        let total = self.srcs.last().map(|s| s.track.start + s.track.duration).unwrap_or(0.);
        self.starts = self.srcs.iter().map(|s| s.track.start).collect();
        self.srcs = vec![Src { track: Track { duration: total, ext: "aac".into(), ..Default::default() }, file: None, url: String::new(), convert: String::new() }];
        Ok(())
    }
    fn open_converted(&mut self, p: f64) -> Result<(), String> {
        self.dec = None;
        // Start one piece early: a decoder needs a moment of sound to settle.
        let n = ((p / hls::PIECE) as usize).saturating_sub(1);
        let src = HlsSource::open(self.conv.clone().unwrap(), n, self.interrupt.clone(), self.waiting.clone());
        let first = src.first.clone(); let mut hint = Hint::new(); hint.with_extension("aac");
        let fmt = symphonia::default::get_probe().probe(&hint, MediaSourceStream::new(Box::new(src), Default::default()), Default::default(), Default::default()).map_err(|e| match e { _ if self.interrupt.load(Ordering::Relaxed) => "interrupted".to_string(), SErr::IoError(e) => e.to_string(), e => format!("The server's conversion can't be played ({e}).") })?;
        let t = fmt.default_track(TrackType::Audio).ok_or("There's no audio in this file.")?;
        let pr = t.codec_params.as_ref().and_then(|p| p.audio()).ok_or("There's no audio in this file.")?;
        let dec = codecs().make_audio_decoder(pr, &AudioDecoderOptions::default()).map_err(|e| format!("The server's conversion can't be played ({e})."))?;
        let tb = t.time_base.map(|b| b.numer.get() as f64 / b.denom.get() as f64).unwrap_or(1. / pr.sample_rate.unwrap_or(44100) as f64);
        let base = hls::place(*first.lock().unwrap(), n, &self.starts);
        self.dec = Some(Dec { idx: 0, tid: t.id, tb, rate: 0, ch: 0, buf: vec![], skip_to: p, mp3: false, base, dec, fmt });
        Ok(())
    }
    fn open_direct(&mut self, i: usize) -> Result<(), String> {
        let s = self.srcs[i].clone();
        let src: Box<dyn MediaSource> = match &s.file {
            Some(f) => Box::new(std::fs::File::open(f).map_err(|_| "The downloaded file is missing. Remove the download, then download it again.".to_string())?),
            None => Box::new(HttpSource::open(self.api.clone().ok_or("Not signed in.")?, s.url.clone(), s.track.size, self.interrupt.clone(), self.waiting.clone()).map_err(|e| e.to_string())?),
        };
        let mut hint = Hint::new();
        if !s.track.ext.is_empty() { hint.with_extension(&s.track.ext); }
        let mss = MediaSourceStream::new(src, Default::default());
        let fmt = symphonia::default::get_probe().probe(&hint, mss, Default::default(), Default::default()).map_err(|e| match e { _ if self.interrupt.load(Ordering::Relaxed) => "interrupted".to_string(), _ if s.file.is_none() && self.api.as_ref().is_some_and(|a| !a.is_online()) => crate::api::Err::Offline(String::new()).to_string(), SErr::IoError(e) => e.to_string(), _ => format!("This file's format isn't supported ({}).", s.track.ext) })?;
        let t = fmt.default_track(TrackType::Audio).ok_or("There's no audio in this file.")?;
        let p = t.codec_params.as_ref().and_then(|p| p.audio()).ok_or("There's no audio in this file.")?;
        let dec = codecs().make_audio_decoder(p, &AudioDecoderOptions::default()).or_else(|e| { let Some(x) = p.extra_data.as_deref().and_then(hls::plain_aac) else { return Err(e) }; let mut p = p.clone(); p.extra_data = Some(x.into()); p.sample_rate = None; p.channels = None; codecs().make_audio_decoder(&p, &AudioDecoderOptions::default()) }).map_err(|_| format!("This book uses {} audio, which RustyAudiobooks can't play yet.", if s.track.codec.is_empty() { "an unsupported kind of" } else { &s.track.codec }))?;
        let tb = t.time_base.map(|b| b.numer.get() as f64 / b.denom.get() as f64).unwrap_or(1. / p.sample_rate.unwrap_or(44100) as f64);
        self.dec = Some(Dec { idx: i, tid: t.id, tb, rate: 0, ch: 0, buf: vec![], skip_to: 0., mp3: s.track.ext == "mp3" || s.track.codec == "mp3", base: 0., dec, fmt });
        Ok(())
    }
    /// Decodes and plays one packet. False means the book is over.
    fn step(&mut self) -> Result<bool, String> {
        let d = self.dec.as_mut().ok_or("interrupted")?;
        let pkt = match d.fmt.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => return self.next_track(),
            Err(SErr::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return self.next_track(),
            Err(SErr::IoError(e)) => return Err(e.to_string()),
            Err(SErr::ResetRequired) => return self.next_track(),
            Err(e) => return Err(format!("This file is damaged ({e}).")),
        };
        if pkt.track_id != d.tid { return Ok(true) }
        let ts: Timestamp = pkt.pts;
        let at = ts.get() as f64 * d.tb + d.base;
        let (rate, ch, frames) = match d.dec.decode(&pkt) {
            Ok(b) => { let sp = b.spec(); let (r, c) = (sp.rate(), sp.channels().count().max(1)); d.buf.resize(b.samples_interleaved(), 0.); b.copy_to_slice_interleaved(&mut d.buf[..]); (r, c, b.frames()) }
            Err(SErr::DecodeError(_)) => return Ok(true),
            Err(SErr::IoError(e)) => return Err(e.to_string()),
            Err(e) => return Err(format!("This file is damaged ({e}).")),
        };
        if frames == 0 { return Ok(true) }
        let oc = ch.min(2);
        if ch > 2 { let mut w = 0; for f in 0..frames { let c = if ch > 2 { d.buf[f * ch + 2] * 0.7 } else { 0. }; let (l, r) = (d.buf[f * ch] * 0.7 + c, d.buf[f * ch + 1] * 0.7 + c); d.buf[w] = l; d.buf[w + 1] = r; w += 2 } d.buf.truncate(frames * 2) }
        (d.rate, d.ch) = (rate, oc);
        let mut from = 0;
        if d.skip_to > at { from = (((d.skip_to - at) * rate as f64) as usize).min(frames); if from >= frames { return Ok(true) } }
        d.skip_to = 0.;
        let start = self.srcs[d.idx].track.start;
        let end = start + at + frames as f64 / rate as f64;
        if self.sink.is_none() || self.st_rate != (rate, oc) {
            self.sink = None;
            self.sink = Some(SINK.get().ok_or("No audio output.")?(rate, oc)?);
            self.st_rate = (rate, oc);
            self.stretch = Some(Stretch::new(rate, oc, self.speed));
        }
        self.out.clear();
        let st = self.stretch.as_mut().unwrap();
        st.process(&self.dec.as_ref().unwrap().buf[from * oc..], &mut self.out);
        // Ramp volume changes over ~10 ms so pausing, seeking and boosting never click.
        let (target, k) = (self.gain * self.fade, 1. / (rate as f32 * 0.01));
        for f in self.out.chunks_mut(oc) { self.cur_gain += (target - self.cur_gain).clamp(-k, k); for s in f { *s = soft(*s * self.cur_gain) } }
        let held = st.held() as f64 / rate as f64;
        if !self.out.is_empty() {
            let mut tries = 0;
            while let Err(e) = self.sink.as_mut().unwrap().write(&self.out) {
                // The output went away (headphones, Bluetooth): open a new one on the new device.
                tries += 1;
                if tries > 3 { return Err(format!("Audio output stopped ({e}).")) }
                std::thread::sleep(Duration::from_millis(150));
                self.sink = Some(SINK.get().unwrap()(rate, oc)?);
            }
        }
        self.pos = end - held;
        let h = self.heard();
        self.set(|s| { s.pos = h; s.buffering = false });
        Ok(true)
    }
    fn next_track(&mut self) -> Result<bool, String> {
        let n = self.dec.as_ref().map_or(0, |d| d.idx) + 1;
        if n >= self.srcs.len() { return Ok(false) }
        self.pos = self.srcs[n].track.start;
        self.dec = None;
        self.open(n)?;
        if self.conv.is_some() { self.want = Some(self.pos) }
        Ok(true)
    }
}
fn soft(x: f32) -> f32 { let a = x.abs(); if a <= 0.85 { x } else { x.signum() * (0.85 + 0.15 * ((a - 0.85) / 0.15).tanh()) } }
