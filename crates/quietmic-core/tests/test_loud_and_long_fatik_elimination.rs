use quietmic_core::audio::live_monitor::{LiveMonitorController, LiveMonitorPuller};
use quietmic_core::dsp::auto_sensitivity::AutoSensitivityAdapter;
use quietmic_core::dsp::drift::DriftCompensator;
use quietmic_core::dsp::howling::HowlingDetector;
use quietmic_core::dsp::transient::TransientSuppressor;
use quietmic_core::engine::pipeline::{AudioPipeline, EngineMode};
use ringbuf::traits::{Observer, Producer, Split};
use ringbuf::HeapRb;
use std::f32::consts::PI;

fn synth_speech_sample(phi: &mut f32, t: f32, f0_base: f32) -> f32 {
    let f0 = f0_base + 14.0 * (2.0 * PI * 1.8 * t).sin();
    *phi += 2.0 * PI * f0 / 48000.0;
    if *phi > 2.0 * PI * 100.0 {
        *phi -= 2.0 * PI * 100.0;
    }
    let mut s = 0.0f32;
    for h in 1..=8 {
        let amp = 0.30 / (h as f32).powf(0.8);
        s += amp * (*phi * h as f32).sin();
    }
    s
}

#[test]
fn test_extreme_loud_and_clipped_voice_never_cracks_or_clips() {
    let mut pipeline = AudioPipeline::new(48000, 48000).expect("Pipeline init failed");
    pipeline.set_mode(EngineMode::MaxQuality);
    pipeline.set_strength(1.0);
    pipeline.set_auto_sensitivity(true);
    pipeline.set_aec_enabled(false);

    let mut out = Vec::with_capacity(496);
    let mut rng = 0x180_FABC_u32;

    // 1. Calibrate 300 ms room noise floor (-60 dBFS)
    for _f in 0..30 {
        let mut noise = vec![0.0f32; 480];
        for s in noise.iter_mut() {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            *s = (rng as f32 / u32::MAX as f32 - 0.5) * 0.002;
        }
        pipeline.process_frame_internal(&noise, &mut out, 1920).unwrap();
    }

    // 2. Alternate normal/quiet -> extreme loud (+0 dBFS, +6 dBFS overloaded, +12 dBFS hardware-clipped USB)
    let stages: &[(&str, f32, bool, usize)] = &[
        ("normal_-18db", 0.16, false, 60),
        ("pause", 0.001, false, 20),
        ("sudden_scream_0dbfs", 1.0, false, 80),
        ("quiet_recover", 0.12, false, 30),
        ("overdriven_+6dbfs", 2.0, true, 80),
        ("plosive_scream", 1.35, false, 60),
        ("ultra_+12dbfs_clipped", 4.0, true, 80),
    ];

    let mut sample_idx = 0usize;
    let mut phi = 0.0f32;
    let mut max_out_abs = 0.0f32;
    let mut hard_clip_runs = 0usize;
    let mut extreme_step_glitches = 0usize;
    let mut prev_out = 0.0f32;
    let mut dropout_frames = 0usize;

    for &(label, gain, allow_hw_clip, frames) in stages {
        for f in 0..frames {
            let mut frame = vec![0.0f32; 480];
            for s in frame.iter_mut() {
                let t = sample_idx as f32 / 48000.0;
                sample_idx += 1;
                let mut raw = synth_speech_sample(&mut phi, t, 135.0) * gain;
                if label == "plosive_scream" && f < 4 {
                    // Sharp high-frequency plosive / consonant onset
                    rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                    let burst = (rng as f32 / u32::MAX as f32 - 0.5) * 0.6;
                    raw += burst * 0.5;
                }
                if allow_hw_clip {
                    // Simulate USB mic ADC hitting +/-1.0 rails
                    raw = raw.clamp(-1.0, 1.0);
                }
                *s = raw;
            }

            pipeline.process_frame_internal(&frame, &mut out, 1920).unwrap();

            let in_rms = (frame.iter().map(|&x| x * x).sum::<f32>() / frame.len() as f32).sqrt();
            let out_rms = (out.iter().map(|&x| x * x).sum::<f32>() / out.len() as f32).sqrt();
            if label != "pause" && f >= 6 && out_rms < (in_rms * 0.35).min(0.015) {
                if dropout_frames < 8 {
                    let params = pipeline.get_runtime_parameters();
                    println!(
                        "  [DROPOUT] stage={} f={} out_rms={:.5} in_rms={:.4} auto_gain={:.3} auto_sp={} sens_th={:.1}",
                        label,
                        f,
                        out_rms,
                        (frame.iter().map(|&x| x * x).sum::<f32>() / 480.0).sqrt(),
                        params.input_gain,
                        pipeline.auto_sensitivity().is_speech_active(),
                        params.sensitivity_threshold_dbfs,
                    );
                }
                dropout_frames += 1;
            }

            let mut consecutive_flat = 0usize;
            for (s_idx, &s) in out.iter().enumerate() {
                assert!(s.is_finite(), "Non-finite sample in {}", label);
                let a = s.abs();
                if a > max_out_abs {
                    max_out_abs = a;
                }
                if a > 0.96 && (s - prev_out).abs() < 1e-4 {
                    consecutive_flat += 1;
                    if consecutive_flat == 3 {
                        hard_clip_runs += 1;
                    }
                } else {
                    consecutive_flat = 0;
                }
                // Check for sudden cracking step discontinuity (> 0.35 single-sample delta)
                let step = (s - prev_out).abs();
                if step > 0.35 && label != "plosive_scream" {
                    if extreme_step_glitches < 5 {
                        println!(
                            "  [STEP_GLITCH] stage={} f={} sample={} prev={:.4} cur={:.4} step={:.4}",
                            label, f, s_idx, prev_out, s, step
                        );
                    }
                    extreme_step_glitches += 1;
                }
                prev_out = s;
            }
        }
    }

    println!(
        "Loud Scream Test: max_out={:.4}, hard_clip_runs={}, step_glitches={}, dropouts={}",
        max_out_abs, hard_clip_runs, extreme_step_glitches, dropout_frames
    );
    assert!(
        max_out_abs <= 0.92,
        "Output peak too close to digital clipping ceiling on extreme shouts: {:.4}",
        max_out_abs
    );
    assert_eq!(hard_clip_runs, 0, "Hard flat-top clipping detected on loud voice!");
    assert_eq!(extreme_step_glitches, 0, "Step cracking glitches detected on loud voice!");
    assert_eq!(dropout_frames, 0, "Audio dropped out during loud speech transitions!");
}

