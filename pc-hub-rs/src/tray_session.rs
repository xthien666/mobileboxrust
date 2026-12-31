use crate::{kvm_bridge, phone::PhoneBridge};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread;
use std::time::Duration;
use tokio::sync::Notify;
use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, UnregisterPowerSettingNotification, POWERBROADCAST_SETTING,
};
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, HICON,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE, REGISTER_NOTIFICATION_FLAGS,
    SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND, WM_DESTROY, WM_ENDSESSION,
    WM_LBUTTONDBLCLK, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_WTSSESSION_CHANGE,
    WNDCLASSW, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};

// GUID_CONSOLE_DISPLAY_STATE {6FE69556-704A-47A0-8F24-C28D936FDA47}
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

const WM_TRAY_ICON: u32 = WM_APP + 101;
const ID_TRAY_OPEN: usize = 1001;
const ID_TRAY_KVM: usize = 1002;
const ID_TRAY_AUTOSLEEP: usize = 1003;
const ID_TRAY_RECONNECT: usize = 1004;
const ID_TRAY_WAKE: usize = 1005;
const ID_TRAY_QUIT: usize = 1006;

static AUTO_SLEEP_PHONE: AtomicBool = AtomicBool::new(true);
static PHONE_HANDLE: OnceLock<PhoneBridge> = OnceLock::new();
static HUB_PORT: OnceLock<u16> = OnceLock::new();
static SHUTDOWN_NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();

pub fn set_auto_sleep(enabled: bool) {
    AUTO_SLEEP_PHONE.store(enabled, Ordering::Relaxed);
}

pub fn is_auto_sleep() -> bool {
    AUTO_SLEEP_PHONE.load(Ordering::Relaxed)
}

