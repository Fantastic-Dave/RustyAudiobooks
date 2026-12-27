//! Connects the screens to the core. Runs on the UI thread; anything slow goes through `job`.
use crate::*;
use rustyaudiobooks_core::{api, core::{Core, Conflict, DlState, Download, Night, Play}, model::{self, Item, Lite, Match, Pick, Progress}, update, util};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[path = "pages.rs"]
mod pages;
#[path = "reader.rs"]
mod reader;
/// Covers kept in memory, and asked for at once. A computer shows many more at a time than a phone.
fn most() -> (usize, usize) { if util::PC.load(std::sync::atomic::Ordering::Relaxed) { (360, 150) } else { (60, 24) } }
const TINTS: [u32; 8] = [0x2a3fc0, 0x0e6b6b, 0x8e1230, 0x4b3a78, 0x96532f, 0x1f4d36, 0x17375e, 0x7a2f6b];
const REGIONS: [(&str, &str); 10] = [("us", "US"), ("uk", "UK"), ("ca", "Canada"), ("au", "Australia"), ("de", "Germany"), ("fr", "France"), ("es", "Spain"), ("it", "Italy"), ("in", "India"), ("jp", "Japan")];
const SORTS: [&str; 7] = ["Title", "Author", "Recently added", "Recently played", "Length", "Year", "Progress"];

pub struct Ui {
    pub win: Main, core: Arc<Core>, stack: Vec<Screen>, covers: HashMap<String, (Image, u64)>, asked: HashSet<String>, clock: u64, rev: u64, timer: Timer, toast: Timer,
    books: Rc<VecModel<Book>>, going: Rc<VecModel<Book>>, results: Rc<VecModel<Book>>, group: Rc<VecModel<Book>>, dls: Rc<VecModel<Book>>, shelves: Vec<Rc<VecModel<Book>>>, found: Rc<VecModel<Found>>, edge: Rc<VecModel<Seg>>,
    item: Option<Item>, group_id: String, groups: Vec<api::Group>, matches: Vec<Match>, chosen: usize, trail: Vec<(bool, String)>, on: BTreeMap<&'static str, bool>, chapters: Vec<model::Chapter>, region: String, clash: Option<Conflict>, clash_i: usize, night: Option<Night>, stop: usize, filter: usize, edge_key: (String, usize, usize), shown_now: (String, i64), last_refresh: Option<Instant>,
    pages: Vec<pages::Pg>, picked: Vec<String>, files: Option<Box<dyn FnOnce(&mut Ui, Vec<std::path::PathBuf>)>>, choice: Option<Rc<dyn Fn(&mut Ui, &str)>>, confirm: Option<pages::Act>, upload: Option<(Arc<std::sync::atomic::AtomicU64>, u64, Arc<std::sync::atomic::AtomicBool>)>, face: Option<(String, Image)>, srev: u64, polled: Instant, rd: Option<reader::Rd>, rd_job: u64, update: Option<update::Update>, update_pct: Option<Arc<std::sync::atomic::AtomicU32>> }
thread_local! { static UI: RefCell<Option<Ui>> = const { RefCell::new(None) }; }
pub fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> { UI.with(|u| u.try_borrow_mut().ok().and_then(|mut u| u.as_mut().map(f))) }
/// Runs `work` off the UI thread, then `done` back on it.
fn job<T: Send + 'static>(core: &Arc<Core>, work: impl FnOnce(&Arc<Core>) -> T + Send + 'static, done: impl FnOnce(&mut Ui, T) + Send + 'static) {
    let c = core.clone();
    std::thread::Builder::new().stack_size(1 << 20).spawn(move || { let r = work(&c); let _ = slint::invoke_from_event_loop(move || { with(|u| done(u, r)); }); }).ok();
}
fn s(x: impl AsRef<str>) -> SharedString { SharedString::from(x.as_ref()) }
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> { ModelRc::new(VecModel::from(v)) }
fn tint(id: &str) -> slint::Color { let h = id.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)); let c = TINTS[(h >> 3) as usize % TINTS.len()]; slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8) }
fn row(id: impl AsRef<str>, title: impl AsRef<str>, sub: impl AsRef<str>, right: impl AsRef<str>, on: bool) -> Row { Row { id: s(id), title: s(title), sub: s(sub), right: s(right), state: 0, on } }

// ---- pictures: one small queue, newest request first, so scrolling fast never piles up work ----
struct Queue { q: Mutex<Vec<(String, String, i64, bool)>>, cv: Condvar }
static PICS: Queue = Queue { q: Mutex::new(vec![]), cv: Condvar::new() };
pub fn decode(b: &[u8], max: u32) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let i = image::load_from_memory(b).ok()?;
    let i = if i.width().max(i.height()) > max { i.resize(max, max, image::imageops::FilterType::Triangle) } else { i }.into_rgb8();
    Some(SharedPixelBuffer::clone_from_slice(i.as_raw(), i.width(), i.height()))
}
fn picture_thread(core: Arc<Core>) {
    std::thread::Builder::new().name("covers".into()).spawn(move || loop {
        let (key, src, updated, big) = { let mut q = PICS.q.lock().unwrap(); loop { if let Some(x) = q.pop() { break x } q = PICS.cv.wait(q).unwrap() } };
        let max = if big { 640 } else { 320 };
        let px = if src.is_empty() { core.cover_file(key.split('@').next().unwrap(), updated).and_then(|p| std::fs::read(p).ok()) } else { core.api().ok().and_then(|a| a.picture(&src).ok()) }.and_then(|b| decode(&b, max));
        let _ = slint::invoke_from_event_loop(move || { with(|u| u.picture(key, px)); });
    }).unwrap();
}

/// Opens the main window. Safe to call again when Android recreates the screen.
pub fn open(core: Arc<Core>) -> Main {
    let win = Main::new().unwrap();
    static THREADS: std::sync::Once = std::sync::Once::new();
    { let c = core.clone(); THREADS.call_once(move || { picture_thread(c.clone()); picture_thread(c) }) }
    let app = win.global::<App>();
    app.on_act(|a, b| { let (a, b) = (a.to_string(), b.to_string()); if with(|u| u.act(&a, &b)).is_none() { let _ = slint::invoke_from_event_loop(move || { with(|u| u.act(&a, &b)); }); } });
    app.on_num(|a, v| { let a = a.to_string(); if with(|u| u.num(&a, v as f64)).is_none() { let _ = slint::invoke_from_event_loop(move || { with(|u| u.num(&a, v as f64)); }); } });
    app.on_page_tap(|a, d| { let a = a.to_string(); if with(|u| u.page_tap(&a, d)).is_none() { let _ = slint::invoke_from_event_loop(move || { with(|u| u.page_tap(&a, d)); }); } });
    app.on_page_edit(|a, b| { let (a, b) = (a.to_string(), b.to_string()); if with(|u| u.page_edit(&a, &b)).is_none() { let _ = slint::invoke_from_event_loop(move || { with(|u| u.page_edit(&a, &b)); }); } });
    app.on_para_y(|i, y| { let _ = slint::invoke_from_event_loop(move || { with(|u| u.para_y(i as usize, y)); }); });
    // Asked for while a list is being laid out, so it must wait its turn.
    app.on_need_cover(|id| { let _ = slint::invoke_from_event_loop(move || { with(|u| u.need(&id)); }); });
    let e = || Rc::new(VecModel::default());
    let mut u = Ui { win: win.clone_strong(), core, stack: vec![], covers: HashMap::new(), asked: HashSet::new(), clock: 0, rev: 0, timer: Timer::default(), toast: Timer::default(), books: e(), going: e(), results: e(), group: e(), dls: e(), shelves: vec![], found: Rc::new(VecModel::default()), edge: Rc::new(VecModel::default()), item: None, group_id: String::new(), groups: vec![], matches: vec![], chosen: 0, trail: vec![], on: BTreeMap::new(), chapters: vec![], region: "uk".into(), clash: None, clash_i: 0, night: None, stop: 0, filter: 0, edge_key: Default::default(), shown_now: Default::default(), last_refresh: None, pages: vec![], picked: vec![], files: None, choice: None, confirm: None, upload: None, face: None, srev: 0, polled: Instant::now(), rd: None, rd_job: 0, update: None, update_pct: None };
    app.set_desktop(util::PC.load(std::sync::atomic::Ordering::Relaxed)); app.set_books(ModelRc::from(u.books.clone())); app.set_going(ModelRc::from(u.going.clone())); app.set_results(ModelRc::from(u.results.clone())); app.set_group_books(ModelRc::from(u.group.clone())); app.set_downloads(ModelRc::from(u.dls.clone())); app.set_found(ModelRc::from(u.found.clone())); app.set_edge(ModelRc::from(u.edge.clone()));
    if u.core.account().is_some() { u.go(Screen::Home) } else { u.go(Screen::Login) }
    u.settings(); u.tick();
    UI.with(|x| *x.borrow_mut() = Some(u));
    set_visible(true);
    if let Some(b) = BACK_FROM.lock().unwrap().take() { came_back(b) }
    win
}
static BACK_FROM: Mutex<Option<String>> = Mutex::new(None);
/// The browser returned from single sign-on.
pub fn came_back(uri: String) { if with(|u| u.sso_done(uri.clone())).is_none() { *BACK_FROM.lock().unwrap() = Some(uri) } }
/// Files the person chose, already copied somewhere this app can read.
pub fn picked(v: Vec<std::path::PathBuf>) { with(|u| if let Some(f) = u.files.take() && !v.is_empty() { f(u, v) }); }
pub fn close() { UI.with(|x| x.borrow_mut().take()); }
/// Stops all screen updates while the app is in the background; playback doesn't need them.
pub fn set_visible(on: bool) {
    with(|u| {
        u.core.set_visible(on);
        if !on { u.keep_place(); u.core.flush_soon(); u.timer.stop(); return }
        u.timer.start(TimerMode::Repeated, Duration::from_millis(250), || { with(|u| u.tick()); });
        u.tick();
        if u.core.account().is_some() && u.last_refresh.is_none_or(|t| t.elapsed() > Duration::from_secs(120)) { u.refresh(false) }
        let x = u.core.settings(); if x.updates && (util::now_ms() - x.updates_seen).abs() > 86_400_000 { u.look_for_update(false) }
    });
}
/// Android didn't install the update. Nothing to say when the person was the one who said no.
pub fn install_failed(why: String) { with(|u| { u.update_pct = None; u.show_update(); if !why.is_empty() { u.toast(format!("The update wasn't installed: {why}")) } }); }
const UPDATE: &str = if cfg!(windows) { "RustyAudiobooks-Setup.exe" } else if cfg!(target_os = "android") { "update.apk" } else { "RustyAudiobooks-update" };
const KEYS: &str = if cfg!(target_os = "macos") { "Space: play or pause\nLeft, Right: skip back or forward\nShift with Left, Right: previous or next chapter\nUp, Down: volume\n< and >: slower or faster\nB: bookmark\nP: open the player\nCommand+F or /: search\nF5: refresh the library\nEsc: go back" } else { "Space: play or pause\nLeft, Right: skip back or forward\nShift with Left, Right: previous or next chapter\nUp, Down: volume\n< and >: slower or faster\nB: bookmark\nP: open the player\nCtrl+F or /: search\nF5: refresh the library\nEsc: go back" };
/// A key pressed on a computer. False when it means nothing here, so it can go to whatever has the focus.
pub fn key(k: &str, ctrl: bool, shift: bool) -> bool { with(|u| u.key(k, ctrl, shift)).unwrap_or(false) }
/// Shows a short message.
pub fn say(t: String) { with(|u| u.toast(t)); }
pub fn low_memory() { with(|u| u.drop_covers(8)); }
/// The Back gesture. With nowhere left to go back to, a phone asks before closing the app.
pub fn back() -> bool { with(|u| if !u.back() && !u.app().get_desktop() { u.ask_close() }); true }

