use crate::{clipboard, kvm_bridge};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows::core::{BSTR, PCWSTR};
use windows::Win32::Foundation::{LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ToUnicode, VK_APPS, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_ESCAPE, VK_F9, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_MENU, VK_PACKET,
    VK_PAUSE, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_SCROLL, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_UP, VK_V, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, FindWindowW, GetMessageW, SetWindowsHookExW,
    TranslateMessage, HHOOK, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

// Display-only EVKey/VietKey real state tracker + PC->Phone KVM single-key toggle & keyboard forwarder
static IME_IS_VI: AtomicBool = AtomicBool::new(true);
static HOTKEY_MODE: AtomicU8 = AtomicU8::new(0); // 0 = Ctrl+Shift, 1 = Alt+Z
static KVM_TOGGLE_VK: AtomicU16 = AtomicU16::new(VK_F9.0);
static TOGGLE_HELD: AtomicBool = AtomicBool::new(false);
static ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);

static CTRL_DOWN: AtomicBool = AtomicBool::new(false);
static SHIFT_DOWN: AtomicBool = AtomicBool::new(false);
static ALT_DOWN: AtomicBool = AtomicBool::new(false);
static COMBO_ARMED: AtomicBool = AtomicBool::new(false);
static OTHER_KEY_PRESSED: AtomicBool = AtomicBool::new(false);

static IME_SOURCE: OnceLock<Mutex<String>> = OnceLock::new();

#[derive(Clone, Debug, Serialize)]
pub struct ImeState {
    pub mode: String,
    pub hotkey: String,
    pub app: String,
    pub running: bool,
    pub source: String,
}

fn set_source(s: &str) {
    if let Some(m) = IME_SOURCE.get() {
        if let Ok(mut g) = m.lock() {
            *g = s.to_string();
        }
    }
}

pub fn get_source() -> String {
    IME_SOURCE
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_else(|| "hotkey".to_string())
}

pub fn set_kvm_toggle_key(name: &str) {
    let vk = match name.trim().to_ascii_lowercase().as_str() {
        "insert" | "ins" => VK_INSERT.0,
        "pause" | "break" => VK_PAUSE.0,
        "scrolllock" | "scroll" => VK_SCROLL.0,
        "apps" | "menu" => VK_APPS.0,
        _ => VK_F9.0,
    };
    KVM_TOGGLE_VK.store(vk, Ordering::Relaxed);
}

pub fn get_kvm_toggle_key_str() -> String {
    let vk = KVM_TOGGLE_VK.load(Ordering::Relaxed);
    if vk == VK_INSERT.0 {
        "Insert".to_string()
    } else if vk == VK_PAUSE.0 {
        "Pause".to_string()
    } else if vk == VK_SCROLL.0 {
        "ScrollLock".to_string()
    } else if vk == VK_APPS.0 {
        "Apps".to_string()
    } else {
        "F9".to_string()
    }
}

/// Samples a small screen rectangle (EVKey tray icon) and classifies V (red/magenta) vs E (blue).
unsafe fn classify_tray_rect_vi(rc: RECT) -> Option<(bool, i32, i32)> {
    let w = (rc.right - rc.left).clamp(0, 96);
    let h = (rc.bottom - rc.top).clamp(0, 96);
    if w < 8 || h < 8 {
        return None;
    }

    let screen_dc = GetDC(None);
    if screen_dc.is_invalid() {
        return None;
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    let bmp = CreateCompatibleBitmap(screen_dc, w, h);
    let old = SelectObject(mem_dc, bmp);
    let ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, rc.left, rc.top, SRCCOPY).is_ok();

    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut buf = vec![0u8; (w * h * 4) as usize];
    let lines = if ok {
        GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    } else {
        0
    };

    SelectObject(mem_dc, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem_dc);
    ReleaseDC(None, screen_dc);

    if lines <= 0 {
        return None;
    }

    // Count vivid Red-dominant pixels (EVKey 'V' icon) vs Blue-dominant pixels (EVKey 'E' icon).
    // Taskbar background & white glyph are desaturated (max-min < 45) so they are ignored.
    let mut red_votes: i32 = 0;
    let mut blue_votes: i32 = 0;
    for px in buf.chunks_exact(4) {
        let b = px[0] as i32;
        let g = px[1] as i32;
        let r = px[2] as i32;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        if max_c - min_c < 45 {
            continue;
        }
        if r > b + 40 && r > 110 {
            red_votes += 1;
        } else if b > r + 40 && b > 110 {
            blue_votes += 1;
        }
    }

    if red_votes >= 8 && red_votes > blue_votes {
        Some((true, red_votes, blue_votes)) // Red 'V' -> Vietnamese
    } else if blue_votes >= 8 && blue_votes > red_votes {
        Some((false, red_votes, blue_votes)) // Blue 'E' -> English
    } else {
        None
    }
}