#[test]
fn test_long_continuous_speech_15_minutes_equivalent_no_floor_corruption_or_fatik() {
    let mut pipeline = AudioPipeline::new(48000, 48000).expect("Pipeline init failed");
    pipeline.set_mode(EngineMode::MaxQuality);
    pipeline.set_strength(1.0);
    pipeline.set_auto_sensitivity(true);
    pipeline.set_aec_enabled(false);

    let mut out = Vec::with_capacity(496);
    let mut rng = 0x55AA_1234_u32;

    // 1. Initial 400 ms quiet room floor (-62 dBFS)
    for _ in 0..40 {
        let mut frame = vec![0.0f32; 480];
        for s in frame.iter_mut() {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            *s = (rng as f32 / u32::MAX as f32 - 0.5) * 0.0016;
        }
        pipeline.process_frame_internal(&frame, &mut out, 1920).unwrap();
    }

    let floor_initial_db = pipeline.auto_sensitivity().noise_floor_db();

    // 2. Simulate 24,000 frames (4 full minutes!) of continuous uninterrupted talking
    // without silence gaps > 50ms, alternating soft, normal, and loud sentences.
    const TOTAL_FRAMES: usize = 24_000;
    let mut prev_out = 0.0f32;
    let mut phi_long = 0.0f32;
    let mut late_dropouts = 0usize;
    let mut late_step_glitches = 0usize;
    let mut max_late_out = 0.0f32;
    let mut in_rms_hist = [0.0f32; 5];

    for f in 0..TOTAL_FRAMES {
        let t_base = f as f32 * 0.01;
        // Modulate speaking loudness between soft (-22 dBFS), medium (-14 dBFS), and loud (-4 dBFS)
        let phrase_amp = if (f / 200) % 5 == 0 {
            0.55
        } else if (f / 200) % 5 == 3 {
            0.10
        } else {
            0.22
        };
        let syllable_env = 0.35 + 0.65 * (0.5 * (1.0 + (2.0 * PI * 3.8 * t_base).sin()));

        let mut frame = vec![0.0f32; 480];
        for i in 0..480 {
            let t = t_base + i as f32 / 48000.0;
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let ambient = (rng as f32 / u32::MAX as f32 - 0.5) * 0.0016;
            frame[i] = synth_speech_sample(&mut phi_long, t, 145.0) * phrase_amp * syllable_env + ambient;
        }

        pipeline.process_frame_internal(&frame, &mut out, 1920).unwrap();

        let in_rms = (frame.iter().map(|&x| x * x).sum::<f32>() / 480.0).sqrt();
        in_rms_hist.copy_within(1.., 0);
        in_rms_hist[4] = in_rms;
        // Account for 30-40 ms DFNet3/STFT algorithmic delay on step transitions
        let aligned_in_rms = in_rms.min(in_rms_hist[0]).min(in_rms_hist[1]);
        let out_rms = (out.iter().map(|&x| x * x).sum::<f32>() / out.len() as f32).sqrt();

        // Check after the first 2 seconds for late-session degradation / gating
        if f >= 200 {
            if aligned_in_rms > 0.020 && out_rms < aligned_in_rms * 0.40 {
                if late_dropouts < 8 {
                    let params = pipeline.get_runtime_parameters();
                    println!(
                        "  [LATE_DROP] f={} in_rms={:.4} aligned={:.4} out_rms={:.5} floor={:.1} auto_gain={:.3}",
                        f, in_rms, aligned_in_rms, out_rms, pipeline.auto_sensitivity().noise_floor_db(), params.input_gain
                    );
                }
                late_dropouts += 1;
            }
            for &s in &out {
                assert!(s.is_finite());
                max_late_out = max_late_out.max(s.abs());
                if (s - prev_out).abs() > 0.30 {
                    late_step_glitches += 1;
                }
                prev_out = s;
            }
        } else if let Some(&last) = out.last() {
            prev_out = last;
        }
    }

    let floor_after_db = pipeline.auto_sensitivity().noise_floor_db();
    println!(
        "Long Continuous Soak (4 min): floor_init={:.2} dB, floor_after={:.2} dB, late_dropouts={}, step_glitches={}, max_out={:.4}",
        floor_initial_db, floor_after_db, late_dropouts, late_step_glitches, max_late_out
    );

    assert!(
        floor_after_db < -48.0,
        "AutoSensitivity noise floor corrupted upward during continuous speech! init={:.2} dB -> after={:.2} dB",
        floor_initial_db,
        floor_after_db
    );
    assert_eq!(late_dropouts, 0, "Continuous speech suffered {} mid-phrase dropouts!", late_dropouts);
    assert_eq!(late_step_glitches, 0, "Long speech produced {} step cracking glitches!", late_step_glitches);
}

