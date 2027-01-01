use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const DEFAULT_PHONE_BRIGHTNESS: u8 = 128; // 50% sustained readability
static LAST_OFFLINE_RECONNECT_MS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize, Default)]
pub struct PhonePower {
    pub connected: bool,
    pub serial: String,
    pub voltage_v: f32,
    pub current_ma: i32,
    pub capacity: u8,
    pub temp_c: f32,
    pub usb_max_ma: i32,
    pub brightness: u8,
    pub volume: u8,
    pub muted: bool,
    pub standby: bool,
    pub split_tiktok: bool,
    pub screen_w: u32,
    pub screen_h: u32,
    pub landscape: bool,
    pub scrcpy_available: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PhoneTelemetryReport {
    pub capacity: u8,
    pub voltage_mv: i32,
    pub current_ma: i32,
    pub temp_c: f32,
    pub brightness: u8,
    pub volume: u8,
    pub muted: bool,
    pub landscape: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct PhoneApp {
    pub package: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct BgTaskInfo {
    pub package: String,
    pub label: String,
    pub ram_mb: f32,
}

struct FrameCache {
    bytes: Vec<u8>,
    captured_at: Instant,
}

#[derive(Clone)]
pub struct PhoneBridge {
    adb_path: PathBuf,
    scrcpy_path: Option<PathBuf>,
    state: Arc<Mutex<PhonePower>>,
    frame_cache: Arc<Mutex<Option<FrameCache>>>,
    last_usb_serial: Arc<Mutex<String>>,
    last_push_ms: Arc<Mutex<u64>>,
    saved_brightness: Arc<Mutex<u8>>,
    port: u16,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn find_adb() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local).join(r"Android\Sdk\platform-tools\adb.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("adb.exe")
}

fn find_scrcpy() -> Option<PathBuf> {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let winget_link = PathBuf::from(&local).join(r"Microsoft\WinGet\Links\scrcpy.exe");
        if winget_link.exists() {
            return Some(winget_link);
        }
        let pkgs = PathBuf::from(&local).join(r"Microsoft\WinGet\Packages");
        if let Ok(entries) = std::fs::read_dir(pkgs) {
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if n.contains("scrcpy") {
                    if let Ok(sub) = std::fs::read_dir(e.path()) {
                        for s in sub.flatten() {
                            let cand = s.path().join("scrcpy.exe");
                            if cand.exists() {
                                return Some(cand);
                            }
                        }
                    }
                    let direct = e.path().join("scrcpy.exe");
                    if direct.exists() {
                        return Some(direct);
                    }
                }
            }
        }
    }
    if let Ok(out) = Command::new("where")
        .arg("scrcpy")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    None
}

impl PhoneBridge {
    pub fn new(port: u16) -> Self {
        let scrcpy_path = find_scrcpy();
        let mut init = PhonePower::default();
        init.screen_w = 1280;
        init.screen_h = 720;
        init.landscape = true;
        init.brightness = DEFAULT_PHONE_BRIGHTNESS;
        init.volume = 60;
        init.usb_max_ma = 500;
        init.scrcpy_available = scrcpy_path.is_some();
        Self {
            adb_path: find_adb(),
            scrcpy_path,
            state: Arc::new(Mutex::new(init)),
            frame_cache: Arc::new(Mutex::new(None)),
            last_usb_serial: Arc::new(Mutex::new(String::new())),
            last_push_ms: Arc::new(Mutex::new(0)),
            saved_brightness: Arc::new(Mutex::new(DEFAULT_PHONE_BRIGHTNESS)),
            port,
        }
    }

    pub fn refresh_scrcpy_path(&mut self) {
        self.scrcpy_path = find_scrcpy();
        if let Ok(mut st) = self.state.lock() {
            st.scrcpy_available = self.scrcpy_path.is_some();
        }
    }

    fn adb_out(&self, args: &[&str]) -> Option<String> {
        let out = Command::new(&self.adb_path)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            None
        }
    }

