use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ,
    MEMORY_BASIC_INFORMATION,
};

struct ComGuard(bool);

impl ComGuard {
    fn init_mta() -> Self {
        let ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        Self(ok)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

unsafe fn mapped_region_size(ptr: *const core::ffi::c_void) -> usize {
    let mut mbi = MEMORY_BASIC_INFORMATION::default();
    let queried = VirtualQuery(
        Some(ptr),
        &mut mbi,
        std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
    );
    if queried == 0 {
        0
    } else {
        mbi.RegionSize
    }
}

unsafe fn read_volatile_u32(base: *const u8, region_size: usize, off: usize) -> Option<u32> {
    if off.checked_add(4)? > region_size {
        return None;
    }
    let mut bytes = [0u8; 4];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = std::ptr::read_volatile(base.add(off + i));
    }
    Some(u32::from_le_bytes(bytes))
}

unsafe fn read_volatile_f32(base: *const u8, region_size: usize, off: usize) -> Option<f32> {
    read_volatile_u32(base, region_size, off).map(f32::from_bits)
}

unsafe fn read_bounded_cstr(base: *const u8, region_size: usize, off: usize, max_len: usize) -> String {
    let Some(avail) = region_size.checked_sub(off) else {
        return String::new();
    };
    let cap = avail.min(max_len);
    let mut buf = Vec::with_capacity(cap.min(64));
    for i in 0..cap {
        let b = std::ptr::read_volatile(base.add(off + i));
        if b == 0 {
            break;
        }
        buf.push(b);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct MediaNowPlaying {
    pub active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub app: String,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct ExtraSensors {
    pub fps: Option<u32>,
    pub game_app: String,
    pub cpu_temp_c: Option<f32>,
    pub gpu_temp_c: Option<f32>,
}

/// Starts a lightweight background watcher for Windows SMTC Now Playing (Spotify, Chrome, etc.)
pub fn start_media_watcher() -> Arc<Mutex<MediaNowPlaying>> {
    let shared = Arc::new(Mutex::new(MediaNowPlaying::default()));
    let bg = shared.clone();

    thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut mgr: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
        let mut last_kvm_sig = String::new();

        loop {
            if mgr.is_none() {
                if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
                    if let Ok(m) = op.get() {
                        mgr = Some(m);
                    }
                }
            }

            let mut snap = MediaNowPlaying::default();
            if let Some(ref m) = mgr {
                if let Some(session) = pick_media_session(m) {
                    let playing = session
                        .GetPlaybackInfo()
                        .and_then(|pi| pi.PlaybackStatus())
                        .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                        .unwrap_or(false);

                    let app_raw = session
                        .SourceAppUserModelId()
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    let app = friendly_media_app(&app_raw);

                    if let Ok(op) = session.TryGetMediaPropertiesAsync() {
                        if let Ok(props) = op.get() {
                            let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
                            let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
                            if !title.trim().is_empty() {
                                snap = MediaNowPlaying {
                                    active: true,
                                    playing,
                                    title: title.trim().to_string(),
                                    artist: artist.trim().to_string(),
                                    app,
                                };
                            }
                        }
                    }
                }
            }

            // Push live Now Playing updates to Android Zone 3 Media Deck whenever changed or reconnected
            let clean_t = snap.title.replace(['|', '\n', '\r'], " ");
            let clean_a = snap.artist.replace(['|', '\n', '\r'], " ");
            let clean_app = snap.app.replace(['|', '\n', '\r'], " ");
            let sig = format!(
                "{}|{}|{}|{}|{}",
                if snap.active { 1 } else { 0 },
                if snap.playing { 1 } else { 0 },
                clean_app,
                clean_t,
                clean_a
            );
            if crate::kvm_bridge::is_connected() && sig != last_kvm_sig {
                last_kvm_sig = sig.clone();
                crate::kvm_bridge::send_cmd(format!("N {}\n", sig));
            } else if !crate::kvm_bridge::is_connected() {
                last_kvm_sig.clear();
            }

            if let Ok(mut g) = bg.lock() {
                *g = snap;
            }
            thread::sleep(Duration::from_millis(1200));
        }
    });

    shared
}

fn pick_media_session(
    m: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<windows::Media::Control::GlobalSystemMediaTransportControlsSession> {
    m.GetCurrentSession().ok()
}

/// Directly controls Windows SMTC media session (Brave, Chrome, Spotify, Edge, VLC).
/// Returns true if SMTC handled the command cleanly.
pub fn control_media(action: &str) -> bool {
    let _com = ComGuard::init_mta();
    let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
        return false;
    };
    let Ok(mgr) = op.get() else {
        return false;
    };
    let Some(session) = pick_media_session(&mgr) else {
        return false;
    };

    match action {
        "play_pause" => {
            if let Ok(res_op) = session.TryTogglePlayPauseAsync() {
                if res_op.get().unwrap_or(false) {
                    return true;
                }
            }
            // Explicit Play/Pause fallback if Toggle returns false
            let is_playing = session
                .GetPlaybackInfo()
                .and_then(|pi| pi.PlaybackStatus())
                .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                .unwrap_or(false);
            let op2 = if is_playing {
                session.TryPauseAsync()
            } else {
                session.TryPlayAsync()
            };
            op2.and_then(|o| o.get()).unwrap_or(false)
        }
        "next" => session
            .TrySkipNextAsync()
            .and_then(|o| o.get())
            .unwrap_or(false),
        "prev" => session
            .TrySkipPreviousAsync()
            .and_then(|o| o.get())
            .unwrap_or(false),
        _ => false,
    }
}

fn friendly_media_app(raw: &str) -> String {
    let low = raw.to_lowercase();
    if low.contains("spotify") {
        "Spotify".to_string()
    } else if low.contains("chrome") {
        "Chrome".to_string()
    } else if low.contains("msedge") || low.contains("edge") {
        "Edge".to_string()
    } else if low.contains("firefox") {
        "Firefox".to_string()
    } else if low.contains("brave") {
        "Brave".to_string()
    } else if low.contains("vlc") {
        "VLC".to_string()
    } else if low.contains("foobar") {
        "Foobar".to_string()
    } else {
        raw.rsplit(['\\', '/', '!'])
            .next()
            .unwrap_or("")
            .trim_end_matches(".exe")
            .to_string()
    }
}

/// Zero-overhead reader for RTSS (`RTSSSharedMemoryV2`) FPS + MSI Afterburner (`MAHMSharedMemory`) CPU/GPU Temp (°C).
/// Automatically returns None when RTSS/Afterburner is not running.
pub fn sample_extra_sensors() -> ExtraSensors {
    let (fps, game_app) = read_rtss_fps();
    let (cpu_temp_c, gpu_temp_c) = read_afterburner_temps();
    ExtraSensors {
        fps,
        game_app,
        cpu_temp_c,
        gpu_temp_c,
    }
}

fn read_rtss_fps() -> (Option<u32>, String) {
    let name: Vec<u16> = "RTSSSharedMemoryV2\0".encode_utf16().collect();
    unsafe {
        let Ok(hmap) = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name.as_ptr())) else {
            return (None, String::new());
        };
        let view = MapViewOfFile(hmap, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            let _ = CloseHandle(hmap);
            return (None, String::new());
        }

