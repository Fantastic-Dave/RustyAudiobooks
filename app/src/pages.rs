//! Admin, podcast and library pages. Each page loads some data, then describes itself as lines;
//! what a line does is a closure kept beside it.
use super::*;
use rustyaudiobooks_core::api::{Err as ApiErr, Res};
use rustyaudiobooks_core::util::esc;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub type Act = Rc<dyn Fn(&mut Ui, i32)>;
type Form = HashMap<String, Value>;
pub struct Pg { pub path: String, data: Value, form: Form, seeds: Form, acts: Vec<Option<Act>>, loaded: bool, y: f32 }
pub enum After { Stay(String), Back(String) }
struct B<'a> { d: &'a Value, form: Form, seeds: Form, lines: Vec<Line>, acts: Vec<Option<Act>>, title: String, ic: I<'a>, acc: api::Account }

fn t(v: &Value) -> String { match v { Value::String(s) => s.clone(), Value::Number(n) => n.to_string(), Value::Bool(b) => b.to_string(), _ => String::new() } }
fn arr(v: &Value) -> impl Iterator<Item = &Value> { v.as_array().into_iter().flatten() }
fn code(x: &str) -> String { const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"; let mut o = String::new(); for c in x.as_bytes().chunks(3) { let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32; for i in 0..4 { o.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }) } } esc(&o) }
fn date(v: &Value) -> String { v.as_i64().filter(|x| *x > 0).map(util::when).unwrap_or_default() }
fn opts(v: &[(&str, &str)]) -> Vec<(String, String)> { v.iter().map(|x| (x.0.into(), x.1.into())).collect() }
/// Plain text back to the simple HTML the server keeps, or nothing if it wasn't changed.
fn html(now: &str, old: &str) -> Option<Value> { (now.trim() != util::plain(old).trim()).then(|| now.lines().filter(|l| !l.trim().is_empty()).map(|l| format!("<p>{}</p>", l.replace('&', "&amp;").replace('<', "&lt;"))).collect::<String>().into()) }
fn yes(v: &Value) -> bool { *v == Value::Bool(true) }
fn slug(x: &str) -> String { let v: String = x.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect(); v.split('-').filter(|x| !x.is_empty()).collect::<Vec<_>>().join("-") }
const TIMES: [(&str, &str); 7] = [("", "Never"), ("0 * * * *", "Every hour"), ("0 */6 * * *", "Every 6 hours"), ("0 1 * * *", "Every night at 1:00"), ("30 1 * * *", "Every night at 1:30"), ("0 0 * * 0", "Every Sunday"), ("custom", "Custom…")];

impl B<'_> {
    fn line(&mut self, kind: Kind, title: impl AsRef<str>, sub: impl AsRef<str>, right: impl AsRef<str>, act: Option<Act>) -> &mut Line { self.acts.push(act); let id = (self.acts.len() - 1).to_string(); self.lines.push(Line { id: s(id), kind, title: s(title), sub: s(sub), right: s(right), ..Default::default() }); self.lines.last_mut().unwrap() }
    fn head(&mut self, x: impl AsRef<str>) { self.line(Kind::Head, x, "", "", None); }
    fn body(&mut self, x: impl AsRef<str>) { self.line(Kind::Body, x, "", "", None); }
    fn ink(&mut self, x: impl AsRef<str>) { self.line(Kind::Body, x, "", "", None).on = true; }
    fn warn(&mut self, x: impl AsRef<str>) { self.line(Kind::Body, x, "", "", None).red = true; }
    fn note(&mut self, x: impl AsRef<str>, y: impl AsRef<str>) { self.line(Kind::Note, x, y, "", None); }
    fn nav(&mut self, icon: Option<Image>, title: impl AsRef<str>, sub: impl AsRef<str>, path: impl Into<String>) -> &mut Line { let p = path.into(); let l = self.line(Kind::Nav, title, sub, "", Some(Rc::new(move |u, _| u.open_page(&p)))); if let Some(i) = icon { l.icon = i; l.has_icon = true } l }
    fn act(&mut self, icon: Option<Image>, title: impl AsRef<str>, sub: impl AsRef<str>, f: impl Fn(&mut Ui) + 'static) -> &mut Line { let l = self.line(Kind::Action, title, sub, "", Some(Rc::new(move |u, _| f(u)))); if let Some(i) = icon { l.icon = i; l.has_icon = true } l }
    fn button(&mut self, x: impl AsRef<str>, f: impl Fn(&mut Ui) + 'static) { self.line(Kind::Button, x, "", "", Some(Rc::new(move |u, _| f(u)))); }
    fn plain(&mut self, x: impl AsRef<str>, f: impl Fn(&mut Ui) + 'static) { self.line(Kind::Plain, x, "", "", Some(Rc::new(move |u, _| f(u)))); }
    /// Asks before doing anything that can't be undone.
    fn risky(&mut self, x: &str, q: impl Into<String>, why: impl Into<String>, f: impl Fn(&mut Ui) + 'static) { let (q, why, y, f) = (q.into(), why.into(), x.to_string(), Rc::new(f)); let ic = self.ic.get_trash(); let l = self.line(Kind::Action, x, "", "", Some(Rc::new(move |u, _| { let f = f.clone(); u.ask_then(&q, &why, &y, true, Rc::new(move |u, _| f(u))) }))); l.red = true; l.icon = ic; l.has_icon = true; }
    fn seed(&mut self, k: &str, v: Value) -> Value { if let Some(x) = self.form.get(k) { return x.clone() } self.seeds.insert(k.into(), v.clone()); self.form.insert(k.into(), v.clone()); v }
    fn put(&mut self, kind: Kind, k: &str, label: &str, hint: &str, sub: &str, v: String) { let x = self.seed(k, v.into()); self.line(kind, label, sub, hint, None); let l = self.lines.last_mut().unwrap(); l.id = s(format!("f:{k}")); l.text = s(t(&x)); }
    fn field(&mut self, k: &str, label: &str, hint: &str, v: impl Into<String>) { self.put(Kind::Field, k, label, hint, "", v.into()) }
    fn field_note(&mut self, k: &str, label: &str, hint: &str, sub: &str, v: impl Into<String>) { self.put(Kind::Field, k, label, hint, sub, v.into()) }
    fn secret(&mut self, k: &str, label: &str, v: impl Into<String>) { self.put(Kind::Secret, k, label, "", "", v.into()) }
    fn area(&mut self, k: &str, label: &str, v: impl Into<String>) { self.put(Kind::Area, k, label, "", "", v.into()) }
    fn toggle(&mut self, k: &str, label: &str, sub: &str, v: bool) -> bool { let on = yes(&self.seed(k, v.into())); let k = k.to_string(); self.line(Kind::Toggle, label, sub, "", Some(Rc::new(move |u, _| { let on = u.on(&k); u.set(&k, (!on).into()) }))).on = on; on }
    fn choice(&mut self, k: &str, label: &str, sub: &str, o: Vec<(String, String)>, v: impl Into<String>) -> String {
        let x = t(&self.seed(k, v.into().into())); let shown = o.iter().find(|y| y.0 == x).map_or(x.clone(), |y| y.1.clone()); let (k, lab) = (k.to_string(), label.to_string());
        self.line(Kind::Choice, label, sub, shown, Some(Rc::new(move |u, _| { let now = u.f(&k); let k = k.clone(); u.choose(&lab, o.iter().map(|x| row(&x.0, &x.1, "", "", x.0 == now)).collect(), Rc::new(move |u, x| u.set(&k, x.into()))) }))); x
    }
    fn times(&mut self, k: &str, label: &str, sub: &str, v: &str) { let known = TIMES.iter().any(|x| x.0 == v); if self.choice(k, label, sub, opts(&TIMES), if known { v } else { "custom" }) == "custom" { self.field_note(&format!("{k}-own"), "Cron expression", "Such as 0 3 * * 1", "Minute, hour, day of month, month, day of week.", v) } }
    fn ticks(&mut self, k: &str, items: Vec<(String, String, String)>, v: Value) {
        let on = self.seed(k, v);
        for (id, a, b) in items { let is = arr(&on).any(|x| *x == id.as_str()); let k = k.to_string(); self.line(Kind::Tick, a, b, "", Some(Rc::new(move |u, _| { let mut l: Vec<Value> = arr(&u.val(&k)).cloned().collect(); if let Some(i) = l.iter().position(|x| *x == id.as_str()) { l.remove(i); } else { l.push(id.clone().into()) } u.set(&k, l.into()) }))).on = is; }
    }
    /// Lines that can be moved up and down; the order is kept in the form as ids.
    fn order(&mut self, k: &str, items: &[(String, String, String)]) {
        let o = self.seed(k, items.iter().map(|x| Value::from(x.0.clone())).collect());
        for (i, id) in arr(&o).enumerate() { let Some(x) = items.iter().find(|x| *id == x.0.as_str()) else { continue }; let k = k.to_string(); self.line(Kind::Move, &x.1, &x.2, "", Some(Rc::new(move |u, d| { if d == 0 { return } let mut l: Vec<Value> = arr(&u.val(&k)).cloned().collect(); let j = i as i32 + d; if j >= 0 && (j as usize) < l.len() { l.swap(i, j as usize) } u.set(&k, l.into()) }))); }
    }
}

impl Ui {
    // ---- the machinery ---------------------------------------------------------------------
    pub fn open_page(&mut self, path: &str) {
        self.app().set_sheet(Sheet::None);
        if let Some(p) = self.pages.last_mut() { p.y = self.win.global::<App>().get_page_y() }
        self.pages.push(Pg { path: path.into(), data: Value::Null, form: Form::new(), seeds: Form::new(), acts: vec![], loaded: false, y: 0. });
        self.stack.push(Screen::Page);
        let a = self.app(); a.set_page_error("".into()); a.set_page_title("".into()); a.set_page_lines(model(vec![])); a.set_page_y(0.); a.set_error("".into()); a.set_screen(Screen::Page);
        self.load_page(true);
    }
    /// Shows the page beneath again, with fresh data.
    pub fn page_again(&mut self) { let y = self.pages.last().map_or(0., |p| p.y); self.render(true); self.app().set_page_y(y); self.load_page(false); }
    fn load_page(&mut self, first: bool) {
        let Some(p) = self.pages.last() else { return }; let path = p.path.clone(); let same = path.clone();
        if first { self.app().set_page_loading(true) }
        self.polled = Instant::now();
        job(&self.core, move |c| load(&path, c), move |u, r| {
            u.app().set_page_loading(false);
            let Some(p) = u.pages.last_mut().filter(|p| p.path == same) else { return };
            match r { Ok(d) => { if p.loaded && p.data == d { return u.render(false) } let fresh = !p.loaded; p.data = d; p.loaded = true;
                // Take the server's new values, except where something has been typed and not saved.
                let seeds = std::mem::take(&mut p.seeds); for (k, v) in seeds { if p.form.get(&k) == Some(&v) { p.form.remove(&k); } else { p.seeds.insert(k, v); } } u.render(fresh) } Err(e) => if !p.loaded { u.app().set_page_title("Couldn't load this".into()); u.app().set_page_error(s(e.to_string())) } }
        });
    }
    pub fn render(&mut self, fresh: bool) {
        let Some(mut p) = self.pages.pop() else { return }; if !p.loaded { self.pages.push(p); return }
        let data = std::mem::take(&mut p.data);
        let win = self.win.clone_strong();
        let mut b = B { d: &data, form: std::mem::take(&mut p.form), seeds: std::mem::take(&mut p.seeds), lines: vec![], acts: vec![], title: String::new(), ic: win.global::<I>(), acc: self.core.account().unwrap_or_default() };
        let (kind, arg) = p.path.split_once(':').unwrap_or((&p.path, ""));
        self.build(&mut b, kind, arg);
        let B { form, seeds, lines, acts, title, .. } = b;
        p.form = form; p.seeds = seeds; p.acts = acts; p.data = data; self.pages.push(p);
        let a = self.app(); a.set_page_title(s(title));
        // Changing rows in place keeps the keyboard, the cursor and the scroll position where they are.
        if fresh { a.set_page_lines(model(lines)); return }
        let m = a.get_page_lines();
        if m.row_count() != lines.len() { a.set_page_lines(model(lines)); return }
        for (i, l) in lines.into_iter().enumerate() { if m.row_data(i).as_ref() != Some(&l) { m.set_row_data(i, l) } }
    }
    pub fn page_tap(&mut self, id: &str, d: i32) { self.app().set_page_error("".into()); let f = id.parse::<usize>().ok().and_then(|i| self.pages.last()?.acts.get(i)?.clone()); if let Some(f) = f { f(self, d) } }
    pub fn page_edit(&mut self, id: &str, v: &str) { if let (Some(k), Some(p)) = (id.strip_prefix("f:"), self.pages.last_mut()) { p.form.insert(k.into(), v.into()); } }
    pub fn page_poll(&mut self) {
        let Some(p) = self.pages.last() else { return }; let k = p.path.split(':').next().unwrap_or("");
        let sr = self.core.server_rev.load(Ordering::Relaxed); let changed = sr != self.srev; self.srev = sr;
        let busy = matches!(k, "tasks" | "queue" | "m4b" | "upload" | "sessions-open");
        if (busy && self.polled.elapsed() > Duration::from_secs(2)) || (changed && matches!(k, "tasks" | "queue" | "m4b" | "author" | "item" | "users" | "sessions-open")) { if k == "upload" { self.polled = Instant::now(); self.render(false) } else { self.load_page(false) } }
    }
    fn val(&self, k: &str) -> Value { self.pages.last().and_then(|p| p.form.get(k)).cloned().unwrap_or_default() }
    fn f(&self, k: &str) -> String { t(&self.val(k)).trim().to_string() }
    fn on(&self, k: &str) -> bool { yes(&self.val(k)) }
    fn n(&self, k: &str) -> f64 { self.f(k).replace(',', ".").parse().unwrap_or(0.) }
    fn time(&self, k: &str) -> String { let v = self.f(k); if v == "custom" { self.f(&format!("{k}-own")) } else { v } }
    fn set(&mut self, k: &str, v: Value) { if let Some(p) = self.pages.last_mut() { p.form.insert(k.into(), v); } self.render(false) }
    fn list(&self, k: &str) -> Vec<String> { arr(&self.val(k)).map(t).collect() }
    fn oops(&self, e: impl std::fmt::Display) { let a = self.app(); a.set_page_error(s(e.to_string())); a.set_page_y(0.) }
    fn choose(&mut self, title: &str, rows: Vec<Row>, f: Rc<dyn Fn(&mut Ui, &str)>) { let a = self.app(); a.set_choice_title(s(title)); a.set_choices(model(rows)); self.choice = Some(f); self.app().set_sheet(Sheet::Choices) }
    pub fn chosen_row(&mut self, id: &str) { self.app().set_sheet(Sheet::None); if let Some(f) = self.choice.take() { f(self, id) } }
    pub fn ask_then(&mut self, q: &str, why: &str, y: &str, danger: bool, f: Act) { self.confirm = Some(f); self.ask(q, why, y, "confirmed", "", danger) }
    fn after(&mut self, a: After) {
        // Whatever changed, the open book may be part of it.
        if let Some(i) = self.item.as_ref().map(|i| i.lite.id.clone()) { let w = i.clone(); job(&self.core, move |c| c.item(&i), move |u, r| if let Ok(i) = r && u.item.as_ref().is_some_and(|x| x.lite.id == w) { u.item = Some(i) }) }
        match a { After::Stay(m) => { if !m.is_empty() { self.toast(m) } self.load_page(false) } After::Back(m) => { self.back(); if !m.is_empty() { self.toast(m) } } }
    }
    fn work(&mut self, f: impl FnOnce(&Arc<Core>) -> Res<()> + Send + 'static, a: After) { self.app().set_page_loading(true); job(&self.core, f, move |u, r| { u.app().set_page_loading(false); match r { Ok(()) => u.after(a), Err(e) => u.oops(e) } }) }
    fn send(&mut self, m: &'static str, path: String, body: Option<Value>, a: After) {
        // What's being saved is no longer unsaved.
        if body.is_some() && let Some(p) = self.pages.last_mut() { let f = p.form.clone(); for k in p.seeds.keys().cloned().collect::<Vec<_>>() { if let Some(v) = f.get(&k) { p.seeds.insert(k, v.clone()); } } }
        self.work(move |c| c.api()?.call(m, &path, body.as_ref()).map(|_| ()), a) }
    /// Asks the phone for files, then carries on with them.
    fn pick(&mut self, kind: &str, many: bool, f: impl FnOnce(&mut Ui, Vec<PathBuf>) + 'static) { self.files = Some(Box::new(f)); crate::pick(kind, many) }
    fn keep(&mut self, path: String, name: String) {
        self.toast("Saving to your Downloads folder…");
        job(&self.core, move |c| { let name = name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-"); let d = c.cache.join("out"); let _ = std::fs::create_dir_all(&d); let f = d.join(&name); c.api()?.save(&path, &f, &|_, _| ())?; let ok = crate::keep(&f.to_string_lossy(), &name); let _ = std::fs::remove_file(f); if ok { Ok(name) } else { Err(ApiErr::Bad(util::dev("Android wouldn't save that file."))) } }, |u, r| u.toast(match r { Ok(n) => format!("{n} is in your Downloads folder."), Err(e) => e.to_string() }))
    }
    fn lib(&self) -> model::Library { self.core.library().unwrap_or_default() }

    // ---- what each page says ---------------------------------------------------------------
    fn build(&mut self, b: &mut B, kind: &str, arg: &str) {
        let d = b.d; let id = arg.to_string(); let lib = self.lib(); let me = b.acc.clone();
        match kind {
            // ======== library ========
            "lib-tools" => {
                b.title = "Library tools".into(); b.body(format!("For {}.", lib.name));
                if lib.podcast {
                    b.nav(Some(b.ic.get_clock()), "New episodes", "The latest from every podcast", "recent");
                    if me.admin { b.nav(Some(b.ic.get_plus()), "Add a podcast", "Search, or paste a feed address", "find-podcast"); b.nav(Some(b.ic.get_folder()), "Import subscriptions", "From another app's OPML file", "opml"); b.act(Some(b.ic.get_share()), "Export subscriptions", util::dev("Saves an OPML file to this phone").as_str(), { let l = lib.id.clone(); move |u| u.keep(format!("/api/libraries/{l}/opml"), "podcasts.opml".into()) }); b.nav(Some(b.ic.get_download()), "Server downloads", "Episodes the server is fetching", format!("queue:{}", lib.id)); }
                }
                if me.can_update { b.act(Some(b.ic.get_check()), if lib.podcast { "Select several podcasts" } else { "Select several books" }, "Edit, match, tag or delete together", |u| { u.picked.clear(); u.app().set_choosing(true); u.app().set_view(0); u.go(Screen::Library) }); }
                if me.can_upload && !lib.podcast { b.nav(Some(b.ic.get_plus()), "Upload a book", util::dev("From this phone to the server").as_str(), "upload"); }
                b.head("Tidy up");
                if !lib.podcast { b.nav(Some(b.ic.get_mic()), "Narrators", "Rename or remove", "narrators"); }
                if me.admin { b.nav(Some(b.ic.get_tag()), "Tags", "Rename or remove everywhere", "tags"); b.nav(Some(b.ic.get_tag()), "Genres", "Rename or remove everywhere", "genres"); }
                if me.admin {
                    let l = lib.id.clone(); b.act(Some(b.ic.get_sync()), "Scan for new files", "", { let l = l.clone(); move |u| u.send("POST", format!("/api/libraries/{l}/scan"), None, After::Stay("Scanning. New books appear as they're found.".into())) });
                    b.act(Some(b.ic.get_sync()), "Rescan everything", "Reads every file again; slow on a large library", { let l = l.clone(); move |u| u.send("POST", format!("/api/libraries/{l}/scan?force=1"), None, After::Stay("Scanning every file.".into())) });
                    if !lib.podcast { let p = provider_name(&lib.provider); let l = l.clone(); b.act(Some(b.ic.get_wand()), "Match the whole library", format!("Looks up every book on {p}"), move |u| { let l = l.clone(); u.ask_then("Match every book?", "The server looks up each book in turn and fills in missing details. This can take hours for a large library, and its first guess can be wrong.", "Match them all", false, Rc::new(move |u, _| u.send("GET", format!("/api/libraries/{l}/matchall"), None, After::Stay("The server is matching the library.".into())))) }); }
                    let bad = self.core.items().iter().filter(|i| i.missing).count(); if bad > 0 { let l = l.clone(); b.risky(&format!("Remove {} with missing files", plural(bad, "item")), "Remove items with missing files?", "Their files are already gone. This removes their entries and everyone's progress in them.", move |u| u.send("DELETE", format!("/api/libraries/{l}/issues"), None, After::Stay("Removed.".into()))) }
                    b.nav(Some(b.ic.get_settings()), "Library settings", "Name, folders, scanning, matching", format!("library:{l}"));
                    b.nav(Some(b.ic.get_rss()), "Open RSS feeds", "", "feeds");
                }
                b.nav(Some(b.ic.get_stats()), "About this library", "Size, longest books, most common authors", format!("lib-stats:{}", lib.id));
            }
            "lib-stats" => {
                b.title = "About this library".into(); b.ink(format!("{}, {}, {}", plural(d["totalItems"].as_u64().unwrap_or(0) as usize, if lib.podcast { "podcast" } else { "book" }), util::human(d["totalDuration"].as_f64().unwrap_or(0.)), util::bytes(d["totalSize"].as_u64().unwrap_or(0))));
                let open = |i: &Value| { let i = t(&i["id"]); Some(Rc::new(move |u: &mut Ui, _| u.open_item(&i)) as Act) };
                if arr(&d["longestItems"]).next().is_some() { b.head("Longest"); for i in arr(&d["longestItems"]).take(10) { b.line(Kind::Action, t(&i["title"]), "", util::human(i["duration"].as_f64().unwrap_or(0.)), open(i)); } }
                b.head("Largest"); for i in arr(&d["largestItems"]).take(10) { b.line(Kind::Action, t(&i["title"]), "", util::bytes(i["size"].as_u64().unwrap_or(0)), open(i)); }
                for (h, k, n) in [("Authors", "authorsWithCount", "name"), ("Genres", "genresWithCount", "genre")] { if arr(&d[k]).next().is_some() { b.head(h); for i in arr(&d[k]).take(10) { let g = format!("{}:{}", if n == "name" { "author" } else { "genre" }, t(&i[n])); b.line(Kind::Action, t(&i[n]), "", t(&i["count"]), Some(Rc::new(move |u, _| u.act("group", &g)))); } } }
            }
            "tags" | "genres" => { b.title = if kind == "tags" { "Tags" } else { "Genres" }.into(); b.body("Across every library on the server."); let v: Vec<String> = arr(&d[kind]).map(t).collect(); if v.is_empty() { b.body("There are none yet.") } let one = kind.trim_end_matches('s').to_string(); for x in v { b.nav(None, &x, "", format!("rename:{one}|{x}")); } }
            "narrators" => { b.title = "Narrators".into(); for x in arr(&d["narrators"]) { b.nav(None, t(&x["name"]), plural(x["numBooks"].as_u64().unwrap_or(0) as usize, "book"), format!("rename:narrator|{}", t(&x["name"]))); } if b.lines.is_empty() { b.body("There are none yet.") } }
            "rename" => {
                let (what, old) = id.split_once('|').map(|x| (x.0.to_string(), x.1.to_string())).unwrap_or_default(); b.title = old.clone(); b.field("name", "Name", "", old.clone()); b.body("Using a name that already exists merges the two.");
                let l = lib.id.clone(); b.button("Save", { let (w, o, l) = (what.clone(), old.clone(), l.clone()); move |u| { let n = u.f("name"); if n.is_empty() || n == o { return } let (m, p, v) = match w.as_str() { "narrator" => ("PATCH", format!("/api/libraries/{l}/narrators/{}", code(&o)), json!({"name": n})), "tag" => ("POST", "/api/tags/rename".into(), json!({"tag": o, "newTag": n})), _ => ("POST", "/api/genres/rename".into(), json!({"genre": o, "newGenre": n})) }; u.send(m, p, Some(v), After::Back("Renamed.".into())); u.refresh(false) } });
                b.risky("Remove it", format!("Remove “{old}”?"), format!("It's taken off every book that has it. The books stay."), move |u| { let p = match what.as_str() { "narrator" => format!("/api/libraries/{l}/narrators/{}", code(&old)), "tag" => format!("/api/tags/{}", code(&old)), _ => format!("/api/genres/{}", code(&old)) }; u.send("DELETE", p, None, After::Back("Removed.".into())); u.refresh(false) });
            }
            "bulk" => self.bulk(b),
            "upload" => {
                b.title = "Upload a book".into(); let files: Vec<PathBuf> = arr(&b.form.get("files").cloned().unwrap_or_default()).map(|x| t(x).into()).collect();
                if let Some((sent, all, _)) = &self.upload { let (s0, a) = (sent.load(Ordering::Relaxed).min(*all), *all); b.line(Kind::Bar, if s0 >= a { "The server is putting it in place…" } else { "Uploading…" }, format!("{} of {}", util::bytes(s0), util::bytes(a)), "", None).value = (s0 as f64 / a.max(1) as f64) as f32; b.body("Keep the app open until it's done."); b.plain("Stop", |u| if let Some(x) = &u.upload { x.2.store(true, Ordering::Relaxed) }); return }
                b.plain(if files.is_empty() { "Choose audio or ebook files" } else { "Choose different files" }, |u| u.pick("*/*", true, |u, v| { let first = v.first().and_then(|x| x.file_stem()).map(|x| x.to_string_lossy().into_owned()).unwrap_or_default(); if u.f("title").is_empty() { u.set("title", first.into()) } u.set("files", v.iter().map(|x| Value::from(x.to_string_lossy())).collect()) }));
                for f in &files { b.ink(f.file_name().unwrap_or_default().to_string_lossy()) }
                b.field("title", "Title", "", ""); b.field("author", "Author", "", ""); b.field("series", "Series", "Optional", "");
                let folders: Vec<(String, String)> = arr(&d["folders"]).map(|x| (t(&x["id"]), t(&x["fullPath"]))).collect(); let first = folders.first().map(|x| x.0.clone()).unwrap_or_default(); if folders.len() > 1 { b.choice("folder", "Folder", "", folders, first); } else { b.seed("folder", first.into()); }
                let l = lib.id.clone(); b.button("Upload", move |u| { let v: Vec<PathBuf> = u.list("files").into_iter().map(PathBuf::from).collect(); if v.is_empty() { return u.oops("Choose the files first.") } if u.f("title").is_empty() { return u.oops("Give the book a title.") }
                    let f = vec![("title", u.f("title")), ("author", u.f("author")), ("series", u.f("series")), ("library", l.clone()), ("folder", u.f("folder"))]; let all: u64 = v.iter().filter_map(|x| x.metadata().ok()).map(|m| m.len()).sum(); let (sent, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false))); u.upload = Some((sent.clone(), all, stop.clone())); u.render(false);
                    job(&u.core, move |c| c.api()?.upload("/api/upload", &f, &v.iter().map(|x| (String::new(), x.clone())).collect::<Vec<_>>(), sent, stop).map(|_| v), |u, r| { u.upload = None; match r { Ok(v) => { for x in v { u.core.discard(&x) } if let Some(p) = u.pages.last_mut().filter(|p| p.path == "upload") { p.form.clear(); p.seeds.clear(); } u.render(true); u.toast("Uploaded. It appears in the library in a moment."); let l = u.lib().id; job(&u.core, move |c| c.api()?.scan(&l), |_, _| ()) } Err(e) => { u.render(true); u.oops(e) } } }) });
            }
            // ======== one book ========
            "item" => {
                let it = self.item.clone().filter(|i| i.lite.id == id).or_else(|| self.core.cached_item(&id)).unwrap_or_default(); b.title = it.lite.title.clone(); let pod = it.lite.podcast; let i = id.clone();
                if !pod && me.can_update { b.nav(Some(b.ic.get_bookmark()), "Bookmarks", "Rename or remove", format!("bookmarks:{i}")); }
                if self.core.progress(&i, "").is_some() { let i = i.clone(); let l = b.act(Some(b.ic.get_undo()), "Forget my progress", "As if you'd never opened it", move |u| { let i = i.clone(); u.ask_then("Forget your progress?", "Your place and finished mark are removed. Your listening time still counts in your stats.", "Forget it", true, Rc::new(move |u, _| { let i = i.clone(); u.work(move |c| { let a = c.api()?; if let Some(p) = a.progress(&i, "")? { a.delete(&format!("/api/me/progress/{}", p.id))?; } c.refresh_all() }, After::Stay("Forgotten.".into())) })) }); l.red = false; }
                if me.can_upload || me.can_update { b.head("Cover"); let a = i.clone(); if me.can_upload { b.act(Some(b.ic.get_picture()), util::dev("Use a picture from this phone").as_str(), "", move |u| { let a = a.clone(); u.pick("image/*", false, move |u, v| { let Some(f) = v.into_iter().next() else { return }; u.work(move |c| { c.api()?.upload(&format!("/api/items/{a}/cover"), &[], &[("cover".into(), f.clone())], Default::default(), Default::default())?; c.discard(&f); c.item(&a).map(|_| ()) }, After::Stay("Cover changed.".into())) }) }); } if it.lite.cover && me.can_update { let a = i.clone(); b.risky("Remove the cover", "Remove the cover?", "The book shows its title on a plain colour instead.", move |u| u.send("DELETE", format!("/api/items/{a}/cover"), None, After::Stay("Cover removed.".into()))) } }
                b.head("Files"); b.nav(Some(b.ic.get_folder()), "Files", format!("{}, {}", plural(arr(&d["libraryFiles"]).count(), "file"), util::bytes(d["size"].as_u64().unwrap_or(0))), format!("files:{i}"));
                if it.tracks.len() > 1 && me.can_update { b.nav(Some(b.ic.get_sort()), "Track order", "", format!("tracks:{i}")); }
                if me.can_download { let (i, n) = (i.clone(), it.lite.title.clone()); b.act(Some(b.ic.get_download()), util::dev("Save a copy to this phone").as_str(), "The original files as a zip, in Downloads", move |u| u.keep(format!("/api/items/{i}/download"), format!("{n}.zip"))); }
                if me.admin { let a = i.clone(); b.act(Some(b.ic.get_sync()), "Rescan its files", "", move |u| u.send("POST", format!("/api/items/{a}/scan"), None, After::Stay("Rescanned.".into()))); if !pod && !it.tracks.is_empty() { b.nav(Some(b.ic.get_books()), "Convert to a single M4B", if it.tracks.len() > 1 { "Joins the files, with chapters" } else { "" }, format!("m4b:{i}")); }
                    b.head("Sharing"); if !pod { b.nav(Some(b.ic.get_share()), "Public link", if d["mediaItemShare"].is_object() { "Shared now" } else { "Anyone with the link can listen" }, format!("share:{i}")); } b.nav(Some(b.ic.get_rss()), "RSS feed", if d["rssFeed"].is_object() || d["rssFeed"].is_string() { "Open now" } else { "For podcast apps" }, format!("rss:item|{i}")); }
                if me.can_delete { b.head("Delete"); let (a, c, n) = (i.clone(), i.clone(), it.lite.title.clone()); let gone = |u: &mut Ui| { u.item = None; u.stack.retain(|x| !matches!(x, Screen::Page | Screen::Book)); u.pages.clear(); u.trail.clear(); let sc = *u.stack.last().unwrap_or(&Screen::Library); u.stack.pop(); u.go(sc); u.toast("Deleted.") };
                    b.risky("Remove from the library", format!("Remove {n}?"), "Everyone's progress in it is lost. The files stay on the server, so a later scan adds it back.", move |u| { let a = a.clone(); job(&u.core, move |c| c.api()?.delete(&format!("/api/items/{a}")), move |u, r| match r { Ok(_) => { gone(u); u.refresh(false) } Err(e) => u.oops(e) }) });
                    b.risky("Delete the files too", format!("Delete {n} and its files?"), "The audio files are deleted from the server's disk. This can't be undone.", move |u| { let c0 = c.clone(); job(&u.core, move |c| c.api()?.delete(&format!("/api/items/{c0}?hard=1")), move |u, r| match r { Ok(_) => { gone(u); u.refresh(false) } Err(e) => u.oops(e) }) }); }
            }
            "files" => { b.title = "Files".into(); b.body(t(&d["path"])); for f in arr(&d["libraryFiles"]) { b.nav(None, t(&f["metadata"]["relPath"]), format!("{}, {}", t(&f["fileType"]), util::bytes(f["metadata"]["size"].as_u64().unwrap_or(0))), format!("file:{id}|{}", t(&f["ino"]))); } }
            "file" => {
                let (i, ino) = id.split_once('|').map(|x| (x.0.to_string(), x.1.to_string())).unwrap_or_default(); let Some(f) = arr(&d["libraryFiles"]).find(|f| f["ino"] == ino.as_str()) else { b.title = "File".into(); return b.body("This file is gone.") }; let name = t(&f["metadata"]["filename"]); b.title = name.clone();
                let au = arr(&d["media"]["audioFiles"]).chain(arr(&d["media"]["episodes"]).map(|e| &e["audioFile"])).find(|a| a["ino"] == ino.as_str()); b.ink(format!("{}, {}", util::bytes(f["metadata"]["size"].as_u64().unwrap_or(0)), t(&f["fileType"])));
                if let Some(a) = au { b.ink(format!("{}, {} kbps, {}, {}", t(&a["codec"]).to_uppercase(), a["bitRate"].as_u64().unwrap_or(0) / 1000, t(&a["channelLayout"]), util::human(a["duration"].as_f64().unwrap_or(0.)))); let tags = a["metaTags"].as_object().map(|m| m.iter().map(|(k, v)| format!("{}: {}", k.trim_start_matches("tag"), t(v))).collect::<Vec<_>>().join("\n")).unwrap_or_default(); if !tags.is_empty() { b.head("Tags inside the file"); b.ink(tags) } }
                if f["fileType"] == "ebook" { let main = d["media"]["ebookFile"]["ino"] == ino.as_str(); let (a, c, n) = (i.clone(), ino.clone(), ino.clone()); b.button("Read", move |u| u.read(&a, Some(&n))); if me.can_update { let i = i.clone(); b.plain(if main { "Make it an extra, not the main ebook" } else { "Make it the main ebook" }, move |u| u.send("PATCH", format!("/api/items/{i}/ebook/{c}/status"), None, After::Stay("Changed.".into()))) } }
                if me.can_download { let (i, n, nm) = (i.clone(), ino.clone(), name.clone()); b.plain(util::dev("Save to this phone").as_str(), move |u| u.keep(format!("/api/items/{i}/file/{n}/download"), nm.clone())) }
                if me.can_delete { b.risky("Delete this file", format!("Delete {name}?"), "It's deleted from the server's disk. This can't be undone.", move |u| u.send("DELETE", format!("/api/items/{i}/file/{ino}"), None, After::Back("Deleted.".into()))) }
            }
            "tracks" => { b.title = "Track order".into(); b.body("The order the files play in."); let v: Vec<_> = arr(&d["media"]["audioFiles"]).map(|f| (t(&f["ino"]), t(&f["metadata"]["filename"]), util::human(f["duration"].as_f64().unwrap_or(0.)))).collect(); b.order("order", &v); let skip: Vec<String> = arr(&d["media"]["audioFiles"]).filter(|f| yes(&f["exclude"])).map(|f| t(&f["ino"])).collect();
                b.button("Save the order", move |u| { let o: Vec<Value> = u.list("order").iter().map(|i| json!({"ino": i, "exclude": skip.contains(i)})).collect(); u.send("PATCH", format!("/api/items/{id}/tracks"), Some(json!({"orderedFileData": o})), After::Back("Order saved.".into())) }) }
            "m4b" => {
                b.title = "Convert to M4B".into(); let tk = self.core.tasks().into_iter().rev().find(|x| x.item == id && x.action == "encode-m4b"); let running = tk.as_ref().is_some_and(|x| !x.done);
                if let Some(x) = tk { if x.failed { b.warn(if x.error.is_empty() { "The last conversion failed. The server's log will say why.".into() } else { x.error.clone() }) } else if x.done { b.note("The M4B is ready.", "The original files are kept in the server's cache folder until they're purged.") } else { b.line(Kind::Bar, "Converting…", format!("{:.0}%", x.progress), "", None).value = (x.progress / 100.) as f32; b.body("This carries on if you leave.") } }
                if running { b.plain("Stop", move |u| u.send("DELETE", format!("/api/tools/item/{id}/encode-m4b"), None, After::Stay("Stopped.".into()))) } else {
                    b.body("The server joins the audio files into one M4B with chapters, tags and the cover inside."); b.choice("codec", "Sound", "Keep the original where the format allows", opts(&[("copy", "Keep original"), ("aac", "Convert to AAC")]), "aac"); b.choice("bitrate", "Quality", "", opts(&[("32k", "32 kbps"), ("64k", "64 kbps"), ("128k", "128 kbps"), ("192k", "192 kbps")]), "128k"); b.choice("channels", "Channels", "", opts(&[("1", "Mono"), ("2", "Stereo")]), "2");
                    b.button("Start", move |u| { let p = format!("/api/tools/item/{id}/encode-m4b?codec={}&bitrate={}&channels={}", u.f("codec"), u.f("bitrate"), u.f("channels")); u.send("POST", p, None, After::Stay("The server has started.".into())) })
                }
            }
            "share" => {
                b.title = "Public link".into(); let sh = &d["mediaItemShare"];
                if sh.is_object() { let url = format!("{}/share/{}", me.server, t(&sh["slug"])); b.note(&url, match sh["expiresAt"].as_str() { Some(x) => format!("Stops working {}.", x.split('T').next().unwrap_or("")), None => "Works until you stop it.".into() }); b.button("Send the link", move |_| crate::share(&url)); let i = t(&sh["id"]); b.risky("Stop sharing", "Stop sharing?", "The link stops working at once.", move |u| u.send("DELETE", format!("/api/share/mediaitem/{i}"), None, After::Stay("No longer shared.".into()))) }
                else { b.body("Anyone with the link can listen in a browser, without an account. Your server has to be reachable from the internet."); b.field_note("slug", "Address", "", &format!("The link will be {}/share/…", me.server), slug(&t(&d["media"]["metadata"]["title"]))); b.choice("for", "Works for", "", opts(&[("1", "1 day"), ("7", "1 week"), ("30", "30 days"), ("0", "Always")]), "7"); b.toggle("dl", "Allow downloading", "", false); let m = t(&d["media"]["id"]);
                    b.button("Create the link", move |u| { let k = slug(&u.f("slug")); if k.is_empty() { return u.oops("Enter an address for the link.") } let n = u.n("for") as i64; let v = json!({"slug": k, "expiresAt": if n == 0 { 0 } else { util::now_ms() + n * 86_400_000 }, "mediaItemType": "book", "mediaItemId": m, "isDownloadable": u.on("dl")}); u.send("POST", "/api/share/mediaitem".into(), Some(v), After::Stay("Link created.".into())) }) }
            }
            "rss" => {
                b.title = "RSS feed".into(); let (k, i) = id.split_once('|').map(|x| (x.0.to_string(), x.1.to_string())).unwrap_or_default(); let f = &d["rssFeed"];
                if f.is_object() { let url = [t(&f["feedUrl"]), t(&f["meta"]["feedUrl"])].into_iter().find(|x| !x.is_empty()).map(|x| if x.starts_with('/') { format!("{}{x}", me.server) } else { x }).unwrap_or_default(); b.note(&url, "Paste it into any podcast app. Anyone with the address can listen."); b.button("Send the address", move |_| crate::share(&url)); let x = t(&f["id"]); b.risky("Close the feed", "Close this feed?", "Podcast apps using it stop getting updates.", move |u| u.send("POST", format!("/api/feeds/{x}/close"), None, After::Stay("Feed closed.".into()))) }
                else { b.body("Opens an address that podcast apps can subscribe to. Anyone with it can listen."); b.field("slug", "Address ending", "", i.clone()); b.toggle("private", "Ask podcast directories not to list it", "", true); b.field("owner", "Owner's name", "Optional", ""); b.field("email", "Owner's email", "Optional", ""); let sv = me.server.clone();
                    b.button("Open the feed", move |u| { let v = json!({"serverAddress": sv, "slug": slug(&u.f("slug")), "metadataDetails": {"preventIndexing": u.on("private"), "ownerName": u.f("owner"), "ownerEmail": u.f("email")}}); u.send("POST", format!("/api/feeds/{k}/{i}/open"), Some(v), After::Stay("Feed opened.".into())) }) }
            }
            "feeds" => { b.title = "Open RSS feeds".into(); if arr(&d["feeds"]).next().is_none() { b.body("None are open. You can open one from a book, series or collection.") } for f in arr(&d["feeds"]) { let i = t(&f["id"]); let n = t(&f["meta"]["title"]); b.risky(&format!("Close {n}"), format!("Close the feed for {n}?"), "Podcast apps using it stop getting updates.", move |u| u.send("POST", format!("/api/feeds/{i}/close"), None, After::Stay("Feed closed.".into()))) } }
            "bookmarks" => { b.title = "Bookmarks".into(); let v = self.core.bookmarks(&id); if v.is_empty() { b.body("None yet. Tap Bookmark in the player to add one.") } for x in v { b.nav(None, &x.title, util::clock(x.time), format!("bookmark:{id}|{}", x.time)); } }
            "bookmark" => { b.title = "Bookmark".into(); let (i, tm) = id.split_once('|').unwrap_or(("", "")); let Some(x) = self.core.bookmarks(i).into_iter().find(|x| x.time.to_string() == tm) else { return b.body("This bookmark is gone.") }; b.field("title", "Name", "", x.title.clone()); let (y, z, w) = (x.clone(), x.clone(), x.clone());
                b.button("Save", move |u| { let n = u.f("title"); if n.is_empty() { return u.oops("Give it a name.") } u.core.rename_bookmark(&y, &n); u.back(); u.toast("Saved.") }); b.plain(format!("Play from {}", util::clock(x.time)), move |u| u.play(&z.item, "", Some(z.time))); b.risky("Delete it", "Delete this bookmark?", "", move |u| { u.core.del_bookmark(&w); u.back(); u.toast("Deleted.") }) }
            "send" => {
                b.title = "Send to an e-reader".into(); b.body("The server emails the main ebook to the device."); let v: Vec<String> = arr(&d["devices"]).map(|x| t(&x["name"])).collect(); if v.is_empty() { b.ink("No devices are set up for you yet.") }
                for n in v { let (i, m) = (id.clone(), n.clone()); b.act(Some(b.ic.get_mail()), &n, "", move |u| u.send("POST", "/api/emails/send-ebook-to-device".into(), Some(json!({"libraryItemId": i, "deviceName": m})), After::Back(format!("Sent to {m}.")))); }
                if me.can_ereader { b.nav(Some(b.ic.get_plus()), "Set up your e-readers", "", "readers"); }
            }
            // ======== authors, series, lists ========
            "author" => {
                if d["id"].is_null() { b.title = id.clone(); return b.body("The server has no page for this author.") }
                let (i, n) = (t(&d["id"]), t(&d["name"])); b.title = "Author".into(); let c = arr(&d["libraryItems"]).count(); if d["imagePath"].is_string() { let l = b.line(Kind::Picture, &n, plural(c, "book"), "", None); l.on = true; if let Some(p) = &self.face && p.0 == i { l.icon = p.1.clone() } } else { b.head(&n) }
                if d["imagePath"].is_string() && self.face.as_ref().is_none_or(|x| x.0 != i) { let (a, up) = (i.clone(), t(&d["updatedAt"])); let k = i.clone(); job(&self.core, move |c| c.api().and_then(|x| x.bytes(&format!("/api/authors/{a}/image?width=400&ts={up}"), 8 << 20)).ok().and_then(|x| decode(&x, 400)), move |u, r| if let Some(p) = r { u.face = Some((k, Image::from_rgb8(p))); if u.pages.last().is_some_and(|p| p.path.starts_with("author:")) { u.render(false) } }) }
                let bio = util::plain(&t(&d["description"])); if !bio.is_empty() { b.ink(bio) }
                { let g = format!("author:{n}"); b.act(Some(b.ic.get_books()), "Books", plural(c, "book"), move |u| { u.back(); if u.stack.last() != Some(&Screen::Group) { u.act("group", &g) } }); }
                if me.can_update { b.head("Edit"); let (a, m) = (i.clone(), n.clone()); b.act(Some(b.ic.get_wand()), "Get photo and biography from Audible", "", move |u| { let r = region_of(&u.core.settings().provider); u.face = None; let (a, m) = (a.clone(), m.clone()); u.work(move |c| match c.api()?.post(&format!("/api/authors/{a}/match"), json!({"q": m, "region": r})) { Err(ApiErr::Http(404, _)) => Err(ApiErr::Bad(format!("Audible has nothing about {m}."))), x => x.map(|_| ()) }, After::Stay("Author updated.".into())) });
                    if me.can_upload { let a = i.clone(); b.field("url", "Photo address", "https://…", ""); b.plain("Use this photo", move |u| { let l = u.f("url"); if !l.starts_with("http") { return u.oops("Paste the address of a picture.") } u.face = None; u.send("POST", format!("/api/authors/{a}/image"), Some(json!({"url": l})), After::Stay("Photo changed.".into())) }); if d["imagePath"].is_string() { let a = i.clone(); b.risky("Remove the photo", "Remove the photo?", "", move |u| { u.face = None; u.send("DELETE", format!("/api/authors/{a}/image"), None, After::Stay("Photo removed.".into())) }) } }
                    b.field_note("name", "Name", "", "Using another author's name merges the two.", n.clone()); b.field("asin", "ASIN", "", t(&d["asin"])); b.area("bio", "Biography", util::plain(&t(&d["description"]))); let was = t(&d["description"]); let a = i.clone(); b.button("Save", move |u| { let mut v = json!({"name": u.f("name"), "asin": if u.f("asin").is_empty() { Value::Null } else { u.f("asin").into() }}); if let Some(x) = html(&u.f("bio"), &was) { v["description"] = x } u.send("PATCH", format!("/api/authors/{a}"), Some(v), After::Back("Author saved.".into())); u.refresh(false) }) }
                if me.can_delete { b.risky("Delete this author", format!("Delete {n}?"), "The books stay, but lose this author.", move |u| { u.send("DELETE", format!("/api/authors/{i}"), None, After::Back("Deleted.".into())); u.refresh(false) }) }
            }
            "series" => { let i = t(&d["id"]); b.title = t(&d["name"]); if i.is_empty() { return b.body("The server couldn't find this series.") } let hid = self.core.hidden_series().contains(&i); let a = i.clone();
                b.act(Some(b.ic.get_close()), if hid { "Show on the home screen again" } else { "Hide from the home screen" }, "Whether the next book is suggested", move |u| { let a = a.clone(); u.work(move |c| c.hide_series(&a, !hid), After::Stay(if hid { "Showing it again." } else { "Hidden." }.into())) });
                if me.admin { b.nav(Some(b.ic.get_rss()), "RSS feed", "For podcast apps", format!("rss:series|{i}")); }
                if me.can_update { b.head("Edit"); b.field("name", "Name", "", t(&d["name"])); b.area("about", "Description", util::plain(&t(&d["description"]))); b.button("Save", move |u| { let v = json!({"name": u.f("name"), "description": u.f("about")}); u.send("PATCH", format!("/api/series/{i}"), Some(v), After::Back("Series saved.".into())); u.refresh(false) }) } }
            "list" => {
                let g = self.groups.iter().find(|g| g.id == id).cloned().unwrap_or_default(); let k = if g.playlist { "playlists" } else { "collections" }; b.title = if g.playlist { "Playlist" } else { "Collection" }.into(); let edit = g.playlist || me.can_update;
                if edit { b.field("name", "Name", "", t(&d["name"])); b.area("about", "Description", t(&d["description"])); let v: Vec<_> = if g.playlist { arr(&d["items"]).map(|x| (format!("{}|{}", t(&x["libraryItemId"]), t(&x["episodeId"])), if x["episode"].is_object() { t(&x["episode"]["title"]) } else { t(&x["libraryItem"]["media"]["metadata"]["title"]) }, String::new())).collect() } else { arr(&d["books"]).map(|x| (t(&x["id"]), t(&x["media"]["metadata"]["title"]), t(&x["media"]["metadata"]["authorName"]))).collect() }; if v.len() > 1 { b.head("Order"); b.order("order", &v) }
                    let (i, pl, n) = (id.clone(), g.playlist, v.len()); b.button("Save", move |u| { if u.f("name").is_empty() { return u.oops("Give the list a name.") } let mut v = json!({"name": u.f("name"), "description": u.f("about")}); if n > 1 { let o = u.list("order"); if pl { v["items"] = o.iter().filter_map(|x| x.split_once('|')).map(|(a, e)| json!({"libraryItemId": a, "episodeId": if e.is_empty() { Value::Null } else { e.into() }})).collect() } else { v["books"] = o.into() } } u.send("PATCH", format!("/api/{k}/{i}"), Some(v), After::Back("List saved.".into())); u.lists() }) }
                if !g.playlist { let i = id.clone(); b.act(Some(b.ic.get_plus()), "Copy to a playlist of your own", "", move |u| { u.send("POST", format!("/api/playlists/collection/{i}"), None, After::Stay("Playlist created.".into())); u.lists() }); if me.admin { b.nav(Some(b.ic.get_rss()), "RSS feed", "For podcast apps", format!("rss:collection|{id}")); } }
                if g.playlist || me.can_delete { let n = t(&d["name"]); b.risky("Delete this list", format!("Delete {n}?"), "The books themselves stay in your library.", |u| { u.back(); u.act("delete-group", "") }) }
            }
            // ======== you ========
            "me" => { b.title = "Your account".into(); b.body(format!("{} on {}", me.username, me.server.split("://").last().unwrap_or(""))); b.nav(Some(b.ic.get_key()), "Change password", "", "password"); b.nav(Some(b.ic.get_user()), "Signed-in devices", "", "devices"); if me.can_ereader { b.nav(Some(b.ic.get_mail()), "Your e-readers", "Send ebooks by email", "readers"); } b.nav(Some(b.ic.get_stats()), "Year in review", "", "year"); let h = self.core.hidden_series(); if !h.is_empty() { b.act(Some(b.ic.get_undo()), "Show hidden series again", plural(h.len(), "series").replace("seriess", "series"), move |u| { let h = h.clone(); u.work(move |c| { for x in &h { c.hide_series(x, false)? } Ok(()) }, After::Stay("Showing them again.".into())) }); } }
            "password" => { b.title = "Change password".into(); b.secret("old", "Current password", ""); b.secret("new", "New password", ""); b.secret("again", "New password again", ""); b.button("Change password", |u| { if u.f("new") != u.f("again") { return u.oops("The new passwords don't match.") } if u.f("new").is_empty() { return u.oops("Enter a new password.") } let (o, n) = (t(&u.val("old")), t(&u.val("new"))); u.work(move |c| c.api()?.change_password(&o, &n), After::Back("Password changed.".into())) }) }
            "devices" => { b.title = "Signed-in devices".into(); b.body("Signing a device out makes it ask for your password again."); for x in arr(&d["sessions"]) { let n = agent_name(x); let now = yes(&x["current"]); let i = t(&x["id"]); b.act(Some(b.ic.get_user()), if now { util::dev(&format!("{n} (this phone)")) } else { n }, format!("{}, {}", t(&x["ipAddress"]), date(&x["updatedAt"])), move |u| if !now { let i = i.clone(); u.ask_then("Sign this device out?", "", "Sign it out", true, Rc::new(move |u, _| u.send("DELETE", format!("/api/me/sessions/{i}"), None, After::Stay("Signed out.".into())))) }); } if d["numPages"].as_i64().unwrap_or(1) > 1 { b.body(format!("Showing the latest {} of {}.", arr(&d["sessions"]).count(), t(&d["total"]))) } }
            "readers" => { b.title = "Your e-readers".into(); b.body("Kindle and other readers that take books by email. For a Kindle, first allow the server's sending address in your Amazon account."); let v = d["mine"].clone(); for (n, x) in arr(&v).enumerate() { let v = v.clone(); let nm = t(&x["name"]); b.risky(&format!("Remove {nm} ({})", t(&x["email"])), format!("Remove {nm}?"), "", move |u| { let mut l: Vec<Value> = arr(&v).cloned().collect(); l.remove(n); u.send("POST", "/api/me/ereader-devices".into(), Some(json!({"ereaderDevices": l})), After::Stay("Removed.".into())) }) } b.head("Add one"); b.field("name", "Name", "Such as My Kindle", ""); b.field("email", "Its email address", "name@kindle.com", ""); let uid = me.user_id.clone();
                b.button("Add", move |u| { if u.f("name").is_empty() || !u.f("email").contains('@') { return u.oops("Enter a name and an email address.") } let mut l: Vec<Value> = arr(&v).cloned().collect(); l.push(json!({"name": u.f("name"), "email": u.f("email"), "availabilityOption": "specificUsers", "users": [uid]})); u.set("name", "".into()); u.set("email", "".into()); u.send("POST", "/api/me/ereader-devices".into(), Some(json!({"ereaderDevices": l})), After::Stay("Added.".into())) }) }
            "year" => {
                let y0 = util::civil(util::now_ms()).0; let y = if id.is_empty() { y0 } else { id.parse().unwrap_or(y0) }; b.title = format!("{y} in review"); let hr = |v: &Value| util::human(v.as_f64().unwrap_or(0.));
                if d["totalListeningTime"].as_f64().unwrap_or(0.) < 1. { b.ink("No listening recorded this year.") } else {
                    let big = |b: &mut B, a: String, x: &str| { let l = b.line(Kind::Picture, a, x, "", None); l.kind = Kind::Note; }; big(b, hr(&d["totalListeningTime"]), "of listening"); big(b, plural(d["numBooksFinished"].as_u64().unwrap_or(0) as usize, "book"), "finished"); big(b, t(&d["numBooksListened"]), "books listened to");
                    if d["mostListenedNarrator"].is_object() { big(b, t(&d["mostListenedNarrator"]["name"]), &format!("was your narrator of the year, with {}", hr(&d["mostListenedNarrator"]["time"]))) } if let Some(m) = d["mostListenedMonth"]["month"].as_u64() { big(b, ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][m as usize % 12].into(), &format!("was your busiest month, with {}", hr(&d["mostListenedMonth"]["time"]))) } if d["longestAudiobookFinished"].is_object() { big(b, t(&d["longestAudiobookFinished"]["title"]), &format!("was the longest you finished, at {}", hr(&d["longestAudiobookFinished"]["duration"]))) }
                    for (h, k, n) in [("Your authors", "topAuthors", "name"), ("Your genres", "topGenres", "genre")] { if arr(&d[k]).next().is_some() { b.head(h); for x in arr(&d[k]) { b.line(Kind::Action, t(&x[n]), "", hr(&x["time"]), None); } } }
                }
                b.head("Other years"); for z in (y0 - 4..=y0).rev().filter(|z| *z != y) { b.nav(None, z.to_string(), "", format!("year:{z}")); }
            }
            k if k.starts_with("pod") || matches!(k, "recent" | "find-podcast" | "feed" | "opml" | "queue" | "feed-eps" | "episode" | "ep-edit") => self.pods(b, k, &id),
            _ => self.admin(b, kind, &id),
        }
    }

    fn bulk(&mut self, b: &mut B) {
        let ids = self.picked.clone(); let n = ids.len(); let me = b.acc.clone(); let lib = self.lib(); let word = if lib.podcast { "podcast" } else { "book" }; b.title = plural(n, word);
        let done = |u: &mut Ui, m: &str| { u.picked.clear(); u.app().set_choosing(false); u.toast(m); u.refresh(false) };
        let run = move |u: &mut Ui, m: &'static str, p: String, v: Value, say: String| { u.app().set_page_loading(true); job(&u.core, move |c| c.api()?.call(m, &p, Some(&v)), move |u, r| { u.app().set_page_loading(false); match r { Ok(_) => { u.back(); done(u, &say) } Err(e) => u.oops(e) } }) };
        if !lib.podcast {
            for (f, x) in [(true, "Mark as finished"), (false, "Mark as not finished")] { let i = ids.clone(); b.act(Some(b.ic.get_flag()), x, "", move |u| { let v: Vec<Value> = i.iter().map(|x| json!({"libraryItemId": x, "isFinished": f})).collect(); run(u, "PATCH", "/api/me/progress/batch/update".into(), v.into(), "Done.".into()) }); }
            let i = ids.clone(); b.act(Some(b.ic.get_plus()), "Add to a list", "", move |u| { let i = i.clone(); let ups = u.core.account().is_some_and(|a| a.can_update); let mut rows: Vec<Row> = u.groups.iter().filter(|g| g.playlist || ups).map(|g| row(&g.id, &g.name, if g.playlist { "Playlist" } else { "Collection" }, "", false)).collect(); rows.push(row("new", "New playlist", "", "", false)); let k = u.lib().id; u.choose("Add to", rows, Rc::new(move |u, id| { let it: Vec<Value> = i.iter().map(|x| json!({"libraryItemId": x})).collect(); let (p, v) = match u.groups.iter().find(|g| g.id == id) { Some(g) if g.playlist => (format!("/api/playlists/{id}/batch/add"), json!({"items": it})), Some(_) => (format!("/api/collections/{id}/batch/add"), json!({"books": i})), None => ("/api/playlists".into(), json!({"libraryId": k, "name": "New playlist", "items": it})) }; run(u, "POST", p, v, "Added.".into()) })) });
            if me.can_download { let i = ids.clone(); b.act(Some(b.ic.get_download()), util::dev("Download to this phone").as_str(), "", move |u| { let i = i.clone(); job(&u.core, move |c| for x in i { if let Ok(it) = c.item(&x) { c.download(&it, "") } }, |_, _| ()); u.back(); done(u, "Downloading.") }); }
        }
        if me.admin {
            if !lib.podcast { let i = ids.clone(); b.act(Some(b.ic.get_wand()), "Match them", format!("Fills in missing details from {}", provider_name(&self.core.settings().provider)), move |u| { let p = u.core.settings().provider; run(u, "POST", "/api/items/batch/quickmatch".into(), json!({"libraryItemIds": i, "options": {"provider": p, "overrideDetails": false, "overrideCover": false}}), "The server is matching them.".into()) }); let i = ids.clone(); b.act(Some(b.ic.get_tag()), "Write tags into the audio files", "Keeps a backup of the originals", move |u| run(u, "POST", "/api/tools/batch/embed-metadata?forceEmbedChapters=1&backup=1".into(), json!({"libraryItemIds": i}), "The server is writing the tags.".into())); }
            let i = ids.clone(); b.act(Some(b.ic.get_sync()), "Rescan their files", "", move |u| run(u, "POST", "/api/items/batch/scan".into(), json!({"libraryItemIds": i}), "Rescanning.".into()));
        }
        if me.can_update {
            b.head("Edit together"); b.body("Only what you fill in changes."); if !lib.podcast { b.field("author", "Authors", "Separated by commas", ""); b.field("series", "Series", "Such as Discworld #3", ""); b.field("narrator", "Narrators", "Separated by commas", ""); b.field("publisher", "Publisher", "", ""); b.field("year", "Year", "", ""); } b.field("language", "Language", "", ""); b.field("tags", "Tags", "Separated by commas", ""); b.field("genres", "Genres", "Separated by commas", ""); b.choice("mode", "Tags and genres", "", opts(&[("add", "Add to what's there"), ("set", "Replace what's there")]), "add"); b.choice("explicit", "Explicit", "", opts(&[("", "Leave as it is"), ("yes", "Yes"), ("no", "No")]), "");
            let i = ids.clone(); b.button(format!("Change {}", plural(n, word)), move |u| {
                let mut m = json!({}); for (k, f) in [("publisher", "publisher"), ("publishedYear", "year"), ("language", "language")] { let v = u.f(f); if !v.is_empty() { m[k] = v.into() } } let l = |x: &str| model::split(x);
                if !u.f("author").is_empty() { m["authors"] = l(&u.f("author")).iter().map(|x| json!({"name": x})).collect() } if !u.f("narrator").is_empty() { m["narrators"] = l(&u.f("narrator")).into() } if !u.f("series").is_empty() { m["series"] = model::parse_series(&u.f("series")).iter().map(|x| json!({"name": x.0, "sequence": x.1})).collect() } if !u.f("explicit").is_empty() { m["explicit"] = (u.f("explicit") == "yes").into() }
                let (tg, gn, add) = (l(&u.f("tags")), l(&u.f("genres")), u.f("mode") == "add"); let mut v = vec![];
                for x in &i { let o = u.core.lite(x).unwrap_or_default(); let mix = |old: &[String], new: &[String]| { let mut r: Vec<String> = if add { old.to_vec() } else { vec![] }; for n in new { if !r.contains(n) { r.push(n.clone()) } } r }; let mut m = m.clone(); if !gn.is_empty() { m["genres"] = mix(&o.genres, &gn).into() } let mut p = json!({"metadata": m}); if !tg.is_empty() { p["tags"] = mix(&o.tags, &tg).into() } v.push(json!({"id": x, "mediaPayload": p})) }
                if v.iter().all(|x| x["mediaPayload"]["metadata"].as_object().is_some_and(|m| m.is_empty()) && x["mediaPayload"]["tags"].is_null()) { return u.oops("Fill in something to change first.") }
                run(u, "POST", "/api/items/batch/update".into(), v.into(), "Changed.".into()) });
        }
        if me.can_delete { b.head("Delete"); let (i, j) = (ids.clone(), ids); b.risky("Remove from the library", format!("Remove {}?", plural(n, word)), "Everyone's progress in them is lost. The files stay on the server.", move |u| run(u, "POST", "/api/items/batch/delete".into(), json!({"libraryItemIds": i}), "Removed.".into())); b.risky("Delete the files too", format!("Delete {} and all their files?", plural(n, word)), "The files are deleted from the server's disk. This can't be undone.", move |u| run(u, "POST", "/api/items/batch/delete?hard=1".into(), json!({"libraryItemIds": j}), "Deleted.".into())) }
    }

    // ---- podcasts --------------------------------------------------------------------------
    fn pods(&mut self, b: &mut B, kind: &str, id: &str) {
        let d = b.d; let id = id.to_string(); let lib = self.lib(); let me = b.acc.clone();
        match kind {
            "recent" => { b.title = "New episodes".into(); if arr(&d["episodes"]).next().is_none() { b.body("Nothing yet.") } for e in arr(&d["episodes"]) { let (i, x) = (t(&e["libraryItemId"]), t(&e["id"])); let p = self.core.progress(&i, &x); let st = match &p { Some(p) if p.finished => "Finished".into(), Some(p) if p.time > 1. => format!("{} left", util::human(p.duration - p.time)), _ => util::human(e["duration"].as_f64().or(e["audioFile"]["duration"].as_f64()).unwrap_or(0.)) }; let pn = self.core.lite(&i).map(|l| l.title).unwrap_or(t(&e["podcast"]["metadata"]["title"])); let when = date(&e["publishedAt"]); b.nav(None, t(&e["title"]), [pn, when, st].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", "), format!("episode:{i}|{x}")); } }
            "find-podcast" => {
                b.title = "Add a podcast".into(); b.field("q", "Name or feed address", "Such as History Hour", "");
                b.button("Search", |u| { let q = u.f("q"); if q.is_empty() { return } if q.starts_with("http") { return u.open_page(&format!("feed:{q}")) } u.app().set_page_loading(true); job(&u.core, move |c| c.api()?.get(&format!("/api/search/podcast?term={}", esc(&q))), |u, r| { u.app().set_page_loading(false); match r { Ok(v) => u.set("found", v), Err(e) => u.oops(e) } }) });
                if let Some(f) = b.form.get("found").cloned() { if arr(&f).next().is_none() { b.ink("No podcasts found.") } for x in arr(&f) { b.nav(Some(b.ic.get_mic()), t(&x["title"]), format!("{}, {} episodes", t(&x["artistName"]), t(&x["trackCount"])), format!("feed:{}", t(&x["feedUrl"]))); } }
            }
            "feed" => {
                let (p, m) = (&d["podcast"], &d["podcast"]["metadata"]); b.title = t(&m["title"]); b.body(format!("{}, {}", t(&m["author"]), plural(arr(&p["episodes"]).count(), "episode"))); let ab = [t(&m["descriptionPlain"]), util::plain(&t(&m["description"]))].into_iter().find(|x| !x.is_empty()).unwrap_or_default(); if !ab.is_empty() { b.ink(ab.chars().take(600).collect::<String>()) }
                let fo: Vec<(String, String)> = arr(&d["folders"]).map(|x| (t(&x["id"]), t(&x["fullPath"]))).collect(); if fo.is_empty() { return b.warn("Switch to a podcast library first.") } if fo.len() > 1 { b.choice("folder", "Save in", "", fo.clone(), fo[0].0.clone()); } else { b.seed("folder", fo[0].0.clone().into()); }
                b.toggle("auto", "Download new episodes automatically", "The server checks on a schedule", false); let (m, l, u0) = (m.clone(), lib.id.clone(), id.clone());
                b.button("Add to the library", move |u| { let f = u.f("folder"); let dir = fo.iter().find(|x| x.0 == f).map(|x| x.1.clone()).unwrap_or_default(); let name = t(&m["title"]).replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "").trim().trim_end_matches('.').to_string(); let mut md = m.clone(); md["feedUrl"] = u0.clone().into(); if md["imageUrl"].is_null() { md["imageUrl"] = m["image"].clone() } md["genres"] = m["categories"].as_array().cloned().unwrap_or_default().into(); let au = u.on("auto"); let v = json!({"libraryId": l, "folderId": f, "path": format!("{}/{name}", dir.trim_end_matches('/')), "media": {"metadata": md, "autoDownloadEpisodes": au}}); let l2 = l.clone();
                    u.app().set_page_loading(true); job(&u.core, move |c| { let r = c.api()?.post("/api/podcasts", v)?; let _ = c.refresh_library(&l2); Ok::<_, ApiErr>(t(&r["id"])) }, |u, r| { u.app().set_page_loading(false); match r { Ok(i) => { u.back(); u.back(); u.toast("Added. Choose the episodes you want."); u.open_item(&i); u.open_page(&format!("feed-eps:{i}")) } Err(e) => u.oops(e) } }) });
                b.head("Latest episodes"); for e in arr(&p["episodes"]).take(8) { b.line(Kind::Action, t(&e["title"]), date(&e["publishedAt"]), "", None); }
            }
            "opml" => {
                b.title = "Import subscriptions".into(); b.body("Export an OPML file from your other podcast app, then open it here."); b.plain("Choose the OPML file", |u| u.pick("*/*", false, |u, v| if let Some(x) = v.first().and_then(|f| std::fs::read_to_string(f).ok()) { u.opml(x) } else { u.oops("That file couldn't be read.") })); b.area("text", "Or paste its contents", ""); b.plain("Read the pasted text", |u| { let x = u.f("text"); if !x.is_empty() { u.opml(x) } });
                if let Some(f) = b.form.get("feeds").cloned() { let v: Vec<_> = arr(&f).map(|x| (t(&x["feedUrl"]), t(&x["title"]), String::new())).collect(); if v.is_empty() { return b.ink("There are no podcasts in it.") } b.head(plural(v.len(), "podcast")); let all = v.iter().map(|x| Value::from(x.0.clone())).collect(); b.ticks("on", v, all); b.toggle("auto", "Download new episodes automatically", "", false); let fo = t(&d["folders"][0]["id"]); let l = lib.id.clone(); b.button("Subscribe to these", move |u| { let v = json!({"feeds": u.list("on"), "libraryId": l, "folderId": fo, "autoDownloadEpisodes": u.on("auto")}); u.send("POST", "/api/podcasts/opml/create".into(), Some(v), After::Back("The server is adding them.".into())) }) }
            }
            "queue" => { b.title = "Server downloads".into(); let cur = &d["currentDownload"]; let q: Vec<&Value> = arr(&d["queue"]).collect(); if cur.is_null() && q.is_empty() { b.body("Nothing is downloading.") } if !cur.is_null() { b.head("Now"); b.ink(format!("{}, {}", t(&cur["episodeDisplayTitle"]), t(&cur["podcastTitle"]))) } if !q.is_empty() { b.head("Waiting"); let mut pods: Vec<(String, String)> = vec![]; for x in q { b.ink(format!("{}, {}", t(&x["episodeDisplayTitle"]), t(&x["podcastTitle"]))); let k = (t(&x["libraryItemId"]), t(&x["podcastTitle"])); if !pods.contains(&k) { pods.push(k) } } for (i, n) in pods { b.plain(format!("Clear the queue for {n}"), move |u| u.send("GET", format!("/api/podcasts/{i}/clear-queue"), None, After::Stay("Queue cleared.".into()))) } } }
            "feed-eps" => {
                b.title = "Get episodes".into(); let have: HashSet<String> = arr(&d["have"]).map(t).collect(); let (i, j) = (id.clone(), id.clone()); b.nav(Some(b.ic.get_download()), "Server downloads", "", format!("queue:{}", lib.id)); b.act(Some(b.ic.get_sync()), "Check for new episodes", "Downloads any published since the last check", move |u| { let i = i.clone(); u.app().set_page_loading(true); job(&u.core, move |c| c.api()?.get(&format!("/api/podcasts/{i}/checknew?limit=10")), |u, r| { u.app().set_page_loading(false); match r { Ok(v) => { let n = arr(&v["episodes"]).count(); u.toast(if n == 0 { "No new episodes.".into() } else { format!("The server is downloading {}.", plural(n, "new episode")) }) } Err(e) => u.oops(e) } }) });
                b.field("q", "Find an episode", "", ""); b.plain("Find", |u| u.render(true)); let q = t(b.form.get("q").unwrap_or(&Value::Null)).to_lowercase(); let eps: Vec<Value> = arr(&d["episodes"]).cloned().collect(); let key = |e: &Value| t(&e["enclosure"]["url"]); let is = |e: &Value| have.contains(&key(e)) || (!t(&e["guid"]).is_empty() && have.contains(&t(&e["guid"]))); let show: Vec<&Value> = eps.iter().filter(|e| q.is_empty() || t(&e["title"]).to_lowercase().contains(&q)).collect(); let total = show.len();
                let on = arr(b.form.get("on").unwrap_or(&Value::Null)).count(); if on > 0 { let e2 = eps.clone(); b.button(format!("Download {}", plural(on, "episode")), move |u| { let on = u.list("on"); let v: Vec<Value> = e2.iter().filter(|e| on.contains(&t(&e["enclosure"]["url"]))).cloned().collect(); u.set("on", json!([])); u.send("POST", format!("/api/podcasts/{j}/download-episodes"), Some(v.into()), After::Stay("The server is downloading them.".into())) }) }
                b.head(plural(total, "episode")); let v: Vec<_> = show.iter().take(120).map(|e| (key(e), if is(e) { format!("{} (on the server)", t(&e["title"])) } else { t(&e["title"]) }, date(&e["publishedAt"]))).collect(); b.ticks("on", v, json!([])); if total > 120 { b.body("Only the latest 120 are shown. Search for older ones.") }
            }
            "podcast" => {
                let m = &d["media"]["metadata"]; b.title = t(&m["title"]); let i = id.clone(); if me.admin { b.nav(Some(b.ic.get_plus()), "Get episodes", "Choose from the feed", format!("feed-eps:{i}")); }
                if me.can_update { b.head("Automatic downloads"); if b.toggle("auto", "Download new episodes", "", yes(&d["media"]["autoDownloadEpisodes"])) { b.times("cron", "Check", "", &t(&d["media"]["autoDownloadSchedule"])) } b.field_note("keep", "Episodes to keep", "", "0 keeps them all. Otherwise the server deletes the oldest.", t(&d["media"]["maxEpisodesToKeep"])); b.field_note("most", "Most to download at once", "", "0 means no limit.", t(&d["media"]["maxNewEpisodesToDownload"]));
                    b.head("Details"); b.field("title", "Title", "", t(&m["title"])); b.field("author", "Author", "", t(&m["author"])); b.field("feed", "Feed address", "https://…", t(&m["feedUrl"])); b.field("genres", "Genres", "Separated by commas", arr(&m["genres"]).map(t).collect::<Vec<_>>().join(", ")); b.field("tags", "Tags", "Separated by commas", arr(&d["media"]["tags"]).map(t).collect::<Vec<_>>().join(", ")); b.field("lang", "Language", "", t(&m["language"])); b.choice("type", "Order", "", opts(&[("episodic", "Newest first"), ("serial", "In sequence")]), if m["type"] == "serial" { "serial" } else { "episodic" }); b.toggle("explicit", "Explicit", "", yes(&m["explicit"])); b.area("about", "Description", util::plain(&t(&m["description"]))); let was = t(&m["description"]); let i = i.clone();
                    b.button("Save", move |u| { let cron = u.time("cron"); let mut v = json!({"autoDownloadEpisodes": u.on("auto"), "maxEpisodesToKeep": u.n("keep") as i64, "maxNewEpisodesToDownload": u.n("most") as i64, "tags": model::split(&u.f("tags")), "metadata": {"title": u.f("title"), "author": u.f("author"), "feedUrl": u.f("feed"), "genres": model::split(&u.f("genres")), "language": u.f("lang"), "type": u.f("type"), "explicit": u.on("explicit")}}); if let Some(x) = html(&u.f("about"), &was) { v["metadata"]["description"] = x } if !cron.is_empty() { v["autoDownloadSchedule"] = cron.into() } u.send("PATCH", format!("/api/items/{i}/media"), Some(v), After::Back("Podcast saved.".into())) }) }
                if me.admin { let i = id.clone(); b.head("Episodes"); b.act(Some(b.ic.get_wand()), "Match episodes to the feed", "Fills in titles, notes and dates", move |u| u.send("POST", format!("/api/podcasts/{i}/match-episodes?override=1"), None, After::Stay("Episodes matched.".into()))); }
            }
            "episode" => {
                let (i, x) = id.split_once('|').map(|x| (x.0.to_string(), x.1.to_string())).unwrap_or_default(); let Some(e) = arr(&d["media"]["episodes"]).find(|e| e["id"] == x.as_str()) else { b.title = "Episode".into(); return b.body("This episode is gone.") }; b.title = "Episode".into(); b.head(t(&e["title"])); b.body([t(&d["media"]["metadata"]["title"]), date(&e["publishedAt"]), util::human(e["audioFile"]["duration"].as_f64().unwrap_or(0.))].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")); let p = self.core.progress(&i, &x); let done = p.as_ref().is_some_and(|p| p.finished); let going = p.as_ref().is_some_and(|p| !p.finished && p.time > 1.);
                { let (i, x) = (i.clone(), x.clone()); b.button(if going { format!("Play from {}", util::clock(p.as_ref().unwrap().time)) } else { "Play".into() }, move |u| u.play(&i, &x, None)); } { let (i, x) = (i.clone(), x.clone()); b.act(Some(b.ic.get_flag()), if done { "Mark as not finished" } else { "Mark as finished" }, "", move |u| { u.core.set_finished(&i, &x, !done); u.render(false); u.toast("Done.") }); } if going { let (i, x) = (i.clone(), x.clone()); b.act(Some(b.ic.get_close()), "Remove from Carry on", "Your place is kept", move |u| { u.core.hide(&i, &x); u.toast("Removed from Carry on.") }); }
                let ab = util::plain(&t(&e["description"])); if !ab.is_empty() { b.ink(ab) } if me.can_update { b.nav(Some(b.ic.get_edit()), "Edit details", "", format!("ep-edit:{i}|{x}")); }
                if me.can_delete { let (a, c) = (format!("/api/podcasts/{i}/episode/{x}"), format!("/api/podcasts/{i}/episode/{x}?hard=1")); b.risky("Remove from the library", "Remove this episode?", "The file stays on the server.", move |u| u.send("DELETE", a.clone(), None, After::Back("Removed.".into()))); b.risky("Delete the file too", "Delete this episode and its file?", "It's deleted from the server's disk. You can download it again while it's still in the feed.", move |u| u.send("DELETE", c.clone(), None, After::Back("Deleted.".into()))) }
            }
            _ => { // ep-edit
                let (i, x) = id.split_once('|').map(|x| (x.0.to_string(), x.1.to_string())).unwrap_or_default(); let null = Value::Null; let e = arr(&d["media"]["episodes"]).find(|e| e["id"] == x.as_str()).unwrap_or(&null); b.title = "Edit episode".into(); b.field("title", "Title", "", t(&e["title"])); b.field("subtitle", "Subtitle", "", t(&e["subtitle"])); b.field("season", "Season", "", t(&e["season"])); b.field("episode", "Number", "", t(&e["episode"])); b.choice("type", "Kind", "", opts(&[("full", "Full episode"), ("trailer", "Trailer"), ("bonus", "Bonus")]), { let k = t(&e["episodeType"]); if k.is_empty() { "full".into() } else { k } }); b.area("about", "Notes", util::plain(&t(&e["description"]))); let was = t(&e["description"]);
                let p = format!("/api/podcasts/{i}/episode/{x}"); let q = p.clone(); b.button("Save", move |u| { let mut v = json!({"title": u.f("title"), "subtitle": u.f("subtitle"), "season": u.f("season"), "episode": u.f("episode"), "episodeType": u.f("type")}); if let Some(x) = html(&u.f("about"), &was) { v["description"] = x } u.send("PATCH", q.clone(), Some(v), After::Back("Episode saved.".into())) });
                if me.admin { let i2 = i.clone(); b.plain("Find it in the feed", move |u| { let (i, q) = (i2.clone(), u.f("title")); u.app().set_page_loading(true); job(&u.core, move |c| c.api()?.get(&format!("/api/podcasts/{i}/search-episode?title={}", esc(&q))), |u, r| { u.app().set_page_loading(false); match r { Ok(v) => u.set("hits", v["episodes"].clone()), Err(e) => u.oops(e) } }) }); if let Some(h) = b.form.get("hits").cloned() { if arr(&h).next().is_none() { b.ink("Nothing in the feed has that title.") } for y in arr(&h) { let y = if y["episode"].is_object() { y["episode"].clone() } else { y.clone() }; let p = p.clone(); b.act(Some(b.ic.get_wand()), t(&y["title"]), format!("{}. Tap to use its details.", date(&y["publishedAt"])), move |u| { let mut v = json!({}); for k in ["title", "subtitle", "description", "pubDate", "season", "episode", "episodeType", "enclosure", "publishedAt"] { if !y[k].is_null() { v[k] = y[k].clone() } } u.send("PATCH", p.clone(), Some(v), After::Back("Episode saved.".into())) }); } } }
            }
        }
    }
    fn opml(&mut self, x: String) { self.app().set_page_loading(true); job(&self.core, move |c| c.api()?.post("/api/podcasts/opml/parse", json!({"opmlText": x})), |u, r| { u.app().set_page_loading(false); match r { Ok(v) => { if let Some(p) = u.pages.last_mut() { p.form.remove("on"); } u.set("feeds", if v["feeds"].is_array() { v["feeds"].clone() } else { json!([]) }) } Err(e) => u.oops(e) } }) }
    pub fn lists(&mut self) { job(&self.core, |c| { std::thread::sleep(Duration::from_millis(500)); c.groups() }, |u, r| if let Ok(g) = r { u.groups = g; if let Some(sc) = u.stack.last().copied() && matches!(sc, Screen::Group | Screen::Library) { u.fill(sc) } }) }
}
fn agent_name(x: &Value) -> String { if t(&x["userAgent"]).contains("RustyAudiobooks") || t(&x["userAgent"]).contains("Foredge") { return "RustyAudiobooks".into() } let i = &x["deviceInfo"]; let a = [t(&i["clientName"]), t(&i["deviceName"]), t(&i["browserName"])].into_iter().find(|x| !x.is_empty()); a.unwrap_or_else(|| { let u = t(&x["userAgent"]); let o = [("RustyAudiobooks", "RustyAudiobooks"), ("Firefox", "Firefox"), ("Edg/", "Edge"), ("Chrome", "Chrome"), ("Safari", "Safari"), ("okhttp", "Android app"), ("Dalvik", "Android app")]; o.iter().find(|k| u.contains(k.0)).map_or(u.split('/').next().unwrap_or("Unknown device").to_string(), |k| k.1.into()) }) }

/// Fetches what a page needs. Runs off the UI thread.
fn load(path: &str, c: &Arc<Core>) -> Res<Value> {
    let a = c.api()?; let (k, id) = path.split_once(':').unwrap_or((path, "")); let lib = c.library().unwrap_or_default(); let first = |x: &str| x.split('|').next().unwrap_or("").to_string();
    let find_lib = |v: &Value, id: &str| arr(&v["libraries"]).find(|l| l["id"] == id).cloned().unwrap_or_default();
    Ok(match k {
        "lib-stats" => a.get(&format!("/api/libraries/{id}/stats"))?, "tags" => a.get("/api/tags")?, "genres" => a.get("/api/genres")?, "narrators" => a.get(&format!("/api/libraries/{}/narrators", lib.id))?,
        "upload" | "opml" => find_lib(&a.get("/api/libraries")?, &lib.id),
        "item" | "share" | "files" | "tracks" | "podcast" | "file" | "episode" | "ep-edit" => { let i = first(id); a.get(&format!("/api/items/{i}?expanded=1&include=rssfeed,share"))? }
        "m4b" => { c.refresh_tasks()?; json!(c.tasks().iter().map(|t| json!([t.id, t.progress, t.done, t.failed])).collect::<Vec<_>>()) }
        "rss" => { let (k, i) = id.split_once('|').unwrap_or(("", "")); let v = match k { "item" => a.get(&format!("/api/items/{i}?expanded=1&include=rssfeed"))?, "series" => a.get(&format!("/api/series/{i}?include=rssfeed"))?, _ => a.get(&format!("/api/collections/{i}?include=rssfeed"))? }; json!({"rssFeed": v["rssFeed"]}) }
        "feeds" => a.get("/api/feeds")?, "send" => json!({"devices": a.post("/api/authorize", json!({}))?["ereaderDevices"]}),
        "readers" => { let me = a.acc().user_id; let v = a.post("/api/authorize", json!({}))?; json!({"mine": arr(&v["ereaderDevices"]).filter(|d| d["availabilityOption"] == "specificUsers" && d["users"].as_array().is_some_and(|u| u.len() == 1 && u[0] == me.as_str())).cloned().collect::<Vec<_>>()}) }
        "author" => { let v = a.get(&format!("/api/libraries/{}/authors", lib.id))?; match arr(&v["authors"]).find(|x| x["name"] == id) { Some(x) => { let mut v = a.get(&format!("/api/authors/{}?include=items", t(&x["id"])))?; if let Some(l) = v["libraryItems"].as_array_mut() { for i in l { *i = json!({"id": i["id"]}) } } v } None => json!({}) } }
        "series" => { let v = a.get(&format!("/api/libraries/{}/series?limit=100000&minified=1", lib.id))?; let i = arr(&v["results"]).find(|x| x["name"] == id).map(|x| t(&x["id"])).unwrap_or_default(); if i.is_empty() { json!({}) } else { a.get(&format!("/api/series/{i}"))? } }
        "list" => match a.get(&format!("/api/collections/{id}")) { Err(ApiErr::Http(..)) => a.get(&format!("/api/playlists/{id}"))?, x => x? },
        "devices" => a.get("/api/me/sessions?itemsPerPage=50")?, "year" => a.get(&format!("/api/me/stats/year/{}", if id.is_empty() { util::civil(util::now_ms()).0.to_string() } else { id.into() }))?,
        "recent" => a.get(&format!("/api/libraries/{}/recent-episodes?limit=60&page=0", lib.id))?, "queue" => a.get(&format!("/api/libraries/{id}/episode-downloads"))?,
        "feed" => { let mut v = a.post("/api/podcasts/feed", json!({"rssFeed": id}))?; v["folders"] = if lib.podcast { find_lib(&a.get("/api/libraries")?, &lib.id)["folders"].clone() } else { json!([]) }; v }
        "feed-eps" => { let it = a.get(&format!("/api/items/{id}?expanded=1"))?; let f = t(&it["media"]["metadata"]["feedUrl"]); if f.is_empty() { return Err(ApiErr::Bad("This podcast has no feed address. Add one in its settings.".into())) } let v = a.post("/api/podcasts/feed", json!({"rssFeed": f}))?; let have: Vec<Value> = arr(&it["media"]["episodes"]).flat_map(|e| [e["guid"].clone(), e["enclosure"]["url"].clone()]).filter(|x| x.is_string()).collect(); json!({"episodes": v["podcast"]["episodes"], "have": have}) }
        _ => admin::load(k, id, &a, c)?,
    })
}
#[path = "admin.rs"]
mod admin;
