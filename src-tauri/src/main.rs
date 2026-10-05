// Book Snapper - photographs an e-book window one page at a time.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_KEYUP, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, VIRTUAL_KEY, VK_ESCAPE,
    VK_NEXT, VK_RIGHT, VK_SPACE,
};
use windows::Win32::System::Threading::AttachThreadInput;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetCursorPos, GetForegroundWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, SetCursorPos, SetForegroundWindow, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    SWP_NOZORDER, SW_RESTORE, WS_EX_TOOLWINDOW,
};

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

// ---------- window listing ----------

#[derive(Serialize)]
struct WinInfo {
    hwnd: isize,
    title: String,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<WinInfo>);

    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    // skip our own process
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == GetCurrentProcessId() {
        return BOOL(1);
    }
    // skip tool windows
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if ex & WS_EX_TOOLWINDOW.0 != 0 {
        return BOOL(1);
    }
    // skip cloaked windows (invisible UWP ghosts)
    let mut cloaked: u32 = 0;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    );
    if cloaked != 0 {
        return BOOL(1);
    }
    // title
    let mut buf = [0u16; 512];
    let len = GetWindowTextW(hwnd, &mut buf);
    if len <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..len as usize]);
    if title == "Program Manager" || title == "Windows Input Experience" {
        return BOOL(1);
    }
    list.push(WinInfo {
        hwnd: hwnd.0 as isize,
        title,
    });
    BOOL(1)
}

#[tauri::command]
fn list_windows() -> Vec<WinInfo> {
    let mut list: Vec<WinInfo> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

// ---------- capture plumbing ----------

fn window_rect(hwnd: HWND) -> Result<RECT, String> {
    let mut rect = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .map_err(|e| format!("Could not read the window's position: {e}"))?;
    }
    Ok(rect)
}

/// Screenshot the screen area where the window sits. Returns tightly packed RGB bytes.
fn capture_window(hwnd: HWND) -> Result<(Vec<u8>, u32, u32), String> {
    let rect = window_rect(hwnd)?;
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return Err("The book window has no size (is it minimized?)".into());
    }
    unsafe {
        let screen_dc = GetDC(HWND(std::ptr::null_mut()));
        if screen_dc.is_invalid() {
            return Err("Could not access the screen for capture".into());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bmp);

        let blt = BitBlt(mem_dc, 0, 0, w, h, screen_dc, rect.left, rect.top, SRCCOPY);

        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        let got = GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut info,
            DIB_RGB_COLORS,
        );

        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND(std::ptr::null_mut()), screen_dc);

        if blt.is_err() || got == 0 {
            return Err("Screen capture failed".into());
        }

        let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
        for (i, px) in bgra.chunks_exact(4).enumerate() {
            rgb[i * 3] = px[2];
            rgb[i * 3 + 1] = px[1];
            rgb[i * 3 + 2] = px[0];
        }
        Ok((rgb, w as u32, h as u32))
    }
}

fn crop_rgb(
    rgb: &[u8],
    w: u32,
    h: u32,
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
    let _ = h;
    (out, cw, ch)
}

// ---------- focus + input ----------

fn focus_window(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            thread::sleep(Duration::from_millis(500));
        }
        if GetForegroundWindow() != hwnd {
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, None);
            let target_thread = GetWindowThreadProcessId(hwnd, None);
            let _ = AttachThreadInput(fg_thread, target_thread, BOOL(1));
            let _ = SetForegroundWindow(hwnd);
            let _ = BringWindowToTop(hwnd);
            let _ = AttachThreadInput(fg_thread, target_thread, BOOL(0));
            thread::sleep(Duration::from_millis(150));
        }
    }
}

