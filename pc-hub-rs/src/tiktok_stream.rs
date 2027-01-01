use image::codecs::jpeg::JpegEncoder;
use image::ExtendedColorType;
use serde::Serialize;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject,
    GetDC, ReleaseDC, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE, SRCCOPY,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetClientRect, GetForegroundWindow, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetWindowPos, ShowWindow, HWND_BOTTOM, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SW_SHOWNOACTIVATE, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEWHEEL,
};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const PW_CLIENTONLY_FULL: u32 = 0x00000003; // PW_CLIENTONLY (1) | PW_RENDERFULLCONTENT (2)
const STREAM_W: i32 = 460;
const STREAM_H: i32 = 640;
const WIN_W: i32 = 460;
const WIN_H: i32 = 682;
const JPEG_QUALITY: u8 = 68;
const TARGET_FRAME_MS: u64 = 45; // ~22 FPS (smooth video, <1.5% PC CPU, ~400 KB/s over USB)

#[derive(Clone, Debug, Serialize, Default)]
pub struct TikTokStreamStatus {
    pub active: bool,
    pub window_found: bool,
    pub minimized: bool,
    pub viewers: usize,
    pub fps: u32,
    pub frame_kb: u32,
    pub message: String,
}

#[derive(Clone)]
pub struct TikTokStreamer {
    data_dir: PathBuf,
    port: u16,
    ws_token: String,
    active: Arc<AtomicBool>,
    viewers: Arc<AtomicUsize>,
    hwnd_raw: Arc<Mutex<isize>>,
    last_launch_ms: Arc<AtomicU64>,
    status: Arc<Mutex<TikTokStreamStatus>>,
    frame_tx: watch::Sender<Arc<Vec<u8>>>,
    frame_rx: watch::Receiver<Arc<Vec<u8>>>,
}

fn now_ms_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn find_browser_exe() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(pf) = std::env::var("ProgramFiles") {
        candidates.push(PathBuf::from(&pf).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
        candidates.push(PathBuf::from(&pf).join(r"Google\Chrome\Application\chrome.exe"));
        candidates.push(PathBuf::from(&pf).join(r"Microsoft\Edge\Application\msedge.exe"));
    }
    if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
        candidates.push(PathBuf::from(&pf86).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
        candidates.push(PathBuf::from(&pf86).join(r"Google\Chrome\Application\chrome.exe"));
        candidates.push(PathBuf::from(&pf86).join(r"Microsoft\Edge\Application\msedge.exe"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(&local).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
        candidates.push(PathBuf::from(&local).join(r"Google\Chrome\Application\chrome.exe"));
    }
    candidates.into_iter().find(|p| p.exists())
}

struct EnumCtx {
    best_portrait: isize,
    best_any: isize,
    all_portraits: Vec<isize>,
}

unsafe extern "system" fn enum_tiktok_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumCtx);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 || len > 512 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let n = GetWindowTextW(hwnd, &mut buf);
    if n <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
    if title.contains("tiktok") && !title.contains("pc hub") && !title.contains("antigravity") {
        let iconic = IsIconic(hwnd).as_bool();
        if iconic {
            // Minimized windows have GetClientRect = 0x0 -> still accept so capture worker immediately rescues off-screen!
            ctx.all_portraits.push(hwnd.0 as isize);
            if ctx.best_portrait == 0 {
                ctx.best_portrait = hwnd.0 as isize;
            }
            if ctx.best_any == 0 {
                ctx.best_any = hwnd.0 as isize;
            }
            return BOOL(1);
        }
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_ok() {
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w >= 200 && h >= 300 {
                // Strongly prefer our compact portrait --app window (height > width)!
                if h > w {
                    ctx.all_portraits.push(hwnd.0 as isize);
                    if ctx.best_portrait == 0 {
                        ctx.best_portrait = hwnd.0 as isize;
                    }
                }
                if ctx.best_any == 0 {
                    ctx.best_any = hwnd.0 as isize;
                }
            }
        } else if ctx.best_any == 0 {
            ctx.best_any = hwnd.0 as isize;
        }
    }
    BOOL(1)
}