    fn adb_run(&self, args: &[&str]) -> bool {
        Command::new(&self.adb_path)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// Accepts zero-overhead push telemetry directly from Android PC Hub app (POST /api/phone/report).
    pub fn apply_report(&self, rep: PhoneTelemetryReport) {
        if let Ok(mut ts) = self.last_push_ms.lock() {
            *ts = now_epoch_ms();
        }
        if let Ok(mut st) = self.state.lock() {
            st.connected = true;
            st.capacity = rep.capacity;
            st.voltage_v = ((rep.voltage_mv as f32 / 1000.0) * 1000.0).round() / 1000.0;
            st.current_ma = rep.current_ma;
            st.temp_c = (rep.temp_c * 10.0).round() / 10.0;
            if !st.standby && rep.brightness >= 2 {
                st.brightness = rep.brightness;
            }
            st.volume = rep.volume.min(100);
            st.muted = rep.muted;
            st.landscape = rep.landscape;
            let (w, h) = if rep.landscape { (1280, 720) } else { (720, 1280) };
            st.screen_w = w;
            st.screen_h = h;
        }
    }

    fn setup_reverse_and_launch(&self, serial: &str) {
        let rev = format!("tcp:{}", self.port);
        let _ = self.adb_run(&["-s", serial, "reverse", &rev, &rev]);
        let _ = self.adb_run(&["-s", serial, "reverse", "tcp:8766", "tcp:8766"]);
        // 24/7 Anti-Brownout 50% Brightness Profile (no root): trim hidden background radio/LED/haptic/CPU
        // drains (~60-120mA saved) so screen stays comfortably at 50% (128/255) on 500mA PC USB!
        let _ = self.adb_run(&[
            "-s",
            serial,
            "shell",
            "settings put global stay_on_while_plugged_in 7; \
             settings put global low_power 1; \
             settings put global low_power_sticky 1; \
             settings put global restricted_device_performance '1, 1'; \
             settings put global window_animation_scale 0; \
             settings put global transition_animation_scale 0; \
             settings put global animator_duration_scale 0; \
             settings put secure location_mode 0; \
             settings put global assisted_gps_enabled 0; \
             settings put global bluetooth_on 0; \
             settings put global wifi_scan_always_enabled 0; \
             settings put system nearby_scanning_enabled 0; \
             settings put system vibrate_when_ringing 0; \
             settings put system haptic_feedback_enabled 0; \
             settings put system sound_effects_enabled 0; \
             settings put system led_indicator_charing 0; \
             settings put system led_indicator_low_battery 0; \
             settings put system high_brightness_mode_user_enable 0; \
             svc data disable; \
             settings put system screen_brightness_mode 0; \
             settings put system screen_brightness 128; \
             am kill-all; \
             am force-stop com.tencent.mm; \
             am force-stop com.baidu.searchbox; \
             am force-stop com.eg.android.AlipayGphone; \
             am force-stop com.samsung.faceservice; \
             am force-stop com.sec.spp.push; \
             am force-stop com.samsung.android.app.galaxyfinder; \
             input keyevent 224; \
             am start -n com.pchub.kiosk/.MainActivity",
        ]);
    }

    pub fn force_reconnect_adb(&self) {
        if let Ok(mut last) = self.last_usb_serial.lock() {
            last.clear();
        }
        self.poll_once_force(true);
    }

    pub fn ensure_usb_ready(&self) {
        let serial = self.state.lock().map(|s| s.serial.clone()).unwrap_or_default();
        if !serial.is_empty() {
            let rev = format!("tcp:{}", self.port);
            let _ = self.adb_run(&["-s", &serial, "reverse", &rev, &rev]);
            let _ = self.adb_run(&["-s", &serial, "reverse", "tcp:8766", "tcp:8766"]);
        } else {
            self.poll_once_force(false);
        }
    }

    pub fn sleep_screen_for_shutdown(&self) {
        crate::kvm_bridge::send_cmd("S 1\n".to_string());
        let serial = self.state.lock().map(|s| s.serial.clone()).unwrap_or_default();
        if !serial.is_empty() {
            // Put display to deep sleep (keyevent 223) while 5VSB keeps degraded battery alive
            let _ = self.adb_run(&["-s", &serial, "shell", "input keyevent 223"]);
        }
    }

    /// Switches Zone 3 strictly inside PC Hub to the 9:16 TikTok page (NEVER splits or exits PC Hub!).
    pub fn toggle_tiktok_split(&self) -> (bool, bool, String) {
        let st = self.get_state();
        if !st.connected {
            return (false, false, "Điện thoại chưa kết nối USB ADB.".into());
        }
        let next = !st.split_tiktok;
        if let Ok(mut s) = self.state.lock() {
            s.split_tiktok = next;
        }
        if crate::kvm_bridge::is_connected() {
            crate::kvm_bridge::send_cmd(if next { "T 1\n".to_string() } else { "T 0\n".to_string() });
            let msg = if next {
                "Đã mở TikTok (tỉ lệ 9:16) ngay trong Ô 3!"
            } else {
                "Đã quay lại trình duyệt trong Ô 3."
            };
            (true, next, msg.into())
        } else {
            (false, false, "PC Hub trên điện thoại chưa kết nối KVM.".into())
        }
    }

    pub fn enter_standby_dim(&self) {
        let cur_b = self.state.lock().map(|s| s.brightness).unwrap_or(DEFAULT_PHONE_BRIGHTNESS);
        if cur_b > 5 {
            if let Ok(mut sb) = self.saved_brightness.lock() {
                *sb = cur_b;
            }
        }
        if let Ok(mut st) = self.state.lock() {
            st.standby = true;
        }
        crate::kvm_bridge::send_cmd("S 1\n".to_string());
        let _ = self.set_brightness(2, true);
    }

    pub fn exit_standby_dim(&self) {
        let restore_b = self
            .saved_brightness
            .lock()
            .map(|b| *b)
            .unwrap_or(DEFAULT_PHONE_BRIGHTNESS)
            .max(DEFAULT_PHONE_BRIGHTNESS);
        if let Ok(mut st) = self.state.lock() {
            st.standby = false;
        }
        crate::kvm_bridge::send_cmd("S 0\n".to_string());
        let _ = self.set_brightness(restore_b, true);
        let serial = self.state.lock().map(|s| s.serial.clone()).unwrap_or_default();
        if !serial.is_empty() {
            let _ = self.adb_run(&["-s", &serial, "shell", "input", "keyevent", "224"]);
        }
    }

    /// Event-driven ADB device tracker using raw TCP `host:track-devices` on 127.0.0.1:5037 (0% idle CPU!).
    pub fn start_usb_tracker(&self) {
        let me = self.clone();
        thread::spawn(move || {
            // Initial bootstrap poll once
            me.poll_once_force(true);

            loop {
                match TcpStream::connect_timeout(
                    &"127.0.0.1:5037".parse().unwrap(),
                    Duration::from_secs(2),
                ) {
                    Ok(mut stream) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                        if stream.write_all(b"0012host:track-devices").is_ok() {
                            let mut ok_hdr = [0u8; 4];
                            if stream.read_exact(&mut ok_hdr).is_ok() && &ok_hdr == b"OKAY" {
                                loop {
                                    let mut len_buf = [0u8; 4];
                                    match stream.read_exact(&mut len_buf) {
                                        Ok(()) => {
                                            let len_hex = std::str::from_utf8(&len_buf).unwrap_or("0");
                                            let n = usize::from_str_radix(len_hex, 16).unwrap_or(0);
                                            let mut payload = vec![0u8; n];
                                            if n > 0 && stream.read_exact(&mut payload).is_err() {
                                                break;
                                            }
                                            let list = String::from_utf8_lossy(&payload);
                                            me.handle_tracked_devices(&list);
                                        }
                                        Err(ref e)
                                            if e.kind() == std::io::ErrorKind::WouldBlock
                                                || e.kind() == std::io::ErrorKind::TimedOut =>
                                        {
                                            // Only fall back to adb shell if Android hasn't pushed telemetry in >18s
                                            me.fallback_poll_if_stale();
                                        }
                                        Err(_) => break,
                                    }
                                }
                            }
                        }
                    }
                    Err(_) => {
                        // ADB daemon not started yet -> start once, then fallback poll
                        let _ = me.adb_run(&["start-server"]);
                        me.poll_once_force(false);
                    }
                }
                thread::sleep(Duration::from_secs(3));
            }
        });
    }

