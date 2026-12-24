//! Shows a few screens with the OpenGL renderer used on the phone, and saves what it drew.
use rustyaudiobooks::*; use rustyaudiobooks_core::{core::Core, engine::{SINK, Sink}}; use slint::{ComponentHandle, Timer, TimerMode}; use std::time::Duration;
struct Quiet(f64); impl Sink for Quiet { fn write(&mut self, s: &[f32]) -> Result<(), String> { std::thread::sleep(Duration::from_secs_f64(s.len() as f64 / self.0)); Ok(()) } fn latency(&self) -> f64 { 0. } fn pause(&mut self) {} fn resume(&mut self) {} fn flush(&mut self) {} }
fn main() {
    let out = std::env::args().nth(1).unwrap(); let _ = SINK.set(Box::new(|r, c| Ok(Box::new(Quiet(r as f64 * c as f64)))));
    let dir = std::env::temp_dir().join(format!("gl-{}", std::process::id())); let core = Core::init(&dir.join("d"), &dir.join("c")); core.sign_in("127.0.0.1:13378", "root", "testpass", vec![], false).unwrap(); let b = core.libraries().into_iter().find(|l| !l.podcast).unwrap().id; core.select_library(&b); core.refresh_library(&b).unwrap(); let tm = core.items().iter().find(|i| i.title.starts_with("The Time")).unwrap().id.clone();
    let m = ui::open(core.clone()); m.window().set_size(slint::LogicalSize::new(390., 844.)); let w = m.as_weak(); let t = Timer::default(); let mut n = 0;
    t.start(TimerMode::Repeated, Duration::from_millis(1800), move || { let m = w.unwrap(); let a = m.global::<App>(); let snap = |k: &str| { let p = m.window().take_snapshot().unwrap(); image::save_buffer(format!("{out}/{k}.png"), p.as_bytes(), p.width(), p.height(), image::ColorType::Rgba8).unwrap(); }; match n { 1 => { snap("gl1"); a.invoke_act("tab".into(), "library".into()) } 2 => { snap("gl2"); a.invoke_act("play".into(), format!("{tm}|").into()) } 4 => { snap("gl3"); a.invoke_act("open".into(), "bedtime".into()); a.invoke_act("sleep-more".into(), "".into()) } 5 => { snap("gl4"); std::process::exit(0) } _ => () } n += 1; });
    m.run().unwrap();
}
