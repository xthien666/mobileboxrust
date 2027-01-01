use crate::audio::{AudioController, AudioState};
use crate::gesture_v2::GestureV2Bridge;
use crate::phone::{PhoneBridge, PhoneTelemetryReport};
use crate::security::{self, PinRateLimiter};
use crate::tiktok_audio::TikTokAudioStreamer;
use crate::tiktok_stream::{self, TikTokStreamer};
use crate::{clipboard, ime_hook, kvm_bridge, tray_session, win_ctrl};
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_core::Stream;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

const INDEX_HTML: &str = include_str!("../web/index.html");
const STYLES_CSS: &str = include_str!("../web/styles.css");
const APP_JS: &str = include_str!("../web/app.js");
const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HubConfig {
    #[serde(default)]
    pub lan_enabled: bool,
    #[serde(default)]
    pub lan_pin: String,
    #[serde(default = "default_true")]
    pub kvm_enabled: bool,
    #[serde(default)]
    pub kvm_edge_slide: bool,
    #[serde(default = "default_kvm_key")]
    pub kvm_toggle_key: String,
    #[serde(default = "default_true")]
    pub auto_sleep_phone: bool,
    #[serde(default = "default_true")]
    pub gesture_v2_enabled: bool,
    #[serde(default)]
    pub gesture_invert_vertical: bool,
    #[serde(default = "default_gesture_source")]
    pub gesture_source: String,
}

fn default_true() -> bool {
    true
}

fn default_kvm_key() -> String {
    "F9".to_string()
}

fn default_gesture_source() -> String {
    "phone_cam".to_string()
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            lan_enabled: false,
            lan_pin: String::new(),
            kvm_enabled: true,
            kvm_edge_slide: false,
            kvm_toggle_key: "F9".to_string(),
            auto_sleep_phone: true,
            gesture_v2_enabled: true,
            gesture_invert_vertical: false,
            gesture_source: "phone_cam".to_string(),
        }
    }
}

pub fn load_config(path: &PathBuf) -> HubConfig {
    if let Ok(txt) = std::fs::read_to_string(path) {
        if let Ok(cfg) = serde_json::from_str::<HubConfig>(&txt) {
            return cfg;
        }
    }
    HubConfig::default()
}

pub fn save_config(path: &PathBuf, cfg: &HubConfig) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(txt) = serde_json::to_string_pretty(cfg) {
        let _ = std::fs::write(path, txt);
    }
}

#[derive(Clone)]
pub struct AppState {
    pub metrics_rx: watch::Receiver<String>,
    pub audio: AudioController,
    pub phone: PhoneBridge,
    pub tiktok: TikTokStreamer,
    pub tiktok_audio: TikTokAudioStreamer,
    pub gesture_v2: GestureV2Bridge,
    pub config: Arc<Mutex<HubConfig>>,
    pub rate_limiter: PinRateLimiter,
    pub ws_token: String,
    pub port: u16,
    pub lan_ip: String,
    pub data_dir: PathBuf,
    pub screenshots_dir: PathBuf,
}

