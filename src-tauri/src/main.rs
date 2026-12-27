// Book Snapper - photographs an e-book window one page at a time.
// macOS edition: the Windows platform layer (GDI capture, SendInput,
// Windows.Media.Ocr) is replaced by its macOS equivalents:
//
//   window listing   EnumWindows/DWM        -> CGWindowListCopyWindowInfo
//   screenshot       BitBlt from screen DC  -> CGWindowListCreateImage
//   focus a window   SetForegroundWindow    -> NSRunningApplication + AXUIElementPerformAction
//   keys / clicks    SendInput              -> CGEventPost
//   Esc polling      GetAsyncKeyState       -> listen-only CGEventTap
//   snap to half     SetWindowPos+MONITOR   -> AX position/size + NSScreen.visibleFrame
//   OCR              Windows.Media.Ocr      -> Vision framework (VNRecognizeTextRequest)
//
// The app needs two macOS permissions, both granted under
// System Settings -> Privacy & Security:
//   * Screen Recording      (to take the pictures and see window titles)
//   * Accessibility         (to focus the book window, move it, and turn its pages)
#![allow(non_camel_case_types)]

// The objc crate's macros emit cfg(cargo-clippy) checks that newer rustc
// warns about; they come from dependency code, not ours.
#![allow(unexpected_cfgs)]

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use std::thread;
use std::time::Duration;

use objc::{class, msg_send, sel, sel_impl};
use objc::runtime::Object;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

// ---------- macOS FFI ----------

mod ffi {
    use std::ffi::{c_char, c_void};

    pub type CFStringRef = *const c_void;
    pub type CFArrayRef = *const c_void;
    pub type CFDictionaryRef = *const c_void;
    pub type CFNumberRef = *const c_void;
    pub type CFBooleanRef = *const c_void;
    pub type CGContextRef = *mut c_void;
    pub type CGColorSpaceRef = *mut c_void;
    pub type CGImageRef = *mut c_void;
    pub type CGEventRef = *mut c_void;
    pub type CGEventSourceRef = *mut c_void;
    pub type CGEventTapRef = *mut c_void;
    pub type AXUIElementRef = *mut c_void;

    pub type EventTapCallBack =
        unsafe extern "C" fn(*mut c_void, u64, CGEventRef, *mut c_void) -> CGEventRef;

    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct CGSize {
        pub width: f64,
        pub height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }

    // AXValueCreate type ids (AXValueType enum in HIServices' AXValue.h).
    pub const KAX_VALUE_CGPOINT_TYPE: u32 = 1;
    pub const KAX_VALUE_CGPOINT_SIZE: u32 = 2;

    // kCFStringEncodingUTF8
    pub const KCF_ENCODING_UTF8: u32 = 0x0800_0100;
    // kCFNumberSInt64Type
    pub const KCF_NUMBER_SINT64: i32 = 4;

    // CGWindowListCopyWindowInfo options / image options / dictionary keys.
    pub const KCG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;
    pub const KCG_NULL_WINDOW_ID: u32 = 0;

    // CGBitmapContext bitmap info: alpha last, most-significant byte first,
    // so each pixel sits in memory as R, G, B, A.
    pub const KCG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
    pub const KCG_BITMAP_BYTE_ORDER_32_BIG: u32 = 4;

    // Events.
    pub const KCG_HID_EVENT_TAP: u32 = 0;
    pub const KCG_SESSION_EVENT_TAP: u32 = 1;
    pub const KCG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    pub const KCG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;
    pub const KCG_EVENT_KEY_DOWN: u64 = 1 << 10;
    pub const KCG_KEYBOARD_EVENT_KEYCODE: i32 = 9;
    pub const KCG_EVENT_SOURCE_STATE_HID_SYSTEM: i32 = 1;
    pub const KCG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
    pub const KCG_EVENT_LEFT_MOUSE_UP: u32 = 2;
    pub const VK_ESCAPE: u16 = 53;
    pub const VK_RIGHT_ARROW: u16 = 124;
    pub const VK_PAGE_DOWN: u16 = 121;
    pub const VK_SPACE: u16 = 49;

    // NSRunningApplication activation.
    pub const NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub static kCFRunLoopDefaultMode: CFStringRef;
        pub static kCFBooleanTrue: CFBooleanRef;
        pub static kCFBooleanFalse: CFBooleanRef;
        pub fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        pub fn CFStringGetCString(
            s: CFStringRef,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> bool;
        pub fn CFArrayGetCount(a: CFArrayRef) -> isize;
        pub fn CFArrayGetValueAtIndex(a: CFArrayRef, idx: isize) -> *const c_void;
        pub fn CFDictionaryGetValue(d: CFDictionaryRef, key: CFStringRef) -> *const c_void;
        pub fn CFDictionaryCreate(
            alloc: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        pub fn CFNumberGetValue(n: CFNumberRef, ty: i32, value_ptr: *mut c_void) -> bool;
        pub fn CFBooleanGetValue(b: CFBooleanRef) -> bool;
        pub fn CFMachPortCreateRunLoopSource(
            alloc: *const c_void,
            port: *mut c_void,
            order: isize,
        ) -> *mut c_void;
        pub fn CFRunLoopGetCurrent() -> *mut c_void;
        pub fn CFRunLoopAddSource(rl: *mut c_void, source: *const c_void, mode: CFStringRef);
        pub fn CFRunLoopRun();
        pub fn CFRelease(cf: *const c_void);
        pub fn CFRetain(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        pub fn CGWindowListCopyWindowInfo(option: u32, list_id: u32) -> CFArrayRef;
        pub fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        pub fn CGColorSpaceRelease(cs: CGColorSpaceRef);
        pub fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            color_space: CGColorSpaceRef,
            bitmap_info: u32,
        ) -> CGContextRef;
        pub fn CGBitmapContextCreateImage(ctx: CGContextRef) -> CGImageRef;
        pub fn CGContextRelease(ctx: CGContextRef);
        pub fn CGMainDisplayID() -> u32;
        pub fn CGDisplayBounds(display: u32) -> CGRect;
        pub fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
        pub fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
        pub fn CGEventCreateKeyboardEvent(
            source: CGEventSourceRef,
            key_code: u16,
            key_down: bool,
        ) -> CGEventRef;
        pub fn CGEventCreateMouseEvent(
            source: CGEventSourceRef,
            mouse_type: u32,
            mouse_pos: CGPoint,
            mouse_click_state: u32,
        ) -> CGEventRef;
        pub fn CGEventPost(tap: u32, event: CGEventRef);
        pub fn CGEventGetIntegerValueField(event: CGEventRef, field: i32) -> i64;
        pub fn CGEventSourceCreate(state: i32) -> CGEventSourceRef;
        pub fn CGWarpMouseCursorPosition(pos: CGPoint);
        pub fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: EventTapCallBack,
            user_info: *mut c_void,
        ) -> CGEventTapRef;        pub fn CGEventTapEnable(tap: CGEventTapRef, enable: bool);
        pub fn CGPreflightScreenCaptureAccess() -> bool;
        pub fn CGRequestScreenCaptureAccess() -> bool;
    }

