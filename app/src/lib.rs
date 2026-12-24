slint::include_modules!();
pub mod ui;
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::{install, keep, open_url, pick, share};
#[cfg(not(target_os = "android"))]
pub fn share(_: &str) {}
#[cfg(not(target_os = "android"))]
pub fn install(path: &str) { OPENED.lock().unwrap().push(format!("install {path}")) }
/// Off a phone, tests say what would have been chosen, and see what would have been opened.
#[cfg(not(target_os = "android"))]
pub static PICK: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(vec![]);
#[cfg(not(target_os = "android"))]
pub static OPENED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);
#[cfg(not(target_os = "android"))]
pub fn pick(_: &str, _: bool) { let _ = slint::invoke_from_event_loop(|| ui::picked(PICK.lock().unwrap().clone())); }
#[cfg(not(target_os = "android"))]
pub fn open_url(u: &str) { OPENED.lock().unwrap().push(u.into()) }
#[cfg(not(target_os = "android"))]
pub fn keep(path: &str, _: &str) -> bool { OPENED.lock().unwrap().push(path.into()); std::path::Path::new(path).exists() }
