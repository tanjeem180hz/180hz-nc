use quietmic_core::audio::echo_doctor::{EchoDoctor, EndpointType};
use quietmic_core::engine::aec::EchoCanceller;
use quietmic_core::engine::pipeline::{AudioPipeline, EngineMode};
use std::f32::consts::PI;
use std::path::Path;

fn write_wav(path: &Path, samples: &[f32], sample_rate: u32) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut writer) = hound::WavWriter::create(path, spec) {
        for &s in samples {
            let clamped = s.clamp(-1.0, 1.0);
            let val = (clamped * 32767.0) as i16;
            let _ = writer.write_sample(val);
        }
        let _ = writer.finalize();
    }
}

fn synthesize_voice(t_start: f32, num_samples: usize, f0: f32, amp: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(num_samples);
    for i in 0..num_samples {
        let t = t_start + (i as f32 / 48000.0);
        let v1 = (2.0 * PI * f0 * t).sin() * 0.50;
        let v2 = (2.0 * PI * (f0 * 2.0) * t).sin() * 0.30;
        let v3 = (2.0 * PI * (f0 * 3.0) * t).sin() * 0.15;
        out.push((v1 + v2 + v3) * amp);
    }
    out
}

#[test]
fn test_discord_screen_share_scenario_headphones_vs_speakers() {
    println!("\n=======================================================");
    println!(">>> RUNNING DISCORD SCREEN SHARE & AEC SCENARIO TEST <<<");
    println!("=======================================================");

    const FRAME_SIZE: usize = 480;
    const NUM_FRAMES: usize = 300; // 3 seconds

    // --- Scenario A: Headphones Detected (Auto-Bypass & Zero Bleed) ---
    {
        let endpoint = EchoDoctor::detect_endpoint_type("Realtek HD Audio (Sennheiser HD650 Headphones)");
        assert_eq!(endpoint, EndpointType::Headphones);
        assert!(!endpoint.aec_recommended(), "Headphones should not require AEC");

        let mut pipeline = AudioPipeline::new(48000, 48000).unwrap();
        pipeline.set_mode(EngineMode::MaxQuality);
        pipeline.set_strength(1.0);
        pipeline.set_aec_enabled(false); // Auto-bypassed

        let mut raw_mic = Vec::with_capacity(NUM_FRAMES * FRAME_SIZE);
        let mut cleaned_out = Vec::with_capacity(NUM_FRAMES * FRAME_SIZE);
        let mut out_chunk = Vec::with_capacity(FRAME_SIZE + 10);

        for f in 0..NUM_FRAMES {
            let t = f as f32 * 0.01;
            // Near-end speaker talking while wearing headphones
            let speech = synthesize_voice(t, FRAME_SIZE, 130.0, 0.35);
            let mic_frame = speech.clone();

            raw_mic.extend_from_slice(&mic_frame);
            pipeline.process_frame_internal(&mic_frame, &mut out_chunk, 0).unwrap();
            cleaned_out.extend_from_slice(&out_chunk);
        }

        let raw_rms = (raw_mic.iter().map(|&x| x * x).sum::<f32>() / raw_mic.len() as f32).sqrt();
        let cleaned_rms = (cleaned_out.iter().map(|&x| x * x).sum::<f32>() / cleaned_out.len() as f32).sqrt();
        let diff_db = (cleaned_rms / (raw_rms + 1e-6)).log10() * 20.0;
        println!("Scenario A (Headphones): Raw RMS: {:.4}, Cleaned RMS: {:.4}, Level Delta: {:.2} dB", raw_rms, cleaned_rms, diff_db);

        assert!(diff_db.abs() < 1.0, "Speech must be preserved transparently through headphones: delta = {:.2} dB", diff_db);

        // Export WAVs
        let base_dirs = [Path::new("ab_samples"), Path::new("../../ab_samples")];
        for base in &base_dirs {
            write_wav(&base.join("discord_headphones_raw.wav"), &raw_mic, 48000);
            write_wav(&base.join("discord_headphones_cleaned.wav"), &cleaned_out, 48000);
        }
    }

    // --- Scenario B: Loudspeakers with Far-End Discord Call Audio (AEC Active) ---
    {
        let endpoint = EchoDoctor::detect_endpoint_type("Realtek High Definition Audio Speakers");
        assert_eq!(endpoint, EndpointType::Speakers);
        assert!(endpoint.aec_recommended(), "Speakers should recommend AEC");

        let mut canceller = EchoCanceller::default_preset();
        canceller.set_enabled(true);
        canceller.set_bulk_delay_samples(0);

        let mut raw_echo = Vec::with_capacity(NUM_FRAMES * FRAME_SIZE);
        let mut cleaned_echo = Vec::with_capacity(NUM_FRAMES * FRAME_SIZE);

        for f in 0..NUM_FRAMES {
            let t = f as f32 * 0.01;
            // Far-end caller talking in Discord (e.g. 210 Hz pitch)
            let far_end = synthesize_voice(t, FRAME_SIZE, 210.0, 0.40);

            // Loudspeaker acoustic bleed into room mic: direct path 0.35 + reflection
            let mut mic_input = vec![0.0f32; FRAME_SIZE];
            for i in 0..FRAME_SIZE {
                mic_input[i] = far_end[i] * 0.35;
            }

            raw_echo.extend_from_slice(&mic_input);

            canceller.feed_reference(&far_end);
            canceller.process_mic_frame(&mut mic_input);

            cleaned_echo.extend_from_slice(&mic_input);
        }

        let raw_rms = (raw_echo.iter().map(|&x| x * x).sum::<f32>() / raw_echo.len() as f32).sqrt();
        let cleaned_rms = (cleaned_echo.iter().map(|&x| x * x).sum::<f32>() / cleaned_echo.len() as f32).sqrt();
        let erle_db = 20.0 * (raw_rms / (cleaned_rms + 1e-6)).log10();
        println!("Scenario B (Loudspeakers): Raw Echo RMS: {:.4}, Cleaned Echo RMS: {:.5}, ERLE: {:.2} dB", raw_rms, cleaned_rms, erle_db);

        assert!(erle_db >= 20.0, "AEC must eliminate speaker echo with at least 20 dB ERLE, got {:.2} dB", erle_db);

        // Export WAVs
        let base_dirs = [Path::new("ab_samples"), Path::new("../../ab_samples")];
        for base in &base_dirs {
            write_wav(&base.join("discord_screen_share_raw.wav"), &raw_echo, 48000);
            write_wav(&base.join("discord_screen_share_cleaned.wav"), &cleaned_echo, 48000);
        }
    }

    // --- Scenario C: Misconfigured Default Playback Device (Virtual Cable) ---
    {
        let report = EchoDoctor::diagnose();
        // The diagnostic structure should always contain Discord tips and step-by-step guidance
        assert!(!report.discord_screen_share_tips.is_empty());
        assert!(!report.plain_explanation.is_empty());
    }
}

