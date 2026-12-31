use std::ptr;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

const CF_UNICODETEXT: u32 = 13;
const MAX_CLIP_BYTES: usize = 64 * 1024;

static LAST_TEXT: OnceLock<Mutex<String>> = OnceLock::new();

fn last_lock() -> &'static Mutex<String> {
    LAST_TEXT.get_or_init(|| Mutex::new(String::new()))
}

pub fn read_pc_clipboard() -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let mut result = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            if !h.0.is_null() {
                let hglob = HGLOBAL(h.0);
                let byte_cap = GlobalSize(hglob);
                let max_u16 = (byte_cap / 2).min(MAX_CLIP_BYTES / 2);
                let ptr = GlobalLock(hglob) as *const u16;
                if !ptr.is_null() && max_u16 > 0 {
                    let mut len = 0usize;
                    while len < max_u16 && *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let s = String::from_utf16_lossy(slice);
                    if !s.is_empty() && s.len() <= MAX_CLIP_BYTES {
                        result = Some(s);
                    }
                    let _ = GlobalUnlock(hglob);
                } else if !ptr.is_null() {
                    let _ = GlobalUnlock(hglob);
                }
            }
        }
        let _ = CloseClipboard();
        result
    }
}

pub fn write_pc_clipboard(text: &str) -> bool {
    if text.is_empty() || text.len() > MAX_CLIP_BYTES {
        return false;
    }
    if let Ok(mut last) = last_lock().lock() {
        if *last == text {
            return true;
        }
        *last = text.to_string();
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            let _ = GlobalFree(hmem);
            let _ = CloseClipboard();
            return false;
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        let _ = GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_ok();
        if !ok {
            // Ownership only transfers to OS when SetClipboardData succeeds
            let _ = GlobalFree(hmem);
        }
        let _ = CloseClipboard();
        ok
    }
}

pub fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