    fn handle_tracked_devices(&self, list: &str) {
        let mut serial = String::new();
        let mut has_offline = false;
        for line in list.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if parts[1] == "device" {
                    serial = parts[0].to_string();
                    break;
                } else if parts[1] == "offline" {
                    has_offline = true;
                }
            }
        }
        if serial.is_empty() {
            if let Ok(mut last) = self.last_usb_serial.lock() {
                last.clear();
            }
            if let Ok(mut st) = self.state.lock() {
                st.connected = false;
                st.serial.clear();
            }
            if has_offline {
                // Debounced auto-heal (at most once / 15s, after 5s grace so RSA handshake is never interrupted!)
                let now = now_epoch_ms();
                let prev = LAST_OFFLINE_RECONNECT_MS.load(Ordering::Relaxed);
                if now.saturating_sub(prev) >= 15_000
                    && LAST_OFFLINE_RECONNECT_MS
                        .compare_exchange(prev, now, Ordering::SeqCst, Ordering::Relaxed)
                        .is_ok()
                {
                    let me = self.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_secs(5));
                        let out = me.adb_out(&["devices"]).unwrap_or_default();
                        if out.contains("\toffline") && !out.contains("\tdevice") {
                            let _ = me.adb_run(&["reconnect", "offline"]);
                        }
                    });
                }
            }
            return;
        }
        let is_new = {
            let mut last = self.last_usb_serial.lock().unwrap();
            if *last != serial {
                *last = serial.clone();
                true
            } else {
                false
            }
        };
        if let Ok(mut st) = self.state.lock() {
            st.connected = true;
            st.serial = serial.clone();
        }
        if is_new {
            self.setup_reverse_and_launch(&serial);
            self.read_battery_via_adb(&serial);
        }
    }

    fn fallback_poll_if_stale(&self) {
        let last_push = self.last_push_ms.lock().map(|v| *v).unwrap_or(0);
        let stale = now_epoch_ms().saturating_sub(last_push) > 18_000;
        let serial = self.state.lock().map(|s| s.serial.clone()).unwrap_or_default();
        if serial.is_empty() {
            // If phone rebooted while still plugged in, recover any offline ADB transport automatically
            let out = self.adb_out(&["devices"]).unwrap_or_default();
            if out.contains("\toffline") {
                let _ = self.adb_run(&["reconnect", "offline"]);
            }
            return;
        }
        if stale {
            let rev = format!("tcp:{}", self.port);
            let _ = self.adb_run(&["-s", &serial, "reverse", &rev, &rev]);
            let _ = self.adb_run(&["-s", &serial, "reverse", "tcp:8766", "tcp:8766"]);
            self.read_battery_via_adb(&serial);
        }
    }

    pub fn poll_once_force(&self, force_adb_read: bool) {
        let devices_out = self.adb_out(&["devices"]).unwrap_or_default();
        let mut serial = String::new();
        let mut has_offline = false;
        for line in devices_out.lines().skip(1) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if parts[1] == "device" {
                    serial = parts[0].to_string();
                    break;
                } else if parts[1] == "offline" {
                    has_offline = true;
                }
            }
        }
        if serial.is_empty() {
            if has_offline {
                let _ = self.adb_run(&["reconnect", "offline"]);
            }
            if let Ok(mut last) = self.last_usb_serial.lock() {
                last.clear();
            }
            if let Ok(mut st) = self.state.lock() {
                st.connected = false;
                st.serial.clear();
            }
            return;
        }
        let is_new = {
            let mut last = self.last_usb_serial.lock().unwrap();
            if *last != serial {
                *last = serial.clone();
                true
            } else {
                false
            }
        };
        if let Ok(mut st) = self.state.lock() {
            st.connected = true;
            st.serial = serial.clone();
        }
        if is_new {
            self.setup_reverse_and_launch(&serial);
        }
        if is_new || force_adb_read {
            self.read_battery_via_adb(&serial);
        }
    }

    fn read_battery_via_adb(&self, serial: &str) {
        let cmd = "v=$(cat /sys/class/power_supply/battery/voltage_now 2>/dev/null);\
                   i=$(cat /sys/class/power_supply/battery/current_now 2>/dev/null);\
                   c=$(cat /sys/class/power_supply/battery/capacity 2>/dev/null);\
                   m=$(cat /sys/class/power_supply/s2mu005-charger/current_max 2>/dev/null);\
                   b=$(settings get system screen_brightness 2>/dev/null);\
                   t=$(cat /sys/class/power_supply/battery/temp 2>/dev/null);\
                   echo $v,$i,$c,$m,$b,$t";

        if let Some(out) = self.adb_out(&["-s", serial, "shell", cmd]) {
            let parts: Vec<&str> = out.split(',').collect();
            if parts.len() >= 5 {
                let raw_v: f32 = parts[0].trim().parse().unwrap_or(0.0);
                let voltage_v = if raw_v > 10000.0 {
                    (raw_v / 1_000_000.0 * 1000.0).round() / 1000.0
                } else {
                    raw_v / 1000.0
                };
                let current_ma: i32 = parts[1].trim().parse().unwrap_or(0);
                let capacity: u8 = parts[2].trim().parse().unwrap_or(0);
                let usb_max_ma: i32 = parts[3].trim().parse().unwrap_or(500);
                let brightness: u8 = parts[4].trim().parse().unwrap_or(100);
                let raw_t: f32 = parts.get(5).and_then(|x| x.trim().parse().ok()).unwrap_or(0.0);
                let temp_c = if raw_t > 100.0 { raw_t / 10.0 } else { raw_t };

                if let Ok(mut st) = self.state.lock() {
                    st.connected = true;
                    st.serial = serial.to_string();
                    st.voltage_v = voltage_v;
                    st.current_ma = current_ma;
                    st.capacity = capacity;
                    st.temp_c = temp_c;
                    st.usb_max_ma = usb_max_ma;
                    if !st.standby {
                        st.brightness = brightness;
                    }
                    st.scrcpy_available = self.scrcpy_path.is_some() || find_scrcpy().is_some();
                }
            }
        }
    }

    pub fn get_state(&self) -> PhonePower {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn invalidate_frame_cache(&self) {
        if let Ok(mut c) = self.frame_cache.lock() {
            *c = None;
        }
    }

    pub fn capture_frame_png(&self) -> Option<(Vec<u8>, u32, u32)> {
        let st = self.get_state();
        if !st.connected {
            return None;
        }
        if let Ok(c) = self.frame_cache.lock() {
            if let Some(ref cached) = *c {
                if cached.captured_at.elapsed() < Duration::from_millis(220) {
                    return Some((cached.bytes.clone(), st.screen_w, st.screen_h));
                }
            }
        }

        let out = Command::new(&self.adb_path)
            .args(["-s", &st.serial, "exec-out", "screencap", "-p"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;

        if out.status.success() && out.stdout.len() > 128 && &out.stdout[..4] == b"\x89PNG" {
            // Read actual PNG width/height directly from IHDR bytes 16..24!
            let w = u32::from_be_bytes([out.stdout[16], out.stdout[17], out.stdout[18], out.stdout[19]]);
            let h = u32::from_be_bytes([out.stdout[20], out.stdout[21], out.stdout[22], out.stdout[23]]);
            if let Ok(mut s) = self.state.lock() {
                s.screen_w = w;
                s.screen_h = h;
                s.landscape = w > h;
            }
            if let Ok(mut c) = self.frame_cache.lock() {
                *c = Some(FrameCache {
                    bytes: out.stdout.clone(),
                    captured_at: Instant::now(),
                });
            }
            return Some((out.stdout, w, h));
        }
        None
    }

    pub fn tap_norm(&self, nx: f32, ny: f32) -> bool {
        let st = self.get_state();
        if !st.connected {
            return false;
        }
        let x = (nx.clamp(0.0, 1.0) * st.screen_w as f32).round() as u32;
        let y = (ny.clamp(0.0, 1.0) * st.screen_h as f32).round() as u32;
        let xs = x.to_string();
        let ys = y.to_string();
        let ok = self.adb_run(&["-s", &st.serial, "shell", "input", "tap", &xs, &ys]);
        self.invalidate_frame_cache();
        ok
    }

    pub fn swipe_norm(&self, nx1: f32, ny1: f32, nx2: f32, ny2: f32, ms: u32) -> bool {
        let st = self.get_state();
        if !st.connected {
            return false;
        }
        let x1 = (nx1.clamp(0.0, 1.0) * st.screen_w as f32).round() as u32;
        let y1 = (ny1.clamp(0.0, 1.0) * st.screen_h as f32).round() as u32;
        let x2 = (nx2.clamp(0.0, 1.0) * st.screen_w as f32).round() as u32;
        let y2 = (ny2.clamp(0.0, 1.0) * st.screen_h as f32).round() as u32;
        let dur = ms.clamp(80, 1200);
        let ok = self.adb_run(&[
            "-s",
            &st.serial,
            "shell",
            "input",
            "swipe",
            &x1.to_string(),
            &y1.to_string(),
            &x2.to_string(),
            &y2.to_string(),
            &dur.to_string(),
        ]);
        self.invalidate_frame_cache();
        ok
    }

    pub fn send_key(&self, key: &str) -> bool {
        let st = self.get_state();
        if !st.connected {
            return false;
        }
        let key_low = key.to_lowercase();
        let code = match key_low.as_str() {
            "back" => "4",
            "home" => "3",
            "recent" | "recents" => "187",
            "wakeup" => "224",
            "sleep" => "223",
            "power" => "26",
            "vol_up" => "24",
            "vol_down" => "25",
            "enter" => "66",
            "del" | "backspace" => "67",
            "play_pause" => "85",
            other if other.chars().all(|c| c.is_ascii_digit()) => other,
            _ => return false,
        };
        let ok = self.adb_run(&["-s", &st.serial, "shell", "input", "keyevent", code]);
        self.invalidate_frame_cache();
        ok
    }

    pub fn send_text(&self, text: &str) -> bool {
        let st = self.get_state();
        if !st.connected || text.is_empty() {
            return false;
        }
        let Some(safe) = crate::security::sanitize_adb_input_text(text) else {
            return false;
        };
        let quoted = crate::security::posix_shell_quote(&safe);
        let ok = self.adb_run(&["-s", &st.serial, "shell", "input", "text", &quoted]);
        self.invalidate_frame_cache();
        ok
    }

    pub fn set_brightness(&self, level: u8, persist_adb: bool) -> bool {
        let clamped = level.max(2);
        let kvm_sent = if crate::kvm_bridge::is_connected() {
            crate::kvm_bridge::send_cmd(format!("B {}\n", clamped));
            true
        } else {
            false
        };
        if let Ok(mut s) = self.state.lock() {
            s.brightness = clamped;
        }
        if !persist_adb && kvm_sent {
            return true;
        }
        let st = self.get_state();
        if !st.connected || st.serial.is_empty() {
            return kvm_sent;
        }
        let val = clamped.to_string();
        let ok = self.adb_run(&[
            "-s",
            &st.serial,
            "shell",
            "settings",
            "put",
            "system",
            "screen_brightness",
            &val,
        ]);
        ok || kvm_sent
    }

    pub fn set_volume(&self, volume_pct: u8) -> bool {
        let pct = volume_pct.min(100);
        if let Ok(mut s) = self.state.lock() {
            s.volume = pct;
            s.muted = pct == 0;
        }
        if crate::kvm_bridge::is_connected() {
            crate::kvm_bridge::send_cmd(format!("V {}\n", pct));
            return true;
        }
        let st = self.get_state();
        if !st.connected || st.serial.is_empty() {
            return false;
        }
        let step = ((pct as f32 / 100.0) * 15.0).round() as u8;
        self.adb_run(&[
            "-s",
            &st.serial,
            "shell",
            "media",
            "volume",
            "--stream",
            "3",
            "--set",
            &step.to_string(),
        ])
    }

    pub fn set_rotation(&self, mode: &str) -> bool {
        let st = self.get_state();
        if !st.connected {
            return false;
        }
        let cmd = match mode {
            "portrait" => "settings put system accelerometer_rotation 0; settings put system user_rotation 0",
            "landscape" => "settings put system accelerometer_rotation 0; settings put system user_rotation 1",
            "toggle" => {
                if st.landscape {
                    "settings put system accelerometer_rotation 0; settings put system user_rotation 0"
                } else {
                    "settings put system accelerometer_rotation 0; settings put system user_rotation 1"
                }
            }
            _ => "settings put system accelerometer_rotation 1",
        };
        let ok = self.adb_run(&["-s", &st.serial, "shell", cmd]);
        self.invalidate_frame_cache();
        ok
    }

    pub fn launch_on_phone(&self, target: &str, custom_url: Option<&str>) -> (bool, String) {
        let st = self.get_state();
        if !st.connected {
            return (false, "Điện thoại chưa kết nối ADB.".into());
        }
        let _ = self.adb_run(&["-s", &st.serial, "shell", "input", "keyevent", "224"]);

        if let Some(u) = custom_url {
            let trimmed = u.trim();
            if !trimmed.is_empty() {
                let url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                    match crate::security::validate_http_url(trimmed) {
                        Some(valid) => valid,
                        None => return (false, "URL không hợp lệ hoặc chứa ký tự không an toàn.".into()),
                    }
                } else {
                    let encoded = crate::security::url_encode_query(trimmed);
                    format!("https://m.youtube.com/results?search_query={}", encoded)
                };
                // Prefer locked-in Zone 3 WebView inside PC Hub so it NEVER exits the app!
                if crate::kvm_bridge::send_zone3_url(&url) {
                    self.invalidate_frame_cache();
                    return (true, format!("Đã mở trong Ô 3 (khóa kín): {}", url));
                }
                let quoted_url = crate::security::posix_shell_quote(&url);
                let ok = self.adb_run(&[
                    "-s",
                    &st.serial,
                    "shell",
                    "am",
                    "start",
                    "-a",
                    "android.intent.action.VIEW",
                    "-d",
                    &quoted_url,
                ]);
                self.invalidate_frame_cache();
                return (ok, format!("Đã mở trên điện thoại: {}", url));
            }
        }

        let t = target.trim().to_lowercase();
        // Keep web targets strictly inside Zone 3 WebView when PC Hub Kiosk KVM is active!
        if crate::kvm_bridge::is_connected() {
            let zone3_url = match t.as_str() {
                "youtube" => Some("https://m.youtube.com"),
                "browser" => Some("https://www.google.com"),
                "messenger" => Some("https://www.messenger.com"),
                _ => None,
            };
            if let Some(zurl) = zone3_url {
                crate::kvm_bridge::send_zone3_url(zurl);
                self.invalidate_frame_cache();
                return (true, format!("Đã mở {} ngay trong Ô 3 (không out app).", t));
            }
        }
        let res = match t.as_str() {
            "youtube" => {
                // Auto-detect native YouTube app; fallback cleanly to m.youtube.com on phone browser!
                let has_yt = self
                    .adb_out(&["-s", &st.serial, "shell", "pm", "path", "com.google.android.youtube"])
                    .map(|s| s.contains("package:"))
                    .unwrap_or(false);
                if has_yt {
                    let ok = self.adb_run(&[
                        "-s",
                        &st.serial,
                        "shell",
                        "monkey",
                        "-p",
                        "com.google.android.youtube",
                        "-c",
                        "android.intent.category.LAUNCHER",
                        "1",
                    ]);
                    (ok, "Đã mở app YouTube trên điện thoại.".into())
                } else {
                    let ok = self.adb_run(&[
                        "-s",
                        &st.serial,
                        "shell",
                        "am",
                        "start",
                        "-a",
                        "android.intent.action.VIEW",
                        "-d",
                        "https://m.youtube.com",
                    ]);
                    (ok, "Đã mở YouTube trên trình duyệt điện thoại.".into())
                }
            }
            "browser" => {
                let ok = self.adb_run(&[
                    "-s",
                    &st.serial,
                    "shell",
                    "monkey",
                    "-p",
                    "com.sec.android.app.sbrowser",
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ]);
                (ok, "Đã mở trình duyệt trên điện thoại.".into())
            }
            "camera" => {
                if crate::kvm_bridge::is_connected() {
                    crate::kvm_bridge::send_cmd("A camera\n".to_string());
                    (true, "Đã mở Camera gốc trên SM-G5700.".into())
                } else {
                    let ok = self.adb_run(&[
                        "-s",
                        &st.serial,
                        "shell",
                        "am",
                        "start",
                        "-n",
                        "com.sec.android.app.camera/.Camera",
                    ]);
                    (ok, "Đã mở Camera gốc trên SM-G5700.".into())
                }
            }
            "gallery" => {
                let ok = self.adb_run(&[
                    "-s",
                    &st.serial,
                    "shell",
                    "monkey",
                    "-p",
                    "com.sec.android.gallery3d",
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ]);
                (ok, "Đã mở Thư viện ảnh trên điện thoại.".into())
            }
            "tiktok" => {
                let (ok, _active, msg) = self.toggle_tiktok_split();
                (ok, msg)
            }
            "store" => {
                let ok = self.adb_run(&[
                    "-s",
                    &st.serial,
                    "shell",
                    "monkey",
                    "-p",
                    "com.android.vending",
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ]);
                (ok, "Đã mở CH Play trên điện thoại.".into())
            }
            "settings" => {
                let ok = self.adb_run(&[
                    "-s",
                    &st.serial,
                    "shell",
                    "am",
                    "start",
                    "-a",
                    "android.settings.SETTINGS",
                ]);
                (ok, "Đã mở Cài đặt trên điện thoại.".into())
            }
            "kiosk" | "pchub" => {
                let rev = format!("tcp:{}", self.port);
                let _ = self.adb_run(&["-s", &st.serial, "reverse", &rev, &rev]);
                let ok = self.adb_run(&[
                    "-s",
                    &st.serial,
                    "shell",
                    "am",
                    "start",
                    "-n",
                    "com.pchub.kiosk/.MainActivity",
                ]);
                (ok, "Đã quay lại PC Hub Kiosk trên điện thoại.".into())
            }
            pkg if crate::security::is_valid_android_package(pkg) =>
            {
                let ok = self.adb_run(&[
                    "-s",
                    &st.serial,
                    "shell",
                    "monkey",
                    "-p",
                    pkg,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ]);
                (ok, format!("Đã mở app {} trên điện thoại.", pkg))
            }
            _ => (false, format!("Không nhận diện được ứng dụng: {}", target)),
        };
        self.invalidate_frame_cache();
        res
    }

    pub fn list_phone_apps(&self) -> Vec<PhoneApp> {
        let st = self.get_state();
        if !st.connected {
            return Vec::new();
        }
        let mut apps = vec![
            PhoneApp { package: "youtube".into(), label: "YouTube".into() },
            PhoneApp { package: "browser".into(), label: "Trình duyệt".into() },
            PhoneApp { package: "camera".into(), label: "Camera".into() },
            PhoneApp { package: "gallery".into(), label: "Thư viện".into() },
            PhoneApp { package: "tiktok".into(), label: "TikTok".into() },
            PhoneApp { package: "settings".into(), label: "Cài đặt".into() },
            PhoneApp { package: "kiosk".into(), label: "PC Hub".into() },
        ];
        // Also fetch enabled 3rd-party packages dynamically!
        if let Some(out) = self.adb_out(&["-s", &st.serial, "shell", "pm", "list", "packages", "-3", "-e"]) {
            for line in out.lines() {
                let pkg = line.trim().trim_start_matches("package:");
                if pkg.is_empty()
                    || pkg == "com.pchub.kiosk"
                    || pkg == "com.zhiliaoapp.musically"
                    || pkg == "com.android.vending"
                {
                    continue;
                }
                let label = match pkg {
                    "com.facebook.orca" => "Messenger".to_string(),
                    "com.facebook.katana" => "Facebook".to_string(),
                    "com.zing.zalo" => "Zalo".to_string(),
                    "com.google.android.youtube" => "YouTube App".to_string(),
                    "com.android.chrome" => "Chrome".to_string(),
                    "com.dev47apps.droidcam" => "DroidCam".to_string(),
                    "com.tencent.mm" => "WeChat".to_string(),
                    "com.eg.android.AlipayGphone" => "Alipay".to_string(),
                    other => other.rsplit('.').next().unwrap_or(other).to_string(),
                };
                apps.push(PhoneApp {
                    package: pkg.to_string(),
                    label,
                });
            }
        }
        apps
    }

    fn is_protected_package(pkg: &str) -> bool {
        let p = pkg.trim();
        p.is_empty()
            || p == "com.pchub.kiosk"
            || p == "com.google.android.webview"
            || p == "com.android.systemui"
            || p == "com.android.phone"
            || p == "com.android.shell"
            || p == "com.android.bluetooth"
            || p == "com.android.nfc"
            || p == "com.sec.android.inputmethod"
            || p == "com.sec.android.app.launcher"
            || p == "com.sec.imsservice"
            || p.starts_with("android.process.")
            || p.starts_with("com.android.providers.")
            || p.starts_with("com.qualcomm.")
            || p.starts_with("com.samsung.android.incallui")
    }

    fn friendly_task_label(pkg: &str) -> String {
        match pkg {
            "com.zhiliaoapp.musically" | "com.ss.android.ugc.trill" => "TikTok App".into(),
            "com.tencent.mm" => "WeChat".into(),
            "com.eg.android.AlipayGphone" => "Alipay".into(),
            "com.baidu.searchbox" => "Baidu".into(),
            "com.facebook.orca" => "Messenger".into(),
            "com.facebook.katana" => "Facebook".into(),
            "com.zing.zalo" => "Zalo".into(),
            "com.google.android.youtube" => "YouTube App".into(),
            "com.android.chrome" => "Chrome".into(),
            "com.sec.android.app.sbrowser" => "Samsung Browser".into(),
            "com.sec.android.gallery3d" => "Thư viện ảnh".into(),
            "com.sec.android.app.camera" => "Camera gốc".into(),
            "com.samsung.android.app.galaxyfinder" => "Galaxy Finder".into(),
            "com.samsung.android.messaging" => "Tin nhắn".into(),
            "com.samsung.faceservice" => "FaceService".into(),
            "com.sec.spp.push" => "Samsung Push".into(),
            "com.samsung.cmh" => "Samsung CMH".into(),
            "com.samsung.ipservice" => "Samsung IPService".into(),
            "com.enhance.gameservice" => "Game Service".into(),
            "com.samsung.android.shealth" => "Samsung Health".into(),
            "com.samsung.android.scloud" => "Samsung Cloud".into(),
            "com.samsung.android.oneconnect" => "SmartThings".into(),
            "com.samsung.android.weather" | "com.sec.android.daemonapp" => "Thời tiết".into(),
            "com.samsung.android.app.music.chn" => "Samsung Music".into(),
            "com.samsung.android.email.provider" => "Email".into(),
            "com.mobilesrepublic.sohu.launcher" => "Sohu News".into(),
            other => {
                let tail = other.rsplit('.').next().unwrap_or(other);
                let mut chars = tail.chars();
                match chars.next() {
                    Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                    None => other.to_string(),
                }
            }
        }
    }

    pub fn list_bg_tasks(&self) -> Vec<BgTaskInfo> {
        let st = self.get_state();
        if !st.connected {
            return Vec::new();
        }
        let Some(out) = self.adb_out(&["-s", &st.serial, "shell", "ps", "-A", "-o", "RSS,NAME"]) else {
            return Vec::new();
        };
        let mut by_pkg: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        for line in out.lines().skip(1) {
            let mut it = line.split_whitespace();
            let Some(rss_s) = it.next() else { continue };
            let Some(name_s) = it.next() else { continue };
            let Ok(rss_kb) = rss_s.parse::<u64>() else { continue };
            let base = name_s.split(':').next().unwrap_or(name_s).trim();
            if !base.contains('.') || Self::is_protected_package(base) {
                continue;
            }
            if !base
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
            {
                continue;
            }
            *by_pkg.entry(base.to_string()).or_insert(0) += rss_kb;
        }
        let mut list: Vec<BgTaskInfo> = by_pkg
            .into_iter()
            .filter(|(_, kb)| *kb >= 6 * 1024)
            .map(|(pkg, kb)| BgTaskInfo {
                label: Self::friendly_task_label(&pkg),
                package: pkg,
                ram_mb: ((kb as f32 / 1024.0) * 10.0).round() / 10.0,
            })
            .collect();
        list.sort_by(|a, b| b.ram_mb.partial_cmp(&a.ram_mb).unwrap_or(std::cmp::Ordering::Equal));
        list.truncate(12);
        list
    }

    pub fn kill_bg_task(&self, target: &str) -> (bool, usize, String) {
        let st = self.get_state();
        if !st.connected {
            return (false, 0, "Điện thoại chưa kết nối USB ADB.".into());
        }
        let t = target.trim();
        if t == "__ALL__" {
            let tasks = self.list_bg_tasks();
            let mut cmd = String::from("am kill-all");
            let mut count = 0usize;
            for item in &tasks {
                if !Self::is_protected_package(&item.package)
                    && crate::security::is_valid_android_package(&item.package)
                {
                    cmd.push_str("; am force-stop ");
                    cmd.push_str(&crate::security::posix_shell_quote(&item.package));
                    count += 1;
                }
            }
            let ok = self.adb_run(&["-s", &st.serial, "shell", &cmd]);
            let msg = if count > 0 {
                format!("Đã dọn {} tác vụ ngầm!", count)
            } else {
                "Đã dọn sạch bộ nhớ đệm ngầm!".into()
            };
            return (ok, count, msg);
        }
        if Self::is_protected_package(t) || !crate::security::is_valid_android_package(t) {
            return (false, 0, "Gói hệ thống được bảo vệ, không tắt.".into());
        }
        let quoted_pkg = crate::security::posix_shell_quote(t);
        let ok = self.adb_run(&["-s", &st.serial, "shell", "am", "force-stop", &quoted_pkg]);
        let label = Self::friendly_task_label(t);
        (ok, if ok { 1 } else { 0 }, format!("Đã tắt {}!", label))
    }

    pub fn launch_scrcpy(&self) -> (bool, String) {
        let st = self.get_state();
        if !st.connected {
            return (false, "Điện thoại chưa kết nối USB ADB.".into());
        }
        let exe = self.scrcpy_path.clone().or_else(find_scrcpy);
        let Some(scrcpy) = exe else {
            return (false, "Chưa tìm thấy scrcpy trên PC.".into());
        };
        let spawned = Command::new(scrcpy)
            .args([
                "-s",
                &st.serial,
                "--window-title",
                "SM-G5700 Remote (60fps)",
                "--max-size",
                "1024",
                "--video-bit-rate",
                "4M",
                "--stay-awake",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        match spawned {
            Ok(_) => (true, "Đã mở cửa sổ scrcpy 60fps trên PC!".into()),
            Err(e) => (false, format!("Lỗi mở scrcpy: {}", e)),
        }
    }
}
