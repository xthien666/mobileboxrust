use axum::body::Bytes;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use tokio::sync::broadcast;

use windows::core::{implement, IUnknown, Interface, HRESULT, PCWSTR, PROPVARIANT};
use windows::Win32::Media::Audio::{
    eConsole, eRender, ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};

use crate::tiktok_stream::TikTokStreamer;

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_BITS: u16 = 16;

#[derive(Clone)]
pub struct TikTokAudioStreamer {
    viewers: Arc<AtomicUsize>,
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
        wFormatTag: 1, // WAVE_FORMAT_PCM
        nChannels: AUDIO_CHANNELS,
        nSamplesPerSec: AUDIO_SAMPLE_RATE,
        nAvgBytesPerSec: AUDIO_SAMPLE_RATE * block_align as u32,
        nBlockAlign: block_align,
        wBitsPerSample: AUDIO_BITS,
        cbSize: 0,
    }
}

unsafe fn activate_process_loopback(pid: u32) -> Option<IAudioClient> {
    if pid == 0 {
        return None;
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
    .ok()?;

    let (lock, cvar) = &*done;
    let guard = lock.lock().ok()?;
    let (res, _) = cvar
        .wait_timeout_while(guard, Duration::from_secs(3), |v| v.is_none())
        .ok()?;
    if res.is_none() {
        return None;
    }

    let mut hr = HRESULT(0);
    let mut unk: Option<IUnknown> = None;
    if op.GetActivateResult(&mut hr, &mut unk).is_err() || hr.is_err() {
        return None;
    }
    let client: IAudioClient = unk?.cast().ok()?;
    Some(client)
}

unsafe fn activate_default_loopback() -> Option<IAudioClient> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
    let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
    let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).ok()?;
    Some(client)
}

unsafe fn run_capture_session(
    client: &IAudioClient,
    viewers: &AtomicUsize,
    tiktok: &TikTokStreamer,
    target_pid: u32,
    tx: &broadcast::Sender<Bytes>,
) {
    let fmt = pcm_48k_stereo_16();
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // 40ms buffer (400_000 in 100ns units) -> low latency, zero underruns
    if client
        .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 400_000, 0, &fmt, None)
        .is_err()
    {
        return;
    }
    let Ok(capture): Result<IAudioCaptureClient, _> = client.GetService() else {
        return;
    };
    if client.Start().is_err() {
        return;
    }

    let bytes_per_frame = fmt.nBlockAlign as usize;
    while viewers.load(Ordering::Relaxed) > 0 && tiktok.is_active() {
        // If we started before Brave PID existed and now PID appeared, restart session onto Process Loopback!
        if target_pid == 0 && tiktok.current_pid() != 0 {
            break;
        }
        let mut had_data = false;
        loop {
            let Ok(pkt_len) = capture.GetNextPacketSize() else {
                let _ = client.Stop();
                return;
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
                return;
            }
            let byte_len = num_frames as usize * bytes_per_frame;
            if byte_len > 0 {
                had_data = true;
                // AUDCLNT_BUFFERFLAGS_SILENT = 0x2
                if (buf_flags & 0x2) != 0 || data_ptr.is_null() {
                    let _ = tx.send(Bytes::from(vec![0u8; byte_len]));
                } else {
                    let slice = std::slice::from_raw_parts(data_ptr, byte_len);
                    let _ = tx.send(Bytes::copy_from_slice(slice));
                }
            }
            let _ = capture.ReleaseBuffer(num_frames);
        }
        if !had_data {
            thread::sleep(Duration::from_millis(8));
        }
    }
    let _ = client.Stop();
}

impl TikTokAudioStreamer {
    pub fn new(tiktok: TikTokStreamer) -> Self {
        let (tx, _) = broadcast::channel(64);
        let viewers = Arc::new(AtomicUsize::new(0));
        let v_bg = viewers.clone();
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
                unsafe {
                    // Prefer Windows 11 Per-Process Tree Loopback (captures ONLY Brave TikTok audio, zero PC game leakage!)
                    if let Some(client) = activate_process_loopback(pid) {
                        run_capture_session(&client, &v_bg, &tiktok, pid, &tx_bg);
                    } else if let Some(client) = activate_default_loopback() {
                        run_capture_session(&client, &v_bg, &tiktok, 0, &tx_bg);
                    }
                }
                thread::sleep(Duration::from_millis(300));
            }
            #[allow(unreachable_code)]
            unsafe {
                CoUninitialize();
            }
        });

        Self { viewers, tx }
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
