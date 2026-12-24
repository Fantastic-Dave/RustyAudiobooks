//! Opens ebooks: EPUB, MOBI and AZW3 as text; PDF, CBZ and CBR as page pictures.
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind { #[default] Text, Head, Quote, Item, Code, Image, Rule }
/// One paragraph, heading or picture. `path` is its position in the page's element tree, which is
/// how Audiobookshelf's own reader records a place, so the two can share one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block { pub kind: Kind, pub level: u8, pub markdown: String, pub len: usize, pub path: Vec<u32>, pub image: String, pub ids: Vec<String> }
#[derive(Clone, Debug, Default)]
pub struct Section { pub href: String, pub size: usize }
#[derive(Clone, Debug, Default)]
pub struct Entry { pub title: String, pub depth: u8, pub section: usize, pub anchor: String }
enum Src { Zip(zip::ZipArchive<File>), Html { parts: Vec<String>, images: Vec<Vec<u8>> }, Pdf(Box<hayro::hayro_syntax::Pdf>), Rar(rar_reader::Archive<std::io::BufReader<File>>, Vec<usize>), Comic(zip::ZipArchive<File>) }
pub struct Ebook { pub title: String, pub sections: Vec<Section>, pub toc: Vec<Entry>, /** Pages are pictures rather than flowing text. */ pub paged: bool, src: Src }

const LIMIT: u64 = 64 << 20;
type R<T> = Result<T, String>;
fn bad(e: impl std::fmt::Display) -> String { format!("This ebook can't be opened ({e}).") }

impl Ebook {
    pub fn open(p: &Path) -> R<Self> {
        match p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "epub" => epub(p), "mobi" | "azw3" | "azw" | "prc" => kindle(p),
            "pdf" => {
                let pdf = hayro::hayro_syntax::Pdf::new(std::fs::read(p).map_err(bad)?).map_err(|e| { let t = format!("{e:?}"); if t.to_lowercase().contains("crypt") || t.to_lowercase().contains("password") { "This PDF is locked with a password, so it can't be opened here.".to_string() } else { bad(t) } })?;
                let n = pdf.pages().len();
                Self::pages((0..n).map(|i| format!("{}", i + 1)).collect(), Src::Pdf(Box::new(pdf)))
            }
            // The ending of a comic file is often wrong, so go by what's inside.
            "cbz" | "cbr" => { let mut m = [0u8; 4]; File::open(p).and_then(|mut f| f.read_exact(&mut m)).map_err(bad)?; if &m == b"Rar!" { rar(p) } else { cbz(p) } }
            x => Err(format!("RustyAudiobooks can't open {} files.", x.to_uppercase())),
        }
    }
    fn pages(names: Vec<String>, src: Src) -> R<Self> {
        if names.is_empty() { return Err("There are no pages in this file.".into()) }
        Ok(Self { title: String::new(), sections: names.into_iter().map(|href| Section { href, size: 1 }).collect(), toc: vec![], paged: true, src })
    }
    pub fn section(&mut self, i: usize) -> R<Vec<Block>> {
        let Some(s) = self.sections.get(i) else { return Ok(vec![]) };
        let (href, t) = (s.href.clone(), match &mut self.src { Src::Zip(z) => String::from_utf8_lossy(&entry(z, &s.href)?).into_owned(), Src::Html { parts, .. } => parts[i].clone(), _ => return Ok(vec![]) });
        let mut b = parse(&t);
        for x in &mut b { if !x.image.is_empty() && !x.image.starts_with("rec:") { x.image = join(&href, &x.image) } }
        Ok(b)
    }
    pub fn image(&mut self, name: &str) -> R<Vec<u8>> {
        match &mut self.src {
            Src::Zip(z) => entry(z, name),
            Src::Html { images, .. } => name.strip_prefix("rec:").and_then(|n| n.parse::<usize>().ok()).and_then(|n| images.get(n.checked_sub(1)?)).cloned().ok_or("Missing picture.".into()),
            _ => Err("Missing picture.".into()),
        }
    }
    /// A comic page's file, or a PDF page drawn `width` pixels wide as (rgba, w, h).
    pub fn page(&mut self, i: usize, width: u32) -> R<Page> {
        let name = self.sections.get(i).ok_or("No such page.")?.href.clone();
        match &mut self.src {
            Src::Comic(z) => entry(z, &name).map(Page::File),
            Src::Rar(a, ix) => { let mut v = vec![]; a.extract(ix[i], &mut v).map_err(bad)?; Ok(Page::File(v)) }
            Src::Pdf(p) => {
                let pages = p.pages(); let pg = &pages[i]; let (w, h) = pg.render_dimensions();
                // A poster-sized page must not ask for more memory than a phone has.
                let k = (width as f32 / w.max(1.)).min(4096. / h.max(1.)).clamp(0.05, 8.);
                let px = hayro::render(pg, &hayro::RenderCache::new(), &Default::default(), &hayro::RenderSettings::default(), &hayro::PixmapSettings { x_scale: k, y_scale: k, bg_color: hayro::vello_cpu::color::palette::css::WHITE });
                Ok(Page::Pixels(px.data_as_u8_slice().to_vec(), px.width() as u32, px.height() as u32))
            }
            _ => Err("No such page.".into()),
        }
    }
    /// How far through the whole book a place is, from 0 to 1.
    pub fn fraction(&self, section: usize, part: f64) -> f64 {
        let all: usize = self.sections.iter().map(|s| s.size).sum();
        let before: usize = self.sections.iter().take(section).map(|s| s.size).sum();
        if self.paged { return (section + 1) as f64 / self.sections.len().max(1) as f64 }
        (before as f64 + self.sections.get(section).map_or(0., |s| s.size as f64) * part.clamp(0., 1.)) / all.max(1) as f64
    }
    pub fn at_fraction(&self, f: f64) -> (usize, f64) {
        if self.paged { return (((f * self.sections.len() as f64).round() as usize).saturating_sub(1).min(self.sections.len() - 1), 0.) }
        let mut left = f.clamp(0., 1.) * self.sections.iter().map(|s| s.size).sum::<usize>() as f64;
        for (i, s) in self.sections.iter().enumerate() { if left < s.size as f64 { return (i, left / s.size.max(1) as f64) } left -= s.size as f64 }
        (self.sections.len().saturating_sub(1), 1.)
    }
    pub fn locate(&self, section: usize, block: Option<&Block>) -> String { cfi(section, block.map(|b| &b.path[..]).unwrap_or(&[])) }
}
pub enum Page { File(Vec<u8>), Pixels(Vec<u8>, u32, u32) }