fn find_tiktok_hwnd() -> Option<HWND> {
    let mut ctx = EnumCtx {
        best_portrait: 0,
        best_any: 0,
        all_portraits: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_tiktok_cb), LPARAM((&mut ctx as *mut EnumCtx) as isize));
    }
    // Auto-close any duplicate portrait TikTok window (e.g., Brave crash-restored ghost window!)
    if ctx.all_portraits.len() > 1 {
        let keep = ctx.all_portraits[0];
        for &dup in &ctx.all_portraits[1..] {
            if dup != 0 && dup != keep {
                unsafe {
                    let h = HWND(dup as *mut core::ffi::c_void);
                    let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
    let chosen = if ctx.best_portrait != 0 {
        ctx.best_portrait
    } else {
        ctx.best_any
    };
    if chosen != 0 {
        Some(HWND(chosen as *mut core::ffi::c_void))
    } else {
        None
    }
}

/// Clears Brave crash-restore sessions AND stale MV3 Service Worker ScriptCache in tiktok-pc-profile
/// (keeps Cookies/Login Data 100% intact so user stays logged in, while ensuring bg_v18.js always runs fresh!).
fn clear_brave_crash_sessions(profile_dir: &PathBuf) {
    let def = profile_dir.join("Default");
    let _ = std::fs::remove_dir_all(def.join("Sessions"));
    // Wipe the entire MV3 Service Worker folder (Database + ScriptCache) — keeps Cookies/Login 100% intact
    // while preventing Brave 159+ ERR_CACHE_MISS / stale ws_token on relaunch!
    let _ = std::fs::remove_dir_all(def.join("Service Worker"));
    for name in ["Current Session", "Current Tabs", "Last Session", "Last Tabs"] {
        let _ = std::fs::remove_file(def.join(name));
    }
    let prefs_path = def.join("Preferences");
    if let Ok(txt) = std::fs::read_to_string(&prefs_path) {
        if txt.contains("\"Crashed\"") {
            let fixed = txt.replace("\"exit_type\":\"Crashed\"", "\"exit_type\":\"Normal\"");
            let _ = std::fs::write(&prefs_path, fixed);
        }
    }
}

fn find_chrome_render_child(parent: HWND) -> HWND {
    unsafe {
        let cls = wide_null("Chrome_RenderWidgetHostHWND");
        if let Ok(child) = FindWindowExW(parent, HWND::default(), PCWSTR(cls.as_ptr()), PCWSTR::null()) {
            if !child.0.is_null() {
                return child;
            }
        }
    }
    parent
}

/// Computes the exact Brave/Chrome `--app` PWA custom titlebar height to slice off (so video fills 100% black frame!).
fn brave_titlebar_crop_px(hwnd: HWND, ch: i32) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let dpi = if dpi == 0 { 96 } else { dpi };
        // Brave --app draws a 34dp white PWA titlebar + ~4dp top seam -> 38dp cleanly removes every white pixel
        let crop = ((38 * dpi) / 96) as i32;
        crop.clamp(0, (ch / 6).max(0))
    }
}

/// Computes the exact source crop rectangle `(sx, sy, sw, sh)` inside client `(cw, ch)` with Brave titlebar removed and exact 9:16 ratio.
fn compute_916_crop(hwnd: HWND, cw: i32, ch: i32) -> (i32, i32, i32, i32) {
    let top_crop = brave_titlebar_crop_px(hwnd, ch);
    let eff_h = (ch - top_crop).max(120);
    let target_ratio = (STREAM_W as f32) / (STREAM_H as f32);
    let src_ratio = (cw as f32) / (eff_h as f32);
    if src_ratio > target_ratio + 0.02 {
        let crop_w = ((eff_h as f32) * target_ratio).round() as i32;
        let crop_w = crop_w.clamp(120, cw);
        ((cw - crop_w) / 2, top_crop, crop_w, eff_h)
    } else if src_ratio < target_ratio - 0.02 {
        let crop_h = ((cw as f32) / target_ratio).round() as i32;
        let crop_h = crop_h.clamp(180, eff_h);
        (0, top_crop + (eff_h - crop_h) / 2, cw, crop_h)
    } else {
        (0, top_crop, cw, eff_h)
    }
}

fn capture_window_jpeg_360x640(hwnd: HWND) -> Option<Vec<u8>> {
    unsafe {
        if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_err() {
            return None;
        }
        let cw = rc.right - rc.left;
        let ch = rc.bottom - rc.top;
        if cw < 120 || ch < 180 {
            return None;
        }

        let screen_dc = GetDC(HWND::default());
        if screen_dc.0.is_null() {
            return None;
        }

        let src_dc = CreateCompatibleDC(screen_dc);
        if src_dc.0.is_null() {
            let _ = ReleaseDC(HWND::default(), screen_dc);
            return None;
        }
        let src_bmp = CreateCompatibleBitmap(screen_dc, cw, ch);
        if src_bmp.0.is_null() {
            let _ = DeleteDC(src_dc);
            let _ = ReleaseDC(HWND::default(), screen_dc);
            return None;
        }
        let old_src = SelectObject(src_dc, src_bmp);

        // PW_CLIENTONLY | PW_RENDERFULLCONTENT captures live DirectComposition GPU video even behind other windows!
        let ok = PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(PW_CLIENTONLY_FULL)).as_bool();

        let mut jpg_bytes: Option<Vec<u8>> = None;
        if ok {
            // Prepare 460x640 32-bit top-down DIB section
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: STREAM_W,
                biHeight: -STREAM_H, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
            let dst_dc = CreateCompatibleDC(screen_dc);
            if !dst_dc.0.is_null() {
                if let Ok(dst_bmp) = CreateDIBSection(
                    dst_dc,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut bits_ptr,
                    None,
                    0,
                ) {
                    let old_dst = SelectObject(dst_dc, dst_bmp);
                    let _ = SetStretchBltMode(dst_dc, HALFTONE);
                    let _ = SetBrushOrgEx(dst_dc, 0, 0, None);

                    // Crop out the white Brave --app titlebar AND keep exact centered 9:16 proportion!
                    let (sx, sy, sw, sh) = compute_916_crop(hwnd, cw, ch);

                    let _ = StretchBlt(
                        dst_dc,
                        0,
                        0,
                        STREAM_W,
                        STREAM_H,
                        src_dc,
                        sx,
                        sy,
                        sw,
                        sh,
                        SRCCOPY,
                    );

                    if !bits_ptr.is_null() {
                        let npx = (STREAM_W * STREAM_H) as usize;
                        let bgra = std::slice::from_raw_parts(bits_ptr as *const u8, npx * 4);
                        let mut rgb = Vec::with_capacity(npx * 3);
                        for px in bgra.chunks_exact(4) {
                            rgb.push(px[2]); // R
                            rgb.push(px[1]); // G
                            rgb.push(px[0]); // B
                        }
                        let mut out = Vec::with_capacity(28 * 1024);
                        let mut enc = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
                        if enc
                            .encode(&rgb, STREAM_W as u32, STREAM_H as u32, ExtendedColorType::Rgb8)
                            .is_ok()
                        {
                            jpg_bytes = Some(out);
                        }
                    }

                    SelectObject(dst_dc, old_dst);
                    let _ = DeleteObject(dst_bmp);
                }
                let _ = DeleteDC(dst_dc);
            }
        }

        SelectObject(src_dc, old_src);
        let _ = DeleteObject(src_bmp);
        let _ = DeleteDC(src_dc);
        let _ = ReleaseDC(HWND::default(), screen_dc);
        jpg_bytes
    }
}

