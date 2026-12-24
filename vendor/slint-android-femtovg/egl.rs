//! Minimal EGL glue so Slint's pure-Rust FemtoVG renderer can draw into the activity's window.
use i_slint_renderer_femtovg::opengl::OpenGLInterface;
use std::ffi::{CStr, c_char, c_void};
use std::num::NonZeroU32;

type P = *mut c_void;
type Int = i32;
#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(d: P) -> P;
    fn eglInitialize(d: P, a: *mut Int, b: *mut Int) -> u32;
    fn eglChooseConfig(d: P, attr: *const Int, cfg: *mut P, n: Int, out: *mut Int) -> u32;
    fn eglGetConfigAttrib(d: P, cfg: P, k: Int, v: *mut Int) -> u32;
    fn eglCreateContext(d: P, cfg: P, share: P, attr: *const Int) -> P;
    fn eglCreateWindowSurface(d: P, cfg: P, win: P, attr: *const Int) -> P;
    fn eglMakeCurrent(d: P, a: P, b: P, c: P) -> u32;
    fn eglGetCurrentContext() -> P;
    fn eglSwapBuffers(d: P, s: P) -> u32;
    fn eglDestroySurface(d: P, s: P) -> u32;
    fn eglDestroyContext(d: P, c: P) -> u32;
    fn eglGetProcAddress(n: *const c_char) -> *const c_void;
    fn eglGetError() -> Int;
}

pub struct EglContext {
    dpy: P,
    ctx: P,
    surf: P,
    // Keeps the ANativeWindow alive for as long as the surface.
    _win: crate::ndk::native_window::NativeWindow,
}

impl EglContext {
    pub fn new(win: crate::ndk::native_window::NativeWindow) -> Result<Self, String> {
        let err = |what: &str| format!("{what} failed (EGL error {:#x})", unsafe { eglGetError() });
        unsafe {
            let dpy = eglGetDisplay(std::ptr::null_mut());
            if eglInitialize(dpy, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                return Err(err("eglInitialize"));
            }
            // RENDERABLE_TYPE=ES2|ES3, RGB888, STENCIL 8 (needed for path fills)
            let base = |msaa: Int| {
                [0x3040, 0x4, 0x3033, 0x4, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3026, 8,
                 0x3032, (msaa > 0) as Int, 0x3031, msaa, 0x3038]
            };
            let (mut all, mut n) = ([std::ptr::null_mut(); 64], 0);
            let ok = eglChooseConfig(dpy, base(0).as_ptr(), all.as_mut_ptr(), all.len() as Int, &mut n);
            if ok == 0 || n < 1 {
                return Err(err("eglChooseConfig"));
            }
            // EGL lists the deepest colours first, such as 10-bit ones; plain 8-bit is what's wanted.
            let all = &all[..n as usize];
            let is = |c: P, k: Int, v: Int| {
                let mut x = 0;
                eglGetConfigAttrib(dpy, c, k, &mut x) != 0 && x == v
            };
            let eight = |c: &&P| is(**c, 0x3024, 8) && is(**c, 0x3023, 8) && is(**c, 0x3022, 8);
            let cfg = *all.iter().filter(eight).find(|c| is(**c, 0x3021, 8)).or(all.iter().find(eight)).unwrap_or(&all[0]);
            let attr = [0x3098, 2, 0x3038];
            let ctx = eglCreateContext(dpy, cfg, std::ptr::null_mut(), attr.as_ptr());
            if ctx.is_null() {
                return Err(err("eglCreateContext"));
            }
            let surf = eglCreateWindowSurface(dpy, cfg, win.ptr().as_ptr() as P, [0x3038].as_ptr());
            if surf.is_null() {
                let e = err("eglCreateWindowSurface");
                eglDestroyContext(dpy, ctx);
                return Err(e);
            }
            let me = Self { dpy, ctx, surf, _win: win };
            // The renderer asks the driver for its version as soon as it's handed this, before the
            // first frame, and that only works while the context is active on this thread.
            me.ensure_current().map_err(|e| e.to_string())?;
            Ok(me)
        }
    }
}

type Res = Result<(), Box<dyn std::error::Error + Send + Sync>>;
unsafe impl OpenGLInterface for EglContext {
    fn ensure_current(&self) -> Res {
        unsafe {
            if eglGetCurrentContext() != self.ctx
                && eglMakeCurrent(self.dpy, self.surf, self.surf, self.ctx) == 0
            {
                return Err(format!("eglMakeCurrent failed ({:#x})", eglGetError()).into());
            }
        }
        Ok(())
    }
    fn swap_buffers(&self) -> Res {
        unsafe {
            // Only a lost context (0x300E) needs anything done; the caller then starts a new one.
            if eglSwapBuffers(self.dpy, self.surf) == 0 && eglGetError() == 0x300E {
                return Err("the graphics context was lost".into());
            }
        }
        Ok(())
    }
    fn resize(&self, _: NonZeroU32, _: NonZeroU32) -> Res {
        Ok(())
    }
    fn get_proc_address(&self, name: &CStr) -> *const c_void {
        unsafe { eglGetProcAddress(name.as_ptr()) }
    }
}
impl Drop for EglContext {
    fn drop(&mut self) {
        unsafe {
            // A replacement may already be active; leave that one alone.
            if eglGetCurrentContext() == self.ctx {
                eglMakeCurrent(self.dpy, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            }
            eglDestroySurface(self.dpy, self.surf);
            eglDestroyContext(self.dpy, self.ctx);
        }
    }
}
