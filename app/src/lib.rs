slint::include_modules!();
pub mod ui;
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::{install, keep, leave, open_url, pick, share};
#[cfg(all(feature = "desktop", target_os = "macos"))]
mod mac;
#[cfg(all(feature = "desktop", not(target_os = "android")))]
pub mod desktop;
#[cfg(all(feature = "desktop", not(target_os = "android")))]
pub use desktop::{install, keep, leave, open_url, pick, share};
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub fn share(_: &str) {}
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub fn leave() { OPENED.lock().unwrap().push("leave".into()) }
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub fn install(path: &str) { OPENED.lock().unwrap().push(format!("install {path}")) }
/// Off a phone, tests say what would have been chosen, and see what would have been opened.
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub static PICK: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(vec![]);
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub static OPENED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub fn pick(_: &str, _: bool) { let _ = slint::invoke_from_event_loop(|| ui::picked(PICK.lock().unwrap().clone())); }
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub fn open_url(u: &str) { OPENED.lock().unwrap().push(u.into()) }
#[cfg(not(any(target_os = "android", feature = "desktop")))]
pub fn keep(path: &str, _: &str) -> bool { OPENED.lock().unwrap().push(path.into()); std::path::Path::new(path).exists() }
#[cfg(all(test, not(target_os = "android")))]
#[path = "../../vendor/slint-android-femtovg/back.rs"]
mod back;
