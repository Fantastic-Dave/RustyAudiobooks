//! Throws a long library list with real touch gestures and reports how far it goes.
use rustyaudiobooks::*; use rustyaudiobooks_core::core::Core; use slint::{Model, ModelRc, VecModel, platform::{*, software_renderer::*}}; use std::{rc::Rc, time::{Duration, Instant}};
use i_slint_core::{platform::InternalEvent, input::{TouchHistory, TouchPhase}};
#[path = "../../vendor/slint-android-femtovg/flywheel.rs"] mod flywheel;
thread_local!(static T0: Instant = Instant::now());
struct P(Rc<MinimalSoftwareWindow>); impl Platform for P { fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> { Ok(self.0.clone()) } fn duration_since_start(&self) -> Duration { T0.with(|t| t.elapsed()) } }
fn main() {
    let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer); set_platform(Box::new(P(w.clone()))).unwrap(); T0.with(|_| ());
    let d = std::env::temp_dir().join("flick"); let m = ui::open(Core::init(&d.join("d"), &d.join("c"))); let a = m.global::<App>(); w.set_size(slint::PhysicalSize::new(390, 844)); slint::ComponentHandle::show(&m).unwrap();
    let n = 3000; let b: Vec<Book> = (0..n).map(|i| Book { id: format!("{i}").into(), title: format!("Book {i}").into(), sub: "Someone".into(), ..Default::default() }).collect(); a.set_books(ModelRc::new(VecModel::from(b))); a.set_as_grid(false); a.set_screen(Screen::Library); a.set_error("".into());
    let mut px = vec![software_renderer::Rgb565Pixel(0); 390 * 844]; let mut frame = 0f64; let mut frames = 0u32; let mut worst = 0f64; let mut run = |ms: u64| { let e = Instant::now() + Duration::from_millis(ms); while Instant::now() < e { update_timers_and_animations(); let t = Instant::now(); if w.draw_if_needed(|r| { r.render(&mut px, 390); }) { let x = t.elapsed().as_secs_f64() * 1e3; frame += x; worst = worst.max(x); frames += 1 } std::thread::sleep(Duration::from_millis(3)); } (frame / frames.max(1) as f64, worst) }; run(300);
    let now = || T0.with(|t| t.elapsed().as_nanos() as i64);
    // One gesture: `len` pixels of finger travel in `ms`, as the phone would report it.
    let throw = |fw: &mut Option<flywheel::Flywheel>, run: &mut dyn FnMut(u64), len: f32, ms: u64, hold: u64| {
        let y0 = if len < 0. { 700. } else { 250. }; let send = |y: f32, phase, t: i64| { w.dispatch_event(WindowEvent::internal(InternalEvent::Touch { id: 0, position: i_slint_core::lengths::LogicalPoint::new(200., y), phase, event_time: Some(Duration::from_nanos(t as u64).into()), history: TouchHistory::default() })); };
        let t = now(); let k = fw.as_mut().map_or(t, |f| f.down(t, (200., y0))); send(y0, TouchPhase::Started, k); let steps = (ms / 8).max(2);
        for i in 1..=steps { run(8); let y = y0 + len * i as f32 / steps as f32; let t = now(); let k = fw.as_mut().map_or(t, |f| f.moved(t, (200., y))); send(y, TouchPhase::Moved, k) }
        if hold > 0 { run(hold) } let t = now(); let k = fw.as_mut().map_or(t, |f| f.up(t, (200., y0 + len))); send(y0 + len, TouchPhase::Ended, k);
    };
    let pos = || -a.get_library_y() / 88.; let mut go = |ms| { run(ms); };
    println!("list is {n} books; {} loaded", a.get_books().row_count());
    for (name, on) in [("before", false), ("after", true)] {
        a.set_library_y(0.); go(200); let mut fw = on.then(flywheel::Flywheel::default); throw(&mut fw, &mut go, -220., 90, 0); go(6000); println!("{name}: one flick        {:>5.0} books", pos());
        a.set_library_y(0.); go(200); let mut fw = on.then(flywheel::Flywheel::default); for _ in 0..6 { throw(&mut fw, &mut go, -220., 90, 0); go(330); } let p = pos(); go(8000); println!("{name}: six quick flicks {:>5.0} books ({p:.0} at the last one)", pos());
        let q = pos(); throw(&mut fw, &mut go, -120., 700, 0); go(1500); println!("{name}: slow drag moves  {:>5.1} books", pos() - q); let q = pos(); throw(&mut fw, &mut go, -200., 90, 120); go(1500); println!("{name}: flick then hold  {:>5.1} books", pos() - q);
    }
    // Touching a moving list stops it at once.
    let mut fw = Some(flywheel::Flywheel::default()); for _ in 0..4 { throw(&mut fw, &mut go, 220., 90, 0); go(300); } let mut touch = |phase| { let t = now(); w.dispatch_event(WindowEvent::internal(InternalEvent::Touch { id: 0, position: i_slint_core::lengths::LogicalPoint::new(200., 400.), phase, event_time: Some(Duration::from_nanos(t as u64).into()), history: TouchHistory::default() })) }; touch(TouchPhase::Started); go(150); let q = pos(); go(400); println!("held finger stops it: {}", (pos() - q).abs() < 0.01); touch(TouchPhase::Ended);
    let (avg, worst) = run(1); println!("frames took {avg:.1} ms on average, {worst:.1} at worst");
}
