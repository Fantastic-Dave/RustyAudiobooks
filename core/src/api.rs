use crate::model::*;
use crate::util::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Err { Offline(String), SignedOut, Http(u16, String), Bad(String) }
impl std::fmt::Display for Err {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Err::Offline(_) => write!(f, "Can't reach your server. Check your connection, then try again."),
            Err::SignedOut => write!(f, "Your sign-in has expired. Sign in again to carry on syncing."),
            Err::Http(403, _) => write!(f, "Your account isn't allowed to do that on this server."),
            Err::Http(404, _) => write!(f, "The server couldn't find that."),
            Err::Http(429, _) => write!(f, "Too many attempts. Wait a few minutes, then try again."),
            Err::Http(c, m) if m.is_empty() || m.len() > 160 || m.contains('<') => write!(f, "The server returned an error ({c})."),
            Err::Http(_, m) | Err::Bad(m) => write!(f, "{m}"),
        }
    }
}
pub type Res<T> = Result<T, Err>;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub server: String, pub username: String, pub user_id: String, pub access: String, pub refresh: String, pub version: String,
    pub headers: Vec<(String, String)>, pub insecure: bool, pub can_update: bool, pub can_download: bool, pub can_delete: bool, pub admin: bool, pub can_upload: bool, pub can_ereader: bool, pub root: bool, pub has_password: bool,
    pub default_library: String,
}
impl Account {
    /// Folder name for this account's data.
    pub fn slug(&self) -> String {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in format!("{}|{}", self.server, self.username).bytes() { h = (h ^ b as u64).wrapping_mul(0x100000001b3) }
        format!("acc-{h:016x}")
    }
}

pub struct Api {
    pub account: RwLock<Account>,
    agent: ureq::Agent,
    /// Long downloads and audio streams: no overall time limit, only a stall limit.
    stream: ureq::Agent,
    refresh_lock: Mutex<()>,
    pub online: AtomicBool,
    pub signed_out: AtomicBool,
    pub on_tokens: Box<dyn Fn(&Account) + Send + Sync>,
}

pub(crate) fn agent(insecure: bool, streaming: bool) -> ureq::Agent {
    let c = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(concat!("RustyAudiobooks/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_resolve(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(if streaming { 20 } else { 60 })))
        .timeout_per_read(Some(Duration::from_secs(20)))
        .timeout_global(if streaming { None } else { Some(Duration::from_secs(90)) })
        .redirect_auth_headers(ureq::config::RedirectAuthHeaders::SameHost)
        .max_idle_connections_per_host(2)
        .tls_config(ureq::tls::TlsConfig::builder().disable_verification(insecure).unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider())).build());
    c.build().new_agent()
}

/// "books.example.com/abs/" becomes the addresses to try, best first.
pub fn candidates(input: &str) -> Vec<String> {
    let t = input.trim().trim_end_matches('/');
    let t = t.strip_suffix("/login").unwrap_or(t).trim_end_matches('/');
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") { return vec![t.to_string()] }
    let host = t.split(['/', ':']).next().unwrap_or("");
    let private = !host.contains('.') || host.ends_with(".local") || host.ends_with(".lan")
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|i| i.is_private() || i.is_loopback() || (i.octets()[0] == 100 && (64..128).contains(&i.octets()[1])));
    let (a, b) = (format!("https://{t}"), format!("http://{t}"));
    if private { vec![b, a] } else { vec![a, b] }
}

pub struct ServerInfo { pub url: String, pub version: String, pub methods: Vec<String>, pub message: String }

