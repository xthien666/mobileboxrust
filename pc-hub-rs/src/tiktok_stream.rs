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
    let _ = std::fs::remove_dir_all(def.join("Service Worker").join("ScriptCache"));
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
        let src_bmp = CreateCompatibleBitmap(screen_dc, cw, ch);
        let old_src = SelectObject(src_dc, src_bmp);

        // PW_CLIENTONLY | PW_RENDERFULLCONTENT captures live DirectComposition GPU video even behind other windows!
        let ok = PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(PW_CLIENTONLY_FULL)).as_bool();

        let mut jpg_bytes: Option<Vec<u8>> = None;
        if ok {
            // Prepare 360x640 32-bit top-down DIB section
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

        SelectObject(src_dc, old_src);
        let _ = DeleteObject(src_bmp);
        let _ = DeleteDC(src_dc);
        let _ = ReleaseDC(HWND::default(), screen_dc);
        jpg_bytes
    }
}

const EXT_MANIFEST_JSON: &str = r#"{
  "manifest_version": 3,
  "name": "PC Hub TikTok Isolated Phone Audio",
  "version": "1.9",
  "permissions": ["declarativeNetRequest", "tabs"],
  "host_permissions": [
    "*://*/*",
    "http://127.0.0.1:8765/*"
  ],
  "background": {
    "service_worker": "bg_v19.js"
  },
  "web_accessible_resources": [{
    "resources": ["worklet.js"],
    "matches": ["*://*.tiktok.com/*"]
  }],
  "declarative_net_request": {
    "rule_resources": [{
      "id": "cors_rules",
      "enabled": true,
      "path": "rules.json"
    }]
  },
  "content_scripts": [
    {
      "matches": ["*://*.tiktok.com/*"],
      "js": ["cors_patch.js"],
      "run_at": "document_start",
      "world": "MAIN",
      "all_frames": false
    },
    {
      "matches": ["*://*.tiktok.com/*"],
      "js": ["content.js"],
      "run_at": "document_start",
      "all_frames": false
    }
  ]
}"#;

// Dedicated Real-Time AudioWorkletProcessor (runs OFF the TikTok React main thread -> ZERO GC/scroll crackle!)
const EXT_WORKLET_JS: &str = r#"class PcHubPcmProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.chunkFrames = 1024; // 21.33ms @ 48kHz
    this.buf = new Int16Array(this.chunkFrames * 2);
    this.off = 0;
    this.peak = 0;
  }
  process(inputs, outputs) {
    // Keep outputs strictly silent (0.0) so PC speakers / CS2 headset NEVER hear TikTok!
    if (outputs && outputs[0]) {
      for (let ch = 0; ch < outputs[0].length; ch++) {
        outputs[0][ch].fill(0);
      }
    }
    const inp = inputs && inputs[0];
    if (!inp || !inp.length) return true;
    const inL = inp[0];
    const inR = inp.length > 1 ? inp[1] : inL;
    const n = inL.length;
    for (let i = 0; i < n; i++) {
      let l = inL[i];
      let r = inR[i];
      if (l > 1) l = 1; else if (l < -1) l = -1;
      if (r > 1) r = 1; else if (r < -1) r = -1;
      const il = (l * 32767) | 0;
      const ir = (r * 32767) | 0;
      const al = il < 0 ? -il : il;
      const ar = ir < 0 ? -ir : ir;
      if (al > this.peak) this.peak = al;
      if (ar > this.peak) this.peak = ar;
      this.buf[this.off++] = il;
      this.buf[this.off++] = ir;
      if (this.off >= this.buf.length) {
        const out = this.buf;
        const pk = this.peak;
        this.buf = new Int16Array(this.chunkFrames * 2);
        this.off = 0;
        this.peak = 0;
        this.port.postMessage({ pcm: out.buffer, pk }, [out.buffer]);
      }
    }
    return true;
  }
}
registerProcessor("pchub-pcm-proc", PcHubPcmProcessor);
"#;