/// "epubcfi(/6/4!/4/2/6)": section 1, then the element's path.
pub fn cfi(section: usize, path: &[u32]) -> String {
    let mut s = format!("epubcfi(/6/{}", (section + 1) * 2);
    if !path.is_empty() { s.push('!'); for p in path { s.push_str(&format!("/{p}")) } }
    s + ")"
}
pub fn parse_cfi(t: &str) -> Option<(usize, Vec<u32>)> {
    let t = t.strip_prefix("epubcfi(")?.trim_end_matches(')');
    let (mut clean, mut depth) = (String::new(), 0);
    for c in t.chars() { match c { '[' => depth += 1, ']' => depth -= 1, _ if depth > 0 => (), ',' => break, c => clean.push(c) } }
    let (a, b) = clean.split_once('!').unwrap_or((&clean, ""));
    let n: u32 = a.rsplit('/').next()?.parse().ok()?;
    Some(((n / 2).checked_sub(1)? as usize, b.split('/').filter(|x| !x.is_empty()).map_while(|x| x.split(':').next()?.parse().ok()).collect()))
}
/// The block a path points into: the last one that doesn't come after it.
pub fn block_at(b: &[Block], path: &[u32]) -> usize { b.iter().rposition(|x| x.path.as_slice() <= path).unwrap_or(0) }

