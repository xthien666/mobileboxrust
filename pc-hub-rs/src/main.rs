#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod clipboard;
mod gpu;
mod ime_hook;
mod kvm_bridge;
mod phone;
mod sensors;
mod tiktok_audio;
mod tiktok_stream;
mod tray_session;
mod win_ctrl;

use audio::{AudioController, AudioState};
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Datelike, Local};
use futures_core::Stream;
use gpu::{GpuInfo, GpuMonitor};
use phone::{PhoneBridge, PhonePower, PhoneTelemetryReport};
use sensors::{ExtraSensors, MediaNowPlaying};
use tiktok_audio::TikTokAudioStreamer;
use tiktok_stream::TikTokStreamer;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysinfo::{Networks, System};
use tokio::sync::watch;

const INDEX_HTML: &str = include_str!("../web/index.html");
const STYLES_CSS: &str = include_str!("../web/styles.css");
const APP_JS: &str = include_str!("../web/app.js");

#[derive(Clone, Debug, Serialize, Deserialize)]
struct HubConfig {
    lan_pin: String,
    #[serde(default = "default_true")]
    kvm_enabled: bool,
    #[serde(default)]
    kvm_edge_slide: bool,
    #[serde(default = "default_kvm_key")]
    kvm_toggle_key: String,
    #[serde(default = "default_true")]
    auto_sleep_phone: bool,
}

fn default_true() -> bool {
    true
}

fn default_kvm_key() -> String {
    "F9".to_string()
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            lan_pin: String::new(),
            kvm_enabled: true,
            kvm_edge_slide: false,
            kvm_toggle_key: "F9".to_string(),
            auto_sleep_phone: true,
        }
    }
}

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

#[derive(Clone)]
struct AppState {
    metrics_rx: watch::Receiver<String>,
    audio: AudioController,
    phone: PhoneBridge,
    tiktok: TikTokStreamer,
    tiktok_audio: TikTokAudioStreamer,
    config: Arc<Mutex<HubConfig>>,
    data_dir: PathBuf,
    screenshots_dir: PathBuf,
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

fn load_config(path: &PathBuf) -> HubConfig {
    if let Ok(txt) = std::fs::read_to_string(path) {
        if let Ok(cfg) = serde_json::from_str::<HubConfig>(&txt) {
            return cfg;
        }
    }
    HubConfig::default()
}

fn save_config(path: &PathBuf, cfg: &HubConfig) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(txt) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(path, txt);
    }
}

fn verify_pin(addr: SocketAddr, headers: &HeaderMap, cfg: &Arc<Mutex<HubConfig>>) -> Result<(), StatusCode> {
    if addr.ip().is_loopback() {
        return Ok(());
    }
    let pin = cfg.lock().map(|c| c.lan_pin.clone()).unwrap_or_default();
    if pin.is_empty() {
        return Ok(());
    }
    let supplied = headers
        .get("x-hub-pin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if supplied.trim() == pin {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

// ===== STATIC ROUTES =====
async fn route_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn route_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLES_CSS)
}

async fn route_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
}

// ===== TELEMETRY ROUTES =====
async fn route_metrics(State(st): State<AppState>) -> impl IntoResponse {
    let body = st.metrics_rx.borrow().clone();
    ([(header::CONTENT_TYPE, "application/json; charset=utf-8")], body)
}

async fn route_stream(
    State(st): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut rx = st.metrics_rx.clone();
    let initial = rx.borrow_and_update().clone();
    let stream = async_stream_watch(initial, rx);
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

fn async_stream_watch(
    initial: String,
    mut rx: watch::Receiver<String>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let (tx, mrx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(4);
    tokio::spawn(async move {
        if tx.send(Ok(Event::default().data(initial))).await.is_err() {
            return;
        }
        while rx.changed().await.is_ok() {
            let data = rx.borrow_and_update().clone();
            if tx.send(Ok(Event::default().data(data))).await.is_err() {
                break;
            }
        }
    });
    tokio_stream::wrappers::ReceiverStream::new(mrx)
}

// ===== AUDIO ROUTES =====
#[derive(Deserialize)]
struct VolReq {
    volume: u8,
}

#[derive(Deserialize)]
struct SwitchReq {
    device_id: String,
}

async fn route_audio_get(State(st): State<AppState>) -> Json<AudioState> {
    let aud = st.audio.clone();
    let res = tokio::task::spawn_blocking(move || aud.get_status())
        .await
        .unwrap_or_default();
    Json(res)
}

async fn route_audio_vol(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<VolReq>,
) -> Result<Json<AudioState>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let aud = st.audio.clone();
    let res = tokio::task::spawn_blocking(move || aud.set_volume(body.volume))
        .await
        .unwrap_or_default();
    Ok(Json(res))
}

async fn route_audio_mute(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
) -> Result<Json<AudioState>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let aud = st.audio.clone();
    let res = tokio::task::spawn_blocking(move || aud.toggle_mute())
        .await
        .unwrap_or_default();
    Ok(Json(res))
}