    // Objective-C runtime class lookup (returns null instead of panicking).
    extern "C" {
        pub fn objc_lookUpClass(name: *const c_char) -> *const std::ffi::c_void;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        pub static kAXTrustedCheckOptionPrompt: CFStringRef;
        pub fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
        pub fn AXUIElementCopyAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: *mut *mut c_void,
        ) -> i32;
        pub fn AXUIElementSetAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: *mut c_void,
        ) -> i32;
        pub fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> i32;
        pub fn AXValueCreate(cttype: u32, value: *const c_void) -> *mut c_void;
        pub fn AXIsProcessTrusted() -> bool;
        pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    }
}

use ffi::*;

/// Cached CFString for a fixed ASCII key (window-list keys, AX attribute names...).
#[derive(Clone, Copy)]
struct SyncPtr(*const c_void);
unsafe impl Send for SyncPtr {}
unsafe impl Sync for SyncPtr {}

fn cfstr(key: &str) -> CFStringRef {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, SyncPtr>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Some(s) = cache.lock().unwrap().get(key) {
        return s.0;
    }
    let c_key = CString::new(key).unwrap();
    let s = unsafe { CFStringCreateWithCString(std::ptr::null(), c_key.as_ptr(), KCF_ENCODING_UTF8) };
    cache.lock().unwrap().insert(key.to_string(), SyncPtr(s));
    s
}

fn cfstring_to_string(s: CFStringRef) -> String {
    if s.is_null() {
        return String::new();
    }
    for len in [1024usize, 65536] {
        let mut buf = vec![0u8; len];
        let ok = unsafe {
            CFStringGetCString(
                s,
                buf.as_mut_ptr() as *mut c_char,
                len as isize,
                KCF_ENCODING_UTF8,
            )
        };
        if ok {
            return String::from_utf8_lossy(&buf)
                .trim_end_matches('\0')
                .to_string();
        }
    }
    String::new()
}

fn cfnum_i64(v: *const c_void) -> i64 {
    if v.is_null() {
        return 0;
    }
    let mut out: i64 = 0;
    let ok = unsafe { CFNumberGetValue(v as CFNumberRef, KCF_NUMBER_SINT64, &mut out as *mut _ as *mut c_void) };
    if ok {
        out
    } else {
        0
    }
}

// ---------- window listing ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WinInfo {
    window_id: u32,
    title: String,
    pid: i32,
}

/// One entry from CGWindowListCopyWindowInfo, kept around for its fields.
struct RawWin {
    window_id: u32,
    title: String,
    pid: i32,
    /// Top-left origin, in points: x, y, width, height.
    bounds: (f64, f64, f64, f64),
}

fn enumerate_windows() -> Vec<RawWin> {
    unsafe {
        let arr = CGWindowListCopyWindowInfo(
            KCG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY,
            KCG_NULL_WINDOW_ID,
        );
        if arr.is_null() {
            return Vec::new();
        }
        let count = CFArrayGetCount(arr);
        let self_pid = std::process::id() as i32;
        let mut out = Vec::new();
        for i in 0..count {
            let dict = CFArrayGetValueAtIndex(arr, i) as CFDictionaryRef;
            if dict.is_null() {
                continue;
            }
            // Only ordinary top-level windows (layer 0).
            let layer = cfnum_i64(CFDictionaryGetValue(dict, cfstr("kCGWindowLayer")));
            if layer != 0 {
                continue;
            }
            let pid = cfnum_i64(CFDictionaryGetValue(dict, cfstr("kCGWindowOwnerPID"))) as i32;
            if pid <= 0 || pid == self_pid {
                continue;
            }
            let title = cfstring_to_string(CFDictionaryGetValue(dict, cfstr("kCGWindowName")));
            if title.trim().is_empty() {
                continue;
            }
            let window_id =
                cfnum_i64(CFDictionaryGetValue(dict, cfstr("kCGWindowNumber"))) as u32;
            if window_id == KCG_NULL_WINDOW_ID {
                continue;
            }
            // kCGWindowBounds is a CFDictionary with X / Y / Width / Height.
            let mut bounds = (0.0f64, 0.0, 0.0, 0.0);
            let b = CFDictionaryGetValue(dict, cfstr("kCGWindowBounds")) as CFDictionaryRef;
            if !b.is_null() {
                let x = cfnum_i64(CFDictionaryGetValue(b, cfstr("X"))) as f64;
                let y = cfnum_i64(CFDictionaryGetValue(b, cfstr("Y"))) as f64;
                let w = cfnum_i64(CFDictionaryGetValue(b, cfstr("Width"))) as f64;
                let h = cfnum_i64(CFDictionaryGetValue(b, cfstr("Height"))) as f64;
                bounds = (x, y, w, h);
            }
            out.push(RawWin {
                window_id,
                title,
                pid,
                bounds,
            });
        }
        CFRelease(arr);
        out
    }
}