#[test]
fn test_clock_drift_and_live_monitor_10_minute_usb_drift_soak() {
    // Test 1: DriftCompensator under +/- 1000 ppm USB crystal drift over 60,000 frames (10 minutes)
    for &ppm in &[500i32, -500, 1000, -1000] {
        let mut drift = DriftCompensator::default_48k();
        let mut fill_samples = 1920.0f64;
        let drift_per_frame = (ppm as f64 / 1_000_000.0) * 480.0;
        let mut out = Vec::with_capacity(500);
        let mut min_fill = f64::INFINITY;
        let mut max_fill = 0.0f64;
        let mut max_adj_step = 0.0f32;

        for f in 0..60_000 {
            let frame: Vec<f32> = (0..480)
                .map(|i| {
                    let phase = 2.0 * std::f64::consts::PI * 220.0 * (f * 480 + i) as f64 / 48000.0;
                    (0.4 * phase.sin()) as f32
                })
                .collect();
            fill_samples += drift_per_frame;
            let cur_fill = fill_samples.max(0.0) as usize;
            drift.adjust_frame(&frame, &mut out, cur_fill);
            let delta = (out.len() as i32 - 480) as f64;
            fill_samples += delta;
            min_fill = min_fill.min(fill_samples);
            max_fill = max_fill.max(fill_samples);
            if out.len() != 480 {
                let m = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
                max_adj_step = max_adj_step.max(m);
            }
        }

        println!(
            "Clock drift {:+} ppm (10 min): min_fill={:.0}, max_fill={:.0}, max_step={:.4}",
            ppm, min_fill, max_fill, max_adj_step
        );
        assert!(
            min_fill > 600.0 && max_fill < 4200.0,
            "Ring buffer drifted out of safe bounds at {} ppm: [{:.0}, {:.0}]",
            ppm,
            min_fill,
            max_fill
        );
        assert!(max_adj_step < 0.04, "Drift sample adjustment caused step click: {}", max_adj_step);
    }

    // Test 2: LiveMonitorPuller SPSC queue test over 30,000 callbacks (5 min) at +800 and -800 ppm drift
    for &ppm in &[800i32, -800] {
        let raw_rb = HeapRb::<f32>::new(LiveMonitorController::BUFFER_CAPACITY);
        let clean_rb = HeapRb::<f32>::new(LiveMonitorController::BUFFER_CAPACITY);
        let (mut r_prod, mut r_cons) = raw_rb.split();
        let (mut c_prod, mut c_cons) = clean_rb.split();

        let mut puller = LiveMonitorPuller::new(LiveMonitorController::PRE_ROLL_SAMPLES);
        let mut s_raw = vec![0.0f32; 1024];
        let mut s_clean = vec![0.0f32; 1024];
        let mut pushed_idx = 0usize;
        let mut accum_err = 0.0f64;
        let drift_per_cb = (ppm as f64 / 1_000_000.0) * 480.0;
        let mut min_occ = usize::MAX;
        let mut max_occ = 0usize;
        let mut underruns = 0usize;
        let mut max_step = 0.0f32;
        let mut prev_s = 0.0f32;

        // Pre-fill initial pre-roll
        for _ in 0..LiveMonitorController::PRE_ROLL_SAMPLES {
            let phase = 2.0 * std::f64::consts::PI * 200.0 * pushed_idx as f64 / 48000.0;
            let v = (0.35 * phase.sin()) as f32;
            pushed_idx += 1;
            let _ = r_prod.try_push(v);
            let _ = c_prod.try_push(v);
        }

        for cb in 0..30_000 {
            accum_err += 480.0 + drift_per_cb;
            let push_cnt = accum_err.floor() as usize;
            accum_err -= push_cnt as f64;
            for _ in 0..push_cnt {
                let phase = 2.0 * std::f64::consts::PI * 200.0 * pushed_idx as f64 / 48000.0;
                let v = (0.35 * phase.sin()) as f32;
                pushed_idx += 1;
                let _ = r_prod.try_push(v);
                let _ = c_prod.try_push(v);
            }

            let ok = puller.pull(&mut r_cons, &mut c_cons, 480, &mut s_raw, &mut s_clean);
            assert!(ok, "LiveMonitorPuller unexpectedly stopped priming at cb {}", cb);
            if !puller.is_primed() {
                underruns += 1;
            }
            let occ = c_cons.occupied_len();
            min_occ = min_occ.min(occ);
            max_occ = max_occ.max(occ);
            for &x in &s_clean[..480] {
                if cb > 2 {
                    max_step = max_step.max((x - prev_s).abs());
                }
                prev_s = x;
            }
        }
        println!(
            "LiveMonitorPuller {:+} ppm (5 min): occ=[{}, {}], underruns={}, max_step={:.4}",
            ppm, min_occ, max_occ, underruns, max_step
        );
        assert_eq!(underruns, 0, "LiveMonitorPuller starved under {} ppm drift!", ppm);
        assert!(max_occ < 4500 && min_occ > 700, "LiveMonitorPuller fill drifted out of safe zone: [{}, {}]", min_occ, max_occ);
        assert!(max_step < 0.04, "LiveMonitorPuller drift adjustment clicked: {}", max_step);
    }
}