#[test]
fn test_discord_krisp_plus_aec3_room_and_double_talk() {
    println!("\n=======================================================");
    println!(">>> RUNNING DISCORD KRISP + AEC3 COMBINED E2E TEST <<<");
    println!("=======================================================");

    const FRAME_SIZE: usize = 480;
    const TOTAL_SECONDS: usize = 4;
    const NUM_FRAMES: usize = TOTAL_SECONDS * 100;
    const TOTAL_SAMPLES: usize = NUM_FRAMES * FRAME_SIZE;

    // 1. Far-end Discord friends talking via loudspeakers (phase-continuous speech harmonics)
    let mut far_end = vec![0.0f32; TOTAL_SAMPLES];
    let mut far_phi = 0.0f32;
    for i in 0..TOTAL_SAMPLES {
        let t = i as f32 / 48000.0;
        let f0 = 155.0 + 12.0 * (2.0 * PI * 1.8 * t).sin();
        far_phi += 2.0 * PI * f0 / 48000.0;
        let env = 0.55 + 0.45 * (2.0 * PI * 2.8 * t).sin();
        let mut v = 0.0f32;
        for h in 1..=8 {
            v += (0.30 / (h as f32).sqrt()) * (h as f32 * far_phi).sin();
        }
        far_end[i] = v * env * 0.35;
    }

    // 2. Near-end user speaking from 2.8s to 3.8s (phase-continuous 12-harmonic vocal speech)
    let mut near_end = vec![0.0f32; TOTAL_SAMPLES];
    let mut near_phi = 0.0f32;
    for i in (280 * FRAME_SIZE)..(380 * FRAME_SIZE) {
        let t = i as f32 / 48000.0;
        let f0 = 135.0 + 8.0 * (2.0 * PI * 1.5 * t).sin();
        near_phi += 2.0 * PI * f0 / 48000.0;
        let env = 0.65 + 0.35 * (2.0 * PI * 3.0 * t).sin();
        let mut v = 0.0f32;
        for h in 1..=12 {
            v += (0.25 / (h as f32).sqrt()) * (h as f32 * near_phi).sin();
        }
        near_end[i] = v * env * 0.40;
    }

    // 3. Physical microphone signal: 35 ms delay + 60 ms multi-reflection room reverb + slight speaker nonlinearity
    let bulk_delay = 1680usize; // 35 ms
    let taps = [(0usize, 0.36f32), (288, 0.18), (960, 0.11), (2160, 0.06), (2880, 0.04)];
    let mut mic_signal = vec![0.0f32; TOTAL_SAMPLES];
    let mut rng = 0x5151_2026_u32;
    for i in 0..TOTAL_SAMPLES {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * 0.0025; // -52 dBFS room fan
        let mut echo = 0.0f32;
        if i >= bulk_delay {
            for &(off, gain) in &taps {
                if i >= bulk_delay + off {
                    echo += far_end[i - bulk_delay - off] * gain;
                }
            }
            // Add realistic 5% nonlinear second/third-order speaker harmonic distortion
            echo += echo * echo * 0.12 + echo.powi(3) * 0.18;
        }
        mic_signal[i] = echo + near_end[i] + noise;
    }

    let mut pipeline = AudioPipeline::new(48000, 48000).expect("failed to init pipeline");
    pipeline.set_mode(EngineMode::MaxQuality);
    pipeline.set_strength(1.0);
    pipeline.set_aec_enabled(true);
    pipeline.set_auto_sensitivity(true);

    let mut out_signal = Vec::with_capacity(TOTAL_SAMPLES);
    for f in 0..NUM_FRAMES {
        let start = f * FRAME_SIZE;
        let end = start + FRAME_SIZE;
        pipeline.feed_aec_reference(&far_end[start..end]);
        let mut out = Vec::with_capacity(FRAME_SIZE);
        let _ = pipeline.process_frame_internal(&mic_signal[start..end], &mut out, 0);
        out_signal.extend_from_slice(&out);
    }

    // Eval 1: Far-end-only Discord speaker echo leakage (1.6s to 2.7s)
    let far_range = (160 * FRAME_SIZE)..(270 * FRAME_SIZE);
    let leak_rms = (out_signal[far_range.clone()].iter().map(|x| x * x).sum::<f32>()
        / far_range.len() as f32)
        .sqrt();
    let leak_dbfs = 20.0 * leak_rms.max(1e-7).log10();

    // Eval 2: Near-end double-talk voice transmission (3.0s to 3.7s)
    let dt_range = (300 * FRAME_SIZE)..(370 * FRAME_SIZE);
    let expected_user_rms = (near_end[dt_range.clone()].iter().map(|x| x * x).sum::<f32>()
        / dt_range.len() as f32)
        .sqrt();
    let actual_dt_rms = (out_signal[dt_range.clone()].iter().map(|x| x * x).sum::<f32>()
        / dt_range.len() as f32)
        .sqrt();
    let dt_delta_db = (20.0 * (actual_dt_rms / expected_user_rms.max(1e-6)).log10()).abs();

    println!(
        "Discord Krisp+AEC3: Far-End Leakage = {:.2} dBFS (spec <= -55.0 dBFS), Double-Talk Delta = {:.2} dB (spec < 3.0 dB)",
        leak_dbfs, dt_delta_db
    );

    assert!(
        leak_dbfs <= -55.0,
        "Speaker echo leaked into Discord MaxQuality pipeline: {:.2} dBFS",
        leak_dbfs
    );
    assert!(
        dt_delta_db < 3.0,
        "User double-talk voice attenuated/distorted in Discord pipeline: {:.2} dB",
        dt_delta_db
    );
}
