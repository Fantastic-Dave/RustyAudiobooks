//! Windows, Mac and Linux glue: sound output, media keys, file dialogs, one running copy, and the way back from single sign-on.
use rustyaudiobooks_core::{core::{Core, Snapshot, core}, engine::{SINK, Sink}, sso, update, util};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use slint::{ComponentHandle, winit_030::{EventResult, WinitWindowAccessor, winit}};
use souvlaki::{MediaControlEvent as Key, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection};
use std::{cell::RefCell, collections::VecDeque, io::{Read, Write}, net::{TcpListener, TcpStream}, path::{Path, PathBuf}, sync::{Arc, Condvar, Mutex, atomic::{AtomicBool, Ordering::Relaxed}}, time::{Duration, Instant}};

const NAME: &str = "RustyAudiobooks";

// ---- sound -------------------------------------------------------------------------------
/// What waits to be played, already in the sound card's own rate and channels.
#[derive(Default)]
struct Waiting { q: Mutex<(VecDeque<f32>, f64)>, room: Condvar, paused: AtomicBool, dead: AtomicBool }
struct Out { w: Arc<Waiting>, stream: cpal::Stream, running: bool, ch: usize, to: (f64, usize), step: f64, at: f64, last: [[f32; 2]; 4], buf: Vec<f32> }
fn play<T: cpal::SizedSample + cpal::FromSample<f32>>(d: &cpal::Device, c: cpal::StreamConfig, w: Arc<Waiting>) -> Result<cpal::Stream, cpal::Error> {
    let e = w.clone();
    d.build_output_stream(c, move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
        let mut q = w.q.lock().unwrap(); let t = info.timestamp(); q.1 = t.playback.duration_since(t.callback).as_secs_f64().min(0.5);
        let on = !w.paused.load(Relaxed);
        for x in out { *x = T::from_sample(if on { q.0.pop_front().unwrap_or(0.) } else { 0. }) }
        drop(q); w.room.notify_one();
    }, move |x| {
        // Most of these are only notes (a gap, no priority boost, a new route) and the sound carries on. If it really has
        // stopped without saying so, `write` notices that nothing is being taken.
        use cpal::ErrorKind::*;
        if matches!(x.kind(), DeviceNotAvailable | HostUnavailable | StreamInvalidated) { e.dead.store(true, Relaxed); e.room.notify_one() }
        if x.kind() == Xrun { return }
        static SAID: std::sync::Once = std::sync::Once::new(); SAID.call_once(|| eprintln!("sound: {x}"));
        // PulseAudio can answer "not ready" thousands of times in its first moments. Asking less often costs nothing.
        std::thread::sleep(Duration::from_millis(2));
    }, None)
}
impl Out {
    fn open(rate: u32, ch: usize) -> Result<Box<dyn Sink>, String> {
        let bad = |e: cpal::Error| format!("Couldn't open the sound output ({e}).");
        let d = cpal::default_host().default_output_device().ok_or("This computer has no sound output.")?;
        let s = d.default_output_config().map_err(bad)?; let c = s.config(); let to = (c.sample_rate as f64, c.channels as usize);
        let w = Arc::new(Waiting::default());
        let stream = match s.sample_format() { cpal::SampleFormat::F32 => play::<f32>(&d, c, w.clone()), cpal::SampleFormat::I16 => play::<i16>(&d, c, w.clone()), cpal::SampleFormat::I32 => play::<i32>(&d, c, w.clone()), cpal::SampleFormat::U16 => play::<u16>(&d, c, w.clone()), cpal::SampleFormat::U8 => play::<u8>(&d, c, w.clone()), f => return Err(format!("This sound output isn't supported ({f}).")) }.map_err(bad)?;
        stream.play().map_err(bad)?;
        Ok(Box::new(Out { w, stream, running: true, ch, to, step: rate as f64 / to.0, at: 0., last: Default::default(), buf: vec![] }))
    }
    /// Changes the rate with a smooth curve through the four nearest samples, and spreads to the card's channels.
    fn convert(&mut self, x: &[f32]) {
        self.buf.clear();
        let put = |b: &mut Vec<f32>, s: [f32; 2]| match self.to.1 { 1 => b.push((s[0] + s[1]) * 0.5), n => { b.push(s[0]); b.push(s[1]); b.extend(std::iter::repeat_n(0., n - 2)) } };
        for f in x.chunks_exact(self.ch) {
            let s = [f[0], if self.ch > 1 { f[1] } else { f[0] }];
            if self.step == 1. { put(&mut self.buf, s); continue }
            self.last.rotate_left(1); self.last[3] = s;
            while self.at < 1. {
                let (t, l) = (self.at as f32, &self.last);
                put(&mut self.buf, std::array::from_fn(|c| { let (a, b, d, e) = (l[0][c], l[1][c], l[2][c], l[3][c]); b + 0.5 * t * (d - a + t * (2. * a - 5. * b + 4. * d - e + t * (3. * (b - d) + e - a))) }));
                self.at += self.step;
            }
            self.at -= 1.;
        }
    }
}
impl Sink for Out {
    fn write(&mut self, x: &[f32]) -> Result<(), String> {
        self.w.paused.store(false, Relaxed);
        if !self.running { self.stream.play().map_err(|e| e.to_string())?; self.running = true }
        self.convert(x);
        let most = (self.to.0 * 0.3) as usize * self.to.1; let mut q = self.w.q.lock().unwrap(); let mut t = Instant::now(); let mut had = q.0.len();
        while q.0.len() > most {
            if self.w.dead.load(Relaxed) { return Err("the sound output went away".into()) }
            q = self.w.room.wait_timeout(q, Duration::from_millis(100)).unwrap().0;
            if q.0.len() < had { had = q.0.len(); t = Instant::now() } else if t.elapsed() > Duration::from_secs(2) { return Err("the sound output stopped".into()) }
        }
        if self.w.dead.load(Relaxed) { return Err("the sound output went away".into()) }
        q.0.extend(&self.buf); Ok(())
    }
    fn latency(&self) -> f64 { let q = self.w.q.lock().unwrap(); q.0.len() as f64 / (self.to.0 * self.to.1 as f64) + q.1 }
    fn pause(&mut self) { self.w.paused.store(true, Relaxed); if self.stream.pause().is_ok() { self.running = false } }
    fn resume(&mut self) { self.w.paused.store(false, Relaxed); if self.stream.play().is_ok() { self.running = true } }
    fn flush(&mut self) { self.w.q.lock().unwrap().0.clear(); self.last = Default::default(); self.at = 0. }
}

