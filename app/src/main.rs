// The desktop program. On a phone the app starts in android.rs instead.
#![cfg_attr(windows, windows_subsystem = "windows")]
fn main() { rustyaudiobooks::desktop::main() }
