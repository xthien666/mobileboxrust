use serde::Serialize;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, SetCursorPos, SetProcessDPIAware,
    SetWindowsHookExW, TranslateMessage, HHOOK, MSG, MSLLHOOKSTRUCT, WH_MOUSE_LL, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

// DISPLAY1 physical bounds: X = 0..1920, Y = 0..1080
// Optional edge-slide trigger zone: bottom-right half of DISPLAY1 (X = 960..1919, Y >= 1078)
const TRIGGER_X_MIN: i32 = 960;
const TRIGGER_X_MAX: i32 = 1919;
const TRIGGER_Y_EDGE: i32 = 1078;
// Center of DISPLAY1 as lock anchor -> +/-540px headroom, never touches taskbar or screen edges
const ANCHOR_X: i32 = 960;
const ANCHOR_Y: i32 = 540;
const PHONE_W: i32 = 1280;
const PHONE_H: i32 = 720;
const LLMHF_INJECTED: u32 = 0x0000_0001;

static KVM_ENABLED: AtomicBool = AtomicBool::new(true);
static EDGE_SLIDE: AtomicBool = AtomicBool::new(false);
static KVM_CONNECTED: AtomicBool = AtomicBool::new(false);
static HOOK_OK: AtomicBool = AtomicBool::new(false);
static HOOK_EVENTS: AtomicU64 = AtomicU64::new(0);
static ON_PHONE: AtomicBool = AtomicBool::new(false);
static ENTERED_BY_EDGE: AtomicBool = AtomicBool::new(false);
// Default pointer position starts comfortably inside Zone 3 (right pane)
static PHONE_X: AtomicI32 = AtomicI32::new(960);
static PHONE_Y: AtomicI32 = AtomicI32::new(360);
static SAVED_PC_X: AtomicI32 = AtomicI32::new(960);
static SAVED_PC_Y: AtomicI32 = AtomicI32::new(540);
static EDGE_PUSH_TICKS: AtomicI32 = AtomicI32::new(0);
static ENTER_MS: AtomicU64 = AtomicU64::new(0);
static ACTIVE_CONN_ID: AtomicU64 = AtomicU64::new(0);

static OUT_TX: OnceLock<Mutex<Option<mpsc::SyncSender<String>>>> = OnceLock::new();

#[derive(Clone, Debug, Serialize)]
pub struct KvmStatus {
    pub enabled: bool,
    pub edge_slide: bool,
    pub toggle_key: String,
    pub connected: bool,
    pub on_phone: bool,
    pub hook_ok: bool,
    pub desktop_ok: bool,
    pub hook_events: u64,
    pub edge: String,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn check_desktop_ok() -> bool {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).is_ok() }
}

pub fn get_status(toggle_key: String) -> KvmStatus {
    KvmStatus {
        enabled: KVM_ENABLED.load(Ordering::Relaxed),
        edge_slide: EDGE_SLIDE.load(Ordering::Relaxed),
        toggle_key,
        connected: KVM_CONNECTED.load(Ordering::Relaxed),
        on_phone: ON_PHONE.load(Ordering::Relaxed),
        hook_ok: HOOK_OK.load(Ordering::Relaxed),
        desktop_ok: check_desktop_ok(),
        hook_events: HOOK_EVENTS.load(Ordering::Relaxed),
        edge: "DISPLAY1 bottom-right".to_string(),
    }
}

pub fn is_connected() -> bool {
    KVM_CONNECTED.load(Ordering::Relaxed)
}

pub fn is_enabled() -> bool {
    KVM_ENABLED.load(Ordering::Relaxed)
}

pub fn is_on_phone() -> bool {
    ON_PHONE.load(Ordering::Relaxed) && KVM_CONNECTED.load(Ordering::Relaxed)
}

pub fn set_enabled(en: bool) {
    KVM_ENABLED.store(en, Ordering::Relaxed);
    if !en && ON_PHONE.load(Ordering::Relaxed) {
        exit_phone();
    }
}

pub fn set_edge_slide(en: bool) {
    EDGE_SLIDE.store(en, Ordering::Relaxed);
    EDGE_PUSH_TICKS.store(0, Ordering::Relaxed);
}

pub fn send_cmd(cmd: String) {
    if let Some(lock) = OUT_TX.get() {
        if let Ok(guard) = lock.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.try_send(cmd);
            }
        }
    }
}

pub fn send_zone3_url(url: &str) -> bool {
    if !is_connected() {
        return false;
    }
    let Some(clean) = crate::security::sanitize_kvm_url(url) else {
        return false;
    };
    send_cmd(format!("L {}\n", clean));
    true
}

