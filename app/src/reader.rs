//! The ebook reader: text in short scrolling stretches, or whole pages for PDFs and comics.
use super::*;
use rustyaudiobooks_core::ebook::{self, Block, Ebook};
use rustyaudiobooks_core::model::EbookFile;
use slint::{Rgba8Pixel, StyledText};

type Book0 = Arc<Mutex<Ebook>>;
pub struct Rd { item: String, main: bool, book: Book0, toc: Vec<ebook::Entry>, count: usize, paged: bool, section: usize, blocks: Vec<Block>, from: usize, to: usize, ys: HashMap<usize, f32>, goal: Option<usize>, seen: usize, moved: bool, job: u64 }
enum Go { Start, End, Block(Vec<u32>), Part(f64), Anchor(String), Index(usize) }
/// About five screens of text; short enough to lay out at once on any phone.
const STRETCH: usize = 7000;
fn cut(b: &[Block], k: usize) -> (usize, usize) {
    let (mut from, mut n, mut pics) = (0, 0, 0);
    for (i, x) in b.iter().enumerate() { if i > from && (n + x.len > STRETCH || pics > 4) { if k < i { return (from, i) } from = i; n = 0; pics = 0 } n += x.len + 40; pics += !x.image.is_empty() as usize }
    (from, b.len())
}