fn send_key(vk: VIRTUAL_KEY) {
    unsafe {
        let mk = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let inputs = [mk(Default::default()), mk(KEYEVENTF_KEYUP)];
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_click(hwnd: HWND, dx: i32, dy: i32) -> Result<(), String> {
    let rect = window_rect(hwnd)?;
    unsafe {
        let _ = SetCursorPos(rect.left + dx, rect.top + dy);
        thread::sleep(Duration::from_millis(60));
        let mk = |flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let inputs = [mk(MOUSEEVENTF_LEFTDOWN), mk(MOUSEEVENTF_LEFTUP)];
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
    Ok(())
}

fn esc_pressed() -> bool {
    unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 }
}

/// Sleep in small slices so Esc / Stop reacts quickly. Returns false if interrupted.
fn wait_interruptible(ms: u64) -> bool {
    let mut left = ms as i64;
    while left > 0 {
        if STOP.load(Ordering::SeqCst) || esc_pressed() {
            return false;
        }
        thread::sleep(Duration::from_millis(100.min(left as u64)));
        left -= 100;
    }
    !(STOP.load(Ordering::SeqCst) || esc_pressed())
}

// ---------- the capture run ----------

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct CaptureArgs {
    hwnd: isize,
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

fn turn_page(args: &CaptureArgs, hwnd: HWND) -> Result<(), String> {
    focus_window(hwnd);
    match args.method.as_str() {
        "pagedown" => send_key(VK_NEXT),
        "space" => send_key(VK_SPACE),
        "click" => send_click(hwnd, args.click_dx, args.click_dy)?,
        _ => send_key(VK_RIGHT),
    }
    Ok(())
}

fn run_capture(app: &AppHandle, args: &CaptureArgs) -> Result<DoneInfo, String> {
    let hwnd = HWND(args.hwnd as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return Err("The book window is gone - was it closed? Pick it again.".into());
        }
    }

    let book = sanitize(&args.book);
    let dir = PathBuf::from(&args.out_dir).join(&book);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create the save folder {}: {e}", dir.display()))?;

    focus_window(hwnd);
    thread::sleep(Duration::from_millis(400));

    let mut prev: Option<Vec<u8>> = None;
    let mut page: u32 = 0;
    let mut saved: Vec<PathBuf> = Vec::new();
    let reason: String;

    loop {
        if STOP.load(Ordering::SeqCst) || esc_pressed() {
            reason = "stopped".into();
            break;
        }
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                if page > 0 {
                    reason = "stopped".into();
                    break;
                }
                return Err("The book window was closed during the run.".into());
            }
        }

        let (rgb, w, h) = capture_window(hwnd)?;

        // Same picture twice in a row = the page stopped turning = end of book.
        if prev.as_deref() == Some(rgb.as_slice()) {
            reason = "end".into();
            break;
        }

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
        turn_page(args, hwnd)?;

        if !wait_interruptible(args.delay_ms) {
            reason = "stopped".into();
            break;
        }
    }

    // The last capture before "end" saved a duplicate of the final page - remove it.
    if reason == "end" && !saved.is_empty() {
        if let Some(last) = saved.pop() {
            let _ = std::fs::remove_file(&last);
            page -= 1;
            if args.split {
                if let Some(last2) = saved.pop() {
                    let _ = std::fs::remove_file(&last2);
                    page -= 1;
                }
            }
        }
    }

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

// ---------- OCR (Windows built-in engine) ----------

fn ocr_image_rgb(
    engine: &windows::Media::Ocr::OcrEngine,
    rgb: &[u8],
    w: u32,
    h: u32,
) -> Result<Vec<String>, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Security::Cryptography::CryptographicBuffer;

    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    for (i, px) in rgb.chunks_exact(3).enumerate() {
        bgra[i * 4] = px[2];
        bgra[i * 4 + 1] = px[1];
        bgra[i * 4 + 2] = px[0];
        bgra[i * 4 + 3] = 255;
    }
    let ibuf = CryptographicBuffer::CreateFromByteArray(&bgra)
        .map_err(|e| format!("buffer: {e}"))?;
    let sb = SoftwareBitmap::CreateCopyFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
    )
    .map_err(|e| format!("bitmap: {e}"))?;
    let result = engine
        .RecognizeAsync(&sb)
        .map_err(|e| format!("recognize: {e}"))?
        .get()
        .map_err(|e| format!("recognize: {e}"))?;
    let mut lines = Vec::new();
    for line in result.Lines().map_err(|e| format!("lines: {e}"))? {
        lines.push(
            line.Text()
                .map_err(|e| format!("line text: {e}"))?
                .to_string(),
        );
    }
    Ok(lines)
}