/// Finds the server at an address the person typed, trying a base path too.
pub fn probe(input: &str, headers: &[(String, String)], insecure: bool) -> Res<ServerInfo> {
    if input.trim().is_empty() { return Err(Err::Bad("Enter your server's address.".into())) }
    let mut last = Err::Bad("Enter your server's address.".into());
    let ag = agent(insecure, false);
    for base in candidates(input) {
        for url in [base.clone(), format!("{base}/audiobookshelf")] {
            let mut r = ag.get(format!("{url}/status"));
            for (k, v) in headers { r = r.header(k, v) }
            match r.call() {
                Ok(mut x) => {
                    let v: Value = x.body_mut().read_json().unwrap_or_default();
                    if v["app"] == "audiobookshelf" {
                        if v["isInit"] == false { return Err(Err::Bad("This server hasn't been set up yet. Finish setup in its web page first.".into())) }
                        return Ok(ServerInfo { url, version: v["serverVersion"].as_str().unwrap_or("").into(), methods: v["authMethods"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(String::from)).collect(), message: v["authFormData"]["authLoginCustomMessage"].as_str().map(plain).unwrap_or_default() });
                    }
                    last = Err::Bad("There's a web server at that address, but it isn't Audiobookshelf.".into());
                }
                Err(e) => { if matches!(last, Err::Offline(_)) || !matches!(last, Err::Bad(ref m) if m.starts_with("There's")) { last = classify(e) } break }
            }
        }
    }
    Err(last)
}
pub(crate) fn classify(e: ureq::Error) -> Err {
    let t = e.to_string();
    if t.to_lowercase().contains("certificate") { Err::Bad("The server's security certificate isn't trusted. If it's self-signed, turn on “Allow self-signed certificates”.".into()) } else { Err::Offline(t) }
}
pub(crate) fn from_login(acc: &mut Account, v: &Value) -> Res<()> {
    let u = &v["user"];
    let g = |k: &str| u[k].as_str().unwrap_or("").to_string();
    if g("accessToken").is_empty() { return Err(Err::Bad("The server didn't return a sign-in. It needs Audiobookshelf 2.26 or newer.".into())) }
    acc.access = g("accessToken");
    acc.refresh = g("refreshToken");
    acc.user_id = g("id");
    acc.username = g("username");
    acc.admin = matches!(u["type"].as_str(), Some("root" | "admin"));
    let p = &u["permissions"];
    acc.can_update = p["update"] == true;
    acc.can_download = p["download"] == true;
    acc.can_delete = p["delete"] == true;
    acc.can_upload = p["upload"] == true;
    acc.can_ereader = p["createEreader"] == true;
    acc.root = u["type"] == "root";
    acc.has_password = u["type"] != "guest";
    if let Some(x) = v["userDefaultLibraryId"].as_str() { acc.default_library = x.into() }
    if let Some(x) = v["serverSettings"]["version"].as_str() { acc.version = x.into() }
    Ok(())
}
pub fn login(info: &ServerInfo, user: &str, pass: &str, headers: Vec<(String, String)>, insecure: bool) -> Res<(Account, Value)> {
    let mut r = agent(insecure, false).post(format!("{}/login", info.url)).header("x-return-tokens", "true");
    for (k, v) in &headers { r = r.header(k, v) }
    let mut x = r.send_json(json!({"username": user, "password": pass})).map_err(classify)?;
    match x.status().as_u16() {
        200 => {}
        401 => return Err(Err::Bad("That username or password isn't right.".into())),
        c => return Err(Err::Http(c, x.body_mut().read_to_string().unwrap_or_default())),
    }
    let v: Value = x.body_mut().with_config().limit(64 << 20).read_json().map_err(classify)?;
    let mut acc = Account { server: info.url.clone(), version: info.version.clone(), headers, insecure, ..Default::default() };
    from_login(&mut acc, &v)?;
    Ok((acc, v))
}

impl Api {
    pub fn new(acc: Account, on_tokens: Box<dyn Fn(&Account) + Send + Sync>) -> Arc<Self> {
        Arc::new(Self { agent: agent(acc.insecure, false), stream: agent(acc.insecure, true), signed_out: AtomicBool::new(acc.access.is_empty()), account: RwLock::new(acc), refresh_lock: Mutex::new(()), online: AtomicBool::new(true), on_tokens })
    }
    pub fn acc(&self) -> Account { self.account.read().unwrap().clone() }
    /// Fetches a picture from anywhere on the web (cover choices), without sending the sign-in.
    pub fn picture(&self, url: &str) -> Res<Vec<u8>> { if url.starts_with('/') { return self.bytes(url, 20 << 20) } self.agent.get(url).call().map_err(classify)?.body_mut().with_config().limit(20 << 20).read_to_vec().map_err(classify) }
    pub fn is_online(&self) -> bool { self.online.load(Ordering::Relaxed) }