fn window_info(window_id: u32) -> Option<RawWin> {
    enumerate_windows().into_iter().find(|w| w.window_id == window_id)
}

#[tauri::command]
fn list_windows() -> Result<Vec<WinInfo>, String> {
    unsafe {
        if !CGPreflightScreenCaptureAccess() {
            // Pop the system prompt once; the user still has to approve it.
            CGRequestScreenCaptureAccess();
            return Err(
                "Book Snapper needs Screen Recording permission to see window titles and \
                 take pictures.\nGrant it in System Settings → Privacy & Security → \
                 Screen Recording, then refresh the list."
                    .into(),
            );
        }
    }
    Ok(enumerate_windows()
        .into_iter()
        .map(|w| WinInfo {
            window_id: w.window_id,
            title: w.title,
            pid: w.pid,
        })
        .collect())
}

// ---------- capture plumbing ----------

/// Screenshot the book window, returning tightly packed RGB bytes at the
/// window's native (Retina) resolution.
///
/// We deliberately do *not* use `CGWindowListCreateImage`: Apple obsoleted it
/// in macOS 15 ("Please use ScreenCaptureKit instead") and on current systems
/// it returns the composited *screen* region — i.e. whatever window is in front
/// — rather than the target window's own backing store. The system
/// `screencapture` tool captures a specific window correctly, and as a child of
/// this app it is covered by the app's Screen Recording permission.
fn capture_window(window_id: u32) -> Result<(Vec<u8>, u32, u32), String> {
    let out = std::env::temp_dir().join(format!("booksnapper-cap-{}.png", std::process::id()));
    let out_str = out
        .to_str()
        .ok_or_else(|| "Could not build a temporary file name".to_string())?
        .to_string();
    let _ = std::fs::remove_file(&out);

    // -l: capture just this window.  -x: no camera sound.  -o: no window shadow.
    // Use the absolute path: a GUI app's PATH does not always include /usr/sbin.
    let result = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-l", &window_id.to_string(), "-x", "-o", &out_str])
        .output();

    let output = match result {
        Ok(o) => o,
        Err(e) => return Err(format!("Could not run the screen capture tool: {e}")),
    };
    if !output.status.success() || !out.exists() {
        let _ = std::fs::remove_file(&out);
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if err.is_empty() { String::new() } else { format!(": {err}") };
        return Err(format!(
            "The screen capture failed{detail}.\nIf this keeps happening, make sure Book \
             Snapper is allowed to record the screen (System Settings → Privacy & \
             Security → Screen Recording)."
        ));
    }

    let img = image::open(&out).map_err(|e| format!("Could not read the captured picture: {e}"))?;
    let _ = std::fs::remove_file(&out);

    // Composite over white so the transparent rounded window corners blend
    // into the page instead of showing up as black specks.
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    if w == 0 || h == 0 {
        return Err("The book window has no size (is it minimized?)".into());
    }
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in rgba.pixels() {
        let a = px[3] as u32;
        let inv = 255 - a;
        rgb.push(((px[0] as u32 * a + 255 * inv) / 255) as u8);
        rgb.push(((px[1] as u32 * a + 255 * inv) / 255) as u8);
        rgb.push(((px[2] as u32 * a + 255 * inv) / 255) as u8);
    }
    Ok((rgb, w, h))
}

fn crop_rgb(
    rgb: &[u8],
    w: u32,
    _h: u32,
    left: u32,
    top: u32,
    cw: u32,
    ch: u32,
) -> (Vec<u8>, u32, u32) {
    let mut out = vec![0u8; (cw as usize) * (ch as usize) * 3];
    for row in 0..ch {
        let src_start = (((top + row) * w + left) * 3) as usize;
        let dst_start = ((row * cw) * 3) as usize;
        let n = (cw * 3) as usize;
        out[dst_start..dst_start + n].copy_from_slice(&rgb[src_start..src_start + n]);
    }
    (out, cw, ch)
}

// ---------- focus + input ----------

/// Owns a +1 reference to an AXUIElement and releases it on drop, so callers
/// can neither leak it nor keep using it after the owning array is gone.
struct AxElement(*mut c_void);

impl AxElement {
    /// The bare pointer, for passing to the AX* C functions.
    fn ptr(&self) -> AXUIElementRef {
        self.0 as AXUIElementRef
    }
}

impl Drop for AxElement {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.0);
        }
    }
}

/// The AXUIElement for a given app + window title, or None. The returned
/// element owns its reference (see [`AxElement`]); it stays valid even though
/// the window list it came from has been released.
unsafe fn ax_window_for(pid: i32, title: &str) -> Option<AxElement> {
    let app = AXUIElementCreateApplication(pid);
    if app.is_null() {
        return None;
    }
    let mut windows: *mut c_void = std::ptr::null_mut();
    let err = AXUIElementCopyAttributeValue(app, cfstr("AXWindows"), &mut windows);
    if err != 0 || windows.is_null() {
        CFRelease(app);
        return None;
    }
    let mut found: *mut c_void = std::ptr::null_mut();
    let count = CFArrayGetCount(windows);
    for i in 0..count {
        let el = CFArrayGetValueAtIndex(windows, i) as *mut c_void;
        if el.is_null() {
            continue;
        }
        let mut t: *mut c_void = std::ptr::null_mut();
        if AXUIElementCopyAttributeValue(el, cfstr("AXTitle"), &mut t) == 0 && !t.is_null() {
            if cfstring_to_string(t) == title {
                found = el;
                // The array owns `el`; take our own reference so it survives
                // the CFRelease(windows) below.
                CFRetain(el);
            }
            CFRelease(t);
        }
        if !found.is_null() {
            break;
        }
    }
    CFRelease(windows);
    CFRelease(app);
    if found.is_null() {
        None
    } else {
        Some(AxElement(found))
    }
}