const EXT_CORS_PATCH_JS: &str = r#"(function () {
  "use strict";
  if (window.__pchubCorsPatched) return;
  window.__pchubCorsPatched = true;

  function ensureCo(el) {
    if (!el) return;
    try {
      if (!el.getAttribute || !el.getAttribute("crossorigin")) {
        el.setAttribute("crossorigin", "use-credentials");
      }
    } catch (_) {}
  }

  function isMediaTag(tag) {
    if (typeof tag !== "string") return false;
    var t = tag.toLowerCase();
    return t === "video" || t === "audio";
  }

  var origCreate = Document.prototype.createElement;
  Document.prototype.createElement = function (tag, opts) {
    var el = origCreate.call(this, tag, opts);
    if (isMediaTag(tag)) ensureCo(el);
    return el;
  };

  var origCreateNS = Document.prototype.createElementNS;
  Document.prototype.createElementNS = function (ns, tag, opts) {
    var el = origCreateNS.call(this, ns, tag, opts);
    if (isMediaTag(tag)) ensureCo(el);
    return el;
  };

  // Prevent TikTok/xgplayer from wiping crossOrigin on recycled <video> elements!
  var origRemoveAttr = Element.prototype.removeAttribute;
  Element.prototype.removeAttribute = function (name) {
    if (typeof name === "string" && name.toLowerCase() === "crossorigin"
        && (this instanceof HTMLMediaElement)) {
      return;
    }
    return origRemoveAttr.call(this, name);
  };

  var origSetAttr = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (name, val) {
    if (typeof name === "string") {
      var low = name.toLowerCase();
      if (low === "crossorigin" && (this instanceof HTMLMediaElement)) {
        if (!val) val = "use-credentials";
      } else if (low === "src" && (this instanceof HTMLMediaElement)) {
        if (typeof val === "string" && val.indexOf("http") === 0) ensureCo(this);
      }
    }
    return origSetAttr.call(this, name, val);
  };

  var srcDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "src");
  if (srcDesc && srcDesc.set && srcDesc.get) {
    Object.defineProperty(HTMLMediaElement.prototype, "src", {
      configurable: true,
      get: function () { return srcDesc.get.call(this); },
      set: function (val) {
        if (typeof val === "string" && val.indexOf("http") === 0) ensureCo(this);
        return srcDesc.set.call(this, val);
      }
    });
  }

  var coDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "crossOrigin");
  if (coDesc && coDesc.set && coDesc.get) {
    Object.defineProperty(HTMLMediaElement.prototype, "crossOrigin", {
      configurable: true,
      get: function () { return coDesc.get.call(this); },
      set: function (val) {
        if (!val) val = "use-credentials";
        return coDesc.set.call(this, val);
      }
    });
  }

  // Attach detached new Audio() / <video> elements into a hidden DOM host on play() so content.js hooks slideshows too!
  var origPlay = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    try {
      if (!this.isConnected && document.documentElement) {
        var host = document.getElementById("__pchub_media_host");
        if (!host) {
          host = origCreate.call(document, "div");
          host.id = "__pchub_media_host";
          host.style.display = "none";
          document.documentElement.appendChild(host);
        }
        ensureCo(this);
        host.appendChild(this);
      }
    } catch (_) {}
    return origPlay.apply(this, arguments);
  };
})();
"#;

const EXT_RULES_JSON: &str = r#"[
  {
    "id": 1,
    "priority": 1,
    "action": {
      "type": "modifyHeaders",
      "responseHeaders": [
        { "header": "Access-Control-Allow-Origin", "operation": "set", "value": "https://www.tiktok.com" },
        { "header": "Access-Control-Allow-Credentials", "operation": "set", "value": "true" }
      ]
    },
    "condition": {
      "initiatorDomains": ["tiktok.com"],
      "resourceTypes": ["media"]
    }
  }
]"#;

const EXT_BG_JS: &str = r#"let ws = null;
let connecting = false;
let lastInfo = "sw19_started";
let activePort = null;
let bgCmds = 0;

function dedupTabs(keepTabId) {
  try {
    chrome.tabs.query({ url: "*://*.tiktok.com/*" }, (tabs) => {
      if (!tabs || tabs.length <= 1) return;
      for (const t of tabs) {
        if (keepTabId && t.id === keepTabId) continue;
        if (!keepTabId && t.id === tabs[0].id) continue;
        try { chrome.tabs.remove(t.id); } catch (_) {}
      }
    });
  } catch (_) {}
}

function connectWs() {
  if (connecting) return;
  if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) return;
  connecting = true;
  try {
    ws = new WebSocket("ws://127.0.0.1:8765/api/tiktok/audio_in");
    ws.binaryType = "arraybuffer";
    ws.onopen = () => {
      connecting = false;
      try { ws.send(lastInfo); } catch (_) {}
    };
    ws.onmessage = (ev) => {
      if (typeof ev.data === "string" && activePort) {
        try {
          const cmd = JSON.parse(ev.data);
          bgCmds++;
          activePort.postMessage({ cmd });
        } catch (_) {}
      }
    };
    ws.onclose = () => {
      connecting = false;
      ws = null;
      setTimeout(connectWs, 1000);
    };
    ws.onerror = () => {
      connecting = false;
      try { if (ws) ws.close(); } catch (_) {}
    };
  } catch (_) {
    connecting = false;
    setTimeout(connectWs, 1200);
  }
}

