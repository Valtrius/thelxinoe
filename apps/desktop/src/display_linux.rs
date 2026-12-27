//! Lets the window paint at its screen's refresh rate. WebKitGTK and GTK 3 both fall
//! back to 60 Hz on their own, and GTK spends most of a 4K frame on hidden pixels.
//! Also works around a WebKitGTK deadlock.
use gtk::{cairo, gdk, glib, prelude::*};
use std::{
    ffi::{c_int, c_void},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use webkit2gtk::{
    UserContentInjectedFrames, UserContentManagerExt, UserStyleLevel, UserStyleSheet, WebView,
    WebViewExt,
};

const DEFAULT_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);
static FRAME_INTERVAL: AtomicU64 = AtomicU64::new(DEFAULT_INTERVAL.as_nanos() as u64);

fn frame_interval() -> Duration {
    Duration::from_nanos(FRAME_INTERVAL.load(Ordering::Relaxed))
}

/// GDK reports a refresh rate in millihertz, or 0 when it is unknown.
fn refresh_interval(rate: i32) -> Duration {
    match u64::try_from(rate) {
        Ok(rate @ 1..) => Duration::from_nanos(1_000_000_000_000 / rate),
        _ => DEFAULT_INTERVAL,
    }
}

pub fn initialize(window: &gtk::ApplicationWindow) {
    // The page covers the whole window. GTK would still fill the background behind it
    // in software for every frame, which alone takes 20 ms at 5120x2784.
    window.set_app_paintable(true);
    window.connect_draw(|window, _: &cairo::Context| {
        if let Some(surface) = window.window()
            && let Some(monitor) = surface.display().monitor_at_window(&surface)
        {
            let interval = refresh_interval(monitor.refresh_rate());
            FRAME_INTERVAL.store(interval.as_nanos() as u64, Ordering::Relaxed);
            if let Some(timings) = surface
                .frame_clock()
                .and_then(|clock| clock.current_timings())
            {
                set_refresh_interval(&timings, interval);
            }
        }
        glib::Propagation::Proceed
    });
}

/// WebKitGTK (2.54) freezes for good when an element gains a backdrop filter while the
/// page scrolls: the main and scrolling threads take the same two locks in opposite order.
/// Applies to every frame, since embedded pages share the web process.
pub fn disable_backdrop_filters(webview: &WebView) {
    if let Some(manager) = webview.user_content_manager() {
        manager.add_style_sheet(&UserStyleSheet::new(
            "*, ::before, ::after, ::backdrop {
                -webkit-backdrop-filter: none !important;
                backdrop-filter: none !important;
            }",
            UserContentInjectedFrames::AllFrames,
            UserStyleLevel::User,
            &[],
            &[],
        ));
    }
}

/// The fields of `struct _GdkFrameTimings` up to the one set below.
#[repr(C)]
struct FrameTimings {
    ref_count: u32,
    frame_counter: i64,
    cookie: u64,
    frame_time: i64,
    smoothed_frame_time: i64,
    drawn_time: i64,
    presentation_time: i64,
    refresh_interval: i64,
}

/// GDK learns the interval between frames from the compositor, except on Wayland for
/// windows drawn with OpenGL, where it assumes 60 Hz. It has no setter.
fn set_refresh_interval(timings: &gdk::FrameTimings, interval: Duration) {
    if timings.refresh_interval().is_some() {
        return;
    }
    let raw = timings.as_ptr().cast::<FrameTimings>();
    // SAFETY: the pointer is valid while `timings` is, and only this thread uses it. The
    // public getters confirm the private layout before anything is written.
    unsafe {
        if (*raw).frame_counter == timings.frame_counter()
            && (*raw).frame_time == timings.frame_time()
            && (*raw).refresh_interval == 0
        {
            (*raw).refresh_interval = interval.as_micros() as i64;
        }
    }
}

#[repr(C)]
struct VBlankRequest {
    kind: u32,
    sequence: u32,
}

/// Replaces libdrm's function for WebKitGTK, which otherwise renders at 60 Hz when the
/// driver cannot wait for a vertical blank, as with NVIDIA's.
#[unsafe(no_mangle)]
unsafe extern "C" fn drmWaitVBlank(fd: c_int, vblank: *mut c_void) -> c_int {
    type WaitVBlank = unsafe extern "C" fn(c_int, *mut c_void) -> c_int;
    static LIBDRM: std::sync::LazyLock<Option<WaitVBlank>> = std::sync::LazyLock::new(|| {
        // SAFETY: libdrm's symbol has this signature.
        unsafe {
            let symbol = libc::dlsym(libc::RTLD_NEXT, c"drmWaitVBlank".as_ptr());
            std::mem::transmute::<*mut c_void, Option<WaitVBlank>>(symbol)
        }
    });
    // SAFETY: the caller passes a valid `drmVBlank`, which starts with this request.
    unsafe {
        // A sequence of 0 asks for the current state, without waiting.
        let waits = (*vblank.cast::<VBlankRequest>()).sequence > 0;
        if let Some(wait) = *LIBDRM
            && wait(fd, vblank) == 0
        {
            return 0;
        }
        if waits {
            wait_for_next_frame();
        }
    }
    0
}

fn wait_for_next_frame() {
    thread_local! {
        static NEXT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    }
    let now = Instant::now();
    let next = NEXT
        .get()
        .map(|previous| previous + frame_interval())
        .filter(|next| *next > now)
        .unwrap_or(now + frame_interval());
    NEXT.set(Some(next));
    std::thread::sleep(next - now);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_screen_refresh_rate() {
        assert_eq!(refresh_interval(240_000), Duration::from_nanos(4_166_666));
        assert_eq!(refresh_interval(0), DEFAULT_INTERVAL);
    }

    #[test]
    fn replaces_libdrm_for_the_libraries_the_app_loads() {
        // SAFETY: the name is a valid C string.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"drmWaitVBlank".as_ptr()) };
        assert_eq!(found, drmWaitVBlank as *mut c_void);
    }

    #[test]
    fn paces_frames_without_driver_support() {
        FRAME_INTERVAL.store(5_000_000, Ordering::Relaxed);
        let mut vblank = [0_u64; 4];
        let request = vblank.as_mut_ptr().cast::<VBlankRequest>();
        let started = Instant::now();
        for _ in 0..10 {
            // SAFETY: `vblank` is large enough for the request.
            unsafe {
                (*request).sequence = 1;
                assert_eq!(drmWaitVBlank(-1, vblank.as_mut_ptr().cast()), 0);
            }
        }
        assert!(started.elapsed() >= Duration::from_millis(45));
    }
}