async fn route_audio_switch(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<SwitchReq>,
) -> Result<Json<AudioState>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let aud = st.audio.clone();
    let id = body.device_id;
    let res = tokio::task::spawn_blocking(move || aud.switch_device(id))
        .await
        .unwrap_or_default();
    Ok(Json(res))
}

// ===== TIKTOK PC STREAM TOGGLE IN ZONE 3 =====
async fn route_phone_tiktok_split(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let tiktok = st.tiktok.clone();
    let (ok, active, message) = tokio::task::spawn_blocking(move || {
        let (ok, active, msg) = phone.toggle_tiktok_split();
        if ok {
            if active {
                tiktok.start(true);
            } else {
                tiktok.stop(false);
            }
        }
        (ok, active, msg)
    })
    .await
    .unwrap_or((false, false, "Lỗi gọi ADB.".into()));
    Ok(Json(serde_json::json!({
        "ok": ok,
        "active": active,
        "message": message
    })))
}

// ===== TIKTOK PC -> PHONE 360x640 ULTRA-LIGHT STREAM ROUTES =====
#[derive(Deserialize, Default)]
struct TikTokStartReq {
    #[serde(default = "default_true")]
    launch: bool,
}

async fn route_tiktok_start(
    State(st): State<AppState>,
    body: Option<Json<TikTokStartReq>>,
) -> Json<serde_json::Value> {
    let launch = body.map(|b| b.launch).unwrap_or(true);
    let tt = st.tiktok.clone();
    let res = tokio::task::spawn_blocking(move || tt.start(launch))
        .await
        .unwrap_or_default();
    Json(serde_json::json!({ "ok": true, "status": res }))
}

#[derive(Deserialize, Default)]
struct TikTokStopReq {
    #[serde(default)]
    close_window: bool,
}

async fn route_tiktok_stop(
    State(st): State<AppState>,
    body: Option<Json<TikTokStopReq>>,
) -> Json<serde_json::Value> {
    let close = body.map(|b| b.close_window).unwrap_or(false);
    let tt = st.tiktok.clone();
    let res = tokio::task::spawn_blocking(move || tt.stop(close))
        .await
        .unwrap_or_default();
    Json(serde_json::json!({ "ok": true, "status": res }))
}

async fn route_tiktok_status(State(st): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "video": st.tiktok.get_status(),
        "audio": st.tiktok_audio.get_diag()
    }))
}

#[derive(Deserialize)]
struct TikTokInputReq {
    action: String,
    nx: Option<f32>,
    ny: Option<f32>,
}

async fn route_tiktok_input(
    State(st): State<AppState>,
    Json(body): Json<TikTokInputReq>,
) -> Json<serde_json::Value> {
    if body.action == "next" || body.action == "prev" {
        st.tiktok_audio.flush_for_ms(140);
    }
    // Primary path: direct WebSocket command into TikTok DOM!
    // Works 100% even when Brave is hidden off-screen (-2400, 40) behind fullscreen CS2 (zero focus steal)!
    let cmd_json = serde_json::json!({
        "action": body.action,
        "nx": body.nx,
        "ny": body.ny,
    })
    .to_string();
    if st.tiktok_audio.send_cmd(cmd_json) {
        return Json(serde_json::json!({ "ok": true, "via": "ws" }));
    }
    // Fallback if extension is still loading: Win32 PostMessageW
    let tt = st.tiktok.clone();
    let ok = tokio::task::spawn_blocking(move || tt.send_input(&body.action, body.nx, body.ny))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok, "via": "win32" }))
}

