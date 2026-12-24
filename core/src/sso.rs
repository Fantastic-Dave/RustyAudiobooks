//! Single sign-on: the server's own mobile OpenID flow, with the sign-in itself done in a browser.
use crate::api::{self, Account, Err as ApiErr, Res, ServerInfo};
use crate::util::esc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const RETURN: &str = "audiobookshelf://oauth";
/// Kept on disk while the browser is open, because Android may close the app meanwhile.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pending { pub server: String, pub version: String, pub headers: Vec<(String, String)>, pub insecure: bool, verifier: String, state: String, cookies: String }

fn b64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut o = String::new();
    for c in b.chunks(3) { let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32; for i in 0..=c.len() { o.push(A[(n >> (18 - 6 * i) & 63) as usize] as char) } }
    o
}
fn random() -> String { let u = |_| crate::util::uuid().replace('-', ""); (0..2).map(u).collect() }
fn cookies<B>(r: &ureq::http::Response<B>, old: &str) -> String {
    let mut v: Vec<(String, String)> = old.split("; ").filter_map(|c| c.split_once('=')).map(|(a, b)| (a.into(), b.into())).collect();
    for c in r.headers().get_all("set-cookie") { if let Some((k, x)) = c.to_str().ok().and_then(|c| c.split(';').next()?.split_once('=')) { v.retain(|p| p.0 != k); v.push((k.into(), x.into())) } }
    v.iter().map(|(a, b)| format!("{a}={b}")).collect::<Vec<_>>().join("; ")
}
/// Returns the page to open in a browser.
pub fn begin(info: &ServerInfo, headers: Vec<(String, String)>, insecure: bool) -> Res<(String, Pending)> {
    let (verifier, state) = (random(), random());
    let url = format!("{}/auth/openid?code_challenge={}&code_challenge_method=S256&redirect_uri={}&client_id=Audiobookshelf-App&response_type=code&state={state}", info.url, b64(&Sha256::digest(verifier.as_bytes())), esc(RETURN));
    let mut r = api::agent(insecure, false).get(&url).config().max_redirects(0).max_redirects_will_error(false).build();
    for (k, v) in &headers { r = r.header(k, v) }
    let mut x = r.call().map_err(api::classify)?;
    if !x.status().is_redirection() {
        let t = x.body_mut().read_to_string().unwrap_or_default();
        return Err(ApiErr::Bad(if t.contains("redirect_uri") { format!("The server doesn't allow sign-in from this app. In its authentication settings, add {RETURN} to the mobile redirect addresses.") } else if t.is_empty() || t.contains('<') { "The server couldn't start single sign-on.".into() } else { t }));
    }
    let to = x.headers().get("location").and_then(|l| l.to_str().ok()).ok_or(ApiErr::Bad("The server couldn't start single sign-on.".into()))?.to_string();
    let cookies = cookies(&x, "");
    Ok((to, Pending { server: info.url.clone(), version: info.version.clone(), headers, insecure, verifier, state, cookies }))
}
/// Finishes with the address the browser came back to.
pub fn finish(p: &Pending, back: &str) -> Res<(Account, serde_json::Value)> {
    let q = back.split_once('?').map_or("", |x| x.1).split('#').next().unwrap_or("");
    let get = |k: &str| q.split('&').filter_map(|x| x.split_once('=')).find(|x| x.0 == k).map(|x| x.1).unwrap_or("");
    let (code, state) = (get("code"), get("state"));
    if code.is_empty() || code == "undefined" { return Err(ApiErr::Bad("Sign-in was cancelled.".into())) }
    if state != p.state { return Err(ApiErr::Bad("That sign-in doesn't belong to this app. Try again.".into())) }
    let mut r = api::agent(p.insecure, false).get(format!("{}/auth/openid/callback?state={state}&code={code}&code_verifier={}", p.server, p.verifier)).header("Cookie", &p.cookies).header("x-return-tokens", "true").config().max_redirects(0).max_redirects_will_error(false).build();
    for (k, v) in &p.headers { r = r.header(k, v) }
    let mut x = r.call().map_err(api::classify)?;
    match x.status().as_u16() { 200 => (), 401 => return Err(ApiErr::Bad("Your sign-in worked, but this server has no account for you. Ask whoever runs it to add or link one.".into())), c => { let t = x.body_mut().read_to_string().unwrap_or_default(); return Err(if (300..400).contains(&c) { ApiErr::Bad("The server refused the sign-in.".into()) } else { ApiErr::Http(c, t) }) } }
    let v: serde_json::Value = x.body_mut().with_config().limit(64 << 20).read_json().map_err(api::classify)?;
    let mut a = Account { server: p.server.clone(), version: p.version.clone(), headers: p.headers.clone(), insecure: p.insecure, ..Default::default() };
    api::from_login(&mut a, &v)?;
    Ok((a, v))
}
#[cfg(test)]
mod tests { #[test] fn pkce() { use sha2::Digest; assert_eq!(super::b64(&sha2::Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"); } }