// ---- things the screens ask for ----------------------------------------------------------
fn soon(f: impl FnOnce() + Send + 'static) { let _ = slint::invoke_from_event_loop(f); }
fn say(t: impl Into<String>) { let t = t.into(); soon(move || crate::ui::say(t)) }
pub fn share(text: &str) {
    // On Linux whoever copied something has to stay around to hand it over, so the clipboard is kept.
    static BOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut b = BOARD.lock().unwrap(); if b.is_none() { *b = arboard::Clipboard::new().ok() }
    say(if b.as_mut().is_some_and(|b| b.set_text(text).is_ok()) { "Copied. Paste it wherever you like." } else { "The clipboard isn't available." })
}
pub fn open_url(u: &str) {
    if u.contains("redirect_uri") { answer_to_links() }
    let u = u.to_string(); std::thread::spawn(move || if open::that_detached(&u).is_err() { say("Couldn't open your web browser.") });
}
pub fn pick(kind: &str, many: bool) {
    #[cfg(target_os = "macos")] let d = rfd::AsyncFileDialog::new();
    #[cfg(not(target_os = "macos"))] let d = rfd::FileDialog::new();
    let d = d.set_title(if many { "Choose files" } else { "Choose a file" });
    let d = match kind { k if k.starts_with("image/") => d.add_filter("Pictures", &["jpg", "jpeg", "png", "webp", "gif"]), k if k.starts_with("audio/") => d.add_filter("Audio", &["m4b", "m4a", "mp3", "flac", "ogg", "opus", "aac", "wav"]), _ => d };
    // A Mac only shows its file window from the main thread.
    #[cfg(target_os = "macos")] { let _ = slint::spawn_local(async move { let v = if many { d.pick_files().await.unwrap_or_default() } else { d.pick_file().await.into_iter().collect() }; crate::ui::picked(v.into_iter().map(|f| f.path().to_path_buf()).collect()) }); }
    #[cfg(not(target_os = "macos"))] std::thread::spawn(move || { let v = if many { d.pick_files().unwrap_or_default() } else { d.pick_file().into_iter().collect() }; soon(move || crate::ui::picked(v)) });
}
pub fn leave() { let _ = slint::quit_event_loop(); }
/// Moves a finished file into Downloads, never over something already there.
pub fn keep(path: &str, name: &str) -> bool { saved(path, name).is_some() }
fn saved(path: &str, name: &str) -> Option<PathBuf> {
    let dir = dirs::download_dir().or_else(dirs::home_dir)?; let _ = std::fs::create_dir_all(&dir); let to = free_name(&dir, name);
    std::fs::copy(path, &to).is_ok().then_some(to)
}
/// The file on GitHub made for this computer.
fn made_for_this() -> &'static str {
    let arm = cfg!(target_arch = "aarch64");
    if cfg!(windows) { return if arm { "RustyAudiobooks-Setup-arm64.exe" } else { "RustyAudiobooks-Setup.exe" } }
    if cfg!(target_os = "macos") { return "RustyAudiobooks-Mac.dmg" }
    match (Path::new("/etc/debian_version").exists(), arm) { (true, false) => "RustyAudiobooks-Linux.deb", (true, true) => "RustyAudiobooks-Linux-arm64.deb", (false, false) => "RustyAudiobooks-Linux.tar.gz", (false, true) => "RustyAudiobooks-Linux-arm64.tar.gz" }
}
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let name = name.trim_end_matches(['.', ' ']); let (a, b) = name.rsplit_once('.').map_or((name, String::new()), |(a, b)| (a, format!(".{b}")));
    std::iter::once(name.to_string()).chain((2..).map(|n| format!("{a} ({n}){b}"))).map(|n| dir.join(n)).find(|p| !p.exists()).unwrap()
}
pub fn install(path: &str) {
    if cfg!(windows) {
        match std::process::Command::new(path).spawn() { Ok(_) => { let _ = slint::quit_event_loop(); } Err(e) => { let e = e.to_string(); soon(move || crate::ui::install_failed(e)) } }
    } else {
        let to = saved(path, update::FILE.get().unwrap_or(&NAME)); let ok = to.is_some(); soon(move || crate::ui::install_failed(String::new()));
        if cfg!(target_os = "macos") && let Some(f) = to { let _ = open::that_detached(f); return say("Close RustyAudiobooks, then drag the new one into Applications.") }
        say(if ok { "The new version is in your Downloads folder. Open it to install." } else { "The new version couldn't be saved to Downloads." })
    }
}