fn extract_query_param(query: Option<&str>, key: &str) -> Option<String> {
    let q = query?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn attach_security_headers(resp: &mut Response) {
    let h = resp.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
}

/// Centralized authentication + CSRF Origin guard applied uniformly across all `/api/*` endpoints.
async fn api_auth_middleware(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    State(st): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();

    if path == "/api/tiktok/audio_in" {
        if !addr.ip().is_loopback() {
            return StatusCode::FORBIDDEN.into_response();
        }
        let tok = extract_query_param(req.uri().query(), "token");
        if !security::verify_ws_token(tok.as_deref(), &st.ws_token) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        return next.run(req).await;
    }

    let allow_query_pin = matches!(
        path.as_str(),
        "/api/stream"
            | "/api/tiktok/raw"
            | "/api/tiktok/audio"
            | "/api/tiktok/mjpeg"
            | "/api/phone/frame"
            | "/api/gesture/ws"
    );
    let query_pin = if allow_query_pin {
        extract_query_param(req.uri().query(), "pin")
    } else {
        None
    };

    let (lan_enabled, lan_pin) = st
        .config
        .lock()
        .map(|c| (c.lan_enabled, c.lan_pin.clone()))
        .unwrap_or((false, String::new()));

    if let Err(code) = security::verify_api_access(
        addr,
        req.headers(),
        query_pin.as_deref(),
        lan_enabled,
        &lan_pin,
        st.port,
        &st.lan_ip,
        &st.rate_limiter,
    ) {
        return code.into_response();
    }

    let mut resp = next.run(req).await;
    attach_security_headers(&mut resp);
    resp
}

pub fn build_router(state: AppState) -> Router {
    let api_routes = Router::new()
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
        .route("/api/gesture/status", get(route_gesture_status))
        .route("/api/gesture/toggle", post(route_gesture_toggle))
        .route("/api/gesture/context", post(route_gesture_context))
        .route("/api/gesture/config", post(route_gesture_config))
        .route("/api/gesture/ws", get(route_gesture_ws))
        .route("/api/gesture/debug_frame", post(route_gesture_debug_frame))
        .route("/api/config", get(route_config_get).post(route_config_post))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            api_auth_middleware,
        ));

    Router::new()
        .route("/", get(route_index))
        .route("/static/styles.css", get(route_css))
        .route("/static/app.js", get(route_js))
        .merge(api_routes)
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .with_state(state)
}

// ===== STATIC ROUTES =====
async fn route_index() -> impl IntoResponse {
    let mut resp = Html(INDEX_HTML).into_response();
    attach_security_headers(&mut resp);
    resp
}

async fn route_css() -> impl IntoResponse {
    let mut resp = ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLES_CSS).into_response();
    attach_security_headers(&mut resp);
    resp
}

async fn route_js() -> impl IntoResponse {
    let mut resp = (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
        .into_response();
    attach_security_headers(&mut resp);
    resp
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
    State(st): State<AppState>,
    Json(body): Json<VolReq>,
) -> Json<AudioState> {
    let aud = st.audio.clone();
    let res = tokio::task::spawn_blocking(move || aud.set_volume(body.volume))
        .await
        .unwrap_or_default();
    Json(res)
}

async fn route_audio_mute(State(st): State<AppState>) -> Json<AudioState> {
    let aud = st.audio.clone();
    let res = tokio::task::spawn_blocking(move || aud.toggle_mute())
        .await
        .unwrap_or_default();
    Json(res)
}

async fn route_audio_switch(
    State(st): State<AppState>,
    Json(body): Json<SwitchReq>,
) -> Json<AudioState> {
    let aud = st.audio.clone();
    let id = body.device_id;
    let res = tokio::task::spawn_blocking(move || aud.switch_device(id))
        .await
        .unwrap_or_default();
    Json(res)
}

// ===== TIKTOK PC STREAM TOGGLE IN ZONE 3 =====
async fn route_phone_tiktok_split(State(st): State<AppState>) -> Json<serde_json::Value> {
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
    Json(serde_json::json!({
        "ok": ok,
        "active": active,
        "message": message
    }))
}

// ===== TIKTOK PC -> PHONE 460x640 ULTRA-LIGHT STREAM ROUTES =====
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
    enabled: Option<bool>,
}