function b64ToBytes(b64) {
  const bin = atob(b64);
  const len = bin.length;
  const u8 = new Uint8Array(len);
  for (let i = 0; i < len; i++) u8[i] = bin.charCodeAt(i);
  return u8;
}

chrome.runtime.onConnect.addListener((port) => {
  if (port.name !== "pchub-pcm") return;
  // Strictly allow ONLY ONE active TikTok tab/port -> ZERO 2-tab audio interleaving crackle!
  if (activePort && activePort !== port) {
    try { activePort.disconnect(); } catch (_) {}
  }
  activePort = port;
  const tabId = port.sender && port.sender.tab ? port.sender.tab.id : null;
  dedupTabs(tabId);
  connectWs();

  port.onDisconnect.addListener(() => {
    if (activePort === port) activePort = null;
  });

  port.onMessage.addListener((msg) => {
    if (port !== activePort) return;
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      connectWs();
      return;
    }
    if (msg && msg.pcm) {
      if (ws.bufferedAmount > 49152) return;
      try {
        const u8 = b64ToBytes(msg.pcm);
        ws.send(u8.buffer);
      } catch (_) {}
    } else if (msg && msg.fallback) {
      try { ws.send("__FALLBACK__:" + msg.fallback); } catch (_) {}
    } else if (msg && msg.info) {
      lastInfo = "bg=19/" + bgCmds + " " + msg.info;
      try { ws.send(lastInfo); } catch (_) {}
    }
  });
});

connectWs();
"#;

