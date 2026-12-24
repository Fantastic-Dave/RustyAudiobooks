//! Signs in and stays connected over HTTPS with a self-signed certificate.
use rustyaudiobooks_core::core::Core; use std::{sync::atomic::Ordering, time::Duration};
fn main() {
    let d = std::env::temp_dir().join("tls"); let _ = std::fs::remove_dir_all(&d); let c = Core::init(&d.join("d"), &d.join("c")); let s = "https://localhost:13443";
    println!("untrusted refused: {}", c.sign_in(s, "root", "testpass", vec![], false).unwrap_err());
    c.sign_in(s, "root", "testpass", vec![], true).map_err(|e| e.to_string()).unwrap(); println!("signed in, {} libraries", c.libraries().len());
    c.set_visible(true); std::thread::sleep(Duration::from_secs(4)); println!("live over https: {}", c.live.load(Ordering::Relaxed));
}