async fn route_tiktok_raw(State(st): State<AppState>) -> Response {
    let (rx, guard) = st.tiktok.subscribe();
    let stream = async_stream_raw(rx, guard);
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

fn async_stream_raw(
    rx: watch::Receiver<Arc<Vec<u8>>>,
    guard: tiktok_stream::ViewerGuard,
) -> impl Stream<Item = Result<Bytes, Infallible>> {
    use tokio_stream::wrappers::WatchStream;
    use tokio_stream::StreamExt;
    let _hold = guard;
    WatchStream::new(rx).filter_map(move |frame| {
        let _keep = &_hold;
        if frame.is_empty() {
            return None;
        }
        let len = frame.len() as u32;
        let mut out = Vec::with_capacity(4 + frame.len());
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&frame);
        Some(Ok(Bytes::from(out)))
    })
}

async fn route_tiktok_audio_in(
    ws: WebSocketUpgrade,
    State(st): State<AppState>,
) -> Response {
    let audio = st.tiktok_audio.clone();
    let tiktok = st.tiktok.clone();
    ws.on_upgrade(move |socket| handle_tiktok_audio_ws(socket, audio, tiktok))
}

async fn handle_tiktok_audio_ws(
    mut socket: WebSocket,
    audio: TikTokAudioStreamer,
    tiktok: TikTokStreamer,
) {
    let sender_id = audio.register_sender();
    let mut cmd_rx = audio.subscribe_cmd();
    loop {
        if !audio.is_active_sender(sender_id) {
            // Superseded by a newer WS connection -> close cleanly so 2 tabs can NEVER interleave PCM!
            let _ = socket.send(WsMessage::Close(None)).await;
            break;
        }
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(WsMessage::Binary(bin))) => {
                        audio.push_ext_pcm(sender_id, bin.to_vec());
                    }
                    Some(Ok(WsMessage::Text(txt))) => {
                        let s = txt.to_string();
                        if let Some(act) = s.strip_prefix("__FALLBACK__:") {
                            // Extension detected DOM did not react (e.g. trusted-only React listener) -> fire trusted Win32 input!
                            let act_owned = act.to_string();
                            let tt = tiktok.clone();
                            tokio::task::spawn_blocking(move || {
                                let _ = tt.send_input(&act_owned, None, None);
                            });
                        } else {
                            audio.set_ext_info(sender_id, s);
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Ok(txt) => {
                        if audio.is_active_sender(sender_id) {
                            if socket.send(WsMessage::Text(txt.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        }
    }
    audio.unregister_sender(sender_id);
}

async fn route_tiktok_audio(State(st): State<AppState>) -> Response {
    let (rx, guard) = st.tiktok_audio.subscribe();
    use tokio_stream::wrappers::BroadcastStream;
    use tokio_stream::StreamExt;
    let stream = BroadcastStream::new(rx).filter_map(move |item| {
        let _keep = &guard;
        match item {
            Ok(bytes) if !bytes.is_empty() => Some(Ok::<Bytes, Infallible>(bytes)),
            _ => None,
        }
    });
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::HeaderName::from_static("x-sample-rate"), "48000".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn route_tiktok_mjpeg(State(st): State<AppState>) -> Response {
    let (rx, guard) = st.tiktok.subscribe();
    use tokio_stream::wrappers::WatchStream;
    use tokio_stream::StreamExt;
    let stream = WatchStream::new(rx).filter_map(move |frame| {
        let _keep = &guard;
        if frame.is_empty() {
            return None;
        }
        let hdr = format!(
            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            frame.len()
        );
        let mut out = Vec::with_capacity(hdr.len() + frame.len() + 2);
        out.extend_from_slice(hdr.as_bytes());
        out.extend_from_slice(&frame);
        out.extend_from_slice(b"\r\n");
        Some(Ok::<Bytes, Infallible>(Bytes::from(out)))
    });
    (
        [
            (header::CONTENT_TYPE, "multipart/x-mixed-replace; boundary=frame".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

// ===== PC QUICK MEDIA / LOCK / SCREENSHOT =====
#[derive(Deserialize)]
struct PcActionReq {
    action: String,
}

async fn route_pc_action(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<PcActionReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let act = body.action.to_lowercase();
    let shot_dir = st.screenshots_dir.clone();
    let msg = tokio::task::spawn_blocking(move || match act.as_str() {
        "media_prev" => {
            win_ctrl::media_prev();
            (true, "Đã chuyển bài trước.".to_string())
        }
        "media_play_pause" => {
            win_ctrl::media_play_pause();
            (true, "Đã phát / tạm dừng media.".to_string())
        }
        "media_next" => {
            win_ctrl::media_next();
            (true, "Đã chuyển bài tiếp theo.".to_string())
        }
        "lock_pc" => {
            win_ctrl::lock_pc();
            (true, "Đã khóa màn hình PC.".to_string())
        }
        "screenshot" => match win_ctrl::capture_pc_screenshot(&shot_dir) {
            Ok(name) => (true, format!("Đã chụp PC: {}", name)),
            Err(e) => (false, format!("Lỗi chụp màn hình: {}", e)),
        },
        _ => (false, "Lệnh không hỗ trợ.".to_string()),
    })
    .await
    .unwrap_or((false, "Lỗi nội bộ.".into()));

    Ok(Json(serde_json::json!({ "ok": msg.0, "message": msg.1 })))
}

// ===== PHONE REMOTE CONTROL ROUTES (RUNS ON SM-G5700 CPU/RAM!) =====
async fn route_phone_frame(State(st): State<AppState>) -> Response {
    let phone = st.phone.clone();
    let res = tokio::task::spawn_blocking(move || phone.capture_frame_png())
        .await
        .ok()
        .flatten();
    match res {
        Some((png, w, h)) => (
            [
                (header::CONTENT_TYPE, "image/png".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
                (header::HeaderName::from_static("x-phone-w"), w.to_string()),
                (header::HeaderName::from_static("x-phone-h"), h.to_string()),
            ],
            png,
        )
            .into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, "Phone offline").into_response(),
    }
}

async fn route_phone_apps(State(st): State<AppState>) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let apps = tokio::task::spawn_blocking(move || phone.list_phone_apps())
        .await
        .unwrap_or_default();
    Json(serde_json::json!({ "apps": apps }))
}

async fn route_phone_tasks(State(st): State<AppState>) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let tasks = tokio::task::spawn_blocking(move || phone.list_bg_tasks())
        .await
        .unwrap_or_default();
    Json(serde_json::json!({ "tasks": tasks }))
}

#[derive(Deserialize)]
struct KillTaskReq {
    package: String,
}

async fn route_phone_kill_task(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<KillTaskReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let (ok, count, message) =
        tokio::task::spawn_blocking(move || phone.kill_bg_task(&body.package))
            .await
            .unwrap_or((false, 0, "Lỗi dọn tác vụ ngầm.".into()));
    Ok(Json(serde_json::json!({
        "ok": ok,
        "count": count,
        "message": message
    })))
}

#[derive(Deserialize)]
struct TapReq {
    nx: f32,
    ny: f32,
}

async fn route_phone_tap(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<TapReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.tap_norm(body.nx, body.ny))
        .await
        .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok })))
}

#[derive(Deserialize)]
struct SwipeReq {
    nx1: f32,
    ny1: f32,
    nx2: f32,
    ny2: f32,
    duration_ms: Option<u32>,
}

async fn route_phone_swipe(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<SwipeReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let dur = body.duration_ms.unwrap_or(240);
    let ok = tokio::task::spawn_blocking(move || {
        phone.swipe_norm(body.nx1, body.ny1, body.nx2, body.ny2, dur)
    })
    .await
    .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok })))
}

