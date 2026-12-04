use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

#[test]
fn test_live_wasapi_loopback_probe() {
    let host = cpal::default_host();
    let dev = match host.default_output_device() {
        Some(d) => d,
        None => {
            println!("No default output device available!");
            return;
        }
    };
    let name = dev.name().unwrap_or_else(|_| "Unknown".to_string());
    println!("Testing default output device: {}", name);

    let cfg_res = dev.default_output_config();
    println!("default_output_config result: {:?}", cfg_res);
    let cfg = match cfg_res {
        Ok(c) => c,
        Err(e) => {
            println!("Cannot get default_output_config: {}", e);
            return;
        }
    };

    println!(
        "Config details: sample_rate={}, channels={}, sample_format={:?}",
        cfg.sample_rate().0,
        cfg.channels(),
        cfg.sample_format()
    );

    let stream_res = dev.build_input_stream(
        &cfg.clone().into(),
        move |data: &[f32], _| {
            println!("Received {} loopback samples", data.len());
        },
        move |err| {
            println!("Loopback stream error callback: {}", err);
        },
        None,
    );

    match stream_res {
        Ok(stream) => {
            println!("build_input_stream SUCCESS! Calling play()...");
            match stream.play() {
                Ok(_) => {
                    println!("stream.play() SUCCESS! Waiting 300ms...");
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                Err(e) => {
                    println!("stream.play() FAILED: {}", e);
                }
            }
        }
        Err(e) => {
            println!("build_input_stream FAILED: {}", e);
        }
    }
}

#[test]
#[ignore]
fn probe_virtual_mic_transfer_and_endpoint_volumes() {
    use quietmic_core::audio::device::DeviceManager;
    use quietmic_core::audio::stream::AudioStreamController;
    use quietmic_core::engine::pipeline::{AudioPipeline, EngineMode};
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::Arc;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eAll, eCapture, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        {
            for (label, flow) in [("CAPTURE", eCapture), ("RENDER", eRender)] {
                if let Ok(coll) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) {
                    let cnt = coll.GetCount().unwrap_or(0);
                    println!("=== MMDevice {} ({}) ===", label, cnt);
                    for idx in 0..cnt {
                        if let Ok(dev) = coll.Item(idx) {
                            let id_str = dev
                                .GetId()
                                .map(|p| {
                                    let s = p.to_string().unwrap_or_default();
                                    CoTaskMemFree(Some(p.as_ptr() as *const _));
                                    s
                                })
                                .unwrap_or_default();
                            if let Ok(ep_vol) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                                let muted = ep_vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                                let scalar = ep_vol.GetMasterVolumeLevelScalar().unwrap_or(-1.0);
                                let db = ep_vol.GetMasterVolumeLevel().unwrap_or(-999.0);
                                println!(
                                    "  [{}] id={} -> muted={}, vol_scalar={:.3} ({:.2} dB)",
                                    idx, id_str, muted, scalar, db
                                );
                            }
                        }
                    }
                }
            }
            let _ = enumerator.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE);
        }
        CoUninitialize();
    }

    let dm = DeviceManager::new();
    let vstatus = dm.check_virtual_cable();
    println!("VirtualDeviceStatus: {:?}", vstatus);

    let host = cpal::default_host();
    if let Ok(outs) = host.output_devices() {
        for d in outs {
            let n = d.name().unwrap_or_default();
            let cfg = d.default_output_config();
            println!("CPAL OUT: '{}' -> {:?}", n, cfg);
        }
    }
    if let Ok(ins) = host.input_devices() {
        for d in ins {
            let n = d.name().unwrap_or_default();
            let cfg = d.default_input_config();
            println!("CPAL IN : '{}' -> {:?}", n, cfg);
        }
    }

    // Check WASAPI GetMixFormat & IsFormatSupported on 180Hz Mic and 180Hz Mic Input directly
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        {
            use windows::Win32::Media::Audio::{IAudioClient, AUDCLNT_SHAREMODE_SHARED};
            for (label, flow) in [("CAPTURE", eCapture), ("RENDER", eRender)] {
                if let Ok(coll) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) {
                    for idx in 0..coll.GetCount().unwrap_or(0) {
                        if let Ok(dev) = coll.Item(idx) {
                            let id_str = dev
                                .GetId()
                                .map(|p| {
                                    let s = p.to_string().unwrap_or_default();
                                    CoTaskMemFree(Some(p.as_ptr() as *const _));
                                    s
                                })
                                .unwrap_or_default();
                            if let Ok(ac) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                                if let Ok(mf) = ac.GetMixFormat() {
                                    let w = *mf;
                                    println!(
                                        "IAudioClient {} [{}] MixFormat: tag={}, ch={}, sr={}, bits={}, align={}",
                                        label, id_str, { w.wFormatTag }, { w.nChannels }, { w.nSamplesPerSec }, { w.wBitsPerSample }, { w.nBlockAlign }
                                    );
                                    let mut closest: *mut windows::Win32::Media::Audio::WAVEFORMATEX = std::ptr::null_mut();
                                    let hr_sup = ac.IsFormatSupported(AUDCLNT_SHAREMODE_SHARED, mf, Some(&mut closest));
                                    let hr_init = ac.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, mf, None);
                                    println!(
                                        "  -> IsFormatSupported={:?}, Initialize(shared, flags=0)={:?}",
                                        hr_sup, hr_init
                                    );
                                    if hr_init.is_err() {
                                        // Test with 44100 Hz float AND with AUTOCONVERTPCM on a fresh IAudioClient
                                        if let Ok(ac2) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                                            let mut w44 = *(mf as *const windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE);
                                            w44.Format.nSamplesPerSec = 44100;
                                            w44.Format.nAvgBytesPerSec = 44100 * w44.Format.nBlockAlign as u32;
                                            let hr44 = ac2.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, &w44.Format, None);
                                            println!("  -> Retry 44100Hz flags=0: {:?}", hr44);
                                        }
                                        if let Ok(ac3) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                                            // AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM (0x80000000) | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY (0x08000000)
                                            let hr_ac = ac3.Initialize(AUDCLNT_SHAREMODE_SHARED, 0x8800_0000, 200_000, 0, mf, None);
                                            println!("  -> Retry 48kHz AUTOCONVERTPCM: {:?}", hr_ac);
                                        }
                                        if let Ok(ac4) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                                            let w16 = windows::Win32::Media::Audio::WAVEFORMATEX {
                                                wFormatTag: 1,
                                                nChannels: 2,
                                                nSamplesPerSec: 48000,
                                                nAvgBytesPerSec: 192000,
                                                nBlockAlign: 4,
                                                wBitsPerSample: 16,
                                                cbSize: 0,
                                            };
                                            let hr16 = ac4.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, &w16, None);
                                            println!("  -> Retry 48kHz 16bit PCM flags=0: {:?}", hr16);
                                        }
                                        if let Ok(ac5) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                                            use windows::Win32::Media::Audio::AUDCLNT_SHAREMODE_EXCLUSIVE;
                                            let w16 = windows::Win32::Media::Audio::WAVEFORMATEX {
                                                wFormatTag: 1,
                                                nChannels: 2,
                                                nSamplesPerSec: 48000,
                                                nAvgBytesPerSec: 192000,
                                                nBlockAlign: 4,
                                                wBitsPerSample: 16,
                                                cbSize: 0,
                                            };
                                            let hr_ex16 = ac5.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, 200_000, 0, &w16, None);
                                            println!("  -> Retry EXCLUSIVE 48kHz 16bit PCM: {:?}", hr_ex16);
                                        }
                                        if let Ok(ac5b) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                                            use windows::Win32::Media::Audio::{AUDCLNT_SHAREMODE_EXCLUSIVE, WAVEFORMATEXTENSIBLE};
                                            let mut w24 = WAVEFORMATEXTENSIBLE {
                                                Format: windows::Win32::Media::Audio::WAVEFORMATEX {
                                                    wFormatTag: 0xFFFE,
                                                    nChannels: 2,
                                                    nSamplesPerSec: 48000,
                                                    nAvgBytesPerSec: 288000,
                                                    nBlockAlign: 6,
                                                    wBitsPerSample: 24,
                                                    cbSize: 22,
                                                },
                                                Samples: windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 24 },
                                                dwChannelMask: 3,
                                                SubFormat: windows::core::GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71),
                                            };
                                            let hr_ex24 = ac5b.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, 200_000, 0, &w24.Format, None);
                                            println!("  -> Retry EXCLUSIVE 48kHz 24bit PCM: {:?}", hr_ex24);
                                            let _ = &mut w24;
                                        }
                                        if let Ok(ac6) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                                            use windows::Win32::Media::Audio::{
                                                AudioClientProperties, IAudioClient2, AUDCLNT_STREAMOPTIONS_RAW,
                                                AudioCategory_Communications,
                                            };
                                            use windows::core::Interface;
                                            if let Ok(ac2) = ac6.cast::<IAudioClient2>() {
                                                let props = AudioClientProperties {
                                                    cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                                                    bIsOffload: false.into(),
                                                    eCategory: AudioCategory_Communications,
                                                    Options: AUDCLNT_STREAMOPTIONS_RAW,
                                                };
                                                let _ = ac2.SetClientProperties(&props);
                                            }
                                            let hr_raw = ac6.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, mf, None);
                                            println!("  -> Retry SHARED RAW+Comms MixFormat: {:?}", hr_raw);
                                        }
                                    }
                                    CoTaskMemFree(Some(mf as *const _));
                                    if !closest.is_null() {
                                        CoTaskMemFree(Some(closest as *const _));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        CoUninitialize();
    }

    // Direct loopback transfer test: 180Hz Mic Input (render) -> 180Hz Mic (capture)
    let sink = dm.get_virtual_cable_input().expect("No virtual cable input");
    let sink_cfg = sink.default_output_config().expect("No sink cfg");
    let sink_ch = sink_cfg.channels() as usize;
    let sink_sr = sink_cfg.sample_rate().0;

    let cap = host
        .input_devices()
        .unwrap()
        .find(|d| d.name().map(|n| n.contains("180Hz Mic") && !n.contains("Input")).unwrap_or(false))
        .expect("No 180Hz Mic capture endpoint");
    let cap_cfg = cap.default_input_config().expect("No cap cfg");
    let cap_ch = cap_cfg.channels() as usize;

    let running = Arc::new(AtomicBool::new(true));
    let out_callbacks = Arc::new(AtomicUsize::new(0));
    let in_callbacks = Arc::new(AtomicUsize::new(0));
    let max_in_bits = Arc::new(AtomicU32::new(0));

    let r1 = Arc::clone(&running);
    let oc = Arc::clone(&out_callbacks);
    let mut phase = 0.0f32;
    let out_stream = sink
        .build_output_stream(
            &sink_cfg.into(),
            move |data: &mut [f32], _| {
                oc.fetch_add(1, Ordering::Relaxed);
                if !r1.load(Ordering::Relaxed) {
                    data.fill(0.0);
                    return;
                }
                for frame in data.chunks_exact_mut(sink_ch) {
                    phase += 2.0 * std::f32::consts::PI * 440.0 / sink_sr as f32;
                    if phase > 2.0 * std::f32::consts::PI * 100.0 {
                        phase -= 2.0 * std::f32::consts::PI * 100.0;
                    }
                    let s = 0.25 * phase.sin();
                    for c in frame.iter_mut() {
                        *c = s;
                    }
                }
            },
            |e| println!("SINK ERR: {}", e),
            None,
        )
        .expect("Failed sink build_output_stream");

    let ic = Arc::clone(&in_callbacks);
    let mib = Arc::clone(&max_in_bits);
    let in_stream = cap
        .build_input_stream(
            &cap_cfg.into(),
            move |data: &[f32], _| {
                ic.fetch_add(1, Ordering::Relaxed);
                let mut mx = f32::from_bits(mib.load(Ordering::Relaxed));
                for &s in data.chunks_exact(cap_ch).flatten() {
                    mx = mx.max(s.abs());
                }
                mib.store(mx.to_bits(), Ordering::Relaxed);
            },
            |e| println!("CAP ERR: {}", e),
            None,
        )
        .expect("Failed cap build_input_stream");

    in_stream.play().unwrap();
    out_stream.play().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(800));
    running.store(false, Ordering::Relaxed);
    drop(out_stream);
    drop(in_stream);

    let tone_peak = f32::from_bits(max_in_bits.load(Ordering::Relaxed));
    println!(
        "Direct Cable Tone Test: out_cb={}, in_cb={}, captured_peak={:.5}",
        out_callbacks.load(Ordering::Relaxed),
        in_callbacks.load(Ordering::Relaxed),
        tone_peak
    );
    assert!(
        tone_peak > 0.10,
        "Expected 180Hz Mic to capture >=0.10 amplitude from 180Hz Mic Input, got {}",
        tone_peak
    );

    // Wait for VB-CABLE internal kernel ring buffer to drain completely before testing AudioStreamController
    std::thread::sleep(std::time::Duration::from_millis(250));

    let health = quietmic_core::audio::ensure_virtual_mic_shared_mode_ready();
    println!("VirtualMicHealthReport: {:?}", health);
    assert!(
        health.capture_shared_mode_ok && health.render_shared_mode_ok,
        "Expected virtual mic capture and render Shared Mode to be healthy: {:?}",
        health
    );

    // Also probe full AudioStreamController + live capture from 180Hz Mic
    // Enable comfort_noise + MaxQuality so AudioStreamController always emits a live measurable
    // carrier even in a quiet room, proving end-to-end AudioStreamController -> 180Hz Mic Input -> 180Hz Mic transfer.
    let mut pipe = AudioPipeline::new(48000, 48000).unwrap();
    pipe.set_mode(EngineMode::MaxQuality);
    pipe.set_strength(1.0);
    pipe.set_comfort_noise_enabled(true);
    let mut ctrl = AudioStreamController::start(
        &dm,
        Some("Microphone (USB Audio Device)"),
        Some("Speakers (USB Audio Device)"),
        pipe,
        None,
        None,
    )
    .expect("AudioStreamController::start failed");

    let cap2 = host
        .input_devices()
        .unwrap()
        .find(|d| d.name().map(|n| n.contains("180Hz Mic") && !n.contains("Input")).unwrap_or(false))
        .expect("No 180Hz Mic capture endpoint");
    let cap2_cfg = cap2.default_input_config().expect("No cap2 cfg");
    let cap2_peak_bits = Arc::new(AtomicU32::new(0));
    let cap2_cb = Arc::new(AtomicUsize::new(0));
    let p_ref = Arc::clone(&cap2_peak_bits);
    let c_ref = Arc::clone(&cap2_cb);
    let cap2_stream = cap2
        .build_input_stream(
            &cap2_cfg.into(),
            move |data: &[f32], _| {
                let n = c_ref.fetch_add(1, Ordering::Relaxed);
                // Ignore the very first 10 callbacks so any residual OS mix buffer cannot skew measurement
                if n >= 10 {
                    let mut mx = f32::from_bits(p_ref.load(Ordering::Relaxed));
                    for &s in data {
                        mx = mx.max(s.abs());
                    }
                    p_ref.store(mx.to_bits(), Ordering::Relaxed);
                }
            },
            |e| println!("CAP2 ERR: {}", e),
            None,
        )
        .expect("Failed cap2 build_input_stream");
    cap2_stream.play().unwrap();

    std::thread::sleep(std::time::Duration::from_millis(2000));
    drop(cap2_stream);

    let m = ctrl.metrics();
    let e2e_peak = f32::from_bits(cap2_peak_bits.load(Ordering::Relaxed));
    println!(
        "Pipeline Metrics after 2000ms: rx={}, proc={}, passthru={}, overruns={}, underruns={}, frame_us={}, in_peak={:.1} dB, out_peak={:.1} dB, fallback={}, 180hz_mic_cb={}, 180hz_mic_peak={:.6}",
        m.frames_received.load(Ordering::Relaxed),
        m.frames_processed.load(Ordering::Relaxed),
        m.frames_passthrough.load(Ordering::Relaxed),
        m.overruns.load(Ordering::Relaxed),
        m.underruns.load(Ordering::Relaxed),
        m.frame_time_us.load(Ordering::Relaxed),
        f32::from_bits(m.input_peak_db.load(Ordering::Relaxed)),
        f32::from_bits(m.output_peak_db.load(Ordering::Relaxed)),
        m.fallback_active.load(Ordering::Relaxed),
        cap2_cb.load(Ordering::Relaxed),
        e2e_peak
    );
    assert!(m.frames_received.load(Ordering::Relaxed) > 20);
    assert!(cap2_cb.load(Ordering::Relaxed) > 20);
    assert!(
        e2e_peak > 0.0001,
        "Expected live non-zero audio transferred from AudioStreamController to 180Hz Mic, got {}",
        e2e_peak
    );
    ctrl.stop();
}

