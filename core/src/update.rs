//! Updates from GitHub releases. Nothing here runs unless the person has turned it on in Settings.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, path::Path, sync::{OnceLock, atomic::{AtomicU32, Ordering}}};

pub const REPO: &str = "Fantastic-Dave/RustyAudiobooks";
/// Tests point this at a stand-in: (address of the latest release, start of every allowed download address).
pub static STAND_IN: OnceLock<(String, String)> = OnceLock::new();
/// The name of the file this system installs.
pub static FILE: OnceLock<&str> = OnceLock::new();
fn places() -> (String, String) { STAND_IN.get().cloned().unwrap_or_else(|| (format!("https://api.github.com/repos/{REPO}/releases/latest"), format!("https://github.com/{REPO}/releases/download/"))) }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Update { pub version: String, pub notes: String, pub url: String, pub size: u64, pub sha256: String }

fn number(v: &str) -> Vec<u32> { v.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next().unwrap_or("").split('.').map(|x| x.parse().unwrap_or(0)).chain([0, 0, 0]).take(3).collect() }
pub fn newer(a: &str, than: &str) -> bool { number(a) > number(than) }

/// The newest release, if it's newer than `have`.
pub fn check(have: &str) -> Result<Option<Update>, String> {
    let (at, _) = places();
    let mut r = crate::api::agent(false, false).get(&at).header("Accept", "application/vnd.github+json").call().map_err(|_| "GitHub can't be reached right now.".to_string())?;
    match r.status().as_u16() { 200 => (), 404 => return Ok(None), 403 | 429 => return Err("GitHub is limiting requests. Try again in an hour.".into()), c => return Err(format!("GitHub answered with error {c}.")) }
    let v: Value = serde_json::from_str(&r.body_mut().with_config().limit(4 << 20).read_to_string().map_err(|e| e.to_string())?).map_err(|_| "GitHub's answer couldn't be read.".to_string())?;
    Ok(parse(&v).filter(|u| newer(&u.version, have)))
}
fn parse(v: &Value) -> Option<Update> { parse_for(v, FILE.get().copied().unwrap_or("RustyAudiobooks.apk")) }
fn parse_for(v: &Value, file: &str) -> Option<Update> {
    if v["draft"] == true || v["prerelease"] == true { return None }
    let a = v["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(|n| n == file))?;
    let url = a["browser_download_url"].as_str()?.to_string();
    if !url.starts_with(&places().1) { return None }
    Some(Update { version: v["tag_name"].as_str()?.trim_start_matches('v').into(), notes: v["body"].as_str().unwrap_or("").replace('\r', "").trim().into(), url, size: a["size"].as_u64().unwrap_or(0), sha256: a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or("").to_lowercase() })
}
/// Saves the update to `to`, and only leaves it there if it is exactly what GitHub says it published.
pub fn fetch(u: &Update, to: &Path, percent: &AtomicU32) -> Result<(), String> {
    let r = get(u, to, percent);
    if r.is_err() { let _ = std::fs::remove_file(to); }
    r
}
fn get(u: &Update, to: &Path, percent: &AtomicU32) -> Result<(), String> {
    let lost = |_| "The download stopped. Try again when the connection is better.".to_string(); let disk = |e: std::io::Error| format!("The update couldn't be saved ({e}).");
    let mut r = crate::api::agent(false, true).get(&u.url).call().map_err(|_| "GitHub can't be reached right now.".to_string())?;
    if r.status().as_u16() != 200 { return Err(format!("GitHub answered with error {}.", r.status().as_u16())) }
    let mut f = std::fs::File::create(to).map_err(disk)?; let (mut h, mut at, mut b) = (Sha256::new(), 0u64, vec![0u8; 64 << 10]);
    let mut body = r.body_mut().as_reader();
    loop {
        let n = body.read(&mut b).map_err(lost)?; if n == 0 { break }
        at += n as u64; if u.size > 0 && at > u.size { break }
        h.update(&b[..n]); f.write_all(&b[..n]).map_err(disk)?;
        percent.store((at * 100 / u.size.max(at)) as u32, Ordering::Relaxed);
    }
    f.sync_all().map_err(disk)?;
    let got: String = h.finalize().iter().map(|x| format!("{x:02x}")).collect();
    if (u.size > 0 && at != u.size) || (!u.sha256.is_empty() && got != u.sha256) { return Err("The download didn't match what was published, so it was thrown away.".into()) }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn right_file() {
        let a = |n: &str| serde_json::json!({"name": n, "size": 5, "browser_download_url": format!("https://github.com/{REPO}/releases/download/v9.0.0/{n}")});
        let v = serde_json::json!({"tag_name": "v9.0.0", "assets": [a("RustyAudiobooks-Linux-arm64.deb"), a("RustyAudiobooks-Linux.deb"), a("RustyAudiobooks-Setup-arm64.exe"), a("RustyAudiobooks-Setup.exe"), a("RustyAudiobooks.apk")]});
        assert!(parse(&v).unwrap().url.ends_with("/RustyAudiobooks.apk")); assert!(parse_for(&v, "RustyAudiobooks-Linux.deb").unwrap().url.ends_with("/RustyAudiobooks-Linux.deb"));
    }
    #[test] fn versions() { assert!(newer("v0.3.1", "0.3.0") && newer("0.10.0", "0.9.9") && newer("1.0", "0.99.0")); assert!(!newer("0.3.0", "0.3.0") && !newer("0.2.9", "0.3.0") && !newer("rubbish", "0.3.0")); }
    #[test] fn only_our_downloads() {
        let rel = |u: &str| serde_json::json!({"tag_name": "v9.0.0", "body": "x", "assets": [{"name": "RustyAudiobooks.apk", "size": 5, "browser_download_url": u, "digest": "sha256:AB"}]});
        assert!(parse(&rel("https://github.com/Fantastic-Dave/RustyAudiobooks/releases/download/v9.0.0/a.apk")).is_some_and(|u| u.sha256 == "ab" && u.version == "9.0.0"));
        assert!(parse(&rel("https://example.com/a.apk")).is_none() && parse(&rel("https://github.com/someone/else/releases/download/v9/a.apk")).is_none());
        let mut p = rel("https://github.com/Fantastic-Dave/RustyAudiobooks/releases/download/v9.0.0/a.apk"); p["prerelease"] = true.into(); assert!(parse(&p).is_none());
    }
}
