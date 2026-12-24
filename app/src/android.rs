//! Android glue: sound output, the media service bridge and the app's entry point.
use rustyaudiobooks_core::{core::{Core, Snapshot, core}, engine::{SINK, Sink}, util};
use jni::objects::{GlobalRef, JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{jfloat, jint, jlong, jobjectArray};
use jni::{JNIEnv, JavaVM};
use std::ffi::c_void;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

type P = *mut c_void;
#[link(name = "aaudio")]
unsafe extern "C" {
    fn AAudio_createStreamBuilder(b: *mut P) -> i32;
    fn AAudioStreamBuilder_setSampleRate(b: P, v: i32); fn AAudioStreamBuilder_setChannelCount(b: P, v: i32); fn AAudioStreamBuilder_setFormat(b: P, v: i32);
    fn AAudioStreamBuilder_setPerformanceMode(b: P, v: i32); fn AAudioStreamBuilder_setUsage(b: P, v: i32); fn AAudioStreamBuilder_setContentType(b: P, v: i32); fn AAudioStreamBuilder_setBufferCapacityInFrames(b: P, v: i32);
    fn AAudioStreamBuilder_openStream(b: P, s: *mut P) -> i32; fn AAudioStreamBuilder_delete(b: P) -> i32;
    fn AAudioStream_requestStart(s: P) -> i32; fn AAudioStream_requestPause(s: P) -> i32; fn AAudioStream_requestFlush(s: P) -> i32; fn AAudioStream_close(s: P) -> i32;
    fn AAudioStream_write(s: P, b: *const c_void, frames: i32, timeout: i64) -> i32; fn AAudioStream_getState(s: P) -> i32; fn AAudioStream_waitForStateChange(s: P, from: i32, next: *mut i32, timeout: i64) -> i32;
    fn AAudioStream_getFramesWritten(s: P) -> i64; fn AAudioStream_getFramesRead(s: P) -> i64; fn AAudioStream_getFormat(s: P) -> i32; fn AAudioStream_getBufferCapacityInFrames(s: P) -> i32; fn AAudioStream_setBufferSizeInFrames(s: P, n: i32) -> i32;
}
const FLUSHING: i32 = 7; const PAUSING: i32 = 5; const STARTED: i32 = 4; const STARTING: i32 = 3;
struct Out { s: P, rate: u32, ch: usize, float: bool, tmp: Vec<i16> }
unsafe impl Send for Out {}
impl Out {
    fn open(rate: u32, ch: usize) -> Result<Box<dyn Sink>, String> {
        unsafe {
            let (mut b, mut s) = (std::ptr::null_mut(), std::ptr::null_mut());
            if AAudio_createStreamBuilder(&mut b) != 0 { return Err("Couldn't open the audio output.".into()) }
            AAudioStreamBuilder_setSampleRate(b, rate as i32); AAudioStreamBuilder_setChannelCount(b, ch as i32); AAudioStreamBuilder_setFormat(b, 2);
            // Speech needs no low latency: large buffers let the processor sleep and save battery.
            AAudioStreamBuilder_setPerformanceMode(b, 11); AAudioStreamBuilder_setUsage(b, 1); AAudioStreamBuilder_setContentType(b, 1); AAudioStreamBuilder_setBufferCapacityInFrames(b, rate as i32 / 3);
            let r = AAudioStreamBuilder_openStream(b, &mut s);
            AAudioStreamBuilder_delete(b);
            if r != 0 { return Err(format!("Couldn't open the audio output ({r}).")) }
            AAudioStream_setBufferSizeInFrames(s, AAudioStream_getBufferCapacityInFrames(s));
            Ok(Box::new(Out { s, rate, ch, float: AAudioStream_getFormat(s) == 2, tmp: vec![] }))
        }
    }
    fn settle(&self, from: i32) { let mut n = 0; unsafe { AAudioStream_waitForStateChange(self.s, from, &mut n, 200_000_000); } }
}
impl Sink for Out {
    fn write(&mut self, x: &[f32]) -> Result<(), String> {
        unsafe {
            let st = AAudioStream_getState(self.s);
            if st != STARTED && st != STARTING { let r = AAudioStream_requestStart(self.s); if r != 0 { return Err(format!("start {r}")) } }
            if !self.float { self.tmp.clear(); self.tmp.extend(x.iter().map(|v| (v.clamp(-1., 1.) * 32767.) as i16)) }
            let (total, mut done, mut idle) = (x.len() / self.ch, 0usize, 0);
            while done < total {
                let p = if self.float { x.as_ptr().add(done * self.ch) as *const c_void } else { self.tmp.as_ptr().add(done * self.ch) as *const c_void };
                let n = AAudioStream_write(self.s, p, (total - done) as i32, 500_000_000);
                if n < 0 { return Err(format!("write {n}")) }
                if n == 0 { idle += 1; if idle > 4 { return Err("stalled".into()) } } else { idle = 0 }
                done += n as usize;
            }
        }
        Ok(())
    }
    fn latency(&self) -> f64 { unsafe { (AAudioStream_getFramesWritten(self.s) - AAudioStream_getFramesRead(self.s)).clamp(0, self.rate as i64) as f64 / self.rate as f64 } }
    fn pause(&mut self) { unsafe { if AAudioStream_requestPause(self.s) == 0 { self.settle(PAUSING) } } }
    fn resume(&mut self) { unsafe { AAudioStream_requestStart(self.s); } }
    fn flush(&mut self) { unsafe { if AAudioStream_requestFlush(self.s) == 0 { self.settle(FLUSHING) } } }
}
impl Drop for Out { fn drop(&mut self) { unsafe { AAudioStream_close(self.s); } } }

static VM: OnceLock<JavaVM> = OnceLock::new();
static SERVICE: OnceLock<GlobalRef> = OnceLock::new();
static SCREEN: OnceLock<GlobalRef> = OnceLock::new();
fn java<R>(f: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<R>) -> Option<R> { on(&SERVICE, f) }
fn on<R>(what: &OnceLock<GlobalRef>, f: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<R>) -> Option<R> {
    let mut env = VM.get()?.attach_current_thread().ok()?;
    let class = unsafe { JClass::from_raw(env.new_local_ref(what.get()?.as_obj()).ok()?.into_raw()) };
    let r = env.with_local_frame(16, |env| f(env, &class));
    if r.is_err() { let _ = env.exception_describe(); let _ = env.exception_clear(); }
    let _ = env.delete_local_ref(class);
    r.ok()
}
pub fn share(text: &str) { java(|e, c| { let t = e.new_string(text)?; e.call_static_method(c, "share", "(Ljava/lang/String;)V", &[(&t).into()])?; Ok(()) }); }
pub fn open_url(u: &str) { on(&SCREEN, |e, c| { let t = e.new_string(u)?; e.call_static_method(c, "openUrl", "(Ljava/lang/String;)V", &[(&t).into()])?; Ok(()) }); }
pub fn pick(kind: &str, many: bool) { on(&SCREEN, |e, c| { let t = e.new_string(kind)?; e.call_static_method(c, "pick", "(Ljava/lang/String;Z)V", &[(&t).into(), JValue::from(many)])?; Ok(()) }); }
pub fn keep(path: &str, name: &str) -> bool { on(&SCREEN, |e, c| { let (p, n) = (e.new_string(path)?, e.new_string(name)?); e.call_static_method(c, "keep", "(Ljava/lang/String;Ljava/lang/String;)Z", &[(&p).into(), (&n).into()])?.z() }).unwrap_or(false) }
pub fn leave() { on(&SCREEN, |e, c| { e.call_static_method(c, "leave", "()V", &[])?; Ok(()) }); }
/// Hands a downloaded update to Android, which checks it is signed by the same people and asks before installing.
pub fn install(path: &str) { on(&SCREEN, |e, c| { let t = e.new_string(path)?; e.call_static_method(c, "install", "(Ljava/lang/String;)V", &[(&t).into()])?; Ok(()) }); }
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_installFailed<'l>(mut e: JNIEnv<'l>, _c: JClass<'l>, why: JString<'l>) { let w = text(&mut e, &why); ui_soon(w, crate::ui::install_failed) }
fn metered() -> bool { java(|e, c| e.call_static_method(c, "metered", "()Z", &[])?.z()).unwrap_or(false) }

