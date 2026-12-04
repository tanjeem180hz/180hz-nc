#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gui;

use std::ffi::c_void;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{Interface, GUID, HRESULT, HSTRING, IUnknown, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eRender, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_EXCLUSIVE, DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, IPersistFile,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW, RegEnumKeyExW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_ALL_ACCESS, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, REG_BINARY,
    REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK, SW_SHOWNORMAL};

const CREATE_NO_WINDOW: u32 = 0x08000000;

const APP_EXE: &[u8] = include_bytes!("../resources/app.exe");
const WEBVIEW2_LOADER: &[u8] = include_bytes!("../resources/WebView2Loader.dll");
const VBCABLE_ZIP: &[u8] = include_bytes!("../resources/vbcable_pack.zip");
const CERT_BYTES: &[u8] = include_bytes!("../resources/180hz_cert.cer");

fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_ok() {
            let mut elevation = TOKEN_ELEVATION::default();
            let mut ret_len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut _ as *mut _),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            );
            let _ = windows::Win32::Foundation::CloseHandle(token);
            if ok.is_ok() {
                return elevation.TokenIsElevated != 0;
            }
        }
        false
    }
}

fn elevate_self() -> Result<(), String> {
    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args_str = args.join(" ");

    let h_op = HSTRING::from("runas");
    let h_file = HSTRING::from(current_exe.to_string_lossy().to_string());
    let h_params = HSTRING::from(args_str);

    unsafe {
        let res = ShellExecuteW(HWND(std::ptr::null_mut()), &h_op, &h_file, &h_params, None, SW_SHOWNORMAL);
        if res.0 as isize > 32 {
            std::process::exit(0);
        } else {
            Err("Administrator privileges are required to install 180hz nc and audio drivers.".to_string())
        }
    }
}

fn show_msg_box(
    title: &str,
    text: &str,
    flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE,
) -> windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_RESULT {
    let h_title = HSTRING::from(title);
    let h_text = HSTRING::from(text);
    unsafe { MessageBoxW(HWND(std::ptr::null_mut()), &h_text, &h_title, flags) }
}

