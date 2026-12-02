use serde::Serialize;

/// Outcome of probing and repairing virtual microphone (`180Hz Mic` / `VB-CABLE`) endpoints.
#[derive(Debug, Clone, Default, Serialize)]
pub struct VirtualMicHealthReport {
    pub endpoints_checked: usize,
    pub endpoints_repaired: usize,
    pub endpoints_unmuted: usize,
    pub capture_shared_mode_ok: bool,
    pub render_shared_mode_ok: bool,
    pub details: Vec<String>,
}

/// Pure helper to check whether a registry MMDevice format blob uses 48 kHz, 2 channels, float.
#[cfg(any(windows, test))]
pub(crate) fn is_mmdevice_blob_48k_stereo(blob: &[u8]) -> bool {
    if blob.len() < 24 {
        return false;
    }
    // MMDevice PKEY binary header is 8 bytes (e.g., 41 00 00 00 01 00 00 00), followed by WAVEFORMATEX
    let n_channels = u16::from_le_bytes([blob[10], blob[11]]);
    let n_samples_per_sec = u32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]);
    n_channels == 2 && n_samples_per_sec == 48_000
}

#[cfg(windows)]
mod win_impl {
    use super::{is_mmdevice_blob_48k_stereo, VirtualMicHealthReport};
    use crate::audio::device::{is_virtual_mic_capture_name, is_virtual_mic_render_name};
    use std::ffi::c_void;
    use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eCapture, eRender, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
        AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
        WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        REG_BINARY, REG_SZ,
    };

    const RPC_E_CHANGED_MODE_HR: HRESULT = HRESULT(0x8001_0106u32 as i32);
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    const CLSID_POLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x294935ce_f637_4e7c_a41b_ab255460b862);
    const IID_IPOLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x568b9108_44bf_40b4_9006_86afe5b5a620);

    const KSDATAFORMAT_SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
        GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Self {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                Self {
                    should_uninit: hr.is_ok() && hr != RPC_E_CHANGED_MODE_HR,
                }
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct PolicyConfigClient {
        ptr: *mut c_void,
    }

    impl PolicyConfigClient {
        unsafe fn new() -> Option<Self> {
            for (clsid, iid) in [
                (CLSID_POLICY_CONFIG, IID_IPOLICY_CONFIG),
                (CLSID_POLICY_CONFIG_VISTA, IID_IPOLICY_CONFIG_VISTA),
            ] {
                if let Ok(unk) = CoCreateInstance::<_, IUnknown>(&clsid, None, CLSCTX_ALL) {
                    let mut raw: *mut c_void = std::ptr::null_mut();
                    if unk.query(&iid, &mut raw).is_ok() && !raw.is_null() {
                        return Some(Self { ptr: raw });
                    }
                }
            }
            None
        }

        unsafe fn vtbl(&self) -> *const usize {
            *(self.ptr as *const *const usize)
        }

        unsafe fn get_device_format_sr_ch(
            &self,
            device_id: PCWSTR,
            b_default: i32,
        ) -> Option<(u32, u16)> {
            let fn_get: unsafe extern "system" fn(
                *mut c_void,
                PCWSTR,
                i32,
                *mut *mut WAVEFORMATEX,
            ) -> HRESULT = std::mem::transmute(*self.vtbl().add(4));
            let mut fmt_ptr: *mut WAVEFORMATEX = std::ptr::null_mut();
            let hr = fn_get(self.ptr, device_id, b_default, &mut fmt_ptr);
            if hr.is_ok() && !fmt_ptr.is_null() {
                let w = *fmt_ptr;
                CoTaskMemFree(Some(fmt_ptr as *const _));
                Some((w.nSamplesPerSec, w.nChannels))
            } else {
                None
            }
        }

        unsafe fn set_device_format(
            &self,
            device_id: PCWSTR,
            dev_fmt: &WAVEFORMATEX,
            mix_fmt: Option<&WAVEFORMATEX>,
        ) -> HRESULT {
            let fn_set: unsafe extern "system" fn(
                *mut c_void,
                PCWSTR,
                *const WAVEFORMATEX,
                *const WAVEFORMATEX,
            ) -> HRESULT = std::mem::transmute(*self.vtbl().add(6));
            let mix_ptr = mix_fmt
                .map(|m| m as *const WAVEFORMATEX)
                .unwrap_or(std::ptr::null());
            fn_set(self.ptr, device_id, dev_fmt as *const WAVEFORMATEX, mix_ptr)
        }
    }

    impl Drop for PolicyConfigClient {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe {
                    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                        std::mem::transmute(*self.vtbl().add(2));
                    release(self.ptr);
                }
            }
        }
    }

    fn build_48k_stereo_pcm(bits_per_sample: u16) -> WAVEFORMATEXTENSIBLE {
        let channels: u16 = 2;
        let sample_rate: u32 = 48_000;
        let block_align = channels * (bits_per_sample / 8);
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xFFFE,
                nChannels: channels,
                nSamplesPerSec: sample_rate,
                nAvgBytesPerSec: sample_rate * block_align as u32,
                nBlockAlign: block_align,
                wBitsPerSample: bits_per_sample,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: bits_per_sample,
            },
            dwChannelMask: 3, // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
            SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
        }
    }

    fn build_48k_stereo_float() -> WAVEFORMATEXTENSIBLE {
        let channels: u16 = 2;
        let sample_rate: u32 = 48_000;
        let bits: u16 = 32;
        let block_align = channels * (bits / 8);
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xFFFE,
                nChannels: channels,
                nSamplesPerSec: sample_rate,
                nAvgBytesPerSec: sample_rate * block_align as u32,
                nBlockAlign: block_align,
                wBitsPerSample: bits,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: bits,
            },
            dwChannelMask: 3,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        }
    }

    unsafe fn reg_query_sz(hkey: HKEY, value_name: &str) -> Option<String> {
        let name = HSTRING::from(value_name);
        let mut buf = [0u16; 260];
        let mut size = (buf.len() * 2) as u32;
        let mut ty = REG_SZ;
        if RegQueryValueExW(
            hkey,
            &name,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_ok()
        {
            let chars = (size as usize / 2).saturating_sub(1).min(buf.len());
            Some(String::from_utf16_lossy(&buf[..chars]))
        } else {
            None
        }
    }

    unsafe fn reg_query_binary(hkey: HKEY, value_name: &str) -> Option<Vec<u8>> {
        let name = HSTRING::from(value_name);
        let mut buf = [0u8; 256];
        let mut size = buf.len() as u32;
        let mut ty = REG_BINARY;
        if RegQueryValueExW(
            hkey,
            &name,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
        .is_ok()
        {
            Some(buf[..size as usize].to_vec())
        } else {
            None
        }
    }

    struct EndpointMeta {
        friendly_name: String,
        is_virtual: bool,
        engine_aux_48k_ok: bool,
    }

    unsafe fn inspect_mmdevice_registry(flow_dir: &str, dev_id: &str) -> EndpointMeta {
        let guid = dev_id.rsplit('.').next().unwrap_or(dev_id);
        let reg_path = format!(
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\{}\\{}\\Properties",
            flow_dir, guid
        );
        let h_path = HSTRING::from(reg_path);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &h_path, 0, KEY_READ, &mut hkey).is_err() {
            return EndpointMeta {
                friendly_name: dev_id.to_string(),
                is_virtual: false,
                engine_aux_48k_ok: true,
            };
        }

        let desc = reg_query_sz(hkey, "{b3f8fa53-0004-438e-9003-51a46e139bfc},6").unwrap_or_default();
        let name_short =
            reg_query_sz(hkey, "{a45c254e-df1c-4efd-8020-67d146a850e0},2").unwrap_or_default();
        let name_full =
            reg_query_sz(hkey, "{a45c254e-df1c-4efd-8020-67d146a850e0},14").unwrap_or_default();
        let hwid = reg_query_sz(hkey, "{9dad2fed-3c19-4cde-b3c9-1bd56be25698},0").unwrap_or_default();

        // Check {624f56de-fd24-473e-814a-de40aacaed16},3 which must match MixFormat (48 kHz 2ch)
        let aux_blob = reg_query_binary(hkey, "{624f56de-fd24-473e-814a-de40aacaed16},3");
        let engine_aux_48k_ok = aux_blob
            .as_deref()
            .map(is_mmdevice_blob_48k_stereo)
            .unwrap_or(true);

        let _ = RegCloseKey(hkey);

        let combined_name = if !name_full.is_empty() {
            name_full.clone()
        } else if !name_short.is_empty() && !desc.is_empty() {
            format!("{} ({})", name_short, desc)
        } else {
            name_short.clone()
        };

        let hwid_lower = hwid.to_ascii_lowercase();
        let desc_lower = desc.to_ascii_lowercase();
        let is_virtual = hwid_lower.contains("vbaudiovacwdm")
            || desc_lower.contains("vb-audio")
            || desc_lower.contains("virtual cable")
            || is_virtual_mic_capture_name(&combined_name)
            || is_virtual_mic_render_name(&combined_name);

        EndpointMeta {
            friendly_name: combined_name,
            is_virtual,
            engine_aux_48k_ok,
        }
    }

    unsafe fn probe_shared_mode_init(dev: &IMMDevice) -> Result<(u32, u16), HRESULT> {
        let ac = dev.Activate::<IAudioClient>(CLSCTX_ALL, None).map_err(|e| e.code())?;
        let mf = ac.GetMixFormat().map_err(|e| e.code())?;
        let sr = (*mf).nSamplesPerSec;
        let ch = (*mf).nChannels;
        let res = ac.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, mf, None);
        CoTaskMemFree(Some(mf as *const _));
        match res {
            Ok(()) => Ok((sr, ch)),
            Err(e) => Err(e.code()),
        }
    }

    unsafe fn pick_supported_48k_dev_format(dev: &IMMDevice) -> WAVEFORMATEXTENSIBLE {
        if let Ok(ac) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
            for bits in [24u16, 16u16] {
                let candidate = build_48k_stereo_pcm(bits);
                if ac
                    .IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &candidate.Format, None)
                    .is_ok()
                {
                    return candidate;
                }
            }
        }
        build_48k_stereo_pcm(24)
    }

    pub fn ensure_virtual_mic_shared_mode_ready(repair: bool) -> VirtualMicHealthReport {
        let mut report = VirtualMicHealthReport::default();
        let _com = ComGuard::init();

        unsafe {
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                report
                    .details
                    .push("Failed to instantiate IMMDeviceEnumerator".to_string());
                return report;
            };

            let policy = if repair {
                PolicyConfigClient::new()
            } else {
                None
            };

            // Check Render (180Hz Mic Input) first so driver pipeline aligns before Capture (180Hz Mic)
            for (flow, flow_dir, is_render) in [
                (eRender, "Render", true),
                (eCapture, "Capture", false),
            ] {
                let Ok(coll) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
                    continue;
                };
                let count = coll.GetCount().unwrap_or(0);
                for idx in 0..count {
                    let Ok(dev) = coll.Item(idx) else {
                        continue;
                    };
                    let Ok(id_pwstr) = dev.GetId() else {
                        continue;
                    };
                    let id_str = id_pwstr.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(id_pwstr.as_ptr() as *const _));
                    if id_str.is_empty() {
                        continue;
                    }

                    let meta = inspect_mmdevice_registry(flow_dir, &id_str);
                    if !meta.is_virtual {
                        continue;
                    }

                    report.endpoints_checked += 1;

                    if repair {
                        if let Ok(ep_vol) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                            let muted = ep_vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                            let scalar = ep_vol.GetMasterVolumeLevelScalar().unwrap_or(1.0);
                            if muted {
                                let _ = ep_vol.SetMute(false, std::ptr::null());
                                report.endpoints_unmuted += 1;
                                report.details.push(format!(
                                    "Unmuted {} endpoint '{}'",
                                    flow_dir, meta.friendly_name
                                ));
                            }
                            if scalar < 0.99 {
                                let _ = ep_vol.SetMasterVolumeLevelScalar(1.0, std::ptr::null());
                                report.endpoints_unmuted += 1;
                                report.details.push(format!(
                                    "Restored {} endpoint '{}' gain from {:.0}% to 100%",
                                    flow_dir,
                                    meta.friendly_name,
                                    scalar * 100.0
                                ));
                            }
                        }
                    }

                    let init_res = probe_shared_mode_init(&dev);
                    let id_h = HSTRING::from(id_str.as_str());
                    let dev_fmt_ok = policy
                        .as_ref()
                        .and_then(|pc| pc.get_device_format_sr_ch(PCWSTR(id_h.as_ptr()), 0))
                        .map(|(sr, ch)| sr == 48_000 && ch == 2)
                        .unwrap_or(true);

                    let needs_format_sync = match init_res {
                        Ok((sr, ch)) => sr != 48_000 || ch != 2 || !meta.engine_aux_48k_ok || !dev_fmt_ok,
                        Err(_) => true,
                    };

                    let mut final_ok = init_res.is_ok();
                    if repair && needs_format_sync {
                        if let Some(ref pc) = policy {
                            let dev_fmt = pick_supported_48k_dev_format(&dev);
                            let mix_fmt = build_48k_stereo_float();
                            let _ = pc.set_device_format(
                                PCWSTR(id_h.as_ptr()),
                                &dev_fmt.Format,
                                None,
                            );
                            let hr_sync = pc.set_device_format(
                                PCWSTR(id_h.as_ptr()),
                                &dev_fmt.Format,
                                Some(&mix_fmt.Format),
                            );
                            std::thread::sleep(std::time::Duration::from_millis(40));
                            let after_res = probe_shared_mode_init(&dev);
                            final_ok = after_res.is_ok();
                            if hr_sync.is_ok() {
                                report.endpoints_repaired += 1;
                            }
                            report.details.push(format!(
                                "Synchronized {} '{}' format to 48kHz stereo (before={:?}, set_hr=0x{:08X}, after={:?})",
                                flow_dir, meta.friendly_name, init_res, hr_sync.0 as u32, after_res
                            ));
                        }
                    } else if let Err(hr) = init_res {
                        report.details.push(format!(
                            "{} '{}' shared-mode probe failed: 0x{:08X}",
                            flow_dir, meta.friendly_name, hr.0 as u32
                        ));
                    }

                    if is_render {
                        report.render_shared_mode_ok |= final_ok;
                    } else {
                        report.capture_shared_mode_ok |= final_ok;
                    }
                }
            }
        }

        report
    }
}