impl Ui {
    fn app(&self) -> App<'_> { self.win.global::<App>() }
    fn lite(&self, id: &str) -> Option<Lite> { self.core.lite(id).or_else(|| self.item.as_ref().filter(|i| i.lite.id == id).map(|i| i.lite.clone())).or_else(|| self.core.cached_item(id).map(|i| i.lite)) }
    fn toast(&self, t: impl AsRef<str>) { self.app().set_toast(s(t)); self.toast.start(TimerMode::SingleShot, Duration::from_millis(3800), || { with(|u| u.app().set_toast("".into())); }); }
    fn err(&self, e: impl std::fmt::Display) { self.app().set_error(s(e.to_string())) }

    // ---- moving around ---------------------------------------------------------------------
    fn go(&mut self, sc: Screen) {
        let a = self.app(); a.set_typing(false); a.set_error("".into()); a.set_sheet(Sheet::None);
        let tab = [Screen::Home, Screen::Library, Screen::Downloads, Screen::More].iter().position(|t| *t == sc);
        if let Some(i) = tab { a.set_tab(i as i32); self.stack.clear(); self.trail.clear(); self.pages.clear(); self.close_book() }
        if self.stack.last() != Some(&sc) { self.stack.push(sc); match sc { Screen::Book => self.trail.push((true, self.item.as_ref().map(|i| i.lite.id.clone()).unwrap_or_default())), Screen::Group => self.trail.push((false, self.group_id.clone())), _ => () } }
        self.app().set_screen(sc);
        self.fill(sc);
    }
    fn back(&mut self) -> bool {
        let a = self.app();
        if a.get_sheet() != Sheet::None { a.set_sheet(Sheet::None); return true }
        a.set_error("".into());
        if self.stack.len() > 1 { let was = self.stack.pop().unwrap(); if was == Screen::Page { self.pages.pop(); } if was == Screen::Reader { self.close_book() } if matches!(was, Screen::Book | Screen::Group) { self.trail.pop(); } let sc = *self.stack.last().unwrap(); if matches!(sc, Screen::Book | Screen::Group) && let Some((b, id)) = self.trail.last().cloned() { if b { if self.item.as_ref().is_none_or(|i| i.lite.id != id) { self.item = self.core.cached_item(&id) } } else { self.group_id = id } } self.app().set_screen(sc); self.fill(sc); return true }
        if self.core.account().is_some() && self.stack.last() != Some(&Screen::Home) { self.go(Screen::Home); return true }
        false
    }
    /// The library's name and the list to pick another from. The sidebar and Classic's top bar offer them on every screen.
    fn names(&self) {
        let lib = self.core.library(); let a = self.app(); a.set_library_name(s(lib.as_ref().map_or("Library", |l| &l.name))); a.set_podcasts(lib.as_ref().is_some_and(|l| l.podcast));
        a.set_libraries(model(self.core.libraries().iter().map(|l| row(&l.id, &l.name, if l.podcast { "Podcasts" } else { "Audiobooks" }, "", lib.as_ref().is_some_and(|x| x.id == l.id))).collect()));
    }
    fn fill(&mut self, sc: Screen) {
        self.names();
        match sc { Screen::Home => self.home(), Screen::Library => self.library(), Screen::Group => self.show_group(), Screen::Search => { let q = self.app().get_query(); self.search(&q) } Screen::Book => self.show_item(), Screen::Downloads => self.show_downloads(), Screen::More => self.more(), Screen::Settings => self.settings(), Screen::Morning => self.show_night(), Screen::Conflict => self.show_clash(), Screen::Places => self.show_places(), Screen::Page => self.page_again(), Screen::Player | Screen::Bedtime => { self.edge_key = Default::default(); self.player() } _ => () }
    }
    fn tick(&mut self) {
        if self.update_pct.is_some() { self.show_update() }
        self.player();
        let a = self.app();
        a.set_online(self.core.is_online()); a.set_signed_out(self.core.account().is_some() && self.core.signed_out());
        if let Some(t) = self.core.note() { self.toast(t) }
        match self.stack.last() { Some(Screen::Page) => self.page_poll(), Some(Screen::Reader) => self.read_tick(), _ => () }
        let r = self.core.revision();
        if r != self.rev { self.rev = r; self.names(); if let Some(sc) = self.stack.last().copied() && matches!(sc, Screen::Home | Screen::Library | Screen::Book | Screen::Downloads | Screen::More | Screen::Group | Screen::Places) { self.fill(sc) } }
    }
    fn refresh(&mut self, say: bool) {
        self.last_refresh = Some(Instant::now()); self.app().set_refreshing(true);
        job(&self.core, |c| c.refresh_all(), move |u, r| { u.app().set_refreshing(false); match r { Ok(()) => if say { u.toast("Library is up to date.") }, Err(e) => { u.last_refresh = None; if say { u.toast(e.to_string()) } } } u.rev = 0; });
    }

    // ---- updates: only ever reached when the person has switched them on -------------------
    fn look_for_update(&mut self, say: bool) {
        if !self.core.settings().updates { return }
        job(&self.core, |c| { let r = update::check(env!("CARGO_PKG_VERSION")); if r.is_ok() { c.edit_settings(|x| x.updates_seen = util::now_ms()) } r }, move |u, r| {
            if !u.core.settings().updates { return }
            match r { Ok(x) => { if say && x.is_none() { u.toast("You have the newest version.") } u.update = x; u.show_update(); if say && u.update.is_some() { u.see_update() } } Err(e) => if say { u.toast(e) } }
        });
    }
    fn show_update(&mut self) {
        let a = self.app(); let pct = self.update_pct.as_ref().map(|p| p.load(std::sync::atomic::Ordering::Relaxed));
        let (t, x) = match (&self.update, pct) { (Some(u), Some(p)) => (format!("Getting version {}", u.version), if p < 100 { format!("{p}% downloaded") } else { (if util::PC.load(std::sync::atomic::Ordering::Relaxed) { "Opening it" } else { "Waiting for Android to install it" }).into() }), (Some(u), None) => (format!("Version {} is out", u.version), "Tap to see what's new".into()), _ => Default::default() };
        if a.get_update_title() != t.as_str() || a.get_update_text() != x.as_str() { a.set_update_title(s(t)); a.set_update_text(s(x)); if self.stack.last() == Some(&Screen::Settings) { self.settings() } }
    }
    fn see_update(&self) {
        let Some(u) = self.update.as_ref().filter(|_| self.update_pct.is_none()) else { return };
        let mut n: String = u.notes.lines().map(|l| l.trim_start_matches(['#', ' ']).replace("**", "").replace('`', "")).collect::<Vec<_>>().join("\n"); if n.chars().count() > 700 { n = n.chars().take(700).collect::<String>() + "…" }
        self.ask(&format!("Update to {}?", u.version), &format!("{n}\n\n{:.0} MB from GitHub. {}", u.size as f64 / 1e6, if cfg!(windows) { "The installer opens when it has arrived." } else if util::PC.load(std::sync::atomic::Ordering::Relaxed) { "It goes to your Downloads folder, for you to install." } else { "Android will ask before it installs." }), "Download", "update-get", "", false)
    }
    fn get_update(&mut self) {
        let Some(up) = self.update.clone().filter(|_| self.update_pct.is_none()) else { return };
        let p = Arc::new(std::sync::atomic::AtomicU32::new(0)); self.update_pct = Some(p.clone()); self.show_update();
        job(&self.core, move |c| { let f = c.cache.join(UPDATE); update::fetch(&up, &f, &p).map(|_| f) }, |u, r| match r { Ok(f) => { u.keep_place(); u.core.flush_soon(); crate::install(&f.to_string_lossy()) } Err(e) => { u.update_pct = None; u.show_update(); u.toast(e) } });
    }

    fn list_chapters(&self, n: &rustyaudiobooks_core::core::Snapshot) { let a = self.app(); a.set_now_chapter_ix(n.chapter as i32); a.set_now_chapters(model(n.chapters.iter().enumerate().map(|(i, c)| row(i.to_string(), &c.title, "", util::human((c.end - c.start) / n.speed), i == n.chapter)).collect())); }
    fn ask_close(&self) { let n = self.core.snapshot(); self.ask("Close RustyAudiobooks?", if n.playing { "Your book carries on playing. Pause it first if you want it to stop." } else { "Your place is saved." }, "Close", "leave", "", false) }
    fn key(&mut self, k: &str, ctrl: bool, shift: bool) -> bool {
        let a = self.app(); let sc = self.stack.last().copied();
        if a.get_screen() == Screen::Login { return k == "Escape" && a.get_can_cancel() && self.back() }
        if k == "Escape" { if a.get_typing() { a.set_typing(false) } return self.back() }
        if ctrl && k == "f" { self.act("open", "search"); return true }
        if a.get_typing() || ctrl || a.get_sheet() != Sheet::None { return false }
        if sc == Some(Screen::Reader) && matches!(k, "ArrowLeft" | "ArrowRight" | "PageUp" | "PageDown" | "Space") { let on = !matches!(k, "ArrowLeft" | "PageUp") && !(k == "Space" && shift); a.set_r_turn(a.get_r_turn() + if on { 1 } else { -1 }); a.set_r_way(on); return true }
        let v = self.core.settings().volume as f64;
        match (k, shift) {
            ("Space", _) => { if a.get_active() { self.act("toggle", "") } else { let c = self.core.clone(); std::thread::spawn(move || c.play_last()); } }
            ("ArrowLeft", false) => self.act("skip-back", ""), ("ArrowRight", false) => self.act("skip-forward", ""), ("ArrowLeft", true) => self.act("prev", ""), ("ArrowRight", true) => self.act("next", ""),
            ("ArrowUp", _) => self.num("volume", v + 0.05), ("ArrowDown", _) => self.num("volume", v - 0.05), ("<" | ",", _) => self.num("speed-by", -0.05), (">" | ".", _) => self.num("speed-by", 0.05),
            ("b", _) if a.get_active() && !a.get_now_podcast() => self.act("bookmark", ""), ("p", _) if a.get_active() => if sc == Some(Screen::Player) { self.back(); } else { self.act("open", "player") },
            ("/", _) => self.act("open", "search"), ("F5", _) => self.act("refresh", ""), _ => return false
        }
        true
    }