        let base = view.Value as *const u8;
        let region_size = mapped_region_size(view.Value);
        let mut best_fps: Option<u32> = None;
        let mut best_app = String::new();

        // RTSS_SHARED_MEMORY header:
        // 0: dwSignature ('RTSS' = 0x52545353), 4: dwVersion, 8: dwAppEntrySize,
        // 12: dwAppArrOffset, 16: dwAppArrSize
        let sig = read_volatile_u32(base, region_size, 0).unwrap_or(0);
        if sig == 0x5254_5353 {
            let entry_size = read_volatile_u32(base, region_size, 8).unwrap_or(0) as usize;
            let arr_offset = read_volatile_u32(base, region_size, 12).unwrap_or(0) as usize;
            let arr_count = (read_volatile_u32(base, region_size, 16).unwrap_or(0) as usize).min(256);

            if entry_size >= 312 && arr_offset >= 32 {
                let mut newest_ts: u32 = 0;
                for i in 0..arr_count {
                    let Some(entry_off) = i
                        .checked_mul(entry_size)
                        .and_then(|o| arr_offset.checked_add(o))
                    else {
                        break;
                    };
                    if entry_off.checked_add(312).map(|end| end > region_size).unwrap_or(true) {
                        break;
                    }
                    let pid = read_volatile_u32(base, region_size, entry_off).unwrap_or(0);
                    if pid == 0 {
                        continue;
                    }
                    // szName[260] at offset 4, dwFlags at 264, dwTime0 at 268, dwTime1 at 272,
                    // dwFrames at 276, dwFrameTime at 280
                    let t0 = read_volatile_u32(base, region_size, entry_off + 268).unwrap_or(0);
                    let t1 = read_volatile_u32(base, region_size, entry_off + 272).unwrap_or(0);
                    let frames = read_volatile_u32(base, region_size, entry_off + 276).unwrap_or(0);
                    let frame_time_us =
                        read_volatile_u32(base, region_size, entry_off + 280).unwrap_or(0);

                    let fps_val = if frame_time_us > 100 && frame_time_us < 2_000_000 {
                        Some((1_000_000u32 + frame_time_us / 2) / frame_time_us)
                    } else if t1 > t0 && frames > 0 {
                        let dt = t1 - t0;
                        if dt > 0 && dt < 5000 {
                            Some(((frames as u64 * 1000) / dt as u64) as u32)
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    if let Some(f) = fps_val {
                        if f > 0 && f < 2000 && t1 >= newest_ts {
                            newest_ts = t1;
                            best_fps = Some(f);
                            let s = read_bounded_cstr(base, region_size, entry_off + 4, 260);
                            best_app = s
                                .rsplit(['\\', '/'])
                                .next()
                                .unwrap_or("")
                                .trim_end_matches(".exe")
                                .to_string();
                        }
                    }
                }
            }
        }

        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(hmap);
        (best_fps, best_app)
    }
}

fn read_afterburner_temps() -> (Option<f32>, Option<f32>) {
    let name: Vec<u16> = "MAHMSharedMemory\0".encode_utf16().collect();
    unsafe {
        let Ok(hmap) = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name.as_ptr())) else {
            return (None, None);
        };
        let view = MapViewOfFile(hmap, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            let _ = CloseHandle(hmap);
            return (None, None);
        }

