use crate::kvm_bridge;
use serde::Serialize;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x08000000;

enum StdinPacket {
    Frame(Vec<u8>),
    Control(String),
    Quit,
}

struct WorkerHandle {
    child: Child,
    tx: SyncSender<StdinPacket>,
    source: String,
}

#[derive(Clone, Debug, Default)]
struct GestureStats {
    fps: f32,
    frames_rx: u64,
    infer_ms: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct GestureV2Status {
    pub enabled: bool,
    pub running: bool,
    pub awake: bool,
    pub source: String,
    pub phone_ws_connected: bool,
    pub invert_vertical: bool,
    pub tab: String,
    pub yt_shorts: bool,
    pub fps: f32,
    pub frames_rx: u64,
    pub infer_ms: f32,
}

#[derive(Clone)]
pub struct GestureV2Bridge {
    base_dir: PathBuf,
    data_dir: PathBuf,
    enabled: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    awake: Arc<AtomicBool>,
    phone_ws_connected: Arc<AtomicBool>,
    ws_gen: Arc<AtomicU64>,
    invert_vertical: Arc<AtomicBool>,
    source: Arc<Mutex<String>>,
    context: Arc<Mutex<(String, bool)>>,
    stats: Arc<Mutex<GestureStats>>,
    worker: Arc<Mutex<Option<WorkerHandle>>>,
}

fn find_python_exe() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        for ver in ["Python312", "Python311", "Python313", "Python310"] {
            let p = PathBuf::from(&local)
                .join("Programs")
                .join("Python")
                .join(ver)
                .join("python.exe");
            if p.exists() {
                return p;
            }
        }
    }
    PathBuf::from("python.exe")
}

fn sanitize_label(s: &str) -> String {
    s.replace(['\r', '\n', '|'], " ").trim().to_string()
}

fn normalize_source(s: &str) -> String {
    match s.trim().to_ascii_lowercase().as_str() {
        "pc_webcam" | "webcam" | "pc" => "pc_webcam".to_string(),
        _ => "phone_cam".to_string(),
    }
}