    fn refresh(&self, used: &str) -> Res<()> {
        let _g = self.refresh_lock.lock().unwrap();
        let acc = self.acc();
        // Another thread already refreshed while this one waited.
        if acc.access != used { return Ok(()) }
        if acc.refresh.is_empty() { self.signed_out.store(true, Ordering::Relaxed); return Err(Err::SignedOut) }
        let mut r = self.agent.post(format!("{}/auth/refresh", acc.server)).header("x-refresh-token", &acc.refresh);
        for (k, v) in &acc.headers { r = r.header(k, v) }
        let mut x = r.send_empty().map_err(|e| self.net(e))?;
        match x.status().as_u16() {
            200 => {}
            401 | 403 => { self.signed_out.store(true, Ordering::Relaxed); return Err(Err::SignedOut) }
            c => return Err(Err::Http(c, String::new())),
        }
        let v: Value = x.body_mut().with_config().limit(64 << 20).read_json().map_err(classify)?;
        let mut acc = acc;
        from_login(&mut acc, &v)?;
        // The old refresh token is dead now, so the new one must reach the disk before anything else.
        (self.on_tokens)(&acc);
        *self.account.write().unwrap() = acc;
        Ok(())
    }
    fn net(&self, e: ureq::Error) -> Err { let e = classify(e); if matches!(e, Err::Offline(_)) { self.online.store(false, Ordering::Relaxed) } e }

    fn send(&self, method: &str, path: &str, body: Option<&Value>, range: Option<(u64, u64)>, streaming: bool) -> Res<ureq::http::Response<ureq::Body>> {
        let mut tried = false;
        loop {
            let acc = self.acc();
            let url = format!("{}{}", acc.server, path);
            let mut b = ureq::http::Request::builder().method(method).uri(&url).header("Authorization", format!("Bearer {}", acc.access));
            for (k, v) in &acc.headers { b = b.header(k, v) }
            // These need to know which sign-in is this phone's own.
            if path.starts_with("/api/me/password") || path.starts_with("/api/me/sessions") { b = b.header("x-refresh-token", &acc.refresh) }
            if let Some((a, z)) = range { b = b.header("Range", if z == u64::MAX { format!("bytes={a}-") } else { format!("bytes={a}-{z}") }) }
            let ag = if streaming { &self.stream } else { &self.agent };
            let sent = match body {
                Some(v) => ag.run(b.header("Content-Type", "application/json").body(serde_json::to_vec(v).unwrap()).map_err(|e| Err::Bad(e.to_string()))?),
                None if matches!(method, "POST" | "PATCH") => ag.run(b.header("Content-Length", "0").body(Vec::<u8>::new()).map_err(|e| Err::Bad(e.to_string()))?),
                None => ag.run(b.body(()).map_err(|e| Err::Bad(e.to_string()))?),
            };
            let mut x = sent.map_err(|e| self.net(e))?;
            self.online.store(true, Ordering::Relaxed);
            if let Some(d) = x.headers().get("date").and_then(|d| d.to_str().ok()).and_then(http_date) {
                let skew = d - local_ms();
                // Whole-second header precision and latency make small differences meaningless.
                CLOCK_SKEW_MS.store(if skew.abs() > 5000 { skew } else { 0 }, Ordering::Relaxed);
            }
            match x.status().as_u16() {
                200..=299 => return Ok(x),
                401 if !tried => { drop(x); tried = true; self.refresh(&acc.access)? }
                401 => { self.signed_out.store(true, Ordering::Relaxed); return Err(Err::SignedOut) }
                c => { let t = x.body_mut().with_config().limit(1 << 20).read_to_string().unwrap_or_default(); let m = serde_json::from_str::<Value>(&t).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or(t); return Err(Err::Http(c, m)) }
            }
        }
    }
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Res<Value> {
        let mut x = self.send(method, path, body, None, false)?;
        let b = x.body_mut().with_config().limit(256 << 20).read_to_vec().map_err(|e| self.net(e))?;
        Ok(serde_json::from_slice(&b).unwrap_or(Value::Null))
    }
    pub fn get(&self, path: &str) -> Res<Value> { self.call("GET", path, None) }
    pub fn post(&self, path: &str, v: Value) -> Res<Value> { self.call("POST", path, Some(&v)) }
    pub fn patch(&self, path: &str, v: Value) -> Res<Value> { self.call("PATCH", path, Some(&v)) }
    pub fn delete(&self, path: &str) -> Res<Value> { self.call("DELETE", path, None) }
    pub fn bytes(&self, path: &str, max: u64) -> Res<Vec<u8>> {
        self.send("GET", path, None, None, false)?.body_mut().with_config().limit(max).read_to_vec().map_err(|e| self.net(e))
    }
    /// Opens a byte range; returns the reader, the first byte's offset and the full file length.
    pub fn open_range(&self, path: &str, from: u64, to: u64) -> Res<(ureq::BodyReader<'static>, u64, u64)> {
        let x = self.send("GET", path, None, Some((from, to)), true)?;
        let len = x.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let (start, total) = match x.headers().get("content-range").and_then(|v| v.to_str().ok()) {
            Some(r) => {
                let r = r.trim_start_matches("bytes ");
                (r.split('-').next().and_then(|v| v.parse().ok()).unwrap_or(from), r.rsplit('/').next().and_then(|v| v.parse().ok()).unwrap_or(from + len))
            }
            None => (0, len),
        };
        Ok((x.into_body().into_with_config().limit(u64::MAX).reader(), start, total))
    }