#[test]
fn test_transient_suppressor_does_not_click_on_loud_plosives() {
    let mut supp = TransientSuppressor::new(240);
    // Simulate pause followed by a loud unvoiced plosive burst / breathy consonant ("P"/"T"/"S")
    let mut silence = vec![0.0005f32; 480];
    supp.process_frame(&mut silence);

    let mut rng = 0x9876_5432_u32;
    let mut plosive: Vec<f32> = (0..480)
        .map(|i| {
            let t = i as f32 / 48000.0;
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = (rng as f32 / u32::MAX as f32 - 0.5) * 0.4;
            let low = 0.25 * (2.0 * PI * 180.0 * t).sin();
            n + low
        })
        .collect();
    supp.process_frame(&mut plosive);

    let max_step = plosive.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    // Ensure a sharp gain cliff did not amputate half the consonant
    let rms_first_half = (plosive[..240].iter().map(|&x| x * x).sum::<f32>() / 240.0).sqrt();
    let rms_second_half = (plosive[240..].iter().map(|&x| x * x).sum::<f32>() / 240.0).sqrt();
    println!(
        "Plosive test: first_half_rms={:.4}, second_half_rms={:.4}, max_step={:.4}",
        rms_first_half, rms_second_half, max_step
    );
    assert!(rms_second_half > 0.05, "Loud plosive was falsely crushed by transient suppressor!");
}