    // ---- covers ----------------------------------------------------------------------------
    fn book(&mut self, l: &Lite, ep: &str, p: Option<&Progress>, meta: String) -> Book {
        let k = model::key(&l.id, ep);
        self.clock += 1;
        let c = self.clock;
        let img = self.covers.get_mut(&l.id).map(|x| { x.1 = c; x.0.clone() });
        Book { id: s(&l.id), ep: s(ep), title: s(&l.title), sub: s(&l.author), meta: s(meta), loaded: img.is_some(), cover: img.unwrap_or_default(), has_cover: l.cover, progress: p.map_or(0., |p| p.fraction()) as f32, finished: p.is_some_and(|p| p.finished), downloaded: self.core.is_downloaded(&k), tint: tint(&l.id), picked: self.picked.iter().any(|x| *x == l.id), reading: l.ebook && l.duration < 1. }
    }
    fn need(&mut self, id: &str) {
        if self.covers.contains_key(id) { let i = self.covers[id].0.clone(); self.spread(id, Some(i)); return }
        if !self.asked.insert(id.into()) { return }
        let upd = self.lite(id).map_or(0, |l| l.updated);
        let mut q = PICS.q.lock().unwrap(); q.push((id.into(), String::new(), upd, false));
        // Rows that flew past don't need their covers any more; one that comes back asks again.
        if q.len() > most().1 && let Some(i) = q.iter().position(|x| !x.0.contains('@')) { let old = q.remove(i); self.asked.remove(&old.0); }
        drop(q); PICS.cv.notify_one();
    }
    fn picture(&mut self, key: String, px: Option<SharedPixelBuffer<Rgb8Pixel>>) {
        self.asked.remove(&key);
        let Some(px) = px else { return };
        if key.strip_suffix("@big").is_some_and(|k| self.app().get_now().id == k) {
            // The cover's average colour, for the Classic player's backdrop.
            let (mut c, mut n) = ([0u64; 3], 0); for p in px.as_slice().iter().step_by(37) { c[0] += p.r as u64; c[1] += p.g as u64; c[2] += p.b as u64; n += 1 }
            if n > 0 { self.app().set_now_color(slint::Color::from_rgb_u8((c[0] / n) as u8, (c[1] / n) as u8, (c[2] / n) as u8)) }
        }
        let img = Image::from_rgb8(px);
        if let Some(n) = key.strip_prefix("found@") { if let Ok(i) = n.parse::<usize>() { if let Some(mut f) = self.found.row_data(i) { f.cover = img.clone(); f.loaded = true; self.found.set_row_data(i, f) } if i == self.chosen { let a = self.app(); let mut p = a.get_picked(); p.cover = img; p.loaded = true; a.set_picked(p) } } return }
        if let Some(id) = key.strip_suffix("@big") {
            let a = self.app();
            let mut n = a.get_now(); if n.id == id { n.cover = img.clone(); n.loaded = true; a.set_now(n) }
            let mut b = a.get_book(); if b.id == id { b.cover = img; b.loaded = true; a.set_book(b) }
            return;
        }
        self.clock += 1;
        self.covers.insert(key.clone(), (img.clone(), self.clock));
        self.spread(&key, Some(img));
        let most = most().0; if self.covers.len() > most { self.drop_covers(most * 4 / 5) }
    }
    fn big(&mut self, id: &str, updated: i64) { let k = format!("{id}@big"); if self.asked.insert(k.clone()) { PICS.q.lock().unwrap().push((k, String::new(), updated, true)); PICS.cv.notify_one(); } }
    fn drop_covers(&mut self, keep: usize) {
        let mut v: Vec<(String, u64)> = self.covers.iter().map(|(k, x)| (k.clone(), x.1)).collect(); v.sort_by_key(|x| x.1);
        for (k, _) in v.iter().take(v.len().saturating_sub(keep)) { self.covers.remove(k); self.spread(k, None) }
    }
    /// Puts a picture into (or takes it out of) every row that shows this book.
    fn spread(&self, id: &str, img: Option<Image>) {
        let set = |b: &mut Book| { b.loaded = img.is_some(); b.cover = img.clone().unwrap_or_default() };
        for m in [&self.books, &self.going, &self.results, &self.group, &self.dls].into_iter().chain(&self.shelves) { for i in 0..m.row_count() { if let Some(mut b) = m.row_data(i) && b.id == id { set(&mut b); m.set_row_data(i, b) } } }
        let a = self.app(); let mut l = a.get_lead(); if l.id == id { set(&mut l); a.set_lead(l) }
    }

    // ---- home ------------------------------------------------------------------------------
    fn home(&mut self) {
        let going: Vec<(Lite, Progress, String)> = self.core.continuing().into_iter().filter_map(|p| { let l = self.lite(&p.item)?; let t = if p.episode.is_empty() { String::new() } else { self.core.cached_item(&p.item)?.episodes.iter().find(|e| e.id == p.episode)?.title.clone() }; Some((l, p, t)) }).take(6).collect();
        let mut rows = vec![];
        for (l, p, t) in &going { let sp = self.core.speed_for(&p.key()); let mut b = self.book(l, &p.episode, Some(p), if p.reading() { format!("{:.0}% read", p.read * 100.) } else { format!("{} left", util::human((p.duration - p.time) / sp)) }); if !t.is_empty() { b.sub = b.title.clone(); b.title = s(t) } rows.push(b) }
        let a = self.app(); a.set_has_lead(!rows.is_empty());
        if !rows.is_empty() {
            let (l, p, _) = &going[0]; let mut lead = rows.remove(0);
            let ch = self.core.cached_item(&l.id).filter(|_| p.episode.is_empty()).map(|i| i.display_chapters()).unwrap_or_else(|| vec![model::Chapter { start: 0., end: p.duration.max(1.), title: String::new() }]);
            let i = rustyaudiobooks_core::core::chapter_at(&ch, p.time);
            if ch.len() > 1 { lead.sub = s(&ch[i].title) }
            a.set_lead_edge(model(if p.reading() { vec![Seg { y: 0., h: 1., state: 1, fill: p.read as f32, ..Default::default() }] } else { segs(&ch, p.time, p.duration.max(1.)) })); if !lead.loaded && lead.has_cover { let id = lead.id.to_string(); a.set_lead(lead); self.need(&id) } else { a.set_lead(lead) }
        }
        self.going.set_vec(rows);
        let prog = self.core.all_progress();
        let lib: HashMap<String, Lite> = self.core.items().iter().map(|l| (l.id.clone(), l.clone())).collect();
        self.shelves.clear();
        let mut out = vec![];
        for sh in self.core.shelves() {
            if matches!(sh.id.as_str(), "continue-listening" | "newest-authors" | "recent-series" | "continue-reading") { continue }
            let v: Vec<Book> = sh.items.iter().filter_map(|(id, ep, t)| lib.get(id).map(|l| (l, ep, t))).map(|(l, ep, t)| { let p = prog.get(&model::key(&l.id, ep)); let mut b = self.book(l, ep, p, String::new()); if !ep.is_empty() { b.sub = b.title.clone(); b.title = s(t) } b }).collect();
            if v.is_empty() { continue }
            let label = match sh.id.as_str() { "recently-added" => "Just added", "listen-again" => "Listen again", "continue-series" => "Next in series", "discover" => "Something different", "newest-episodes" => "New episodes", _ => &sh.label };
            let m = Rc::new(VecModel::from(v)); self.shelves.push(m.clone()); out.push(Shelf { label: s(label), books: ModelRc::from(m) });
        }
        let a = self.app(); a.set_shelves(model(out));
        let c = self.core.conflicts(); a.set_has_conflict(!c.is_empty()); if let Some(c) = c.first() { a.set_conflict_text(s(format!("{} was played here and on another device.", c.title))) }
        let n = self.core.night(); a.set_has_night(n.is_some()); if let Some(n) = n { a.set_night_text(s(format!("{} stopped at {}.", n.title, util::hhmm(n.ended)))) }
    }

    // ---- library ---------------------------------------------------------------------------
    fn library(&mut self) {
        let lib = self.core.library(); let items = self.core.items(); let st = self.core.settings();
        let podcasts = lib.as_ref().is_some_and(|l| l.podcast);
        let a = self.app();
        a.set_as_grid(st.grid); a.set_sort_desc(st.desc);
        a.set_sorts(model(SORTS.iter().enumerate().map(|(i, n)| row(i.to_string(), n, "", "", i as u32 == st.sort)).collect()));
        let names = ["Everything", "Not started", "In progress", "Finished", "Downloaded", "No ASIN yet"];
        a.set_filters(model(names.iter().enumerate().map(|(i, n)| row(i.to_string(), n, "", "", i == self.filter)).collect())); a.set_filter_name(s(names[self.filter]));
        if podcasts && a.get_view() != 0 { a.set_view(0) }
        let view = a.get_view();
        if view == 0 {
            let prog = self.core.all_progress();
            let mut v: Vec<&Lite> = items.iter().filter(|l| { let p = prog.get(&l.id); match self.filter { 1 => p.is_none_or(|p| !p.finished && p.time < 1.), 2 => p.is_some_and(|p| !p.finished && p.time >= 1.), 3 => p.is_some_and(|p| p.finished), 4 => self.core.downloads().iter().any(|d| d.item == l.id && d.state == DlState::Done), 5 => l.asin.is_empty(), _ => true } }).collect();
            sort_items(&mut v, st.sort, &prog); if st.desc { v.reverse() }
            let v: Vec<Lite> = v.into_iter().cloned().collect();
            let rows: Vec<Book> = v.iter().map(|l| { let p = prog.get(&l.id); let m = if l.podcast { format!("{} episodes", l.episodes) } else { length(l, p) }; self.book(l, "", p, m) }).collect();
            let n = rows.len(); let a = self.app();
            a.set_count(s(if n == items.len() { format!("{n} {}", if podcasts { "podcasts" } else if n == 1 { "book" } else { "books" }) } else { format!("{n} of {}", items.len()) }));
            // Refreshing in place keeps the scroll position and avoids rebuilding rows that haven't changed.
            update(&self.books, rows);
        } else if view >= 6 {
            let want = view == 7;
            let show = move |u: &mut Ui| { let v: Vec<Row> = u.groups.iter().filter(|g| g.playlist == want).map(|g| row(format!("list:{}", g.id), &g.name, plural(g.items.len(), "book"), "", false)).collect(); let a = u.app(); a.set_count(s(plural(v.len(), if want { "playlist" } else { "collection" }))); a.set_groups(model(v)) };
            show(self);
            if !self.app().get_busy() { self.app().set_busy(true); job(&self.core, |c| c.groups(), move |u, r| { u.app().set_busy(false); if let Ok(g) = r { u.groups = g; if u.app().get_view() >= 6 { show(u) } } }) }
        } else { let v = groups(&items, view); let n = ["", "series", "author", "narrator", "genre", "tag"][view as usize]; let a = self.app(); a.set_count(s(if view == 1 { format!("{} series", v.len()) } else { plural(v.len(), n) })); a.set_groups(model(v)) }
    }
    fn show_group(&mut self) {
        let id = self.group_id.clone(); let (kind, name) = id.split_once(':').unwrap_or(("", ""));
        let items = self.core.items(); let prog = self.core.all_progress(); let a = self.app(); a.set_group_editable(false);
        let mut v: Vec<(Lite, String)> = vec![]; let mut title = name.to_string();
        match kind {
            "series" => { v = items.iter().filter_map(|l| l.series_list().into_iter().find(|x| x.0 == name).map(|x| (l.clone(), x.1))).collect(); v.sort_by(|a, b| num(&a.1).total_cmp(&num(&b.1)).then(a.0.sort_title.cmp(&b.0.sort_title))) }
            "list" => if let Some(g) = self.groups.iter().find(|g| g.id == name) { title = g.name.clone(); v = g.items.iter().filter_map(|(i, _)| self.lite(i)).map(|l| (l, String::new())).collect(); let acc = self.core.account(); a.set_group_editable(g.playlist || acc.is_some_and(|a| a.can_update)) },
            _ => { v = items.iter().filter(|l| match kind { "author" => l.authors().iter().any(|x| x == name), "narrator" => l.narrators().iter().any(|x| x == name), "genre" => l.genres.iter().any(|x| x == name), _ => l.tags.iter().any(|x| x == name) }).map(|l| (l.clone(), String::new())).collect(); v.sort_by(|a, b| a.0.sort_title.to_lowercase().cmp(&b.0.sort_title.to_lowercase())) }
        }
        let secs: f64 = v.iter().map(|x| x.0.duration).sum();
        a.set_group_title(s(title)); a.set_group_sub(s(format!("{}, {}", plural(v.len(), "book"), util::human(secs))));
        let rows: Vec<Book> = v.iter().map(|(l, q)| { let p = prog.get(&l.id); let m = length(l, p); self.book(l, "", p, if q.is_empty() { m } else { format!("Book {q}, {m}") }) }).collect();
        update(&self.group, rows);
    }
    fn search(&mut self, q: &str) {
        let q = q.trim().to_string();
        if q.is_empty() { self.results.set_vec(vec![]); self.app().set_group_results(model(vec![])); return }
        let items = self.core.items(); let prog = self.core.all_progress(); let ql = q.to_lowercase();
        let mut v: Vec<&Lite> = items.iter().filter(|l| l.matches(&q)).collect();
        v.sort_by_key(|l| (!l.title.to_lowercase().starts_with(&ql), !l.title.to_lowercase().contains(&ql), l.sort_title.to_lowercase()));
        let v: Vec<Lite> = v.into_iter().take(40).cloned().collect();
        let rows = v.iter().map(|l| { let p = prog.get(&l.id); let m = length(l, p); self.book(l, "", p, m) }).collect(); update(&self.results, rows);
        let mut g = vec![]; for (view, what) in [(1, "Series"), (2, "Author"), (3, "Narrator")] { g.extend(groups(&items, view).into_iter().filter(|r| r.title.to_lowercase().contains(&ql)).take(3).map(|mut r| { r.sub = s(format!("{what}, {}", r.sub)); r })) }
        self.app().set_group_results(model(g));
    }