impl TikTokStreamer {
    pub fn new(data_dir: PathBuf, port: u16, ws_token: String) -> Self {
        let _ = crate::tiktok_ext::ensure_audio_extension(&data_dir, port, &ws_token);
        let (frame_tx, frame_rx) = watch::channel(Arc::new(Vec::new()));
        let s = Self {
            data_dir,
            port,
            ws_token,
            active: Arc::new(AtomicBool::new(false)),
            viewers: Arc::new(AtomicUsize::new(0)),
            hwnd_raw: Arc::new(Mutex::new(0)),
            last_launch_ms: Arc::new(AtomicU64::new(0)),
            status: Arc::new(Mutex::new(TikTokStreamStatus {
                message: "Chưa bật TikTok PC Stream.".into(),
                ..Default::default()
            })),
            frame_tx,
            frame_rx,
        };
        s.spawn_capture_worker();
        s
    }

    pub fn subscribe(&self) -> (watch::Receiver<Arc<Vec<u8>>>, ViewerGuard) {
        self.viewers.fetch_add(1, Ordering::Relaxed);
        (
            self.frame_rx.clone(),
            ViewerGuard {
                viewers: self.viewers.clone(),
            },
        )
    }

    pub fn get_status(&self) -> TikTokStreamStatus {
        let mut st = self.status.lock().map(|s| s.clone()).unwrap_or_default();
        st.active = self.active.load(Ordering::Relaxed);
        st.viewers = self.viewers.load(Ordering::Relaxed);
        st
    }