/// Tells the service what to show on the lock screen. Times are within the current chapter.
fn announce(core: &Core, n: &Snapshot) {
    let c = n.chapters.get(n.chapter).cloned().unwrap_or_default();
    let title = if n.chapters.len() > 1 && !c.title.is_empty() { c.title.clone() } else { n.title.clone() };
    let art = core.cache.join("covers").join(format!("{}-{}.jpg", n.item, n.updated));
    let art = if art.exists() { art.to_string_lossy().into_owned() } else { String::new() };
    java(|e, cl| {
        let (t, b, a, p) = (e.new_string(&title)?, e.new_string(&n.title)?, e.new_string(&n.author)?, e.new_string(&art)?);
        e.call_static_method(cl, "update", "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZZZZJJF)V", &[(&t).into(), (&b).into(), (&a).into(), (&p).into(), JValue::from(n.active), JValue::from(n.playing), JValue::from(n.buffering), JValue::from(n.sleep.is_some() && core.settings().shake), JValue::from(((n.pos - c.start).max(0.) * 1000.) as i64), JValue::from(((c.end - c.start).max(0.) * 1000.) as i64), JValue::from(n.speed as f32)])?;
        Ok(())
    });
}
fn text(e: &mut JNIEnv, s: &JString) -> String { e.get_string(s).map(|x| x.into()).unwrap_or_default() }

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_init<'l>(mut e: JNIEnv<'l>, _c: JClass<'l>, files: JString<'l>, cache: JString<'l>, tz: jint, maker: JString<'l>, model: JString<'l>, sdk: jint) {
    util::TZ_OFFSET_SECS.store(tz as i64, std::sync::atomic::Ordering::Relaxed);
    if VM.get().is_some() { return }
    let (files, cache, maker, model) = (text(&mut e, &files), text(&mut e, &cache), text(&mut e, &maker), text(&mut e, &model));
    let crash = Path::new(&files).join("crash.txt");
    std::panic::set_hook(Box::new(move |i| {
        let t = format!("RustyAudiobooks {} on {} (Android API {})\n{}\n{i}\n{}\n", env!("CARGO_PKG_VERSION"), "Android", sdk, util::when(util::local_ms()), std::thread::current().name().unwrap_or("?"));
        let _ = std::fs::write(&crash, &t);
        log(&t);
    }));
    // Only here is the app's own class loader at hand, so look the class up now and keep it.
    if let Ok(c) = e.find_class("dev/foredge/app/PlayerService") { if let Ok(g) = e.new_global_ref(c) { let _ = SERVICE.set(g); } }
    if let Ok(c) = e.find_class("dev/foredge/app/MainActivity") { if let Ok(g) = e.new_global_ref(c) { let _ = SCREEN.set(g); } }
    if let Ok(vm) = e.get_java_vm() { let _ = VM.set(vm); }
    let _ = SINK.set(Box::new(Out::open));
    let c = Core::init(Path::new(&files), Path::new(&cache));
    c.set_device(&maker, &model, sdk);
    c.set_metered(metered);
    let w = std::sync::Arc::downgrade(&c);
    c.on_change(move |n| if let Some(c) = w.upgrade() { announce(&c, n) });
}
fn log(t: &str) { #[link(name = "log")] unsafe extern "C" { fn __android_log_write(p: i32, tag: *const std::ffi::c_char, t: *const std::ffi::c_char) -> i32; } if let Ok(c) = std::ffi::CString::new(t.replace('\0', "")) { unsafe { __android_log_write(6, c"RustyAudiobooks".as_ptr(), c.as_ptr()); } } }

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_command(_e: JNIEnv, _c: JClass, what: jint, arg: jlong) {
    // Android calls this on its main thread, which must never wait for the disk or the network.
    std::thread::spawn(move || {
        let Some(c) = core() else { return };
        let s = c.settings();
        match what { 1 => c.play_last(), 2 => if c.snapshot().playing { c.pause() }, 3 => c.next_chapter(), 4 => c.prev_chapter(), 5 => c.skip(s.forward as f64), 6 => c.skip(-(s.back as f64)), 7 => { let n = c.snapshot(); c.seek(n.chapters.get(n.chapter).map_or(0., |x| x.start) + arg as f64 / 1000.) } 8 => c.sleep_more(), 9 => c.set_speed(arg as f64 / 1000.), 10 => c.stop(), 11 => if s.stop_on_headset && c.snapshot().playing { c.pause() }, 12 => if c.snapshot().active { c.toggle() } else { c.play_last() }, _ => () }
    });
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_playId<'l>(mut e: JNIEnv<'l>, _c: JClass<'l>, id: JString<'l>) { let id = text(&mut e, &id); std::thread::spawn(move || if let (Some(c), Some((i, ep))) = (core(), id.strip_prefix("play:").and_then(|x| x.split_once('|'))) { let _ = c.play(i, ep, None); }); }
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_playSearch<'l>(mut e: JNIEnv<'l>, _c: JClass<'l>, q: JString<'l>) { let q = text(&mut e, &q); std::thread::spawn(move || if let Some(c) = core() { c.play_search(&q) }); }
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_browse<'l>(mut e: JNIEnv<'l>, _c: JClass<'l>, node: JString<'l>) -> jobjectArray {
    let node = text(&mut e, &node);
    let v: Vec<String> = core().map(|c| c.browse(&node)).unwrap_or_default().into_iter().flat_map(|(a, b, c, d)| [a, b, c, if d { "1".into() } else { String::new() }]).collect();
    let make = |e: &mut JNIEnv<'l>| -> jni::errors::Result<JObjectArray<'l>> { let a = e.new_object_array(v.len() as i32, "java/lang/String", JObject::null())?; for (i, x) in v.iter().enumerate() { let s = e.new_string(x)?; e.set_object_array_element(&a, i as i32, &s)?; e.delete_local_ref(s)?; } Ok(a) };
    make(&mut e).map(|a| a.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_opened<'l>(mut e: JNIEnv<'l>, _c: JClass<'l>, uri: JString<'l>) { let u = text(&mut e, &uri); ui_soon(u, crate::ui::came_back) }
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foredge_app_Native_picked<'l>(mut e: JNIEnv<'l>, _c: JClass<'l>, v: JObjectArray<'l>) {
    let n = e.get_array_length(&v).unwrap_or(0); let mut out = vec![];
    for i in 0..n { if let Ok(o) = e.get_object_array_element(&v, i) { let s = JString::from(o); out.push(std::path::PathBuf::from(text(&mut e, &s))); let _ = e.delete_local_ref(s); } }
    ui_soon(out, crate::ui::picked)
}
/// Hands something to the screen. While the app is only just starting there's no screen to take it yet.
fn ui_soon<T: Send + Clone + 'static>(x: T, f: fn(T)) { std::thread::spawn(move || for _ in 0..100 { let y = x.clone(); if slint::invoke_from_event_loop(move || f(y)).is_ok() { return } std::thread::sleep(std::time::Duration::from_millis(100)) }); }
#[allow(dead_code)] fn _f(_: jfloat) {}

#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    use slint::android::android_activity::{MainEvent, PollEvent};
    static SERIAL: Mutex<()> = Mutex::new(());
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    slint::android::init_with_event_listener(app, |e| match e {
        PollEvent::Main(MainEvent::Stop) => crate::ui::set_visible(false),
        PollEvent::Main(MainEvent::Start) => crate::ui::set_visible(true),
        PollEvent::Main(MainEvent::LowMemory) => crate::ui::low_memory(),
        _ => (),
    }).unwrap();
    *i_slint_backend_android_activity::BACK_HOOK.lock().unwrap() = Some(crate::ui::back);
    let Some(core) = core() else { return };
    let win = crate::ui::open(core);
    use slint::ComponentHandle;
    let _ = win.run();
    crate::ui::close();
}
