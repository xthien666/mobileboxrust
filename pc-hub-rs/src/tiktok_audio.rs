use axum::body::Bytes;
use serde::Serialize;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use tokio::sync::broadcast;

use windows::core::{implement, IUnknown, Interface, GUID, HRESULT, PCWSTR, PROPVARIANT};
use windows::Win32::Media::Audio::{
    eConsole, eRender, ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

use crate::tiktok_stream::TikTokStreamer;

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_BITS: u16 = 16;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

#[derive(Clone, Debug, Serialize, Default)]
pub struct AudioStreamDiag {
    pub mode: String,
    pub target_pid: u32,
    pub viewers: usize,
    pub last_error: String,
}

#[derive(Clone)]
pub struct TikTokAudioStreamer {
    viewers: Arc<AtomicUsize>,
    diag: Arc<Mutex<AudioStreamDiag>>,
    tx: broadcast::Sender<Bytes>,
}

pub struct AudioViewerGuard {
    viewers: Arc<AtomicUsize>,
}

impl Drop for AudioViewerGuard {
    fn drop(&mut self) {
        self.viewers.fetch_sub(1, Ordering::Relaxed);
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct LoopbackActivator {
    done: Arc<(Mutex<Option<HRESULT>>, Condvar)>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for LoopbackActivator_Impl {
    fn ActivateCompleted(
        &self,
        _activateoperation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let (lock, cvar) = &*self.done;
        if let Ok(mut g) = lock.lock() {
            *g = Some(HRESULT(0));
            cvar.notify_all();
        }
        Ok(())
    }
}

fn pcm_48k_stereo_16() -> WAVEFORMATEX {
    let block_align = AUDIO_CHANNELS * (AUDIO_BITS / 8);
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM,
        nChannels: AUDIO_CHANNELS,
        nSamplesPerSec: AUDIO_SAMPLE_RATE,
        nAvgBytesPerSec: AUDIO_SAMPLE_RATE * block_align as u32,
        nBlockAlign: block_align,
        wBitsPerSample: AUDIO_BITS,
        cbSize: 0,
    }
}

unsafe fn activate_process_loopback(pid: u32) -> Result<IAudioClient, String> {
    if pid == 0 {
        return Err("pid=0".into());
    }
    let mut act_params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };

    #[repr(C)]
    struct RawBlobPropVariant {
        vt: u16,
        w1: u16,
        w2: u16,
        w3: u16,
        cb_size: u32,
        _pad: u32,
        p_blob_data: *mut u8,
    }
    let raw_pv = RawBlobPropVariant {
        vt: 65, // VT_BLOB
        w1: 0,
        w2: 0,
        w3: 0,
        cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        _pad: 0,
        p_blob_data: (&mut act_params as *mut AUDIOCLIENT_ACTIVATION_PARAMS) as *mut u8,
    };

    let done = Arc::new((Mutex::new(None::<HRESULT>), Condvar::new()));
    let handler: IActivateAudioInterfaceCompletionHandler = LoopbackActivator {
        done: done.clone(),
    }
    .into();

    let op = ActivateAudioInterfaceAsync(
        PCWSTR(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK.as_ptr()),
        &IAudioClient::IID,
        Some((&raw_pv as *const RawBlobPropVariant) as *const PROPVARIANT),
        &handler,
    )
    .map_err(|e| format!("ActivateAudioInterfaceAsync: {}", e))?;

    let (lock, cvar) = &*done;
    let guard = lock.lock().map_err(|_| "lock poisoned".to_string())?;
    let (res, _) = cvar
        .wait_timeout_while(guard, Duration::from_secs(3), |v| v.is_none())
        .map_err(|_| "condvar err".to_string())?;
    if res.is_none() {
        return Err("timeout waiting ActivateCompleted".into());
    }

    let mut hr = HRESULT(0);
    let mut unk: Option<IUnknown> = None;
    op.GetActivateResult(&mut hr, &mut unk)
        .map_err(|e| format!("GetActivateResult: {}", e))?;
    if hr.is_err() {
        return Err(format!("ActivateResult hr=0x{:08X}", hr.0 as u32));
    }
    let client: IAudioClient = unk
        .ok_or_else(|| "null IUnknown".to_string())?
        .cast()
        .map_err(|e| format!("cast IAudioClient: {}", e))?;
    Ok(client)
}

unsafe fn activate_default_loopback() -> Result<IAudioClient, String> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("MMDeviceEnumerator: {}", e))?;
    let dev = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .map_err(|e| format!("GetDefaultAudioEndpoint: {}", e))?;
    let client: IAudioClient = dev
        .Activate(CLSCTX_ALL, None)
        .map_err(|e| format!("Activate IAudioClient: {}", e))?;
    Ok(client)
}