/// Polls Windows System Tray (Shell_TrayWnd) via UI Automation to read EVKey's real live VI/EN state.
fn start_tray_sync_thread() {
    thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let uia: IUIAutomation = match CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        {
            Ok(u) => u,
            Err(_) => return,
        };
        let true_cond = match uia.CreateTrueCondition() {
            Ok(c) => c,
            Err(_) => return,
        };

        let tray_class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();

        loop {
            thread::sleep(Duration::from_millis(750));
            let hwnd = match FindWindowW(PCWSTR(tray_class.as_ptr()), PCWSTR::null()) {
                Ok(h) if !h.0.is_null() => h,
                _ => continue,
            };
            let root = match uia.ElementFromHandle(hwnd) {
                Ok(el) => el,
                Err(_) => continue,
            };
            let elems = match root.FindAll(TreeScope_Descendants, &true_cond) {
                Ok(arr) => arr,
                Err(_) => continue,
            };
            let count = elems.Length().unwrap_or(0);
            let mut matched = false;

            for i in 0..count {
                let Ok(el) = elems.GetElement(i) else {
                    continue;
                };
                let name: BSTR = match el.CurrentName() {
                    Ok(n) => n,
                    Err(_) => continue,
                };
                let s = name.to_string();
                let low = s.to_lowercase();
                if !(low.contains("evkey") || low.contains("unikey") || low.contains("openkey")) {
                    continue;
                }

                // Step 1: Check explicit tooltip text if EVKey includes language mode
                if low.contains("tiếng việt")
                    || low.contains("tieng viet")
                    || low.contains("vietnamese")
                    || low.contains("[v]")
                    || low.contains("(v)")
                {
                    IME_IS_VI.store(true, Ordering::Relaxed);
                    set_source("tray_tooltip");
                    matched = true;
                    break;
                }
                if low.contains("tiếng anh")
                    || low.contains("tieng anh")
                    || low.contains("english")
                    || low.contains("[e]")
                    || low.contains("(e)")
                {
                    IME_IS_VI.store(false, Ordering::Relaxed);
                    set_source("tray_tooltip");
                    matched = true;
                    break;
                }

                // Step 2: Sample EVKey tray icon color (Red 'V' vs Blue 'E') from its BoundingRectangle
                if let Ok(rc) = el.CurrentBoundingRectangle() {
                    if let Some((is_vi, rv, bv)) = classify_tray_rect_vi(rc) {
                        IME_IS_VI.store(is_vi, Ordering::Relaxed);
                        set_source(&format!("tray_icon(r={},b={})", rv, bv));
                        matched = true;
                        break;
                    } else {
                        set_source(&format!("tray_found_hidden({})", s));
                    }
                }
            }

            if !matched {
                // Keep existing state (updated by keyboard hotkey fallback)
            }
        }
    });
}