fn is_vbcable_installed() -> bool {
    unsafe {
        let subkey = HSTRING::from("SYSTEM\\CurrentControlSet\\Services\\VBCABLE");
        let mut hkey = HKEY::default();
        let res = RegOpenKeyExW(HKEY_LOCAL_MACHINE, &subkey, 0, KEY_READ, &mut hkey);
        if res.is_ok() {
            let _ = RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

fn install_trusted_certificate() {
    let temp_dir = std::env::temp_dir();
    let cert_path = temp_dir.join("180hz_nc_cert.cer");
    if fs::write(&cert_path, CERT_BYTES).is_ok() {
        // Silently add to Root and TrustedPublisher store
        let _ = Command::new("certutil.exe")
            .args(["-addstore", "-f", "ROOT", &cert_path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        let _ = Command::new("certutil.exe")
            .args(["-addstore", "-f", "TrustedPublisher", &cert_path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        let _ = fs::remove_file(cert_path);
    }
}

const VIRTUAL_MIC_CAPTURE_NAME: &str = "180Hz Mic";
const VIRTUAL_MIC_RENDER_NAME: &str = "180Hz Mic Input";
const VIRTUAL_MIC_INTERFACE_NAME: &str = "180Hz NC";

/// Builds the 48-byte Windows MMDevice `PROPVARIANT` (`VT_BLOB` + 40-byte `WAVEFORMATEXTENSIBLE`)
/// at 48,000 Hz stereo for lossless virtual cable routing without OS resampling.
fn build_mmdevice_waveformat_48k(bits_per_sample: u16, is_float: bool) -> [u8; 48] {
    let mut blob = [0u8; 48];
    // PROPVARIANT VT_BLOB header (matches MMDevices Properties storage layout)
    blob[0..8].copy_from_slice(&[65, 0, 0, 0, 1, 0, 0, 0]);

    let channels: u16 = 2;
    let sample_rate: u32 = 48_000;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let avg_bytes_per_sec: u32 = sample_rate * block_align as u32;

    blob[8..10].copy_from_slice(&0xFFFEu16.to_le_bytes()); // WAVE_FORMAT_EXTENSIBLE
    blob[10..12].copy_from_slice(&channels.to_le_bytes());
    blob[12..16].copy_from_slice(&sample_rate.to_le_bytes());
    blob[16..20].copy_from_slice(&avg_bytes_per_sec.to_le_bytes());
    blob[20..22].copy_from_slice(&block_align.to_le_bytes());
    blob[22..24].copy_from_slice(&bits_per_sample.to_le_bytes());
    blob[24..26].copy_from_slice(&22u16.to_le_bytes()); // cbSize
    blob[26..28].copy_from_slice(&bits_per_sample.to_le_bytes()); // wValidBitsPerSample
    blob[28..32].copy_from_slice(&3u32.to_le_bytes()); // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT

    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT (0x00000003-...) or KSDATAFORMAT_SUBTYPE_PCM (0x00000001-...)
    let subtype_tag: u32 = if is_float { 3 } else { 1 };
    blob[32..36].copy_from_slice(&subtype_tag.to_le_bytes());
    blob[36..48].copy_from_slice(&[0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    blob
}

fn is_vbcable_endpoint_props(driver_id: Option<&str>, desc: Option<&str>, iface: Option<&str>) -> bool {
    if let Some(d) = driver_id {
        if d.eq_ignore_ascii_case("VBAudioVACWDM") {
            return true;
        }
    }
    let desc_l = desc.unwrap_or("").to_lowercase();
    let iface_l = iface.unwrap_or("").to_lowercase();
    desc_l.contains("cable output")
        || desc_l.contains("cable input")
        || desc_l.contains("180hz mic")
        || iface_l.contains("vb-audio")
        || iface_l.contains("180hz nc")
}

unsafe fn reg_read_string(hkey: HKEY, name: &str) -> Option<String> {
    let h_name = HSTRING::from(name);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut size: u32 = 0;
    if RegQueryValueExW(hkey, &h_name, None, Some(&mut val_type), None, Some(&mut size)).is_err()
        || size < 2
    {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if RegQueryValueExW(
        hkey,
        &h_name,
        None,
        Some(&mut val_type),
        Some(buf.as_mut_ptr()),
        Some(&mut size),
    )
    .is_err()
    {
        return None;
    }
    let wide: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
        .take_while(|&w| w != 0)
        .collect();
    Some(String::from_utf16_lossy(&wide))
}

unsafe fn reg_read_dword(hkey: HKEY, name: &str) -> Option<u32> {
    let h_name = HSTRING::from(name);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut buf = [0u8; 4];
    let mut size: u32 = 4;
    if RegQueryValueExW(
        hkey,
        &h_name,
        None,
        Some(&mut val_type),
        Some(buf.as_mut_ptr()),
        Some(&mut size),
    )
    .is_ok()
        && size == 4
        && val_type == REG_DWORD
    {
        Some(u32::from_le_bytes(buf))
    } else {
        None
    }
}

unsafe fn reg_read_binary(hkey: HKEY, name: &str) -> Option<Vec<u8>> {
    let h_name = HSTRING::from(name);
    let mut val_type = REG_VALUE_TYPE::default();
    let mut size: u32 = 0;
    if RegQueryValueExW(hkey, &h_name, None, Some(&mut val_type), None, Some(&mut size)).is_err()
        || size == 0
    {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if RegQueryValueExW(
        hkey,
        &h_name,
        None,
        Some(&mut val_type),
        Some(buf.as_mut_ptr()),
        Some(&mut size),
    )
    .is_ok()
    {
        buf.truncate(size as usize);
        Some(buf)
    } else {
        None
    }
}

unsafe fn reg_set_string_if_changed(hkey: HKEY, name: &str, val: &str) -> bool {
    if reg_read_string(hkey, name).as_deref() == Some(val) {
        return false;
    }
    let h_name = HSTRING::from(name);
    let h_val = HSTRING::from(val);
    let bytes: &[u8] =
        std::slice::from_raw_parts(h_val.as_ptr() as *const u8, (h_val.len() + 1) * 2);
    RegSetValueExW(hkey, &h_name, 0, REG_SZ, Some(bytes)).is_ok()
}

unsafe fn reg_set_dword_if_changed(hkey: HKEY, name: &str, val: u32) -> bool {
    if reg_read_dword(hkey, name) == Some(val) {
        return false;
    }
    let h_name = HSTRING::from(name);
    let bytes = val.to_ne_bytes();
    RegSetValueExW(hkey, &h_name, 0, REG_DWORD, Some(&bytes)).is_ok()
}

unsafe fn reg_set_binary_if_changed(hkey: HKEY, name: &str, val: &[u8]) -> bool {
    if reg_read_binary(hkey, name).as_deref() == Some(val) {
        return false;
    }
    let h_name = HSTRING::from(name);
    RegSetValueExW(hkey, &h_name, 0, REG_BINARY, Some(val)).is_ok()
}

unsafe fn enum_subkeys(hkey: HKEY) -> Vec<String> {
    let mut keys = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut buf = vec![0u16; 256];
        let mut len = buf.len() as u32;
        let res = RegEnumKeyExW(
            hkey,
            idx,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
            None,
            PWSTR::null(),
            None,
            None,
        );
        if res.is_err() {
            break;
        }
        keys.push(String::from_utf16_lossy(&buf[..len as usize]));
        idx += 1;
    }
    keys
}

/// Renames virtual mic endpoints to "180Hz Mic" / "180Hz Mic Input", sets unified 48,000 Hz
/// PCM/float studio formats to prevent OS resampling artifacts, sets the app icon, and disables
/// Windows SysFx APO enhancements on the virtual endpoints.
fn configure_virtual_mic_devices(app_exe_path: &Path) -> Result<(), String> {
    let fmt_48k_24bit = build_mmdevice_waveformat_48k(24, false);
    let fmt_48k_float = build_mmdevice_waveformat_48k(32, true);
    let icon_value = format!("{},0", app_exe_path.display());

    let mut any_changed = false;

    unsafe {
        // 1. Update kernel driver MediaCategories friendly pin names so Windows preserves
        // "180Hz Mic" / "180Hz Mic Input" across endpoint rebuilds.
        let categories = [
            (
                "SYSTEM\\CurrentControlSet\\Control\\MediaCategories\\{23208800-570C-4682-BB53-7F12CE497910}",
                VIRTUAL_MIC_CAPTURE_NAME,
            ),
            (
                "SYSTEM\\CurrentControlSet\\Control\\MediaCategories\\{23208900-570C-4682-BB53-7F12CE497910}",
                VIRTUAL_MIC_RENDER_NAME,
            ),
        ];
        for (subkey_str, target_name) in categories {
            let h_sub = HSTRING::from(subkey_str);
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &h_sub, 0, KEY_READ | KEY_SET_VALUE, &mut hkey).is_ok() {
                any_changed |= reg_set_string_if_changed(hkey, "Name", target_name);
                let _ = RegCloseKey(hkey);
            }
        }

        // Set VB-CABLE internal max latency buffer to 1536 samples (32 ms) instead of 7168 (149 ms)
        // for responsive real-time voice transfer.
        let cable_sub = HSTRING::from("SOFTWARE\\VB-Audio\\Cable");
        let mut h_cable = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            &cable_sub,
            0,
            KEY_READ | KEY_SET_VALUE,
            &mut h_cable,
        )
        .is_ok()
        {
            any_changed |= reg_set_dword_if_changed(h_cable, "VBAudioCableWDM", 1536);
            let _ = RegCloseKey(h_cable);
        }
    }

    // 2. Poll up to 5s for PnP audio endpoint entries after fresh VB-CABLE install
    let mut configured_endpoints = 0usize;
    for attempt in 0..20 {
        let mut matched_this_pass = 0usize;
        for (flow, target_desc) in [
            ("Capture", VIRTUAL_MIC_CAPTURE_NAME),
            ("Render", VIRTUAL_MIC_RENDER_NAME),
        ] {
            let root_path = format!(
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\{}",
                flow
            );
            unsafe {
                let h_root = HSTRING::from(&root_path);
                let mut h_flow = HKEY::default();
                if RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    &h_root,
                    0,
                    KEY_READ | KEY_ENUMERATE_SUB_KEYS,
                    &mut h_flow,
                )
                .is_err()
                {
                    continue;
                }

                let guids = enum_subkeys(h_flow);
                let _ = RegCloseKey(h_flow);

                for guid in guids {
                    let props_path = format!("{}\\{}\\Properties", root_path, guid);
                    let h_props = HSTRING::from(&props_path);
                    let mut h_prop_key = HKEY::default();
                    if RegOpenKeyExW(
                        HKEY_LOCAL_MACHINE,
                        &h_props,
                        0,
                        KEY_QUERY_VALUE | KEY_READ | KEY_SET_VALUE,
                        &mut h_prop_key,
                    )
                    .is_err()
                    {
                        continue;
                    }

                    let driver_id = reg_read_string(h_prop_key, "{a8b865dd-2e3d-4094-ad97-e593a70c75d6},8");
                    let desc = reg_read_string(h_prop_key, "{a45c254e-df1c-4efd-8020-67d146a850e0},2");
                    let iface = reg_read_string(h_prop_key, "{b3f8fa53-0004-438e-9003-51a46e139bfc},6");

                    let is_vbcable =
                        is_vbcable_endpoint_props(driver_id.as_deref(), desc.as_deref(), iface.as_deref());
                    if is_vbcable {
                        matched_this_pass += 1;
                        any_changed |= reg_set_string_if_changed(
                            h_prop_key,
                            "{a45c254e-df1c-4efd-8020-67d146a850e0},2",
                            target_desc,
                        );
                        any_changed |= reg_set_string_if_changed(
                            h_prop_key,
                            "{b3f8fa53-0004-438e-9003-51a46e139bfc},6",
                            VIRTUAL_MIC_INTERFACE_NAME,
                        );
                        if app_exe_path.exists() {
                            any_changed |= reg_set_string_if_changed(
                                h_prop_key,
                                "{259abffc-50a7-47ce-af08-68c9a7d73366},12",
                                &icon_value,
                            );
                        }
                        // Unify Capture & Render to exact 48,000 Hz stereo 24-bit PCM + 32-bit float mix
                        any_changed |= reg_set_binary_if_changed(
                            h_prop_key,
                            "{f19f064d-082c-4e27-bc73-6882a1bb8e4c},0",
                            &fmt_48k_24bit,
                        );
                        any_changed |= reg_set_binary_if_changed(
                            h_prop_key,
                            "{e4870e26-3cc5-4cd2-ba46-ca0a9a70ed04},0",
                            &fmt_48k_float,
                        );
                        any_changed |= reg_set_binary_if_changed(
                            h_prop_key,
                            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},2",
                            &fmt_48k_float,
                        );
                        any_changed |= reg_set_binary_if_changed(
                            h_prop_key,
                            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},3",
                            &fmt_48k_float,
                        );
                        any_changed |= reg_set_binary_if_changed(
                            h_prop_key,
                            "{624f56de-fd24-473e-814a-de40aacaed16},3",
                            &fmt_48k_float,
                        );
                    }
                    let _ = RegCloseKey(h_prop_key);

                    if is_vbcable {
                        let fx_path = format!("{}\\{}\\FxProperties", root_path, guid);
                        let h_fx = HSTRING::from(&fx_path);
                        let mut h_fx_key = HKEY::default();
                        if RegCreateKeyExW(
                            HKEY_LOCAL_MACHINE,
                            &h_fx,
                            0,
                            None,
                            REG_OPTION_NON_VOLATILE,
                            KEY_QUERY_VALUE | KEY_READ | KEY_SET_VALUE,
                            None,
                            &mut h_fx_key,
                            None,
                        )
                        .is_ok()
                        {
                            // Disable Windows APO / Audio Enhancements so clean denoised audio is never altered
                            any_changed |= reg_set_dword_if_changed(
                                h_fx_key,
                                "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5",
                                1,
                            );
                            let _ = RegCloseKey(h_fx_key);
                        }
                    }
                }
            }
        }

        if matched_this_pass >= 2 || (attempt >= 8 && matched_this_pass >= 1) {
            configured_endpoints = matched_this_pass;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }

    if configured_endpoints > 0 && any_changed {
        // Reload Windows Audio endpoints so "180Hz Mic" and 48 kHz take effect immediately without reboot
        let _ = Command::new("net.exe")
            .args(["stop", "audiosrv", "/y"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = Command::new("net.exe")
            .args(["stop", "AudioEndpointBuilder", "/y"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = Command::new("net.exe")
            .args(["start", "AudioEndpointBuilder"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = Command::new("net.exe")
            .args(["start", "audiosrv"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        std::thread::sleep(std::time::Duration::from_millis(600));
    }

    sync_vbcable_policy_formats();

    Ok(())
}

/// Synchronizes Windows Audio Policy (`IPolicyConfig::SetDeviceFormat`) and ensures
/// virtual mic endpoints are unmuted and unity-gain so Shared Mode initializes cleanly
/// without `AUDCLNT_E_UNSUPPORTED_FORMAT` (`0x88890008`).
fn sync_vbcable_policy_formats() {
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    let make_pcm_48k = |bits: u16| -> WAVEFORMATEXTENSIBLE {
        let block_align = 2 * (bits / 8);
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xFFFE,
                nChannels: 2,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 48_000 * block_align as u32,
                nBlockAlign: block_align,
                wBitsPerSample: bits,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: bits,
            },
            dwChannelMask: 3,
            SubFormat: SUBTYPE_PCM,
        }
    };

    let mix_fmt = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: 0xFFFE,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: 3,
        SubFormat: SUBTYPE_IEEE_FLOAT,
    };

    unsafe {
        let hr_com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = hr_com.is_ok() && hr_com != HRESULT(0x8001_0106u32 as i32);

        for _attempt in 0..5 {
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                std::thread::sleep(std::time::Duration::from_millis(300));
                continue;
            };
            let Ok(unk) = CoCreateInstance::<_, IUnknown>(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)
            else {
                break;
            };
            let mut pc_ptr: *mut c_void = std::ptr::null_mut();
            if unk.query(&IID_IPOLICY_CONFIG, &mut pc_ptr).is_err() || pc_ptr.is_null() {
                break;
            }
            let vtbl = *(pc_ptr as *const *const usize);
            let set_dev_fmt: unsafe extern "system" fn(
                *mut c_void,
                PCWSTR,
                *const WAVEFORMATEX,
                *const WAVEFORMATEX,
            ) -> HRESULT = std::mem::transmute(*vtbl.add(6));
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(2));

            let mut found_endpoints = 0usize;
            for (flow, flow_dir) in [(eRender, "Render"), (eCapture, "Capture")] {
                let Ok(coll) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
                    continue;
                };
                for idx in 0..coll.GetCount().unwrap_or(0) {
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

                    let guid = id_str.rsplit('.').next().unwrap_or(&id_str);
                    let prop_path = format!(
                        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\{}\\{}\\Properties",
                        flow_dir, guid
                    );
                    let h_path = HSTRING::from(prop_path);
                    let mut hkey = HKEY::default();
                    if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &h_path, 0, KEY_READ, &mut hkey).is_err() {
                        continue;
                    }
                    let hwid = reg_read_string(hkey, "{9dad2fed-3c19-4cde-b3c9-1bd56be25698},0");
                    let name = reg_read_string(hkey, "{a45c254e-df1c-4efd-8020-67d146a850e0},2");
                    let desc = reg_read_string(hkey, "{b3f8fa53-0004-438e-9003-51a46e139bfc},6");
                    let _ = RegCloseKey(hkey);

                    if !is_vbcable_endpoint_props(
                        hwid.as_deref(),
                        name.as_deref(),
                        desc.as_deref(),
                    ) {
                        continue;
                    }

                    found_endpoints += 1;
                    if let Ok(ep_vol) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                        let _ = ep_vol.SetMute(false, std::ptr::null());
                        let _ = ep_vol.SetMasterVolumeLevelScalar(1.0, std::ptr::null());
                    }

                    let mut dev_fmt = make_pcm_48k(24);
                    if let Ok(ac) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                        if ac
                            .IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &dev_fmt.Format, None)
                            .is_err()
                        {
                            let f16 = make_pcm_48k(16);
                            if ac
                                .IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &f16.Format, None)
                                .is_ok()
                            {
                                dev_fmt = f16;
                            }
                        }
                    }

                    let id_h = HSTRING::from(id_str.as_str());
                    let _ = set_dev_fmt(pc_ptr, PCWSTR(id_h.as_ptr()), &dev_fmt.Format, std::ptr::null());
                    let _ = set_dev_fmt(pc_ptr, PCWSTR(id_h.as_ptr()), &dev_fmt.Format, &mix_fmt.Format);
                }
            }

            release(pc_ptr);
            if found_endpoints >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        }

        if should_uninit {
            CoUninitialize();
        }
    }
}

fn install_vbcable_driver() -> Result<(), String> {
    if is_vbcable_installed() {
        return Ok(());
    }

    let temp_dir = std::env::temp_dir().join("180hz_nc_driver_setup");
    let _ = fs::create_dir_all(&temp_dir);
    let zip_path = temp_dir.join("vbcable.zip");

    fs::write(&zip_path, VBCABLE_ZIP).map_err(|e| format!("Failed to write driver archive: {}", e))?;

    // Extract driver zip using Windows built-in tar.exe without console window
    let _ = Command::new("tar.exe")
        .args(["-xf", &zip_path.to_string_lossy(), "-C", &temp_dir.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    let setup_x64 = temp_dir.join("VBCABLE_Setup_x64.exe");
    if setup_x64.exists() {
        // Run driver installer silently: -i (install) -h (hide / silent)
        let _ = Command::new(&setup_x64)
            .args(["-i", "-h"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }

    // Clean up temporary files
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_dir_all(&temp_dir);

    Ok(())
}

fn create_shortcut(target_exe: &Path, shortcut_path: &Path, description: &str) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(shell_link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) {
            let h_target = HSTRING::from(target_exe.to_string_lossy().to_string());
            let _ = shell_link.SetPath(&h_target);

            let h_desc = HSTRING::from(description);
            let _ = shell_link.SetDescription(&h_desc);

            if let Some(parent) = target_exe.parent() {
                let h_workdir = HSTRING::from(parent.to_string_lossy().to_string());
                let _ = shell_link.SetWorkingDirectory(&h_workdir);
            }

            if let Ok(persist_file) = shell_link.cast::<IPersistFile>() {
                let wide_path: Vec<u16> = shortcut_path
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let _ = persist_file.Save(PCWSTR(wide_path.as_ptr()), true);
            }
        }
        CoUninitialize();
    }
}

fn register_uninstall_entry(install_dir: &Path, exe_path: &Path, uninstaller_path: &Path) {
    unsafe {
        // Clean up legacy registry keys if present
        let legacy_1 = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\180Hz-NC");
        let legacy_2 = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\QuietMic");
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, &legacy_1);
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, &legacy_2);

        let subkey = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\180hz-nc");
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            &subkey,
            0,
            None,
            windows::Win32::System::Registry::REG_OPTION_NON_VOLATILE,
            KEY_ALL_ACCESS,
            None,
            &mut hkey,
            None,
        )
        .is_ok()
        {
            let set_str = |name: &str, val: &str| {
                let h_name = HSTRING::from(name);
                let h_val = HSTRING::from(val);
                let bytes: &[u8] =
                    std::slice::from_raw_parts(h_val.as_ptr() as *const u8, (h_val.len() + 1) * 2);
                let _ = RegSetValueExW(hkey, &h_name, 0, REG_SZ, Some(bytes));
            };

            let set_dword = |name: &str, val: u32| {
                let h_name = HSTRING::from(name);
                let bytes = val.to_ne_bytes();
                let _ = RegSetValueExW(hkey, &h_name, 0, REG_DWORD, Some(&bytes));
            };

            set_str("DisplayName", "180hz nc - Real-Time AI Noise Suppression");
            set_str("DisplayVersion", "1.0.0");
            set_str("Publisher", "180hz Audio Technologies");
            set_str("InstallLocation", &install_dir.to_string_lossy());
            let uninst_cmd = format!("\"{}\" --uninstall", uninstaller_path.display());
            set_str("UninstallString", &uninst_cmd);
            let icon_val = format!("\"{}\",0", exe_path.display());
            set_str("DisplayIcon", &icon_val);
            set_dword("EstimatedSize", 16384);
            set_dword("NoModify", 1);
            set_dword("NoRepair", 1);

            let _ = RegCloseKey(hkey);
        }
    }
}

fn set_run_key(exe_path: &Path, enable: bool) {
    unsafe {
        let subkey = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, 0, KEY_SET_VALUE, &mut hkey).is_ok() {
            let app_name = HSTRING::from("180hz nc");
            let legacy_1 = HSTRING::from("180Hz-NC");
            let legacy_2 = HSTRING::from("QuietMic");

            if enable {
                let cmd = format!("\"{}\" --minimized", exe_path.display());
                let h_val = HSTRING::from(cmd);
                let bytes: &[u8] =
                    std::slice::from_raw_parts(h_val.as_ptr() as *const u8, (h_val.len() + 1) * 2);
                let _ = RegSetValueExW(hkey, &app_name, 0, REG_SZ, Some(bytes));
                let _ = RegDeleteValueW(hkey, &legacy_1);
                let _ = RegDeleteValueW(hkey, &legacy_2);
            } else {
                let _ = RegDeleteValueW(hkey, &app_name);
                let _ = RegDeleteValueW(hkey, &legacy_1);
                let _ = RegDeleteValueW(hkey, &legacy_2);
            }
            let _ = RegCloseKey(hkey);
        }
    }
}

fn execute_install_steps(
    autostart_enabled: bool,
    on_progress: &mut dyn FnMut(u32, usize, &str),
) -> Result<Option<PathBuf>, String> {
    on_progress(10, 0, "Verifying and installing trusted security certificate...");
    install_trusted_certificate();

    on_progress(22, 1, "Stopping existing instances and deploying application files...");
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "180hz nc.exe", "/IM", "180hz-nc.exe", "/IM", "180Hz-NC.exe", "/IM", "QuietMic.exe", "/IM", "quietmic-app.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    let legacy_shortcuts = [
        PathBuf::from("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\180Hz NC.lnk"),
        PathBuf::from("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\QuietMic.lnk"),
        PathBuf::from("C:\\Users\\Public\\Desktop\\180Hz NC.lnk"),
        PathBuf::from("C:\\Users\\Public\\Desktop\\QuietMic.lnk"),
    ];
    for sc in &legacy_shortcuts {
        let _ = fs::remove_file(sc);
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let _ = fs::remove_file(PathBuf::from(&appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\180Hz NC.lnk"));
        let _ = fs::remove_file(PathBuf::from(&appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\QuietMic.lnk"));
    }
    if let Ok(userprof) = std::env::var("USERPROFILE") {
        let _ = fs::remove_file(PathBuf::from(&userprof).join("Desktop\\180Hz NC.lnk"));
        let _ = fs::remove_file(PathBuf::from(&userprof).join("Desktop\\QuietMic.lnk"));
    }

    let prog_files = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".to_string());
    let install_dir = PathBuf::from(&prog_files).join("180hz nc");
    let legacy_dir = PathBuf::from(&prog_files).join("180Hz-NC");
    let legacy_quietmic = PathBuf::from(&prog_files).join("QuietMic");

    fs::create_dir_all(&install_dir).map_err(|e| format!("Failed to create install folder: {}", e))?;

    let exe_path = install_dir.join("180hz nc.exe");
    let cli_exe_path = install_dir.join("180hz-nc.exe");
    let uninst_path = install_dir.join("Uninstall.exe");

    fs::write(&exe_path, APP_EXE).map_err(|e| format!("Failed to install 180hz nc.exe: {}", e))?;
    let _ = fs::write(&cli_exe_path, APP_EXE);
    fs::write(install_dir.join("WebView2Loader.dll"), WEBVIEW2_LOADER)
        .map_err(|e| format!("Failed to install WebView2Loader.dll: {}", e))?;

    let sys32_loader = PathBuf::from("C:\\Windows\\System32\\WebView2Loader.dll");
    let _ = fs::write(&sys32_loader, WEBVIEW2_LOADER);
    if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
        let user_app_dir = PathBuf::from(&local_appdata).join("180hz nc");
        let _ = fs::create_dir_all(&user_app_dir);
        let _ = fs::write(user_app_dir.join("180hz nc.exe"), APP_EXE);
        let _ = fs::write(user_app_dir.join("180hz-nc.exe"), APP_EXE);
        let _ = fs::write(user_app_dir.join("WebView2Loader.dll"), WEBVIEW2_LOADER);
    }

    if legacy_dir.exists() {
        let _ = fs::write(legacy_dir.join("180Hz-NC.exe"), APP_EXE);
        let _ = fs::write(legacy_dir.join("180hz nc.exe"), APP_EXE);
        let _ = fs::write(legacy_dir.join("WebView2Loader.dll"), WEBVIEW2_LOADER);
        if let Ok(current_exe) = std::env::current_exe() {
            let _ = fs::copy(&current_exe, legacy_dir.join("Uninstall.exe"));
        }
    }
    if legacy_quietmic.exists() {
        let _ = fs::write(legacy_quietmic.join("QuietMic.exe"), APP_EXE);
        let _ = fs::write(legacy_quietmic.join("WebView2Loader.dll"), WEBVIEW2_LOADER);
    }

    if let Ok(current_exe) = std::env::current_exe() {
        let _ = fs::copy(&current_exe, &uninst_path);
    } else {
        let _ = fs::write(&uninst_path, APP_EXE);
    }

    on_progress(45, 2, "Installing virtual microphone audio driver...");
    let _ = install_vbcable_driver();

    on_progress(70, 3, "Configuring '180Hz Mic' studio 48,000 Hz endpoints...");
    let _ = configure_virtual_mic_devices(&exe_path);

    on_progress(90, 4, "Creating shortcuts & Windows registration...");
    let start_menu_dir = PathBuf::from("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs");
    if start_menu_dir.exists() {
        let shortcut = start_menu_dir.join("180hz nc.lnk");
        create_shortcut(&exe_path, &shortcut, "180hz nc - Studio Noise & Echo Cancellation");
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let user_start_menu = PathBuf::from(&appdata).join("Microsoft\\Windows\\Start Menu\\Programs");
        if user_start_menu.exists() {
            let shortcut = user_start_menu.join("180hz nc.lnk");
            create_shortcut(&exe_path, &shortcut, "180hz nc - Studio Noise & Echo Cancellation");
        }
    }

    let desktop_dir = PathBuf::from("C:\\Users\\Public\\Desktop");
    if desktop_dir.exists() {
        let shortcut = desktop_dir.join("180hz nc.lnk");
        create_shortcut(&exe_path, &shortcut, "180hz nc - Studio Noise & Echo Cancellation");
    }
    if let Ok(userprofile) = std::env::var("USERPROFILE") {
        let user_desktop = PathBuf::from(&userprofile).join("Desktop");
        if user_desktop.exists() {
            let shortcut = user_desktop.join("180hz nc.lnk");
            create_shortcut(&exe_path, &shortcut, "180hz nc - Studio Noise & Echo Cancellation");
        }
    }

    register_uninstall_entry(&install_dir, &exe_path, &uninst_path);
    if autostart_enabled {
        set_run_key(&exe_path, true);
    }

    on_progress(100, 5, "Installation complete!");
    Ok(Some(exe_path))
}

fn run_install(silent: bool, autostart: Option<bool>) -> Result<(), String> {
    if silent {
        let mut noop = |_: u32, _: usize, _: &str| {};
        let _ = execute_install_steps(autostart.unwrap_or(false), &mut noop)?;
        return Ok(());
    }
    gui::run_gui_installer(gui::GuiFlow::Install, autostart, |auto, mut cb| {
        execute_install_steps(auto, &mut *cb)
    })
}

fn execute_uninstall_steps(
    on_progress: &mut dyn FnMut(u32, usize, &str),
) -> Result<Option<PathBuf>, String> {
    on_progress(25, 0, "Stopping active 180hz nc background services...");
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "180hz nc.exe", "/IM", "180hz-nc.exe", "/IM", "180Hz-NC.exe", "/IM", "QuietMic.exe", "/IM", "quietmic-app.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    on_progress(60, 1, "Removing shortcuts and Windows registry entries...");
    let _ = fs::remove_file(PathBuf::from("C:\\Users\\Public\\Desktop\\180hz nc.lnk"));
    let _ = fs::remove_file(PathBuf::from("C:\\Users\\Public\\Desktop\\180Hz NC.lnk"));
    let _ = fs::remove_file(PathBuf::from("C:\\Users\\Public\\Desktop\\QuietMic.lnk"));

    let _ = fs::remove_file(PathBuf::from("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\180hz nc.lnk"));
    let _ = fs::remove_file(PathBuf::from("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\180Hz NC.lnk"));
    let _ = fs::remove_file(PathBuf::from("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\QuietMic.lnk"));

    if let Ok(appdata) = std::env::var("APPDATA") {
        let _ = fs::remove_file(PathBuf::from(&appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\180hz nc.lnk"));
        let _ = fs::remove_file(PathBuf::from(&appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\180Hz NC.lnk"));
        let _ = fs::remove_file(PathBuf::from(&appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\QuietMic.lnk"));
    }
    if let Ok(userprof) = std::env::var("USERPROFILE") {
        let _ = fs::remove_file(PathBuf::from(&userprof).join("Desktop\\180hz nc.lnk"));
        let _ = fs::remove_file(PathBuf::from(&userprof).join("Desktop\\180Hz NC.lnk"));
        let _ = fs::remove_file(PathBuf::from(&userprof).join("Desktop\\QuietMic.lnk"));
    }

    unsafe {
        let subkey = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\180hz-nc");
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, &subkey);
        let subkey_legacy = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\180Hz-NC");
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, &subkey_legacy);
        let subkey_legacy2 = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\QuietMic");
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, &subkey_legacy2);
    }

    set_run_key(&PathBuf::new(), false);

    on_progress(90, 2, "Scheduling final folder cleanup...");
    let prog_files = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".to_string());
    let install_dir = PathBuf::from(&prog_files).join("180hz nc");
    let legacy_dir = PathBuf::from(&prog_files).join("180Hz-NC");
    let legacy_quietmic = PathBuf::from(&prog_files).join("QuietMic");

    let temp_script = std::env::temp_dir().join("180hznc_cleanup.bat");
    let script_content = format!(
        "@echo off\r\ntimeout /t 2 /nobreak >nul\r\nrmdir /s /q \"{}\"\r\nrmdir /s /q \"{}\"\r\nrmdir /s /q \"{}\"\r\ndel \"%~f0\"\r\n",
        install_dir.display(),
        legacy_dir.display(),
        legacy_quietmic.display()
    );
    let _ = fs::write(&temp_script, script_content);

    let _ = Command::new("cmd.exe")
        .args(["/c", &temp_script.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    on_progress(100, 3, "Uninstallation complete.");
    Ok(None)
}

fn run_uninstall(silent: bool) -> Result<(), String> {
    if silent {
        let mut noop = |_: u32, _: usize, _: &str| {};
        let _ = execute_uninstall_steps(&mut noop)?;
        return Ok(());
    }
    gui::run_gui_installer(gui::GuiFlow::Uninstall, None, |_, mut cb| {
        execute_uninstall_steps(&mut *cb)
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let is_uninstall = args.iter().any(|a| a == "--uninstall" || a == "-u" || a == "/uninstall");
    let is_configure_virtual = args.iter().any(|a| a == "--configure-virtual-mic");
    let is_silent = args.iter().any(|a| a == "--silent" || a == "-s" || a == "/S" || a == "/silent");
    let autostart = if args.iter().any(|a| a == "--autostart" || a == "-a") {
        Some(true)
    } else if args.iter().any(|a| a == "--no-autostart") {
        Some(false)
    } else {
        None
    };

    if !is_elevated() {
        if let Err(err) = elevate_self() {
            show_msg_box("Administrator Required", &err, MB_OK);
        }
        return;
    }

    if is_configure_virtual {
        let prog_files = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".to_string());
        let exe_path = PathBuf::from(&prog_files).join("180hz nc").join("180hz nc.exe");
        if let Err(err) = configure_virtual_mic_devices(&exe_path) {
            if !is_silent {
                show_msg_box("Virtual Mic Setup Error", &err, MB_OK);
            }
        }
    } else if is_uninstall {
        if let Err(err) = run_uninstall(is_silent) {
            show_msg_box("Uninstall Error", &err, MB_OK);
        }
    } else {
        if let Err(err) = run_install(is_silent, autostart) {
            show_msg_box("Installation Error", &err, MB_OK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mmdevice_waveformat_48k_studio_blobs() {
        let pcm24 = build_mmdevice_waveformat_48k(24, false);
        assert_eq!(
            pcm24,
            [
                65, 0, 0, 0, 1, 0, 0, 0, 254, 255, 2, 0, 128, 187, 0, 0, 0, 101, 4, 0, 6, 0, 24, 0,
                22, 0, 24, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113
            ]
        );

        let f32_blob = build_mmdevice_waveformat_48k(32, true);
        assert_eq!(
            f32_blob,
            [
                65, 0, 0, 0, 1, 0, 0, 0, 254, 255, 2, 0, 128, 187, 0, 0, 0, 220, 5, 0, 8, 0, 32, 0,
                22, 0, 32, 0, 3, 0, 0, 0, 3, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113
            ]
        );
    }

    #[test]
    fn test_vbcable_endpoint_matching_for_180hz_mic_and_legacy() {
        assert!(is_vbcable_endpoint_props(Some("VBAudioVACWDM"), None, None));
        assert!(is_vbcable_endpoint_props(None, Some("CABLE Output"), Some("VB-Audio Virtual Cable")));
        assert!(is_vbcable_endpoint_props(None, Some("180Hz Mic"), Some("180Hz NC")));
        assert!(is_vbcable_endpoint_props(None, Some("180Hz Mic Input"), Some("180Hz NC")));
        assert!(!is_vbcable_endpoint_props(Some("USB\\VID_1234"), Some("Microphone"), Some("USB Audio Device")));
    }

    #[test]
    fn test_embedded_payloads_validity() {
        assert!(APP_EXE.len() > 1_000_000, "180Hz NC embedded exe must be > 1MB (was {} bytes)", APP_EXE.len());
        assert!(WEBVIEW2_LOADER.len() > 50_000, "WebView2Loader.dll must be > 50KB (was {} bytes)", WEBVIEW2_LOADER.len());
        assert!(VBCABLE_ZIP.len() > 500_000, "VB-CABLE driver zip must be > 500KB (was {} bytes)", VBCABLE_ZIP.len());
        assert!(CERT_BYTES.len() > 100, "180Hz NC security cert must be > 100 bytes (was {} bytes)", CERT_BYTES.len());
        // Verify ZIP magic header
        assert_eq!(&VBCABLE_ZIP[0..4], b"PK\x03\x04", "Must be valid ZIP archive");
        // Verify PE MZ magic header for 180Hz-NC.exe and WebView2Loader.dll
        assert_eq!(&APP_EXE[0..2], b"MZ", "Must be valid Windows PE executable");
        assert_eq!(&WEBVIEW2_LOADER[0..2], b"MZ", "Must be valid Windows PE DLL");
    }
}