    /// Sends files as a web form. `sent` counts bytes as they go; setting `stop` gives up.
    pub fn upload(&self, path: &str, fields: &[(&str, String)], files: &[(String, std::path::PathBuf)], sent: Arc<std::sync::atomic::AtomicU64>, stop: Arc<AtomicBool>) -> Res<Value> {
        use std::io::{Cursor, Read};
        // A long upload can't be replayed, so make sure the sign-in is fresh before starting it.
        self.me()?;
        let io = |e: std::io::Error| Err::Bad(format!("Couldn't read the file ({e})."));
        let mark = format!("rustyaudiobooks-{}", uuid());
        let (mut parts, mut len): (Vec<Box<dyn Read + Send>>, u64) = (vec![], 0);
        let mut add = |t: String| { len += t.len() as u64; Box::new(Cursor::new(t.into_bytes())) as Box<dyn Read + Send> };
        for (k, v) in fields { parts.push(add(format!("--{mark}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"))) }
        let mut extra = 0;
        for (i, (k, p)) in files.iter().enumerate() {
            let name = p.file_name().map(|n| n.to_string_lossy().replace(['"', '\r', '\n'], "'")).unwrap_or_default(); let k = if k.is_empty() { i.to_string() } else { k.clone() };
            parts.push(add(format!("--{mark}\r\nContent-Disposition: form-data; name=\"{k}\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n")));
            let f = std::fs::File::open(p).map_err(io)?; let n = f.metadata().map_err(io)?.len(); extra += n; parts.push(Box::new(f.take(n))); parts.push(add("\r\n".into()));
        }
        parts.push(add(format!("--{mark}--\r\n"))); let len = len + extra;
        struct All { v: std::collections::VecDeque<Box<dyn Read + Send>>, sent: Arc<std::sync::atomic::AtomicU64>, stop: Arc<AtomicBool> }
        impl Read for All { fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> { if self.stop.load(Ordering::Relaxed) { return Err(std::io::Error::other("cancelled")) } while let Some(r) = self.v.front_mut() { let n = r.read(b)?; if n > 0 { self.sent.fetch_add(n as u64, Ordering::Relaxed); return Ok(n) } self.v.pop_front(); } Ok(0) } }
        let acc = self.acc();
        // Copying a large book into place can take the server minutes after the last byte arrives.
        let mut r = self.stream.post(format!("{}{path}", acc.server)).config().timeout_recv_response(Some(Duration::from_secs(900))).timeout_per_read(Some(Duration::from_secs(900))).build().header("Authorization", format!("Bearer {}", acc.access)).header("Content-Type", format!("multipart/form-data; boundary={mark}")).header("Content-Length", len.to_string());
        for (k, v) in &acc.headers { r = r.header(k, v) }
        let mut x = r.send(ureq::SendBody::from_owned_reader(All { v: parts.into(), sent, stop: stop.clone() })).map_err(|e| if stop.load(Ordering::Relaxed) { Err::Bad("Upload stopped.".into()) } else { self.net(e) })?;
        let (c, t) = (x.status().as_u16(), x.body_mut().read_to_string().unwrap_or_default());
        if !(200..300).contains(&c) { return Err(Err::Http(c, serde_json::from_str::<Value>(&t).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or(t))) }
        Ok(serde_json::from_str(&t).unwrap_or(Value::Null))
    }
    /// Streams a file from the server to the phone.
    pub fn save(&self, path: &str, to: &std::path::Path, seen: &dyn Fn(u64, u64)) -> Res<()> {
        use std::io::{Read, Write};
        let (mut r, _, total) = self.open_range(path, 0, u64::MAX)?;
        let tmp = to.with_extension("part"); let io = |e: std::io::Error| Err::Bad(if e.kind() == std::io::ErrorKind::StorageFull { crate::util::dev("Your phone is out of storage. Free some space, then try again.") } else { format!("Couldn't save the file ({e}).") });
        let mut f = std::fs::File::create(&tmp).map_err(io)?; let (mut b, mut at) = (vec![0u8; 128 * 1024], 0u64);
        loop { let n = r.read(&mut b).map_err(|e| Err::Offline(e.to_string()))?; if n == 0 { break } f.write_all(&b[..n]).map_err(io)?; at += n as u64; seen(at, total) }
        if total > 0 && at < total { return Err(Err::Offline("cut short".into())) }
        f.sync_all().map_err(io)?; std::fs::rename(&tmp, to).map_err(io)
    }

