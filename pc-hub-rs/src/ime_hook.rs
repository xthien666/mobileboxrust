use crate::{clipboard, kvm_bridge};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::thread;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ToUnicode, VK_APPS, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_ESCAPE, VK_F9, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_MENU, VK_PACKET,
    VK_PAUSE, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_SCROLL, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_UP, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, HHOOK,
    KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

// Ultra-light PC->Phone KVM single-key toggle (default F9) & keyboard forwarder (0% idle CPU, zero UIAutomation!)
static KVM_TOGGLE_VK: AtomicU16 = AtomicU16::new(VK_F9.0);
static TOGGLE_HELD: AtomicBool = AtomicBool::new(false);
static ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);

static CTRL_DOWN: AtomicBool = AtomicBool::new(false);
static SHIFT_DOWN: AtomicBool = AtomicBool::new(false);
static ALT_DOWN: AtomicBool = AtomicBool::new(false);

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

unsafe fn forward_key_to_phone(kb: &KBDLLHOOKSTRUCT) -> bool {
    let vk = kb.vkCode as u16;
    // Esc always exits phone back to PC immediately!
    if vk == VK_ESCAPE.0 {
        ESC_SWALLOWED.store(true, Ordering::SeqCst);
        kvm_bridge::exit_phone();
        return true;
    }

    // Handle injected Unicode characters (e.g. Vietnamese IME via VK_PACKET = 0xE7)
    if vk == VK_PACKET.0 {
        if let Some(ch) = char::from_u32(kb.scanCode) {
            if !ch.is_control() {
                kvm_bridge::send_cmd(format!("C {}\n", ch));
                return true;
            }
        }
        return true;
    }

    if vk == VK_SPACE.0 {
        kvm_bridge::send_cmd("C  \n".to_string());
        return true;
    }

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
        let take = (n as usize).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..take]);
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
        let toggle_vk = KVM_TOGGLE_VK.load(Ordering::Relaxed);

        // Single-key KVM toggle (default F9) — only when no Ctrl/Alt/Shift modifier is held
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
            }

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
            if kvm_bridge::is_on_phone() && !is_ctrl && !is_shift && !is_alt {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

pub fn start_keyboard_hook(kvm_toggle_key: &str) {
    set_kvm_toggle_key(kvm_toggle_key);
    thread::spawn(|| unsafe {
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        let _hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_kbd_proc), hmod, 0);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}
