#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod clipboard;
mod gesture_v2;
mod gpu;
mod ime_hook;
mod kvm_bridge;
mod phone;
mod routes;
mod security;
mod sensors;
mod tiktok_audio;
mod tiktok_ext;
mod tiktok_stream;
mod tray_session;
mod win_ctrl;

use audio::{AudioController, AudioState};
use chrono::{Datelike, Local};
use gesture_v2::GestureV2Bridge;
use gpu::{GpuInfo, GpuMonitor};
use phone::{PhoneBridge, PhonePower};
use routes::{build_router, load_config, AppState};
use security::PinRateLimiter;
use sensors::{ExtraSensors, MediaNowPlaying};
use serde::Serialize;
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysinfo::{Networks, System};
use tiktok_audio::TikTokAudioStreamer;
use tiktok_stream::TikTokStreamer;
use tokio::sync::{watch, Notify};

#[derive(Clone, Debug, Serialize, Default)]
struct CpuInfo {
    name: String,
    percent: f32,
    freq_mhz: u64,
    cores: usize,
}

#[derive(Clone, Debug, Serialize, Default)]
struct RamInfo {
    percent: f32,
    used_gb: f32,
    total_gb: f32,
}

#[derive(Clone, Debug, Serialize, Default)]
struct NetInfo {
    rx_kbps: f32,
    tx_kbps: f32,
}

#[derive(Clone, Debug, Serialize)]
struct MetricsSnapshot {
    time_str: String,
    date_str: String,
    weekday: String,
    lan_ip: String,
    uptime: String,
    cpu: CpuInfo,
    ram: RamInfo,
    gpu: GpuInfo,
    net: NetInfo,
    audio: AudioState,
    phone: PhonePower,
    kvm: kvm_bridge::KvmStatus,
    media: MediaNowPlaying,
    sensors: ExtraSensors,
}

fn read_win_cpu_times() -> (u64, u64) {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let ft_to_u64 = |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            let idle_u = ft_to_u64(idle);
            let total_u = ft_to_u64(kernel).saturating_add(ft_to_u64(user));
            return (idle_u, total_u);
        }
    }
    (0, 0)
}

fn get_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

fn app_base_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn spawn_telemetry_loop(
    audio_bg: AudioController,
    phone_read: PhoneBridge,
    media_read: Arc<Mutex<MediaNowPlaying>>,
    lan_ip: String,
    metrics_tx: watch::Sender<String>,
) {
    std::thread::spawn(move || {
        let mut sys = System::new();
        sys.refresh_cpu_all();
        sys.refresh_memory();
        let cpu_name = sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .unwrap_or_else(|| "CPU".to_string());
        let cpu_cores = sys.cpus().len();
        let total_ram_gb =
            (sys.total_memory() as f64 / (1024.0 * 1024.0 * 1024.0) * 100.0).round() as f32 / 100.0;

        let mut networks = Networks::new_with_refreshed_list();
        let mut gpu_mon = GpuMonitor::new();
        let mut last_tick = Instant::now();
        let mut prev_cpu_times = read_win_cpu_times();

        loop {
            std::thread::sleep(Duration::from_secs(2));
            let dt = last_tick.elapsed().as_secs_f64().max(0.2);
            last_tick = Instant::now();

            sys.refresh_cpu_frequency();
            sys.refresh_memory();
            networks.refresh(false);

            let cur_cpu_times = read_win_cpu_times();
            let d_idle = cur_cpu_times.0.saturating_sub(prev_cpu_times.0);
            let d_total = cur_cpu_times.1.saturating_sub(prev_cpu_times.1);
            prev_cpu_times = cur_cpu_times;
            let cpu_pct = if d_total > 0 {
                let busy = d_total.saturating_sub(d_idle) as f64;
                ((busy / d_total as f64) * 1000.0).round().clamp(0.0, 1000.0) as f32 / 10.0
            } else {
                0.0
            };
            let cpu_freq = sys.cpus().first().map(|c| c.frequency()).unwrap_or(0);
            let used_ram_gb =
                (sys.used_memory() as f64 / (1024.0 * 1024.0 * 1024.0) * 100.0).round() as f32
                    / 100.0;
            let ram_pct = if sys.total_memory() > 0 {
                ((sys.used_memory() as f64 / sys.total_memory() as f64) * 1000.0).round() as f32
                    / 10.0
            } else {
                0.0
            };

            let mut rx_bytes = 0u64;
            let mut tx_bytes = 0u64;
            for (_name, data) in &networks {
                rx_bytes += data.received();
                tx_bytes += data.transmitted();
            }
            let rx_kbps = ((rx_bytes as f64 / dt / 1024.0) * 10.0).round() as f32 / 10.0;
            let tx_kbps = ((tx_bytes as f64 / dt / 1024.0) * 10.0).round() as f32 / 10.0;

            let gpu = gpu_mon.sample();
            let aud = audio_bg.get_status();
            let ph = phone_read.get_state();

            let now = Local::now();
            let weekdays = [
                "Thứ 2", "Thứ 3", "Thứ 4", "Thứ 5", "Thứ 6", "Thứ 7", "Chủ nhật",
            ];
            let wd = weekdays[now.weekday().num_days_from_monday() as usize].to_string();

            let up = System::uptime();
            let hrs = up / 3600;
            let mins = (up % 3600) / 60;

            let snap = MetricsSnapshot {
                time_str: now.format("%H:%M:%S").to_string(),
                date_str: now.format("%d/%m/%Y").to_string(),
                weekday: wd,
                lan_ip: lan_ip.clone(),
                uptime: format!("{}h {:02}m", hrs, mins),
                cpu: CpuInfo {
                    name: cpu_name.clone(),
                    percent: cpu_pct,
                    freq_mhz: cpu_freq,
                    cores: cpu_cores,
                },
                ram: RamInfo {
                    percent: ram_pct,
                    used_gb: used_ram_gb,
                    total_gb: total_ram_gb,
                },
                gpu,
                net: NetInfo { rx_kbps, tx_kbps },
                audio: aud,
                phone: ph,
                kvm: kvm_bridge::get_status(ime_hook::get_kvm_toggle_key_str()),
                media: media_read.lock().map(|m| m.clone()).unwrap_or_default(),
                sensors: sensors::sample_extra_sensors(),
            };

            if let Ok(json_str) = serde_json::to_string(&snap) {
                let _ = metrics_tx.send(json_str);
            }
        }
    });
}