fn open_hub_browser() {
    let port = HUB_PORT.get().copied().unwrap_or(8765);
    let url: Vec<u16> = format!("http://127.0.0.1:{}/\0", port)
        .encode_utf16()
        .collect();
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Builds a crisp 16x16 Cosmic Cyan/Violet tray icon directly in memory (zero .ico resource dependency).
unsafe fn build_cosmic_icon() -> HICON {
    let mut xor_bits = [0u8; 16 * 16 * 4]; // BGRA
    let and_bits = [0u8; 16 * 2]; // opaque mask
    for y in 0..16usize {
        for x in 0..16usize {
            let idx = (y * 16 + x) * 4;
            let dx = x as f32 - 7.5;
            let dy = y as f32 - 7.5;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > 7.6 {
                // Dark deep space border
                xor_bits[idx] = 0x18;
                xor_bits[idx + 1] = 0x0A;
                xor_bits[idx + 2] = 0x08;
                xor_bits[idx + 3] = 0x00;
            } else if dist > 5.8 {
                // Glowing cyan/violet ring
                xor_bits[idx] = 0xF8; // B
                xor_bits[idx + 1] = 0xBD; // G
                xor_bits[idx + 2] = 0x38; // R
                xor_bits[idx + 3] = 0xFF;
            } else if dist < 2.6 {
                // Bright golden star core
                xor_bits[idx] = 0x47;
                xor_bits[idx + 1] = 0xE0;
                xor_bits[idx + 2] = 0xFD;
                xor_bits[idx + 3] = 0xFF;
            } else {
                // Deep cosmic indigo interior
                xor_bits[idx] = 0x48;
                xor_bits[idx + 1] = 0x1B;
                xor_bits[idx + 2] = 0x16;
                xor_bits[idx + 3] = 0xFF;
            }
        }
    }
    CreateIcon(None, 16, 16, 1, 32, and_bits.as_ptr(), xor_bits.as_ptr()).unwrap_or_default()
}

fn on_pc_inactive() {
    if !AUTO_SLEEP_PHONE.load(Ordering::Relaxed) {
        return;
    }
    kvm_bridge::exit_phone();
    if let Some(ph) = PHONE_HANDLE.get() {
        let ph = ph.clone();
        thread::spawn(move || ph.enter_standby_dim());
    }
}

fn on_pc_active() {
    if let Some(ph) = PHONE_HANDLE.get() {
        let ph = ph.clone();
        thread::spawn(move || {
            ph.exit_standby_dim();
            ph.ensure_usb_ready();
        });
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let kvm_flag = if kvm_bridge::is_enabled() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };
    let sleep_flag = if AUTO_SLEEP_PHONE.load(Ordering::Relaxed) {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };

    let port = HUB_PORT.get().copied().unwrap_or(8765);
    let open_lbl: Vec<u16> = format!("Mở PC Hub (127.0.0.1:{})\0", port)
        .encode_utf16()
        .collect();
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_OPEN, PCWSTR(open_lbl.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, kvm_flag, ID_TRAY_KVM, w!("Điều khiển điện thoại (phím F9)"));
    let _ = AppendMenuW(
        menu,
        sleep_flag,
        ID_TRAY_AUTOSLEEP,
        w!("Tự làm tối ĐT khi khóa / tắt màn hình PC"),
    );
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_RECONNECT, w!("Kết nối lại USB ADB Reverse"));
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_WAKE, w!("Đánh thức màn hình SM-G5700"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_QUIT, w!("Thoát PC Hub"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONDBLCLK {
                open_hub_browser();
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_TRAY_OPEN => open_hub_browser(),
                ID_TRAY_KVM => {
                    let next = !kvm_bridge::is_enabled();
                    kvm_bridge::set_enabled(next);
                }
                ID_TRAY_AUTOSLEEP => {
                    let next = !AUTO_SLEEP_PHONE.load(Ordering::Relaxed);
                    AUTO_SLEEP_PHONE.store(next, Ordering::Relaxed);
                }
                ID_TRAY_RECONNECT => {
                    if let Some(ph) = PHONE_HANDLE.get() {
                        let ph = ph.clone();
                        thread::spawn(move || ph.force_reconnect_adb());
                    }
                }
                ID_TRAY_WAKE => {
                    if let Some(ph) = PHONE_HANDLE.get() {
                        let ph = ph.clone();
                        thread::spawn(move || ph.exit_standby_dim());
                    }
                }
                ID_TRAY_QUIT => {
                    let nid = NOTIFYICONDATAW {
                        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                        hWnd: hwnd,
                        uID: 1,
                        ..Default::default()
                    };
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                    let _ = DestroyWindow(hwnd);
                    PostQuitMessage(0);
                    if let Some(n) = SHUTDOWN_NOTIFY.get() {
                        n.notify_one();
                    }
                    // Safety fallback exit after Axum graceful shutdown finishes (or if background hooks keep running)
                    thread::spawn(|| {
                        thread::sleep(Duration::from_millis(600));
                        std::process::exit(0);
                    });
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_WTSSESSION_CHANGE => {
            let code = wparam.0 as u32;
            if code == WTS_SESSION_LOCK {
                on_pc_inactive();
            } else if code == WTS_SESSION_UNLOCK {
                on_pc_active();
            }
            return LRESULT(0);
        }
        WM_POWERBROADCAST => {
            let ev = wparam.0 as u32;
            if ev == PBT_APMSUSPEND {
                on_pc_inactive();
            } else if ev == PBT_APMRESUMEAUTOMATIC || ev == PBT_APMRESUMESUSPEND {
                on_pc_active();
            } else if ev == PBT_POWERSETTINGCHANGE && lparam.0 != 0 {
                let pbs = &*(lparam.0 as *const POWERBROADCAST_SETTING);
                if pbs.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && pbs.DataLength >= 4 {
                    let state = std::ptr::read_unaligned(pbs.Data.as_ptr() as *const u32);
                    if state == 0 {
                        // PC monitor turned off -> dim phone cleanly!
                        on_pc_inactive();
                    } else if state == 1 {
                        // PC monitor woke up -> restore phone!
                        on_pc_active();
                    }
                }
            }
            return LRESULT(1);
        }
        WM_QUERYENDSESSION => {
            // Windows is shutting down or restarting -> put SM-G5700 display to deep sleep cleanly (bounded wait)!
            if AUTO_SLEEP_PHONE.load(Ordering::Relaxed) {
                kvm_bridge::exit_phone();
                if let Some(ph) = PHONE_HANDLE.get() {
                    let ph = ph.clone();
                    let (tx, rx) = mpsc::channel::<()>();
                    thread::spawn(move || {
                        ph.sleep_screen_for_shutdown();
                        let _ = tx.send(());
                    });
                    let _ = rx.recv_timeout(Duration::from_millis(800));
                }
            }
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 && AUTO_SLEEP_PHONE.load(Ordering::Relaxed) {
                if let Some(ph) = PHONE_HANDLE.get() {
                    let ph = ph.clone();
                    thread::spawn(move || ph.sleep_screen_for_shutdown());
                }
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn start(port: u16, phone: PhoneBridge, auto_sleep: bool, shutdown_notify: Arc<Notify>) {
    let _ = HUB_PORT.set(port);
    let _ = PHONE_HANDLE.set(phone);
    let _ = SHUTDOWN_NOTIFY.set(shutdown_notify);
    AUTO_SLEEP_PHONE.store(auto_sleep, Ordering::Relaxed);

    thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls_name = w!("PcHubRustTrayWindowV4");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            cls_name,
            w!("PC Hub Tray"),
            Default::default(),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        // Register for Windows Lock/Unlock + Monitor Display Off/On power events
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        let hpower = RegisterPowerSettingNotification(
            windows::Win32::Foundation::HANDLE(hwnd.0),
            &GUID_CONSOLE_DISPLAY_STATE,
            REGISTER_NOTIFICATION_FLAGS(0),
        );

        let hicon = build_cosmic_icon();
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: hicon,
            ..Default::default()
        };
        let tip: Vec<u16> = "PC Hub v4 (Rust) — Bấm F9 điều khiển SM-G5700\0"
            .encode_utf16()
            .collect();
        let copy_len = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        if !hicon.0.is_null() {
            let _ = DestroyIcon(hicon);
        }
        let _ = WTSUnRegisterSessionNotification(hwnd);
        if let Ok(hp) = hpower {
            let _ = UnregisterPowerSettingNotification(hp);
        }
    });
}
