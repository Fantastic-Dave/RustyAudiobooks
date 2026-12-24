//! Throws a long library with touch gestures shaped like real fingers', and reports how far it goes.
//!
//! On Linux the toolkit works out a flick's speed differently from Android, so run this against a
//! copy of i-slint-core whose `velocity_tracker.rs` and `flickable.rs` don't list `linux`:
//! `cargo run --release --example flick --config 'patch.crates-io.i-slint-core.path="…"'`
use rustyaudiobooks::*; use rustyaudiobooks_core::core::Core; use slint::{ModelRc, VecModel, platform::{*, software_renderer::*}}; use std::{rc::Rc, time::{Duration, Instant}};
use i_slint_core::{platform::InternalEvent, input::{TouchHistory, TouchPhase}, lengths::LogicalPoint};
#[path = "../../vendor/slint-android-femtovg/flywheel.rs"] mod flywheel; use flywheel::Flywheel;
thread_local!(static T0: Instant = Instant::now());
struct P(Rc<MinimalSoftwareWindow>); impl Platform for P { fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> { Ok(self.0.clone()) } fn duration_since_start(&self) -> Duration { T0.with(|t| t.elapsed()) } }
const S: f32 = 1.5; const MS: i64 = 1_000_000;
#[derive(Clone, Copy, PartialEq, Debug)] enum How { Even, Slowing, Uneven }
#[derive(Clone, Copy, PartialEq)] enum Who { Toolkit, Ours }
struct Rig { w: Rc<MinimalSoftwareWindow>, px: Vec<software_renderer::Rgb565Pixel>, fw: Flywheel, who: Who }
impl Rig {
    fn run(&mut self, ms: u64) { let e = Instant::now() + Duration::from_millis(ms); while Instant::now() < e { update_timers_and_animations(); let px = &mut self.px; self.w.draw_if_needed(|r| { r.render(px, 610); }); std::thread::sleep(Duration::from_millis(2)); } }
    fn send(&self, phase: TouchPhase, t: i64, y: f32, history: Vec<(i64, f32)>) { let i = |t: i64| Duration::from_nanos(t as u64).into(); self.w.dispatch_event(WindowEvent::internal(InternalEvent::Touch { id: 0, position: LogicalPoint::new(200., y), phase, event_time: Some(i(t)), history: TouchHistory { history: history.into_iter().map(|(t, y)| (LogicalPoint::new(200., y), i(t))).collect() } })); }
    /// `len` pixels of finger travel in `ms`, sampled every 4 ms and delivered in pairs, then held still for `hold`.
    fn throw(&mut self, how: How, len: f32, ms: i64, hold: i64) {
        let y0 = if len < 0. { 650. } else { 250. }; let t0 = T0.with(|t| t.elapsed().as_nanos() as i64); let at = |t: i64| { let f = (t as f32 / ms as f32).min(1.); y0 + len * if how == How::Even { f } else { 1.9 * f - 0.9 * f * f } };
        let time = |s: &mut Self, t, y| match s.who { Who::Toolkit => t, Who::Ours => { s.fw.moved(t, (200., y)); t } };
        match self.who { Who::Toolkit => {} Who::Ours => self.fw.down(t0, (200., y0)) } self.send(TouchPhase::Started, t0, y0, vec![]);
        let mut k = 0; while k < ms + hold { let (a, b) = (k + 4, k + 8); self.run(6); let still = a > ms; if !still { let late = if how == How::Uneven && (k / 8) % 2 == 1 { 3 } else { 0 }; let (ta, tb) = (t0 + (a - late) * MS, t0 + b * MS); let (ya, yb) = (at(a), at(b.min(ms))); let ha = time(self, ta, ya); let hb = time(self, tb, yb); self.send(TouchPhase::Moved, hb, yb, vec![(ha, ya)]); } k = b; }
        let (mut t, y) = (t0 + (k + 5) * MS, at(ms));
        match self.who { Who::Toolkit => {} Who::Ours => if let Some(v) = self.fw.up(t, (200., y)) { let mut h: Vec<_> = Flywheel::run(t, (200., y), v).into_iter().map(|(t, p)| (t, p.1)).collect(); t = h.pop().unwrap().0; self.send(TouchPhase::Moved, t, y, h) } } self.send(TouchPhase::Ended, t, y, vec![]);
    }
}
fn main() {
    let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer); set_platform(Box::new(P(w.clone()))).unwrap(); T0.with(|_| ());
    let d = std::env::temp_dir().join("flick"); let m = ui::open(Core::init(&d.join("d"), &d.join("c"))); let a = m.global::<App>(); w.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: S }); w.set_size(slint::PhysicalSize::new(610, 1290)); slint::ComponentHandle::show(&m).unwrap(); a.set_error("".into());
    let book = |i: i32| Book { id: format!("{i}").into(), title: format!("Book {i}").into(), sub: "Someone".into(), ..Default::default() };
    a.set_books(ModelRc::new(VecModel::from((0..3000).map(book).collect::<Vec<_>>()))); a.set_grid(ModelRc::new(VecModel::from((0..1000).map(|r| Row3 { a: book(r * 3), b: book(r * 3 + 1), c: book(r * 3 + 2), n: 3 }).collect::<Vec<_>>()))); a.set_screen(Screen::Library);
    let mut r = Rig { px: vec![Default::default(); 610 * 1290], fw: Flywheel::default(), who: Who::Ours, w: w.clone() }; r.run(200); let y = || -a.get_library_y(); let reduced = std::env::var("REDUCED").is_ok(); if reduced { i_slint_core::window::WindowInner::from_pub(&w).context().set_motion_preference(i_slint_core::MotionPreference::Reduced) }
    let mut bad = 0; let mut has = |ours: bool, ok: bool, n: String| { if ours && !ok { bad += 1 } println!("{} {n}", if ok { "ok  " } else { "BAD " }) };
    for (who, name) in [(Who::Toolkit, "toolkit"), (Who::Ours, "ours")] { r.who = who; let o = who == Who::Ours;
        for grid in [true, false] { a.set_as_grid(grid); let n = format!("{name:7} {}", if grid { "covers" } else { "list  " });
            for how in [How::Even, How::Slowing, How::Uneven] { a.set_library_y(0.); r.run(1300); r.throw(how, -220., 96, 0); let l = y(); r.run(3500); let g = y() - l; has(o, g > 350., format!("{n} {how:?} flick glides {g:.0} px on")); }
            a.set_library_y(0.); r.run(1300); r.throw(How::Slowing, -70., 48, 0); let l = y(); r.run(2500); let g = y() - l; has(o, g > 200., format!("{n} short quick flick glides {g:.0} px"));
            a.set_library_y(0.); r.run(1300); for _ in 0..6 { r.throw(How::Slowing, -220., 96, 0); r.run(330); } r.run(6000); let g = y(); has(o, g > 9000., format!("{n} six quick flicks go {g:.0} px"));
            r.run(1300); let l = y(); r.throw(How::Even, -120., 720, 0); let e = y(); r.run(2000); has(o, (y() - l) < 220., format!("{n} slow drag moves {:.0} px, then {:.0}", e - l, y() - e));
            let l = y(); r.throw(How::Even, -200., 96, 120); let e = y(); r.run(1500); has(o, (y() - e).abs() < 2., format!("{n} flick then hold moves {:.0} px, then {:.0}", e - l, y() - e));
            for _ in 0..3 { r.throw(How::Slowing, 220., 96, 0); r.run(200); } let t = T0.with(|t| t.elapsed().as_nanos() as i64); r.send(TouchPhase::Started, t, 400., vec![]); r.run(100); let l = y(); r.run(300); has(o, (y() - l).abs() < 0.1, format!("{n} a touch stops it")); r.send(TouchPhase::Ended, t + 400 * MS, 400., vec![]); r.fw.stop(); a.set_screen(Screen::Library); a.set_sheet(Sheet::None); r.run(200);
        } }
    println!("{bad} of ours failed");
}