async fn route_tiktok_input(
    State(st): State<AppState>,
    Json(body): Json<TikTokInputReq>,
) -> Json<serde_json::Value> {
    let act = body.action.as_str();
    if !matches!(act, "next" | "prev" | "play_pause" | "like" | "mute" | "tap" | "clean_ui") {
        return Json(serde_json::json!({ "ok": false, "message": "Unsupported TikTok action" }));
    }
    if act == "next" || act == "prev" {
        st.tiktok_audio.flush_for_ms(140);
    }
    let cmd_json = serde_json::json!({
        "action": act,
        "nx": body.nx,
        "ny": body.ny,
        "enabled": body.enabled,
    })
    .to_string();
    if st.tiktok_audio.send_cmd(cmd_json) {
        return Json(serde_json::json!({ "ok": true, "via": "ws" }));
    }
    if act == "clean_ui" {
        return Json(serde_json::json!({ "ok": false, "via": "no_ext" }));
    }
    let tt = st.tiktok.clone();
    let act_owned = body.action;
    let ok = tokio::task::spawn_blocking(move || tt.send_input(&act_owned, body.nx, body.ny))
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
                            if matches!(act, "next" | "prev" | "play_pause" | "like" | "mute") {
                                let act_owned = act.to_string();
                                let tt = tiktok.clone();
                                tokio::task::spawn_blocking(move || {
                                    let _ = tt.send_input(&act_owned, None, None);
                                });
                            }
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
            (
                header::HeaderName::from_static("x-sample-rate"),
                "48000".to_string(),
            ),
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
            (
                header::CONTENT_TYPE,
                "multipart/x-mixed-replace; boundary=frame".to_string(),
            ),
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
    State(st): State<AppState>,
    Json(body): Json<PcActionReq>,
) -> Json<serde_json::Value> {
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

    Json(serde_json::json!({ "ok": msg.0, "message": msg.1 }))
}

// ===== PHONE REMOTE CONTROL ROUTES =====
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
    State(st): State<AppState>,
    Json(body): Json<KillTaskReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let (ok, count, message) =
        tokio::task::spawn_blocking(move || phone.kill_bg_task(&body.package))
            .await
            .unwrap_or((false, 0, "Lỗi dọn tác vụ ngầm.".into()));
    Json(serde_json::json!({
        "ok": ok,
        "count": count,
        "message": message
    }))
}

#[derive(Deserialize)]
struct TapReq {
    nx: f32,
    ny: f32,
}

async fn route_phone_tap(
    State(st): State<AppState>,
    Json(body): Json<TapReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.tap_norm(body.nx, body.ny))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok }))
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
    State(st): State<AppState>,
    Json(body): Json<SwipeReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let dur = body.duration_ms.unwrap_or(240);
    let ok = tokio::task::spawn_blocking(move || {
        phone.swipe_norm(body.nx1, body.ny1, body.nx2, body.ny2, dur)
    })
    .await
    .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok }))
}

#[derive(Deserialize)]
struct KeyReq {
    key: String,
}

async fn route_phone_key(
    State(st): State<AppState>,
    Json(body): Json<KeyReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.send_key(&body.key))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok }))
}

#[derive(Deserialize)]
struct TextReq {
    text: String,
}

async fn route_phone_text(
    State(st): State<AppState>,
    Json(body): Json<TextReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.send_text(&body.text))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok }))
}

#[derive(Deserialize)]
struct LaunchReq {
    target: Option<String>,
    url: Option<String>,
}

async fn route_phone_launch(
    State(st): State<AppState>,
    Json(body): Json<LaunchReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let tgt = body.target.unwrap_or_default();
    let url = body.url;
    let (ok, message) =
        tokio::task::spawn_blocking(move || phone.launch_on_phone(&tgt, url.as_deref()))
            .await
            .unwrap_or((false, "Lỗi gọi ADB.".into()));
    Json(serde_json::json!({ "ok": ok, "message": message }))
}

#[derive(Deserialize)]
struct BrightReq {
    level: u8,
    #[serde(default)]
    persist: bool,
}

async fn route_phone_brightness(
    State(st): State<AppState>,
    Json(body): Json<BrightReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.set_brightness(body.level, body.persist))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok, "level": body.level.max(2) }))
}

#[derive(Deserialize)]
struct PhoneVolReq {
    volume: u8,
}

async fn route_phone_volume(
    State(st): State<AppState>,
    Json(body): Json<PhoneVolReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.set_volume(body.volume))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok, "volume": body.volume.min(100) }))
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