    pub fn start(&self, launch_if_missing: bool) -> TikTokStreamStatus {
        self.active.store(true, Ordering::SeqCst);
        let mut hwnd = find_tiktok_hwnd();
        if hwnd.is_none() && launch_if_missing {
            let now = now_ms_u64();
            let prev_launch = self.last_launch_ms.load(Ordering::Relaxed);
            if now.saturating_sub(prev_launch) < 5500 {
                // Cooldown prevents 2 rapid /api/tiktok/start calls from opening 2 duplicate Brave windows!
                if let Ok(mut st) = self.status.lock() {
                    st.active = true;
                    st.message = "Đang khởi động cửa sổ TikTok trên PC...".into();
                }
                return self.get_status();
            }
            if let Some(browser) = find_browser_exe() {
                self.last_launch_ms.store(now, Ordering::SeqCst);
                let profile_dir = self.data_dir.join("tiktok-pc-profile");
                let _ = std::fs::create_dir_all(&profile_dir);
                clear_brave_crash_sessions(&profile_dir);
                let ext_dir = crate::tiktok_ext::ensure_audio_extension(&self.data_dir, self.port, &self.ws_token);
                let user_data_arg = format!("--user-data-dir={}", profile_dir.display());
                let ext_arg = format!("--load-extension={}", ext_dir.display());
                let _ = Command::new(browser)
                    .args([
                        "--app=https://www.tiktok.com/foryou",
                        "--window-size=460,682",
                        "--window-position=1400,40",
                        "--no-first-run",
                        "--no-default-browser-check",
                        "--disable-session-crashed-bubble",
                        "--hide-crash-restore-bubble",
                        "--autoplay-policy=no-user-gesture-required",
                        "--disable-backgrounding-occluded-windows",
                        "--disable-renderer-backgrounding",
                        "--disable-background-timer-throttling",
                        "--disable-features=CalculateNativeWinOcclusion,UseEcoQoSForBackgroundProcess,BraveP3A,BraveLocalhostAccessPermission,DisableLoadExtensionCommandLineSwitch",
                        &ext_arg,
                        &user_data_arg,
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
                if let Ok(mut st) = self.status.lock() {
                    st.active = true;
                    st.message = "Đang mở cửa sổ TikTok trên PC (chờ 2–3 giây)...".into();
                }
                return self.get_status();
            } else {
                self.active.store(false, Ordering::SeqCst);
                if let Ok(mut st) = self.status.lock() {
                    st.active = false;
                    st.message = "Không tìm thấy Brave / Chrome / Edge trên PC.".into();
                }
                return self.get_status();
            }
        }
        if let Some(h) = hwnd.take() {
            unsafe {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        h,
                        HWND_BOTTOM,
                        -2400,
                        40,
                        WIN_W,
                        WIN_H,
                        SWP_NOACTIVATE,
                    );
                } else {
                    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        h,
                        HWND_TOP,
                        0,
                        0,
                        WIN_W,
                        WIN_H,
                        SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
            }
            if let Ok(mut hr) = self.hwnd_raw.lock() {
                *hr = h.0 as isize;
            }
        }
        if let Ok(mut st) = self.status.lock() {
            st.active = true;
            st.message = "Đang stream TikTok 360×640 từ PC sang Ô 3!".into();
        }
        self.get_status()
    }

    pub fn stop(&self, close_window: bool) -> TikTokStreamStatus {
        self.active.store(false, Ordering::SeqCst);
        if close_window {
            let raw = self.hwnd_raw.lock().map(|v| *v).unwrap_or(0);
            if raw != 0 {
                let h = HWND(raw as *mut core::ffi::c_void);
                unsafe {
                    if IsWindow(h).as_bool() {
                        let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            if let Ok(mut hr) = self.hwnd_raw.lock() {
                *hr = 0;
            }
        }
        if let Ok(mut st) = self.status.lock() {
            st.active = false;
            st.fps = 0;
            st.message = if close_window {
                "Đã tắt hẳn TikTok PC & dừng stream (0% CPU).".into()
            } else {
                "Đã tạm dừng stream TikTok (0% CPU).".into()
            };
        }
        self.get_status()
    }

    pub fn send_input(&self, action: &str, nx: Option<f32>, ny: Option<f32>) -> bool {
        let mut raw = self.hwnd_raw.lock().map(|v| *v).unwrap_or(0);
        let mut hwnd = if raw != 0 {
            let h = HWND(raw as *mut core::ffi::c_void);
            if unsafe { IsWindow(h).as_bool() } {
                Some(h)
            } else {
                None
            }
        } else {
            None
        };
        if hwnd.is_none() {
            hwnd = find_tiktok_hwnd();
            if let Some(h) = hwnd {
                raw = h.0 as isize;
                if let Ok(mut hr) = self.hwnd_raw.lock() {
                    *hr = raw;
                }
            }
        }
        let Some(top_hwnd) = hwnd else {
            return false;
        };
        let target = find_chrome_render_child(top_hwnd);

        unsafe {
            match action {
                "next" => {
                    // WM_MOUSEWHEEL requires SCREEN coordinates (GetWindowRect center!) -> works even off-screen at (-2400, 40)!
                    let mut wr = RECT::default();
                    let _ = GetWindowRect(top_hwnd, &mut wr);
                    let sx = (wr.left + wr.right) / 2;
                    let sy = (wr.top + wr.bottom) / 2;
                    let lp = LPARAM((((sy as i16) as u16 as isize) << 16) | (((sx as i16) as u16 as isize) & 0xFFFF));
                    let wp = WPARAM(((-120i16 as u16) as usize) << 16);
                    let _ = PostMessageW(target, WM_MOUSEWHEEL, wp, lp);
                    let _ = PostMessageW(target, WM_KEYDOWN, WPARAM(0x28), LPARAM(0x01500001));
                    let _ = PostMessageW(target, WM_KEYUP, WPARAM(0x28), LPARAM(0xC1500001));
                    true
                }
                "prev" => {
                    let mut wr = RECT::default();
                    let _ = GetWindowRect(top_hwnd, &mut wr);
                    let sx = (wr.left + wr.right) / 2;
                    let sy = (wr.top + wr.bottom) / 2;
                    let lp = LPARAM((((sy as i16) as u16 as isize) << 16) | (((sx as i16) as u16 as isize) & 0xFFFF));
                    let wp = WPARAM(((120i16 as u16) as usize) << 16);
                    let _ = PostMessageW(target, WM_MOUSEWHEEL, wp, lp);
                    let _ = PostMessageW(target, WM_KEYDOWN, WPARAM(0x26), LPARAM(0x01480001));
                    let _ = PostMessageW(target, WM_KEYUP, WPARAM(0x26), LPARAM(0xC1480001));
                    true
                }
                "play_pause" => {
                    let _ = PostMessageW(target, WM_KEYDOWN, WPARAM(0x20), LPARAM(0x00390001));
                    let _ = PostMessageW(target, WM_KEYUP, WPARAM(0x20), LPARAM(0xC0390001));
                    true
                }
                "like" => {
                    // TikTok Desktop shortcut: 'L' likes current video!
                    let _ = PostMessageW(target, WM_KEYDOWN, WPARAM(0x4C), LPARAM(0x00260001));
                    let _ = PostMessageW(target, WM_KEYUP, WPARAM(0x4C), LPARAM(0xC0260001));
                    true
                }
                "mute" => {
                    // TikTok Desktop shortcut: 'M' toggles mute!
                    let _ = PostMessageW(target, WM_KEYDOWN, WPARAM(0x4D), LPARAM(0x00320001));
                    let _ = PostMessageW(target, WM_KEYUP, WPARAM(0x4D), LPARAM(0xC0320001));
                    true
                }
                "tap" => {
                    let mut rc = RECT::default();
                    if GetClientRect(top_hwnd, &mut rc).is_err() {
                        return false;
                    }
                    let cw = (rc.right - rc.left).max(1);
                    let ch = (rc.bottom - rc.top).max(1);
                    let (sx, sy, sw, sh) = compute_916_crop(top_hwnd, cw, ch);
                    let px = sx + ((nx.unwrap_or(0.5).clamp(0.0, 1.0) * sw as f32).round() as i32);
                    let py = sy + ((ny.unwrap_or(0.5).clamp(0.0, 1.0) * sh as f32).round() as i32);
                    let lp = LPARAM(((py as isize) << 16) | ((px as isize) & 0xFFFF));
                    let _ = PostMessageW(target, WM_LBUTTONDOWN, WPARAM(1), lp);
                    let _ = PostMessageW(target, WM_LBUTTONUP, WPARAM(0), lp);
                    true
                }
                _ => false,
            }
        }
    }

    fn spawn_capture_worker(&self) {
        let active = self.active.clone();
        let viewers = self.viewers.clone();
        let hwnd_raw = self.hwnd_raw.clone();
        let status = self.status.clone();
        let frame_tx = self.frame_tx.clone();

        thread::spawn(move || {
            let mut frames_in_sec = 0u32;
            let mut fps_timer = Instant::now();
            let mut last_scan = Instant::now() - Duration::from_secs(10);

            loop {
                // Zero-CPU idle when stream is OFF or no phone viewer is watching!
                if !active.load(Ordering::Relaxed) || viewers.load(Ordering::Relaxed) == 0 {
                    thread::sleep(Duration::from_millis(250));
                    frames_in_sec = 0;
                    fps_timer = Instant::now();
                    continue;
                }

                let t0 = Instant::now();
                let mut cur_raw = hwnd_raw.lock().map(|v| *v).unwrap_or(0);
                let valid = if cur_raw != 0 {
                    unsafe { IsWindow(HWND(cur_raw as *mut core::ffi::c_void)).as_bool() }
                } else {
                    false
                };

                if !valid && last_scan.elapsed() >= Duration::from_millis(800) {
                    last_scan = Instant::now();
                    if let Some(found) = find_tiktok_hwnd() {
                        cur_raw = found.0 as isize;
                        if let Ok(mut hr) = hwnd_raw.lock() {
                            *hr = cur_raw;
                        }
                    }
                }

                if cur_raw == 0 {
                    if let Ok(mut st) = status.lock() {
                        st.window_found = false;
                        st.minimized = false;
                        st.fps = 0;
                        st.message = "Đang tìm cửa sổ TikTok trên PC...".into();
                    }
                    thread::sleep(Duration::from_millis(400));
                    continue;
                }

                let hwnd = HWND(cur_raw as *mut core::ffi::c_void);
                let is_min = unsafe { IsIconic(hwnd).as_bool() };
                if is_min {
                    // User clicked Minimize (-) to hide TikTok while gaming/working!
                    // Silently rescue to off-screen (-2400, 40) WITHOUT stealing PC focus so 22 FPS + audio keep running!
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        let _ = SetWindowPos(
                            hwnd,
                            HWND_BOTTOM,
                            -2400,
                            40,
                            WIN_W,
                            WIN_H,
                            SWP_NOACTIVATE,
                        );
                    }
                    thread::sleep(Duration::from_millis(120));
                    continue;
                }
                // If user explicitly clicks TikTok taskbar icon to view/login while parked off-screen, bring it back on-screen!
                unsafe {
                    if GetForegroundWindow() == hwnd {
                        let mut wr = RECT::default();
                        if GetWindowRect(hwnd, &mut wr).is_ok() && wr.left < -800 {
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOP,
                                1400,
                                40,
                                WIN_W,
                                WIN_H,
                                SWP_NOZORDER,
                            );
                        }
                    }
                }

                if let Some(jpg) = capture_window_jpeg_360x640(hwnd) {
                    let kb = (jpg.len() / 1024) as u32;
                    let _ = frame_tx.send(Arc::new(jpg));
                    frames_in_sec += 1;
                    if fps_timer.elapsed() >= Duration::from_secs(1) {
                        let fps = frames_in_sec;
                        frames_in_sec = 0;
                        fps_timer = Instant::now();
                        if let Ok(mut st) = status.lock() {
                            st.window_found = true;
                            st.minimized = false;
                            st.fps = fps;
                            st.frame_kb = kb;
                            st.message = format!("Đang stream {} FPS ({} KB/khung)", fps, kb);
                        }
                    }
                }

                let elapsed = t0.elapsed().as_millis() as u64;
                if elapsed < TARGET_FRAME_MS {
                    thread::sleep(Duration::from_millis(TARGET_FRAME_MS - elapsed));
                }
            }
        });
    }
}

pub struct ViewerGuard {
    viewers: Arc<AtomicUsize>,
}

impl Drop for ViewerGuard {
    fn drop(&mut self) {
        self.viewers.fetch_sub(1, Ordering::Relaxed);
    }
}