fn focus_window(pid: i32, title: &str) {
    unsafe {
        // Bring the app forward...
        let app: *mut Object =
            msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        if !app.is_null() {
            let _: () = msg_send![app, activateWithOptions: NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS];
        }
        thread::sleep(Duration::from_millis(150));
        // ...then raise (and un-minimize) the specific window.
        if let Some(handle) = ax_window_for(pid, title) {
            let el = handle.ptr();
            let mut mini: *mut c_void = std::ptr::null_mut();
            if AXUIElementCopyAttributeValue(el, cfstr("AXMinimized"), &mut mini) == 0
                && !mini.is_null()
            {
                if CFBooleanGetValue(mini as CFBooleanRef) {
                    AXUIElementSetAttributeValue(
                        el,
                        cfstr("AXMinimized"),
                        kCFBooleanFalse as *mut c_void,
                    );
                    thread::sleep(Duration::from_millis(400));
                }
                CFRelease(mini);
            }
            AXUIElementSetAttributeValue(el, cfstr("AXMain"), kCFBooleanTrue as *mut c_void);
            AXUIElementPerformAction(el, cfstr("AXRaise"));
            // `handle` drops here, releasing the element.
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Re-activate Book Snapper's own app and bring its window back to the front.
/// A capture run ends by focusing the book window through the Accessibility
/// API, so when it finishes we have to pull the app (and its window) back.
///
/// `NSRunningApplication` is a cross-process facade rather than main-thread-only
/// UI state, so activating is safe to do from this command's thread (this also
/// avoids needing libdispatch, which is not directly linkable in this setup).
#[tauri::command]
fn activate_self() {
    unsafe {
        let app: *mut Object = msg_send![class!(NSRunningApplication), currentApplication];
        if !app.is_null() {
            let _: () =
                msg_send![app, activateWithOptions: NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS];
        }
    }
}

fn send_key(key_code: u16) {
    unsafe {
        let source = CGEventSourceCreate(KCG_EVENT_SOURCE_STATE_HID_SYSTEM);
        let down = CGEventCreateKeyboardEvent(source, key_code, true);
        let up = CGEventCreateKeyboardEvent(source, key_code, false);
        if !down.is_null() {
            CGEventPost(KCG_HID_EVENT_TAP, down);
            CFRelease(down);
        }
        if !up.is_null() {
            CGEventPost(KCG_HID_EVENT_TAP, up);
            CFRelease(up);
        }
        if !source.is_null() {
            CFRelease(source);
        }
    }
}

/// Click at a point given in global, top-left-origin coordinates (points).
fn send_click(x: f64, y: f64) {
    unsafe {
        let pt = CGPoint { x, y };
        CGWarpMouseCursorPosition(pt);
        thread::sleep(Duration::from_millis(60));
        let source = CGEventSourceCreate(KCG_EVENT_SOURCE_STATE_HID_SYSTEM);
        let down = CGEventCreateMouseEvent(source, KCG_EVENT_LEFT_MOUSE_DOWN, pt, 1);
        let up = CGEventCreateMouseEvent(source, KCG_EVENT_LEFT_MOUSE_UP, pt, 1);
        if !down.is_null() {
            CGEventPost(KCG_HID_EVENT_TAP, down);
            CFRelease(down);
        }
        if !up.is_null() {
            CGEventPost(KCG_HID_EVENT_TAP, up);
            CFRelease(up);
        }
        if !source.is_null() {
            CFRelease(source);
        }
    }
}

// ---------- Esc watchdog (replaces GetAsyncKeyState polling) ----------

unsafe extern "C" fn esc_tap_callback(
    _proxy: *mut c_void,
    _ty: u64,
    event: CGEventRef,
    refcon: *mut c_void,
) -> CGEventRef {
    let flag = refcon as *const AtomicBool;
    if !flag.is_null() && !(*flag).load(Ordering::SeqCst) {
        let keycode = CGEventGetIntegerValueField(event, KCG_KEYBOARD_EVENT_KEYCODE);
        if keycode == VK_ESCAPE as i64 {
            (*flag).store(true, Ordering::SeqCst);
        }
    }
    event
}

/// A listen-only event tap that sets STOP when Esc is pressed anywhere.
/// If the tap cannot be created (missing permission) the Stop button still works.
fn start_esc_watchdog() {
    thread::spawn(|| {
        unsafe {
            let tap = CGEventTapCreate(
                KCG_SESSION_EVENT_TAP,
                KCG_HEAD_INSERT_EVENT_TAP,
                KCG_EVENT_TAP_OPTION_LISTEN_ONLY,
                KCG_EVENT_KEY_DOWN,
                esc_tap_callback,
                &STOP as *const AtomicBool as *mut c_void,
            );
            if tap.is_null() {
                return;
            }
            CGEventTapEnable(tap, true);
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap as *mut c_void, 0);
            let runloop = CFRunLoopGetCurrent();
            CFRunLoopAddSource(runloop, source, kCFRunLoopDefaultMode);
            CFRunLoopRun();
        }
    });
}

/// Sleep in small slices so Esc / Stop reacts quickly. Returns false if interrupted.
fn wait_interruptible(ms: u64) -> bool {
    let mut left = ms as i64;
    while left > 0 {
        if STOP.load(Ordering::SeqCst) {
            return false;
        }
        thread::sleep(Duration::from_millis(100.min(left as u64)));
        left -= 100;
    }
    !STOP.load(Ordering::SeqCst)
}

// ---------- permissions ----------

fn ensure_permissions() -> Result<(), String> {
    unsafe {
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
            return Err(
                "Book Snapper needs Screen Recording permission to take pictures.\n\
                 Grant it in System Settings → Privacy & Security → Screen Recording, \
                 then try again."
                    .into(),
            );
        }
        if !AXIsProcessTrusted() {
            // Ask the system to show its "grant access" prompt for us.
            let keys = [kAXTrustedCheckOptionPrompt as *const c_void];
            let values = [kCFBooleanTrue as *const c_void];
            let options = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                std::ptr::null(),
                std::ptr::null(),
            );
            AXIsProcessTrustedWithOptions(options);
            if !options.is_null() {
                CFRelease(options);
            }
            return Err(
                "Book Snapper needs Accessibility permission to focus the book window \
                 and turn its pages.\nGrant it in System Settings → Privacy & Security → \
                 Accessibility, then try again."
                    .into(),
            );
        }
    }
    Ok(())
}