async fn route_clipboard_push(Json(body): Json<ClipReq>) -> Json<serde_json::Value> {
    let ok = tokio::task::spawn_blocking(move || clipboard::write_pc_clipboard(&body.text))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok }))
}

#[derive(Deserialize)]
struct RotateReq {
    mode: String,
}

async fn route_phone_rotate(
    State(st): State<AppState>,
    Json(body): Json<RotateReq>,
) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let ok = tokio::task::spawn_blocking(move || phone.set_rotation(&body.mode))
        .await
        .unwrap_or(false);
    Json(serde_json::json!({ "ok": ok }))
}

async fn route_phone_scrcpy(State(st): State<AppState>) -> Json<serde_json::Value> {
    let phone = st.phone.clone();
    let (ok, message) = tokio::task::spawn_blocking(move || phone.launch_scrcpy())
        .await
        .unwrap_or((false, "Lỗi chạy scrcpy.".into()));
    Json(serde_json::json!({ "ok": ok, "message": message }))
}

// ===== CONFIG ROUTES =====
#[derive(Deserialize)]
struct ConfigUpdateReq {
    lan_enabled: Option<bool>,
    lan_pin: Option<String>,
    kvm_enabled: Option<bool>,
    kvm_edge_slide: Option<bool>,
    kvm_toggle_key: Option<String>,
    auto_sleep_phone: Option<bool>,
}

async fn route_config_get(State(st): State<AppState>) -> Json<serde_json::Value> {
    let cfg = st.config.lock().map(|c| c.clone()).unwrap_or_default();
    Json(serde_json::json!({
        "lan_enabled": cfg.lan_enabled,
        "has_pin": !cfg.lan_pin.is_empty(),
        "kvm_enabled": cfg.kvm_enabled,
        "kvm_edge_slide": cfg.kvm_edge_slide,
        "kvm_toggle_key": cfg.kvm_toggle_key,
        "auto_sleep_phone": tray_session::is_auto_sleep()
    }))
}