        let base = view.Value as *const u8;
        let region_size = mapped_region_size(view.Value);
        let mut cpu_t: Option<f32> = None;
        let mut gpu_t: Option<f32> = None;

        // MAHM_SHARED_MEMORY_HEADER:
        // 0: dwSignature ('MAHM' = 0x4D41484D), 4: dwVersion, 8: dwHeaderSize,
        // 12: dwNumEntries, 16: dwEntrySize
        let sig = read_volatile_u32(base, region_size, 0).unwrap_or(0);
        if sig == 0x4D41_484D {
            let header_size = read_volatile_u32(base, region_size, 8).unwrap_or(0) as usize;
            let num_entries =
                (read_volatile_u32(base, region_size, 12).unwrap_or(0) as usize).min(256);
            let entry_size = read_volatile_u32(base, region_size, 16).unwrap_or(0) as usize;

            // MAHM_SHARED_MEMORY_ENTRY: szSrcName[260] at 0, float data at 1300
            if header_size >= 24 && entry_size >= 1304 {
                for i in 0..num_entries {
                    let Some(entry_off) = i
                        .checked_mul(entry_size)
                        .and_then(|o| header_size.checked_add(o))
                    else {
                        break;
                    };
                    if entry_off.checked_add(1304).map(|end| end > region_size).unwrap_or(true) {
                        break;
                    }
                    let src_name =
                        read_bounded_cstr(base, region_size, entry_off, 260).to_lowercase();
                    let val = read_volatile_f32(base, region_size, entry_off + 1300).unwrap_or(0.0);
                    if !val.is_finite() || val <= 5.0 || val > 130.0 {
                        continue;
                    }
                    if gpu_t.is_none()
                        && (src_name == "gpu temperature" || src_name == "gpu1 temperature")
                    {
                        gpu_t = Some((val * 10.0).round() / 10.0);
                    } else if cpu_t.is_none()
                        && (src_name == "cpu temperature" || src_name == "cpu package temperature")
                    {
                        cpu_t = Some((val * 10.0).round() / 10.0);
                    }
                }
            }
        }

        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(hmap);
        (cpu_t, gpu_t)
    }
}
