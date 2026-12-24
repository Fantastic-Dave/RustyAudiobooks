//! End-to-end check against a running Audiobookshelf server.
use rustyaudiobooks_core::{core::*, engine::*, model::*, util, api};
use std::sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}};
use std::time::Duration;
static REC: Mutex<(Vec<f32>, u32, usize)> = Mutex::new((vec![], 0, 0));
static PACE: AtomicU64 = AtomicU64::new(10); // x real time
struct Rec { rate: u32, ch: usize, on: bool }
impl Sink for Rec {
    fn write(&mut self, s: &[f32]) -> Result<(), String> { { let mut r = REC.lock().unwrap(); if (r.1, r.2) != (self.rate, self.ch) { *r = (vec![], self.rate, self.ch) } r.0.extend_from_slice(s); let n = r.0.len(); if n > 4_000_000 { r.0.drain(..n - 2_000_000); } } std::thread::sleep(Duration::from_secs_f64((s.len() / self.ch) as f64 / self.rate as f64 / PACE.load(Ordering::Relaxed) as f64)); Ok(()) }
    fn latency(&self) -> f64 { 0. } fn pause(&mut self) { self.on = false } fn resume(&mut self) { self.on = true } fn flush(&mut self) { REC.lock().unwrap().0.clear() }
}
fn hz() -> f64 { REC.lock().unwrap().0.clear(); std::thread::sleep(Duration::from_millis(250)); let r = REC.lock().unwrap(); let m: Vec<f32> = r.0.chunks(r.2.max(1)).map(|c| c[0]).collect(); let n = m.len().min(r.1 as usize); if n < 1000 { return 0. } m[..n].windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count() as f64 * r.1 as f64 / n as f64 }
fn wait(ms: u64) { std::thread::sleep(Duration::from_millis(ms)) }
fn until(s: u64, f: impl Fn() -> bool) -> bool { for _ in 0..s * 20 { if f() { return true } wait(50) } false }
static FAILS: AtomicU64 = AtomicU64::new(0);
fn ok(n: &str, c: bool, d: impl std::fmt::Debug) { if !c { FAILS.fetch_add(1, Ordering::Relaxed); } println!("{} {n} {d:?}", if c { "PASS" } else { "FAIL" }) }
fn rss() -> f64 { std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmRSS")).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()).unwrap_or(0.) / 1024. }
fn main() {
    let url = std::env::args().nth(1).unwrap_or("127.0.0.1:13378".into());
    let dir = std::env::temp_dir().join(format!("rustyaudiobooks-{}", std::process::id()));
    let _ = SINK.set(Box::new(|rate, ch| Ok(Box::new(Rec { rate, ch, on: true }))));
    let c = Core::init(&dir.join("data"), &dir.join("cache"));
    ok("wrong password", matches!(c.sign_in(&url, "root", "nope", vec![], false), Err(e) if e.to_string().contains("isn't right")), "");
    ok("not a server", matches!(c.sign_in("127.0.0.1:9911", "root", "x", vec![], false), Err(e) if e.to_string().contains("isn't Audiobookshelf")), "");
    ok("no server", matches!(c.sign_in("127.0.0.1:1", "root", "x", vec![], false), Err(e) if e.to_string().contains("Can't reach")), "");
    ok("sign in", c.sign_in(&url, "root", "testpass", vec![], false).is_ok(), c.account().map(|a| a.version));
    let books = c.libraries().iter().find(|l| !l.podcast).unwrap().id.clone();
    c.select_library(&books); let _ = c.refresh_library(&books);
    let items = c.items(); ok("library", items.len() == 6, items.len());
    ok("shelves", c.shelves().len() >= 2, c.shelves().iter().map(|s| s.label.clone()).collect::<Vec<_>>());
    let id = |t: &str| items.iter().find(|i| i.title.contains(t)).unwrap().id.clone();
    let (tm, dr, ti, op, og, fl) = (id("Time Machine"), id("Dracula"), id("Treasure"), id("Twenty"), id("Franken"), id("Journey"));
    ok("local search", items.iter().filter(|i| i.matches("verne earth")).count() == 1, "");
    // reset
    for i in [&tm, &dr, &ti] { c.set_finished(i, "", true); c.set_finished(i, "", false) } c.flush();

    c.set_chapters(&tm, &(0..13).map(|i| Chapter { start: i as f64 * 1980. / 13., end: (i + 1) as f64 * 1980. / 13., title: format!("Chapter {}", i + 1) }).collect::<Vec<_>>()).ok().unwrap();
    // --- playback in every format; the tone rises 20 Hz every 10 s, so pitch proves position
    c.edit_settings(|s| s.auto_rewind = false);
    let t0 = std::time::Instant::now();
    ok("play m4b (AAC stereo)", matches!(c.play(&tm, "", Some(0.)), Ok(Play::Started)) && until(5, || c.snapshot().pos > 1.), t0.elapsed());
    let f = hz(); ok("pitch at start", (f - 220.).abs() < 8. || (f - 240.).abs() < 8., f);
    let t0 = std::time::Instant::now(); c.seek(1501.); until(5, || { let p = c.snapshot().pos; p > 1501.5 && p < 1520. });
    // instantaneous frequency of sin(2pi*F(t)*t) within a step is F(t)
    let f = hz(); let p = c.snapshot().pos; let e = 220. + 20. * (p / 10.).floor(); ok("seek lands on the right audio", (f - e).abs() < 45., (f, e, p, t0.elapsed()));
    ok("chapter", c.snapshot().chapter == 9, c.snapshot().chapter); ok("undo offered", c.snapshot().undo.is_some(), "");
    c.undo(); wait(400); ok("undo returns", c.snapshot().pos < 40., c.snapshot().pos);
    c.set_speed(2.); wait(200); let a = c.snapshot().pos; let t = std::time::Instant::now(); wait(1500); let b = c.snapshot().pos; let x = (b - a) / t.elapsed().as_secs_f64() / 10.; ok("2x speed advances at 2x", x > 1.5 && x < 2.2, x);
    let f = hz(); let p = c.snapshot().pos; let e = 220. + 20. * (p / 10.).floor(); ok("2x keeps pitch", (f - e).abs() < 30., (f, e)); c.set_speed(1.);
    c.pause(); wait(200); let a = c.snapshot().pos; wait(400); ok("pause holds", (c.snapshot().pos - a).abs() < 0.01 && !c.snapshot().playing, "");
    c.resume(); wait(400); ok("resume moves on", c.snapshot().pos > a + 0.5, "");
    for (n, i) in [("mp3", &dr), ("AAC mono m4b", &ti), ("opus", &op), ("vorbis", &og), ("flac", &fl)] { let r = c.play(i, "", Some(65.)); let k = until(6, || c.snapshot().pos > 67.); let f = hz(); let p = c.snapshot().pos; let base = if n == "mp3" { 300. } else { 220. }; let e = base + 20. * (p / 10.).floor(); ok(&format!("{n} plays from 1:05"), r.is_ok() && k && (f - e).abs() < 40., (f, e, p, c.snapshot().error)); }
    c.play(&dr, "", Some(297.)).ok().unwrap(); ok("runs on into the next file", until(5, || c.snapshot().pos > 303.), c.snapshot().pos); let f = hz(); ok("second file's audio", (f - 400.).abs() < 45., f);
    println!("memory while streaming: {:.0} MB", rss());

    // --- token expiry (server set to 20 s tokens)
    wait(21000); let n = c.account().unwrap().access; ok("expired token renews itself", c.api().ok().unwrap().me().is_ok() , ""); ok("renewed token saved", c.root.get::<Vec<api::Account>>("accounts.json")[0].access != n || c.account().unwrap().access == c.root.get::<Vec<api::Account>>("accounts.json")[0].access, "");
    { let hs: Vec<_> = (0..6).map(|_| { let a = c.api().ok().unwrap(); std::thread::spawn(move || a.me().is_ok()) }).collect(); wait(0); ok("parallel requests share one renewal", hs.into_iter().all(|h| h.join().unwrap()), ""); }

    // --- progress reaches the server
    c.play(&ti, "", Some(100.)).ok().unwrap(); until(8, || c.snapshot().pos > 140.); c.pause(); wait(800); c.flush();
    let sp = c.api().ok().unwrap().progress(&ti, "").ok().flatten().unwrap(); ok("place saved on server", (sp.time - c.snapshot().pos).abs() < 1.5, (sp.time, c.snapshot().pos)); ok("nothing left unsent", c.unsynced() == 0, c.unsynced());
    // --- bookmark
    let b = c.add_bookmark(None).unwrap(); c.flush(); let me = c.api().ok().unwrap().me().ok().unwrap(); ok("bookmark on server", me["bookmarks"].as_array().unwrap().iter().any(|x| x["time"] == b.time && x["title"] == b.title), &b.title); c.del_bookmark(&b); c.flush(); ok("bookmark removed", !c.api().ok().unwrap().me().ok().unwrap()["bookmarks"].as_array().unwrap().iter().any(|x| x["time"] == b.time), "");

    // --- downloads
    let it = c.item(&dr).ok().unwrap(); c.download(&it, ""); ok("download finishes", until(20, || c.is_downloaded(&dr)), c.download_state(&dr).map(|d| (d.done, d.total)));
    c.play(&dr, "", Some(10.)).ok().unwrap(); wait(300); ok("plays the downloaded copy", c.snapshot().local && c.snapshot().pos > 10., "");

    // --- offline: point the account at a dead port, listen, come back
    let real = c.account().unwrap().server; let set = |u: &str| { c.api().ok().unwrap().account.write().unwrap().server = u.into() };
    c.stop(); c.flush(); set("http://127.0.0.1:1");
    ok("offline play works", matches!(c.play(&dr, "", Some(400.)), Ok(Play::Started)) && until(5, || c.snapshot().pos > 420.), c.snapshot().error); c.pause(); wait(300); let at = c.snapshot().pos; c.flush(); ok("kept for later", c.unsynced() > 0, c.unsynced()); ok("shown as offline", !c.is_online(), "");
    ok("streaming offline explains itself", matches!(c.play(&fl, "", None), Err(_)) || until(30, || !c.snapshot().error.is_empty()) , c.snapshot().error);
    c.stop(); set(&real); c.flush(); let sp = c.api().ok().unwrap().progress(&dr, "").ok().flatten().unwrap(); ok("offline listening arrives", (sp.time - at).abs() < 1.5 && c.unsynced() == 0, (sp.time, at));

    // --- conflict: phone offline >60 s while another device moves on
    set("http://127.0.0.1:1"); c.play(&dr, "", Some(500.)).ok().unwrap(); PACE.store(1, Ordering::Relaxed); wait(3000);
    let other = rustyaudiobooks_core::api::login(&api::probe(&real, &[], false).ok().unwrap(), "root", "testpass", vec![], false).ok().unwrap().0; let o = api::Api::new(other, Box::new(|_| ())); wait(3000); o.patch(&format!("/api/me/progress/{dr}"), serde_json::json!({"currentTime": 900, "duration": 1200})).ok().unwrap();
    println!("(listening offline for a minute)"); wait(57000); c.stop(); set(&real); c.flush(); let cf = c.conflicts(); ok("both places kept", cf.len() == 1 && (cf[0].server.time - 900.).abs() < 1. && cf[0].phone.time > 555., cf.first().map(|c| (c.phone.time, c.server.time)));
    ok("play asks which place", matches!(c.play(&dr, "", None), Ok(Play::Choose(_))), ""); if let Some(x) = cf.first() { c.resolve(x, 900., true).ok().unwrap(); wait(1500); ok("carries on from the chosen place", c.snapshot().pos >= 900. && c.conflicts().is_empty(), c.snapshot().pos); }
    PACE.store(10, Ordering::Relaxed);

    // --- sleep timer and the morning after
    c.play(&tm, "", Some(140.)).ok().unwrap(); PACE.store(20, Ordering::Relaxed); c.sleep_minutes(0.12); ok("sleep timer pauses", until(12, || !c.snapshot().playing), ""); let n = c.night(); ok("morning choices", n.as_ref().is_some_and(|n| n.stops.len() >= 2), n.map(|n| n.stops.iter().map(|s| (util::clock(s.time), s.why.clone())).collect::<Vec<_>>()));
    c.play(&tm, "", Some(290.)).ok().unwrap(); c.sleep_chapter(); ok("stops at the end of the chapter", until(10, || !c.snapshot().playing) && (c.snapshot().pos - 304.6).abs() < 6., c.snapshot().pos);

    // --- Audible matching
    let a = c.api().ok().unwrap(); ok("providers", a.providers().ok().unwrap().iter().any(|p| p.0 == "audible.uk"), "");
    let m = a.search_match(&tm, "audible.uk", "The Time Machine", "H. G. Wells").ok().unwrap(); ok("Audible search", m.len() == 2 && m[0].asin == "B002V0PN36", m.iter().map(|m| (m.title.clone(), m.narrator.clone(), m.minutes)).collect::<Vec<_>>());
    let i = c.apply_match(&tm, &m[0], &Pick::default()); match i { Ok(i) => { ok("match applied", i.lite.asin == "B002V0PN36" && i.narrators == ["Test Reader", "Second Reader"] && i.series == [("Wells Collection".to_string(), "2".to_string())] && i.lite.tags == ["Time Travel", "Dystopian"] && i.lite.genres.len() == 2 && i.publisher == "Stub Audio" && i.lite.year == "2008", (&i.lite.tags, &i.lite.genres, &i.series, &i.description)); ok("cover arrives", i.lite.cover && c.cover_file(&tm, i.lite.updated).is_some(), ""); } Err(e) => ok("match applied", false, e.to_string()) }
    let keep = Pick { title: false, author: false, narrator: true, cover: false, series: false, description: false, publisher: false, genres: false, tags: false, ids: false, language: false }; let i = c.apply_match(&tm, &m[1], &keep).ok().unwrap(); ok("only ticked fields change", i.narrators == ["Full Cast"] && i.lite.asin == "B002V0PN36" && i.lite.title == "The Time Machine", "");
    c.apply_match(&tm, &m[0], &Pick::default()).ok();
    let ch = a.find_chapters("B002V0PN36", "uk"); let ch = ch.map(|c| c.0).unwrap_or_default(); ok("Audible chapters", ch.len() == 4, ch.iter().map(|c| c.title.clone()).collect::<Vec<_>>()); let i = c.set_chapters(&tm, &ch).ok().unwrap(); ok("chapters applied", i.chapters.len() == 4 && i.chapters[1].title == "The Inventor", "");
    ok("tags written into the files", a.embed_tags(&tm).is_ok() && { wait(500); until(30, || !a.embed_running(&tm).unwrap_or(true)) }, "");
    ok("still plays after its tags were written", c.play(&tm, "", Some(820.)).is_ok() && until(8, || c.snapshot().pos > 825.), c.snapshot().error); c.seek(1975.); ok("reaches the end", until(12, || c.progress(&tm, "").is_some_and(|p| p.finished)), c.snapshot().error); let r = c.play(&tm, "", Some(100.)); ok("plays again after finishing", r.is_ok() && until(6, || c.snapshot().pos > 104.), c.snapshot().error);
    let it = c.item(&tm).ok().unwrap(); c.download(&it, ""); ok("downloads a retagged file", until(20, || c.is_downloaded(&tm)), c.download_state(&tm).map(|d| (d.done, d.total, d.error))); c.remove_download(&tm);
    let i = c.edit_item(&tm, serde_json::json!({"metadata": {"subtitle": "Edited by hand"}, "tags": ["Mine"]})).ok().unwrap(); ok("manual edit", i.lite.subtitle == "Edited by hand" && i.lite.tags == ["Mine"], "");
    // --- groups, stats, podcasts
    a.create_group(&books, "Favourites", false, &tm).ok().unwrap(); a.create_group(&books, "Up next", true, &dr).ok().unwrap(); let g = c.groups().ok().unwrap(); let (co, pl) = (g.iter().find(|g| !g.playlist).unwrap(), g.iter().find(|g| g.playlist).unwrap()); a.add_to_group(co, &ti).ok().unwrap(); a.add_to_group(pl, &ti).ok().unwrap(); a.remove_from_group(co, &tm).ok().unwrap(); let g = c.groups().ok().unwrap(); ok("collections and playlists", g.iter().any(|g| !g.playlist && g.items == [(ti.clone(), String::new())]) && g.iter().any(|g| g.playlist && g.items.len() == 2), ""); for x in &g { a.delete_group(x).ok().unwrap() }
    ok("stats", a.stats().ok().unwrap()["totalTime"].as_f64().unwrap_or(0.) > 60., a.stats().ok().unwrap()["totalTime"].clone());
    let pod = c.libraries().iter().find(|l| l.podcast).unwrap().id.clone(); c.select_library(&pod); c.refresh_library(&pod).ok().unwrap(); let p = c.item(&c.items()[0].id).ok().unwrap(); ok("podcast episodes", p.episodes.len() == 2, ""); ok("episode plays and finishes", c.play(&p.lite.id, &p.episodes[0].id, Some(112.)).is_ok() && { PACE.store(10, Ordering::Relaxed); until(8, || c.progress(&p.lite.id, &p.episodes[0].id).is_some_and(|p| p.finished)) }, ""); c.flush(); ok("finished on server", a.progress(&p.lite.id, &p.episodes[0].id).ok().flatten().is_some_and(|p| p.finished), "");
    c.select_library(&books);
    println!("memory at the end: {:.0} MB", rss());
    // --- restart keeps everything
    let c2 = Core::build(&dir.join("data"), &dir.join("cache")); ok("restart remembers", c2.items().len() >= 6 && c2.account().is_some() && c2.is_downloaded(&dr), "");
    c.sign_out(); ok("sign out", c.account().is_none(), ""); let _ = std::fs::remove_dir_all(&dir);
    println!("{} failed", FAILS.load(Ordering::Relaxed)); let _ = Arc::strong_count(&c);
}