#[derive(Deserialize)]
struct KeyReq {
    key: String,
}

async fn route_phone_key(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<KeyReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.send_key(&body.key))
        .await
        .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok })))
}

#[derive(Deserialize)]
struct TextReq {
    text: String,
}

async fn route_phone_text(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<TextReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.send_text(&body.text))
        .await
        .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok })))
}

#[derive(Deserialize)]
struct LaunchReq {
    target: Option<String>,
    url: Option<String>,
}

async fn route_phone_launch(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<LaunchReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let tgt = body.target.unwrap_or_default();
    let url = body.url;
    let (ok, message) =
        tokio::task::spawn_blocking(move || phone.launch_on_phone(&tgt, url.as_deref()))
            .await
            .unwrap_or((false, "Lỗi gọi ADB.".into()));
    Ok(Json(serde_json::json!({ "ok": ok, "message": message })))
}

#[derive(Deserialize)]
struct BrightReq {
    level: u8,
    #[serde(default)]
    persist: bool,
}

async fn route_phone_brightness(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<BrightReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.set_brightness(body.level, body.persist))
        .await
        .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok, "level": body.level.max(2) })))
}

#[derive(Deserialize)]
struct PhoneVolReq {
    volume: u8,
}

async fn route_phone_volume(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<PhoneVolReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.set_volume(body.volume))
        .await
        .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok, "volume": body.volume.min(100) })))
}