/// Probes virtual microphone (`180Hz Mic` & `180Hz Mic Input`) WASAPI Shared Mode readiness and,
/// if needed, repairs format policy alignment & endpoint mute/gain without requiring elevation.
pub fn ensure_virtual_mic_shared_mode_ready() -> VirtualMicHealthReport {
    #[cfg(windows)]
    {
        win_impl::ensure_virtual_mic_shared_mode_ready(true)
    }
    #[cfg(not(windows))]
    {
        VirtualMicHealthReport {
            endpoints_checked: 0,
            endpoints_repaired: 0,
            endpoints_unmuted: 0,
            capture_shared_mode_ok: true,
            render_shared_mode_ok: true,
            details: Vec::new(),
        }
    }
}

/// Read-only probe checks whether `180Hz Mic` and `180Hz Mic Input` initialize cleanly in WASAPI Shared Mode.
pub fn probe_virtual_mic_shared_mode() -> VirtualMicHealthReport {
    #[cfg(windows)]
    {
        win_impl::ensure_virtual_mic_shared_mode_ready(false)
    }
    #[cfg(not(windows))]
    {
        VirtualMicHealthReport {
            endpoints_checked: 0,
            endpoints_repaired: 0,
            endpoints_unmuted: 0,
            capture_shared_mode_ok: true,
            render_shared_mode_ok: true,
            details: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mmdevice_blob_48k_stereo_parser() {
        let blob_48k: [u8; 48] = [
            65, 0, 0, 0, 1, 0, 0, 0, 254, 255, 2, 0, 128, 187, 0, 0, 0, 220, 5, 0, 8, 0, 32, 0, 22,
            0, 32, 0, 3, 0, 0, 0, 3, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113,
        ];
        assert!(is_mmdevice_blob_48k_stereo(&blob_48k));

        let mut blob_44k = blob_48k;
        blob_44k[12..16].copy_from_slice(&44100u32.to_le_bytes());
        assert!(!is_mmdevice_blob_48k_stereo(&blob_44k));

        assert!(!is_mmdevice_blob_48k_stereo(&[0u8; 10]));
    }
}