// ---------- the capture run ----------

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct CaptureArgs {
    window_id: u32,
    out_dir: String,
    book: String,
    method: String, // "right" | "pagedown" | "space" | "click"
    click_dx: i32,
    click_dy: i32,
    delay_ms: u64,
    max_pages: u32, // 0 = until the pages stop changing
    split: bool,
    trim_top: u32,
    trim_bottom: u32,
    trim_left: u32,
    trim_right: u32,
    make_pdf: bool,
    make_txt: bool,
}

#[derive(Serialize, Clone)]
struct Progress {
    page: u32,
    message: String,
}

#[derive(Serialize, Clone)]
struct DoneInfo {
    pages: u32,
    reason: String, // "end" | "stopped" | "limit"
    folder: String,
    pdf: Option<String>,
    txt: Option<String>,
    note: Option<String>,
}

fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').to_string();
    if trimmed.is_empty() {
        "Book".to_string()
    } else {
        trimmed
    }
}

fn save_page(dir: &PathBuf, page: u32, rgb: &[u8], w: u32, h: u32) -> Result<PathBuf, String> {
    let path = dir.join(format!("page-{page:04}.png"));
    image::save_buffer(&path, rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    Ok(path)
}

fn turn_page(args: &CaptureArgs, win: &RawWin) -> Result<(), String> {
    focus_window(win.pid, &win.title);
    match args.method.as_str() {
        "pagedown" => send_key(VK_PAGE_DOWN),
        "space" => send_key(VK_SPACE),
        "click" => {
            let (bx, by, _, _) = win.bounds;
            send_click(bx + args.click_dx as f64, by + args.click_dy as f64);
        }
        _ => send_key(VK_RIGHT_ARROW),
    }
    Ok(())
}

fn run_capture(app: &AppHandle, args: &CaptureArgs) -> Result<DoneInfo, String> {
    let win = window_info(args.window_id)
        .ok_or("The book window is gone - was it closed? Pick it again.")?;

    let book = sanitize(&args.book);
    let dir = PathBuf::from(&args.out_dir).join(&book);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create the save folder {}: {e}", dir.display()))?;

    focus_window(win.pid, &win.title);
    thread::sleep(Duration::from_millis(400));

    let mut prev: Option<Vec<u8>> = None;
    let mut same_count = 0u32;
    let mut page: u32 = 0;
    let mut saved: Vec<PathBuf> = Vec::new();
    let reason: String;

    loop {
        if STOP.load(Ordering::SeqCst) {
            reason = "stopped".into();
            break;
        }
        let win = match window_info(args.window_id) {
            Some(w) => w,
            None => {
                if page > 0 {
                    reason = "stopped".into();
                    break;
                }
                return Err("The book window was closed during the run.".into());
            }
        };

        let (rgb, w, h) = capture_window(args.window_id)?;

        // If the picture is identical to the last one, the page did not turn.
        // That usually means the end of the book, but it can also mean the
        // page-turn key simply failed to land. Don't give up on the first
        // repeat — turn once more and only call it the end if it is *still*
        // the same, so one missed keypress cannot stop the book early.
        if prev.as_deref() == Some(rgb.as_slice()) {
            same_count += 1;
            if same_count >= 2 {
                reason = "end".into();
                break;
            }
            turn_page(args, &win)?;
            if !wait_interruptible(args.delay_ms) {
                reason = "stopped".into();
                break;
            }
            continue;
        }
        same_count = 0;

        // trim
        let tl = args.trim_left.min(w.saturating_sub(2));
        let tt = args.trim_top.min(h.saturating_sub(2));
        let cw = w.saturating_sub(tl + args.trim_right).max(2);
        let ch = h.saturating_sub(tt + args.trim_bottom).max(2);
        let (trimmed, cw, ch) = if tl == 0 && tt == 0 && cw == w && ch == h {
            (rgb.clone(), w, h)
        } else {
            crop_rgb(&rgb, w, h, tl, tt, cw, ch)
        };

        if args.split {
            let half = cw / 2;
            let (left_img, lw, lh) = crop_rgb(&trimmed, cw, ch, 0, 0, half, ch);
            page += 1;
            saved.push(save_page(&dir, page, &left_img, lw, lh)?);
            let (right_img, rw, rh) = crop_rgb(&trimmed, cw, ch, half, 0, cw - half, ch);
            page += 1;
            saved.push(save_page(&dir, page, &right_img, rw, rh)?);
        } else {
            page += 1;
            saved.push(save_page(&dir, page, &trimmed, cw, ch)?);
        }

        let _ = app.emit(
            "capture-progress",
            Progress {
                page,
                message: format!("Saved page {page}..."),
            },
        );

        if args.max_pages > 0 && page >= args.max_pages {
            reason = "limit".into();
            break;
        }

        prev = Some(rgb);
        turn_page(args, &win)?;

        if !wait_interruptible(args.delay_ms) {
            reason = "stopped".into();
            break;
        }
    }

    // (No cleanup needed: a duplicate page is never saved — the loop stops
    // before writing it — so `saved` holds exactly the real pages.)

    let mut pdf_path: Option<String> = None;
    if args.make_pdf && !saved.is_empty() {
        let _ = app.emit(
            "capture-progress",
            Progress {
                page,
                message: "Combining pages into a PDF...".into(),
            },
        );
        let out = dir.join(format!("{book}.pdf"));
        build_pdf(&saved, &out)?;
        pdf_path = Some(out.display().to_string());
    }

    // OCR is best-effort: a text failure must never lose an otherwise good run.
    let mut txt_path: Option<String> = None;
    let mut note: Option<String> = None;
    if args.make_txt && !saved.is_empty() {
        let out = dir.join(format!("{book}.txt"));
        match ocr_pages(app, &saved, &out) {
            Ok(()) => txt_path = Some(out.display().to_string()),
            Err(e) => note = Some(format!("The pages were saved, but reading their text failed: {e}")),
        }
    }

    Ok(DoneInfo {
        pages: page,
        reason,
        folder: dir.display().to_string(),
        pdf: pdf_path,
        txt: txt_path,
        note,
    })
}

// ---------- OCR (macOS built-in Vision engine) ----------

fn ensure_frameworks_loaded() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        unsafe {
            libc::dlopen(
                "/System/Library/Frameworks/Vision.framework/Vision\0".as_ptr() as *const c_char,
                libc::RTLD_LAZY,
            );
            libc::dlopen(
                "/System/Library/Frameworks/AppKit.framework/AppKit\0".as_ptr() as *const c_char,
                libc::RTLD_LAZY,
            );
        }
    });
}