async fn route_phone_report(
    State(st): State<AppState>,
    Json(body): Json<PhoneTelemetryReport>,
) -> Json<serde_json::Value> {
    st.phone.apply_report(body);
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct ClipReq {
    text: String,
}

async fn route_clipboard_push(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<ClipReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let ok = tokio::task::spawn_blocking(move || clipboard::write_pc_clipboard(&body.text))
        .await
        .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok })))
}

#[derive(Deserialize)]
struct RotateReq {
    mode: String,
}

async fn route_phone_rotate(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<RotateReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.set_rotation(&body.mode))
        .await
        .unwrap_or(false);
    Ok(Json(serde_json::json!({ "ok": ok })))
}

async fn route_phone_scrcpy(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let phone = st.phone.clone();
    let (ok, message) = tokio::task::spawn_blocking(move || phone.launch_scrcpy())
        .await
        .unwrap_or((false, "Lỗi chạy scrcpy.".into()));
    Ok(Json(serde_json::json!({ "ok": ok, "message": message })))
}

// ===== CONFIG ROUTES =====
#[derive(Deserialize)]
struct ConfigUpdateReq {
    lan_pin: Option<String>,
    kvm_enabled: Option<bool>,
    kvm_edge_slide: Option<bool>,
    kvm_toggle_key: Option<String>,
    auto_sleep_phone: Option<bool>,
}

async fn route_config_get(State(st): State<AppState>) -> Json<serde_json::Value> {
    let cfg = st.config.lock().map(|c| c.clone()).unwrap_or_default();
    Json(serde_json::json!({
        "has_pin": !cfg.lan_pin.is_empty(),
        "kvm_enabled": cfg.kvm_enabled,
        "kvm_edge_slide": cfg.kvm_edge_slide,
        "kvm_toggle_key": cfg.kvm_toggle_key,
        "auto_sleep_phone": tray_session::is_auto_sleep()
    }))
}