// ---- one copy at a time --------------------------------------------------------------------
/// Holds the lock for as long as the app runs. A second copy passes on what it was asked to open and leaves.
fn only_one(data: &Path, ask: &str) -> Option<std::fs::File> {
    let _ = std::fs::create_dir_all(data); let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join("running.lock")).ok()?;
    let door = data.join("door.json");
    if f.try_lock().is_err() {
        for _ in 0..20 {
            if let Some((port, word)) = std::fs::read(&door).ok().and_then(|b| serde_json::from_slice::<(u16, String)>(&b).ok()) && let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) { let _ = write!(s, "{word}\n{ask}"); return None }
            std::thread::sleep(Duration::from_millis(100));
        }
        return None;
    }
    if let Ok(l) = TcpListener::bind("127.0.0.1:0") && let Ok(a) = l.local_addr() {
        let word = util::uuid(); let _ = std::fs::write(&door, serde_json::to_vec(&(a.port(), &word)).unwrap());
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&door, std::fs::Permissions::from_mode(0o600)); }
        std::thread::spawn(move || for s in l.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2))); let mut t = String::new(); let _ = s.take(8192).read_to_string(&mut t);
            // Only another copy run by the same person can have read the word.
            if let Some((w, ask)) = t.split_once('\n') && w == word { asked(ask.into()) }
        });
    }
    Some(f)
}
thread_local!(static WIN: RefCell<Option<slint::Weak<crate::Main>>> = const { RefCell::new(None) });
/// Another copy, or the Mac itself, passes on a link to open.
pub fn asked(ask: String) { soon(move || { CHECK.with(|c| if let Some(c) = c.borrow_mut().as_mut() { c.push(format!("link: {ask}")) }); if ask.starts_with(sso::RETURN) { crate::ui::came_back(ask) } raise() }) }
fn raise() { WIN.with(|w| if let Some(m) = w.borrow().as_ref().and_then(|w| w.upgrade()) { m.window().set_minimized(false); m.window().with_winit_window(|w| w.focus_window()); }); }
/// Tells the system that this app opens the address the browser returns to after single sign-on. Only done when it's used.
fn answer_to_links() {
    let Ok(me) = std::env::current_exe() else { return };
    #[cfg(windows)] { let _ = (|| -> std::io::Result<()> { let k = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(r"Software\Classes\audiobookshelf")?.0; k.set_value("", &"URL:Audiobookshelf")?; k.set_value("URL Protocol", &"")?; k.create_subkey(r"shell\open\command")?.0.set_value("", &format!("\"{}\" \"%1\"", me.display())) })(); }
    // A Mac reads this from the app itself.
    #[cfg(target_os = "macos")] let _ = me;
    #[cfg(not(any(windows, target_os = "macos")))] if let Some(d) = dirs::data_dir().map(|d| d.join("applications")) {
        let id = "dev.foredge.RustyAudiobooks.link.desktop"; let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::write(d.join(id), format!("[Desktop Entry]\nType=Application\nName={NAME}\nExec=\"{}\" %u\nNoDisplay=true\nMimeType=x-scheme-handler/audiobookshelf;\n", me.display()));
        let _ = std::process::Command::new("xdg-mime").args(["default", id, "x-scheme-handler/audiobookshelf"]).status();
    }
}