// ---- containers --------------------------------------------------------------------------------
fn entry(z: &mut zip::ZipArchive<File>, name: &str) -> R<Vec<u8>> {
    let i = z.index_for_name(name).or_else(|| (0..z.len()).find(|i| z.name_for_index(*i).and_then(|n| n.ok()).is_some_and(|n| n.eq_ignore_ascii_case(name)))).ok_or_else(|| bad(format!("{name} is missing")))?;
    let mut v = vec![]; z.by_index(i).map_err(bad)?.take(LIMIT).read_to_end(&mut v).map_err(bad)?; Ok(v)
}
fn is_pic(n: &str) -> bool { let l = n.to_ascii_lowercase(); !l.starts_with("__macosx") && !l.rsplit('/').next().unwrap_or("").starts_with('.') && [".jpg", ".jpeg", ".png", ".webp"].iter().any(|e| l.ends_with(e)) }
/// "page2" before "page10".
fn natural(a: &str) -> Vec<(String, u64)> {
    let mut v = vec![]; let (mut t, mut d) = (String::new(), String::new());
    for c in a.to_lowercase().chars() { if c.is_ascii_digit() { d.push(c) } else { if !d.is_empty() { v.push((std::mem::take(&mut t), d.parse().unwrap_or(u64::MAX))); d.clear() } t.push(c) } }
    v.push((t, d.parse().unwrap_or(0))); v
}
fn cbz(p: &Path) -> R<Ebook> {
    let z = zip::ZipArchive::new(File::open(p).map_err(bad)?).map_err(bad)?;
    let mut n: Vec<String> = z.file_names().filter_map(|n| n.ok()).filter(|n| is_pic(n)).map(|n| n.to_string()).collect(); n.sort_by_cached_key(|n| natural(n));
    Ebook::pages(n, Src::Comic(z))
}
fn rar(p: &Path) -> R<Ebook> {
    let a = rar_reader::Archive::open_path(p, rar_reader::Limits::default()).map_err(bad)?;
    let mut n: Vec<(usize, String)> = a.entries().iter().enumerate().filter(|(_, e)| e.is_file()).filter_map(|(i, e)| Some((i, e.sanitized_path().ok()?.to_string()))).filter(|x| is_pic(&x.1)).collect(); n.sort_by_cached_key(|n| natural(&n.1));
    let (ix, names) = n.into_iter().unzip();
    Ebook::pages(names, Src::Rar(a, ix))
}
fn join(base: &str, rel: &str) -> String {
    let rel = unescape_url(rel.split('#').next().unwrap_or(""));
    if let Some(r) = rel.strip_prefix('/') { return r.into() }
    let mut v: Vec<&str> = base.split('/').collect(); v.pop();
    for p in rel.split('/') { match p { ".." => { v.pop(); } "." | "" => (), x => v.push(x) } }
    v.join("/")
}
fn unescape_url(s: &str) -> String {
    let b = s.as_bytes(); let mut o = vec![]; let mut i = 0;
    while i < b.len() { if b[i] == b'%' && let Some(h) = s.get(i + 1..i + 3) && let Ok(x) = u8::from_str_radix(h, 16) { o.push(x); i += 3 } else { o.push(b[i]); i += 1 } }
    String::from_utf8_lossy(&o).into_owned()
}
fn epub(p: &Path) -> R<Ebook> {
    let mut z = zip::ZipArchive::new(File::open(p).map_err(bad)?).map_err(bad)?;
    let text = |z: &mut _, n: &str| entry(z, n).map(|b| String::from_utf8_lossy(&b).into_owned());
    if text(&mut z, "META-INF/encryption.xml").is_ok_and(|e| !e.contains("obfuscation") && !e.contains("embedding") && e.contains("EncryptedData")) { return Err("This ebook is copy-protected, so it can't be opened here.".into()) }
    let c = text(&mut z, "META-INF/container.xml")?;
    let opf = tags(&c).into_iter().find(|t| t.name == "rootfile").and_then(|t| t.get("full-path")).ok_or("This isn't a valid EPUB.")?;
    let o = text(&mut z, &opf)?;
    let all = tags(&o);
    let mut man: HashMap<String, (String, String)> = HashMap::new(); let (mut nav, mut ncx) = (String::new(), String::new());
    for t in all.iter().filter(|t| t.name == "item" && !t.close) {
        let (Some(id), Some(h)) = (t.get("id"), t.get("href")) else { continue }; let h = join(&opf, &h); let mt = t.get("media-type").unwrap_or_default();
        if t.get("properties").is_some_and(|p| p.split(' ').any(|x| x == "nav")) { nav = h.clone() } if mt.contains("ncx") { ncx = h.clone() }
        man.insert(id, (h, mt));
    }
    let title = all.iter().find(|t| t.name == "title" && !t.close).map(|t| decode(o[t.end..].split('<').next().unwrap_or("")).trim().to_string()).unwrap_or_default();
    let sections: Vec<Section> = all.iter().filter(|t| t.name == "itemref" && !t.close).map(|t| { let h = t.get("idref").and_then(|i| man.get(&i)).map(|x| x.0.clone()).unwrap_or_default(); let size = z.index_for_name(&h).and_then(|i| z.by_index_raw(i).ok().map(|f| f.size() as usize)).unwrap_or(0); Section { href: h, size } }).collect();
    if sections.iter().all(|s| s.size == 0) { return Err("There's no text in this ebook.".into()) }
    let find = |href: &str, base: &str| { let h = join(base, href); sections.iter().position(|s| s.href == h).map(|i| (i, href.split_once('#').map(|x| unescape_url(x.1)).unwrap_or_default())) };
    let mut toc = vec![];
    if !nav.is_empty() && let Ok(t) = text(&mut z, &nav) {
        let (mut on, mut depth) = (false, 0u8);
        for g in tags(&t) { match (g.name.as_str(), g.close) { ("nav", false) => on = g.get("type").is_none_or(|x| x.contains("toc")) && toc.is_empty(), ("nav", true) => on = false, ("ol", false) => depth += 1, ("ol", true) => depth = depth.saturating_sub(1),
            ("a", false) if on => if let Some((section, anchor)) = g.get("href").and_then(|h| find(&h, &nav)) { let e = t[g.end..].find("</a").map_or(t.len(), |x| g.end + x); toc.push(Entry { title: crate::util::plain(&decode(&t[g.end..e])).split_whitespace().collect::<Vec<_>>().join(" "), depth: depth.saturating_sub(1), section, anchor }) }, _ => () } }
    }
    if toc.is_empty() && !ncx.is_empty() && let Ok(t) = text(&mut z, &ncx) {
        let (mut depth, mut label) = (0u8, String::new());
        for g in tags(&t) { match (g.name.as_str(), g.close) { ("navpoint", false) => depth += 1, ("navpoint", true) => depth = depth.saturating_sub(1), ("text", false) => label = decode(t[g.end..].split('<').next().unwrap_or("")).trim().to_string(), ("content", false) if depth > 0 => if let Some((section, anchor)) = g.get("src").and_then(|h| find(&h, &ncx)) { toc.push(Entry { title: label.clone(), depth: depth - 1, section, anchor }) }, _ => () } }
    }
    Ok(Ebook { title, sections, toc, paged: false, src: Src::Zip(z) })
}
fn kindle(p: &Path) -> R<Ebook> {
    let m = crate::palm::read(&std::fs::read(p).map_err(bad)?)?; let t = m.text;
    let low = t.to_ascii_lowercase();
    let mut cuts: Vec<usize> = vec![0];
    if m.kf8 { cuts.extend(low.match_indices("<html").map(|x| x.0)) } else { cuts.extend(low.match_indices("<mbp:pagebreak").map(|x| x.0)) }
    cuts.push(t.len()); cuts.dedup();
    let parts: Vec<String> = cuts.windows(2).map(|w| t[w[0]..w[1]].to_string()).filter(|x| parse(x).iter().any(|b| b.len > 0 || !b.image.is_empty())).collect();
    if parts.is_empty() { return Err("There's no text in this ebook.".into()) }
    let mut toc = vec![];
    for (i, x) in parts.iter().enumerate() { if let Some(h) = parse(x).iter().find(|b| b.kind == Kind::Head) { toc.push(Entry { title: unmark(&h.markdown), section: i, ..Default::default() }) } }
    Ok(Ebook { title: m.title, sections: parts.iter().map(|x| Section { href: String::new(), size: x.len() }).collect(), toc, paged: false, src: Src::Html { parts, images: m.images } })
}