type Id = *mut Object;

/// Wrap RGB bytes in a CGImage. Returns (image, context); the context must
/// stay alive while the image is used (the image shares its buffer).
unsafe fn rgb_to_cgimage(rgb: &[u8], w: u32, h: u32) -> Result<(CGImageRef, CGContextRef), String> {
    let cs = CGColorSpaceCreateDeviceRGB();
    if cs.is_null() {
        return Err("Could not create a color space".into());
    }
    // Recent macOS versions reject 24-bit bitmap contexts, so expand to
    // 32-bit RGBA with full alpha.
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    for i in 0..(w as usize) * (h as usize) {
        buf[i * 4] = rgb[i * 3];
        buf[i * 4 + 1] = rgb[i * 3 + 1];
        buf[i * 4 + 2] = rgb[i * 3 + 2];
        buf[i * 4 + 3] = 255;
    }
    let ctx = CGBitmapContextCreate(
        buf.as_mut_ptr() as *mut c_void,
        w as usize,
        h as usize,
        8,
        (w * 4) as usize,
        cs,
        KCG_IMAGE_ALPHA_PREMULTIPLIED_LAST | KCG_BITMAP_BYTE_ORDER_32_BIG,
    );
    CGColorSpaceRelease(cs);
    if ctx.is_null() {
        return Err("Could not create a bitmap context".into());
    }
    let image = CGBitmapContextCreateImage(ctx);
    if image.is_null() {
        CGContextRelease(ctx);
        return Err("Could not build the picture for OCR".into());
    }
    Ok((image, ctx))
}

fn ocr_image_rgb(rgb: &[u8], w: u32, h: u32) -> Result<Vec<String>, String> {
    ensure_frameworks_loaded();
    unsafe {
        let (image, ctx) = rgb_to_cgimage(rgb, w, h)?;
        let result = (|| -> Result<Vec<String>, String> {
            let request_class =
                objc_lookUpClass("VNRecognizeTextRequest\0".as_ptr() as *const c_char);
            if request_class.is_null() {
                return Err(
                    "macOS text recognition is not available on this version of macOS".to_string(),
                );
            }
            let request_class = request_class as *const Object;
            let request: Id = msg_send![request_class, alloc];
            let request: Id = msg_send![request, init];
            if request.is_null() {
                return Err("Could not start the text recognizer".into());
            }
            // 1 = VNRequestTextRecognitionLevelAccurate
            let _: () = msg_send![request, setRecognitionLevel: 1usize];
            let _: () = msg_send![request, setUsesLanguageCorrection: true];

            let handler_class = class!(VNImageRequestHandler);
            let handler: Id = msg_send![handler_class, alloc];
            let handler: Id =
                msg_send![handler, initWithCGImage: image as *const Object options: std::ptr::null_mut::<Object>()];
            if handler.is_null() {
                return Err("Could not prepare the picture for OCR".into());
            }
            let requests: Id = msg_send![class!(NSArray), arrayWithObject: request];
            let ok: bool = msg_send![handler, performRequests: requests error: std::ptr::null_mut::<Object>()];
            if !ok {
                return Err("Text recognition failed".into());
            }

            let results: Id = msg_send![request, results];
            let count: usize = msg_send![results, count];
            let mut lines = Vec::new();
            for i in 0..count {
                let observation: Id = msg_send![results, objectAtIndex: i];
                let candidates: Id = msg_send![observation, topCandidates: 1usize];
                let n: usize = msg_send![candidates, count];
                if n == 0 {
                    continue;
                }
                let text: Id = msg_send![candidates, objectAtIndex: 0usize];
                let s: Id = msg_send![text, string];
                let utf8: *const c_char = msg_send![s, UTF8String];
                if !utf8.is_null() {
                    lines.push(CStr::from_ptr(utf8).to_string_lossy().into_owned());
                }
            }
            Ok(lines)
        })();
        CFRelease(image);
        CGContextRelease(ctx);
        result
    }
}

fn ocr_pages(app: &AppHandle, pages: &[PathBuf], out: &PathBuf) -> Result<(), String> {
    let total = pages.len();
    let mut full = String::new();
    for (i, path) in pages.iter().enumerate() {
        let _ = app.emit(
            "capture-progress",
            Progress {
                page: (i + 1) as u32,
                message: format!("Reading the text... page {} of {total}", i + 1),
            },
        );
        let img = image::open(path)
            .map_err(|e| format!("Could not reopen {}: {e}", path.display()))?
            .to_rgb8();
        let lines = ocr_image_rgb(img.as_raw(), img.width(), img.height())?;
        full.push_str(&format!("[Page {}]\r\n", i + 1));
        for line in &lines {
            full.push_str(line);
            full.push_str("\r\n");
        }
        full.push_str("\r\n");
    }
    std::fs::write(out, full).map_err(|e| format!("Could not save the text file: {e}"))?;
    Ok(())
}

// ---------- PDF ----------