fn ocr_pages(app: &AppHandle, pages: &[PathBuf], out: &PathBuf) -> Result<(), String> {
    use windows::Media::Ocr::OcrEngine;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    unsafe {
        // This thread may not have WinRT set up yet; a "changed mode" reply is fine.
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
        "Windows OCR is not available (no language pack installed)".to_string()
    })?;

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
        let lines = ocr_image_rgb(&engine, img.as_raw(), img.width(), img.height())?;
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
#[tauri::command]
async fn pick_click_spot(hwnd: isize) -> Result<(i32, i32), String> {
    tauri::async_runtime::spawn_blocking(move || {
        thread::sleep(Duration::from_secs(5));
        let h = HWND(hwnd as *mut c_void);
        let rect = window_rect(h)?;
        let mut pt = POINT::default();
        unsafe {
            GetCursorPos(&mut pt).map_err(|e| format!("Could not read the mouse position: {e}"))?;
        }
        if pt.x < rect.left || pt.x > rect.right || pt.y < rect.top || pt.y > rect.bottom {
            return Err("The mouse was not over the book window. Try again.".into());
        }
        Ok((pt.x - rect.left, pt.y - rect.top))
    })
    .await
    .map_err(|e| format!("Internal error: {e}"))?
}

/// Move a window to the left or right half of its screen (like Win+Left/Right).
fn snap_half(h: HWND, left_side: bool) -> Result<(), String> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };

    unsafe {
        if !IsWindow(h).as_bool() {
            return Err("That window is gone - refresh the list and pick it again.".into());
        }
        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
            thread::sleep(Duration::from_millis(300));
        }

        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return Err("Could not read the screen's size.".into());
        }
        let work = mi.rcWork; // the screen minus the taskbar

        // Windows 10/11 windows have invisible resize borders; compensate so the
        // *visible* window lands exactly on the half-screen edges, like Win+Left.
        let mut wrect = RECT::default();
        GetWindowRect(h, &mut wrect)
            .map_err(|e| format!("Could not read the window's position: {e}"))?;
        let vis = window_rect(h)?;
        let loff = vis.left - wrect.left;
        let roff = wrect.right - vis.right;
        let toff = vis.top - wrect.top;
        let boff = wrect.bottom - vis.bottom;

        let half = (work.right - work.left) / 2;
        let (x_vis, w_vis) = if left_side {
            (work.left, half)
        } else {
            (work.left + half, (work.right - work.left) - half)
        };
        SetWindowPos(
            h,
            HWND(std::ptr::null_mut()),
            x_vis - loff,
            work.top - toff,
            w_vis + loff + roff,
            (work.bottom - work.top) + toff + boff,
            SWP_NOZORDER,
        )
        .map_err(|e| format!("Could not move the window: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
fn snap_left(hwnd: isize) -> Result<(), String> {
    snap_half(HWND(hwnd as *mut c_void), true)
}

/// Snap Book Snapper's own window to the right half.
#[tauri::command]
fn snap_self_right(window: tauri::WebviewWindow) -> Result<(), String> {
    let h = window
        .hwnd()
        .map_err(|e| format!("Could not find my own window: {e}"))?;
    snap_half(HWND(h.0 as *mut c_void), false)
}

#[derive(Serialize)]
struct PreviewShot {
    b64: String,
    w: u32,
    h: u32,
}

/// One test screenshot of the chosen window, for the trim-guides screen.
#[tauri::command]
fn capture_preview(hwnd: isize) -> Result<PreviewShot, String> {
    use base64::Engine;
    use image::ImageEncoder;

    let h = HWND(hwnd as *mut c_void);
    unsafe {
        if !IsWindow(h).as_bool() {
            return Err("That window is gone - refresh the list and pick it again.".into());
        }
    }
    // Bring the book window to the front so our own window isn't in the shot.
    focus_window(h);
    thread::sleep(Duration::from_millis(350));
    let (rgb, w, ht) = capture_window(h)?;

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
    let _ = std::process::Command::new("explorer").arg(path).spawn();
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
        use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-fixtures")
            .join("screenshot.png");
        let img = image::open(&path).unwrap().to_rgb8();
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let engine = windows::Media::Ocr::OcrEngine::TryCreateFromUserProfileLanguages().unwrap();
        let lines = ocr_image_rgb(&engine, img.as_raw(), img.width(), img.height()).unwrap();
        let text = lines.join(" ");
        assert!(
            text.contains("Book Snapper"),
            "OCR did not find expected words in: {text}"
        );
        assert!(text.contains("Start capturing"), "missing button text");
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
            open_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
