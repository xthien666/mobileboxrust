use axum::body::Bytes;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

use crate::tiktok_stream::TikTokStreamer;

#[derive(Clone, Debug, Serialize, Default)]
pub struct AudioStreamDiag {
    pub mode: String,
    pub ext_connected: bool,
    pub viewers: usize,
    pub frames_in: u64,
    pub peak_amp: u16,
    pub info: String,
}

#[derive(Clone)]
pub struct TikTokAudioStreamer {
    viewers: Arc<AtomicUsize>,
    ext_conns: Arc<AtomicUsize>,
    next_sender_id: Arc<AtomicU64>,
    active_sender_id: Arc<AtomicU64>,
    frames_in: Arc<AtomicU64>,
    last_peak: Arc<AtomicUsize>,
    last_rx_ms: Arc<AtomicU64>,
    suppress_until_ms: Arc<AtomicU64>,
    diag: Arc<Mutex<AudioStreamDiag>>,
    tx: broadcast::Sender<Bytes>,
    cmd_tx: broadcast::Sender<String>,
}

pub struct AudioViewerGuard {
    viewers: Arc<AtomicUsize>,
}

impl Drop for AudioViewerGuard {
    fn drop(&mut self) {
        self.viewers.fetch_sub(1, Ordering::Relaxed);
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

const MAX_PCM_FRAME_BYTES: usize = 64 * 1024;
const MAX_EXT_INFO_LEN: usize = 512;

impl TikTokAudioStreamer {
    pub fn new(_tiktok: TikTokStreamer) -> Self {
        // 16-slot broadcast buffer (~340ms at 21.3ms AudioWorklet chunks): absorbs OS jitter with zero drops!
        let (tx, _) = broadcast::channel(16);
        let (cmd_tx, _) = broadcast::channel(16);
        Self {
            viewers: Arc::new(AtomicUsize::new(0)),
            ext_conns: Arc::new(AtomicUsize::new(0)),
            next_sender_id: Arc::new(AtomicU64::new(1)),
            active_sender_id: Arc::new(AtomicU64::new(0)),
            frames_in: Arc::new(AtomicU64::new(0)),
            last_peak: Arc::new(AtomicUsize::new(0)),
            last_rx_ms: Arc::new(AtomicU64::new(0)),
            suppress_until_ms: Arc::new(AtomicU64::new(0)),
            diag: Arc::new(Mutex::new(AudioStreamDiag {
                mode: "isolated_browser_bridge (PC silent, single-tab 48kHz)".into(),
                ..Default::default()
            })),
            tx,
            cmd_tx,
        }
    }

    /// Registers a new browser extension WS as the SOLE active audio sender (prevents 2-tab audio interleaving/crackle!).
    pub fn register_sender(&self) -> u64 {
        let id = self.next_sender_id.fetch_add(1, Ordering::SeqCst);
        self.active_sender_id.store(id, Ordering::SeqCst);
        let cnt = self.ext_conns.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut d) = self.diag.lock() {
            d.ext_connected = cnt > 0;
        }
        id
    }

    pub fn unregister_sender(&self, id: u64) {
        let _ = self.active_sender_id.compare_exchange(id, 0, Ordering::SeqCst, Ordering::Relaxed);
        let cnt = self
            .ext_conns
            .try_update(Ordering::SeqCst, Ordering::Relaxed, |v| Some(v.saturating_sub(1)))
            .map(|old| old.saturating_sub(1))
            .unwrap_or(0);
        if let Ok(mut d) = self.diag.lock() {
            d.ext_connected = cnt > 0;
        }
    }

    pub fn is_active_sender(&self, id: u64) -> bool {
        self.active_sender_id.load(Ordering::Relaxed) == id
    }

    pub fn is_ext_connected(&self) -> bool {
        self.ext_conns.load(Ordering::Relaxed) > 0 && self.active_sender_id.load(Ordering::Relaxed) != 0
    }

    pub fn send_cmd(&self, json_cmd: String) -> bool {
        if !self.is_ext_connected() {
            return false;
        }
        self.cmd_tx.send(json_cmd).is_ok()
    }

    pub fn subscribe_cmd(&self) -> broadcast::Receiver<String> {
        self.cmd_tx.subscribe()
    }

    /// Briefly drops trailing in-flight PCM from the previous video right when user scrolls Next/Prev.
    pub fn flush_for_ms(&self, ms: u64) {
        self.suppress_until_ms
            .store(now_ms().saturating_add(ms), Ordering::Relaxed);
    }

    pub fn set_ext_info(&self, sender_id: u64, info: String) {
        if !self.is_active_sender(sender_id) {
            return;
        }
        let clean: String = info
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_EXT_INFO_LEN)
            .collect();
        if let Ok(mut d) = self.diag.lock() {
            d.info = clean;
        }
    }

    /// Receives isolated 48kHz 16-bit Stereo PCM ONLY from the active single-tab sender!
    pub fn push_ext_pcm(&self, sender_id: u64, data: Vec<u8>) {
        if !self.is_active_sender(sender_id) || data.len() > MAX_PCM_FRAME_BYTES {
            return;
        }
        // Guarantee strict 4-byte Stereo 16-bit PCM frame alignment!
        let aligned_len = data.len() & !3;
        if aligned_len < 4 {
            return;
        }
        let now = now_ms();
        if now < self.suppress_until_ms.load(Ordering::Relaxed) {
            return;
        }
        let slice = &data[..aligned_len];
        let mut peak = 0u16;
        for chunk in slice.chunks_exact(2).step_by(8) {
            let s = i16::from_le_bytes([chunk[0], chunk[1]]).unsigned_abs();
            if s > peak {
                peak = s;
            }
        }
        self.last_peak.store(peak as usize, Ordering::Relaxed);
        self.frames_in.fetch_add(1, Ordering::Relaxed);
        self.last_rx_ms.store(now, Ordering::Relaxed);
        if self.viewers.load(Ordering::Relaxed) > 0 {
            let _ = self.tx.send(Bytes::copy_from_slice(slice));
        }
    }

    pub fn get_diag(&self) -> AudioStreamDiag {
        let mut d = self.diag.lock().map(|v| v.clone()).unwrap_or_default();
        d.viewers = self.viewers.load(Ordering::Relaxed);
        d.ext_connected = self.is_ext_connected();
        d.frames_in = self.frames_in.load(Ordering::Relaxed);
        d.peak_amp = self.last_peak.load(Ordering::Relaxed) as u16;
        d
    }

    pub fn subscribe(&self) -> (broadcast::Receiver<Bytes>, AudioViewerGuard) {
        self.viewers.fetch_add(1, Ordering::Relaxed);
        (
            self.tx.subscribe(),
            AudioViewerGuard {
                viewers: self.viewers.clone(),
            },
        )
    }
}