fn convert_to_48k_s16_stereo(
    raw: &[u8],
    num_frames: usize,
    src_rate: u32,
    src_ch: usize,
    bits: u16,
    is_float: bool,
) -> Vec<u8> {
    if num_frames == 0 || src_ch == 0 {
        return Vec::new();
    }
    let bytes_per_sample = (bits / 8).max(1) as usize;
    let frame_stride = src_ch * bytes_per_sample;
    if raw.len() < num_frames * frame_stride {
        return Vec::new();
    }

    let read_sample_f32 = |frame_idx: usize, ch_idx: usize| -> f32 {
        let ch = ch_idx.min(src_ch - 1);
        let off = frame_idx * frame_stride + ch * bytes_per_sample;
        if is_float && bits == 32 && off + 4 <= raw.len() {
            f32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]])
        } else if !is_float && bits == 16 && off + 2 <= raw.len() {
            i16::from_le_bytes([raw[off], raw[off + 1]]) as f32 / 32768.0
        } else if !is_float && bits == 32 && off + 4 <= raw.len() {
            i32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]) as f32
                / 2147483648.0
        } else {
            0.0
        }
    };

    let dst_frames = if src_rate == AUDIO_SAMPLE_RATE || src_rate == 0 {
        num_frames
    } else {
        ((num_frames as u64 * AUDIO_SAMPLE_RATE as u64) / src_rate as u64).max(1) as usize
    };
    let mut out = Vec::with_capacity(dst_frames * 4);

    if src_rate == AUDIO_SAMPLE_RATE && !is_float && bits == 16 && src_ch == 2 {
        out.extend_from_slice(&raw[..num_frames * 4]);
        return out;
    }

    for i in 0..dst_frames {
        let src_pos = if dst_frames == num_frames {
            i as f32
        } else {
            (i as f32) * (num_frames as f32) / (dst_frames as f32)
        };
        let f0 = (src_pos.floor() as usize).min(num_frames - 1);
        let l = (read_sample_f32(f0, 0).clamp(-1.0, 1.0) * 32767.0) as i16;
        let r = (read_sample_f32(f0, if src_ch >= 2 { 1 } else { 0 }).clamp(-1.0, 1.0) * 32767.0)
            as i16;
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
    out
}