fn write_framed_packet(w: &mut impl Write, msg_type: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut hdr = [0u8; 5];
    hdr[0..4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    hdr[4] = msg_type;
    w.write_all(&hdr)?;
    if !payload.is_empty() {
        w.write_all(payload)?;
    }
    w.flush()
}

impl GestureV2Bridge {
    pub fn new(
        base_dir: PathBuf,
        data_dir: PathBuf,
        invert_vertical: bool,
        source: String,
    ) -> Self {
        Self {
            base_dir,
            data_dir,
            enabled: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            awake: Arc::new(AtomicBool::new(false)),
            phone_ws_connected: Arc::new(AtomicBool::new(false)),
            ws_gen: Arc::new(AtomicU64::new(0)),
            invert_vertical: Arc::new(AtomicBool::new(invert_vertical)),
            source: Arc::new(Mutex::new(normalize_source(&source))),
            context: Arc::new(Mutex::new(("youtube".to_string(), false))),
            stats: Arc::new(Mutex::new(GestureStats::default())),
            worker: Arc::new(Mutex::new(None)),
        }
    }

    pub fn current_source(&self) -> String {
        self.source
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "phone_cam".to_string())
    }

    pub fn get_status(&self) -> GestureV2Status {
        let (tab, yt_shorts) = self
            .context
            .lock()
            .map(|c| c.clone())
            .unwrap_or_else(|_| ("youtube".to_string(), false));
        let st = self
            .stats
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        GestureV2Status {
            enabled: self.enabled.load(Ordering::Relaxed),
            running: self.running.load(Ordering::Relaxed),
            awake: self.awake.load(Ordering::Relaxed),
            source: self.current_source(),
            phone_ws_connected: self.phone_ws_connected.load(Ordering::Relaxed),
            invert_vertical: self.invert_vertical.load(Ordering::Relaxed),
            tab,
            yt_shorts,
            fps: st.fps,
            frames_rx: st.frames_rx,
            infer_ms: st.infer_ms,
        }
    }

    fn send_control_json(&self, json_str: String) {
        if let Ok(guard) = self.worker.lock() {
            if let Some(ref h) = *guard {
                let _ = h.tx.try_send(StdinPacket::Control(json_str));
            }
        }
    }

    pub fn sync_context(&self, tab: &str, yt_shorts: bool) {
        let clean_tab = match tab {
            "youtube" | "tiktok" | "google" | "media" => tab,
            _ => "youtube",
        };
        if let Ok(mut ctx) = self.context.lock() {
            ctx.0 = clean_tab.to_string();
            ctx.1 = yt_shorts;
        }
        let msg = serde_json::json!({
            "cmd": "context",
            "tab": clean_tab,
            "yt_shorts": yt_shorts,
        })
        .to_string();
        self.send_control_json(msg);
    }

    pub fn set_invert_vertical(&self, invert: bool) {
        self.invert_vertical.store(invert, Ordering::Relaxed);
        let msg = serde_json::json!({
            "cmd": "config",
            "invert_vertical": invert,
        })
        .to_string();
        self.send_control_json(msg);
    }

    pub fn set_wake(&self, awake: bool) {
        let msg = serde_json::json!({
            "cmd": "wake",
            "state": awake,
        })
        .to_string();
        self.send_control_json(msg);
    }

    pub fn request_debug_frame(&self) -> PathBuf {
        let out_path = self.data_dir.join("last_phone_frame.jpg");
        let msg = serde_json::json!({
            "cmd": "dump_frame",
            "path": out_path.to_string_lossy().to_string(),
        })
        .to_string();
        self.send_control_json(msg);
        out_path
    }

    pub fn set_source(&self, src: &str) -> Result<(), String> {
        let norm = normalize_source(src);
        let changed = if let Ok(mut g) = self.source.lock() {
            let diff = *g != norm;
            *g = norm.clone();
            diff
        } else {
            false
        };
        if changed && self.enabled.load(Ordering::Relaxed) {
            self.stop_worker_only();
            if norm == "pc_webcam" {
                return self.ensure_worker_started("pc_webcam");
            } else if self.phone_ws_connected.load(Ordering::Relaxed) {
                return self.ensure_worker_started("phone_cam");
            }
        }
        Ok(())
    }

    /// Arms phone_cam mode with 0% PC CPU until SM-G5700 connects to /api/gesture/ws.
    pub fn arm_phone_cam(&self) {
        self.enabled.store(true, Ordering::Relaxed);
        if self.phone_ws_connected.load(Ordering::Relaxed) {
            let _ = self.ensure_worker_started("phone_cam");
        }
    }

    pub fn start(&self) -> Result<(), String> {
        self.enabled.store(true, Ordering::Relaxed);
        let src = self.current_source();
        if src == "phone_cam" {
            if self.phone_ws_connected.load(Ordering::Relaxed) {
                return self.ensure_worker_started("phone_cam");
            }
            return Ok(());
        }
        self.ensure_worker_started("pc_webcam")
    }

    pub fn on_phone_ws_connected(&self) -> u64 {
        let gen = self.ws_gen.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        self.phone_ws_connected.store(true, Ordering::Relaxed);
        if self.enabled.load(Ordering::Relaxed) && self.current_source() == "phone_cam" {
            let _ = self.ensure_worker_started("phone_cam");
        }
        gen
    }

    pub fn on_phone_ws_disconnected(&self, gen: u64) {
        if self.ws_gen.load(Ordering::SeqCst) != gen {
            return;
        }
        self.phone_ws_connected.store(false, Ordering::Relaxed);
        self.awake.store(false, Ordering::Relaxed);
        if kvm_bridge::is_connected() {
            kvm_bridge::send_cmd("H HIDE\n".to_string());
        }
        // Grace period (15s) before shutting down worker.py -> 0% PC CPU when phone camera stops!
        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            if this.ws_gen.load(Ordering::SeqCst) == gen
                && !this.phone_ws_connected.load(Ordering::Relaxed)
                && this.current_source() == "phone_cam"
            {
                this.stop_worker_only();
            }
        });
    }

    pub fn push_phone_frame(&self, payload: Vec<u8>) {
        if !self.enabled.load(Ordering::Relaxed) || self.current_source() != "phone_cam" {
            return;
        }
        if !self.running.load(Ordering::Relaxed) {
            let _ = self.ensure_worker_started("phone_cam");
        }
        if let Ok(guard) = self.worker.lock() {
            if let Some(ref h) = *guard {
                if h.source == "phone_cam" {
                    // Non-blocking try_send: drops excess frame if MediaPipe is mid-inference -> ZERO lag!
                    let _ = h.tx.try_send(StdinPacket::Frame(payload));
                }
            }
        }
    }

    fn ensure_worker_started(&self, target_source: &str) -> Result<(), String> {
        let mut guard = self
            .worker
            .lock()
            .map_err(|_| "Worker mutex poisoned".to_string())?;
        if let Some(ref h) = *guard {
            if h.source == target_source {
                return Ok(());
            }
        }
        // Clean up any mismatched previous worker
        if let Some(mut old) = guard.take() {
            let _ = old.tx.try_send(StdinPacket::Quit);
            let _ = old.child.kill();
            let _ = old.child.wait();
        }

        let script = self.base_dir.join("gesture_v2").join("worker.py");
        let model = self.data_dir.join("hand_landmarker.task");
        if !script.exists() {
            return Err(format!("Missing {}", script.display()));
        }
        if !model.exists() {
            return Err(format!("Missing {}", model.display()));
        }

        let py = find_python_exe();
        let py_source = if target_source == "pc_webcam" {
            "pc_webcam"
        } else {
            "phone_stdin"
        };

        let mut cmd = Command::new(&py);
        cmd.arg("-u")
            .arg(&script)
            .arg("--model")
            .arg(&model)
            .arg("--source")
            .arg(py_source)
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if self.invert_vertical.load(Ordering::Relaxed) {
            cmd.arg("--invert-vertical");
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn gesture_v2 worker: {}", e))?;

        let mut stdin = child.stdin.take().ok_or("No worker stdin")?;
        let stdout_raw = child.stdout.take().ok_or("No worker stdout")?;

        // Push current Zone-3 tab context immediately on spawn
        let (tab, yt_shorts) = self
            .context
            .lock()
            .map(|c| c.clone())
            .unwrap_or_else(|_| ("youtube".to_string(), false));
        let init_ctx = serde_json::json!({
            "cmd": "context",
            "tab": tab,
            "yt_shorts": yt_shorts,
        })
        .to_string();
        let _ = write_framed_packet(&mut stdin, 1, init_ctx.as_bytes());

        // Dedicated non-blocking stdin writer thread (bounded capacity 3 -> 0 frame backlog!)
        let (tx, rx) = mpsc::sync_channel::<StdinPacket>(3);
        std::thread::spawn(move || {
            while let Ok(pkt) = rx.recv() {
                match pkt {
                    StdinPacket::Frame(bytes) => {
                        if write_framed_packet(&mut stdin, 0, &bytes).is_err() {
                            break;
                        }
                    }
                    StdinPacket::Control(json_str) => {
                        if write_framed_packet(&mut stdin, 1, json_str.as_bytes()).is_err() {
                            break;
                        }
                    }
                    StdinPacket::Quit => {
                        let _ = write_framed_packet(&mut stdin, 1, b"{\"cmd\":\"quit\"}");
                        break;
                    }
                }
            }
        });

        *guard = Some(WorkerHandle {
            child,
            tx,
            source: target_source.to_string(),
        });
        drop(guard);

        let running_flag = self.running.clone();
        let awake_flag = self.awake.clone();
        let stats_ref = self.stats.clone();
        let worker_ref = self.worker.clone();
        running_flag.store(true, Ordering::Relaxed);
        if let Ok(mut st) = stats_ref.lock() {
            *st = GestureStats::default();
        }

        std::thread::spawn(move || {
            let reader = BufReader::new(stdout_raw);
            for line_res in reader.lines() {
                let Ok(line) = line_res else {
                    break;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                    continue;
                };
                let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("");
                if kind == "cursor" {
                    let is_awake = v.get("awake").and_then(|x| x.as_bool()).unwrap_or(false);
                    awake_flag.store(is_awake, Ordering::Relaxed);
                    if kvm_bridge::is_on_phone() || !kvm_bridge::is_connected() {
                        continue;
                    }
                    let show = if v.get("show").and_then(|x| x.as_bool()).unwrap_or(false) {
                        1
                    } else {
                        0
                    };
                    let nx = v.get("nx").and_then(|x| x.as_f64()).unwrap_or(0.5);
                    let ny = v.get("ny").and_then(|x| x.as_f64()).unwrap_or(0.5);
                    let fist = if v.get("fist").and_then(|x| x.as_bool()).unwrap_or(false) {
                        1
                    } else {
                        0
                    };
                    let axis = v
                        .get("axis")
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("-");
                    let awake_i = if is_awake { 1 } else { 0 };
                    let hold_pct = v.get("hold_pct").and_then(|x| x.as_i64()).unwrap_or(0);
                    let edge = v.get("edge").and_then(|x| x.as_i64()).unwrap_or(0);
                    kvm_bridge::send_cmd(format!(
                        "H M {} {:.3} {:.3} {} {} {} {} {}\n",
                        show, nx, ny, fist, axis, awake_i, hold_pct, edge
                    ));
                } else if kind == "cam_fps" {
                    let fps = v.get("fps").and_then(|x| x.as_i64()).unwrap_or(4).clamp(2, 15);
                    if kvm_bridge::is_connected() {
                        kvm_bridge::send_cmd(format!("H CAM {}\n", fps));
                    }
                } else if kind == "stats" {
                    if let Ok(mut st) = stats_ref.lock() {
                        st.fps = v.get("fps").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                        st.frames_rx = v.get("frames_rx").and_then(|x| x.as_u64()).unwrap_or(st.frames_rx);
                        st.infer_ms = v.get("infer_ms").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                    }
                } else if kind == "event" {
                    let ev_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    if ev_type == "wake" {
                        awake_flag.store(true, Ordering::Relaxed);
                    } else if ev_type == "sleep" {
                        awake_flag.store(false, Ordering::Relaxed);
                    }
                    if !kvm_bridge::is_connected() {
                        continue;
                    }
                    let label = sanitize_label(v.get("label").and_then(|x| x.as_str()).unwrap_or(""));
                    let cmd_line = match ev_type {
                        "tab_switch" => {
                            let dir = v.get("dir").and_then(|x| x.as_str()).unwrap_or("next");
                            let op = if dir == "prev" { "tab_prev" } else { "tab_next" };
                            format!("H E {} 0 0|{}\n", op, label)
                        }
                        "web_scroll" => {
                            let dy = v.get("dy").and_then(|x| x.as_i64()).unwrap_or(0);
                            format!("H E scroll {} 0|{}\n", dy, label)
                        }
                        "click_at" => {
                            let nx = v.get("nx").and_then(|x| x.as_f64()).unwrap_or(0.5);
                            let ny = v.get("ny").and_then(|x| x.as_f64()).unwrap_or(0.5);
                            format!("H E click {:.4} {:.4}|{}\n", nx, ny, label)
                        }
                        "tiktok_zoom" => {
                            let sc = v.get("scale").and_then(|x| x.as_f64()).unwrap_or(1.0);
                            let is_final = if v.get("final").and_then(|x| x.as_bool()).unwrap_or(false) {
                                1
                            } else {
                                0
                            };
                            format!("H E zoom {:.3} {}|{}\n", sc, is_final, label)
                        }
                        "tiktok_pan" => {
                            let dnx = v.get("dnx").and_then(|x| x.as_f64()).unwrap_or(0.0);
                            let dny = v.get("dny").and_then(|x| x.as_f64()).unwrap_or(0.0);
                            format!("H E pan {:.4} {:.4}|\n", dnx, dny)
                        }
                        "tiktok_next" | "tiktok_prev" | "shorts_next" | "shorts_prev"
                        | "media_next" | "media_prev" | "play_pause" | "wake" | "sleep" => {
                            format!("H E {} 0 0|{}\n", ev_type, label)
                        }
                        _ => continue,
                    };
                    kvm_bridge::send_cmd(cmd_line);
                }
            }
            running_flag.store(false, Ordering::Relaxed);
            awake_flag.store(false, Ordering::Relaxed);
            if let Ok(mut g) = worker_ref.lock() {
                if let Some(mut dead) = g.take() {
                    let _ = dead.child.kill();
                    let _ = dead.child.wait();
                }
            }
            if kvm_bridge::is_connected() {
                kvm_bridge::send_cmd("H HIDE\n".to_string());
            }
        });

        Ok(())
    }

    fn stop_worker_only(&self) {
        self.running.store(false, Ordering::Relaxed);
        self.awake.store(false, Ordering::Relaxed);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(mut proc) = guard.take() {
                let _ = proc.tx.try_send(StdinPacket::Quit);
                let _ = proc.child.kill();
                let _ = proc.child.wait();
            }
        }
        if kvm_bridge::is_connected() {
            kvm_bridge::send_cmd("H HIDE\n".to_string());
        }
    }

    pub fn stop(&self) {
        self.enabled.store(false, Ordering::Relaxed);
        self.stop_worker_only();
        if kvm_bridge::is_connected() {
            kvm_bridge::send_cmd("H CAM 0\n".to_string());
        }
    }
}