/// Windows wants the icon twice: for the title bar and for the taskbar. Both come from the program itself.
#[cfg(windows)]
fn icons(win: &crate::Main) { use winit::platform::windows::{IconExtWindows, WindowExtWindows}; win.window().with_winit_window(|w| { let i = |n: u32| winit::window::Icon::from_resource(1, Some(winit::dpi::PhysicalSize::new(n, n))).ok(); let s = w.scale_factor(); w.set_window_icon(i((16. * s) as u32)); w.set_taskbar_icon(i((32. * s) as u32)) }); }
#[cfg(not(windows))]
fn icons(_: &crate::Main) {}

// ---- media keys ----------------------------------------------------------------------------
struct Media { c: MediaControls, shown: (String, usize, bool, bool), at: Instant }
impl Media {
    fn open(win: &crate::Main) -> Option<Media> {
        #[cfg(windows)] let hwnd = { use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle}; win.window().with_winit_window(|w| w.window_handle().ok().and_then(|h| if let RawWindowHandle::Win32(h) = h.as_raw() { Some(h.hwnd.get() as *mut std::ffi::c_void) } else { None })).flatten() };
        #[cfg(not(windows))] let hwnd = { let _ = win; None };
        #[cfg(windows)] hwnd?;
        let mut c = MediaControls::new(PlatformConfig { display_name: NAME, dbus_name: "rustyaudiobooks", hwnd }).ok()?;
        c.attach(|e| { std::thread::spawn(move || { let Some(c) = core() else { return }; let s = c.settings(); let n = c.snapshot(); let start = n.chapters.get(n.chapter).map_or(0., |x| x.start);
            match e { Key::Play => if n.active { if !n.playing { c.toggle() } } else { c.play_last() }, Key::Pause => if n.playing { c.pause() }, Key::Toggle => if n.active { c.toggle() } else { c.play_last() }, Key::Stop => if n.playing { c.pause() },
                Key::Next => c.next_chapter(), Key::Previous => c.prev_chapter(), Key::Seek(SeekDirection::Forward) => c.skip(s.forward as f64), Key::Seek(SeekDirection::Backward) => c.skip(-(s.back as f64)),
                Key::SeekBy(d, t) => c.skip(if d == SeekDirection::Forward { t.as_secs_f64() } else { -t.as_secs_f64() }), Key::SetPosition(p) => c.seek(start + p.0.as_secs_f64()), Key::Raise => soon(raise), Key::Quit => { let _ = slint::quit_event_loop(); } _ => () } }); }).ok()?;
        Some(Media { c, shown: Default::default(), at: Instant::now() })
    }
    /// Times are within the current chapter, as on a phone's lock screen.
    fn show(&mut self, core: &Core, n: &Snapshot) {
        let now = (format!("{}|{}", n.item, n.episode), n.chapter, n.playing, n.active);
        if now == self.shown && self.at.elapsed() < Duration::from_secs(5) { return }
        let c = n.chapters.get(n.chapter).cloned().unwrap_or_default();
        if (&now.0, now.1, now.3) != (&self.shown.0, self.shown.1, self.shown.3) && n.active {
            let title = if n.chapters.len() > 1 && !c.title.is_empty() { &c.title } else { &n.title };
            let art = core.cache.join("covers").join(format!("{}-{}.jpg", n.item, n.updated)); let art = art.exists().then(|| format!("file://{}", if cfg!(windows) { art.display().to_string() } else { art.display().to_string().replace(' ', "%20") }));
            let _ = self.c.set_metadata(MediaMetadata { title: Some(title), album: Some(&n.title), artist: Some(&n.author), cover_url: art.as_deref(), duration: Some(Duration::from_secs_f64((c.end - c.start).max(0.))) });
        }
        let progress = Some(MediaPosition(Duration::from_secs_f64((n.pos - c.start).max(0.))));
        let _ = self.c.set_playback(if !n.active { MediaPlayback::Stopped } else if n.playing { MediaPlayback::Playing { progress } } else { MediaPlayback::Paused { progress } });
        self.shown = now; self.at = Instant::now();
    }
}