unsafe fn forward_key_to_phone(kb: &KBDLLHOOKSTRUCT) -> bool {
    let vk = kb.vkCode as u16;
    // Esc always exits phone back to PC immediately!
    if vk == VK_ESCAPE.0 {
        ESC_SWALLOWED.store(true, Ordering::SeqCst);
        kvm_bridge::exit_phone();
        return true;
    }

    // Handle injected Unicode characters (e.g. from EVKey Vietnamese IME via VK_PACKET = 0xE7)
    if vk == VK_PACKET.0 {
        if let Some(ch) = char::from_u32(kb.scanCode) {
            if !ch.is_control() {
                kvm_bridge::send_cmd(format!("C {}\n", ch));
                return true;
            }
        }
        return true;
    }

    // Explicit space key
    if vk == VK_SPACE.0 {
        kvm_bridge::send_cmd("C  \n".to_string());
        return true;
    }

    // Special Android navigation / editing keys
    let special_kc = if vk == VK_RETURN.0 {
        Some(66)
    } else if vk == VK_BACK.0 {
        Some(67)
    } else if vk == VK_DELETE.0 {
        Some(112)
    } else if vk == VK_TAB.0 {
        Some(61)
    } else if vk == VK_LEFT.0 {
        Some(21)
    } else if vk == VK_UP.0 {
        Some(19)
    } else if vk == VK_RIGHT.0 {
        Some(22)
    } else if vk == VK_DOWN.0 {
        Some(20)
    } else {
        None
    };

    if let Some(kc) = special_kc {
        kvm_bridge::send_cmd(format!("K {}\n", kc));
        return true;
    }

    // Printable character translation (ASCII / Unicode)
    let mut kstate = [0u8; 256];
    if SHIFT_DOWN.load(Ordering::Relaxed) {
        kstate[VK_SHIFT.0 as usize] = 0x80;
    }
    if (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0 {
        kstate[VK_CAPITAL.0 as usize] = 0x01;
    }
    let mut buf = [0u16; 8];
    let n = ToUnicode(kb.vkCode, kb.scanCode, Some(&kstate), &mut buf, 0);
    if n > 0 {
        let s = String::from_utf16_lossy(&buf[..n as usize]);
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        if !clean.is_empty() {
            kvm_bridge::send_cmd(format!("C {}\n", clean));
        }
    }
    true
}

unsafe extern "system" fn ll_kbd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let vk = kb.vkCode as u16;
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        let is_ctrl = vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 || vk == VK_CONTROL.0;
        let is_shift = vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 || vk == VK_SHIFT.0;
        let is_alt = vk == VK_LMENU.0 || vk == VK_RMENU.0 || vk == VK_MENU.0;
        let is_z = vk == VK_Z.0;
        let toggle_vk = KVM_TOGGLE_VK.load(Ordering::Relaxed);

        let hk = HOTKEY_MODE.load(Ordering::Relaxed);

        // Single-key KVM toggle (default F9) — only when no Ctrl/Alt/Shift modifier is held!
        if vk == toggle_vk && kvm_bridge::is_enabled() && kvm_bridge::is_connected() {
            let any_mod = CTRL_DOWN.load(Ordering::Relaxed)
                || ALT_DOWN.load(Ordering::Relaxed)
                || SHIFT_DOWN.load(Ordering::Relaxed);
            if is_down && !any_mod {
                if !TOGGLE_HELD.swap(true, Ordering::SeqCst) {
                    kvm_bridge::toggle_phone();
                }
                return LRESULT(1);
            } else if is_up && TOGGLE_HELD.swap(false, Ordering::SeqCst) {
                return LRESULT(1);
            }
        }

        if is_down {
            if is_ctrl {
                CTRL_DOWN.store(true, Ordering::Relaxed);
            } else if is_shift {
                SHIFT_DOWN.store(true, Ordering::Relaxed);
            } else if is_alt {
                ALT_DOWN.store(true, Ordering::Relaxed);
            } else if !kvm_bridge::is_on_phone() {
                if hk == 1 && is_z && ALT_DOWN.load(Ordering::Relaxed) {
                    let prev = IME_IS_VI.load(Ordering::Relaxed);
                    IME_IS_VI.store(!prev, Ordering::Relaxed);
                } else {
                    OTHER_KEY_PRESSED.store(true, Ordering::Relaxed);
                    COMBO_ARMED.store(false, Ordering::Relaxed);
                }
            }

            if !kvm_bridge::is_on_phone()
                && hk == 0
                && CTRL_DOWN.load(Ordering::Relaxed)
                && SHIFT_DOWN.load(Ordering::Relaxed)
                && !OTHER_KEY_PRESSED.load(Ordering::Relaxed)
            {
                COMBO_ARMED.store(true, Ordering::Relaxed);
            }

            // If cursor is currently on SM-G5700, forward keystrokes (Esc exits back to PC, Ctrl+V pastes PC clipboard!)
            if kvm_bridge::is_on_phone() {
                if CTRL_DOWN.load(Ordering::Relaxed) && ALT_DOWN.load(Ordering::Relaxed) {
                    kvm_bridge::exit_phone();
                    return LRESULT(1);
                }
                if CTRL_DOWN.load(Ordering::Relaxed)
                    && !ALT_DOWN.load(Ordering::Relaxed)
                    && vk == VK_V.0
                {
                    if let Some(txt) = clipboard::read_pc_clipboard() {
                        let b64 = clipboard::b64_encode(txt.as_bytes());
                        kvm_bridge::send_cmd(format!("P {}\n", b64));
                    }
                    return LRESULT(1);
                }
                if !is_ctrl && !is_shift && !is_alt {
                    if forward_key_to_phone(kb) {
                        return LRESULT(1);
                    }
                }
            }
        } else if is_up {
            if vk == VK_ESCAPE.0 && ESC_SWALLOWED.swap(false, Ordering::SeqCst) {
                return LRESULT(1);
            }
            if is_ctrl {
                CTRL_DOWN.store(false, Ordering::Relaxed);
            } else if is_shift {
                SHIFT_DOWN.store(false, Ordering::Relaxed);
            } else if is_alt {
                ALT_DOWN.store(false, Ordering::Relaxed);
            }

            if !kvm_bridge::is_on_phone() && hk == 0 {
                if !CTRL_DOWN.load(Ordering::Relaxed) && !SHIFT_DOWN.load(Ordering::Relaxed) {
                    if COMBO_ARMED.swap(false, Ordering::Relaxed)
                        && !OTHER_KEY_PRESSED.load(Ordering::Relaxed)
                    {
                        let prev = IME_IS_VI.load(Ordering::Relaxed);
                        IME_IS_VI.store(!prev, Ordering::Relaxed);
                    }
                    OTHER_KEY_PRESSED.store(false, Ordering::Relaxed);
                }
            }

            if kvm_bridge::is_on_phone() && !is_ctrl && !is_shift && !is_alt {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

pub fn start_keyboard_hook(initial_vi: bool, hotkey: &str, kvm_toggle_key: &str) {
    let _ = IME_SOURCE.set(Mutex::new("hotkey".to_string()));
    IME_IS_VI.store(initial_vi, Ordering::Relaxed);
    set_hotkey(hotkey);
    set_kvm_toggle_key(kvm_toggle_key);

    // Start live Windows Taskbar UIAutomation EVKey V/E detector
    start_tray_sync_thread();

    thread::spawn(|| unsafe {
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        let _hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_kbd_proc), hmod, 0);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

pub fn set_hotkey(hotkey: &str) {
    let m = if hotkey.eq_ignore_ascii_case("alt+z") {
        1
    } else {
        0
    };
    HOTKEY_MODE.store(m, Ordering::Relaxed);
}

pub fn get_hotkey_str() -> String {
    if HOTKEY_MODE.load(Ordering::Relaxed) == 1 {
        "alt+z".to_string()
    } else {
        "ctrl+shift".to_string()
    }
}

pub fn is_vi() -> bool {
    IME_IS_VI.load(Ordering::Relaxed)
}

pub fn flip_display_only() -> bool {
    let next = !IME_IS_VI.load(Ordering::Relaxed);
    IME_IS_VI.store(next, Ordering::Relaxed);
    next
}

pub fn detect_ime_process() -> (bool, String) {
    unsafe {
        let snap = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            Ok(h) => h,
            Err(_) => return (false, "EVKey".to_string()),
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                let low = name.to_lowercase();
                if low.contains("evkey")
                    || low.contains("unikey")
                    || low.contains("vietkey")
                    || low.contains("openkey")
                {
                    found = Some(name.trim_end_matches(".exe").to_string());
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        match found {
            Some(n) => (true, n),
            None => (false, "EVKey".to_string()),
        }
    }
}