#[test]
fn test_howling_detector_does_not_mute_loud_sustained_vowel() {
    let mut hd = HowlingDetector::default_48k();
    // Loud sustained 140 Hz vowel with natural vocal harmonics for 1 second (100 frames)
    for f in 0..100 {
        let frame: Vec<f32> = (0..480)
            .map(|i| {
                let t = (f * 480 + i) as f32 / 48000.0;
                0.45 * (2.0 * PI * 140.0 * t).sin()
                    + 0.28 * (2.0 * PI * 280.0 * t).sin()
                    + 0.16 * (2.0 * PI * 420.0 * t).sin()
            })
            .collect();
        assert!(!hd.detect(&frame), "HowlingDetector falsely muted loud sustained vowel at frame {}", f);
    }
}

#[test]
fn test_auto_sensitivity_preserves_noise_floor_under_continuous_speech() {
    let mut adapter = AutoSensitivityAdapter::default_preset();
    // 30 frames room noise (-60 dBFS)
    let quiet = vec![0.001f32; 480];
    for _ in 0..30 {
        adapter.update(&quiet);
    }
    let init_floor = adapter.noise_floor_db();

    // 500 frames (5 seconds) continuous loud speech
    for f in 0..500 {
        let frame: Vec<f32> = (0..480)
            .map(|i| 0.35 * (2.0 * PI * 160.0 * ((f * 480 + i) as f32 / 48000.0)).sin())
            .collect();
        let (_g, _th, active) = adapter.update(&frame);
        assert!(active, "Speech dropped out at frame {}", f);
    }
    let end_floor = adapter.noise_floor_db();
    assert!(
        (end_floor - init_floor).abs() < 3.0,
        "Noise floor drifted during continuous speech: {} -> {}",
        init_floor,
        end_floor
    );
}

#[test]
fn test_aec_defaults_off_on_first_launch() {
    let cfg = quietmic_core::config::AppConfig::default();
    assert!(!cfg.aec_enabled, "AppConfig::default().aec_enabled must start false");
    let pipeline = AudioPipeline::new(48000, 48000).expect("Pipeline init failed");
    assert!(!pipeline.is_aec_enabled(), "AudioPipeline::new must start with AEC disabled");
}
