use serde::Serialize;
use windows::core::PCWSTR;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_BINARY,
    REG_DWORD, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
};

#[derive(Clone, Debug, Serialize, Default)]
pub struct GpuInfo {
    pub name: String,
    pub percent: f32,
    pub vram_used_mb: u64,
    pub vram_total_mb: u64,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_reg_gpu_meta() -> (String, u64) {
    let base = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let mut best: Option<(String, u64)> = None;
    for idx in 0..12 {
        let sub = format!("{}\\{:04}", base, idx);
        let sub_w = to_wide(&sub);
        let mut hkey = HKEY::default();
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(sub_w.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if opened.is_err() {
            continue;
        }
        let desc_key = to_wide("DriverDesc");
        let mut dtype = REG_VALUE_TYPE::default();
        let mut buf = [0u8; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(desc_key.as_ptr()),
                None,
                Some(&mut dtype),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
        };
        let mut desc = String::new();
        if ok.is_ok() && dtype == REG_SZ && len >= 2 {
            let capped = (len as usize).min(buf.len());
            let u16s: Vec<u16> = buf[..capped]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&x| x != 0)
                .collect();
            desc = String::from_utf16_lossy(&u16s);
        }
        if desc.is_empty() || desc.to_lowercase().contains("microsoft basic") {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            continue;
        }

        let mem_key = to_wide("HardwareInformation.qwMemorySize");
        let mut mtype = REG_VALUE_TYPE::default();
        let mut mbuf = [0u8; 16];
        let mut mlen = mbuf.len() as u32;
        let mut vram_mb = 0u64;
        if unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(mem_key.as_ptr()),
                None,
                Some(&mut mtype),
                Some(mbuf.as_mut_ptr()),
                Some(&mut mlen),
            )
        }
        .is_ok()
        {
            if (mtype == REG_QWORD || mtype == REG_BINARY) && mlen >= 8 {
                let bytes = u64::from_le_bytes([
                    mbuf[0], mbuf[1], mbuf[2], mbuf[3], mbuf[4], mbuf[5], mbuf[6], mbuf[7],
                ]);
                vram_mb = bytes / (1024 * 1024);
            } else if mtype == REG_DWORD && mlen >= 4 {
                let bytes = u32::from_le_bytes([mbuf[0], mbuf[1], mbuf[2], mbuf[3]]) as u64;
                vram_mb = bytes / (1024 * 1024);
            }
        }
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        // Prefer the adapter with the highest dedicated VRAM (selects discrete GPU on hybrid systems)
        match best {
            None => best = Some((desc, vram_mb)),
            Some((_, prev_mb)) if vram_mb > prev_mb => best = Some((desc, vram_mb)),
            _ => {}
        }
    }
    best.unwrap_or_else(|| ("GPU".to_string(), 0))
}

pub struct GpuMonitor {
    name: String,
    vram_total_mb: u64,
    query: isize,
    util_counter: isize,
    vram_counter: isize,
    primed: bool,
}

unsafe impl Send for GpuMonitor {}

impl GpuMonitor {
    pub fn new() -> Self {
        let (name, vram_total_mb) = read_reg_gpu_meta();
        let mut query = 0isize;
        let mut util_counter = 0isize;
        let mut vram_counter = 0isize;
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) == 0 {
                let c_util = to_wide(r"\GPU Engine(*engtype_3D)\Utilization Percentage");
                let c_mem = to_wide(r"\GPU Adapter Memory(*)\Dedicated Usage");
                let _ = PdhAddEnglishCounterW(query, PCWSTR(c_util.as_ptr()), 0, &mut util_counter);
                let _ = PdhAddEnglishCounterW(query, PCWSTR(c_mem.as_ptr()), 0, &mut vram_counter);
                let _ = PdhCollectQueryData(query);
            }
        }
        Self {
            name,
            vram_total_mb,
            query,
            util_counter,
            vram_counter,
            primed: false,
        }
    }

    unsafe fn read_counter_array(counter: isize) -> Vec<f64> {
        if counter == 0 {
            return Vec::new();
        }
        let mut buf_size = 0u32;
        let mut item_count = 0u32;
        let st = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            None,
        );
        if st != PDH_MORE_DATA || buf_size == 0 || item_count == 0 {
            return Vec::new();
        }
        // Allocate 8-byte aligned buffer (`Vec<u64>`) matching PDH_FMT_COUNTERVALUE_ITEM_W alignment!
        let words = (buf_size as usize).div_ceil(std::mem::size_of::<u64>());
        let mut raw = vec![0u64; words];
        let byte_cap = raw.len() * std::mem::size_of::<u64>();
        let mut actual_buf_size = byte_cap as u32;
        let ptr = raw.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        let st2 = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut actual_buf_size,
            &mut item_count,
            Some(ptr),
        );
        if st2 != 0 {
            return Vec::new();
        }
        let max_items = byte_cap / std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let count = (item_count as usize).min(max_items);
        let items = std::slice::from_raw_parts(ptr, count);
        let mut vals = Vec::with_capacity(items.len());
        for it in items {
            if it.FmtValue.CStatus == 0 {
                let v = it.FmtValue.Anonymous.doubleValue;
                if v.is_finite() && v >= 0.0 {
                    vals.push(v);
                }
            }
        }
        vals
    }

    pub fn sample(&mut self) -> GpuInfo {
        let mut percent = 0.0f32;
        let mut vram_used_mb = 0u64;
        if self.query != 0 {
            unsafe {
                if PdhCollectQueryData(self.query) == 0 {
                    if self.primed {
                        let utils = Self::read_counter_array(self.util_counter);
                        let sum: f64 = utils.into_iter().filter(|&v| v > 0.0).sum();
                        percent = (sum.clamp(0.0, 100.0) * 10.0).round() as f32 / 10.0;
                    }
                    self.primed = true;
                    let mems = Self::read_counter_array(self.vram_counter);
                    let max_bytes = mems.into_iter().fold(0.0f64, f64::max);
                    vram_used_mb = (max_bytes / (1024.0 * 1024.0)).round() as u64;
                }
            }
        }
        GpuInfo {
            name: self.name.clone(),
            percent,
            vram_used_mb,
            vram_total_mb: self.vram_total_mb,
        }
    }
}

impl Drop for GpuMonitor {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
        }
    }
}
