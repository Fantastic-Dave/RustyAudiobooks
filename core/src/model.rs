use serde::{Deserialize, Serialize};
use serde_json::Value;

fn s(v: &Value) -> String {
    match v { Value::String(s) => s.clone(), Value::Number(n) => n.to_string(), _ => String::new() }
}
fn list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(|x| if x.is_object() { s(&x["name"]) } else { s(x) }).filter(|x| !x.is_empty()).collect(),
        Value::String(t) => split(t),
        _ => vec![],
    }
}
pub fn split(t: &str) -> Vec<String> {
    t.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library { pub id: String, pub name: String, pub podcast: bool, pub provider: String }
impl Library {
    pub fn parse(v: &Value) -> Self {
        Self { id: s(&v["id"]), name: s(&v["name"]), podcast: v["mediaType"] == "podcast", provider: s(&v["provider"]) }
    }
}

/// The trimmed-down book kept for every item in a library. Small on purpose: a library of
/// thousands of these stays in memory so browsing and searching work offline.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Lite {
    pub id: String,
    pub title: String,
    pub sort_title: String,
    pub subtitle: String,
    pub author: String,
    pub author_lf: String,
    pub narrator: String,
    pub series: String,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub year: String,
    pub asin: String,
    pub duration: f64,
    pub size: u64,
    pub added: i64,
    pub updated: i64,
    pub cover: bool,
    pub podcast: bool,
    pub episodes: u32,
    pub missing: bool,
    pub ebook: bool,
}
impl Lite {
    pub fn parse(v: &Value) -> Self {
        let (m, media) = (&v["media"]["metadata"], &v["media"]);
        let podcast = v["mediaType"] == "podcast";
        let author = if podcast { s(&m["author"]) } else { s(&m["authorName"]) };
        let title = s(&m["title"]);
        Self {
            id: s(&v["id"]),
            sort_title: { let t = s(&m["titleIgnorePrefix"]); if t.is_empty() { title.clone() } else { t } },
            title,
            subtitle: s(&m["subtitle"]),
            author_lf: { let t = s(&m["authorNameLF"]); if t.is_empty() { author.clone() } else { t } },
            author,
            narrator: s(&m["narratorName"]),
            series: s(&m["seriesName"]),
            genres: list(&m["genres"]),
            tags: list(&media["tags"]),
            year: s(&m["publishedYear"]),
            asin: s(&m["asin"]),
            duration: media["duration"].as_f64().unwrap_or(0.),
            size: v["size"].as_u64().or(media["size"].as_u64()).unwrap_or(0),
            added: v["addedAt"].as_i64().unwrap_or(0),
            updated: v["updatedAt"].as_i64().unwrap_or(0),
            cover: media["coverPath"].is_string(),
            podcast,
            episodes: media["numEpisodes"].as_u64().or(media["episodes"].as_array().map(|a| a.len() as u64)).unwrap_or(0) as u32,
            missing: v["isMissing"] == true || v["isInvalid"] == true,
            ebook: media["ebookFormat"].is_string() || media["ebookFile"].is_object(),
        }
    }
    /// ("Voyages Extraordinaires", "1") pairs out of "Voyages Extraordinaires #1, Other #2"
    pub fn series_list(&self) -> Vec<(String, String)> {
        parse_series(&self.series)
    }
    pub fn authors(&self) -> Vec<String> { split(&self.author) }
    pub fn narrators(&self) -> Vec<String> { split(&self.narrator) }
    pub fn matches(&self, q: &str) -> bool {
        let q = q.to_lowercase();
        q.split_whitespace().all(|w| {
            [&self.title, &self.subtitle, &self.author, &self.narrator, &self.series, &self.asin].iter().any(|f| f.to_lowercase().contains(w))
                || self.tags.iter().chain(&self.genres).any(|f| f.to_lowercase().contains(w))
        })
    }
}
pub fn parse_series(t: &str) -> Vec<(String, String)> {
    split(t).into_iter().map(|p| match p.rsplit_once(" #") {
        Some((n, q)) => (n.trim().to_string(), q.trim().to_string()),
        None => (p.trim_end_matches('#').trim().to_string(), String::new()),
    }).collect()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Chapter { pub start: f64, pub end: f64, pub title: String }

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Track { pub ino: String, pub start: f64, pub duration: f64, pub mime: String, pub codec: String, pub ext: String, pub name: String, pub size: u64, pub bitrate: u64 }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Episode { pub id: String, pub title: String, pub description: String, pub published: i64, pub season: String, pub number: String, pub track: Track, pub chapters: Vec<Chapter> }

/// An ebook that sits beside the audio. The main one is the one Audiobookshelf's reader opens.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct EbookFile { pub ino: String, pub name: String, pub ext: String, pub size: u64, pub main: bool }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub lite: Lite,
    pub library: String,
    pub book_id: String,
    pub authors: Vec<String>,
    pub narrators: Vec<String>,
    pub series: Vec<(String, String)>,
    pub description: String,
    pub publisher: String,
    pub language: String,
    pub isbn: String,
    pub explicit: bool,
    pub abridged: bool,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub episodes: Vec<Episode>,
    pub ebooks: Vec<EbookFile>,
    pub feed: String,
}
fn track(f: &Value, start: f64) -> Track {
    let m = &f["metadata"];
    Track { ino: s(&f["ino"]), start, duration: f["duration"].as_f64().unwrap_or(0.), mime: s(&f["mimeType"]), codec: s(&f["codec"]), ext: s(&m["ext"]).trim_start_matches('.').to_lowercase(), name: s(&m["filename"]), size: m["size"].as_u64().unwrap_or(0), bitrate: f["bitRate"].as_u64().unwrap_or(0) }
}
fn chapters(v: &Value) -> Vec<Chapter> {
    v.as_array().map(|a| a.iter().map(|c| Chapter { start: c["start"].as_f64().unwrap_or(0.), end: c["end"].as_f64().unwrap_or(0.), title: s(&c["title"]) }).filter(|c| c.end > c.start).collect()).unwrap_or_default()
}
impl Item {
    pub fn parse(v: &Value) -> Self {
        let (media, m) = (&v["media"], &v["media"]["metadata"]);
        let mut at = 0.;
        let mut tracks = vec![];
        let src = if media["tracks"].is_array() { &media["tracks"] } else { &media["audioFiles"] };
        for f in src.as_array().into_iter().flatten().filter(|f| f["exclude"] != true) {
            let t = track(f, at);
            at += t.duration;
            tracks.push(t);
        }
        let mut lite = Lite::parse(v);
        if lite.duration == 0. { lite.duration = at }
        let mut episodes: Vec<Episode> = media["episodes"].as_array().into_iter().flatten().map(|e| Episode {
            id: s(&e["id"]), title: s(&e["title"]), description: crate::util::plain(&s(&e["description"])), published: e["publishedAt"].as_i64().unwrap_or(0),
            season: s(&e["season"]), number: s(&e["episode"]), track: track(&e["audioFile"], 0.), chapters: chapters(&e["chapters"]),
        }).collect();
        episodes.sort_by_key(|e| std::cmp::Reverse(e.published));
        Self {
            library: s(&v["libraryId"]), book_id: s(&media["id"]),
            authors: if lite.podcast { split(&lite.author) } else { list(&m["authors"]) },
            narrators: list(&m["narrators"]),
            series: m["series"].as_array().into_iter().flatten().map(|x| (s(&x["name"]), s(&x["sequence"]))).collect(),
            description: crate::util::plain(&s(&m["description"])), publisher: s(&m["publisher"]), language: s(&m["language"]), isbn: s(&m["isbn"]),
            explicit: m["explicit"] == true, abridged: m["abridged"] == true,
            chapters: chapters(&media["chapters"]), tracks, episodes, lite, feed: s(&m["feedUrl"]),
            ebooks: { let main = s(&media["ebookFile"]["ino"]); let e = |f: &Value, main: bool| EbookFile { ino: s(&f["ino"]), name: s(&f["metadata"]["filename"]), ext: s(&f["metadata"]["ext"]).trim_start_matches('.').to_lowercase(), size: f["metadata"]["size"].as_u64().unwrap_or(0), main }; let mut l: Vec<EbookFile> = v["libraryFiles"].as_array().into_iter().flatten().filter(|f| f["fileType"] == "ebook").map(|f| e(f, s(&f["ino"]) == main)).collect(); if l.is_empty() && !main.is_empty() { l.push(e(&media["ebookFile"], true)) } l.sort_by_key(|x| !x.main); l },
        }
    }
    /// Chapters to show: the real ones, else one per file, else the whole thing.
    pub fn display_chapters(&self) -> Vec<Chapter> {
        if !self.chapters.is_empty() { return self.chapters.clone() }
        if self.tracks.len() > 1 {
            return self.tracks.iter().enumerate().map(|(i, t)| Chapter { start: t.start, end: t.start + t.duration, title: format!("Part {}", i + 1) }).collect();
        }
        vec![Chapter { start: 0., end: self.lite.duration.max(1.), title: self.lite.title.clone() }]
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Progress { pub id: String, pub item: String, pub episode: String, pub time: f64, pub duration: f64, pub finished: bool, pub hidden: bool, pub updated: i64, pub started: i64, pub finished_at: i64, pub read: f64, pub read_at: String }
impl Progress {
    pub fn parse(v: &Value) -> Self {
        Self { id: s(&v["id"]), item: s(&v["libraryItemId"]), episode: s(&v["episodeId"]), time: v["currentTime"].as_f64().unwrap_or(0.), duration: v["duration"].as_f64().unwrap_or(0.), finished: v["isFinished"] == true, hidden: v["hideFromContinueListening"] == true, updated: v["lastUpdate"].as_i64().unwrap_or(0), started: v["startedAt"].as_i64().unwrap_or(0), finished_at: v["finishedAt"].as_i64().unwrap_or(0), read: v["ebookProgress"].as_f64().unwrap_or(0.), read_at: s(&v["ebookLocation"]) }
    }
    pub fn key(&self) -> String { key(&self.item, &self.episode) }
    pub fn fraction(&self) -> f64 { if self.finished { 1. } else if self.duration > 0. && self.time > 1. { (self.time / self.duration).clamp(0., 1.) } else { self.read.clamp(0., 1.) } }
    /// Being read rather than listened to.
    pub fn reading(&self) -> bool { !self.finished && self.time <= 1. && self.read > 0. }
}
pub fn key(item: &str, ep: &str) -> String { if ep.is_empty() { item.to_string() } else { format!("{item}-{ep}") } }

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Bookmark { pub item: String, pub time: f64, pub title: String, pub created: i64 }
impl Bookmark {
    pub fn parse(v: &Value) -> Self { Self { item: s(&v["libraryItemId"]), time: v["time"].as_f64().unwrap_or(0.), title: s(&v["title"]), created: v["createdAt"].as_i64().unwrap_or(0) } }
}

/// One result from a metadata search (Audible, or any provider the server knows).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Match {
    pub title: String, pub subtitle: String, pub author: String, pub narrator: String, pub publisher: String, pub year: String, pub description: String,
    pub cover: String, pub asin: String, pub isbn: String, pub genres: Vec<String>, pub tags: Vec<String>, pub series: Vec<(String, String)>, pub language: String,
    pub minutes: f64, pub region: String, pub abridged: bool, pub explicit: bool,
}
impl Match {
    pub fn parse(v: &Value) -> Self {
        Self {
            title: s(&v["title"]), subtitle: s(&v["subtitle"]), author: match &v["author"] { Value::Array(_) => list(&v["author"]).join(", "), x => s(x) }, narrator: match &v["narrator"] { Value::Array(_) => list(&v["narrator"]).join(", "), x => s(x) },
            publisher: s(&v["publisher"]), year: s(&v["publishedYear"]), description: s(&v["description"]), cover: s(&v["cover"]), asin: s(&v["asin"]), isbn: s(&v["isbn"]),
            genres: list(&v["genres"]), tags: list(&v["tags"]),
            series: v["series"].as_array().into_iter().flatten().map(|x| (s(&x["series"]), s(&x["sequence"]))).filter(|x| !x.0.is_empty()).collect(),
            language: s(&v["language"]), minutes: v["duration"].as_f64().unwrap_or(0.), region: s(&v["region"]), abridged: v["abridged"] == true, explicit: v["explicit"] == true,
        }
    }
}
/// Which parts of a match to write to the book.
#[derive(Clone, Copy, Debug)]
pub struct Pick { pub cover: bool, pub title: bool, pub author: bool, pub narrator: bool, pub series: bool, pub description: bool, pub publisher: bool, pub genres: bool, pub tags: bool, pub ids: bool, pub language: bool }
impl Default for Pick { fn default() -> Self { Self { cover: true, title: true, author: true, narrator: true, series: true, description: true, publisher: true, genres: true, tags: true, ids: true, language: true } } }
impl Match {
    /// The body for PATCH /api/items/:id/media. Empty fields never overwrite existing ones.
    pub fn payload(&self, p: &Pick) -> Value {
        let mut m = serde_json::Map::new();
        let mut put = |on: bool, k: &str, v: &str| if on && !v.is_empty() { m.insert(k.into(), v.into()); };
        put(p.title, "title", &self.title);
        put(p.title, "subtitle", &self.subtitle);
        put(p.description, "description", &self.description);
        put(p.publisher, "publisher", &self.publisher);
        put(p.publisher, "publishedYear", &self.year);
        put(p.ids, "asin", &self.asin);
        put(p.ids, "isbn", &self.isbn);
        put(p.language, "language", &self.language);
        if p.author && !self.author.is_empty() { m.insert("authors".into(), split(&self.author).iter().map(|n| serde_json::json!({"name": n})).collect()); }
        if p.narrator && !self.narrator.is_empty() { m.insert("narrators".into(), split(&self.narrator).into()); }
        if p.series && !self.series.is_empty() { m.insert("series".into(), self.series.iter().map(|(n, q)| serde_json::json!({"name": n, "sequence": q})).collect()); }
        if p.genres && !self.genres.is_empty() { m.insert("genres".into(), self.genres.clone().into()); }
        if p.title { m.insert("abridged".into(), self.abridged.into()); m.insert("explicit".into(), self.explicit.into()); }
        let mut o = serde_json::json!({ "metadata": m });
        if p.tags && !self.tags.is_empty() { o["tags"] = self.tags.clone().into(); }
        if p.cover && !self.cover.is_empty() { o["url"] = self.cover.clone().into(); }
        o
    }
}

/// A finished or running stretch of listening, kept on disk until the server has it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session { pub id: String, pub library: String, pub item: String, pub book: String, pub episode: String, pub title: String, pub author: String, pub duration: f64, pub start_time: f64, pub time: f64, pub listened: f64, pub started: i64, pub updated: i64, pub synced_updated: i64 }

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Place { pub at: i64, pub time: f64, pub why: String }