    /// Changing the password ends every other sign-in, and gives this one new keys.
    pub fn change_password(&self, old: &str, new: &str) -> Res<()> {
        let v = self.patch("/api/me/password", json!({"password": old, "newPassword": new}))?;
        if let Some(e) = v["error"].as_str() { return Err(Err::Bad(e.into())) }
        let u = if v["user"].is_object() { &v["user"] } else { &v };
        if let (Some(a), Some(r)) = (u["accessToken"].as_str(), u["refreshToken"].as_str()) { let mut acc = self.acc(); acc.access = a.into(); acc.refresh = r.into(); (self.on_tokens)(&acc); *self.account.write().unwrap() = acc; }
        Ok(())
    }

    // ---- libraries -------------------------------------------------------------------------
    pub fn libraries(&self) -> Res<Vec<Library>> { Ok(self.get("/api/libraries")?["libraries"].as_array().into_iter().flatten().map(Library::parse).collect()) }
    pub fn items(&self, lib: &str) -> Res<Vec<Lite>> {
        let mut out = vec![];
        // In pages, so a huge library never needs one huge JSON tree in memory.
        for page in 0.. {
            let v = self.get(&format!("/api/libraries/{lib}/items?limit=500&page={page}&minified=1&sort=addedAt&desc=1"))?;
            let n = v["results"].as_array().map(|a| a.len()).unwrap_or(0);
            out.extend(v["results"].as_array().into_iter().flatten().map(Lite::parse));
            if n < 500 || out.len() as u64 >= v["total"].as_u64().unwrap_or(0) { break }
        }
        Ok(out)
    }
    /// Home shelves as (label, item ids). Podcast shelves carry episodes as "item-episode".
    pub fn shelves(&self, lib: &str) -> Res<Vec<Shelf>> {
        Ok(self.get(&format!("/api/libraries/{lib}/personalized?limit=12"))?.as_array().into_iter().flatten().map(|s| {
            let kind = s["type"].as_str().unwrap_or("");
            Shelf { id: s["id"].as_str().unwrap_or("").into(), label: s["label"].as_str().unwrap_or("").into(), kind: kind.into(),
                items: s["entities"].as_array().into_iter().flatten().map(|e| match kind {
                    "episode" => (e["id"].as_str().unwrap_or("").into(), e["recentEpisode"]["id"].as_str().unwrap_or("").into(), e["recentEpisode"]["title"].as_str().unwrap_or("").into()),
                    _ => (e["id"].as_str().unwrap_or("").into(), String::new(), e["name"].as_str().unwrap_or("").into()),
                }).collect() }
        }).collect())
    }
    pub fn item(&self, id: &str) -> Res<Item> { Ok(Item::parse(&self.get(&format!("/api/items/{id}?expanded=1"))?)) }
    pub fn me(&self) -> Res<Value> { self.get("/api/me") }
    pub fn progress(&self, item: &str, ep: &str) -> Res<Option<Progress>> {
        let p = if ep.is_empty() { format!("/api/me/progress/{item}") } else { format!("/api/me/progress/{item}/{ep}") };
        match self.get(&p) { Ok(v) => Ok(Some(Progress::parse(&v))), Err(Err::Http(404, _)) => Ok(None), Err(e) => Err(e) }
    }
    pub fn set_finished(&self, item: &str, ep: &str, done: bool, duration: f64) -> Res<()> {
        let p = if ep.is_empty() { format!("/api/me/progress/{item}") } else { format!("/api/me/progress/{item}/{ep}") };
        self.patch(&p, json!({"isFinished": done, "duration": duration})).map(|_| ())
    }