unsafe fn run_capture_session(
    client: &IAudioClient,
    is_process_loopback: bool,
    viewers: &AtomicUsize,
    tiktok: &TikTokStreamer,
    target_pid: u32,
    diag: &Mutex<AudioStreamDiag>,
    tx: &broadcast::Sender<Bytes>,
) -> Result<(), String> {
    let (src_rate, src_ch, bits, is_float) = if is_process_loopback {
        // Per Microsoft ApplicationLoopback sample: pass ONLY AUDCLNT_STREAMFLAGS_LOOPBACK with PCM 48kHz stereo 16-bit!
        let fmt = pcm_48k_stereo_16();
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                400_000,
                0,
                &fmt,
                None,
            )
            .map_err(|e| format!("ProcessLoopback Initialize: {}", e))?;
        (AUDIO_SAMPLE_RATE, 2usize, 16u16, false)
    } else {
        // Standard render loopback MUST use GetMixFormat() and ONLY AUDCLNT_STREAMFLAGS_LOOPBACK (no AUTOCONVERTPCM)!
        let fmt_ptr = client
            .GetMixFormat()
            .map_err(|e| format!("GetMixFormat: {}", e))?;
        let wf = *fmt_ptr;
        let tag = wf.wFormatTag;
        let is_flt = if tag == WAVE_FORMAT_IEEE_FLOAT {
            true
        } else if tag == WAVE_FORMAT_EXTENSIBLE {
            let ext = *(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            false
        };
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            400_000,
            0,
            fmt_ptr,
            None,
        );
        CoTaskMemFree(Some(fmt_ptr as *const c_void));
        init_res.map_err(|e| format!("DefaultLoopback Initialize: {}", e))?;
        (wf.nSamplesPerSec, wf.nChannels as usize, wf.wBitsPerSample, is_flt)
    };

    let capture: IAudioCaptureClient = client
        .GetService()
        .map_err(|e| format!("GetService CaptureClient: {}", e))?;
    client.Start().map_err(|e| format!("Start: {}", e))?;

    if let Ok(mut d) = diag.lock() {
        d.mode = if is_process_loopback {
            format!("process_loopback (PID {}, {}Hz)", target_pid, src_rate)
        } else {
            format!("default_loopback ({}Hz {}ch {}bit)", src_rate, src_ch, bits)
        };
        d.target_pid = target_pid;
        d.last_error.clear();
    }

    let bytes_per_frame = src_ch * (bits / 8).max(1) as usize;
    let silence_20ms = Bytes::from(vec![0u8; 3840]); // 20ms of 48kHz stereo 16-bit PCM

    while viewers.load(Ordering::Relaxed) > 0 && tiktok.is_active() {
        if !is_process_loopback && tiktok.current_pid() != 0 {
            // Brave TikTok window just appeared -> switch over to isolated Per-Process Loopback!
            break;
        }
        let mut had_data = false;
        loop {
            let pkt_len = match capture.GetNextPacketSize() {
                Ok(n) => n,
                Err(_) => {
                    let _ = client.Stop();
                    return Ok(());
                }
            };
            if pkt_len == 0 {
                break;
            }
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut num_frames = 0u32;
            let mut buf_flags = 0u32;
            if capture
                .GetBuffer(&mut data_ptr, &mut num_frames, &mut buf_flags, None, None)
                .is_err()
            {
                let _ = client.Stop();
                return Ok(());
            }
            let byte_len = num_frames as usize * bytes_per_frame;
            if num_frames > 0 && byte_len > 0 {
                had_data = true;
                if (buf_flags & 0x2) != 0 || data_ptr.is_null() {
                    let out_frames = if src_rate == AUDIO_SAMPLE_RATE || src_rate == 0 {
                        num_frames as usize
                    } else {
                        ((num_frames as u64 * AUDIO_SAMPLE_RATE as u64) / src_rate as u64).max(1)
                            as usize
                    };
                    let _ = tx.send(Bytes::from(vec![0u8; out_frames * 4]));
                } else {
                    let slice = std::slice::from_raw_parts(data_ptr, byte_len);
                    let pcm = convert_to_48k_s16_stereo(
                        slice,
                        num_frames as usize,
                        src_rate,
                        src_ch,
                        bits,
                        is_float,
                    );
                    if !pcm.is_empty() {
                        let _ = tx.send(Bytes::from(pcm));
                    }
                }
            }
            let _ = capture.ReleaseBuffer(num_frames);
        }
        if !had_data {
            // Keep USB AudioTrack fed smoothly during pauses/silence so Android AudioTrack never underruns
            let _ = tx.send(silence_20ms.clone());
            thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = client.Stop();
    Ok(())
}

impl TikTokAudioStreamer {
    pub fn new(tiktok: TikTokStreamer) -> Self {
        let (tx, _) = broadcast::channel(64);
        let viewers = Arc::new(AtomicUsize::new(0));
        let diag = Arc::new(Mutex::new(AudioStreamDiag {
            mode: "idle".into(),
            ..Default::default()
        }));
        let v_bg = viewers.clone();
        let d_bg = diag.clone();
        let tx_bg = tx.clone();

        thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            loop {
                if v_bg.load(Ordering::Relaxed) == 0 || !tiktok.is_active() {
                    thread::sleep(Duration::from_millis(200));
                    continue;
                }
                let pid = tiktok.current_pid();
                let mut err_msg = String::new();
                unsafe {
                    let mut ran = false;
                    if pid != 0 {
                        match activate_process_loopback(pid) {
                            Ok(client) => {
                                ran = true;
                                if let Err(e) = run_capture_session(
                                    &client, true, &v_bg, &tiktok, pid, &d_bg, &tx_bg,
                                ) {
                                    err_msg = e;
                                    ran = false;
                                }
                            }
                            Err(e) => {
                                err_msg = e;
                            }
                        }
                    }
                    if !ran {
                        match activate_default_loopback() {
                            Ok(client) => {
                                if let Err(e) = run_capture_session(
                                    &client, false, &v_bg, &tiktok, 0, &d_bg, &tx_bg,
                                ) {
                                    err_msg = format!("{} | {}", err_msg, e);
                                }
                            }
                            Err(e) => {
                                err_msg = format!("{} | {}", err_msg, e);
                            }
                        }
                    }
                }
                if !err_msg.is_empty() {
                    if let Ok(mut d) = d_bg.lock() {
                        d.last_error = err_msg;
                    }
                }
                thread::sleep(Duration::from_millis(300));
            }
            #[allow(unreachable_code)]
            unsafe {
                CoUninitialize();
            }
        });

        Self { viewers, diag, tx }
    }

    pub fn get_diag(&self) -> AudioStreamDiag {
        let mut d = self.diag.lock().map(|v| v.clone()).unwrap_or_default();
        d.viewers = self.viewers.load(Ordering::Relaxed);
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