// ---- starting --------------------------------------------------------------------------------
fn key_name(k: &winit::keyboard::Key) -> String { use winit::keyboard::{Key, NamedKey}; match k { Key::Named(NamedKey::Space) => "Space".into(), Key::Named(n) => format!("{n:?}"), Key::Character(c) => c.to_lowercase(), _ => String::new() } }
fn local_offset() { util::TZ_OFFSET_SECS.store(chrono::Local::now().offset().local_minus_utc() as i64, Relaxed); }

pub fn main() {
    let mut ask = std::env::args().nth(1).unwrap_or_default();
    let check = (ask == "--check").then(|| PathBuf::from(std::env::args().nth(2).unwrap_or_else(|| "check".into()))); if check.is_some() { ask.clear() }
    let home = std::env::var_os("RUSTYAUDIOBOOKS_HOME").map(PathBuf::from).or_else(|| check.as_ref().map(|c| c.join("home")));
    let data = home.clone().or_else(|| dirs::data_local_dir().map(|d| d.join(NAME))).unwrap_or_else(|| NAME.into());
    let cache = home.map(|h| h.join("cache")).or_else(|| if cfg!(windows) { Some(data.join("cache")) } else { dirs::cache_dir().map(|d| d.join(NAME)) }).unwrap_or_else(|| data.join("cache"));
    let Some(_lock) = only_one(&data, &ask) else { return };
    util::PC.store(true, Relaxed); local_offset();
    let _ = update::FILE.set(made_for_this());
    let crash = data.join("crash.txt");
    std::panic::set_hook(Box::new(move |i| { let t = format!("{NAME} {} on {}\n{}\n{i}\n{}\n", env!("CARGO_PKG_VERSION"), std::env::consts::OS, util::when(util::local_ms()), std::thread::current().name().unwrap_or("?")); let _ = std::fs::write(&crash, &t); eprintln!("{t}"); }));
    let _ = SINK.set(Box::new(Out::open));
    let core = Core::init(&data, &cache); core.set_device("", if cfg!(windows) { "Windows computer" } else if cfg!(target_os = "macos") { "Mac" } else { "Linux computer" }, 0);
    let win = crate::ui::open(core.clone());
    let (w, h): (f32, f32) = core.root.get::<Option<(f32, f32)>>("window.json").unwrap_or((1180., 800.)); win.window().set_size(slint::LogicalSize::new(w.clamp(360., 4000.), h.clamp(520., 3000.)));
    WIN.with(|x| *x.borrow_mut() = Some(win.as_weak()));
    #[cfg(target_os = "macos")] crate::mac::listen();
    if let Some(c) = &check { self_check(&win, c.clone()) }
    if ask.starts_with(sso::RETURN) { crate::ui::came_back(ask) }
    let (mut ctrl, mut shift) = (false, false);
    win.window().on_winit_window_event(move |_, e| {
        use winit::event::{ElementState, MouseButton, WindowEvent as E};
        match e {
            E::ModifiersChanged(m) => { ctrl = m.state().control_key() || m.state().super_key(); shift = m.state().shift_key() }
            E::Focused(true) => local_offset(),
            E::KeyboardInput { event, is_synthetic: false, .. } if event.state == ElementState::Pressed => if crate::ui::key(&key_name(&event.logical_key), ctrl, shift) { return EventResult::PreventDefault },
            E::MouseInput { state: ElementState::Pressed, button: MouseButton::Back, .. } => { crate::ui::back(); return EventResult::PreventDefault }
            _ => ()
        }
        EventResult::Propagate
    });
    // The media keys need the finished window, so they start a moment after it appears.
    let media: RefCell<Option<Option<Media>>> = RefCell::new(None); let (weak, c) = (win.as_weak(), core.clone()); let t = slint::Timer::default();
    t.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || { let mut m = media.borrow_mut(); if m.is_none() { *m = weak.upgrade().map(|w| { icons(&w); Media::open(&w) }) } if let Some(Some(m)) = m.as_mut() { m.show(&c, &c.snapshot()) } });
    let ran = win.run();
    // Without working graphics drivers, start again drawing in plain software.
    if let Err(e) = &ran && std::env::var_os("SLINT_BACKEND").is_none() && let Ok(me) = std::env::current_exe() { eprintln!("{e}"); drop(_lock); let _ = std::process::Command::new(me).env("SLINT_BACKEND", "winit-software").spawn(); std::process::exit(0) }
    if let Err(e) = &ran { eprintln!("{e}") }
    finish(); std::process::exit(ran.is_err() as i32)
}
/// Leaves with the place safely sent, but never hangs on a server that has gone. On a Mac, Quit comes straight here.
pub fn finish() {
    static DONE: AtomicBool = AtomicBool::new(false); if DONE.swap(true, Relaxed) { return }
    let Some(core) = core() else { return };
    if let Some(win) = WIN.with(|w| w.borrow().as_ref().and_then(|w| w.upgrade())) { let s = win.window().size().to_logical(win.window().scale_factor()); if !win.window().is_maximized() && s.width > 300. { core.root.put("window.json", &(s.width, s.height)) } }
    CHECK.with(|c| if let Some(c) = c.borrow_mut().take() { let _ = std::fs::write(REPORT.get().unwrap(), c.join("\n") + "\nclosed properly\n"); });
    core.pause(); crate::ui::set_visible(false); let (tx, rx) = std::sync::mpsc::channel(); let c = core.clone(); std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(150)); c.flush(); let _ = tx.send(()); }); let _ = rx.recv_timeout(Duration::from_secs(4));
}
static REPORT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
thread_local!(static CHECK: RefCell<Option<Vec<String>>> = const { RefCell::new(None) });
/// `--check FOLDER`: opens for a few seconds, then leaves a picture of the window and a report. The build machines use it.
fn self_check(win: &crate::Main, to: PathBuf) {
    let _ = std::fs::create_dir_all(&to); let _ = REPORT.set(to.join("report.txt")); CHECK.with(|c| *c.borrow_mut() = Some(vec![format!("{NAME} {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH), format!("updates from: {}", made_for_this())]));
    let weak = win.as_weak();
    slint::Timer::single_shot(Duration::from_secs(7), move || {
        let note = |t: String| CHECK.with(|c| if let Some(c) = c.borrow_mut().as_mut() { c.push(t) });
        // Three seconds of silence must take about that long to be played.
        note(match Out::open(44100, 2) { Ok(mut o) => { let t = Instant::now(); match (0..30).try_for_each(|_| o.write(&[0.; 8820])) { Ok(()) => format!("sound: 3.0 s taken in {:.1} s", t.elapsed().as_secs_f64()), Err(e) => format!("sound: {e}") } } Err(e) => format!("sound: {e}") });
        if let Some(w) = weak.upgrade() {
            note(format!("media keys: {}", Media::open(&w).is_some())); note(format!("scale: {}", w.window().scale_factor()));
            match w.window().take_snapshot() {
                Ok(p) => { let b = p.as_bytes(); let first = &b[..4]; let odd = b.chunks_exact(4).filter(|x| *x != first).count(); let ok = image::save_buffer(to.join("window.png"), b, p.width(), p.height(), image::ExtendedColorType::Rgba8).is_ok(); note(format!("picture: {} by {}, {} drawn, saved {ok}", p.width(), p.height(), if odd * 200 > b.len() / 4 { "something" } else { "nothing" })) }
                Err(e) => note(format!("picture: {e}")),
            }
        }
        #[cfg(target_os = "macos")] crate::mac::quit();
        #[cfg(not(target_os = "macos"))] { let _ = slint::quit_event_loop(); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn never_over_another_file() { let d = std::env::temp_dir().join(util::uuid()); std::fs::create_dir_all(&d).unwrap(); let put = |n: &str| std::fs::write(d.join(n), b"x").unwrap(); assert_eq!(free_name(&d, "a.zip"), d.join("a.zip")); put("a.zip"); put("a (2).zip"); assert_eq!(free_name(&d, "a.zip"), d.join("a (3).zip")); assert_eq!(free_name(&d, "odd. "), d.join("odd")); }
}
