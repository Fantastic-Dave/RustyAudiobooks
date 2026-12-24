//! The app's single source of truth: library, progress, playback, downloads and syncing.
//! It lives for the whole process, so playback carries on when the screen goes away.
use crate::api::{self, Account, Api, Err as ApiErr, Group, Res, Shelf};
use crate::engine::{Cmd, Engine, Src, Status};
use crate::model::*;
use crate::store::Store;
use crate::util::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings { pub speed: f64, pub back: u32, pub forward: u32, pub auto_rewind: bool, pub boost: f32, pub sleep_mins: u32, pub shake: bool, pub wifi_only: bool, pub provider: String, pub library: String, pub stop_on_headset: bool, pub sort: u32, pub desc: bool, pub grid: bool, pub theme: u32, pub design: u32, /** ask GitHub about new versions; off unless the person turns it on */ pub updates: bool, pub updates_seen: i64, /** player controls locked against stray touches */ pub locked: bool, /** on a computer: 0 to 1 */ pub volume: f32, pub read_size: u32, pub read_plain: bool }
impl Default for Settings { fn default() -> Self { Self { speed: 1., back: 30, forward: 30, auto_rewind: true, boost: 1., sleep_mins: 25, shake: true, wifi_only: false, provider: "audible.uk".into(), library: String::new(), stop_on_headset: true, sort: 0, desc: false, grid: true, theme: 0, design: 0, updates: false, updates_seen: 0, locked: false, volume: 1., read_size: 18, read_plain: false } } }

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Conflict { pub key: String, pub item: String, pub episode: String, pub title: String, pub duration: f64, pub phone: Place, pub server: Place }
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Night { pub item: String, pub episode: String, pub title: String, pub started: i64, pub ended: i64, pub stops: Vec<Place> }

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub enum DlState { #[default] Queued, Running, Done, Failed, Paused }
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Download { pub key: String, pub item: String, pub episode: String, pub title: String, pub author: String, pub state: DlState, pub done: u64, pub total: u64, pub error: String }

#[derive(Default)]
struct Db {
    libs: Vec<Library>, items: HashMap<String, Arc<Vec<Lite>>>, shelves: HashMap<String, Vec<Shelf>>, progress: HashMap<String, Progress>, bookmarks: Vec<Bookmark>,
    outbox: Vec<Session>, conflicts: BTreeMap<String, Conflict>, speeds: HashMap<String, f64>, downloads: Vec<Download>, night: Option<Night>,
    /// Bookmark and finished changes made offline, replayed in order.
    todo: Vec<Value>,
    /// Series kept off the home screen.
    hidden_series: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sleep { Off, At(f64), /** the time in the book to stop at */ Chapter(f64) }
struct Now {
    item: Arc<Item>, episode: String, key: String, title: String, author: String, chapters: Arc<Vec<Chapter>>, duration: f64, local: bool,
    session: Session, sleep: Sleep, sleep_total: f64, undo: Option<f64>, last: Instant, saved: Instant, synced: Instant, paused_at: Option<i64>, was_playing: bool,
    chapter: usize, night: Vec<Place>, touched: Place, failures: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub active: bool, pub item: String, pub episode: String, pub title: String, pub author: String, pub cover: bool, pub updated: i64, pub pos: f64, pub duration: f64, pub playing: bool, pub buffering: bool, pub error: String,
    pub chapters: Arc<Vec<Chapter>>, pub chapter: usize, pub speed: f64, pub sleep: Option<f64>, pub sleep_total: f64, pub sleep_chapter: bool, pub undo: Option<f64>, pub saved: bool, pub online: bool, pub local: bool,
}

pub struct Core {
    pub root: Store, pub cache: PathBuf, accounts: Mutex<Vec<Account>>, api: RwLock<Option<Arc<Api>>>, store: RwLock<Store>, db: Mutex<Db>, pub engine: Engine, now: Mutex<Option<Now>>, settings: RwLock<Settings>,
    /// Goes up whenever lists on screen may have changed.
    pub rev: AtomicU64, dl_wake: std::sync::Condvar, dl_lock: Mutex<()>, dl_cancel: AtomicBool, sync_lock: Mutex<()>, device: RwLock<Value>, hook: RwLock<Option<Box<dyn Fn(&Snapshot) + Send + Sync>>>, metered: RwLock<Option<Box<dyn Fn() -> bool + Send + Sync>>>,
    visible: AtomicBool, pub live: AtomicBool, tasks: Mutex<Vec<Task>>, notes: Mutex<Vec<String>>,
    /// Goes up when lists, podcast downloads or server work change.
    pub server_rev: AtomicU64,
}
static CORE: OnceLock<Arc<Core>> = OnceLock::new();
pub fn core() -> Option<Arc<Core>> { CORE.get().cloned() }

/// Work the server is doing, such as making an M4B.
#[derive(Clone, Debug, Default)]
pub struct Task { pub id: String, pub action: String, pub title: String, pub item: String, pub progress: f64, pub done: bool, pub failed: bool, pub error: String }
pub enum Play { Started, Choose(Conflict) }

impl Core {
    /// Starts the core once per process; later calls return the running one.
    pub fn init(data: &Path, cache: &Path) -> Arc<Core> {
        CORE.get_or_init(|| { let c = Self::build(data, cache); c.clone().spawn(); c }).clone()
    }
    pub fn build(data: &Path, cache: &Path) -> Arc<Core> {
        let root = Store::new(data);
        let _ = std::fs::create_dir_all(cache.join("covers"));
        let accounts: Vec<Account> = root.get("accounts.json");
        let mut id: String = root.get("device.json");
        if id.is_empty() { id = uuid(); root.put("device.json", &id) }
        let c = Arc::new(Core { store: RwLock::new(root.clone()), settings: RwLock::new(root.get("settings.json")), root, cache: cache.into(), accounts: Mutex::new(accounts), api: RwLock::new(None), db: Default::default(), engine: Engine::start(), now: Mutex::new(None), rev: AtomicU64::new(1), dl_wake: Default::default(), dl_lock: Default::default(), dl_cancel: AtomicBool::new(false), sync_lock: Mutex::new(()), device: RwLock::new(json!({"deviceId": id, "clientName": "RustyAudiobooks", "clientVersion": env!("CARGO_PKG_VERSION")})), hook: RwLock::new(None), metered: RwLock::new(None), visible: AtomicBool::new(false), live: AtomicBool::new(false), tasks: Default::default(), notes: Default::default(), server_rev: AtomicU64::new(1) });
        c.open_account();
        let s = c.settings();
        c.engine.send(Cmd::Gain(s.boost * s.volume));
        c
    }
    fn spawn(self: Arc<Self>) {
        let (a, b, d, l) = (self.clone(), self.clone(), self.clone(), self);
        let t = |n: &str| std::thread::Builder::new().name(n.into()).stack_size(512 * 1024);
        t("tick").spawn(move || loop { std::thread::sleep(Duration::from_millis(if a.engine.status().playing { 250 } else { 500 })); a.tick() }).unwrap();
        t("sync").spawn(move || loop { b.flush(); std::thread::sleep(Duration::from_secs(20)) }).unwrap();
        t("live").spawn(move || l.live_loop()).unwrap();
        t("download").spawn(move || d.download_loop()).unwrap();
    }
    pub fn bump(&self) { self.rev.fetch_add(1, Ordering::Relaxed); }
    pub fn revision(&self) -> u64 { self.rev.load(Ordering::Relaxed) }
    pub fn on_change(&self, f: impl Fn(&Snapshot) + Send + Sync + 'static) { *self.hook.write().unwrap() = Some(Box::new(f)) }
    pub fn set_metered(&self, f: impl Fn() -> bool + Send + Sync + 'static) { *self.metered.write().unwrap() = Some(Box::new(f)) }
    pub fn set_device(&self, maker: &str, model: &str, sdk: i32) { let mut d = self.device.write().unwrap(); d["manufacturer"] = maker.into(); d["model"] = model.into(); d["sdkVersion"] = sdk.into(); }
    pub fn settings(&self) -> Settings { self.settings.read().unwrap().clone() }
    pub fn edit_settings(&self, f: impl FnOnce(&mut Settings)) { let s = { let mut s = self.settings.write().unwrap(); f(&mut s); s.clone() }; self.root.put("settings.json", &s); self.engine.send(Cmd::Gain(s.boost * s.volume)); self.bump(); }

    // ---- accounts --------------------------------------------------------------------------
    fn store(&self) -> Store { self.store.read().unwrap().clone() }
    pub fn api(&self) -> Res<Arc<Api>> { self.api.read().unwrap().clone().ok_or(ApiErr::SignedOut) }
    pub fn account(&self) -> Option<Account> { self.api.read().unwrap().as_ref().map(|a| a.acc()) }
    pub fn accounts(&self) -> Vec<Account> { self.accounts.lock().unwrap().clone() }
    pub fn signed_out(&self) -> bool { self.api.read().unwrap().as_ref().is_none_or(|a| a.signed_out.load(Ordering::Relaxed)) }
    pub fn is_online(&self) -> bool { self.api.read().unwrap().as_ref().is_some_and(|a| a.is_online()) }
    fn open_account(self: &Arc<Self>) {
        let first = self.accounts.lock().unwrap().first().cloned();
        let mut db = Db::default();
        if let Some(acc) = first {
            let st = Store::new(self.root.dir.join(acc.slug()));
            db.libs = st.get("libraries.json");
            for l in &db.libs { db.items.insert(l.id.clone(), Arc::new(st.get(&format!("items-{}.json", l.id)))); db.shelves.insert(l.id.clone(), st.get(&format!("home-{}.json", l.id))); }
            db.progress = st.get("progress.json"); db.bookmarks = st.get("bookmarks.json"); db.outbox = st.get("outbox.json"); db.conflicts = st.get("conflicts.json"); db.speeds = st.get("speeds.json"); db.downloads = st.get("downloads.json"); db.night = st.get("night.json"); db.todo = st.get("todo.json");
            for d in &mut db.downloads { if d.state == DlState::Running { d.state = DlState::Queued } }
            *self.store.write().unwrap() = st;
            let me = Arc::downgrade(self);
            *self.api.write().unwrap() = Some(Api::new(acc, Box::new(move |a| if let Some(c) = me.upgrade() { c.save_account(a) })));
        } else { *self.api.write().unwrap() = None }
        *self.db.lock().unwrap() = db;
        self.bump();
        self.dl_wake.notify_all();
    }
    fn save_account(&self, a: &Account) {
        let mut l = self.accounts.lock().unwrap();
        if let Some(x) = l.iter_mut().find(|x| x.slug() == a.slug()) { *x = a.clone() } else { l.insert(0, a.clone()) }
        self.root.put("accounts.json", &*l);
    }
    pub fn sign_in(self: &Arc<Self>, server: &str, user: &str, pass: &str, headers: Vec<(String, String)>, insecure: bool) -> Res<()> {
        let info = api::probe(server, &headers, insecure)?;
        let (acc, me) = api::login(&info, user.trim(), pass, headers, insecure)?;
        self.enter(acc, &me)
    }
    /// Starts single sign-on and returns the page to open in a browser.
    pub fn sso_begin(&self, server: &str, headers: Vec<(String, String)>, insecure: bool) -> Res<String> {
        let info = api::probe(server, &headers, insecure)?;
        if !info.methods.iter().any(|m| m == "openid") { return Err(ApiErr::Bad("This server doesn't use single sign-on. Sign in with a username and password.".into())) }
        let (url, p) = crate::sso::begin(&info, headers, insecure)?; self.root.put("sso.json", &p); Ok(url)
    }
    pub fn sso_finish(self: &Arc<Self>, back: &str) -> Res<()> {
        let p: crate::sso::Pending = self.root.get("sso.json"); if p.server.is_empty() { return Err(ApiErr::Bad("That sign-in has expired. Try again.".into())) }
        let (acc, me) = crate::sso::finish(&p, back)?; self.root.del("sso.json");
        self.enter(acc, &me)
    }
    fn enter(self: &Arc<Self>, acc: Account, me: &Value) -> Res<()> {
        self.stop();
        { let mut l = self.accounts.lock().unwrap(); l.retain(|x| x.slug() != acc.slug()); l.insert(0, acc); self.root.put("accounts.json", &*l); }
        self.open_account();
        self.take_me(&me["user"]);
        self.refresh_all()
    }
    pub fn switch_account(self: &Arc<Self>, slug: &str) {
        self.stop();
        { let mut l = self.accounts.lock().unwrap(); if let Some(i) = l.iter().position(|a| a.slug() == slug) { let a = l.remove(i); l.insert(0, a) } self.root.put("accounts.json", &*l); }
        self.open_account();
    }
    /// Signs out and removes this account's data, downloads included.
    pub fn sign_out(self: &Arc<Self>) {
        self.stop();
        self.flush();
        if let Ok(a) = self.api() { std::thread::spawn(move || a.logout()); }
        let gone = { let mut l = self.accounts.lock().unwrap(); if l.is_empty() { return } let a = l.remove(0); self.root.put("accounts.json", &*l); a };
        let _ = std::fs::remove_dir_all(self.root.dir.join(gone.slug()));
        self.open_account();
    }

    // ---- library ---------------------------------------------------------------------------
    pub fn libraries(&self) -> Vec<Library> { self.db.lock().unwrap().libs.clone() }
    pub fn library(&self) -> Option<Library> {
        let want = self.settings().library;
        let d = self.account().map(|a| a.default_library).unwrap_or_default();
        let db = self.db.lock().unwrap();
        db.libs.iter().find(|l| l.id == want).or(db.libs.iter().find(|l| l.id == d)).or(db.libs.first()).cloned()
    }
    pub fn items(&self) -> Arc<Vec<Lite>> { let Some(l) = self.library() else { return Default::default() }; self.db.lock().unwrap().items.get(&l.id).cloned().unwrap_or_default() }
    pub fn lite(&self, id: &str) -> Option<Lite> { self.db.lock().unwrap().items.values().find_map(|v| v.iter().find(|i| i.id == id).cloned()) }
    pub fn shelves(&self) -> Vec<Shelf> { let Some(l) = self.library() else { return vec![] }; self.db.lock().unwrap().shelves.get(&l.id).cloned().unwrap_or_default() }
    fn take_me(&self, u: &Value) {
        let mut db = self.db.lock().unwrap();
        let mut fresh: HashMap<String, Progress> = u["mediaProgress"].as_array().into_iter().flatten().map(Progress::parse).filter(|p| !p.item.is_empty()).map(|p| (p.key(), p)).collect();
        // Listening the server hasn't seen yet beats what it just told us.
        for s in db.outbox.iter().filter(|s| s.updated > s.synced_updated) { let k = key(&s.item, &s.episode); if let Some(l) = db.progress.get(&k) && fresh.get(&k).is_none_or(|f| f.updated < l.updated) { fresh.insert(k, l.clone()); } }
        // The same goes for reading and hiding done while offline.
        for t in &db.todo { if matches!(t["t"].as_str(), Some("read" | "hide" | "finished" | "place")) { let k = key(t["item"].as_str().unwrap_or(""), t["ep"].as_str().unwrap_or("")); if let Some(l) = db.progress.get(&k) { fresh.insert(k, l.clone()); } } }
        db.progress = fresh;
        db.hidden_series = u["seriesHideFromContinueListening"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        if db.todo.is_empty() { db.bookmarks = u["bookmarks"].as_array().into_iter().flatten().map(Bookmark::parse).collect(); }
        let st = self.store();
        st.put("progress.json", &db.progress); st.put("bookmarks.json", &db.bookmarks);
        drop(db);
        self.bump();
    }
    /// Fetches libraries, progress and the current library's books and shelves.
    pub fn refresh_all(self: &Arc<Self>) -> Res<()> {
        self.flush();
        let (api, st) = (self.api()?, self.store());
        let me = api.me()?;
        self.take_me(&me);
        let libs = api.libraries()?;
        st.put("libraries.json", &libs);
        self.db.lock().unwrap().libs = libs;
        self.bump();
        let Some(lib) = self.library() else { return Ok(()) };
        self.refresh_library(&lib.id)
    }
    pub fn refresh_library(self: &Arc<Self>, lib: &str) -> Res<()> {
        let (api, st) = (self.api()?, self.store());
        if let Ok(s) = api.shelves(lib) { st.put(&format!("home-{lib}.json"), &s); self.db.lock().unwrap().shelves.insert(lib.into(), s); self.bump(); }
        let items = api.items(lib)?;
        st.put(&format!("items-{lib}.json"), &items);
        self.db.lock().unwrap().items.insert(lib.into(), Arc::new(items));
        self.bump();
        Ok(())
    }
    pub fn select_library(&self, id: &str) { self.edit_settings(|s| s.library = id.into()) }
    fn put_item(&self, it: &Item) {
        self.store().put(&format!("item-{}.json", it.lite.id), it);
        let mut db = self.db.lock().unwrap();
        if let Some(v) = db.items.get_mut(&it.library) && let Some(i) = v.iter().position(|x| x.id == it.lite.id) && v[i] != it.lite { let mut n = (**v).clone(); n[i] = it.lite.clone(); self.store().put(&format!("items-{}.json", it.library), &n); *v = Arc::new(n); }
        drop(db);
        self.bump();
    }
    pub fn cached_item(&self, id: &str) -> Option<Item> { let i: Item = self.store().get(&format!("item-{id}.json")); (!i.lite.id.is_empty()).then_some(i) }
    /// The full book: fresh when the server is reachable, otherwise the saved copy.
    pub fn item(&self, id: &str) -> Res<Item> {
        match self.api().and_then(|a| a.item(id)) { Ok(i) => { self.put_item(&i); Ok(i) } Err(e) => self.cached_item(id).ok_or(e) }
    }
    pub fn progress(&self, item: &str, ep: &str) -> Option<Progress> { self.db.lock().unwrap().progress.get(&key(item, ep)).cloned() }
    pub fn all_progress(&self) -> HashMap<String, Progress> { self.db.lock().unwrap().progress.clone() }
    /// Everything started but not finished, most recent first.
    pub fn continuing(&self) -> Vec<Progress> { let mut v: Vec<_> = self.db.lock().unwrap().progress.values().filter(|p| !p.finished && !p.hidden && (p.time > 1. || p.read > 0.)).cloned().collect(); v.sort_by_key(|p| std::cmp::Reverse(p.updated)); v }

    /// A cover from the phone if it's there, else from the server.
    pub fn cover_file(&self, id: &str, updated: i64) -> Option<PathBuf> {
        let p = self.cache.join("covers").join(format!("{id}-{updated}.jpg"));
        if p.exists() { return Some(p) }
        let b = self.api().ok()?.bytes(&format!("/api/items/{id}/cover?width=480&format=jpeg&ts={updated}"), 20 << 20).ok()?;
        if b.len() < 100 { return None }
        if let Ok(d) = std::fs::read_dir(self.cache.join("covers")) { for f in d.flatten() { if f.file_name().to_string_lossy().starts_with(id) { let _ = std::fs::remove_file(f.path()); } } }
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, &b).ok()?;
        std::fs::rename(&tmp, &p).ok()?;
        Some(p)
    }

    // ---- metadata --------------------------------------------------------------------------
    pub fn apply_match(&self, item: &str, m: &Match, p: &Pick) -> Res<Item> { let i = self.api()?.apply_match(item, m, p)?; self.put_item(&i); Ok(i) }
    pub fn edit_item(&self, item: &str, body: Value) -> Res<Item> { let i = self.api()?.update_media(item, body)?; self.put_item(&i); Ok(i) }
    pub fn set_chapters(&self, item: &str, ch: &[Chapter]) -> Res<Item> { let a = self.api()?; a.set_chapters(item, ch)?; let i = a.item(item)?; self.put_item(&i); Ok(i) }

    // ---- progress and bookmarks ------------------------------------------------------------
    pub fn set_finished(&self, item: &str, ep: &str, done: bool) {
        let k = key(item, ep);
        if self.now.lock().unwrap().as_ref().is_some_and(|n| n.key == k) { self.stop() }
        let dur = self.progress(item, ep).map(|p| p.duration).filter(|d| *d > 0.).or(self.lite(item).map(|l| l.duration)).unwrap_or(0.);
        { let mut db = self.db.lock().unwrap(); let p = db.progress.entry(k).or_insert_with(|| Progress { item: item.into(), episode: ep.into(), duration: dur, started: now_ms(), ..Default::default() }); p.finished = done; p.finished_at = if done { now_ms() } else { 0 }; if !done { p.time = 0. } p.updated = now_ms(); db.todo.push(json!({"t": "finished", "item": item, "ep": ep, "done": done, "dur": dur})); self.store().put("progress.json", &db.progress); self.store().put("todo.json", &db.todo); }
        self.bump();
        self.flush_soon();
    }
    /// Sets the place without playing: starting again, or carrying it over to another version.
    pub fn set_place(&self, item: &str, ep: &str, time: f64, dur: f64) {
        let k = key(item, ep);
        if self.now.lock().unwrap().as_ref().is_some_and(|n| n.key == k) { self.stop() }
        if let Some(p) = self.progress(item, ep) && p.time > 30. { self.add_place(&k, p.time, "Before a change") }
        { let mut db = self.db.lock().unwrap(); let p = db.progress.entry(k).or_insert_with(|| Progress { item: item.into(), episode: ep.into(), started: now_ms(), ..Default::default() }); p.time = time; p.duration = dur; p.finished = false; p.updated = now_ms(); db.todo.push(json!({"t": "place", "item": item, "ep": ep, "time": time, "dur": dur})); self.store().put("progress.json", &db.progress); self.store().put("todo.json", &db.todo); }
        self.bump();
        self.flush_soon();
    }
    pub fn play_search(self: &Arc<Self>, q: &str) { let hit = self.items().iter().filter(|i| !i.podcast && i.matches(q)).max_by_key(|i| (i.title.to_lowercase().starts_with(&q.to_lowercase()), self.progress(&i.id, "").map_or(0, |p| p.updated))).map(|i| i.id.clone()); match hit { Some(id) if !q.trim().is_empty() => { let _ = self.play(&id, "", None); } _ => self.play_last() } }
    pub fn bookmarks(&self, item: &str) -> Vec<Bookmark> { let mut v: Vec<_> = self.db.lock().unwrap().bookmarks.iter().filter(|b| b.item == item).cloned().collect(); v.sort_by(|a, b| a.time.total_cmp(&b.time)); v }
    pub fn add_bookmark(&self, title: Option<String>) -> Option<Bookmark> {
        let s = self.snapshot();
        if !s.active || !s.episode.is_empty() { return None }
        let b = Bookmark { item: s.item.clone(), time: s.pos.floor(), title: title.unwrap_or_else(|| s.chapters.get(s.chapter).map(|c| c.title.clone()).unwrap_or(s.title.clone())), created: now_ms() };
        { let mut db = self.db.lock().unwrap(); if db.bookmarks.iter().any(|x| x.item == b.item && x.time == b.time) { return Some(b) } db.bookmarks.push(b.clone()); db.todo.push(json!({"t": "mark", "b": b})); self.store().put("bookmarks.json", &db.bookmarks); self.store().put("todo.json", &db.todo); }
        self.bump(); self.flush_soon();
        Some(b)
    }
    pub fn rename_bookmark(&self, b: &Bookmark, title: &str) {
        { let mut db = self.db.lock().unwrap(); let Some(x) = db.bookmarks.iter_mut().find(|x| *x == b) else { return }; x.title = title.into(); let b = x.clone(); db.todo.push(json!({"t": "remark", "b": b})); self.store().put("bookmarks.json", &db.bookmarks); self.store().put("todo.json", &db.todo); }
        self.bump(); self.flush_soon();
    }
    /// Takes a book or episode off Carry on. Playing it brings it back.
    pub fn hide(&self, item: &str, ep: &str) {
        { let mut db = self.db.lock().unwrap(); let Some(p) = db.progress.get_mut(&key(item, ep)) else { return }; p.hidden = true; let id = p.id.clone(); db.todo.push(json!({"t": "hide", "item": item, "ep": ep, "id": id})); self.store().put("progress.json", &db.progress); self.store().put("todo.json", &db.todo); }
        self.bump(); self.flush_soon();
    }
    pub fn hidden_series(&self) -> Vec<String> { self.db.lock().unwrap().hidden_series.clone() }
    pub fn hide_series(self: &Arc<Self>, id: &str, hide: bool) -> Res<()> { let a = self.api()?; a.get(&format!("/api/me/series/{id}/{}-continue-listening", if hide { "remove-from" } else { "readd-to" }))?; self.take_me(&a.me()?); if let Some(l) = self.library() { if let Ok(s) = a.shelves(&l.id) { self.db.lock().unwrap().shelves.insert(l.id, s); self.bump() } } Ok(()) }
    pub fn take_progress(&self, p: Progress) { let mut db = self.db.lock().unwrap(); db.progress.insert(p.key(), p); self.store().put("progress.json", &db.progress); }
    /// Saves how far an ebook has been read, in the form the server's own reader uses.
    pub fn set_read(&self, item: &str, at: &str, part: f64) {
        { let mut db = self.db.lock().unwrap(); let p = db.progress.entry(item.into()).or_insert_with(|| Progress { item: item.into(), started: now_ms(), ..Default::default() }); if p.read_at == at { return } p.read = part; p.read_at = at.into(); p.updated = now_ms(); p.hidden = false; db.todo.retain(|t| !(t["t"] == "read" && t["item"] == item)); db.todo.push(json!({"t": "read", "item": item, "at": at, "part": part})); self.store().put("progress.json", &db.progress); self.store().put("todo.json", &db.todo); }
    }
    pub fn del_bookmark(&self, b: &Bookmark) {
        { let mut db = self.db.lock().unwrap(); db.bookmarks.retain(|x| x != b); db.todo.push(json!({"t": "unmark", "b": b})); self.store().put("bookmarks.json", &db.bookmarks); self.store().put("todo.json", &db.todo); }
        self.bump(); self.flush_soon();
    }
    pub fn places(&self, item: &str, ep: &str) -> Vec<Place> { let mut v: Vec<Place> = self.store().get(&format!("places-{}.json", key(item, ep))); v.reverse(); v }
    fn add_place(&self, k: &str, time: f64, why: &str) {
        let f = format!("places-{k}.json");
        let st = self.store();
        let mut v: Vec<Place> = st.get(&f);
        if v.last().is_some_and(|l| (l.time - time).abs() < 20.) { v.pop(); }
        v.push(Place { at: now_ms(), time, why: why.into() });
        let n = v.len().saturating_sub(60); v.drain(..n);
        st.put(&f, &v);
    }
    /// For tests: pretends two devices disagree.
    #[doc(hidden)]
    pub fn put_conflict(&self, c: Conflict) { self.db.lock().unwrap().conflicts.insert(c.key.clone(), c); self.bump(); }
    pub fn conflicts(&self) -> Vec<Conflict> { self.db.lock().unwrap().conflicts.values().cloned().collect() }
    pub fn resolve(self: &Arc<Self>, c: &Conflict, time: f64, play: bool) -> Res<()> {
        { let mut db = self.db.lock().unwrap(); db.conflicts.remove(&c.key); self.store().put("conflicts.json", &db.conflicts);
          let p = db.progress.entry(c.key.clone()).or_insert_with(|| Progress { item: c.item.clone(), episode: c.episode.clone(), duration: c.duration, ..Default::default() }); p.time = time; p.finished = false; p.updated = now_ms(); self.store().put("progress.json", &db.progress); }
        self.add_place(&c.key, c.server.time, "Another device"); self.add_place(&c.key, c.phone.time, &dev("This phone"));
        self.bump();
        if play { self.play(&c.item, &c.episode, Some(time)).map(|_| ()) } else { Ok(()) }
    }
    pub fn night(&self) -> Option<Night> { self.db.lock().unwrap().night.clone().filter(|n| now_ms() - n.ended < 20 * 3600_000 && !n.stops.is_empty()) }
    pub fn clear_night(&self) { self.db.lock().unwrap().night = None; self.store().put("night.json", &None::<Night>); self.bump(); }

    // ---- syncing ---------------------------------------------------------------------------
    pub fn flush_soon(&self) { if let Some(c) = core() { std::thread::spawn(move || c.flush()); } }
    pub fn unsynced(&self) -> usize { let db = self.db.lock().unwrap(); db.outbox.iter().filter(|s| s.updated > s.synced_updated).count() + db.todo.len() }
    /// Sends everything the server hasn't got. Nothing leaves the disk until the server confirms it.
    pub fn flush(&self) {
        let _g = self.sync_lock.lock().unwrap();
        let Ok(api) = self.api() else { return };
        if self.signed_out() { return }
        loop {
            let Some(t) = self.db.lock().unwrap().todo.first().cloned() else { break };
            let b = || serde_json::from_value::<Bookmark>(t["b"].clone()).unwrap_or_default();
            let r = match t["t"].as_str() { Some("finished") => api.set_finished(t["item"].as_str().unwrap_or(""), t["ep"].as_str().unwrap_or(""), t["done"] == true, t["dur"].as_f64().unwrap_or(0.)), Some("place") => api.set_place(t["item"].as_str().unwrap_or(""), t["ep"].as_str().unwrap_or(""), t["time"].as_f64().unwrap_or(0.), t["dur"].as_f64().unwrap_or(0.)), Some("mark") => api.add_bookmark(&b()), Some("unmark") => api.del_bookmark(&b()),
                Some("remark") => { let b = b(); api.patch(&format!("/api/me/item/{}/bookmark", b.item), json!({"time": b.time, "title": b.title})).map(|_| ()) }
                Some("read") => api.patch(&format!("/api/me/progress/{}", t["item"].as_str().unwrap_or("")), json!({"ebookLocation": t["at"], "ebookProgress": t["part"], "hideFromContinueListening": false})).map(|_| ()),
                Some("hide") => { let id = t["id"].as_str().filter(|x| !x.is_empty()).map(String::from).map_or_else(|| api.progress(t["item"].as_str().unwrap_or(""), t["ep"].as_str().unwrap_or("")).map(|p| p.map(|p| p.id)), |x| Ok(Some(x))); match id { Ok(Some(i)) => api.get(&format!("/api/me/progress/{i}/remove-from-continue-listening")).map(|_| ()), Ok(None) => Ok(()), Err(e) => Err(e) } }
                _ => Ok(()) };
            if matches!(r, Err(ApiErr::Offline(_) | ApiErr::SignedOut | ApiErr::Http(500.., _))) { return }
            let mut db = self.db.lock().unwrap(); if db.todo.first() == Some(&t) { db.todo.remove(0); } self.store().put("todo.json", &db.todo);
        }
        let live = self.now.lock().unwrap().as_ref().map(|n| n.session.id.clone());
        let todo: Vec<Session> = self.db.lock().unwrap().outbox.iter().filter(|s| s.updated > s.synced_updated).cloned().collect();
        for s in todo {
            // This listening went a while without the server. If someone also listened on another
            // device since, the server would silently keep only one place. Keep both and ask.
            let gap = s.updated - s.synced_updated.max(s.started);
            if gap > 60_000 {
                match api.progress(&s.item, &s.episode) {
                    Ok(Some(p)) if p.updated > s.synced_updated.max(s.started) + 5000 && (p.time - s.time).abs() > 30. && !p.finished => {
                        let c = Conflict { key: key(&s.item, &s.episode), item: s.item.clone(), episode: s.episode.clone(), title: s.title.clone(), duration: s.duration, phone: Place { at: s.updated, time: s.time, why: dev(&dev("This phone")) }, server: Place { at: p.updated, time: p.time, why: "Another device".into() } };
                        let mut db = self.db.lock().unwrap(); db.conflicts.insert(c.key.clone(), c); self.store().put("conflicts.json", &db.conflicts); drop(db); self.bump();
                    }
                    Err(ApiErr::Offline(_) | ApiErr::SignedOut) => return,
                    _ => (),
                }
            }
            let dev = self.device.read().unwrap().clone();
            match api.sync_session(&s, &dev) {
                Ok(()) => { let mut db = self.db.lock().unwrap(); if let Some(x) = db.outbox.iter_mut().find(|x| x.id == s.id) { x.synced_updated = s.updated } db.outbox.retain(|x| x.updated > x.synced_updated || live.as_ref() == Some(&x.id)); self.store().put("outbox.json", &db.outbox); drop(db); if live.as_ref() == Some(&s.id) && let Some(n) = self.now.lock().unwrap().as_mut() { n.synced = Instant::now(); n.session.synced_updated = s.updated } }
                Err(ApiErr::Offline(_) | ApiErr::SignedOut | ApiErr::Http(500.., _) | ApiErr::Http(429, _)) => {
                    // The server answers 500 for a book that no longer exists; drop that one only.
                    if matches!(api.item(&s.item), Err(ApiErr::Http(404, _))) { let mut db = self.db.lock().unwrap(); db.outbox.retain(|x| x.id != s.id); self.store().put("outbox.json", &db.outbox); } else { return }
                }
                Err(_) => { let mut db = self.db.lock().unwrap(); db.outbox.retain(|x| x.id != s.id); self.store().put("outbox.json", &db.outbox); }
            }
        }
    }

    // ---- playback --------------------------------------------------------------------------
    /// Removes a picked file once it has been sent, but only the temporary copy a phone makes. On a computer
    /// the picked file is the person's own, and must be left exactly where it is.
    pub fn discard(&self, p: &Path) { if p.starts_with(&self.cache) { let _ = std::fs::remove_file(p); } }
    fn dl_dir(&self, k: &str) -> PathBuf { self.store().dir.join("downloads").join(k) }
    fn file_of(&self, k: &str, t: &Track) -> PathBuf { self.dl_dir(k).join(format!("{}.{}", t.ino, if t.ext.is_empty() { "audio" } else { &t.ext })) }
    /// Starts a book or episode where it was left, or at a given time.
    pub fn play(self: &Arc<Self>, id: &str, ep: &str, at: Option<f64>) -> Res<Play> {
        let k = key(id, ep);
        self.save_now(true);
        let have = self.is_downloaded(&k);
        // A downloaded book starts from the phone at once; the server is only asked for the place.
        let item = if have { match self.cached_item(id) { Some(i) => i, None => self.item(id)? } } else { self.item(id)? };
        let episode = item.episodes.iter().find(|e| e.id == ep).cloned();
        if !ep.is_empty() && episode.is_none() { return Err(ApiErr::Bad("That episode is no longer on the server.".into())) }
        let tracks = match &episode { Some(e) => vec![e.track.clone()], None => item.tracks.clone() };
        if tracks.is_empty() { return Err(ApiErr::Bad(if item.lite.podcast { "Choose an episode to play." } else { if item.ebooks.is_empty() { "This book has no audio files." } else { "This is an ebook with no audio. Choose Read instead." } }.into())) }
        let duration = tracks.last().map(|t| t.start + t.duration).unwrap_or(0.);
        self.flush();
        let mut start = 0.;
        if let Some(c) = self.db.lock().unwrap().conflicts.get(&k).cloned() && at.is_none() { return Ok(Play::Choose(c)) }
        let local = self.progress(id, ep);
        match at {
            Some(t) => start = t,
            None => {
                let server = if self.is_online() || !have { self.api().and_then(|a| a.progress(id, ep)).ok().flatten() } else { None };
                let best = match (local, server) {
                    (Some(l), Some(s)) => { if s.updated > l.updated && (s.time - l.time).abs() > 5. { if l.time > 5. { self.add_place(&k, l.time, &dev("This phone")); } Some(s) } else { Some(l) } }
                    (l, s) => l.or(s),
                };
                if let Some(p) = best { if !p.finished { start = p.time; if self.settings().auto_rewind && now_ms() - p.updated > 3600_000 { start = (start - 10.).max(0.) } } }
            }
        }
        let start = start.clamp(0., (duration - 1.).max(0.));
        let api = self.api().ok();
        let srcs: Vec<Src> = tracks.iter().map(|t| { let f = self.file_of(&k, t); Src { track: t.clone(), file: f.exists().then_some(f), url: format!("/api/items/{id}/file/{}", t.ino), convert: format!("{id}|{ep}") } }).collect();
        if api.is_none() && !have { return Err(ApiErr::SignedOut) }
        let chapters = Arc::new(match &episode { Some(e) if !e.chapters.is_empty() => e.chapters.clone(), Some(e) => vec![Chapter { start: 0., end: duration, title: e.title.clone() }], None => item.display_chapters() });
        let (title, author) = match &episode { Some(e) => (e.title.clone(), item.lite.title.clone()), None => (item.lite.title.clone(), item.lite.author.clone()) };
        let speed = self.speed_for(&k);
        let t = now_ms();
        let chapter = chapter_at(&chapters, start);
        let session = Session { id: uuid(), library: item.library.clone(), item: id.into(), book: item.book_id.clone(), episode: ep.into(), title: title.clone(), author: author.clone(), duration, start_time: start, time: start, listened: 0., started: t, updated: t, synced_updated: t };
        let i = Instant::now();
        *self.now.lock().unwrap() = Some(Now { item: Arc::new(item), episode: ep.into(), key: k.clone(), title, author, chapters, duration, local: have, session, sleep: Sleep::Off, sleep_total: 0., undo: None, last: i, saved: i, synced: i, paused_at: None, was_playing: true, chapter, night: vec![Place { at: t, time: start, why: "You pressed play".into() }], touched: Place { at: t, time: start, why: dev(&dev("You last touched the phone")) }, failures: 0 });
        self.root.put("last.json", &(id, ep));
        self.engine.send(Cmd::Speed(speed));
        self.engine.send(Cmd::Load { api, srcs, at: start, play: true });
        self.add_place(&k, start, &dev("This phone"));
        self.bump(); self.notify();
        Ok(Play::Started)
    }
    /// Resumes whatever was playing last; used by headset buttons and Android Auto.
    pub fn play_last(self: &Arc<Self>) { if self.now.lock().unwrap().is_some() { return self.resume() } let (i, e): (String, String) = self.root.get("last.json"); if !i.is_empty() { let _ = self.play(&i, &e, None); } }
    pub fn speed_for(&self, k: &str) -> f64 { self.db.lock().unwrap().speeds.get(k).copied().unwrap_or(self.settings().speed) }
    pub fn set_speed(&self, v: f64) {
        let v = (v.clamp(0.5, 4.) * 20.).round() / 20.;
        self.engine.send(Cmd::Speed(v));
        if let Some(n) = self.now.lock().unwrap().as_ref() { let mut db = self.db.lock().unwrap(); db.speeds.insert(n.key.clone(), v); self.store().put("speeds.json", &db.speeds); } else { self.edit_settings(|s| s.speed = v) }
        self.touch(); self.notify();
    }
    pub fn toggle(&self) { if self.engine.status().playing { self.pause() } else { self.resume() } }
    pub fn pause(&self) { self.touch(); self.engine.send(Cmd::Pause); self.mark_paused(); }
    fn mark_paused(&self) { std::thread::sleep(Duration::from_millis(30)); if let Some(n) = self.now.lock().unwrap().as_mut() { n.paused_at = Some(now_ms()); n.was_playing = false } self.save_now(true); self.flush_soon(); self.notify(); }
    pub fn resume(&self) {
        let st = self.engine.status();
        let mut g = self.now.lock().unwrap();
        let Some(n) = g.as_mut() else { return };
        let t = now_ms();
        if st.ended || st.pos >= n.duration - 1. { self.engine.send(Cmd::Seek(0.)) }
        else if self.settings().auto_rewind && let Some(p) = n.paused_at { let away = (t - p) / 1000; let r = match away { 0..=9 => 0., 10..=59 => 3., 60..=3599 => 10., _ => 20. }; if r > 0. { self.engine.send(Cmd::Seek((st.pos - r).max(n.chapters.get(chapter_at(&n.chapters, st.pos)).map_or(0., |c| c.start)))) } }
        if n.paused_at.is_some_and(|p| t - p > 600_000) {
            // A long break starts a new entry in the listening history.
            n.session = Session { id: uuid(), start_time: st.pos, time: st.pos, listened: 0., started: t, updated: t, synced_updated: t, ..n.session.clone() };
            n.night = vec![];
        }
        n.night.push(Place { at: t, time: st.pos, why: "You pressed play".into() });
        n.touched = Place { at: t, time: st.pos, why: dev(&dev("You last touched the phone")) };
        n.paused_at = None; n.last = Instant::now(); n.was_playing = true;
        drop(g);
        self.engine.send(Cmd::Play);
        self.notify();
    }
    pub fn stop(&self) { self.save_now(true); self.engine.send(Cmd::Stop); *self.now.lock().unwrap() = None; self.bump(); self.notify(); }
    /// Moves to a time. Big jumps can be undone.
    pub fn seek(&self, t: f64) {
        let pos = self.engine.status().pos;
        let mut g = self.now.lock().unwrap();
        let Some(n) = g.as_mut() else { return };
        let t = t.clamp(0., (n.duration - 0.5).max(0.));
        let k = n.key.clone();
        let big = (t - pos).abs() > 60.;
        if big { n.undo = Some(pos) }
        n.session.time = t;
        drop(g);
        self.engine.send(Cmd::Seek(t));
        if big { self.add_place(&k, pos, "Before a jump") }
        self.touch(); self.save_now(false); self.notify();
    }
    pub fn undo(&self) { let u = self.now.lock().unwrap().as_mut().and_then(|n| n.undo.take()); if let Some(t) = u { self.engine.send(Cmd::Seek(t)); self.touch(); self.notify(); } }
    pub fn skip(&self, d: f64) { self.seek(self.engine.status().pos + d) }
    pub fn chapter(&self, i: usize) { let t = self.now.lock().unwrap().as_ref().and_then(|n| n.chapters.get(i).map(|c| c.start)); if let Some(t) = t { self.seek(t + 0.01) } }
    pub fn next_chapter(&self) { let s = self.snapshot(); if s.chapter + 1 < s.chapters.len() { self.chapter(s.chapter + 1) } }
    pub fn prev_chapter(&self) { let s = self.snapshot(); let c = s.chapters.get(s.chapter).map_or(0., |c| c.start); if s.pos - c > 4. || s.chapter == 0 { self.chapter(s.chapter) } else { self.chapter(s.chapter - 1) } }
    /// Notes that someone is awake and using the phone.
    pub fn touch(&self) { let pos = self.engine.status().pos; if let Some(n) = self.now.lock().unwrap().as_mut() { n.touched = Place { at: now_ms(), time: pos, why: dev(&dev("You last touched the phone")) } } }
    pub fn set_sleep(&self, s: Sleep) {
        self.engine.send(Cmd::Fade(1.));
        if let Some(n) = self.now.lock().unwrap().as_mut() { n.sleep = s; n.sleep_total = if let Sleep::At(x) = s { x } else { 0. } }
        self.touch(); self.notify();
    }
    pub fn sleep_chapter(&self) { let s = self.snapshot(); if let Some(c) = s.chapters.get(s.chapter) { self.set_sleep(Sleep::Chapter(c.end)) } }
    pub fn sleep_minutes(&self, m: f64) { self.set_sleep(Sleep::At(m * 60.)) }
    /// Five more minutes: from a shake, or a button.
    pub fn sleep_more(&self) { let s = self.now.lock().unwrap().as_ref().map(|n| n.sleep); match s { Some(Sleep::At(x)) => { self.set_sleep(Sleep::At(x + 300.)); if !self.engine.status().playing { self.resume() } } Some(Sleep::Chapter(_)) => self.set_sleep(Sleep::At(300.)), _ => () } }

    pub fn snapshot(&self) -> Snapshot {
        let st: Status = self.engine.status();
        let g = self.now.lock().unwrap();
        let online = self.is_online();
        let Some(n) = g.as_ref() else { return Snapshot { online, ..Default::default() } };
        let speed = self.speed_for(&n.key);
        let ch = chapter_at(&n.chapters, st.pos);
        Snapshot { active: true, item: n.item.lite.id.clone(), episode: n.episode.clone(), title: n.title.clone(), author: n.author.clone(), cover: n.item.lite.cover, updated: n.item.lite.updated, pos: st.pos, duration: n.duration, playing: st.playing, buffering: st.buffering, error: st.error.unwrap_or_default(), chapter: ch, speed,
            sleep: match n.sleep { Sleep::Off => None, Sleep::At(x) => Some(x), Sleep::Chapter(e) => Some(((e - st.pos) / speed).max(0.)) }, sleep_total: n.sleep_total, sleep_chapter: matches!(n.sleep, Sleep::Chapter(_)), undo: n.undo,
            chapters: n.chapters.clone(), saved: n.session.updated <= n.session.synced_updated || (online && n.synced.elapsed() < Duration::from_secs(60)), online, local: n.local }
    }
    fn notify(&self) { if let Some(f) = &*self.hook.read().unwrap() { f(&self.snapshot()) } }

    fn tick(self: &Arc<Self>) {
        let st = self.engine.status();
        let mut g = self.now.lock().unwrap();
        let Some(n) = g.as_mut() else { return };
        let dt = n.last.elapsed().as_secs_f64();
        n.last = Instant::now();
        let speed = { let k = n.key.clone(); self.db.lock().unwrap().speeds.get(&k).copied() }.unwrap_or(self.settings().speed);
        let active = st.playing && !st.buffering;
        let mut announce = st.playing != n.was_playing;
        if active {
            n.failures = 0;
            n.session.listened += dt.min(2.);
            n.session.time = st.pos;
            n.session.updated = now_ms();
        }
        let c = chapter_at(&n.chapters, st.pos);
        if c != n.chapter { n.chapter = c; announce = true; if active && n.chapters.len() > 1 { n.night.push(Place { at: now_ms(), time: st.pos, why: format!("{} began", n.chapters[c].title) }); if n.night.len() > 40 { n.night.remove(1); } } }
        let mut slept = false;
        if active {
            let left = match n.sleep { Sleep::At(x) => { let l = x - dt.min(2.); n.sleep = Sleep::At(l); Some(l) } Sleep::Chapter(e) => Some((e - st.pos) / speed), _ => None };
            if let Some(l) = left {
                // Fade over the last minute so the silence doesn't wake anyone.
                let span = if matches!(n.sleep, Sleep::Chapter(_)) { 0. } else { 60f64.min(n.sleep_total / 3.) };
                if span > 0. && l < span { self.engine.send(Cmd::Fade((l / span).clamp(0.02, 1.) as f32)) }
                if l <= if matches!(n.sleep, Sleep::Chapter(_)) { 0.35 } else { 0. } { slept = true }
            }
        }
        if slept {
            n.sleep = Sleep::Off;
            let end = Place { at: now_ms(), time: st.pos, why: "The sleep timer stopped it".into() };
            let mut stops = n.night.clone(); stops.push(n.touched.clone()); stops.push(end);
            stops.sort_by(|a, b| a.at.cmp(&b.at)); stops.dedup_by(|a, b| (a.time - b.time).abs() < 15.);
            let start = stops.first().map_or(0, |s| s.at);
            // Four or five choices are enough to jog a memory.
            while stops.len() > 6 { let i = stops.iter().position(|s| s.why.ends_with("began")).unwrap_or(1); stops.remove(i); }
            let nt = Night { item: n.item.lite.id.clone(), episode: n.episode.clone(), title: n.title.clone(), started: start, ended: now_ms(), stops };
            n.was_playing = false; n.paused_at = Some(now_ms());
            drop(g);
            self.store().put("night.json", &Some(nt.clone()));
            self.db.lock().unwrap().night = Some(nt);
            self.engine.send(Cmd::Pause);
            self.save_now(true); self.flush_soon(); self.bump(); self.notify();
            return;
        }
        n.was_playing = st.playing;
        if st.ended { let (i, e) = (n.item.lite.id.clone(), n.episode.clone()); n.session.time = n.duration; n.session.updated = now_ms(); drop(g); self.save_now(true); self.set_finished(&i, &e, true); return }
        if st.error.is_some() && n.paused_at.is_none() { n.paused_at = Some(now_ms()); announce = true }
        let (save, sync) = (active && n.saved.elapsed() > Duration::from_secs(5), active && n.synced.elapsed() > Duration::from_secs(15));
        drop(g);
        if save || announce { self.save_now(announce) }
        if sync { if let Some(n) = self.now.lock().unwrap().as_mut() { n.synced = Instant::now() - Duration::from_secs(5) } self.flush_soon() }
        if announce { self.notify() }
    }
    /// Writes the current place to disk.
    fn save_now(&self, place: bool) {
        let mut g = self.now.lock().unwrap();
        let Some(n) = g.as_mut() else { return };
        n.saved = Instant::now();
        let st = self.engine.status();
        if st.loaded && st.error.is_none() && (n.session.time - st.pos).abs() > 0.5 { n.session.time = st.pos; n.session.updated = now_ms(); }
        let (s, k) = (n.session.clone(), n.key.clone());
        drop(g);
        // Opening a book and closing it again isn't listening.
        if s.updated <= s.started { return }
        let mut db = self.db.lock().unwrap();
        let p = db.progress.entry(k.clone()).or_insert_with(|| Progress { item: s.item.clone(), episode: s.episode.clone(), started: s.started, ..Default::default() });
        p.time = s.time; p.duration = s.duration; p.updated = s.updated; p.finished = false; p.hidden = false;
        match db.outbox.iter_mut().find(|x| x.id == s.id) { Some(x) => { let y = x.synced_updated.max(s.synced_updated); *x = s.clone(); x.synced_updated = y } None => db.outbox.push(s.clone()) }
        let st = self.store();
        st.put("outbox.json", &db.outbox); st.put("progress.json", &db.progress);
        drop(db);
        if place { self.add_place(&k, s.time, &dev("This phone")) }
    }

    // ---- downloads -------------------------------------------------------------------------
    pub fn downloads(&self) -> Vec<Download> { self.db.lock().unwrap().downloads.clone() }
    pub fn download_state(&self, k: &str) -> Option<Download> { self.db.lock().unwrap().downloads.iter().find(|d| d.key == k).cloned() }
    pub fn is_downloaded(&self, k: &str) -> bool { self.download_state(k).is_some_and(|d| d.state == DlState::Done) }
    fn edit_dl(&self, k: &str, save: bool, f: impl FnOnce(&mut Download)) { let mut db = self.db.lock().unwrap(); if let Some(d) = db.downloads.iter_mut().find(|d| d.key == k) { f(d) } if save { self.store().put("downloads.json", &db.downloads) } drop(db); self.bump(); }
    pub fn download(&self, item: &Item, ep: &str) {
        let k = key(&item.lite.id, ep);
        let e = item.episodes.iter().find(|e| e.id == ep);
        let total = match e { Some(e) => e.track.size, None => item.tracks.iter().map(|t| t.size).sum::<u64>() + item.ebooks.iter().map(|e| e.size).sum::<u64>() };
        self.put_item(item);
        { let mut db = self.db.lock().unwrap(); match db.downloads.iter_mut().find(|d| d.key == k) { Some(d) => { if d.state != DlState::Done { d.state = DlState::Queued; d.error.clear() } } None => db.downloads.push(Download { key: k, item: item.lite.id.clone(), episode: ep.into(), title: e.map_or(item.lite.title.clone(), |e| e.title.clone()), author: e.map_or(item.lite.author.clone(), |_| item.lite.title.clone()), total, ..Default::default() }) } self.store().put("downloads.json", &db.downloads); }
        self.bump(); self.dl_wake.notify_all();
    }
    pub fn remove_download(&self, k: &str) {
        if self.download_state(k).is_some_and(|d| d.state == DlState::Running) { self.dl_cancel.store(true, Ordering::Relaxed) }
        { let mut db = self.db.lock().unwrap(); db.downloads.retain(|d| d.key != k); self.store().put("downloads.json", &db.downloads); }
        let playing = self.now.lock().unwrap().as_ref().is_some_and(|n| n.key == k && n.local);
        if playing { self.stop() }
        let _ = std::fs::remove_dir_all(self.dl_dir(k));
        self.bump();
    }
    fn download_loop(self: Arc<Self>) {
        loop {
            let next = { let db = self.db.lock().unwrap(); db.downloads.iter().find(|d| d.state == DlState::Queued).cloned() };
            let blocked = self.settings().wifi_only && self.metered.read().unwrap().as_ref().is_some_and(|f| f());
            let Some(d) = next.filter(|_| !blocked) else { let g = self.dl_lock.lock().unwrap(); let _ = self.dl_wake.wait_timeout(g, Duration::from_secs(if blocked { 30 } else { 3600 })).unwrap(); continue };
            self.dl_cancel.store(false, Ordering::Relaxed);
            self.edit_dl(&d.key, true, |d| { d.state = DlState::Running; d.error.clear() });
            let mut tries = 0;
            loop {
                match self.run_download(&d) {
                    Ok(()) => { self.edit_dl(&d.key, true, |d| { d.state = DlState::Done; d.total = d.done }); break }
                    Err(_) if self.dl_cancel.load(Ordering::Relaxed) => { let _ = std::fs::remove_dir_all(self.dl_dir(&d.key)); break }
                    Err(e @ (ApiErr::Offline(_) | ApiErr::Http(500.., _))) if tries < 8 => { tries += 1; let _ = e; std::thread::sleep(Duration::from_secs(2 << tries.min(5))) }
                    Err(e) => { self.edit_dl(&d.key, true, |d| { d.state = DlState::Failed; d.error = e.to_string() }); break }
                }
            }
        }
    }
    /// An ebook on the phone: the downloaded copy, else one fetched for now and kept while there's room.
    pub fn ebook_file(&self, item: &str, e: &EbookFile, seen: &dyn Fn(u64, u64)) -> Res<PathBuf> {
        let name = format!("ebook-{}.{}", e.ino, e.ext); let f = self.dl_dir(item).join(&name); if f.exists() { return Ok(f) }
        let dir = self.cache.join("ebooks"); let _ = std::fs::create_dir_all(&dir); let f = dir.join(format!("{item}-{name}"));
        if f.metadata().is_ok_and(|m| m.len() == e.size) { return Ok(f) }
        self.api()?.save(&format!("/api/items/{item}/ebook/{}", e.ino), &f, seen)?;
        let mut v: Vec<_> = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|x| Some((x.metadata().ok()?.modified().ok()?, x.metadata().ok()?.len(), x.path()))).collect(); v.sort(); let mut n: u64 = v.iter().map(|x| x.1).sum();
        for x in v { if n < 400 << 20 || x.2 == f { break } n -= x.1; let _ = std::fs::remove_file(x.2); }
        Ok(f)
    }
    fn run_download(&self, d: &Download) -> Res<()> {
        use std::io::{Read, Write};
        let api = self.api()?;
        let item = match self.cached_item(&d.item) { Some(i) => i, None => self.item(&d.item)? };
        let tracks = match item.episodes.iter().find(|e| e.id == d.episode) { Some(e) => vec![e.track.clone()], None => item.tracks.clone() };
        let dir = self.dl_dir(&d.key);
        let io = |e: std::io::Error| ApiErr::Bad(if e.kind() == std::io::ErrorKind::StorageFull { dev("Your phone is out of storage. Free some space, then try again.") } else { format!("Couldn't save the download ({e}).") });
        std::fs::create_dir_all(&dir).map_err(io)?;
        let mut done: u64 = 0;
        for t in &tracks {
            let f = self.file_of(&d.key, t);
            // A finished file only ever appears complete, by being renamed into place.
            if let Ok(m) = f.metadata() { done += m.len(); continue }
            let part = f.with_extension("part");
            let have = part.metadata().map(|m| m.len()).unwrap_or(0);
                        let mut out = std::fs::OpenOptions::new().create(true).write(true).truncate(have == 0).open(&part).map_err(io)?;
            {
                let url = format!("/api/items/{}/file/{}", d.item, t.ino);
                let (mut r, start, total) = match api.open_range(&url, have, u64::MAX) { Err(ApiErr::Http(416, _)) if have > 0 => { out.set_len(0).map_err(io)?; api.open_range(&url, 0, u64::MAX)? } x => x? };
                std::io::Seek::seek(&mut out, std::io::SeekFrom::Start(start)).map_err(io)?;
                let (mut at, mut buf, mut shown) = (start, vec![0u8; 128 * 1024], Instant::now());
                loop {
                    if self.dl_cancel.load(Ordering::Relaxed) { return Err(ApiErr::Bad("cancelled".into())) }
                    let n = r.read(&mut buf).map_err(|e| ApiErr::Offline(e.to_string()))?;
                    if n == 0 { break }
                    out.write_all(&buf[..n]).map_err(io)?;
                    at += n as u64;
                    if shown.elapsed() > Duration::from_millis(400) { shown = Instant::now(); let v = done + at; self.edit_dl(&d.key, false, |d| d.done = v) }
                }
                if at != total { return Err(ApiErr::Offline("The download was cut short.".into())) }
                done += total;
            }
            out.sync_all().map_err(io)?;
            drop(out);
            std::fs::rename(&part, &f).map_err(io)?;
            self.edit_dl(&d.key, true, |d| d.done = done);
        }
        if d.episode.is_empty() { for e in &item.ebooks {
            let f = dir.join(format!("ebook-{}.{}", e.ino, e.ext)); let base = done;
            if !f.exists() { let (k, t) = (&d.key, Mutex::new(Instant::now())); api.save(&format!("/api/items/{}/ebook/{}", d.item, e.ino), &f, &|at, _| { let mut t = t.lock().unwrap(); if t.elapsed() > Duration::from_millis(400) { *t = Instant::now(); self.edit_dl(k, false, |d| d.done = base + at) } })?; }
            if self.dl_cancel.load(Ordering::Relaxed) { return Err(ApiErr::Bad("cancelled".into())) }
            done += f.metadata().map(|m| m.len()).unwrap_or(0); self.edit_dl(&d.key, true, |d| d.done = done);
        } }
        if item.lite.cover { self.cover_file(&item.lite.id, item.lite.updated); }
        Ok(())
    }

    // ---- live updates ----------------------------------------------------------------------
    /// The live connection is only worth its battery while someone is looking.
    pub fn set_visible(&self, on: bool) { self.visible.store(on, Ordering::Relaxed); }
    fn live_loop(self: Arc<Self>) {
        let mut fails = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if !self.visible.load(Ordering::Relaxed) || self.signed_out() || !self.is_online() { fails = 0; continue }
            let Some(acc) = self.account() else { continue };
            let slug = acc.slug(); let t = Instant::now();
            let me = self.clone(); let c = self.clone();
            let r = crate::live::listen(&acc, &move || me.visible.load(Ordering::Relaxed) && me.account().is_some_and(|a| a.slug() == slug), &mut |n, v| c.heard(n, v));
            self.live.store(false, Ordering::Relaxed);
            if r.is_ok() { continue }
            // An expired sign-in is renewed by any ordinary request.
            if r == Err("auth".into()) { let _ = self.api().and_then(|a| a.get("/api/me")); }
            fails = if t.elapsed() > Duration::from_secs(60) { 0 } else { (fails + 1).min(6) };
            for _ in 0..(1u32 << fails) { if !self.visible.load(Ordering::Relaxed) { break } std::thread::sleep(Duration::from_secs(1)) }
        }
    }
    pub fn tasks(&self) -> Vec<Task> { self.tasks.lock().unwrap().clone() }
    /// Something finished on the server that's worth a word on screen.
    pub fn note(&self) -> Option<String> { let mut n = self.notes.lock().unwrap(); if n.is_empty() { None } else { Some(n.remove(0)) } }
    pub fn refresh_tasks(&self) -> Res<()> { let v = self.api()?.get("/api/tasks")?; let new: Vec<Task> = v["tasks"].as_array().into_iter().flatten().map(task).collect(); let mut t = self.tasks.lock().unwrap(); let old = std::mem::take(&mut *t); *t = new.into_iter().map(|mut n| { if let Some(o) = old.iter().find(|o| o.id == n.id) { n.progress = n.progress.max(o.progress) } n }).collect(); drop(t); self.server_rev.fetch_add(1, Ordering::Relaxed); Ok(()) }
    fn heard(self: &Arc<Self>, name: &str, v: Value) {
        self.live.store(true, Ordering::Relaxed);
        let id = |v: &Value| v["id"].as_str().unwrap_or("").to_string();
        match name {
            "item_added" | "item_updated" => self.take_items(&[v]), "items_added" | "items_updated" => self.take_items(v.as_array().map(|a| &a[..]).unwrap_or(&[])),
            "item_removed" => { let i = id(&v); { let mut db = self.db.lock().unwrap(); for l in db.items.values_mut() { if l.iter().any(|x| x.id == i) { *l = Arc::new(l.iter().filter(|x| x.id != i).cloned().collect()) } } } self.bump() }
            "user_updated" => self.take_me(&v),
            "user_item_progress_updated" => { let p = Progress::parse(&v["data"]); let mine = v["sessionId"].as_str().is_some_and(|s| self.db.lock().unwrap().outbox.iter().any(|o| o.id == s)) || self.now.lock().unwrap().as_ref().is_some_and(|n| n.key == p.key() && n.was_playing);
                if !mine && !p.item.is_empty() { let mut db = self.db.lock().unwrap(); let newer = db.progress.get(&p.key()).is_none_or(|o| o.updated <= p.updated); if newer { db.progress.insert(p.key(), p); self.store().put("progress.json", &db.progress); } drop(db); self.bump() } }
            "task_started" | "task_finished" => { let t = task(&v); if t.done { let what = match t.action.as_str() { "encode-m4b" => "The M4B is ready", "embed-metadata" => "The tags are written", "download-podcast-episode" => "An episode has downloaded", "library-scan" | "library-match-all" => "The library scan has finished", _ => "" }; if t.failed { self.notes.lock().unwrap().push(if t.error.is_empty() { format!("The server couldn't finish: {}", t.title) } else { t.error.clone() }) } else if !what.is_empty() { self.notes.lock().unwrap().push(format!("{what}.")) } }
                { let mut l = self.tasks.lock().unwrap(); match l.iter_mut().find(|x| x.id == t.id) { Some(x) => *x = t, None => l.push(t) } let n = l.len().saturating_sub(30); l.drain(..n); } self.server_rev.fetch_add(1, Ordering::Relaxed); }
            "task_progress" => { let i = v["libraryItemId"].as_str().unwrap_or(""); for t in self.tasks.lock().unwrap().iter_mut().filter(|t| t.item == i && !t.done) { t.progress = v["progress"].as_f64().unwrap_or(0.) } self.server_rev.fetch_add(1, Ordering::Relaxed); }
            "library_added" | "library_updated" | "library_removed" => { let c = self.clone(); std::thread::spawn(move || if let Ok(l) = c.api().and_then(|a| a.libraries()) { c.store().put("libraries.json", &l); c.db.lock().unwrap().libs = l; c.bump() }); }
            "init" => (),
            n if n.starts_with("collection_") || n.starts_with("playlist_") || n.starts_with("episode_") || n.starts_with("author_") || n.starts_with("series_") || n.starts_with("rss_") || n.starts_with("share_") || n.starts_with("user_o") || n.starts_with("user_a") || n.starts_with("user_r") => { self.server_rev.fetch_add(1, Ordering::Relaxed); }
            _ => (),
        }
    }
    fn take_items(&self, v: &[Value]) {
        let mut db = self.db.lock().unwrap(); let mut touched = vec![];
        for x in v { let l = Lite::parse(x); let lib = x["libraryId"].as_str().unwrap_or("").to_string(); if l.id.is_empty() { continue } let Some(list) = db.items.get_mut(&lib) else { continue }; let list = Arc::make_mut(list);
            // Some messages leave parts out; keep what's already known then.
            match list.iter_mut().find(|o| o.id == l.id) { Some(o) => *o = Lite { duration: if l.duration > 0. { l.duration } else { o.duration }, size: if l.size > 0 { l.size } else { o.size }, episodes: l.episodes.max(if l.podcast { 0 } else { o.episodes }), author: if l.author.is_empty() { names(&x["media"]["metadata"]["authors"]).unwrap_or(o.author.clone()) } else { l.author.clone() }, author_lf: if l.author.is_empty() { o.author_lf.clone() } else { l.author_lf.clone() }, narrator: if l.narrator.is_empty() { names(&x["media"]["metadata"]["narrators"]).unwrap_or(o.narrator.clone()) } else { l.narrator.clone() }, series: if l.series.is_empty() { series_text(&x["media"]["metadata"]["series"]).unwrap_or(o.series.clone()) } else { l.series.clone() }, ..l }, None => list.insert(0, l) }
            if !touched.contains(&lib) { touched.push(lib) } }
        for l in touched { self.store().put(&format!("items-{l}.json"), &*db.items[&l]); }
        drop(db); self.bump();
    }

    // ---- lists for Android Auto ------------------------------------------------------------
    /// (id, title, subtitle, folder?) rows under a browse node.
    pub fn browse(&self, node: &str) -> Vec<(String, String, String, bool)> {
        let row = |item: &str, ep: &str| -> Option<(String, String, String, bool)> { let l = self.lite(item).or_else(|| self.cached_item(item).map(|i| i.lite))?; let t = if ep.is_empty() { l.title.clone() } else { self.cached_item(item)?.episodes.iter().find(|e| e.id == ep)?.title.clone() }; Some((format!("play:{item}|{ep}"), t, if ep.is_empty() { l.author } else { l.title }, false)) };
        match node {
            "root" => vec![("continue".into(), "Carry on".into(), String::new(), true), ("downloads".into(), "Downloads".into(), String::new(), true), ("recent".into(), "Just added".into(), String::new(), true)],
            "continue" => self.continuing().iter().take(20).filter_map(|p| row(&p.item, &p.episode)).collect(),
            "downloads" => self.downloads().iter().filter(|d| d.state == DlState::Done).filter_map(|d| row(&d.item, &d.episode)).collect(),
            "recent" => { let mut v: Vec<Lite> = self.items().iter().filter(|i| !i.podcast).cloned().collect(); v.sort_by_key(|i| std::cmp::Reverse(i.added)); v.iter().take(30).filter_map(|i| row(&i.id, "")).collect() }
            _ => vec![],
        }
    }
    pub fn groups(&self) -> Res<Vec<Group>> { let l = self.library().ok_or(ApiErr::SignedOut)?; let a = self.api()?; let mut v = a.groups(&l.id, false)?; v.extend(a.groups(&l.id, true)?); Ok(v) }
}
pub fn chapter_at(c: &[Chapter], t: f64) -> usize { c.iter().rposition(|c| c.start <= t + 0.05).unwrap_or(0) }

fn names(v: &Value) -> Option<String> { v.as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str().or(x.as_str())).collect::<Vec<_>>().join(", ")) }
fn series_text(v: &Value) -> Option<String> { v.as_array().map(|a| a.iter().filter_map(|x| { let n = x["name"].as_str()?; Some(match x["sequence"].as_str() { Some(q) if !q.is_empty() => format!("{n} #{q}"), _ => n.into() }) }).collect::<Vec<_>>().join(", ")) }
fn task(v: &Value) -> Task { let s = |k: &str| v[k].as_str().unwrap_or("").to_string(); Task { id: s("id"), action: s("action"), title: [s("title"), s("description")].into_iter().find(|x| !x.is_empty()).unwrap_or_default(), item: v["data"]["libraryItemId"].as_str().unwrap_or("").into(), progress: if v["isFinished"] == true { 100. } else { 0. }, done: v["isFinished"] == true, failed: v["isFailed"] == true, error: s("error") } }