// ---- markup ------------------------------------------------------------------------------------
struct Tag { name: String, attrs: String, close: bool, empty: bool, start: usize, end: usize }
impl Tag {
    fn get(&self, k: &str) -> Option<String> {
        let b = self.attrs.as_bytes(); let mut i = 0;
        while i < b.len() {
            while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') { i += 1 }
            let s = i; while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' { i += 1 }
            let name = self.attrs.get(s..i)?.to_ascii_lowercase();
            while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
            let mut v = "";
            if i < b.len() && b[i] == b'=' {
                i += 1; while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
                if i < b.len() && (b[i] == b'"' || b[i] == b'\'') { let q = b[i]; let s = i + 1; i = s; while i < b.len() && b[i] != q { i += 1 } v = self.attrs.get(s..i)?; i += 1 } else { let s = i; while i < b.len() && !b[i].is_ascii_whitespace() { i += 1 } v = self.attrs.get(s..i)? }
            } else if s == i { break }
            if name == k || name.rsplit(':').next() == Some(k) { return Some(decode(v)) }
        }
        None
    }
}
fn tags(t: &str) -> Vec<Tag> {
    let mut v = vec![]; let mut i = 0;
    // Comments and declarations are kept as nameless tags so they never end up in the text.
    let blank = |a: usize, e: usize| Tag { name: "!".into(), attrs: String::new(), close: false, empty: true, start: a, end: e };
    while let Some(a) = t[i..].find('<').map(|x| x + i) {
        let r = &t[a..];
        if r.starts_with("<!--") { i = r.find("-->").map_or(t.len(), |x| a + x + 3); v.push(blank(a, i)); continue }
        if r.starts_with("<![CDATA[") { i = r.find("]]>").map_or(t.len(), |x| a + x + 3); v.push(blank(a, i)); continue }
        // A '>' inside a quoted attribute doesn't end the tag.
        let (mut q, mut e) = (0u8, None);
        for (j, c) in r.bytes().enumerate().skip(1) { if q != 0 { if c == q { q = 0 } } else if c == b'>' { e = Some(j); break } else if (c == b'"' || c == b'\'') && r.as_bytes()[1] != b'!' { q = c } }
        let Some(e) = e else { break };
        let body = &r[1..e]; i = a + e + 1;
        if body.starts_with(['!', '?']) { v.push(blank(a, i)); continue }
        let close = body.starts_with('/'); let body = body.trim_start_matches('/');
        let n = body.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(body.len());
        let name = body[..n].to_ascii_lowercase(); if name.is_empty() || !name.as_bytes()[0].is_ascii_alphabetic() { i = a + 1; continue }
        let name = match name.rsplit_once(':') { Some(("mbp", _)) | None => name, Some((_, x)) => x.to_string() };
        v.push(Tag { name, attrs: body[n..].trim_end_matches('/').to_string(), close, empty: body.ends_with('/'), start: a, end: i });
    }
    v
}
fn decode(t: &str) -> String {
    if !t.contains('&') { return t.into() }
    let mut o = String::with_capacity(t.len()); let mut r = t;
    while let Some(a) = r.find('&') {
        o.push_str(&r[..a]); r = &r[a..];
        let Some(e) = r.bytes().take(12).position(|c| c == b';') else { o.push('&'); r = &r[1..]; continue };
        let n = &r[1..e];
        let c = if let Some(h) = n.strip_prefix("#x").or(n.strip_prefix("#X")) { u32::from_str_radix(h, 16).ok().and_then(char::from_u32) } else if let Some(d) = n.strip_prefix('#') { d.parse().ok().and_then(char::from_u32) } else {
            const E: &[(&str, char)] = &[("amp", '&'), ("lt", '<'), ("gt", '>'), ("quot", '"'), ("apos", '\''), ("nbsp", '\u{a0}'), ("mdash", '—'), ("ndash", '–'), ("hellip", '…'), ("lsquo", '‘'), ("rsquo", '’'), ("ldquo", '“'), ("rdquo", '”'), ("sbquo", '‚'), ("bdquo", '„'), ("laquo", '«'), ("raquo", '»'), ("copy", '©'), ("reg", '®'), ("trade", '™'), ("deg", '°'), ("pound", '£'), ("euro", '€'), ("cent", '¢'), ("sect", '§'), ("para", '¶'), ("middot", '·'), ("bull", '•'), ("times", '×'), ("frac12", '½'), ("frac14", '¼'), ("frac34", '¾'), ("eacute", 'é'), ("Eacute", 'É'), ("egrave", 'è'), ("ecirc", 'ê'), ("euml", 'ë'), ("aacute", 'á'), ("agrave", 'à'), ("acirc", 'â'), ("auml", 'ä'), ("Auml", 'Ä'), ("aring", 'å'), ("aelig", 'æ'), ("AElig", 'Æ'), ("ccedil", 'ç'), ("iacute", 'í'), ("icirc", 'î'), ("iuml", 'ï'), ("ntilde", 'ñ'), ("oacute", 'ó'), ("ocirc", 'ô'), ("ouml", 'ö'), ("Ouml", 'Ö'), ("oslash", 'ø'), ("oelig", 'œ'), ("szlig", 'ß'), ("uacute", 'ú'), ("ugrave", 'ù'), ("ucirc", 'û'), ("uuml", 'ü'), ("Uuml", 'Ü'), ("shy", '\u{ad}'), ("ensp", ' '), ("emsp", ' '), ("thinsp", ' '), ("zwnj", '\u{200c}'), ("zwj", '\u{200d}')];
            E.iter().find(|x| x.0 == n).map(|x| x.1)
        };
        match c { Some(c) => { o.push(c); r = &r[e + 1..] } None => { o.push('&'); r = &r[1..] } }
    }
    o.push_str(r); o
}
const BLOCKS: [&str; 28] = ["p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "li", "blockquote", "pre", "section", "article", "aside", "header", "footer", "figure", "figcaption", "body", "html", "ul", "ol", "dl", "dt", "dd", "tr", "table", "center"];
const VOID: [&str; 11] = ["br", "img", "hr", "meta", "link", "input", "col", "image", "wbr", "source", "mbp:pagebreak"];
struct Open { name: String, index: u32, kids: u32 }

/// Turns one page of markup into blocks, keeping bold, italics, headings, lists and pictures.
pub fn parse(t: &str) -> Vec<Block> {
    let tg = tags(t);
    let mut st: Vec<Open> = vec![]; let mut out: Vec<Block> = vec![];
    let mut runs: Vec<(String, bool, bool)> = vec![]; let mut path: Vec<u32> = vec![]; let mut ids: Vec<String> = vec![];
    let (mut at, mut skip): (usize, Option<String>) = (0, None);
    let has = |st: &[Open], n: &[&str]| st.iter().any(|o| n.contains(&o.name.as_str()));
    let here = |st: &[Open]| st.iter().skip_while(|o| o.name == "html").map(|o| o.index).collect::<Vec<u32>>();
    fn flush(st: &[Open], runs: &mut Vec<(String, bool, bool)>, path: &mut Vec<u32>, ids: &mut Vec<String>, out: &mut Vec<Block>) {
        let len: usize = runs.iter().map(|r| r.0.trim().chars().count()).sum();
        if len > 0 {
            let mut level = 0; let mut kind = Kind::Text;
            for o in st { match o.name.as_str() { "blockquote" => kind = Kind::Quote, "li" => kind = Kind::Item, "pre" => kind = Kind::Code, n if n.len() == 2 && n.starts_with('h') && n.as_bytes()[1].is_ascii_digit() => { kind = Kind::Head; level = n.as_bytes()[1] - b'0' } _ => () } }
            out.push(Block { kind, level, markdown: mark(runs), len, path: std::mem::take(path), ids: std::mem::take(ids), ..Default::default() });
        }
        runs.clear(); path.clear();
    }
    let text = |s: &str, st: &[Open], runs: &mut Vec<(String, bool, bool)>, path: &mut Vec<u32>| {
        if s.is_empty() { return }
        let pre = has(st, &["pre"]); let d = decode(s);
        let c = if pre { d } else { let mut o = String::with_capacity(d.len()); let mut sp = runs.last().is_none_or(|r| r.0.ends_with([' ', '\n'])); for ch in d.chars() { if ch == '\u{ad}' { continue } if ch.is_ascii_whitespace() { if !sp { o.push(' ') } sp = true } else { o.push(ch); sp = false } } o };
        if c.is_empty() || (runs.is_empty() && c.trim().is_empty()) { return }
        if runs.is_empty() { let b = st.iter().rposition(|o| BLOCKS.contains(&o.name.as_str())).map_or(0, |i| i + 1); *path = here(&st[..b]) }
        let (b, i) = (has(st, &["b", "strong", "th"]), has(st, &["i", "em", "cite", "dfn", "var"]));
        match runs.last_mut() { Some(r) if r.1 == b && r.2 == i => r.0.push_str(&c), _ => runs.push((c, b, i)) }
    };
    for g in &tg {
        if let Some(s) = &skip { at = g.end; if g.close && g.name == *s { skip = None } continue }
        if g.start > at { text(&t[at..g.start], &st, &mut runs, &mut path) }
        at = g.end; if g.name == "!" { continue }
        let block = BLOCKS.contains(&g.name.as_str());
        if g.close {
            if let Some(i) = st.iter().rposition(|o| o.name == g.name) { if block { flush(&st, &mut runs, &mut path, &mut ids, &mut out) } if g.name != "html" && g.name != "body" { st.truncate(i) } }
            continue;
        }
        if block { flush(&st, &mut runs, &mut path, &mut ids, &mut out) }
        // Old markup leaves paragraphs and list items open.
        if (g.name == "p" || g.name == "li") && st.last().is_some_and(|o| o.name == g.name) { st.pop(); }
        if (g.name == "html" || g.name == "body") && has(&st, &[&g.name]) { continue }
        let index = if g.name == "body" { 4 } else { st.last_mut().map_or(2, |o| { o.kids += 1; o.kids * 2 }) };
        if let Some(i) = g.get("id").or_else(|| (g.name == "a").then(|| g.get("name")).flatten()) { ids.push(i) }
        match g.name.as_str() {
            "script" | "style" | "head" | "title" if !g.empty => { skip = Some(g.name.clone()); continue }
            "br" => { if let Some(r) = runs.last_mut() { r.0.push('\n') } }
            "hr" => { flush(&st, &mut runs, &mut path, &mut ids, &mut out); let mut p = here(&st); p.push(index); out.push(Block { kind: Kind::Rule, path: p, ..Default::default() }) }
            "img" | "image" => {
                let src = g.get("recindex").map(|r| format!("rec:{}", r.trim_start_matches('0'))).or_else(|| g.get("src")).or_else(|| g.get("href")).unwrap_or_default();
                let src = match src.strip_prefix("kindle:embed:") { Some(x) => u32::from_str_radix(&x.split('?').next().unwrap_or("").to_lowercase(), 32).map(|n| format!("rec:{n}")).unwrap_or_default(), None => src };
                if !src.is_empty() && !src.starts_with("data:") { flush(&st, &mut runs, &mut path, &mut ids, &mut out); let mut p = here(&st); p.push(index); out.push(Block { kind: Kind::Image, image: src, path: p, ids: std::mem::take(&mut ids), ..Default::default() }) }
            }
            "td" | "th" => if let Some(r) = runs.last_mut() { r.0.push_str("   ") }, _ => (),
        }
        if !g.empty && !VOID.contains(&g.name.as_str()) { st.push(Open { name: g.name.clone(), index, kids: 0 }) }
    }
    if skip.is_none() && at < t.len() { text(&t[at..], &st, &mut runs, &mut path) }
    flush(&st, &mut runs, &mut path, &mut ids, &mut out);
    out
}
/// Runs of plain, bold and italic text as Markdown, with everything else escaped.
fn mark(runs: &[(String, bool, bool)]) -> String {
    let mut o = String::new(); let n = runs.len();
    for (k, (t, b, i)) in runs.iter().enumerate() {
        let t = if k == 0 { t.trim_start() } else { t }; let t = if k + 1 == n { t.trim_end() } else { t };
        let core = t.trim(); let m = match (b, i) { (true, true) => "***", (true, false) => "**", (false, true) => "*", _ => "" };
        if core.is_empty() || m.is_empty() { escape(t, &mut o); continue }
        let (a, z) = (t.len() - t.trim_start().len(), t.trim_end().len());
        escape(&t[..a], &mut o); o.push_str(m);
        // Markers next to punctuation inside a word aren't recognised, so shield them.
        if !core.starts_with(char::is_alphanumeric) { o.push('\u{200b}') }
        escape(core, &mut o);
        if !core.ends_with(char::is_alphanumeric) { o.push('\u{200b}') }
        o.push_str(m); escape(&t[z..], &mut o);
    }
    o
}
fn escape(t: &str, o: &mut String) { for c in t.chars() { if c == '\n' { o.push_str("  \n") } else { if c.is_ascii_punctuation() { o.push('\\') } o.push(c) } } }
pub fn unmark(m: &str) -> String { let mut o = String::new(); let mut e = false; for c in m.chars() { if e { o.push(c); e = false } else { match c { '\\' => e = true, '*' | '\u{200b}' => (), c => o.push(c) } } } o.replace("  \n", "\n") }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markup() {
        let b = parse("<?xml version=\"1.0\"?><!DOCTYPE html><html><head><!-- a > b --><title>x</title><style>p{a:b}</style></head><body><h1 id=\"c1\">One &amp; two</h1><div><p>He said <i>“go”</i>now, <b>loud</b>.</p><p>A<br/>B</p><img src=\"../i/a%20b.png\"/></div></body></html>");
        assert_eq!(b.len(), 4); assert_eq!((b[0].kind, b[0].level, b[0].ids[0].as_str()), (Kind::Head, 1, "c1")); assert_eq!(b[0].path, [4, 2]);
        assert_eq!(b[1].path, [4, 4, 2]); assert_eq!(b[1].markdown, "He said *\u{200b}“go”\u{200b}*now\\, **loud**\\."); assert_eq!(b[2].markdown, "A  \nB"); assert_eq!(b[3].path, [4, 4, 6]);
        assert_eq!(join("OEBPS/t/c.xhtml", &b[3].image), "OEBPS/i/a b.png");
    }
    #[test]
    fn places() {
        assert_eq!(cfi(1, &[4, 2, 6]), "epubcfi(/6/4!/4/2/6)");
        assert_eq!(parse_cfi("epubcfi(/6/4[chap01]!/4/2[a,b]/6,/1:0,/3:12)"), Some((1, vec![4, 2, 6])));
        assert_eq!(parse_cfi("epubcfi(/6/8)"), Some((3, vec![]))); assert_eq!(parse_cfi("12"), None);
        let b = parse("<html><body><p>a</p><p>b</p><p>c</p></body></html>"); assert_eq!(block_at(&b, &[4, 4, 1]), 1); assert_eq!(block_at(&b, &[4, 6]), 2);
        let mut n = vec!["p10.jpg", "p2.jpg", "p1.jpg"]; n.sort_by_key(|x| natural(x)); assert_eq!(n, ["p1.jpg", "p2.jpg", "p10.jpg"]);
    }
}