async fn route_config_post(
    State(st): State<AppState>,
    Json(body): Json<ConfigUpdateReq>,
) -> Json<serde_json::Value> {
    let cfg_path = st.data_dir.join("config.json");
    let mut restart_needed = false;
    if let Ok(mut cfg) = st.config.lock() {
        let next_pin = match body.lan_pin {
            Some(ref p) => p.trim().to_string(),
            None => cfg.lan_pin.clone(),
        };
        let next_lan = body.lan_enabled.unwrap_or(cfg.lan_enabled);
        if next_lan && next_pin.len() < 4 {
            return Json(serde_json::json!({
                "ok": false,
                "message": "Cần đặt mã PIN (>= 4 ký tự) trước khi bật truy cập Wi-Fi LAN!"
            }));
        }
        if next_lan != cfg.lan_enabled {
            restart_needed = true;
        }
        cfg.lan_enabled = next_lan;
        cfg.lan_pin = next_pin;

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
    let msg = if restart_needed {
        "Đã lưu cài đặt! Khởi động lại PC Hub để áp dụng chế độ LAN."
    } else {
        "Đã lưu cài đặt!"
    };
    Json(serde_json::json!({ "ok": true, "message": msg }))
}

// ===== ZONE-3 PHONE-CAM / PC-WEBCAM HAND GESTURE v2.7 ENDPOINTS =====
async fn route_gesture_status(State(st): State<AppState>) -> Json<serde_json::Value> {
    let s = st.gesture_v2.get_status();
    Json(serde_json::json!({
        "ok": true,
        "enabled": s.enabled,
        "running": s.running,
        "awake": s.awake,
        "source": s.source,
        "phone_ws_connected": s.phone_ws_connected,
        "invert_vertical": s.invert_vertical,
        "tab": s.tab,
        "yt_shorts": s.yt_shorts,
        "fps": s.fps,
        "frames_rx": s.frames_rx,
        "infer_ms": s.infer_ms,
    }))
}

#[derive(Deserialize)]
struct GestureToggleReq {
    enabled: bool,
}

async fn route_gesture_toggle(
    State(st): State<AppState>,
    Json(body): Json<GestureToggleReq>,
) -> Json<serde_json::Value> {
    let cfg_path = st.data_dir.join("config.json");
    if let Ok(mut cfg) = st.config.lock() {
        cfg.gesture_v2_enabled = body.enabled;
        save_config(&cfg_path, &cfg);
    }
    let g = st.gesture_v2.clone();
    let en = body.enabled;
    let res = tokio::task::spawn_blocking(move || {
        if en {
            g.start()
        } else {
            g.stop();
            Ok(())
        }
    })
    .await
    .unwrap_or_else(|_| Err("Worker task error".to_string()));
    match res {
        Ok(()) => Json(serde_json::json!({ "ok": true, "enabled": en })),
        Err(e) => Json(serde_json::json!({ "ok": false, "enabled": false, "error": e })),
    }
}

#[derive(Deserialize)]
struct GestureContextReq {
    tab: String,
    #[serde(default)]
    yt_shorts: bool,
}

async fn route_gesture_context(
    State(st): State<AppState>,
    Json(body): Json<GestureContextReq>,
) -> Json<serde_json::Value> {
    st.gesture_v2.sync_context(&body.tab, body.yt_shorts);
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct GestureConfigReq {
    invert_vertical: Option<bool>,
    source: Option<String>,
    wake: Option<bool>,
}

async fn route_gesture_config(
    State(st): State<AppState>,
    Json(body): Json<GestureConfigReq>,
) -> Json<serde_json::Value> {
    let cfg_path = st.data_dir.join("config.json");
    if let Some(inv) = body.invert_vertical {
        st.gesture_v2.set_invert_vertical(inv);
        if let Ok(mut cfg) = st.config.lock() {
            cfg.gesture_invert_vertical = inv;
            save_config(&cfg_path, &cfg);
        }
    }
    if let Some(ref src) = body.source {
        let g = st.gesture_v2.clone();
        let src_owned = src.clone();
        let _ = tokio::task::spawn_blocking(move || g.set_source(&src_owned)).await;
        let clean = st.gesture_v2.current_source();
        if let Ok(mut cfg) = st.config.lock() {
            cfg.gesture_source = clean;
            save_config(&cfg_path, &cfg);
        }
    }
    if let Some(w) = body.wake {
        st.gesture_v2.set_wake(w);
    }
    Json(serde_json::json!({ "ok": true, "status": st.gesture_v2.get_status() }))
}

async fn route_gesture_ws(
    ws: WebSocketUpgrade,
    State(st): State<AppState>,
) -> Response {
    let g = st.gesture_v2.clone();
    ws.on_upgrade(move |socket| handle_gesture_phone_ws(socket, g))
}

async fn handle_gesture_phone_ws(mut socket: WebSocket, gesture: GestureV2Bridge) {
    let gen = gesture.on_phone_ws_connected();
    while let Some(incoming) = socket.recv().await {
        match incoming {
            Ok(WsMessage::Binary(bin)) => {
                if bin.len() > 4 && bin.len() <= 200 * 1024 {
                    gesture.push_phone_frame(bin.to_vec());
                }
            }
            Ok(WsMessage::Ping(p)) => {
                let _ = socket.send(WsMessage::Pong(p)).await;
            }
            Ok(WsMessage::Close(_)) | Err(_) => break,
            _ => {}
        }
    }
    gesture.on_phone_ws_disconnected(gen);
}

async fn route_gesture_debug_frame(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    State(st): State<AppState>,
) -> Response {
    if !addr.ip().is_loopback() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let path = st.gesture_v2.request_debug_frame();
    Json(serde_json::json!({
        "ok": true,
        "path": path.to_string_lossy().to_string()
    }))
    .into_response()
}