fn enter_phone_internal(start_px: i32, start_py: i32, from_edge: bool) {
    if !is_enabled() || !is_connected() || ON_PHONE.load(Ordering::Relaxed) {
        return;
    }
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt).is_ok() } {
        SAVED_PC_X.store(pt.x, Ordering::Relaxed);
        SAVED_PC_Y.store(pt.y, Ordering::Relaxed);
    }
    EDGE_PUSH_TICKS.store(0, Ordering::Relaxed);
    ENTERED_BY_EDGE.store(from_edge, Ordering::Relaxed);
    let px = start_px.clamp(0, PHONE_W - 1);
    let py = start_py.clamp(0, PHONE_H - 1);
    PHONE_X.store(px, Ordering::Relaxed);
    PHONE_Y.store(py, Ordering::Relaxed);
    ENTER_MS.store(now_ms(), Ordering::SeqCst);
    ON_PHONE.store(true, Ordering::SeqCst);
    unsafe {
        let _ = SetCursorPos(ANCHOR_X, ANCHOR_Y);
    }
    send_cmd(format!("E {} {}\n", px, py));
}

pub fn enter_phone_remember() {
    let px = PHONE_X.load(Ordering::Relaxed).clamp(40, PHONE_W - 40);
    let py = PHONE_Y.load(Ordering::Relaxed).clamp(40, PHONE_H - 40);
    enter_phone_internal(px, py, false);
}

pub fn toggle_phone() {
    if ON_PHONE.load(Ordering::Relaxed) {
        exit_phone();
    } else {
        enter_phone_remember();
    }
}

pub fn exit_phone() {
    if ON_PHONE.swap(false, Ordering::SeqCst) {
        EDGE_PUSH_TICKS.store(0, Ordering::Relaxed);
        send_cmd("X\n".to_string());
        let (pc_x, pc_y) = if ENTERED_BY_EDGE.load(Ordering::Relaxed) {
            let px = PHONE_X.load(Ordering::Relaxed).clamp(0, PHONE_W - 1);
            let rx = TRIGGER_X_MIN + (px * (TRIGGER_X_MAX - TRIGGER_X_MIN) / PHONE_W);
            (rx, TRIGGER_Y_EDGE - 24)
        } else {
            (
                SAVED_PC_X.load(Ordering::Relaxed),
                SAVED_PC_Y.load(Ordering::Relaxed),
            )
        };
        unsafe {
            let _ = SetCursorPos(pc_x, pc_y);
        }
    }
}

unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let on_phone = ON_PHONE.load(Ordering::Relaxed);
        let edge_on = EDGE_SLIDE.load(Ordering::Relaxed);

        // Fast-path for PC / CS2 gaming: when not on phone & edge-slide is off, zero work (~5ns)!
        if !on_phone && !edge_on {
            return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
        }

        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        // Never intercept synthetic SetCursorPos events!
        if (info.flags & LLMHF_INJECTED) != 0 {
            return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
        }
        HOOK_EVENTS.fetch_add(1, Ordering::Relaxed);

        if KVM_ENABLED.load(Ordering::Relaxed) && KVM_CONNECTED.load(Ordering::Relaxed) {
            let msg = wparam.0 as u32;

            if !on_phone {
                if edge_on && msg == WM_MOUSEMOVE {
                    let x = info.pt.x;
                    let y = info.pt.y;
                    if x >= TRIGGER_X_MIN && x <= TRIGGER_X_MAX && y >= TRIGGER_Y_EDGE {
                        let ticks = EDGE_PUSH_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
                        if ticks >= 2 {
                            let rel_x = ((x - TRIGGER_X_MIN) as f32
                                / (TRIGGER_X_MAX - TRIGGER_X_MIN) as f32)
                                .clamp(0.0, 1.0);
                            let start_px = (rel_x * (PHONE_W - 1) as f32).round() as i32;
                            enter_phone_internal(start_px, 24, true);
                            return LRESULT(1);
                        }
                    } else {
                        EDGE_PUSH_TICKS.store(0, Ordering::Relaxed);
                    }
                }
            } else {
                // Cursor is currently controlling SM-G5700!
                match msg {
                    WM_MOUSEMOVE => {
                        let dx = info.pt.x - ANCHOR_X;
                        let dy = info.pt.y - ANCHOR_Y;
                        if dx == 0 && dy == 0 {
                            return LRESULT(1);
                        }
                        let elapsed = now_ms().saturating_sub(ENTER_MS.load(Ordering::Relaxed));
                        if elapsed < 80 && (dx.abs() > 220 || dy.abs() > 220) {
                            return LRESULT(1);
                        }
                        let nx =
                            (PHONE_X.load(Ordering::Relaxed) + (dx * 11) / 10).clamp(0, PHONE_W - 1);
                        let ny_raw = PHONE_Y.load(Ordering::Relaxed) + (dy * 11) / 10;

                        // Only allow top-edge return when edge_slide is explicitly enabled
                        if edge_on && elapsed >= 150 && ny_raw < -14 {
                            PHONE_X.store(nx, Ordering::Relaxed);
                            exit_phone();
                            return LRESULT(1);
                        }

                        let ny = ny_raw.clamp(0, PHONE_H - 1);
                        PHONE_X.store(nx, Ordering::Relaxed);
                        PHONE_Y.store(ny, Ordering::Relaxed);
                        send_cmd(format!("M {} {}\n", nx, ny));
                        return LRESULT(1);
                    }
                    WM_LBUTTONDOWN => {
                        let x = PHONE_X.load(Ordering::Relaxed);
                        let y = PHONE_Y.load(Ordering::Relaxed);
                        send_cmd(format!("D {} {}\n", x, y));
                        return LRESULT(1);
                    }
                    WM_LBUTTONUP => {
                        let x = PHONE_X.load(Ordering::Relaxed);
                        let y = PHONE_Y.load(Ordering::Relaxed);
                        send_cmd(format!("U {} {}\n", x, y));
                        return LRESULT(1);
                    }
                    WM_RBUTTONDOWN => {
                        send_cmd("R\n".to_string());
                        return LRESULT(1);
                    }
                    WM_RBUTTONUP => {
                        return LRESULT(1);
                    }
                    WM_MOUSEWHEEL => {
                        let x = PHONE_X.load(Ordering::Relaxed);
                        let y = PHONE_Y.load(Ordering::Relaxed);
                        let raw_delta = ((info.mouseData >> 16) as u16) as i16;
                        send_cmd(format!("W {} {} {}\n", x, y, raw_delta));
                        return LRESULT(1);
                    }
                    _ => {}
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn handle_client(mut stream: TcpStream, conn_id: u64, lan_pin: String) {
    let _ = stream.set_nodelay(true);
    let is_loopback = stream
        .peer_addr()
        .map(|a| a.ip().is_loopback())
        .unwrap_or(false);

    // Non-loopback KVM clients (LAN mode) MUST authenticate with `AUTH <pin>\n` before hijacking OUT_TX!
    if !is_loopback {
        if lan_pin.is_empty() {
            return;
        }
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let Ok(reader_stream) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(reader_stream);
        let mut auth_line = String::new();
        let Ok(n) = reader.read_line(&mut auth_line) else {
            return;
        };
        if n == 0 || n > 128 {
            return;
        }
        let supplied = auth_line
            .trim()
            .strip_prefix("AUTH ")
            .unwrap_or("");
        if !crate::security::ct_eq(supplied.as_bytes(), lan_pin.as_bytes()) {
            return;
        }
        let _ = stream.set_read_timeout(None);
    }

    let (tx, rx) = mpsc::sync_channel::<String>(256);
    if let Some(lock) = OUT_TX.get() {
        if let Ok(mut g) = lock.lock() {
            *g = Some(tx);
        }
    }
    ACTIVE_CONN_ID.store(conn_id, Ordering::SeqCst);
    KVM_CONNECTED.store(true, Ordering::SeqCst);

    while let Ok(cmd) = rx.recv() {
        if stream.write_all(cmd.as_bytes()).is_err() {
            break;
        }
    }

    if ACTIVE_CONN_ID.load(Ordering::SeqCst) == conn_id {
        KVM_CONNECTED.store(false, Ordering::SeqCst);
        if ON_PHONE.load(Ordering::Relaxed) {
            exit_phone();
        }
        if let Some(lock) = OUT_TX.get() {
            if let Ok(mut g) = lock.lock() {
                *g = None;
            }
        }
    }
}

pub fn start(port: u16, bind_lan: bool, lan_pin: String, enabled: bool, edge_slide: bool) {
    let _ = OUT_TX.set(Mutex::new(None));
    KVM_ENABLED.store(enabled, Ordering::Relaxed);
    EDGE_SLIDE.store(edge_slide, Ordering::Relaxed);

    unsafe {
        let _ = SetProcessDPIAware();
    }

    // Thread 1: TCP KVM server (binds strictly to 127.0.0.1 unless LAN + PIN opted in!)
    let bind_host = if bind_lan && !lan_pin.is_empty() {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    thread::spawn(move || {
        let mut next_id: u64 = 1;
        if let Ok(listener) = TcpListener::bind((bind_host, port)) {
            for stream in listener.incoming().flatten() {
                let cid = next_id;
                next_id += 1;
                let pin_clone = lan_pin.clone();
                thread::spawn(move || handle_client(stream, cid, pin_clone));
            }
        }
    });

    // Thread 2: Low-Level Mouse Hook (0.00% idle CPU)
    thread::spawn(|| unsafe {
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        match SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), hmod, 0) {
            Ok(_hook) => {
                HOOK_OK.store(true, Ordering::SeqCst);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            Err(_) => {
                HOOK_OK.store(false, Ordering::SeqCst);
            }
        }
    });
}
