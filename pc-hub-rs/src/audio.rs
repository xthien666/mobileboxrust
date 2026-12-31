use serde::Serialize;
use std::ffi::c_void;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use windows::core::{GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED, STGM_READ,
};

#[derive(Clone, Debug, Serialize, Default)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct AudioState {
    pub volume: u8,
    pub muted: bool,
    pub default_id: String,
    pub devices: Vec<AudioDevice>,
}

enum AudioCmd {
    GetStatus(mpsc::Sender<AudioState>),
    SetVolume(u8, mpsc::Sender<AudioState>),
    ToggleMute(mpsc::Sender<AudioState>),
    SwitchDevice(String, mpsc::Sender<AudioState>),
}

#[derive(Clone)]
pub struct AudioController {
    tx: mpsc::Sender<AudioCmd>,
}

// Undocumented Windows Core Audio IPolicyConfig COM interface for switching default output device
const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

#[repr(C)]
struct IPolicyConfigVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_mix_format: *const c_void,
    get_device_format: *const c_void,
    reset_device_format: *const c_void,
    set_device_format: *const c_void,
    get_processing_period: *const c_void,
    set_processing_period: *const c_void,
    get_share_mode: *const c_void,
    set_share_mode: *const c_void,
    get_property_value: *const c_void,
    set_property_value: *const c_void,
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> HRESULT,
    set_endpoint_visibility: *const c_void,
}

#[repr(C)]
struct IPolicyConfigRaw {
    vtbl: *const IPolicyConfigVtbl,
}

unsafe fn set_default_audio_endpoint(device_id: &str) -> bool {
    let mut raw: *mut c_void = std::ptr::null_mut();
    let hr = windows::Win32::System::Com::CoCreateInstance::<_, windows::core::IUnknown>(
        &CLSID_POLICY_CONFIG,
        None,
        CLSCTX_ALL,
    );
    let unk = match hr {
        Ok(u) => u,
        Err(_) => return false,
    };
    let qhr = (windows::core::Interface::vtable(&unk).QueryInterface)(
        windows::core::Interface::as_raw(&unk),
        &IID_IPOLICY_CONFIG,
        &mut raw,
    );
    if qhr.is_err() || raw.is_null() {
        return false;
    }

    let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
    let pcw = PCWSTR(wide.as_ptr());
    let cfg = raw as *mut IPolicyConfigRaw;
    let vtbl = &*(*cfg).vtbl;
    let r1 = (vtbl.set_default_endpoint)(raw, pcw, eConsole.0 as u32);
    let r2 = (vtbl.set_default_endpoint)(raw, pcw, eMultimedia.0 as u32);
    let r3 = (vtbl.set_default_endpoint)(raw, pcw, eCommunications.0 as u32);
    let _ = (vtbl.release)(raw);
    r1.is_ok() && r2.is_ok() && r3.is_ok()
}

unsafe fn pwstr_to_string_and_free(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const c_void));
    s
}

unsafe fn get_friendly_name(dev: &IMMDevice) -> String {
    let store = match dev.OpenPropertyStore(STGM_READ) {
        Ok(s) => s,
        Err(_) => return "Audio Device".to_string(),
    };
    let mut pv = match store.GetValue(&PKEY_Device_FriendlyName) {
        Ok(v) => v,
        Err(_) => return "Audio Device".to_string(),
    };
    let name = pv.to_string();
    let _ = PropVariantClear(&mut pv);
    if name.trim().is_empty() {
        "Audio Device".to_string()
    } else {
        name
    }
}

unsafe fn get_default_endpoint_volume(en: &IMMDeviceEnumerator) -> Option<IAudioEndpointVolume> {
    let dev = en.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
    dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
}