    // ---- one book --------------------------------------------------------------------------
    fn open_item(&mut self, id: &str) {
        if id.is_empty() { return }
        let known = self.core.cached_item(id).or_else(|| self.lite(id).map(|l| Item { lite: l, ..Default::default() }));
        let same = self.item.as_ref().is_some_and(|i| i.lite.id == id);
        if !same { self.item = known; self.app().set_about_open(false) }
        if self.stack.last() == Some(&Screen::Player) { self.stack.pop(); }
        self.go(Screen::Book);
        let want = id.to_string();
        job(&self.core, { let id = want.clone(); move |c| c.item(&id) }, move |u, r| match r { Ok(i) => { if u.item.as_ref().is_none_or(|x| x.lite.id == want) { u.item = Some(i); if u.stack.last() == Some(&Screen::Book) { u.show_item() } } } Err(e) => if u.item.as_ref().is_none_or(|i| i.tracks.is_empty() && i.episodes.is_empty()) { u.err(e) } });
    }
    fn show_item(&mut self) {
        let Some(it) = self.item.clone() else { return };
        let l = self.core.lite(&it.lite.id).unwrap_or(it.lite.clone()); let p = self.core.progress(&l.id, "");
        let acc = self.core.account().unwrap_or_default();
        let mut b = self.book(&l, "", p.as_ref(), String::new());
        if !l.subtitle.is_empty() { b.sub = s(format!("{}\n{}", l.author, l.subtitle)) }
        let a = self.app(); let old = a.get_book(); if old.id == b.id && old.loaded { b.cover = old.cover; b.loaded = true }
        a.set_book(b); if l.cover { self.big(&l.id, l.updated) }
        let a = self.app();
        a.set_is_podcast(l.podcast); a.set_can_edit(acc.can_update); a.set_admin(acc.admin); a.set_can_upload(acc.can_upload); a.set_has_audio(!it.tracks.is_empty() || (it.ebooks.is_empty() && !l.ebook)); a.set_read_label(s(if it.ebooks.is_empty() && !l.ebook { String::new() } else { match p.as_ref().map(|p| p.read).filter(|r| *r > 0.002 && *r < 0.999) { Some(r) => format!("Read from {:.0}%", r * 100.), None => "Read".into() } })); a.set_can_download(acc.can_download && !(it.tracks.is_empty() && it.ebooks.is_empty())); a.set_about(s(&it.description));
        a.set_play_label(match &p { Some(p) if p.finished => "Play again".into(), Some(p) if p.time > 1. => s(format!("Play from {}", util::clock(p.time))), _ => "Play".into() });
        let d = self.core.download_state(&l.id); let (n, f, t) = dl(&d); a.set_dl_state(n); a.set_dl_frac(f); a.set_dl_text(s(t));
        let t = p.as_ref().filter(|p| !p.finished).map_or(0., |p| p.time); let done = p.as_ref().is_some_and(|p| p.finished);
        if !it.tracks.is_empty() {
            let ch = it.display_chapters(); let cur = rustyaudiobooks_core::core::chapter_at(&ch, t);
            a.set_chapters(model(ch.iter().enumerate().map(|(i, c)| { let on = i == cur && t > 1.; let mut r = row(format!("{}", c.start), &c.title, "", if on { format!("{} left", util::human(c.end - t)) } else { util::human(c.end - c.start) }, false); r.state = if done || c.end <= t { 2 } else { on as i32 }; r }).collect()));
        } else { a.set_chapters(model(vec![])) }
        a.set_episodes(model(it.episodes.iter().map(|e| { let k = model::key(&l.id, &e.id); let p = self.core.progress(&l.id, &e.id); let d = self.core.download_state(&k); let left = match &p { Some(p) if p.finished => "Finished".into(), Some(p) if p.time > 1. => format!("{} left", util::human(p.duration - p.time)), _ => util::human(e.track.duration) }; let date = if e.published > 0 { util::when(e.published).split(", ").next().unwrap_or("").to_string() + ", " } else { String::new() }; let mut r = row(&e.id, &e.title, format!("{date}{left}"), match &d { Some(d) if d.state != DlState::Done => "…", _ => "" }, d.as_ref().is_some_and(|d| d.state == DlState::Done)); r.state = if p.is_some_and(|p| p.finished) { 2 } else { 0 }; r }).collect()));
        let mut f = vec![]; let mut add = |id: String, t: &str, v: String| if !v.is_empty() { f.push(row(&id, t, v, "", !id.is_empty())) };
        for x in &it.series { add(format!("series:{}", x.0), "Series", if x.1.is_empty() { x.0.clone() } else { format!("{}, book {}", x.0, x.1) }) }
        for x in it.authors.iter().filter(|_| !l.podcast) { add(format!("author:{x}"), "Author", x.clone()) } for x in &it.narrators { add(format!("narrator:{x}"), "Narrator", x.clone()) }
        add(String::new(), "Length", if l.duration > 0. { util::human(l.duration) } else { String::new() }); add(String::new(), "Published", [it.publisher.clone(), l.year.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "));
        add(String::new(), "Genres", l.genres.join(", ")); add(String::new(), "Tags", l.tags.join(", ")); add(String::new(), "Language", it.language.clone()); add(String::new(), "ASIN", l.asin.clone());
        add(String::new(), "Files", match it.tracks.first() { Some(t) => format!("{} {}, {} kbps, {}", it.tracks.len(), t.ext.to_uppercase(), (t.bitrate + 500) / 1000, util::bytes(l.size)), None => String::new() });
        if let Some(e) = it.ebooks.first() { add(String::new(), "Ebook", format!("{}, {}", e.ext.to_uppercase(), util::bytes(e.size.max(1 << 20)))) }
        a.set_facts(model(f));
        a.set_bookmarks(model(self.core.bookmarks(&l.id).iter().map(|b| row(b.time.to_string(), &b.title, "", util::clock(b.time), false)).collect())); a.set_has_places(!l.podcast && !self.core.places(&l.id, "").is_empty());
        // A copy ending in "(enhanced)" is the same book, so offer both side by side.
        let base = base_title(&l.title); let mut v: Vec<Lite> = self.core.items().iter().filter(|x| !x.podcast && base_title(&x.title) == base && x.author == l.author).cloned().collect(); v.sort_by_key(|x| is_enhanced(&x.title));
        let show = v.len() > 1 && v.iter().any(|x| is_enhanced(&x.title));
        self.app().set_versions(model(if show { v.iter().map(|x| row(&x.id, if is_enhanced(&x.title) { "Enhanced" } else { "Original" }, util::bytes(x.size), "", x.id == l.id)).collect() } else { vec![] }));
    }
    fn play(&mut self, id: &str, ep: &str, at: Option<f64>) {
        if ep.is_empty() && self.lite(id).is_some_and(|l| l.ebook && l.duration < 1.) { return self.read(id, None) }
        let (id, ep) = (id.to_string(), ep.to_string());
        self.app().set_error("".into()); self.app().set_buffering(true);
        job(&self.core, move |c| c.play(&id, &ep, at), |u, r| match r { Ok(Play::Started) => { u.shown_now = Default::default(); u.go(Screen::Player) } Ok(Play::Choose(c)) => { u.clash = Some(c); u.clash_i = 0; u.go(Screen::Conflict) } Err(e) => { u.app().set_buffering(false); if u.stack.last() == Some(&Screen::Book) { u.err(e) } else { u.toast(e.to_string()) } } });
    }
    fn show_places(&mut self) { let (id, ep) = self.place_of(); let v = self.core.places(&id, &ep); self.app().set_places(model(v.iter().map(|p| row(p.time.to_string(), util::clock(p.time), format!("{}, {}", util::when(p.at), p.why.to_lowercase()), "", false)).collect())) }
    fn place_of(&self) -> (String, String) { if self.stack.iter().rev().nth(1) == Some(&Screen::Player) { let n = self.core.snapshot(); (n.item, n.episode) } else { (self.item.as_ref().map(|i| i.lite.id.clone()).unwrap_or_default(), String::new()) } }

    // ---- player ----------------------------------------------------------------------------
    fn player(&mut self) {
        let n = self.core.snapshot(); let a = self.app();
        a.set_active(n.active); a.set_playing(n.playing);
        if !n.active { if matches!(self.stack.last(), Some(Screen::Player | Screen::Bedtime)) { self.back(); } return }
        a.set_buffering(n.buffering);
        if self.shown_now != (model::key(&n.item, &n.episode), n.updated) {
            self.shown_now = (model::key(&n.item, &n.episode), n.updated); self.edge_key = Default::default();
            let l = self.lite(&n.item).unwrap_or(Lite { id: n.item.clone(), cover: n.cover, ..Default::default() }); let mut b = self.book(&l, &n.episode, None, String::new()); b.title = s(&n.title); b.sub = s(&n.author);
            self.app().set_now(b); if n.cover { self.big(&n.item, n.updated) }
        }
        let a = self.app(); let ch = &n.chapters; let c = ch.get(n.chapter).cloned().unwrap_or_default();
        a.set_chapter(s(if ch.len() > 1 { &c.title } else { &n.title })); a.set_frac((n.pos / n.duration.max(1.)) as f32); a.set_chapter_frac(((n.pos - c.start) / (c.end - c.start).max(1.)) as f32);
        a.set_left_chapter(s(if ch.len() > 1 { format!("{} left in chapter", util::human((c.end - n.pos) / n.speed)) } else { util::clock(n.pos) })); a.set_left_book(s(format!("{} left{}", util::human((n.duration - n.pos) / n.speed), if n.episode.is_empty() { " in book" } else { "" }))); a.set_pos(s(util::clock(n.pos)));
        a.set_speed(s(format!("{}×", n.speed))); a.set_speed_value(n.speed as f32); a.set_play_error(s(&n.error)); a.set_now_podcast(!n.episode.is_empty());
        a.set_undo(s(n.undo.map_or(String::new(), |t| format!("Return to {}", util::clock(t))))); let here = util::dev("Place saved on phone"); a.set_saved_ok(n.saved); a.set_saved(s(if n.saved { "Place saved on server" } else if n.online { "Saving your place…" } else { here.as_str() }));
        let st = self.core.settings(); a.set_locked(st.locked); a.set_back_label(s(format!("−{}", st.back))); a.set_fwd_label(s(format!("+{}", st.forward)));
        a.set_marked(self.core.bookmarks(&n.item).iter().any(|b| (b.time - n.pos).abs() < 3.));
        let mins = n.sleep.map(|x| (x / 60.).ceil().max(0.) as i64);
        a.set_sleep_on(n.sleep.is_some()); a.set_sleep_text(s(mins.map_or("Sleep timer".into(), |m| format!("{m} min")))); a.set_sleep_num(s(mins.map_or("Off".into(), |m| m.to_string()))); a.set_sleep_unit(s(if n.sleep_chapter { "to the chapter's end" } else if n.sleep.is_some() { if n.playing { "minutes to go" } else { "minutes, paused" } } else { "no sleep timer" }));
        a.set_chapter_stop(s(if n.sleep_chapter { "Stopping at end of chapter".into() } else { format!("Stop at end of chapter, {}", util::human((c.end - n.pos) / n.speed)) }));
        let f = n.sleep.map_or(0., |x| (x / 3600.).min(0.9999)); a.set_arc(s(if f > 0.002 { let t = f * std::f64::consts::TAU; format!("M 175 19 A 156 156 0 {} 1 {:.2} {:.2}", (f > 0.5) as i32, 175. + 156. * t.sin(), 175. - 156. * t.cos()) } else { String::new() }));
        if self.stack.last() != Some(&Screen::Player) { return }
        let key = (model::key(&n.item, &n.episode), n.chapter, ch.len());
        if self.edge_key != key { self.edge.set_vec(segs(ch, n.pos, n.duration)); self.edge_key = key; if self.app().get_wide() { self.list_chapters(&n) } } else if let Some(mut x) = self.edge.row_data(n.chapter) { x.fill = ((n.pos - c.start) / (c.end - c.start).max(0.1)) as f32; self.edge.set_row_data(n.chapter, x) }
    }
    fn show_night(&mut self) {
        self.night = self.core.night(); let Some(n) = &self.night else { self.back(); return };
        self.stop = n.stops.iter().position(|x| x.why.starts_with("You last")).unwrap_or(0);
        self.app().set_night_title(s(format!("{} played for {} last night.", n.title, util::human((n.ended - n.started) as f64 / 1000.)))); self.stops();
    }
    fn stops(&self) { let Some(n) = &self.night else { return }; let a = self.app(); a.set_stops(model(n.stops.iter().enumerate().map(|(i, x)| row(i.to_string(), &x.why, "", util::hhmm(x.at), i == self.stop)).collect())); a.set_stop_label(s(format!("Play from {}", n.stops.get(self.stop).map_or(String::new(), |x| util::hhmm(x.at))))) }
    fn show_clash(&mut self) {
        if self.clash.is_none() { self.clash = self.core.conflicts().into_iter().next() }
        let Some(c) = &self.clash else { self.back(); return }; let a = self.app();
        a.set_clash(s(format!("You listened to {} on this {} while it couldn't reach the server, and on another device too. Pick where to carry on.", c.title, util::dev("phone"))));
        a.set_clash_rows(model([&c.phone, &c.server].iter().enumerate().map(|(i, p)| { let mut r = row(i.to_string(), &p.why, util::clock(p.time), util::when(p.at), i == self.clash_i); r.state = (p.time / c.duration.max(1.) * 1000.) as i32; r }).collect()));
        a.set_clash_label(s(format!("Carry on from {}", util::clock(if self.clash_i == 0 { c.phone.time } else { c.server.time }))));
    }

    // ---- downloads, more, settings ---------------------------------------------------------
    fn show_downloads(&mut self) {
        let v = self.core.downloads(); let mut rows = vec![];
        for d in v.iter().rev() { let l = self.lite(&d.item).unwrap_or(Lite { id: d.item.clone(), ..Default::default() }); let p = self.core.progress(&d.item, &d.episode); let mut b = self.book(&l, &d.episode, p.as_ref(), dl(&Some(d.clone())).2); b.title = s(&d.title); b.sub = s(&d.author); b.downloaded = d.state == DlState::Done; if d.state == DlState::Running { b.progress = (d.done as f64 / d.total.max(1) as f64) as f32 } rows.push(b) }
        update(&self.dls, rows); let done: u64 = v.iter().map(|d| if d.state == DlState::Done { d.total } else { d.done }).sum(); self.app().set_dl_total(s(if v.is_empty() { String::new() } else { format!("{} on this {}", util::bytes(done), util::dev("phone")) }));
    }
    fn more(&mut self) {
        let a = self.app(); let acc = self.core.account().unwrap_or_default(); a.set_admin(acc.admin);
        a.set_accounts(model(self.core.accounts().iter().enumerate().map(|(i, x)| row(x.slug(), &x.username, x.server.split("://").last().unwrap_or(""), "", i == 0)).collect()));
        a.set_version(s(format!("RustyAudiobooks {}. Server {}.{}", env!("CARGO_PKG_VERSION"), acc.version, match self.core.unsynced() { 0 => "", _ => " Some listening is waiting to be sent." })));
        let items = self.core.items(); a.set_unmatched(items.iter().filter(|i| i.asin.is_empty() && !i.podcast).count() as i32); a.set_podcasts(self.core.library().is_some_and(|l| l.podcast)); a.set_count(s(format!("{} in {}", items.len(), self.core.library().map(|l| l.name).unwrap_or_default())));
        if a.get_week().row_count() == 0 { a.set_st_week("…".into()) }
        job(&self.core, |c| c.api().and_then(|a| Ok((a.stats()?, a.sessions(0)?))), |u, r| { let Ok((v, ss)) = r else { return }; let a = u.app(); let day = |i: i64| v["days"][util::ymd(util::now_ms() - i * 86_400_000)].as_f64().unwrap_or(0.); let w: Vec<f64> = (0..7).rev().map(day).collect(); let top = w.iter().cloned().fold(1., f64::max);
            a.set_week(model(w.iter().enumerate().map(|(i, x)| Bar { label: s(&util::DAYS[util::civil(util::now_ms() - (6 - i as i64) * 86_400_000).3][..1]), value: (x / top) as f32, text: s(util::human(*x)) }).collect())); a.set_st_week(s(util::human(w.iter().sum()))); a.set_st_today(s(util::human(v["today"].as_f64().unwrap_or(0.)))); a.set_st_total(s(util::human(v["totalTime"].as_f64().unwrap_or(0.)))); a.set_st_books(s(u.core.all_progress().values().filter(|p| p.finished).count().to_string()));
            a.set_sessions(model(ss["sessions"].as_array().into_iter().flatten().map(|x| row(x["libraryItemId"].as_str().unwrap_or(""), x["displayTitle"].as_str().unwrap_or(""), format!("{}, on {}", util::when(x["updatedAt"].as_i64().unwrap_or(0)), [&x["deviceInfo"]["model"], &x["deviceInfo"]["browserName"]].iter().find_map(|v| v.as_str().filter(|t| !t.is_empty())).unwrap_or("another device")), util::human(x["timeListening"].as_f64().unwrap_or(0.)), false)).collect())); });
    }
    fn settings(&mut self) {
        let x = self.core.settings(); let look = self.win.global::<T>(); look.set_theme(x.theme.min(2) as i32); look.set_design(if x.design < look.get_looks().row_count() as u32 { x.design as i32 } else { 0 }); let design = look.get_looks().row_data(look.get_design() as usize).map(|k| k.name).unwrap_or_default(); let a = self.app();
        let t = |id: &str, n: &str, d: &str, on: bool| { let mut r = row(id, n, d, "", on); r.state = 1; r }; let v = |id: &str, n: &str, d: &str, val: String| row(id, n, d, val, false);
        let mut r = vec![v("design", "Design", "Colours, type and layout", design.into()), v("theme", "Day or night", "", [&util::dev("Same as phone"), "Day", "Night"][x.theme.min(2) as usize].into()), v("speed", "Usual speed", "For books you haven't set a speed for", format!("{}×", x.speed)), v("back", "Skip back", "", format!("{} s", x.back)), v("forward", "Skip forward", "", format!("{} s", x.forward)), v("boost", "Volume boost", "For quiet recordings", if x.boost > 1. { format!("{}×", x.boost) } else { "Off".into() }),
            t("rewind", "Rewind a little after a break", "The longer you've been away, the further back", x.auto_rewind), t("headset", "Pause when headphones disconnect", "", x.stop_on_headset), t("shake", "Shake for 5 more minutes", "While the sleep timer is running", x.shake), t("wifi", "Download on Wi-Fi only", "", x.wifi_only),
            t("updates", "Look for app updates on GitHub", "Off unless you turn it on. Then it looks once a day. GitHub sees your IP address, nothing about your books.", x.updates),
            v("provider", "Match books using", "", provider_name(&x.provider)), v("clear", "Clear saved covers", "They download again as you browse", "Clear".into())];
        if x.updates { let i = r.iter().position(|l| l.id == "updates").map_or(r.len(), |i| i + 1); let now = if self.update_pct.is_some() { "Downloading".into() } else { self.update.as_ref().map_or("Check now".into(), |u| format!("Get {}", u.version)) }; r.insert(i, v("update-now", "App version", "", format!("{}. {now}", env!("CARGO_PKG_VERSION")))) }
        if self.core.root.dir.join("crash.txt").exists() { r.push(v("crash", "Share the last crash report", "Send it to whoever looks after this app", "Share".into())) }
        if util::PC.load(std::sync::atomic::Ordering::Relaxed) { r.retain(|l| !matches!(l.id.as_str(), "headset" | "shake" | "wifi")); r.push(v("keys", "Keyboard shortcuts", "", "Show".into())) }
        a.set_volume(x.volume); a.set_settings(model(r)); a.set_provider(s(provider_name(&x.provider)));
    }

    // ---- matching --------------------------------------------------------------------------
    fn pictures(&mut self, urls: Vec<String>) { let mut q = PICS.q.lock().unwrap(); for (i, u) in urls.into_iter().enumerate().rev() { if !u.is_empty() { q.push((format!("found@{i}"), u, 0, false)) } } PICS.cv.notify_all(); }
    fn show_diffs(&mut self) {
        let (Some(it), Some(m)) = (&self.item, self.matches.get(self.chosen)) else { return };
        let l = &it.lite; let ser = |v: &[(String, String)]| v.iter().map(|x| if x.1.is_empty() { x.0.clone() } else { format!("{} #{}", x.0, x.1) }).collect::<Vec<_>>().join(", "); let two = |a: &str, b: &str| if b.is_empty() { a.to_string() } else { format!("{a}: {b}") }; let com = |a: &str, b: &str| [a, b].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(", ");
        let all: Vec<(&'static str, &str, String, String)> = vec![("cover", "Cover", if l.cover { "The current cover".into() } else { String::new() }, if m.cover.is_empty() { String::new() } else { "The cover above".into() }), ("title", "Title", two(&l.title, &l.subtitle), two(&m.title, &m.subtitle)), ("author", "Author", l.author.clone(), m.author.clone()), ("narrator", "Narrator", it.narrators.join(", "), m.narrator.clone()), ("series", "Series", ser(&it.series), ser(&m.series)), ("genres", "Genres", l.genres.join(", "), m.genres.join(", ")), ("tags", "Tags", l.tags.join(", "), m.tags.join(", ")), ("publisher", "Publisher and year", com(&it.publisher, &l.year), com(&m.publisher, &m.year)), ("language", "Language", it.language.clone(), m.language.clone()), ("ids", "ASIN and ISBN", com(&l.asin, &it.isbn), com(&m.asin, &m.isbn)), ("description", "Description", it.description.clone(), util::plain(&m.description))];
        let rows = all.into_iter().filter(|x| !x.3.is_empty()).map(|(k, n, old, new)| Diff { id: s(k), label: s(n), old: s(old), new: s(new), on: *self.on.get(k).unwrap_or(&true) }).collect(); self.app().set_diffs(model(rows));
    }

    // ---- taps ------------------------------------------------------------------------------
    /// While the player is locked, nothing on it may move your place. Play, the sleep timer and headphone buttons still work.
    fn barred(&self, a: &str) -> bool { self.stack.last() == Some(&Screen::Player) && matches!(a, "seek-frac" | "chapter-frac" | "scrub" | "skip-back" | "skip-forward" | "next" | "prev" | "undo" | "chapter-sheet" | "bookmark") && self.core.settings().locked }
    fn num(&mut self, a: &str, v: f64) {
        if self.barred(a) { return }
        let n = self.core.snapshot(); let ch = n.chapters.get(n.chapter).cloned().unwrap_or_default();
        match a {
            "volume" => { let v = (v as f32).clamp(0., 1.); self.core.edit_settings(|x| x.volume = v); self.app().set_volume(v) }
            "view" => { self.app().set_view(v as i32); self.app().set_library_y(0.); self.library() }
            "seek-frac" => { self.core.seek(v * n.duration); self.app().set_scrub("".into()) }
            "chapter-frac" => self.core.seek(ch.start + v * (ch.end - ch.start)),
            "scrub" => { let t = v * n.duration; let i = rustyaudiobooks_core::core::chapter_at(&n.chapters, t); self.app().set_scrub(s(format!("Go to {}\n{}", util::clock(t), n.chapters.get(i).map_or("", |c| &c.title)))) }
            "speed" => self.core.set_speed(v), "speed-by" => self.core.set_speed(n.speed + v), _ => (),
        }
        self.player();
    }
    fn choosing(&self) { self.app().set_chosen_count(s(format!("{} chosen", self.picked.len()))) }
    fn sso_done(&mut self, uri: String) { self.app().set_busy(true); self.app().set_error("".into()); job(&self.core, move |c| c.sso_finish(&uri), |u, r| { u.app().set_busy(false); let signed = u.core.account().is_some() && !u.core.signed_out(); match r { Err(e) if !signed => { u.go(Screen::Login); u.err(e) } Err(e) => u.toast(e.to_string()), _ => { u.app().set_can_cancel(false); u.last_refresh = Some(Instant::now()); u.go(Screen::Home) } } }) }
    fn act(&mut self, a: &str, b: &str) {
        if self.barred(a) { return }
        let core = self.core.clone(); let id = self.item.as_ref().map(|i| i.lite.id.clone()).unwrap_or_default();
        match a {
            "back" => { self.back(); } "tab" => { let sc = match b { "library" => Screen::Library, "downloads" => Screen::Downloads, "more" => Screen::More, _ => Screen::Home }; if self.stack.last() == Some(&sc) { self.app().set_home_y(0.); self.app().set_library_y(0.) } self.go(sc) } "tab-library" => self.go(Screen::Library),
            "open" => match b {
                "search" => { self.app().set_query("".into()); self.go(Screen::Search) } "player" => self.go(Screen::Player), "bedtime" => { if let Some(n) = Some(core.snapshot()) && n.sleep.is_none() { } self.go(Screen::Bedtime) } "morning" => self.go(Screen::Morning), "places" => self.go(Screen::Places), "settings" => self.go(Screen::Settings), "stats" => self.go(Screen::Stats),
                "match" => { let Some(i) = &self.item else { return }; let a = self.app(); a.set_m_title(s(if i.lite.asin.is_empty() { base_title_keep(&i.lite.title) } else { i.lite.asin.clone() })); a.set_m_author(s(&i.lite.author)); a.set_searched(false); self.matches.clear(); self.found.set_vec(vec![]); self.providers(); self.go(Screen::FindMatch); self.act("match-search", "") }
                "edit" => { let Some(i) = self.item.clone() else { return }; let a = self.app(); a.set_e_title(s(&i.lite.title)); a.set_e_subtitle(s(&i.lite.subtitle)); a.set_e_author(s(i.authors.join(", "))); a.set_e_narrator(s(i.narrators.join(", "))); a.set_e_series(s(i.series.iter().map(|x| if x.1.is_empty() { x.0.clone() } else { format!("{} #{}", x.0, x.1) }).collect::<Vec<_>>().join(", "))); a.set_e_year(s(&i.lite.year)); a.set_e_publisher(s(&i.publisher)); a.set_e_genres(s(i.lite.genres.join(", "))); a.set_e_tags(s(i.lite.tags.join(", "))); a.set_e_language(s(&i.language)); a.set_e_asin(s(&i.lite.asin)); a.set_e_isbn(s(&i.isbn)); a.set_e_about(s(&i.description)); self.go(Screen::Edit) }
                "chapters" => { self.region = region_of(&core.settings().provider); let a = self.app(); a.set_c_asin(s(self.item.as_ref().map_or("", |i| &i.lite.asin))); a.set_c_note(s(if a.get_c_asin().is_empty() { "Match the book with Audible first and its ASIN fills itself in." } else { "" })); a.set_c_found(model(vec![])); self.regions(); self.go(Screen::Chapters) }
                "covers" => { let Some(i) = self.item.clone() else { return }; self.found.set_vec(vec![]); self.app().set_busy(true); self.go(Screen::Covers); job(&core, move |c| { let a = c.api()?; let mut v = a.covers(&c.settings().provider, &base_title_keep(&i.lite.title), &i.lite.author).unwrap_or_default(); if v.len() < 6 { for x in a.covers("best", &base_title_keep(&i.lite.title), &i.lite.author)? { if !v.contains(&x) { v.push(x) } } } v.truncate(24); Ok::<_, api::Err>(v) }, |u, r| { u.app().set_busy(false); match r { Ok(v) => { u.chosen = usize::MAX; u.found.set_vec(v.iter().map(|x| Found { id: s(x), meta: s(x.split("://").last().and_then(|x| x.split('/').next()).unwrap_or("")), ..Default::default() }).collect::<Vec<_>>()); u.pictures(v) } Err(e) => u.err(e) } }) }
                _ => (),
            },
            "sign-in" => {
                let a = self.app(); if a.get_busy() { return } a.set_error("".into()); a.set_busy(true);
                let (sv, us, pw, hd, ins) = (a.get_server().to_string(), a.get_user().to_string(), a.get_pass().to_string(), a.get_header().to_string(), a.get_insecure());
                let h = hd.split_once(':').map(|(k, v)| vec![(k.trim().to_string(), v.trim().to_string())]).unwrap_or_default();
                job(&core, move |c| c.sign_in(&sv, &us, &pw, h, ins), |u, r| { u.app().set_busy(false); let signed = u.core.account().is_some() && !u.core.signed_out(); match r { Err(e) if !signed => u.err(e), _ => { let a = u.app(); a.set_pass("".into()); a.set_can_cancel(false); u.last_refresh = Some(Instant::now()); u.go(Screen::Home) } } });
            }
            "sign-in-again" => { if let Some(x) = core.account() { let a = self.app(); a.set_server(s(&x.server)); a.set_user(s(&x.username)); a.set_insecure(x.insecure); a.set_can_cancel(true); if let Some(h) = x.headers.first() { a.set_header(s(format!("{}: {}", h.0, h.1))) } } self.go(Screen::Login) }
            "add-account" => { let a = self.app(); a.set_server("".into()); a.set_user("".into()); a.set_header("".into()); a.set_can_cancel(true); self.go(Screen::Login) }
            "account" => { if core.account().is_some_and(|a| a.slug() == b) { return } core.switch_account(b); self.item = None; self.drop_covers(0); self.go(Screen::Home); self.refresh(false) }
            "ask-sign-out" => self.ask("Sign out?", &format!("This removes your downloads from the {}.{}", util::dev("phone"), if core.unsynced() > 0 { " Some listening hasn't reached the server yet and may be lost." } else { "" }), "Sign out", "sign-out", "", true),
            "sign-out" => { job(&core, |c| c.sign_out(), |u, _| { u.item = None; u.drop_covers(0); if u.core.account().is_some() { u.go(Screen::Home) } else { let a = u.app(); a.set_can_cancel(false); a.set_user("".into()); u.stack.clear(); u.go(Screen::Login) } }) }
            "page" => self.open_page(b), "choice" => self.chosen_row(b), "confirmed" => if let Some(f) = self.confirm.take() { f(self, 0) },
            "sso" => { let a = self.app(); if a.get_busy() { return } if a.get_server().trim().is_empty() { return self.err("Enter your server's address first.") } a.set_error("".into()); a.set_busy(true); let (sv, hd, ins) = (a.get_server().to_string(), a.get_header().to_string(), a.get_insecure()); let h = hd.split_once(':').map(|(k, v)| vec![(k.trim().to_string(), v.trim().to_string())]).unwrap_or_default(); job(&core, move |c| c.sso_begin(&sv, h, ins), |u, r| { u.app().set_busy(false); match r { Ok(url) => crate::open_url(&url), Err(e) => u.err(e) } }) }
            "hide" => { let (i, e) = b.split_once('|').unwrap_or((b, "")); core.hide(i, e); self.app().set_sheet(Sheet::None); self.toast("Removed from Carry on. Playing it brings it back.") }
            "read" => { self.app().set_sheet(Sheet::None); self.read(&id, None) } "read-next" => self.read_turn(1), "read-prev" => self.read_turn(-1), "read-go" => self.read_go(b.parse().unwrap_or(0)), "read-size" => self.read_style(b.parse().unwrap_or(0), None), "read-face" => self.read_style(0, Some(b == "0")),
            "group-page" => { let g = self.group_id.clone(); let (k, n) = g.split_once(':').unwrap_or(("", "")); let one = |k: &str| format!("rename:{k}|{n}"); let p = match k { "author" => format!("author:{n}"), "series" => format!("series:{n}"), "list" => format!("list:{n}"), x => one(x) }; let acc = core.account().unwrap_or_default(); if (matches!(k, "tag" | "genre") && !acc.admin) || (k == "narrator" && !acc.can_update) { return self.toast("Your account can't change this.") } self.open_page(&p) }
            "choose-off" => { self.picked.clear(); self.app().set_choosing(false); self.library() } "choose-done" => if self.picked.is_empty() { self.toast("Tap the ones you want first.") } else { self.lists(); self.open_page("bulk") },
            "pick-all" => { let all: Vec<String> = (0..self.books.row_count()).filter_map(|i| self.books.row_data(i)).map(|b| b.id.to_string()).collect(); if self.picked.len() == all.len() { self.picked.clear() } else { self.picked = all } self.choosing(); self.library() }
            "book" if self.app().get_choosing() && self.stack.last() == Some(&Screen::Library) => { if let Some(i) = self.picked.iter().position(|x| x == b) { self.picked.remove(i); } else { self.picked.push(b.into()) } self.choosing(); self.library() }
            "refresh" => self.refresh(true), "book" => self.open_item(b), "group" => { self.group_id = b.into(); if self.stack.last() == Some(&Screen::Group) { self.stack.pop(); self.trail.pop(); } self.go(Screen::Group) }
            "play" => { let (i, e) = b.split_once('|').unwrap_or((b, "")); self.play(i, e, None) }
            "play-toggle" => { let (i, e) = b.split_once('|').unwrap_or((b, "")); let n = core.snapshot(); if n.active && n.item == i && n.episode == e { self.act("toggle", "") } else { self.play(i, e, None) } }
            "play-book" => self.play(&id, "", None), "play-at" => { let (i, e) = if self.stack.last() == Some(&Screen::Places) { self.place_of() } else { (id, String::new()) }; let t: f64 = b.parse().unwrap_or(0.); let n = core.snapshot(); if n.active && n.item == i && n.episode == e { core.seek(t + 0.01); if !n.playing { core.resume() } self.go(Screen::Player) } else { self.play(&i, &e, Some(t)) } }
            "leave" => crate::leave(),
            "lock" | "unlock" => { core.edit_settings(|x| x.locked = a == "lock"); self.app().set_locked(a == "lock"); }
            "toggle" => { std::thread::spawn(move || core.toggle()); } "skip-back" => core.skip(-(core.settings().back as f64)), "skip-forward" => core.skip(core.settings().forward as f64), "next" => core.next_chapter(), "prev" => core.prev_chapter(), "undo" => { core.undo(); self.edge_key = Default::default() }
            "chapter" => { core.chapter(b.parse().unwrap_or(0)); self.app().set_sheet(Sheet::None) }
            "chapter-sheet" => { let n = core.snapshot(); if n.chapters.len() < 2 { self.toast("This one has no chapters."); return } self.list_chapters(&n); self.app().set_sheet(Sheet::Chapters) }
            "bookmark" => if let Some(b) = core.add_bookmark(None) { self.toast(format!("Bookmarked {}.", util::clock(b.time))) },
            "sleep-more" => { let n = core.snapshot(); if n.sleep.is_some() { core.sleep_minutes((n.sleep.unwrap() / 60.).ceil() + 5.) } else { core.sleep_minutes(30.) } } "sleep-less" => { let n = core.snapshot(); if let Some(x) = n.sleep { core.sleep_minutes(((x / 60.).ceil() - 5.).max(5.)) } else { core.sleep_minutes(15.) } } "sleep-chapter" => core.sleep_chapter(), "sleep-off" => core.set_sleep(rustyaudiobooks_core::core::Sleep::Off),
            "pick-stop" => { self.stop = b.parse().unwrap_or(0); self.stops() } "night-play" => if let Some(n) = self.night.clone() && let Some(p) = n.stops.get(self.stop) { core.clear_night(); self.stack.retain(|x| *x != Screen::Morning); self.play(&n.item, &n.episode, Some(p.time)) }, "night-done" => { core.clear_night(); self.back(); }
            "open-conflict" => { self.clash = core.conflicts().into_iter().next(); self.clash_i = 0; self.go(Screen::Conflict) } "pick-clash" => { self.clash_i = b.parse().unwrap_or(0); self.show_clash() }
            "resolve" => if let Some(c) = self.clash.take() { let t = if self.clash_i == 0 { c.phone.time } else { c.server.time }; self.stack.retain(|x| *x != Screen::Conflict); job(&core, move |k| k.resolve(&c, t, true), |u, r| match r { Ok(()) => { u.shown_now = Default::default(); u.go(Screen::Player) } Err(e) => { u.go(Screen::Home); u.toast(e.to_string()) } }) },
            "query" => self.search(b), "sort" => { let n = b.parse().unwrap_or(0); core.edit_settings(|x| { x.sort = n; x.desc = matches!(n, 2 | 3 | 4 | 5 | 6) }); self.app().set_sheet(Sheet::None); self.app().set_library_y(0.); self.library() } "sort-dir" => { core.edit_settings(|x| x.desc = !x.desc); self.app().set_library_y(0.); self.library() } "filter" => { self.filter = b.parse().unwrap_or(0); self.app().set_sheet(Sheet::None); self.app().set_library_y(0.); self.library() } "toggle-grid" => { core.edit_settings(|x| x.grid = !x.grid); self.app().set_library_y(0.); self.library() }
            "library" => { core.select_library(b); self.app().set_sheet(Sheet::None); self.app().set_library_y(0.); self.app().set_view(0); self.filter = 0; self.app().set_home_y(0.);
                if self.stack.last() == Some(&Screen::Home) { self.fill(Screen::Home) } else { self.go(Screen::Library) } self.refresh(false) }
            "version" => { if b == id { return } let (Some(from), Some(to)) = (core.progress(&id, ""), core.lite(b)) else { return self.open_item(b) }; let t = core.progress(b, ""); if from.time > 1. && !from.finished && t.is_none_or(|t| t.updated < from.updated) { let d = from.duration.max(1.); core.set_place(b, "", (from.time / d * to.duration).min(to.duration - 1.), to.duration); } if self.stack.len() > 1 && self.stack.last() == Some(&Screen::Book) { self.stack.pop(); self.trail.pop(); } self.open_item(b) }
            "download" => match core.download_state(&id) { None => if let Some(i) = &self.item { core.download(i, "") }, Some(d) if d.state == DlState::Failed => if let Some(i) = &self.item { core.download(i, "") }, Some(d) if d.state == DlState::Done => self.act("ask-remove-dl", &format!("{id}|")), _ => core.remove_download(&id) },
            "download-ep" => { let k = model::key(&id, b); match core.download_state(&k) { Some(d) if d.state == DlState::Done => self.act("ask-remove-dl", &format!("{id}|{b}")), Some(d) if d.state != DlState::Failed => core.remove_download(&k), _ => if let Some(i) = &self.item { core.download(i, b) } } }
            "ask-remove-dl" => { let (i, e) = b.split_once('|').unwrap_or((b, "")); let k = model::key(i, e); match core.download_state(&k) { Some(d) if d.state == DlState::Done => self.ask("Remove this download?", &format!("{} stays on your server, and your place is kept.", d.title), "Remove", "remove-dl", &k, true), _ => core.remove_download(&k) } } "remove-dl" => core.remove_download(b),
            "finished" => { let f = core.progress(&id, "").is_some_and(|p| p.finished); core.set_finished(&id, "", !f); self.app().set_sheet(Sheet::None); self.toast(if f { "Marked as not finished." } else { "Marked as finished." }) } "ask-reset" => self.ask("Start again from the beginning?", "Your current place is kept under Earlier places.", "Start again", "reset", "", false), "reset" => { let d = self.item.as_ref().map_or(0., |i| i.lite.duration); core.set_place(&id, "", 0., d); self.toast("Back to the beginning.") }
            // matching
            "provider" => { core.edit_settings(|x| x.provider = b.into()); self.app().set_sheet(Sheet::None); self.settings(); self.providers() }
            "match-search" => { let a = self.app(); if a.get_m_title().trim().is_empty() { return } a.set_busy(true); a.set_error("".into()); let (t, au, p) = (a.get_m_title().to_string(), a.get_m_author().to_string(), core.settings().provider); let l = self.item.as_ref().map_or(0., |i| i.lite.duration); let want = id.clone();
                job(&core, move |c| c.api()?.search_match(&id, &p, t.trim(), au.trim()), move |u, r| { if u.item.as_ref().is_none_or(|i| i.lite.id != want) { return } let a = u.app(); a.set_busy(false); a.set_searched(true); match r { Ok(mut v) => { if l > 0. { v.sort_by_key(|m| if m.minutes > 0. { ((m.minutes * 60. - l).abs() > (l * 0.03).max(300.)) as u8 } else { 1 }) } u.chosen = usize::MAX; u.found.set_vec(v.iter().enumerate().map(|(i, m)| Found { id: s(i.to_string()), title: s(&m.title), sub: s(if m.narrator.is_empty() { m.author.clone() } else { format!("Read by {}", m.narrator) }), meta: s([if m.minutes > 0. { util::human(m.minutes * 60.) } else { String::new() }, m.year.clone(), if m.minutes > 0. && l > 0. && (m.minutes * 60. - l).abs() <= (l * 0.03).max(300.) { "same length as yours".into() } else { String::new() }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")), ..Default::default() }).collect::<Vec<_>>()); let urls = v.iter().map(|m| m.cover.clone()).collect(); u.matches = v; u.pictures(urls) } Err(e) => u.err(e) } }) }
            "match-pick" => { self.chosen = b.parse().unwrap_or(0); self.on.clear(); let Some(m) = self.matches.get(self.chosen).cloned() else { return }; let l = self.item.as_ref().map_or(0., |i| i.lite.duration); let a = self.app(); if let Some(f) = self.found.row_data(self.chosen) { a.set_picked(f) } a.set_length_note(s(if m.minutes > 0. && l > 0. && (m.minutes * 60. - l).abs() > (l * 0.03).max(300.) { format!("This edition runs {}, but yours runs {}. It may be a different recording.", util::human(m.minutes * 60.), util::human(l)) } else { String::new() }));
                if self.item.as_ref().is_some_and(|i| is_enhanced(&i.lite.title)) { self.on.insert("title", false); } self.app().set_write_tags(false); self.show_diffs(); self.go(Screen::Review) }
            "diff" => { if let Some(d) = self.app().get_diffs().iter().find(|d| d.id == b) { let k = ["cover", "title", "author", "narrator", "series", "genres", "tags", "publisher", "language", "ids", "description"].into_iter().find(|k| *k == b).unwrap(); self.on.insert(k, !d.on); } self.show_diffs() }
            "match-apply" => { let Some(m) = self.matches.get(self.chosen).cloned() else { return }; let g = |k: &str| *self.on.get(k).unwrap_or(&true); let p = Pick { cover: g("cover"), title: g("title"), author: g("author"), narrator: g("narrator"), series: g("series"), description: g("description"), publisher: g("publisher"), genres: g("genres"), tags: g("tags"), ids: g("ids"), language: g("language") }; let tags = self.app().get_write_tags(); self.app().set_busy(true); self.app().set_error("".into());
                job(&core, move |c| { let i = c.apply_match(&id, &m, &p)?; if tags { c.api()?.embed_tags(&id)? } Ok::<_, api::Err>((i, tags)) }, |u, r| { u.app().set_busy(false); match r { Ok((i, t)) => { u.updated(i); u.stack.retain(|x| !matches!(x, Screen::Review | Screen::FindMatch)); u.app().set_screen(Screen::Book); u.show_item(); u.toast(if t { "Book updated. The server is writing its tags now." } else { "Book updated." }) } Err(e) => u.err(e) } }) }
            "ask-embed" => self.ask("Write tags into the audio files?", "The server saves the title, author, series, cover and chapters inside the files themselves. It keeps a backup of the originals.", "Write tags", "embed", "", false), "embed" => job(&core, move |c| c.api()?.embed_tags(&id), |u, r| u.toast(match r { Ok(()) => "The server is writing the tags now.".into(), Err(e) => e.to_string() })),
            "cover-pick" => { let url = b.to_string(); self.app().set_busy(true); job(&core, move |c| { c.api()?.set_cover(&id, &url)?; c.item(&id) }, |u, r| { u.app().set_busy(false); match r { Ok(i) => { u.updated(i); u.back(); u.toast("Cover changed.") } Err(e) => u.err(e) } }) }
            "edit-save" => { let a = self.app(); let t = |x: SharedString| x.trim().to_string(); if t(a.get_e_title()).is_empty() { return self.err("Give the book a title.") } let names = |x: SharedString| model::split(&x); let old = self.item.as_ref().map(|i| i.description.clone()).unwrap_or_default();
                let mut m = serde_json::json!({"title": t(a.get_e_title()), "subtitle": t(a.get_e_subtitle()), "authors": names(a.get_e_author()).iter().map(|n| serde_json::json!({"name": n})).collect::<Vec<_>>(), "narrators": names(a.get_e_narrator()), "series": model::parse_series(&a.get_e_series()).iter().map(|x| serde_json::json!({"name": x.0, "sequence": x.1})).collect::<Vec<_>>(), "genres": names(a.get_e_genres()), "publishedYear": t(a.get_e_year()), "publisher": t(a.get_e_publisher()), "language": t(a.get_e_language()), "asin": t(a.get_e_asin()).to_uppercase(), "isbn": t(a.get_e_isbn())});
                // Only send the description when it was really edited, so its formatting survives.
                if a.get_e_about() != old { m["description"] = a.get_e_about().split('\n').filter(|l| !l.trim().is_empty()).map(|l| format!("<p>{}</p>", l.replace('&', "&amp;").replace('<', "&lt;"))).collect::<String>().into() }
                let body = serde_json::json!({"metadata": m, "tags": names(a.get_e_tags())}); a.set_busy(true); a.set_error("".into()); job(&core, move |c| c.edit_item(&id, body), |u, r| { u.app().set_busy(false); match r { Ok(i) => { u.updated(i); u.back(); u.toast("Details saved.") } Err(e) => u.err(e) } }) }
            "region" => { self.region = b.into(); self.regions() }
            "chapters-find" => { let a = self.app(); let asin = a.get_c_asin().trim().to_uppercase(); if asin.len() != 10 { return self.err("An ASIN has 10 letters and numbers.") } a.set_busy(true); a.set_error("".into()); a.set_c_found(model(vec![])); let rg = self.region.clone(); job(&core, move |c| c.api()?.find_chapters(&asin, &rg), |u, r| { u.app().set_busy(false); match r { Ok((mut ch, run)) => { let l = u.item.as_ref().map_or(0., |i| i.lite.duration); let run = if run > 0. { run } else { ch.last().map_or(0., |c| c.end) }; ch.retain(|c| c.start < l - 0.5); for i in 0..ch.len() { ch[i].end = ch.get(i + 1).map_or(l, |n| n.start) } let d = run - l; let a = u.app(); a.set_c_note(s(if d.abs() < 5. { format!("{} found. The length matches yours.", plural(ch.len(), "chapter")) } else { format!("{} found. Audible's edition is {} {} than yours, so the times may be off.", plural(ch.len(), "chapter"), util::human(d.abs()), if d > 0. { "longer" } else { "shorter" }) })); a.set_c_found(model(ch.iter().map(|c| row("", &c.title, "", util::clock(c.start), false)).collect())); u.chapters = ch } Err(e) => { u.app().set_c_note("".into()); u.err(e) } } }) }
            "chapters-use" => { let ch = self.chapters.clone(); self.app().set_busy(true); job(&core, move |c| c.set_chapters(&id, &ch), |u, r| { u.app().set_busy(false); match r { Ok(i) => { u.updated(i); u.back(); u.toast("Chapters updated.") } Err(e) => u.err(e) } }) }
            "ask-match-all" => { let n = self.app().get_unmatched(); let p = provider_name(&core.settings().provider); self.ask(&format!("Match {}?", plural(n as usize, "book")), &format!("The server looks each one up on {p} and fills in missing details, tags and covers. Details already there are kept. Its first guess can be wrong, so check a few afterwards."), "Match them", "match-all", "", false) }
            "match-all" => job(&core, |c| { let v: Vec<String> = c.items().iter().filter(|i| i.asin.is_empty() && !i.podcast).map(|i| i.id.clone()).collect(); let a = c.api()?; for x in v.chunks(50) { a.quick_match(x, &c.settings().provider, false)? } Ok::<_, api::Err>(()) }, |u, r| u.toast(match r { Ok(()) => "The server is matching them now. Refresh in a few minutes.".into(), Err(e) => e.to_string() })),
            "scan" => job(&core, |c| { let l = c.library().ok_or(api::Err::SignedOut)?; c.api()?.scan(&l.id) }, |u, r| u.toast(match r { Ok(()) => "The server is scanning now. Refresh in a minute.".into(), Err(e) => e.to_string() })),
            // lists
            "add-to" => { let a = self.app(); a.set_new_name("".into()); a.set_new_playlist(true); self.add_rows(); self.app().set_sheet(Sheet::AddTo); job(&core, |c| c.groups(), |u, r| if let Ok(g) = r { u.groups = g; u.add_rows() }) }
            "add-row" => if let Some(g) = self.groups.iter().find(|g| g.id == b).cloned() { let has = g.items.iter().any(|x| x.0 == id && x.1.is_empty()); let n = g.name.clone(); job(&core, move |c| { let a = c.api()?; if has { a.remove_from_group(&g, &id)? } else { a.add_to_group(&g, &id)? } c.groups() }, move |u, r| match r { Ok(g) => { u.groups = g; u.add_rows(); u.toast(if has { format!("Removed from {n}.") } else { format!("Added to {n}.") }) } Err(e) => u.toast(e.to_string()) }) },
            "new-list" => { let (n, p) = (self.app().get_new_name().trim().to_string(), self.app().get_new_playlist()); if n.is_empty() { return } self.app().set_sheet(Sheet::None); let t = n.clone(); job(&core, move |c| { let l = c.library().ok_or(api::Err::SignedOut)?; c.api()?.create_group(&l.id, &n, p, &id)?; c.groups() }, move |u, r| match r { Ok(g) => { u.groups = g; u.toast(format!("Added to {t}.")) } Err(e) => u.toast(e.to_string()) }) }
            "group-remove" => { let g = self.group_id.strip_prefix("list:").and_then(|x| self.groups.iter().find(|g| g.id == x)).cloned(); if let Some(g) = g { let i = b.to_string(); job(&core, move |c| { c.api()?.remove_from_group(&g, &i)?; c.groups() }, |u, r| match r { Ok(g) => { u.groups = g; u.show_group() } Err(e) => u.toast(e.to_string()) }) } }
            "ask-delete-group" => { let t = self.app().get_group_title(); self.ask(&format!("Delete {t}?"), "The books themselves stay in your library.", "Delete", "delete-group", "", true) } "delete-group" => { let g = self.group_id.strip_prefix("list:").and_then(|x| self.groups.iter().find(|g| g.id == x)).cloned(); if let Some(g) = g { job(&core, move |c| { c.api()?.delete_group(&g)?; c.groups() }, |u, r| match r { Ok(g) => { u.groups = g; u.back(); } Err(e) => u.toast(e.to_string()) }) } }
            "update-see" => self.see_update(), "update-get" => { self.app().set_sheet(Sheet::None); self.get_update() }
            "design" => { let n = b.parse().unwrap_or(0); core.edit_settings(|x| x.design = n); self.settings() } "mode" => { let n = b.parse().unwrap_or(0); core.edit_settings(|x| x.theme = n); self.settings() }
            "setting" => {
                fn next<T: PartialEq + Copy>(v: &[T], x: T) -> T { v[(v.iter().position(|y| *y == x).map_or(0, |i| i + 1)) % v.len()] }
                match b { "keys" => { self.ask("Keyboard shortcuts", KEYS, "Done", "nothing", "", false); return } "updates" => { let on = !core.settings().updates; core.edit_settings(|x| { x.updates = on; x.updates_seen = 0 }); if on { self.look_for_update(true) } else { self.update = None; self.show_update(); let _ = std::fs::remove_file(core.cache.join(UPDATE)); } } "update-now" => if self.update.is_some() { self.see_update() } else { self.look_for_update(true) }, "design" => { self.go(Screen::Designs); return } "provider" => { self.providers(); self.app().set_sheet(Sheet::Provider) } "clear" => { let _ = std::fs::remove_dir_all(core.cache.join("covers")); let _ = std::fs::create_dir_all(core.cache.join("covers")); self.drop_covers(0); self.toast("Saved covers cleared.") } "crash" => crate::share(&std::fs::read_to_string(core.root.dir.join("crash.txt")).unwrap_or_default()),
                    _ => core.edit_settings(|x| match b { "theme" => x.theme = (x.theme + 1) % 3, "speed" => x.speed = next(&[1., 1.1, 1.2, 1.25, 1.3, 1.4, 1.5, 1.75, 2.], x.speed), "back" => x.back = next(&[10, 15, 30, 60], x.back), "forward" => x.forward = next(&[10, 15, 30, 60], x.forward), "boost" => x.boost = next(&[1., 1.5, 2., 3.], x.boost), "rewind" => x.auto_rewind = !x.auto_rewind, "headset" => x.stop_on_headset = !x.stop_on_headset, "shake" => x.shake = !x.shake, "wifi" => x.wifi_only = !x.wifi_only, _ => () }) }
                self.settings()
            }
            _ => eprintln!("unhandled tap {a} {b}"),
        }
        self.player();
    }
    fn updated(&mut self, i: Item) { let id = i.lite.id.clone(); self.covers.remove(&id); self.spread(&id, None); let a = self.app(); let mut b = a.get_book(); if b.id == id { b.loaded = false; b.cover = Default::default(); a.set_book(b) } self.item = Some(i); }
    fn ask(&self, t: &str, x: &str, yes: &str, act: &str, arg: &str, danger: bool) { let a = self.app(); a.set_q_title(s(t)); a.set_q_text(s(x)); a.set_q_yes(s(yes)); a.set_q_act(s(act)); a.set_q_arg(s(arg)); a.set_q_danger(danger); a.set_sheet(Sheet::Confirm) }
    fn add_rows(&self) { let id = self.item.as_ref().map(|i| i.lite.id.clone()).unwrap_or_default(); let can = self.core.account().is_some_and(|a| a.can_update); self.app().set_add_rows(model(self.groups.iter().filter(|g| g.playlist || can).map(|g| row(&g.id, &g.name, if g.playlist { "Playlist" } else { "Collection" }, "", g.items.iter().any(|x| x.0 == id && x.1.is_empty()))).collect())) }
    fn regions(&self) { self.app().set_c_regions(model(REGIONS.iter().map(|(c, n)| row(c, n, "", "", *c == self.region)).collect())) }
    fn providers(&mut self) {
        let cur = self.core.settings().provider; let show = |u: &Ui, v: &[(String, String)]| { let cur = u.core.settings().provider; u.app().set_providers(model(v.iter().map(|(k, n)| row(k, n, "", "", *k == cur)).collect())); u.app().set_provider(s(v.iter().find(|x| x.0 == cur).map_or(provider_name(&cur), |x| x.1.clone()))) };
        let mut base: Vec<(String, String)> = REGIONS.iter().map(|(c, _)| { let k = if *c == "us" { "audible".to_string() } else { format!("audible.{c}") }; let n = provider_name(&k); (k, n) }).collect(); base.sort_by_key(|x| x.0 != cur); show(self, &base);
        job(&self.core, |c| c.api()?.providers(), move |u, r| if let Ok(mut v) = r { v.sort_by_key(|x| (!x.0.starts_with("audible"), x.0 != cur)); show(u, &v) });
    }
}

// ---- small helpers ---------------------------------------------------------------------------
fn provider_name(p: &str) -> String { match p { "audible" => "Audible.com".into(), "audible.uk" => "Audible.co.uk".into(), "audible.au" => "Audible.com.au".into(), "audible.jp" => "Audible.co.jp".into(), "google" => "Google Books".into(), "itunes" => "iTunes".into(), "openlibrary" => "Open Library".into(), x if x.starts_with("audible.") => format!("Audible{}", &x[7..]), x => x.trim_start_matches("custom-").into() } }
fn region_of(p: &str) -> String { p.strip_prefix("audible.").unwrap_or("us").to_string() }
fn is_enhanced(t: &str) -> bool { t.trim_end().to_lowercase().ends_with("(enhanced)") }
fn base_title_keep(t: &str) -> String { if is_enhanced(t) { t[..t.to_lowercase().rfind("(enhanced)").unwrap_or(t.len())].trim().to_string() } else { t.to_string() } }
fn base_title(t: &str) -> String { base_title_keep(t).to_lowercase() }
fn plural(n: usize, w: &str) -> String { if n == 1 { format!("1 {w}") } else { format!("{n} {w}s") } }
fn num(x: &str) -> f64 { x.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse().unwrap_or(1e9) }
fn length(l: &Lite, p: Option<&Progress>) -> String { match p { Some(p) if p.finished => "Finished".into(), Some(p) if p.time > 1. => format!("{} left", util::human(p.duration - p.time)), _ if l.duration > 0. => util::human(l.duration), _ if l.ebook => "Ebook only".into(), _ => String::new() } }
fn dl(d: &Option<Download>) -> (i32, f32, String) { match d { None => (0, 0., String::new()), Some(d) => { let f = d.done as f32 / d.total.max(1) as f32; match d.state { DlState::Done => (3, 1., util::bytes(d.total)), DlState::Running => (2, f, format!("Downloading, {} of {}", util::bytes(d.done), util::bytes(d.total))), DlState::Failed => (4, f, d.error.clone()), _ => (1, f, "Waiting to download".into()) } } } }
fn segs(ch: &[model::Chapter], pos: f64, dur: f64) -> Vec<Seg> { let c = rustyaudiobooks_core::core::chapter_at(ch, pos); let d = dur.max(1.); ch.iter().enumerate().map(|(i, x)| Seg { y: (x.start / d) as f32, h: ((x.end - x.start) / d) as f32, label: s((i + 1).to_string()), state: if i < c { 2 } else { (i == c) as i32 }, fill: ((pos - x.start) / (x.end - x.start).max(0.1)).clamp(0., 1.) as f32 }).collect() }
fn sort_items(v: &mut [&Lite], by: u32, prog: &HashMap<String, Progress>) {
    let t = |l: &Lite| l.sort_title.to_lowercase();
    match by { 1 => v.sort_by_key(|l| (l.author_lf.to_lowercase(), l.series.to_lowercase(), t(l))), 2 => v.sort_by_key(|l| l.added), 3 => v.sort_by_key(|l| prog.get(&l.id).map_or(0, |p| p.updated)), 4 => v.sort_by(|a, b| a.duration.total_cmp(&b.duration)), 5 => v.sort_by_key(|l| (l.year.clone(), t(l))), 6 => v.sort_by(|a, b| prog.get(&a.id).map_or(0., |p| p.fraction()).total_cmp(&prog.get(&b.id).map_or(0., |p| p.fraction()))), _ => v.sort_by_key(|l| t(l)) }
}
fn groups(items: &[Lite], view: i32) -> Vec<Row> {
    let mut m: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for l in items { let (names, _k) = match view { 1 => (l.series_list().into_iter().map(|x| x.0).collect(), 0), 2 => (l.authors(), 0), 3 => (l.narrators(), 0), 4 => (l.genres.clone(), 0), _ => (l.tags.clone(), 0) }; let names: Vec<String> = names; for n in names { m.entry(n.to_lowercase()).or_insert((n, 0)).1 += 1 } }
    let k = ["", "series", "author", "narrator", "genre", "tag"][view as usize];
    m.into_values().map(|(n, c)| row(format!("{k}:{n}"), &n, plural(c, "book"), "", false)).collect()
}
/// Changes only the rows that differ.
fn update<T: Clone + PartialEq + 'static>(m: &VecModel<T>, v: Vec<T>) {
    if m.row_count() != v.len() { m.set_vec(v); return }
    for (i, x) in v.into_iter().enumerate() { if m.row_data(i).as_ref() != Some(&x) { m.set_row_data(i, x) } }
}