fn build_pdf(pages: &[PathBuf], out: &PathBuf) -> Result<(), String> {
    use lopdf::{dictionary, Document, Object, Stream};

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut kids: Vec<Object> = Vec::new();

    for path in pages {
        let img = image::open(path)
            .map_err(|e| format!("Could not reopen {}: {e}", path.display()))?
            .to_rgb8();
        let (w, h) = (img.width(), img.height());

        let mut jpeg: Vec<u8> = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88);
        enc.encode(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .map_err(|e| format!("JPEG encoding failed: {e}"))?;

        let img_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => w as i64,
                "Height" => h as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            },
            jpeg,
        ));

        // 96 px per inch -> 72 pt per inch
        let w_pt = w as f32 * 72.0 / 96.0;
        let h_pt = h as f32 * 72.0 / 96.0;
        let content = format!("q {w_pt} 0 0 {h_pt} 0 0 cm /Im0 Do Q");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));

        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => Object::Reference(pages_id),
            "MediaBox" => vec![0.into(), 0.into(), w_pt.into(), h_pt.into()],
            "Contents" => Object::Reference(content_id),
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Im0" => Object::Reference(img_id) },
            },
        });
        kids.push(Object::Reference(page_id));
    }

    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => Object::Reference(pages_id),
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(out)
        .map_err(|e| format!("Could not write the PDF: {e}"))?;
    Ok(())
}

// ---------- commands ----------