impl Ui {
    pub fn read(&mut self, item: &str, ino: Option<&str>) {
        let it = match self.item.as_ref().filter(|i| i.lite.id == item).cloned().or_else(|| self.core.cached_item(item)) { Some(i) => i, None => { let id = item.to_string(); return job(&self.core, { let id = id.clone(); move |c| c.item(&id) }, move |u, r| match r { Ok(_) => u.read(&id, None), Err(e) => u.toast(e.to_string()) }) } };
        let Some(f) = it.ebooks.iter().find(|e| ino.is_none_or(|i| i == e.ino)).cloned() else { return self.toast("This book has no ebook.") };
        self.rd = None; let a = self.app(); a.set_r_title(s(&it.lite.title)); a.set_r_text(model(vec![])); a.set_r_busy(true); a.set_r_paged(false); a.set_r_bars(true); a.set_r_zoom(false); a.set_r_place("Opening…".into()); a.set_r_toc(model(vec![])); a.set_r_next("".into()); a.set_r_prev("".into()); a.set_r_frac(0.); a.set_r_y(0.);
        let st = self.core.settings(); a.set_r_size(if st.read_size == 0 { 18 } else { st.read_size as i32 }); a.set_r_serif(!st.read_plain);
        self.go(Screen::Reader); self.rd_job += 1; let j = self.rd_job; let id = it.lite.id.clone(); let i2 = id.clone(); let f2: EbookFile = f.clone();
        job(&self.core, move |c| -> Result<Ebook, String> {
            let t = Mutex::new(Instant::now());
            let p = c.ebook_file(&i2, &f2, &|at, all| { let mut t = t.lock().unwrap(); if t.elapsed() > Duration::from_millis(300) { *t = Instant::now(); let m = format!("Fetching, {}%", at * 100 / all.max(1)); let _ = slint::invoke_from_event_loop(move || { with(|u| if u.rd.is_none() { u.app().set_r_place(s(m)) }); }); } }).map_err(|e| e.to_string())?;
            // The place may have moved on another device since this phone last looked.
            if let Ok(a) = c.api() && let Ok(Some(p)) = a.progress(&i2, "") && c.progress(&i2, "").is_none_or(|o| p.updated > o.updated) { c.take_progress(p) }
            Ebook::open(&p)
        }, move |u, r| {
            if u.rd_job != j || u.stack.last() != Some(&Screen::Reader) { return }
            let b = match r { Ok(b) => b, Err(e) => { u.app().set_r_busy(false); u.app().set_r_place("".into()); return u.err(e) } };
            let p = u.core.progress(&id, "").filter(|p| f.main && p.read < 0.999); let (count, paged) = (b.sections.len(), b.paged);
            let (sec, go) = match p.as_ref().and_then(|p| ebook::parse_cfi(&p.read_at)).filter(|x| x.0 < count) { Some((s, v)) => (s, if v.is_empty() { Go::Start } else { Go::Block(v) }), None => match p.filter(|p| p.read > 0.) { Some(p) => { let x = b.at_fraction(p.read); (x.0, Go::Part(x.1)) } None => (0, Go::Start) } };
            u.rd = Some(Rd { item: id, main: f.main, toc: b.toc.clone(), book: Arc::new(Mutex::new(b)), count, paged, section: sec, blocks: vec![], from: 0, to: 0, ys: HashMap::new(), goal: None, seen: 0, moved: false, job: 0 });
            u.app().set_r_paged(paged); u.show_section(sec, go, 1);
        });
    }
    /// Opens a section, moving on past any that are empty.
    fn show_section(&mut self, sec: usize, go: Go, step: i32) {
        self.app().set_r_busy(true);
        let Some(r) = &mut self.rd else { return }; self.rd_job += 1; r.job = self.rd_job; let (j, book, count) = (r.job, r.book.clone(), r.count);
        if r.paged {
            let w = self.win.window().size().width.max(720); let w = (w as f32 * 1.6) as u32;
            return job(&self.core, move |_| { let p = book.lock().unwrap().page(sec, w)?; Ok::<_, String>(match p { ebook::Page::Pixels(v, w, h) => SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&v, w, h), ebook::Page::File(v) => { let i = image::load_from_memory(&v).map_err(|e| e.to_string())?; let i = if i.height() > 4000 || i.width() > 3000 { i.resize(3000, 4000, image::imageops::FilterType::Triangle) } else { i }.into_rgba8(); SharedPixelBuffer::clone_from_slice(i.as_raw(), i.width(), i.height()) } }) }, move |u, x| {
                let Some(r) = u.rd.as_mut().filter(|r| r.job == j) else { return }; r.section = sec; let a = u.app(); a.set_r_busy(false);
                match x { Ok(p) => { a.set_r_ratio(p.height() as f32 / p.width().max(1) as f32); a.set_r_page(Image::from_rgba8(p)); a.set_r_y(0.); a.set_r_x(0.); u.place(); u.keep_place() } Err(e) => u.toast(format!("This page can't be shown ({e}).")) }
            });
        }
        job(&self.core, move |_| {
            let mut bk = book.lock().unwrap(); let mut sec = sec as i32; let mut b = vec![];
            while sec >= 0 && (sec as usize) < count { b = bk.section(sec as usize).unwrap_or_default(); if !b.is_empty() { break } sec += step }
            let k = match &go { _ if b.is_empty() => 0, Go::Start => 0, Go::End => b.len() - 1, Go::Block(p) => ebook::block_at(&b, p), Go::Index(k) => (*k).min(b.len() - 1), Go::Anchor(a) => b.iter().position(|x| x.ids.iter().any(|i| i == a)).unwrap_or(0), Go::Part(f) => { let all: usize = b.iter().map(|x| x.len).sum(); let mut n = 0; b.iter().position(|x| { n += x.len; n as f64 >= f * all as f64 }).unwrap_or(0) } };
            let (from, to) = cut(&b, k);
            let pics: HashMap<usize, SharedPixelBuffer<Rgb8Pixel>> = (from..to).filter(|i| !b[*i].image.is_empty()).filter_map(|i| Some((i, decode(&bk.image(&b[i].image).ok()?, 1100)?))).collect();
            (sec, b, k, from, to, pics, matches!(go, Go::End))
        }, move |u, (sec, b, k, from, to, pics, end)| {
            let Some(r) = u.rd.as_mut().filter(|r| r.job == j) else { return }; let a = u.win.global::<App>(); a.set_r_busy(false); if b.is_empty() { return }
            r.section = sec as usize; r.from = from; r.to = to; r.ys.clear(); r.goal = if end { Some(usize::MAX) } else if k > from { Some(k) } else { None }; r.seen = k;
            let v: Vec<Para> = b[from..to].iter().enumerate().map(|(i, x)| { let p = pics.get(&(i + from)); Para { id: (i + from) as i32, kind: x.kind as i32, level: x.level as i32, text: StyledText::from_markdown(&if x.kind == ebook::Kind::Head && !x.markdown.contains('*') { format!("**\u{200b}{}\u{200b}**", x.markdown.replace("  \n", " ")) } else { x.markdown.clone() }).unwrap_or_else(|_| StyledText::from_plain_text(&ebook::unmark(&x.markdown))), w: p.map_or(0., |p| p.width() as f32), h: p.map_or(0., |p| p.height() as f32), image: p.map(|p| Image::from_rgb8(p.clone())).unwrap_or_default() } }).filter(|p| p.kind != ebook::Kind::Image as i32 || p.w > 0.).collect();
            r.blocks = b; let (last, toc, cnt) = (to >= r.blocks.len(), r.toc.clone(), r.count); let sec = sec as usize;
            a.set_r_text(model(v)); a.set_r_y(0.);
            let name = |i: usize| toc.iter().find(|e| e.section == i).map(|e| e.title.clone());
            a.set_r_next(s(if !last { "Carry on".into() } else if sec + 1 < cnt { name(sec + 1).map_or("Next part".into(), |n| format!("Next: {n}")) } else { String::new() })); a.set_r_prev(s(if from > 0 { "Back a little" } else if sec > 0 { "Previous part" } else { "" }));
            u.place();
        });
    }
    pub fn read_turn(&mut self, d: i32) {
        let Some(r) = &mut self.rd else { return }; r.moved = true; let (sec, from, to, n) = (r.section, r.from, r.to, r.blocks.len());
        if r.paged { let x = sec as i32 + d; if x >= 0 && (x as usize) < r.count { self.show_section(x as usize, Go::Start, d) } return }
        if d > 0 { if to < n { self.show_section(sec, Go::Index(to), 1) } else if sec + 1 < r.count { self.show_section(sec + 1, Go::Start, 1) } else { self.keep_place() } } else if from > 0 { self.show_section(sec, Go::Index(from - 1), 1) } else if sec > 0 { self.show_section(sec - 1, Go::End, -1) }
    }
    pub fn read_go(&mut self, i: usize) { self.app().set_sheet(Sheet::None); let Some(r) = &mut self.rd else { return }; if let Some(e) = r.toc.get(i).cloned() { r.moved = true; self.show_section(e.section, if e.anchor.is_empty() { Go::Start } else { Go::Anchor(e.anchor) }, 1) } }
    pub fn read_style(&mut self, size: i32, plain: Option<bool>) { let now = self.app().get_r_size(); let n = (now + size * 2).clamp(12, 34); self.core.edit_settings(|x| { x.read_size = n as u32; if let Some(p) = plain { x.read_plain = p } }); if let Some(r) = &mut self.rd { r.ys.clear(); r.goal = Some(r.seen) } let a = self.app(); a.set_r_size(n); if let Some(p) = plain { a.set_r_serif(!p) } }
    pub fn para_y(&mut self, i: usize, y: f32) { if let Some(r) = &mut self.rd { r.ys.insert(i, y); } }
    /// Follows the page as it scrolls: finds the paragraph at the top and saves it.
    pub fn read_tick(&mut self) {
        let a = self.win.global::<App>(); let Some(r) = &mut self.rd else { return }; if r.paged || a.get_r_busy() || r.ys.is_empty() { return }
        if let Some(g) = r.goal { let low = -(a.get_r_end() - a.get_r_view()).max(0.); if g == usize::MAX { a.set_r_y(low); r.goal = None } else if let Some(y) = r.ys.get(&g) { a.set_r_y((-y + 4.).max(low).min(0.)); r.goal = None } return }
        let y = -a.get_r_y() + 12.; let top = r.ys.iter().filter(|x| *x.1 <= y).map(|x| *x.0).max().unwrap_or(r.from);
        if top != r.seen { r.seen = top; r.moved = true; self.place(); self.keep_place() }
    }
    fn part(&self) -> f64 { let Some(r) = &self.rd else { return 0. }; if r.paged { return r.book.lock().map(|b| b.fraction(r.section, 0.)).unwrap_or(0.) } let all: usize = r.blocks.iter().map(|b| b.len).sum(); let n: usize = r.blocks.iter().take(r.seen).map(|b| b.len).sum(); let end = r.section + 1 == r.count && r.to == r.blocks.len() && { let a = self.app(); a.get_r_y() <= a.get_r_view() - a.get_r_end() + 40. }; if end { 1. } else { r.book.lock().map(|b| b.fraction(r.section, n as f64 / all.max(1) as f64)).unwrap_or(0.) } }
    fn place(&self) { let Some(r) = &self.rd else { return }; let f = self.part(); let a = self.app(); a.set_r_frac(f as f32); let at = r.toc.iter().rposition(|e| e.section < r.section || (e.section == r.section && (e.anchor.is_empty() || r.blocks.iter().position(|b| b.ids.contains(&e.anchor)).is_some_and(|k| k <= r.seen)))); a.set_r_place(s(if r.paged { format!("Page {} of {}", r.section + 1, r.count) } else { match at.map(|i| &r.toc[i].title) { Some(t) if !t.is_empty() => format!("{}, {:.0}%", t.chars().take(36).collect::<String>(), f * 100.), _ => format!("{:.0}%", f * 100.) } })); a.set_r_toc(model(r.toc.iter().enumerate().map(|(i, e)| { let mut x = row(i.to_string(), &e.title, "", "", at == Some(i)); x.state = e.depth.min(4) as i32; x }).collect())) }
    pub fn keep_place(&self) { let Some(r) = self.rd.as_ref().filter(|r| r.main && r.moved) else { return }; let f = self.part(); let at = ebook::cfi(r.section, if r.paged { &[] } else { r.blocks.get(r.seen).map(|b| &b.path[..]).unwrap_or(&[]) }); self.core.set_read(&r.item, &at, f) }
    pub fn close_book(&mut self) { self.keep_place(); if self.rd.take().is_some() { let a = self.app(); a.set_r_text(model(vec![])); a.set_r_page(Image::default()); self.core.bump(); self.core.flush_soon() } }
}