#[test]
#[ignore]
fn probe_virtual_mic_latency_ms() {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use quietmic_core::audio::device::DeviceManager;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    let dm = DeviceManager::new();
    let host = cpal::default_host();
    let sink = dm.get_virtual_cable_input().expect("No 180Hz Mic Input");
    let sink_cfg = sink.default_output_config().expect("No sink cfg");
    let sink_ch = sink_cfg.channels() as usize;
    let sink_sr = sink_cfg.sample_rate().0;

    let cap = host
        .input_devices()
        .unwrap()
        .find(|d| d.name().map(|n| n.contains("180Hz Mic") && !n.contains("Input")).unwrap_or(false))
        .expect("No 180Hz Mic");
    let cap_cfg = cap.default_input_config().expect("No cap cfg");
    let cap_ch = cap_cfg.channels() as usize;
    let cap_sr = cap_cfg.sample_rate().0;

    let mic = dm
        .get_input_device(Some("Microphone (USB Audio Device)"))
        .expect("No USB mic");
    let mic_cfg = mic.default_input_config().expect("No mic cfg");
    let mic_ch = mic_cfg.channels() as usize;
    let mic_sr = mic_cfg.sample_rate().0;

    let t0 = Instant::now();
    let pulse_sent = Arc::new(AtomicBool::new(false));
    let pulse_sent_us = Arc::new(AtomicU64::new(0));
    let pulse_recv_us = Arc::new(AtomicU64::new(0));
    let out_frames = Arc::new(AtomicUsize::new(0));
    let cap_frames = Arc::new(AtomicUsize::new(0));
    let mic_frames = Arc::new(AtomicUsize::new(0));

    let ps = Arc::clone(&pulse_sent);
    let psu = Arc::clone(&pulse_sent_us);
    let of = Arc::clone(&out_frames);
    let out_stream = sink
        .build_output_stream(
            &sink_cfg.into(),
            move |data: &mut [f32], _| {
                let n = data.len() / sink_ch;
                of.store(n, Ordering::Relaxed);
                let elapsed_ms = t0.elapsed().as_millis();
                if elapsed_ms >= 300 && !ps.swap(true, Ordering::SeqCst) {
                    psu.store(t0.elapsed().as_micros() as u64, Ordering::SeqCst);
                    for s in data.iter_mut() {
                        *s = 0.5;
                    }
                } else {
                    data.fill(0.0);
                }
            },
            |e| println!("SINK ERR: {}", e),
            None,
        )
        .unwrap();

    let pru = Arc::clone(&pulse_recv_us);
    let cf = Arc::clone(&cap_frames);
    let cap_stream = cap
        .build_input_stream(
            &cap_cfg.into(),
            move |data: &[f32], _| {
                cf.store(data.len() / cap_ch, Ordering::Relaxed);
                if pru.load(Ordering::Relaxed) == 0 {
                    let peak = data.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
                    if peak > 0.1 {
                        let _ = pru.compare_exchange(
                            0,
                            t0.elapsed().as_micros() as u64,
                            Ordering::SeqCst,
                            Ordering::Relaxed,
                        );
                    }
                }
            },
            |e| println!("CAP ERR: {}", e),
            None,
        )
        .unwrap();

    let mf = Arc::clone(&mic_frames);
    let mic_stream = mic
        .build_input_stream(
            &mic_cfg.into(),
            move |data: &[f32], _| {
                mf.store(data.len() / mic_ch, Ordering::Relaxed);
            },
            |e| println!("MIC ERR: {}", e),
            None,
        )
        .unwrap();

    cap_stream.play().unwrap();
    out_stream.play().unwrap();
    mic_stream.play().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(800));
    drop(out_stream);
    drop(cap_stream);
    drop(mic_stream);

    let sent = pulse_sent_us.load(Ordering::Relaxed);
    let recv = pulse_recv_us.load(Ordering::Relaxed);
    let cable_rtt_ms = if recv > sent {
        (recv - sent) as f64 / 1000.0
    } else {
        -1.0
    };
    println!(
        "Callback sizes: mic={} frames ({} Hz, {} ch), sink={} frames ({} Hz, {} ch), cap={} frames ({} Hz, {} ch)",
        mic_frames.load(Ordering::Relaxed),
        mic_sr,
        mic_ch,
        out_frames.load(Ordering::Relaxed),
        sink_sr,
        sink_ch,
        cap_frames.load(Ordering::Relaxed),
        cap_sr,
        cap_ch
    );
    println!(
        "VB-CABLE WASAPI Shared Round-Trip Latency (180Hz Mic Input -> 180Hz Mic): {:.2} ms (sent={} us, recv={} us)",
        cable_rtt_ms, sent, recv
    );
}