#[tauri::command]
fn start_capture(app: AppHandle, args: CaptureArgs) -> Result<(), String> {
    ensure_permissions()?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A capture is already running.".into());
    }
    STOP.store(false, Ordering::SeqCst);
    thread::spawn(move || {
        match run_capture(&app, &args) {
            Ok(done) => {
                let _ = app.emit("capture-done", done);
            }
            Err(e) => {
                let _ = app.emit("capture-error", e);
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    Ok(())
}

#[tauri::command]
fn stop_capture() {
    STOP.store(true, Ordering::SeqCst);
}

/// Wait 5 seconds, then record where the mouse is, relative to the chosen window.
#[tauri::command(rename_all = "camelCase")]
async fn pick_click_spot(window_id: u32) -> Result<(i32, i32), String> {
    tauri::async_runtime::spawn_blocking(move || {
        thread::sleep(Duration::from_secs(5));
        let win = window_info(window_id)
            .ok_or("The book window is gone - refresh the list and pick it again.")?;
        let pt = unsafe {
            let event = CGEventCreate(std::ptr::null_mut());
            if event.is_null() {
                return Err("Could not read the mouse position".to_string());
            }
            let pt = CGEventGetLocation(event);
            CFRelease(event);
            pt
        };
        let (bx, by, bw, bh) = win.bounds;
        if pt.x < bx || pt.x > bx + bw || pt.y < by || pt.y > by + bh {
            return Err("The mouse was not over the book window. Try again.".into());
        }
        Ok(((pt.x - bx) as i32, (pt.y - by) as i32))
    })
    .await
    .map_err(|e| format!("Internal error: {e}"))?
}

// ---------- screen halves (the macOS answer to Win+Left / Win+Right) ----------

/// The visible (not behind menu bar / Dock) area of the screen a point sits
/// on, in global top-left-origin points: x, y, width, height.
unsafe fn visible_area_for_point(px: f64, py: f64) -> (f64, f64, f64, f64) {
    // Cocoa's global space has its origin at the *bottom*-left of the main
    // screen; AX and window bounds use the top-left. h_main converts between
    // the two: tl_y = h_main - (cocoa_y + height).
    let screens: Id = msg_send![class!(NSScreen), screens];
    let count: usize = msg_send![screens, count];
    let mut h_main = 0.0f64;
    for i in 0..count {
        let screen: Id = msg_send![screens, objectAtIndex: i];
        let frame: CGRect = msg_send![screen, frame];
        if frame.origin.x == 0.0 && frame.origin.y == 0.0 {
            h_main = frame.size.height;
            break;
        }
    }
    let cy_cocoa = h_main - py;
    for i in 0..count {
        let screen: Id = msg_send![screens, objectAtIndex: i];
        let frame: CGRect = msg_send![screen, frame];
        let inside = px >= frame.origin.x
            && px < frame.origin.x + frame.size.width
            && cy_cocoa >= frame.origin.y
            && cy_cocoa < frame.origin.y + frame.size.height;
        if inside {
            let vf: CGRect = msg_send![screen, visibleFrame];
            return (
                vf.origin.x,
                h_main - (vf.origin.y + vf.size.height),
                vf.size.width,
                vf.size.height,
            );
        }
    }
    // Fallback: the main display, minus nothing.
    let b = CGDisplayBounds(CGMainDisplayID());
    (b.origin.x, 0.0, b.size.width, b.size.height)
}

/// Move another app's window onto the left or right half of its screen.
fn snap_half(window_id: u32, left_side: bool) -> Result<(), String> {
    let win = window_info(window_id)
        .ok_or("That window is gone - refresh the list and pick it again.")?;
    unsafe {
        let handle = ax_window_for(win.pid, &win.title).ok_or(
            "Could not control that window - check the Accessibility permission.",
        )?;
        let el = handle.ptr();
        // Un-minimize first, like the old ShowWindow(SW_RESTORE).
        let mut mini: *mut c_void = std::ptr::null_mut();
        if AXUIElementCopyAttributeValue(el, cfstr("AXMinimized"), &mut mini) == 0
            && !mini.is_null()
        {
            if CFBooleanGetValue(mini as CFBooleanRef) {
                AXUIElementSetAttributeValue(el, cfstr("AXMinimized"), kCFBooleanFalse as *mut c_void);
                thread::sleep(Duration::from_millis(300));
            }
            CFRelease(mini);
        }

        let (bx, by, _, _) = win.bounds;
        let (sx, sy, sw, sh) = visible_area_for_point(bx + 1.0, by + 1.0);
        let half = sw / 2.0;
        let (x, w) = if left_side {
            (sx, half)
        } else {
            (sx + half, sw - half)
        };
        let pt = CGPoint { x, y: sy };
        let size = CGSize { width: w, height: sh };
        let pos_value = AXValueCreate(KAX_VALUE_CGPOINT_TYPE, &pt as *const _ as *const c_void);
        let size_value = AXValueCreate(KAX_VALUE_CGPOINT_SIZE, &size as *const _ as *const c_void);
        let mut err = 0;
        if !pos_value.is_null() {
            err = AXUIElementSetAttributeValue(el, cfstr("AXPosition"), pos_value);
            CFRelease(pos_value);
        }
        if err == 0 && !size_value.is_null() {
            err = AXUIElementSetAttributeValue(el, cfstr("AXSize"), size_value);
        }
        if !size_value.is_null() {
            CFRelease(size_value);
        }
        if err != 0 {
            return Err(format!(
                "Could not move the window (error {err}) - the reader app may \
                 resist being resized."
            ));
        }
    }
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
fn snap_left(window_id: u32) -> Result<(), String> {
    snap_half(window_id, true)
}

/// Snap Book Snapper's own window to the right half.
#[tauri::command]
fn snap_self_right(window: tauri::WebviewWindow) -> Result<(), String> {
    let (sx, sy, sw, sh) = unsafe { visible_area_for_point(1.0, 1.0) };
    let scale = window
        .scale_factor()
        .map_err(|e| format!("Could not read the screen scale: {e}"))?;
    let half = (sw * scale) / 2.0;
    let (x, w) = (sx * scale + half, sw * scale - half);
    window
        .set_size(tauri::PhysicalSize::new((w) as i32, (sh * scale) as i32))
        .map_err(|e| format!("Could not resize my own window: {e}"))?;
    window
        .set_position(tauri::PhysicalPosition::new(
            (x) as i32,
            (sy * scale) as i32,
        ))
        .map_err(|e| format!("Could not move my own window: {e}"))?;
    Ok(())
}

#[derive(Serialize)]
struct PreviewShot {
    b64: String,
    w: u32,
    h: u32,
}

/// One test screenshot of the chosen window, for the trim-guides screen.
#[tauri::command(rename_all = "camelCase")]
fn capture_preview(window_id: u32) -> Result<PreviewShot, String> {
    use base64::Engine;
    use image::ImageEncoder;

    ensure_permissions()?;
    let win = window_info(window_id)
        .ok_or("That window is gone - refresh the list and pick it again.")?;
    // Bring the book window to the front so our own window isn't in the shot.
    focus_window(win.pid, &win.title);
    thread::sleep(Duration::from_millis(350));
    let (rgb, w, ht) = capture_window(window_id)?;

    let mut png: Vec<u8> = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&rgb, w, ht, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("Could not encode the preview: {e}"))?;
    Ok(PreviewShot {
        b64: base64::engine::general_purpose::STANDARD.encode(&png),
        w,
        h: ht,
    })
}

#[tauri::command]
fn open_folder(path: String) {
    let _ = std::process::Command::new("open").arg(path).spawn();
}

/// Open System Settings directly to a Privacy & Security pane, so the user
/// never has to hunt for the right list when granting a permission.
#[tauri::command(rename_all = "camelCase")]
fn open_privacy_settings(pane: String) {
    let anchor = match pane.as_str() {
        "accessibility" => "Privacy_Accessibility",
        "screen" => "Privacy_ScreenCapture",
        _ => "Privacy_Security",
    };
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
    let _ = std::process::Command::new("open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_bad_chars() {
        assert_eq!(sanitize("A: Book/Name?"), "A  Book Name");
        assert_eq!(sanitize("   "), "Book");
        assert_eq!(sanitize("Trailing dots..."), "Trailing dots");
    }

    #[test]
    fn crop_takes_the_right_pixels() {
        // 4x2 image, pixel value = its index
        let w = 4u32;
        let h = 2u32;
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for (i, b) in rgb.iter_mut().enumerate() {
            *b = i as u8;
        }
        // crop the right half: columns 2..4, both rows
        let (out, cw, ch) = crop_rgb(&rgb, w, h, 2, 0, 2, 2);
        assert_eq!((cw, ch), (2, 2));
        // row 0 starts at pixel 2 -> bytes 6..12; row 1 at pixel 6 -> bytes 18..24
        let mut expected = rgb[6..12].to_vec();
        expected.extend_from_slice(&rgb[18..24]);
        assert_eq!(out, expected);
    }

    #[test]
    fn split_halves_cover_everything() {
        let w = 5u32; // odd width: left gets 2, right gets 3
        let h = 3u32;
        let rgb = vec![7u8; (w * h * 3) as usize];
        let half = w / 2;
        let (l, lw, _) = crop_rgb(&rgb, w, h, 0, 0, half, h);
        let (r, rw, _) = crop_rgb(&rgb, w, h, half, 0, w - half, h);
        assert_eq!(lw + rw, w);
        assert_eq!(l.len() + r.len(), rgb.len());
    }

    #[test]
    fn ocr_reads_real_screenshot() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-fixtures")
            .join("screenshot.png");
        let img = image::open(&path).unwrap().to_rgb8();
        let lines = ocr_image_rgb(img.as_raw(), img.width(), img.height()).unwrap();
        let text = lines.join(" ");
        assert!(
            text.contains("Book Snapper"),
            "OCR did not find expected words in: {text}"
        );
        assert!(text.contains("Kindle"), "missing window-title text");
    }

    #[test]
    fn pdf_builds_from_pngs() {
        let dir = std::env::temp_dir().join("booksnapper-test");
        std::fs::create_dir_all(&dir).unwrap();
        let mut files = Vec::new();
        for i in 1..=2 {
            let path = dir.join(format!("page-{i:04}.png"));
            let rgb = vec![200u8; 30 * 20 * 3];
            image::save_buffer(&path, &rgb, 30, 20, image::ExtendedColorType::Rgb8).unwrap();
            files.push(path);
        }
        let out = dir.join("test.pdf");
        build_pdf(&files, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
        assert!(bytes.len() > 500);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn main() {
    start_esc_watchdog();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            list_windows,
            start_capture,
            stop_capture,
            pick_click_spot,
            capture_preview,
            snap_left,
            snap_self_right,
            open_folder,
            open_privacy_settings,
            activate_self
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}