async fn route_config_post(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(st): State<AppState>,
    Json(body): Json<ConfigUpdateReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    verify_pin(addr, &headers, &st.config)?;
    let cfg_path = st.data_dir.join("config.json");
    if let Ok(mut cfg) = st.config.lock() {
        if let Some(pin) = body.lan_pin {
            cfg.lan_pin = pin.trim().to_string();
        }
        if let Some(ke) = body.kvm_enabled {
            cfg.kvm_enabled = ke;
            kvm_bridge::set_enabled(ke);
        }
        if let Some(es) = body.kvm_edge_slide {
            cfg.kvm_edge_slide = es;
            kvm_bridge::set_edge_slide(es);
        }
        if let Some(tk) = body.kvm_toggle_key {
            ime_hook::set_kvm_toggle_key(&tk);
            cfg.kvm_toggle_key = ime_hook::get_kvm_toggle_key_str();
        }
        if let Some(aslp) = body.auto_sleep_phone {
            cfg.auto_sleep_phone = aslp;
            tray_session::set_auto_sleep(aslp);
        }
        save_config(&cfg_path, &cfg);
    }
    Ok(Json(serde_json::json!({ "ok": true })))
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

    // Start ultra-light Windows Low-Level Keyboard Hook (F9 toggle + KVM forwarder, zero EVKey UIAutomation!)
    ime_hook::start_keyboard_hook(&initial_cfg.kvm_toggle_key);

    // Start native 3rd-Monitor KVM Server on TCP :8766 (single-key toggle F9, edge-slide off by default)
    kvm_bridge::start(8766, initial_cfg.kvm_enabled, initial_cfg.kvm_edge_slide);

    // Start native in-process Windows Core Audio COM STA thread (<1ms latency)
    let audio = AudioController::spawn();

    // Initialize ADB Phone Bridge & event-driven USB tracker (`host:track-devices`, 0% idle CPU!)
    let mut phone = PhoneBridge::new(port);
    phone.refresh_scrcpy_path();
    phone.start_usb_tracker();

    // Start Windows System Tray Icon + Lock/Unlock/Monitor-Off auto-standby sync
    tray_session::start(port, phone.clone(), initial_cfg.auto_sleep_phone);

    // Start native Windows SMTC Now Playing watcher
    let media_state = sensors::start_media_watcher();

    let (metrics_tx, metrics_rx) = watch::channel("{}".to_string());

    // Dedicated ultra-light Telemetry loop (every 2.0s, ZERO process scan, ZERO subprocesses!)
    let audio_bg = audio.clone();
    let phone_read = phone.clone();
    let media_read = media_state.clone();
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
        let lan_ip = get_lan_ip();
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
            let weekdays = ["Thứ 2", "Thứ 3", "Thứ 4", "Thứ 5", "Thứ 6", "Thứ 7", "Chủ nhật"];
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

    let tiktok = TikTokStreamer::new(data_dir.clone());
    let tiktok_audio = TikTokAudioStreamer::new(tiktok.clone());

    let state = AppState {
        metrics_rx,
        audio,
        phone,
        tiktok,
        tiktok_audio,
        config: Arc::new(Mutex::new(initial_cfg)),
        data_dir,
        screenshots_dir,
    };

    let app = Router::new()
        .route("/", get(route_index))
        .route("/static/styles.css", get(route_css))
        .route("/static/app.js", get(route_js))
        .route("/api/metrics", get(route_metrics))
        .route("/api/stream", get(route_stream))
        .route("/api/audio", get(route_audio_get))
        .route("/api/audio/volume", post(route_audio_vol))
        .route("/api/audio/mute", post(route_audio_mute))
        .route("/api/audio/switch", post(route_audio_switch))
        .route("/api/phone/tiktok_split", post(route_phone_tiktok_split))
        .route("/api/tiktok/start", post(route_tiktok_start))
        .route("/api/tiktok/stop", post(route_tiktok_stop))
        .route("/api/tiktok/status", get(route_tiktok_status))
        .route("/api/tiktok/input", post(route_tiktok_input))
        .route("/api/tiktok/raw", get(route_tiktok_raw))
        .route("/api/tiktok/audio", get(route_tiktok_audio))
        .route("/api/tiktok/audio_in", get(route_tiktok_audio_in))
        .route("/api/tiktok/mjpeg", get(route_tiktok_mjpeg))
        .route("/api/pc/action", post(route_pc_action))
        .route("/api/phone/frame", get(route_phone_frame))
        .route("/api/phone/apps", get(route_phone_apps))
        .route("/api/phone/tasks", get(route_phone_tasks))
        .route("/api/phone/kill_task", post(route_phone_kill_task))
        .route("/api/phone/tap", post(route_phone_tap))
        .route("/api/phone/swipe", post(route_phone_swipe))
        .route("/api/phone/key", post(route_phone_key))
        .route("/api/phone/text", post(route_phone_text))
        .route("/api/phone/launch", post(route_phone_launch))
        .route("/api/phone/brightness", post(route_phone_brightness))
        .route("/api/phone/volume", post(route_phone_volume))
        .route("/api/phone/report", post(route_phone_report))
        .route("/api/phone/rotate", post(route_phone_rotate))
        .route("/api/phone/scrcpy", post(route_phone_scrcpy))
        .route("/api/clipboard", post(route_clipboard_push))
        .route("/api/config", get(route_config_get).post(route_config_post))
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        }
        Err(e) => {
            let _ = std::fs::create_dir_all(&base_dir.join("data"));
            let _ = std::fs::write(base_dir.join("data").join("startup_err.log"), format!("Bind error: {}", e));
        }
    }
}