#[tokio::main]
async fn main() {
    let Some(_instance_mutex) = win_ctrl::ensure_single_instance() else {
        return;
    };

    let port: u16 = std::env::var("PC_HUB_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8765);

    let base_dir = app_base_dir();
    let data_dir = base_dir.join("data");
    let screenshots_dir = base_dir.join("screenshots");
    let cfg_path = data_dir.join("config.json");
    let initial_cfg = load_config(&cfg_path);

    // Secure by default: bind strictly to 127.0.0.1 unless user explicitly opted into LAN AND set a PIN!
    let bind_lan = initial_cfg.lan_enabled && initial_cfg.lan_pin.len() >= 4;
    let ws_token = security::generate_boot_token();
    let lan_ip = get_lan_ip();
    let shutdown_notify = Arc::new(Notify::new());

    // Start ultra-light Windows Low-Level Keyboard Hook (F9 toggle + KVM forwarder)
    ime_hook::start_keyboard_hook(&initial_cfg.kvm_toggle_key);

    // Start native 3rd-Monitor KVM Server on TCP :8766 (127.0.0.1 by default; LAN requires AUTH <pin>)
    kvm_bridge::start(
        8766,
        bind_lan,
        initial_cfg.lan_pin.clone(),
        initial_cfg.kvm_enabled,
        initial_cfg.kvm_edge_slide,
    );

    // Start native in-process Windows Core Audio COM STA thread (<1ms latency)
    let audio = AudioController::spawn();

    // Initialize ADB Phone Bridge & event-driven USB tracker (`host:track-devices`, 0% idle CPU!)
    let mut phone = PhoneBridge::new(port);
    phone.refresh_scrcpy_path();
    phone.start_usb_tracker();

    // Start Windows System Tray Icon + Lock/Unlock/Monitor-Off auto-standby sync
    tray_session::start(
        port,
        phone.clone(),
        initial_cfg.auto_sleep_phone,
        shutdown_notify.clone(),
    );

    // Start native Windows SMTC Now Playing watcher
    let media_state = sensors::start_media_watcher();

    let (metrics_tx, metrics_rx) = watch::channel("{}".to_string());
    spawn_telemetry_loop(
        audio.clone(),
        phone.clone(),
        media_state,
        lan_ip.clone(),
        metrics_tx,
    );

    let tiktok = TikTokStreamer::new(data_dir.clone(), port, ws_token.clone());
    let tiktok_audio = TikTokAudioStreamer::new(tiktok.clone());
    let gesture_v2 = GestureV2Bridge::new(
        base_dir.clone(),
        data_dir.clone(),
        initial_cfg.gesture_invert_vertical,
        initial_cfg.gesture_source.clone(),
    );
    if initial_cfg.gesture_v2_enabled {
        if initial_cfg.gesture_source == "pc_webcam" {
            let _ = gesture_v2.start();
        } else {
            gesture_v2.arm_phone_cam();
        }
    }
    let gesture_v2_shutdown = gesture_v2.clone();

    let state = AppState {
        metrics_rx,
        audio,
        phone,
        tiktok,
        tiktok_audio,
        gesture_v2,
        config: Arc::new(Mutex::new(initial_cfg)),
        rate_limiter: PinRateLimiter::new(),
        ws_token,
        port,
        lan_ip,
        data_dir,
        screenshots_dir,
    };

    let app = build_router(state);

    let bind_ip = if bind_lan {
        [0, 0, 0, 0]
    } else {
        [127, 0, 0, 1]
    };
    let addr = SocketAddr::from((bind_ip, port));
    match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                shutdown_notify.notified().await;
            })
            .await;
            gesture_v2_shutdown.stop();
        }
        Err(e) => {
            gesture_v2_shutdown.stop();
            let _ = std::fs::create_dir_all(base_dir.join("data"));
            let _ = std::fs::write(
                base_dir.join("data").join("startup_err.log"),
                format!("Bind error on {}: {}", addr, e),
            );
        }
    }
}