const EXT_CONTENT_JS: &str = r##"(function () {
  "use strict";
  if (window.__pchubAudioBridge) return;
  window.__pchubAudioBridge = true;

  var ctx = null;
  var sinkNode = null;
  var zeroGain = null;
  var engineName = "none";
  var workletLoading = false;
  var mediaSources = [];
  var port = null;
  var hooked = new WeakSet();
  var hookedCount = 0;
  var lastPeak = 0;
  var packetsSent = 0;
  var lastSendMs = 0;
  var keepAliveB64 = null;
  var anyPlaying = false;
  var silentRun = 0;
  var lastCmd = "none";
  var sidebarHideRuns = 0;

  // Inject clean full-bleed dark mode CSS: hides TikTok's bright white left sidebar & bottom gaps so video fills 100%!
  function injectCleanStageCss() {
    try {
      if (document.getElementById("__pchub_clean_css")) return;
      var root = document.head || document.documentElement;
      if (!root) return;
      var st = document.createElement("style");
      st.id = "__pchub_clean_css";
      st.textContent = [
        "html, body, #app, main, [class*='DivBodyContainer'], [class*='DivLayoutContainer'], [class*='MainContent'] {",
        "  background: #000000 !important; background-color: #000000 !important;",
        "  margin: 0 !important; padding: 0 !important; overflow-x: hidden !important;",
        "}",
        "[data-e2e='nav-sidebar'], [class*='SideNav'], [class*='DivSideNav'], [class*='SideNavContainer'],",
        "[class*='DivLeftSidebar'], [class*='LeftSidebar'], [class*='NavBar'], [class*='BottomBanner'],",
        "[class*='DivPromotion'], [class*='FixedBottom'] {",
        "  display: none !important; width: 0 !important; min-width: 0 !important; max-width: 0 !important;",
        "}",
        "[id='main-content-homepage_hot'], [id='column-list-container'], [class*='DivMainContainer'], [class*='ColumnList'] {",
        "  width: 100vw !important; max-width: 100vw !important; margin-left: 0 !important; padding-left: 0 !important; padding-right: 0 !important;",
        "  background: #000000 !important;",
        "}",
        "article, [data-e2e='recommend-list-item-container'], [id^='column-item-video-container-'] {",
        "  max-width: 100vw !important; margin: 0 auto !important; padding: 0 !important; background: #000000 !important;",
        "}",
        "::-webkit-scrollbar { width: 0 !important; height: 0 !important; display: none !important; }"
      ].join("\n");
      root.appendChild(st);
    } catch (_) {}
  }

  // Dynamically hide any narrow left icon sidebar at startup (capped runs -> zero ongoing layout reflow!)
  function hideWhiteLeftSidebar() {
    if (sidebarHideRuns >= 6) return;
    sidebarHideRuns++;
    try {
      var vw = window.innerWidth || 460;
      var vh = window.innerHeight || 640;
      var leftEl = document.elementFromPoint(18, Math.round(vh * 0.45));
      while (leftEl && leftEl !== document.body && leftEl !== document.documentElement) {
        var r = leftEl.getBoundingClientRect();
        if (r.left <= 6 && r.width >= 40 && r.width <= 115 && r.height >= vh * 0.6) {
          leftEl.style.setProperty("display", "none", "important");
          leftEl.style.setProperty("width", "0px", "important");
          break;
        }
        leftEl = leftEl.parentElement;
      }
      // Remove any leftover left margin/padding on sibling main container
      var midEl = document.elementFromPoint(Math.round(vw * 0.6), Math.round(vh * 0.5));
      while (midEl && midEl !== document.body && midEl !== document.documentElement) {
        var mr = midEl.getBoundingClientRect();
        if (mr.left >= 40 && mr.left <= 120 && mr.height >= vh * 0.6) {
          midEl.style.setProperty("margin-left", "0px", "important");
          midEl.style.setProperty("padding-left", "0px", "important");
          midEl.style.setProperty("left", "0px", "important");
          midEl.style.setProperty("width", "100vw", "important");
          midEl.style.setProperty("max-width", "100vw", "important");
        }
        midEl = midEl.parentElement;
      }
    } catch (_) {}
  }

  function getActiveMedia() {
    var vids = document.querySelectorAll("video");
    var best = null;
    var bestScore = -1e9;
    var midY = (window.innerHeight || 760) * 0.5;
    for (var i = 0; i < vids.length; i++) {
      var v = vids[i];
      var r = v.getBoundingClientRect();
      if (r.width < 60 || r.height < 60) continue;
      if (r.bottom < 0 || r.top > (window.innerHeight || 900)) continue;
      var cy = (r.top + r.bottom) * 0.5;
      var score = -Math.abs(cy - midY) + (v.paused ? 0 : 120);
      if (score > bestScore) { bestScore = score; best = v; }
    }
    if (best) return best;
    // Photo slideshows on TikTok have 0 <video> tags and play music via <audio>!
    var auds = document.querySelectorAll("audio");
    for (var j = 0; j < auds.length; j++) {
      if (!auds[j].paused) return auds[j];
    }
    if (auds.length > 0) return auds[0];
    return vids.length > 0 ? vids[0] : null;
  }

  function findFeedItems() {
    var sels = [
      'article[data-e2e="recommend-list-item-container"]',
      '[data-e2e="recommend-list-item-container"]',
      '[id^="column-item-video-container-"]',
      'article'
    ];
    for (var s = 0; s < sels.length; s++) {
      var nodes = document.querySelectorAll(sels[s]);
      var vis = [];
      for (var i = 0; i < nodes.length; i++) {
        var r = nodes[i].getBoundingClientRect();
        if (r.width >= 150 && r.height >= 250) vis.push(nodes[i]);
      }
      if (vis.length >= 2) return vis;
    }
    return [];
  }

  function findCenterItemIndex(items) {
    if (!items.length) return -1;
    var bestIdx = 0;
    var bestDist = 1e9;
    var midY = (window.innerHeight || 760) * 0.5;
    for (var i = 0; i < items.length; i++) {
      var r = items[i].getBoundingClientRect();
      var cy = (r.top + r.bottom) * 0.5;
      var d = Math.abs(cy - midY);
      if (d < bestDist) { bestDist = d; bestIdx = i; }
    }
    return bestIdx;
  }

  function findMainFeedScroller() {
    var cx = (window.innerWidth || 430) * 0.5;
    var cy = (window.innerHeight || 760) * 0.5;
    var el = document.elementFromPoint(cx, cy);
    while (el && el !== document.body && el !== document.documentElement) {
      try {
        var st = getComputedStyle(el);
        if ((st.overflowY === "auto" || st.overflowY === "scroll")
            && el.scrollHeight > el.clientHeight + 80
            && el.clientHeight >= 250) {
          return el;
        }
      } catch (_) {}
      el = el.parentElement;
    }
    // Scan downward for TikTok's inner feed scroll container (works even on photo slideshows!)
    var cands = document.querySelectorAll("#column-list-container, main, [class*='Feed'], [class*='Column'], [class*='List'], div");
    var best = null;
    var bestArea = 0;
    for (var i = 0; i < cands.length; i++) {
      var c = cands[i];
      if (c.scrollHeight <= c.clientHeight + 80 || c.clientHeight < 250) continue;
      try {
        var cs = getComputedStyle(c);
        if (cs.overflowY !== "auto" && cs.overflowY !== "scroll") continue;
        var r = c.getBoundingClientRect();
        if (r.width < 180 || r.height < 250) continue;
        var area = r.width * r.height;
        if (area > bestArea) { bestArea = area; best = c; }
      } catch (_) {}
    }
    return best || document.scrollingElement || document.documentElement;
  }

  function findClosestVisible(selector, root) {
    var els = (root || document).querySelectorAll(selector);
    if (!els.length) return null;
    var best = null;
    var bestDist = 1e9;
    var midY = (window.innerHeight || 760) * 0.5;
    for (var i = 0; i < els.length; i++) {
      var r = els[i].getBoundingClientRect();
      if (r.width < 8 || r.height < 8) continue;
      if (r.bottom < 0 || r.top > (window.innerHeight || 900)) continue;
      var cy = (r.top + r.bottom) * 0.5;
      var dist = Math.abs(cy - midY);
      if (dist < bestDist) { bestDist = dist; best = els[i]; }
    }
    return best;
  }

  function handleRemoteCmd(cmd) {
    if (!cmd || !cmd.action) return;
    var act = cmd.action;
    lastCmd = act;
    if (act === "next" || act === "prev") {
      var isNext = (act === "next");
      var key = isNext ? "ArrowDown" : "ArrowUp";
      var kc = isNext ? 40 : 38;
      // 1. Prefer visible native TikTok Next/Prev button if rendered
      try {
        var sel = isNext
          ? 'button[data-e2e="arrow-right"], button[aria-label*="Go to next" i], button[aria-label*="next video" i]'
          : 'button[data-e2e="arrow-left"], button[aria-label*="Go to previous" i], button[aria-label*="previous video" i]';
        var btn = findClosestVisible(sel);
        if (btn && !btn.disabled) {
          btn.click();
          lastCmd = act + ":btn";
          return;
        }
      } catch (_) {}

      // 2. Scroll directly to the adjacent feed <article> (works for videos, photo slideshows, AND LIVE!)
      var sc = findMainFeedScroller();
      var beforeTop = sc ? sc.scrollTop : 0;
      var beforeMedia = getActiveMedia();
      var beforeSrc = beforeMedia ? (beforeMedia.currentSrc || "") : "";
      var items = findFeedItems();
      var idx = findCenterItemIndex(items);
      var targetIdx = idx >= 0 ? (idx + (isNext ? 1 : -1)) : -1;
      if (targetIdx >= 0 && targetIdx < items.length) {
        try {
          items[targetIdx].scrollIntoView({ behavior: "smooth", block: "center" });
          lastCmd = act + ":art(" + idx + "->" + targetIdx + ")";
        } catch (_) {}
      } else if (sc && sc.scrollHeight > sc.clientHeight + 80) {
        var stepH = sc.clientHeight > 200 ? sc.clientHeight : (window.innerHeight || 768);
        try { sc.scrollBy({ top: isNext ? stepH : -stepH, behavior: "smooth" }); } catch (_) {
          try { sc.scrollTop += (isNext ? stepH : -stepH); } catch (__) {}
        }
        lastCmd = act + ":sc";
      }

      // 3. Fallback after 150ms if scrollTop & media src didn't change -> synthetic key+wheel + trusted Win32 fallback!
      setTimeout(function () {
        var afterTop = sc ? sc.scrollTop : 0;
        var afterMedia = getActiveMedia();
        var afterSrc = afterMedia ? (afterMedia.currentSrc || "") : "";
        if (Math.abs(afterTop - beforeTop) < 30 && afterSrc === beforeSrc) {
          lastCmd = act + ":key+win32";
          var kev = { key: key, code: key, keyCode: kc, which: kc, bubbles: true, cancelable: true };
          try { if (document.activeElement) document.activeElement.dispatchEvent(new KeyboardEvent("keydown", kev)); } catch (_) {}
          try { document.dispatchEvent(new KeyboardEvent("keydown", kev)); } catch (_) {}
          try { window.dispatchEvent(new KeyboardEvent("keydown", kev)); } catch (_) {}
          var cx = (window.innerWidth || 430) * 0.5;
          var cy = (window.innerHeight || 760) * 0.5;
          var midEl = document.elementFromPoint(cx, cy) || sc || window;
          try { midEl.dispatchEvent(new WheelEvent("wheel", { deltaY: isNext ? 600 : -600, clientX: cx, clientY: cy, bubbles: true, cancelable: true })); } catch (_) {}
          try { window.dispatchEvent(new WheelEvent("wheel", { deltaY: isNext ? 600 : -600, bubbles: true, cancelable: true })); } catch (_) {}
          // Also ask Rust to fire trusted Win32 input if DOM didn't scroll!
          setTimeout(function () {
            var t2 = sc ? sc.scrollTop : 0;
            var m2 = getActiveMedia();
            var s2 = m2 ? (m2.currentSrc || "") : "";
            if (Math.abs(t2 - beforeTop) < 30 && s2 === beforeSrc) {
              var p = ensurePort();
              if (p) { try { p.postMessage({ fallback: act }); } catch (_) {} }
            }
          }, 140);
        }
      }, 150);
      return;
    }

    if (act === "play_pause") {
      var m = getActiveMedia();
      var wasPaused = m ? m.paused : false;
      var items2 = findFeedItems();
      var idx2 = findCenterItemIndex(items2);
      var card = idx2 >= 0 ? items2[idx2] : document;
      // Try TikTok's own play/pause button first so React UI stays in sync (works on video & photo carousel!)
      try {
        var pBtn = findClosestVisible('[data-e2e="video-play"], [data-e2e="play-icon"], button[aria-label*="Pause" i], button[aria-label*="Play" i], button[aria-label*="Tạm dừng" i], button[aria-label*="Phát" i]', card);
        if (pBtn) {
          var clickP = (pBtn.closest && pBtn.closest("button")) || pBtn;
          clickP.click();
          lastCmd = "pp:btn";
        }
      } catch (_) {}
      // Guarantee media element (<video> OR photo-slideshow <audio>!) actually toggles!
      setTimeout(function () {
        var m2 = getActiveMedia() || m;
        if (!m2) return;
        if (m2.paused === wasPaused) {
          if (wasPaused) {
            m2.__pchubUserPaused = false;
            m2.play().catch(function () {});
            anyPlaying = true;
            lastCmd = "pp:play";
          } else {
            m2.__pchubUserPaused = true;
            m2.pause();
            anyPlaying = false;
            lastCmd = "pp:pause";
          }
        } else {
          m2.__pchubUserPaused = m2.paused;
          anyPlaying = !m2.paused;
        }
      }, 70);
      return;
    }

    if (act === "like") {
      var items3 = findFeedItems();
      var idx3 = findCenterItemIndex(items3);
      var card3 = idx3 >= 0 ? items3[idx3] : document;
      try {
        var likeEl = findClosestVisible('[data-e2e="like-icon"], [data-e2e="browse-like-icon"], [data-e2e="feed-like-icon"], button[aria-label*="Like" i], button[aria-label*="Thích" i]', card3)
          || findClosestVisible('[data-e2e="like-icon"], [data-e2e="browse-like-icon"], button[aria-label*="Like" i], button[aria-label*="Thích" i]');
        if (likeEl) {
          var clickTarget = (likeEl.closest && likeEl.closest("button")) || likeEl;
          clickTarget.click();
          lastCmd = "like:btn";
          return;
        }
      } catch (_) {}
      lastCmd = "like:win32";
      try { document.dispatchEvent(new KeyboardEvent("keydown", { key: "l", code: "KeyL", keyCode: 76, which: 76, bubbles: true })); } catch (_) {}
      var pl = ensurePort();
      if (pl) { try { pl.postMessage({ fallback: "like" }); } catch (_) {} }
      return;
    }

    if (act === "tap") {
      var w = window.innerWidth || 430;
      var h = window.innerHeight || 768;
      var x = Math.max(2, Math.min(w - 2, Math.round((cmd.nx != null ? cmd.nx : 0.5) * w)));
      var y = Math.max(2, Math.min(h - 2, Math.round((cmd.ny != null ? cmd.ny : 0.5) * h)));
      var el = document.elementFromPoint(x, y);
      if (el) {
        var interactive = el.closest && el.closest("button, a, input, [role='button']");
        var isPlayerArea = el.tagName === "VIDEO" || (el.closest && el.closest("[class*='Video'], [class*='Player'], [data-e2e='feed-video']"));
        if (interactive && !isPlayerArea) {
          try { interactive.click(); } catch (_) {}
        } else {
          handleRemoteCmd({ action: "play_pause" });
        }
      }
    }
  }

  function ensurePort() {
    if (port) return port;
    try {
      port = chrome.runtime.connect({ name: "pchub-pcm" });
      port.onMessage.addListener(function (msg) {
        if (msg && msg.cmd) handleRemoteCmd(msg.cmd);
      });
      port.onDisconnect.addListener(function () {
        port = null;
        setTimeout(ensurePort, 800);
      });
    } catch (_) {
      port = null;
    }
    return port;
  }

  function u8ToB64(u8) {
    var parts = [];
    var step = 4096;
    for (var i = 0; i < u8.length; i += step) {
      parts.push(String.fromCharCode.apply(null, u8.subarray(i, Math.min(i + step, u8.length))));
    }
    return btoa(parts.join(""));
  }

  function emitPcmChunk(arrayBuf, pk) {
    var p = ensurePort();
    if (!p) return;
    lastPeak = pk;
    var now = Date.now();
    if (pk > 2) {
      silentRun = 0;
    } else {
      silentRun++;
    }
    if (anyPlaying || pk > 2 || silentRun <= 8) {
      packetsSent++;
      lastSendMs = now;
      try {
        p.postMessage({ pcm: u8ToB64(new Uint8Array(arrayBuf)) });
      } catch (_) {
        port = null;
      }
    } else if (now - lastSendMs >= 2500) {
      lastSendMs = now;
      if (!keepAliveB64) keepAliveB64 = u8ToB64(new Uint8Array(1024));
      try { p.postMessage({ pcm: keepAliveB64 }); } catch (_) { port = null; }
    }
  }

  function ensureAudioGraph() {
    if (ctx) {
      if (ctx.state === "suspended") {
        ctx.resume().catch(function () {});
      }
      return;
    }
    try {
      var AC = window.AudioContext || window.webkitAudioContext;
      ctx = new AC({ sampleRate: 48000, latencyHint: "playback" });
      zeroGain = ctx.createGain();
      zeroGain.gain.value = 0.0;
      zeroGain.connect(ctx.destination);

      // Start with ScriptProcessorNode immediately so ZERO milliseconds ever leak to PC speakers,
      // then hot-upgrade seamlessly to real-time off-main-thread AudioWorkletNode!
      var sp = ctx.createScriptProcessor(2048, 2, 2);
      sp.connect(zeroGain);
      sp.onaudioprocess = function (ev) {
        if (engineName === "worklet") return;
        var inL = ev.inputBuffer.getChannelData(0);
        var inR = ev.inputBuffer.numberOfChannels > 1 ? ev.inputBuffer.getChannelData(1) : inL;
        var len = inL.length;
        var buf = new Int16Array(len * 2);
        var pk = 0;
        for (var i = 0; i < len; i++) {
          var l = inL[i];
          var r = inR[i];
          if (l > 1) l = 1; else if (l < -1) l = -1;
          if (r > 1) r = 1; else if (r < -1) r = -1;
          var il = (l * 32767) | 0;
          var ir = (r * 32767) | 0;
          var al = il < 0 ? -il : il;
          var ar = ir < 0 ? -ir : ir;
          if (al > pk) pk = al;
          if (ar > pk) pk = ar;
          buf[i * 2] = il;
          buf[i * 2 + 1] = ir;
        }
        emitPcmChunk(buf.buffer, pk);
      };
      sinkNode = sp;
      engineName = "script";

      // Hot-upgrade to dedicated real-time AudioWorklet thread (immune to TikTok React/GC stutters!)
      if (ctx.audioWorklet && !workletLoading && chrome && chrome.runtime && chrome.runtime.getURL) {
        workletLoading = true;
        ctx.audioWorklet.addModule(chrome.runtime.getURL("worklet.js")).then(function () {
          try {
            var wn = new AudioWorkletNode(ctx, "pchub-pcm-proc", {
              numberOfInputs: 1,
              numberOfOutputs: 1,
              outputChannelCount: [2]
            });
            wn.port.onmessage = function (ev) {
              if (ev.data && ev.data.pcm) {
                emitPcmChunk(ev.data.pcm, ev.data.pk || 0);
              }
            };
            wn.connect(zeroGain);
            // Re-route all already-hooked media sources cleanly from ScriptProcessor -> AudioWorklet!
            for (var k = 0; k < mediaSources.length; k++) {
              try { mediaSources[k].disconnect(sp); } catch (_) {}
              try { mediaSources[k].connect(wn); } catch (_) {}
            }
            try { sp.disconnect(); } catch (_) {}
            sinkNode = wn;
            engineName = "worklet";
          } catch (_) {}
        }).catch(function () {});
      }
    } catch (_) {}
  }

  function keepPlayingUnmuted(v) {
    if (!v || v.paused) return;
    // PC speaker is ALWAYS silent (zeroGain=0), phone controls mute/volume directly!
    // Always keep actively playing TikTok videos unmuted so recycled <video> #2, #3, #4... NEVER lose audio!
    try {
      if (v.muted) v.muted = false;
      if (v.volume < 0.05) v.volume = 0.85;
    } catch (_) {}
  }

  function hookVideo(v) {
    if (!v) return;
    if (!hooked.has(v)) {
      hooked.add(v);
      hookedCount++;

      var attach = function () {
        ensureAudioGraph();
        if (ctx && sinkNode && !v.__pchubNode) {
          try {
            // Detach media element from PC default speaker and route ONLY into our isolated phone bridge!
            var src = ctx.createMediaElementSource(v);
            src.connect(sinkNode);
            v.__pchubNode = src;
            mediaSources.push(src);
          } catch (_) {}
        }
        keepPlayingUnmuted(v);
      };

      // Attach immediately so ZERO audio leaks to PC speaker even on first frame!
      attach();
      v.addEventListener("play", attach);
      v.addEventListener("playing", attach);
      v.addEventListener("canplay", attach);
      v.addEventListener("loadeddata", attach);
      v.addEventListener("volumechange", function () { keepPlayingUnmuted(v); });
    } else {
      keepPlayingUnmuted(v);
    }
  }

  function reportStatus() {
    var p = ensurePort();
    if (!p) return;
    var vids = document.querySelectorAll("video, audio");
    var active = null;
    for (var i = 0; i < vids.length; i++) {
      if (!vids[i].paused) { active = vids[i]; break; }
    }
    var v = active || (vids.length > 0 ? vids[0] : null);
    var vState = v
      ? ("v=" + vids.length + " tag=" + v.tagName + " paused=" + v.paused + " muted=" + v.muted + " vol=" + v.volume.toFixed(2) + " co=" + (v.crossOrigin || "null") + " cmd=" + lastCmd + " src=" + (v.currentSrc || "").slice(0, 32))
      : ("v=0 cmd=" + lastCmd);
    var info = "eng=" + engineName + " hooked=" + hookedCount + " ctx=" + (ctx ? ctx.state : "none") + " pk=" + lastPeak + " sent=" + packetsSent + " " + vState;
    try { p.postMessage({ info: info }); } catch (_) { port = null; }
  }

  var tickCount = 0;
  function scan() {
    injectCleanStageCss();
    if (tickCount % 4 === 0) hideWhiteLeftSidebar();
    var vids = document.querySelectorAll("video, audio");
    var playing = false;
    for (var i = 0; i < vids.length; i++) {
      hookVideo(vids[i]);
      if (!vids[i].paused && !vids[i].ended && vids[i].readyState >= 2) playing = true;
    }
    anyPlaying = playing;
    if (ctx && ctx.state === "suspended") ctx.resume().catch(function () {});
    tickCount++;
    if (tickCount % 4 === 0) reportStatus();
  }

  ensurePort();
  var mo = new MutationObserver(function () {
    var vids = document.querySelectorAll("video, audio");
    for (var i = 0; i < vids.length; i++) hookVideo(vids[i]);
  });
  var startObs = function () {
    scan();
    reportStatus();
    if (document.documentElement) {
      mo.observe(document.documentElement, { childList: true, subtree: true });
    }
  };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", startObs);
  } else {
    startObs();
  }
  setInterval(scan, 250);
  document.addEventListener("click", ensureAudioGraph, true);
  document.addEventListener("keydown", ensureAudioGraph, true);
})();
"##;