unsafe fn read_audio_state(en: &IMMDeviceEnumerator) -> AudioState {
    let mut st = AudioState::default();
    if let Ok(def_dev) = en.GetDefaultAudioEndpoint(eRender, eMultimedia) {
        if let Ok(id_pw) = def_dev.GetId() {
            st.default_id = pwstr_to_string_and_free(id_pw);
        }
        if let Ok(vol) = def_dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
            if let Ok(scalar) = vol.GetMasterVolumeLevelScalar() {
                st.volume = (scalar * 100.0).round().clamp(0.0, 100.0) as u8;
            }
            if let Ok(m) = vol.GetMute() {
                st.muted = m.as_bool();
            }
        }
    }

    if let Ok(col) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
        if let Ok(count) = col.GetCount() {
            for i in 0..count {
                if let Ok(dev) = col.Item(i) {
                    let id = dev
                        .GetId()
                        .map(|p| pwstr_to_string_and_free(p))
                        .unwrap_or_default();
                    let name = get_friendly_name(&dev);
                    let active = id.eq_ignore_ascii_case(&st.default_id);
                    st.devices.push(AudioDevice { id, name, active });
                }
            }
        }
    }
    st
}

impl AudioController {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        thread::spawn(move || unsafe {
            let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            {
                // Drop `en` strictly BEFORE CoUninitialize() so COM Release runs on an initialized apartment!
                let en: Option<IMMDeviceEnumerator> = if com_ok {
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
                } else {
                    None
                };

                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        AudioCmd::GetStatus(reply) => {
                            let st = en.as_ref().map(|e| read_audio_state(e)).unwrap_or_default();
                            let _ = reply.send(st);
                        }
                        AudioCmd::SetVolume(pct, reply) => {
                            if let Some(ref e) = en {
                                if let Some(ev) = get_default_endpoint_volume(e) {
                                    let clamped = pct.min(100);
                                    let _ = ev.SetMasterVolumeLevelScalar(
                                        clamped as f32 / 100.0,
                                        std::ptr::null(),
                                    );
                                    if clamped > 0 {
                                        let _ = ev.SetMute(false, std::ptr::null());
                                    }
                                }
                            }
                            let st = en.as_ref().map(|e| read_audio_state(e)).unwrap_or_default();
                            let _ = reply.send(st);
                        }
                        AudioCmd::ToggleMute(reply) => {
                            if let Some(ref e) = en {
                                if let Some(ev) = get_default_endpoint_volume(e) {
                                    let cur = ev.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                                    let _ = ev.SetMute(!cur, std::ptr::null());
                                }
                            }
                            let st = en.as_ref().map(|e| read_audio_state(e)).unwrap_or_default();
                            let _ = reply.send(st);
                        }
                        AudioCmd::SwitchDevice(id, reply) => {
                            let _ = set_default_audio_endpoint(&id);
                            let st = en.as_ref().map(|e| read_audio_state(e)).unwrap_or_default();
                            let _ = reply.send(st);
                        }
                    }
                }
            }
            if com_ok {
                CoUninitialize();
            }
        });
        Self { tx }
    }

    pub fn get_status(&self) -> AudioState {
        let (rtx, rrx) = mpsc::channel();
        if self.tx.send(AudioCmd::GetStatus(rtx)).is_ok() {
            rrx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
        } else {
            AudioState::default()
        }
    }

    pub fn set_volume(&self, pct: u8) -> AudioState {
        let (rtx, rrx) = mpsc::channel();
        if self.tx.send(AudioCmd::SetVolume(pct, rtx)).is_ok() {
            rrx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
        } else {
            AudioState::default()
        }
    }

    pub fn toggle_mute(&self) -> AudioState {
        let (rtx, rrx) = mpsc::channel();
        if self.tx.send(AudioCmd::ToggleMute(rtx)).is_ok() {
            rrx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
        } else {
            AudioState::default()
        }
    }

    pub fn switch_device(&self, id: String) -> AudioState {
        let (rtx, rrx) = mpsc::channel();
        if self.tx.send(AudioCmd::SwitchDevice(id, rtx)).is_ok() {
            rrx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
        } else {
            AudioState::default()
        }
    }
}