    pub fn set_place(&self, item: &str, ep: &str, time: f64, dur: f64) -> Res<()> {
        let p = if ep.is_empty() { format!("/api/me/progress/{item}") } else { format!("/api/me/progress/{item}/{ep}") };
        self.patch(&p, json!({"currentTime": time, "duration": dur, "progress": if dur > 0. { time / dur } else { 0. }})).map(|_| ())
    }

    // ---- metadata --------------------------------------------------------------------------
    pub fn providers(&self) -> Res<Vec<(String, String)>> {
        Ok(self.get("/api/search/providers")?["providers"]["books"].as_array().into_iter().flatten().filter_map(|p| Some((p["value"].as_str()?.to_string(), p["text"].as_str()?.to_string()))).collect())
    }
    pub fn search_match(&self, item: &str, provider: &str, title: &str, author: &str) -> Res<Vec<Match>> {
        Ok(self.get(&format!("/api/search/books?provider={}&title={}&author={}&id={item}", esc(provider), esc(title), esc(author)))?.as_array().into_iter().flatten().map(Match::parse).collect())
    }
    pub fn apply_match(&self, item: &str, m: &Match, p: &Pick) -> Res<Item> { self.update_media(item, m.payload(p)) }
    pub fn update_media(&self, item: &str, body: Value) -> Res<Item> {
        self.patch(&format!("/api/items/{item}/media"), body)?;
        self.item(item)
    }
    pub fn quick_match(&self, items: &[String], provider: &str, overwrite: bool) -> Res<()> {
        self.post("/api/items/batch/quickmatch", json!({"libraryItemIds": items, "options": {"provider": provider, "overrideDetails": overwrite, "overrideCover": overwrite}})).map(|_| ())
    }
    pub fn covers(&self, provider: &str, title: &str, author: &str) -> Res<Vec<String>> {
        Ok(self.get(&format!("/api/search/covers?provider={}&title={}&author={}", esc(provider), esc(title), esc(author)))?["results"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect())
    }
    pub fn set_cover(&self, item: &str, url: &str) -> Res<()> { self.post(&format!("/api/items/{item}/cover"), json!({"url": url})).map(|_| ()) }
    /// Chapter names and times from Audible for an ASIN: (chapters, Audible's runtime in seconds)
    pub fn find_chapters(&self, asin: &str, region: &str) -> Res<(Vec<Chapter>, f64)> {
        let v = self.get(&format!("/api/search/chapters?asin={}&region={}", esc(asin), esc(region)))?;
        if let Some(e) = v["error"].as_str() { return Err(Err::Bad(format!("{e}."))) }
        let ch: Vec<Chapter> = v["chapters"].as_array().into_iter().flatten().map(|c| { let st = c["startOffsetMs"].as_f64().map(|x| x / 1000.).or(c["startOffsetSec"].as_f64()).unwrap_or(0.); Chapter { start: st, end: st + c["lengthMs"].as_f64().unwrap_or(0.) / 1000., title: c["title"].as_str().unwrap_or("").into() } }).collect();
        if ch.is_empty() { return Err(Err::Bad("Audible has no chapters for that ASIN.".into())) }
        Ok((ch, v["runtimeLengthMs"].as_f64().map(|x| x / 1000.).or(v["runtimeLengthSec"].as_f64()).unwrap_or(0.)))
    }
    pub fn set_chapters(&self, item: &str, ch: &[Chapter]) -> Res<()> {
        self.post(&format!("/api/items/{item}/chapters"), json!({"chapters": ch.iter().enumerate().map(|(i, c)| json!({"id": i, "start": c.start, "end": c.end, "title": c.title})).collect::<Vec<_>>()})).map(|_| ())
    }
    /// Writes the server's metadata into the audio files' own tags, keeping a backup.
    pub fn embed_tags(&self, item: &str) -> Res<()> { self.call("POST", &format!("/api/tools/item/{item}/embed-metadata?forceEmbedChapters=1&backup=1"), None).map(|_| ()) }
    pub fn embed_running(&self, item: &str) -> Res<bool> {
        let v = self.get("/api/tasks?include=queue")?;
        let q = v["queuedTaskData"]["embedMetadata"].as_array().is_some_and(|a| a.iter().any(|t| t["libraryItemId"] == item));
        Ok(q || v["tasks"].as_array().into_iter().flatten().any(|t| t["data"]["libraryItemId"] == item && t["isFinished"] != true))
    }

    // ---- lists -----------------------------------------------------------------------------
    pub fn groups(&self, lib: &str, playlists: bool) -> Res<Vec<Group>> {
        let k = if playlists { "playlists" } else { "collections" };
        Ok(self.get(&format!("/api/libraries/{lib}/{k}?limit=0"))?["results"].as_array().into_iter().flatten().map(|g| Group {
            id: g["id"].as_str().unwrap_or("").into(), name: g["name"].as_str().unwrap_or("").into(), playlist: playlists,
            items: if playlists { g["items"].as_array().into_iter().flatten().map(|i| (i["libraryItemId"].as_str().unwrap_or("").to_string(), i["episodeId"].as_str().unwrap_or("").to_string())).collect() } else { g["books"].as_array().into_iter().flatten().map(|b| (b["id"].as_str().unwrap_or("").to_string(), String::new())).collect() },
        }).collect())
    }
    pub fn create_group(&self, lib: &str, name: &str, playlist: bool, item: &str) -> Res<()> {
        if playlist { self.post("/api/playlists", json!({"libraryId": lib, "name": name, "items": [{"libraryItemId": item}]})) } else { self.post("/api/collections", json!({"libraryId": lib, "name": name, "books": [item]})) }.map(|_| ())
    }
    pub fn add_to_group(&self, g: &Group, item: &str) -> Res<()> {
        if g.playlist { self.post(&format!("/api/playlists/{}/item", g.id), json!({"libraryItemId": item})) } else { self.post(&format!("/api/collections/{}/book", g.id), json!({"id": item})) }.map(|_| ())
    }
    pub fn remove_from_group(&self, g: &Group, item: &str) -> Res<()> {
        self.delete(&if g.playlist { format!("/api/playlists/{}/item/{item}", g.id) } else { format!("/api/collections/{}/book/{item}", g.id) }).map(|_| ())
    }
    pub fn delete_group(&self, g: &Group) -> Res<()> { self.delete(&format!("/api/{}/{}", if g.playlist { "playlists" } else { "collections" }, g.id)).map(|_| ()) }
    pub fn add_bookmark(&self, b: &Bookmark) -> Res<()> { self.post(&format!("/api/me/item/{}/bookmark", b.item), json!({"time": b.time, "title": b.title})).map(|_| ()) }
    pub fn del_bookmark(&self, b: &Bookmark) -> Res<()> { match self.delete(&format!("/api/me/item/{}/bookmark/{}", b.item, b.time)) { Ok(_) | Err(Err::Http(404, _)) => Ok(()), Err(e) => Err(e) } }
    pub fn stats(&self) -> Res<Value> { self.get("/api/me/listening-stats") }
    pub fn sessions(&self, page: u32) -> Res<Value> { self.get(&format!("/api/me/listening-sessions?itemsPerPage=30&page={page}")) }
    pub fn scan(&self, lib: &str) -> Res<()> { self.call("POST", &format!("/api/libraries/{lib}/scan"), None).map(|_| ()) }
    pub fn logout(&self) { let a = self.acc(); let mut r = self.agent.post(format!("{}/logout", a.server)).header("x-refresh-token", &a.refresh); for (k, v) in &a.headers { r = r.header(k, v) } let _ = r.send_empty(); }

    /// Hands one stretch of listening to the server. The same call serves live playback and
    /// anything recorded offline, so there is only one sync path to get right.
    pub fn sync_session(&self, s: &Session, device: &Value) -> Res<()> {
        let d = civil(s.started);
        self.post("/api/session/local", json!({
            "id": s.id, "userId": self.acc().user_id, "libraryId": s.library, "libraryItemId": s.item,
            "bookId": if s.episode.is_empty() { json!(s.book) } else { Value::Null }, "episodeId": if s.episode.is_empty() { Value::Null } else { json!(s.episode) },
            "mediaType": if s.episode.is_empty() { "book" } else { "podcast" }, "displayTitle": s.title, "displayAuthor": s.author, "duration": s.duration,
            "playMethod": 3, "mediaPlayer": "RustyAudiobooks", "deviceInfo": device, "date": ymd(s.started), "dayOfWeek": DAYS[d.3],
            "timeListening": s.listened.round(), "startTime": s.start_time, "currentTime": s.time, "startedAt": s.started, "updatedAt": s.updated,
        })).map(|_| ())
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf { pub id: String, pub label: String, pub kind: String, pub items: Vec<(String, String, String)> }
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Group { pub id: String, pub name: String, pub playlist: bool, pub items: Vec<(String, String)> }

/// "Wed, 23 Dec 2026 07:59:35 GMT" to ms
fn http_date(s: &str) -> Option<i64> {
    let p: Vec<&str> = s.split_whitespace().collect();
    let (d, y): (i64, i64) = (p.get(1)?.parse().ok()?, p.get(3)?.parse().ok()?);
    let m = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|x| x == p.get(2).unwrap())? as i64 + 1;
    let t: Vec<i64> = p.get(4)?.split(':').filter_map(|x| x.parse().ok()).collect();
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    Some((days * 86400 + t.first()? * 3600 + t.get(1)? * 60 + t.get(2)?) * 1000)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() { assert_eq!(http_date("Wed, 23 Dec 2026 07:59:35 GMT"), Some(1798012775000)); }
    #[test]
    fn urls() {
        assert_eq!(candidates("192.168.1.5:13378/"), ["http://192.168.1.5:13378", "https://192.168.1.5:13378"]);
        assert_eq!(candidates("100.90.1.2:13378")[0], "http://100.90.1.2:13378");
        assert_eq!(candidates("abs.example.com")[0], "https://abs.example.com");
        assert_eq!(candidates("https://x.y/audiobookshelf/login"), ["https://x.y/audiobookshelf"]);
    }
    #[test]
    fn series() { assert_eq!(parse_series("A #1, B"), [("A".to_string(), "1".to_string()), ("B".to_string(), String::new())]); }
}