fn ensure_audio_extension(data_dir: &PathBuf) -> PathBuf {
    let ext_dir = data_dir.join("tiktok-audio-ext");
    let _ = std::fs::create_dir_all(&ext_dir);
    let _ = std::fs::remove_file(ext_dir.join("bg.js"));
    let _ = std::fs::remove_file(ext_dir.join("bg_v18.js"));
    let _ = std::fs::write(ext_dir.join("manifest.json"), EXT_MANIFEST_JSON);
    let _ = std::fs::write(ext_dir.join("rules.json"), EXT_RULES_JSON);
    let _ = std::fs::write(ext_dir.join("cors_patch.js"), EXT_CORS_PATCH_JS);
    let _ = std::fs::write(ext_dir.join("worklet.js"), EXT_WORKLET_JS);
    let _ = std::fs::write(ext_dir.join("bg_v19.js"), EXT_BG_JS);
    let _ = std::fs::write(ext_dir.join("content.js"), EXT_CONTENT_JS);
    ext_dir
}

impl TikTokStreamer {
    pub fn new(data_dir: PathBuf) -> Self {
        let _ = ensure_audio_extension(&data_dir);
        let (frame_tx, frame_rx) = watch::channel(Arc::new(Vec::new()));
        let s = Self {
            data_dir,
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
                let ext_dir = ensure_audio_extension(&self.data_dir);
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
                        "--disable-features=CalculateNativeWinOcclusion,UseEcoQoSForBackgroundProcess,BraveP3A,BraveLocalhostAccessPermission",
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
