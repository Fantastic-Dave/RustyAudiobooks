//! Hears about changes from the server as they happen, over its Socket.IO connection.
use crate::api::Account;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::{Message, client::IntoClientRequest};

trait Pipe: Read + Write + Send {}
impl<T: Read + Write + Send> Pipe for T {}
#[derive(Debug)] struct Trusting(Arc<rustls::crypto::CryptoProvider>);
impl rustls::client::danger::ServerCertVerifier for Trusting {
    fn verify_server_cert(&self, _: &rustls::pki_types::CertificateDer, _: &[rustls::pki_types::CertificateDer], _: &rustls::pki_types::ServerName, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> { Ok(rustls::client::danger::ServerCertVerified::assertion()) }
    fn verify_tls12_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> { rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms) }
    fn verify_tls13_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> { rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms) }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> { self.0.signature_verification_algorithms.supported_schemes() }
}
#[allow(deprecated)]
fn pipe(tls: bool, host: &str, port: u16, insecure: bool) -> Result<Box<dyn Pipe>, String> {
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let addrs = (host.trim_matches(['[', ']']), port).to_socket_addrs().map_err(|x| e(&x))?;
    let mut last = "No address".to_string(); let mut s = None;
    for a in addrs { match TcpStream::connect_timeout(&a, Duration::from_secs(8)) { Ok(x) => { s = Some(x); break } Err(x) => last = x.to_string() } }
    let s = s.ok_or(last)?;
    s.set_read_timeout(Some(Duration::from_secs(1))).ok(); s.set_write_timeout(Some(Duration::from_secs(10))).ok(); s.set_nodelay(true).ok();
    if !tls { return Ok(Box::new(s)) }
    let p = Arc::new(rustls::crypto::ring::default_provider());
    let b = rustls::ClientConfig::builder_with_provider(p.clone()).with_safe_default_protocol_versions().map_err(|x| e(&x))?;
    let c = if insecure { b.dangerous().with_custom_certificate_verifier(Arc::new(Trusting(p))).with_no_client_auth() } else { b.with_root_certificates(rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }).with_no_client_auth() };
    let name = rustls::pki_types::ServerName::try_from(host.trim_matches(['[', ']']).to_string()).map_err(|x| e(&x))?;
    Ok(Box::new(rustls::StreamOwned::new(rustls::ClientConnection::new(Arc::new(c), name).map_err(|x| e(&x))?, s)))
}
/// Stays connected until `go_on` says stop or the line drops, handing every event to `on`.
pub fn listen(acc: &Account, go_on: &dyn Fn() -> bool, on: &mut dyn FnMut(&str, Value)) -> Result<(), String> {
    let (scheme, rest) = acc.server.split_once("://").ok_or("bad address")?;
    let tls = scheme.eq_ignore_ascii_case("https"); let (hp, path) = rest.split_once('/').map_or((rest, String::new()), |(a, b)| (a, format!("/{b}")));
    let (host, port) = match hp.rsplit_once(':') { Some((h, p)) if !p.contains(']') => (h, p.parse().map_err(|_| "bad port")?), _ => (hp, if tls { 443 } else { 80 }) };
    let mut last = String::new();
    // A server behind a base path answers under that path; older setups answer at the root.
    for base in if path.is_empty() { vec![String::new()] } else { vec![path, String::new()] } {
        let mut r = format!("{}://{hp}{base}/socket.io/?EIO=4&transport=websocket", if tls { "wss" } else { "ws" }).into_client_request().map_err(|e| e.to_string())?;
        for (k, v) in &acc.headers { if let (Ok(k), Ok(v)) = (k.parse::<tungstenite::http::HeaderName>(), v.parse()) { r.headers_mut().insert(k, v); } }
        // The handshake may need longer than the one-second reads used afterwards.
        let (mut hs, t0) = (tungstenite::client::client(r, pipe(tls, host, port, acc.insecure)?), Instant::now());
        let mut ws = loop { match hs { Ok((w, _)) => break Some(w), Err(tungstenite::HandshakeError::Interrupted(m)) if t0.elapsed() < Duration::from_secs(12) && go_on() => hs = m.handshake(), Err(e) => { last = e.to_string(); break None } } };
        let Some(ws) = &mut ws else { continue };
        let say = |ws: &mut tungstenite::WebSocket<Box<dyn Pipe>>, t: String| ws.send(Message::text(t)).map_err(|e| e.to_string());
        let mut heard = Instant::now();
        while go_on() {
            match ws.read() {
                Ok(Message::Text(t)) => {
                    heard = Instant::now(); let t = t.as_str();
                    if t.starts_with('0') { say(ws, "40".into())? } else if t == "2" { say(ws, "3".into())? } else if t.starts_with("40") { say(ws, format!("42{}", serde_json::json!(["auth", acc.access])))? }
                    else if let Some(j) = t.strip_prefix("42") && let Ok(Value::Array(mut a)) = serde_json::from_str(j) && !a.is_empty() { let n = a.remove(0); let p = if a.is_empty() { Value::Null } else { a.remove(0) }; if n == "auth_failed" { return Err("auth".into()) } on(n.as_str().unwrap_or(""), p) }
                    else if t.starts_with('1') || t.starts_with("41") || t.starts_with("44") { return Err("closed".into()) }
                }
                Ok(Message::Close(_)) => return Err("closed".into()), Ok(_) => heard = Instant::now(),
                // The server speaks at least every 25 seconds, so a long silence means the line is dead.
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => if heard.elapsed() > Duration::from_secs(55) { return Err("silent".into()) },
                Err(e) => return Err(e.to_string()),
            }
        }
        let _ = ws.close(None); let _ = ws.flush();
        return Ok(());
    }
    Err(last)
}
