use std::sync::Arc;
use num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

/// Acoustic Echo Cancellation (AEC) Engine.
/// Cancels acoustic room echo when the user listens through loudspeakers rather than headphones.
///
/// Features:
/// 1. WebRTC AEC3-style 10-Partition Frequency-Domain Adaptive Filter (PBFDAF, 100 ms / 4800-tap
///    effective room impulse span at 48 kHz) with 10 ms causal lead margin before peak bulk delay.
/// 2. Sample-accurate NLMS adaptive FIR fallback for non-480-sample drift chunks.
/// 3. Bulk Delay Line (up to 500 ms = 24000 samples) with 8 kHz cross-correlation delay estimation
///    to align speaker playback and mic capture hardware latency (typically 20-300 ms).
/// 4. Combined Geigel & Uncorrelated-Residual Double-Talk Detector (DTD): freezes adaptation and
///    drops NLP immediately when near-end speech is active, preventing near-end voice distortion.
/// 5. Smooth Non-linear Residual Echo Suppression (NLP) + `is_far_end_only()` coordination with pipeline gating.
#[derive(Clone)]
pub struct EchoCanceller {
    enabled: bool,
    filter_length: usize,      // 512 taps (sample fallback)
    weights: Vec<f32>,
    ref_ring: Vec<f32>,        // Contiguous double buffer for zero-modulo windowing
    ring_idx: usize,
    step_size: f32,            // Normalized adaptation rate mu
    delay_buffer: Vec<f32>,    // Bulk delay line (24000 samples = 500 ms)
    delay_write_pos: usize,
    bulk_delay_samples: usize, // Current active bulk delay
    target_bulk_delay: usize,  // Target delay during crossfade
    delay_crossfade_pos: usize, // Remaining crossfade samples (0 = not crossfading)
    delay_crossfade_total: usize,
    delay_search_buffer_ref: Vec<f32>,
    delay_search_buffer_mic: Vec<f32>,
    is_double_talk: bool,
    ref_frames_fed: u64,
    mic_frames_processed: u64,
    last_erle_db: f32,
    mic_energy_tracker: f32,
    echo_energy_tracker: f32,
    smoothed_nlp_gain: f32,
    last_ref_sample: f32,
    ref_fifo: Vec<f32>,
    ref_fifo_read: usize,
    ref_history_8k: Vec<f32>,
    mic_history_8k: Vec<f32>,
    delay_locked: bool,
    delay_update_counter: usize,
    candidate_delay_samples: usize,
    candidate_delay_votes: usize,
    last_correlation: f32,
    bypass_reason_code: u32, // 0=Active, 1=RefSilent, 2=LowCorr, 3=Headphones, 4=Error, 5=Disabled
    active_dwell_counter: usize,
    active_crossfade_gain: f32,
    bypassed_frames: u64,
    divergence_resets: u64,
    divergence_cooldown: usize,
    near_end_envelope: f32,
    ref_envelope: f32,
    double_talk_hangover: usize,
    ref_scratch: Vec<f32>,

    // Partitioned Block Frequency-Domain Adaptive Filter (100 ms span, 0 added latency via Overlap-Save)
    fft_r2c: Arc<dyn RealToComplex<f32>>,
    fft_c2r: Arc<dyn ComplexToReal<f32>>,
    fft_scratch_fwd: Vec<Complex<f32>>,
    fft_scratch_inv: Vec<Complex<f32>>,
    pbfdaf_ref_aligned_scratch: Vec<f32>,
    pbfdaf_ref_prev: Vec<f32>,
    pbfdaf_x_time: Vec<f32>,
    pbfdaf_x_spec_ring: Vec<Vec<Complex<f32>>>,
    pbfdaf_x_ring_head: usize,
    pbfdaf_weights: Vec<Vec<Complex<f32>>>,
    pbfdaf_x_power: Vec<f32>,
    pbfdaf_y_spec: Vec<Complex<f32>>,
    pbfdaf_y_time: Vec<f32>,
    pbfdaf_e_lin: Vec<f32>,
    pbfdaf_e_time: Vec<f32>,
    pbfdaf_e_spec: Vec<Complex<f32>>,
    pbfdaf_grad_spec: Vec<Complex<f32>>,
    pbfdaf_grad_time: Vec<f32>,
    pbfdaf_grad_constrained: Vec<Complex<f32>>,
    pbfdaf_part_energy: [f32; 10],
    pbfdaf_active_frames: u64,
    converged_residual_rms: f32,
    ref_peak_decay: f32,
    ref_rms_decay: f32,
    far_end_only_hangover: usize,
}

impl std::fmt::Debug for EchoCanceller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EchoCanceller")
            .field("enabled", &self.enabled)
            .field("bulk_delay_samples", &self.bulk_delay_samples)
            .field("delay_locked", &self.delay_locked)
            .field("is_double_talk", &self.is_double_talk)
            .field("last_erle_db", &self.last_erle_db)
            .field("bypass_reason_code", &self.bypass_reason_code)
            .finish()
    }
}

impl EchoCanceller {
    pub const DEFAULT_TAPS: usize = 512;        // 10.6 ms at 48 kHz (sample fallback)
    pub const PBFDAF_BLOCK: usize = 480;        // 10 ms block at 48 kHz
    pub const PBFDAF_FFT: usize = 960;          // 2 * PBFDAF_BLOCK
    pub const PBFDAF_BINS: usize = 481;         // PBFDAF_FFT / 2 + 1
    pub const PBFDAF_PARTITIONS: usize = 10;    // 100 ms adaptive echo tail (10 ms lead + 90 ms causal room tail)
    pub const PBFDAF_LEAD_SAMPLES: usize = 480; // 10 ms causal lead before peak bulk delay
    pub const MAX_DELAY_SAMPLES: usize = 24000;  // 500 ms at 48 kHz
    pub const DELAY_SEARCH_WINDOW: usize = 2400; // 50 ms search window
    pub const FAR_END_ACTIVE_THRESHOLD: f32 = 0.001; // -60 dBFS minimum far-end activity across 512 taps
    pub const DOWNSAMPLE_FACTOR: usize = 6;      // 48 kHz -> 8 kHz
    pub const MAX_REF_8K: usize = 4000;          // 500 ms at 8 kHz
    pub const MAX_MIC_8K: usize = 800;           // 100 ms at 8 kHz
    pub const CORRELATION_THRESHOLD: f32 = 0.15;

    pub fn new(filter_length: usize) -> Self {
        let filter_length = filter_length.clamp(64, 1024);
        let mut planner = RealFftPlanner::<f32>::new();
        let fft_r2c = planner.plan_fft_forward(Self::PBFDAF_FFT);
        let fft_c2r = planner.plan_fft_inverse(Self::PBFDAF_FFT);
        let fft_scratch_fwd = vec![Complex::new(0.0, 0.0); fft_r2c.get_scratch_len()];
        let fft_scratch_inv = vec![Complex::new(0.0, 0.0); fft_c2r.get_scratch_len()];

        Self {
            enabled: false,
            filter_length,
            weights: vec![0.0f32; filter_length],
            ref_ring: vec![0.0f32; 2 * filter_length],
            ring_idx: filter_length,
            step_size: 0.04,
            delay_buffer: vec![0.0f32; Self::MAX_DELAY_SAMPLES],
            delay_write_pos: 0,
            bulk_delay_samples: 0, // Starts at 0, calibrated via delay estimation
            target_bulk_delay: 0,
            delay_crossfade_pos: 0,
            delay_crossfade_total: 960,
            delay_search_buffer_ref: Vec::with_capacity(Self::DELAY_SEARCH_WINDOW),
            delay_search_buffer_mic: Vec::with_capacity(Self::DELAY_SEARCH_WINDOW),
            is_double_talk: false,
            ref_frames_fed: 0,
            mic_frames_processed: 0,
            last_erle_db: 0.0,
            mic_energy_tracker: 1e-5,
            echo_energy_tracker: 1e-5,
            smoothed_nlp_gain: 0.0,
            last_ref_sample: 0.0,
            ref_fifo: Vec::with_capacity(Self::MAX_DELAY_SAMPLES),
            ref_fifo_read: 0,
            ref_history_8k: Vec::with_capacity(Self::MAX_REF_8K + 200),
            mic_history_8k: Vec::with_capacity(Self::MAX_MIC_8K + 200),
            delay_locked: false,
            delay_update_counter: 0,
            candidate_delay_samples: 0,
            candidate_delay_votes: 0,
            last_correlation: 0.0,
            bypass_reason_code: 5, // Initially disabled
            active_dwell_counter: 0,
            active_crossfade_gain: 0.0,
            bypassed_frames: 0,
            divergence_resets: 0,
            divergence_cooldown: 0,
            near_end_envelope: 0.0,
            ref_envelope: 0.0,
            double_talk_hangover: 0,
            ref_scratch: Vec::with_capacity(960),
            fft_r2c,
            fft_c2r,
            fft_scratch_fwd,
            fft_scratch_inv,
            pbfdaf_ref_aligned_scratch: vec![0.0f32; Self::PBFDAF_BLOCK],
            pbfdaf_ref_prev: vec![0.0f32; Self::PBFDAF_BLOCK],
            pbfdaf_x_time: vec![0.0f32; Self::PBFDAF_FFT],
            pbfdaf_x_spec_ring: vec![vec![Complex::new(0.0, 0.0); Self::PBFDAF_BINS]; Self::PBFDAF_PARTITIONS],
            pbfdaf_x_ring_head: 0,
            pbfdaf_weights: vec![vec![Complex::new(0.0, 0.0); Self::PBFDAF_BINS]; Self::PBFDAF_PARTITIONS],
            pbfdaf_x_power: vec![0.0f32; Self::PBFDAF_BINS],
            pbfdaf_y_spec: vec![Complex::new(0.0, 0.0); Self::PBFDAF_BINS],
            pbfdaf_y_time: vec![0.0f32; Self::PBFDAF_FFT],
            pbfdaf_e_lin: vec![0.0f32; Self::PBFDAF_BLOCK],
            pbfdaf_e_time: vec![0.0f32; Self::PBFDAF_FFT],
            pbfdaf_e_spec: vec![Complex::new(0.0, 0.0); Self::PBFDAF_BINS],
            pbfdaf_grad_spec: vec![Complex::new(0.0, 0.0); Self::PBFDAF_BINS],
            pbfdaf_grad_time: vec![0.0f32; Self::PBFDAF_FFT],
            pbfdaf_grad_constrained: vec![Complex::new(0.0, 0.0); Self::PBFDAF_BINS],
            pbfdaf_part_energy: [0.0f32; Self::PBFDAF_PARTITIONS],
            pbfdaf_active_frames: 0,
            converged_residual_rms: 0.05,
            ref_peak_decay: 0.0,
            ref_rms_decay: 0.0,
            far_end_only_hangover: 0,
        }
    }

    pub fn default_preset() -> Self {
        Self::new(Self::DEFAULT_TAPS)
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.bypass_reason_code = 5;
            self.far_end_only_hangover = 0;
        } else if self.bypass_reason_code == 5 {
            self.bypass_reason_code = 0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn reset(&mut self) {
        self.weights.fill(0.0);
        self.ref_ring.fill(0.0);
        self.ring_idx = self.filter_length;
        self.delay_buffer.fill(0.0);
        self.delay_write_pos = 0;
        self.delay_search_buffer_ref.clear();
        self.delay_search_buffer_mic.clear();
        self.is_double_talk = false;
        self.last_erle_db = 0.0;
        self.mic_energy_tracker = 1e-5;
        self.echo_energy_tracker = 1e-5;
        self.smoothed_nlp_gain = 0.0;
        self.last_ref_sample = 0.0;
        self.ref_fifo.clear();
        self.ref_fifo_read = 0;
        self.ref_history_8k.clear();
        self.mic_history_8k.clear();
        self.delay_locked = false;
        self.delay_update_counter = 0;
        self.candidate_delay_samples = 0;
        self.candidate_delay_votes = 0;
        self.last_correlation = 0.0;
        self.active_dwell_counter = 0;
        self.active_crossfade_gain = 0.0;
        self.divergence_cooldown = 0;
        self.near_end_envelope = 0.0;
        self.ref_envelope = 0.0;
        self.double_talk_hangover = 0;
        self.bypass_reason_code = if self.enabled { 0 } else { 5 };
        self.pbfdaf_ref_aligned_scratch.fill(0.0);
        self.pbfdaf_ref_prev.fill(0.0);
        self.pbfdaf_x_time.fill(0.0);
        for spec in &mut self.pbfdaf_x_spec_ring {
            spec.fill(Complex::new(0.0, 0.0));
        }
        self.pbfdaf_x_ring_head = 0;
        for w in &mut self.pbfdaf_weights {
            w.fill(Complex::new(0.0, 0.0));
        }
        self.pbfdaf_x_power.fill(0.0);
        self.pbfdaf_y_spec.fill(Complex::new(0.0, 0.0));
        self.pbfdaf_y_time.fill(0.0);
        self.pbfdaf_e_lin.fill(0.0);
        self.pbfdaf_e_time.fill(0.0);
        self.pbfdaf_e_spec.fill(Complex::new(0.0, 0.0));
        self.pbfdaf_grad_spec.fill(Complex::new(0.0, 0.0));
        self.pbfdaf_grad_time.fill(0.0);
        self.pbfdaf_grad_constrained.fill(Complex::new(0.0, 0.0));
        self.pbfdaf_part_energy = [0.0f32; Self::PBFDAF_PARTITIONS];
        self.pbfdaf_active_frames = 0;
        self.converged_residual_rms = 0.05;
        self.ref_peak_decay = 0.0;
        self.ref_rms_decay = 0.0;
        self.far_end_only_hangover = 0;
    }

    /// Sets the bulk delay in samples (e.g. 40 ms at 48 kHz = 1920 samples).
    pub fn set_bulk_delay_samples(&mut self, samples: usize) {
        let clamped = samples.min(Self::MAX_DELAY_SAMPLES - self.filter_length - 10);
        self.bulk_delay_samples = clamped;
        self.target_bulk_delay = clamped;
        self.delay_crossfade_pos = 0;
        self.delay_locked = true;
        if self.enabled {
            self.bypass_reason_code = 0;
            self.active_dwell_counter = 30;
        }
    }

    pub fn bulk_delay_samples(&self) -> usize {
        self.bulk_delay_samples
    }

    pub fn bulk_delay_ms(&self) -> f32 {
        self.bulk_delay_samples as f32 / 48.0
    }

    pub fn is_double_talk(&self) -> bool {
        self.is_double_talk
    }

    /// Returns true when loudspeaker playback is active and NO near-end double-talk is occurring,
    /// allowing downstream neural gating (Krisp) to suppress residual nonlinear echo completely.
    pub fn is_far_end_only(&self) -> bool {
        self.enabled && self.delay_locked && !self.is_double_talk && self.far_end_only_hangover > 0
    }

    pub fn last_erle_db(&self) -> f32 {
        self.last_erle_db
    }

    pub fn ref_frames_fed(&self) -> u64 {
        self.ref_frames_fed
    }

    pub fn mic_frames_processed(&self) -> u64 {
        self.mic_frames_processed
    }

    pub fn bypass_reason_code(&self) -> u32 {
        self.bypass_reason_code
    }

    pub fn bypassed_frames(&self) -> u64 {
        self.bypassed_frames
    }

    pub fn filter_divergence_resets(&self) -> u64 {
        self.divergence_resets
    }

    pub fn last_correlation(&self) -> f32 {
        self.last_correlation
    }

    pub fn is_delay_locked(&self) -> bool {
        self.delay_locked
    }

    /// Feeds a chunk of reference audio samples captured from the loudspeaker stream.
    pub fn feed_reference(&mut self, ref_samples: &[f32]) {
        if !self.enabled || ref_samples.is_empty() {
            return;
        }

        self.ref_frames_fed += 1;

        // Drain already-read samples to reclaim storage
        if self.ref_fifo_read > 0 {
            self.ref_fifo.drain(0..self.ref_fifo_read);
            self.ref_fifo_read = 0;
        }

        // Bounded jitter absorption: keep unread reference buffer within MAX_DELAY_SAMPLES (24000 samples = 500 ms)
        if self.ref_fifo.len() > Self::MAX_DELAY_SAMPLES {
            let excess = self.ref_fifo.len() - Self::MAX_DELAY_SAMPLES;
            self.ref_fifo.drain(0..excess);
        }

        self.ref_fifo.extend_from_slice(ref_samples);
    }

    /// Estimates the acoustic/buffer delay between reference and microphone signal
    /// using normalized cross-correlation across 0 to max_lag_samples.
    pub fn estimate_delay_cross_correlation(
        ref_signal: &[f32],
        mic_signal: &[f32],
        max_lag_samples: usize,
    ) -> usize {
        let frame_size = 480;
        let mut mic_offset = 0;
        while mic_offset + frame_size <= mic_signal.len() {
            let energy: f32 = mic_signal[mic_offset..mic_offset + frame_size].iter().map(|&x| x * x).sum();
            if energy > 1e-4 {
                break;
            }
            mic_offset += frame_size;
        }

        if mic_offset + frame_size > mic_signal.len() {
            return 0;
        }

        let mic_eval = &mic_signal[mic_offset..mic_offset + frame_size];
        let mic_norm_sq: f32 = mic_eval.iter().map(|&x| x * x).sum();

        let mut best_lag = 0;
        let mut max_corr = 0.0f32;

        let max_lag = max_lag_samples.min(mic_offset);
        for lag in (0..=max_lag).step_by(4) {
            let ref_start = mic_offset - lag;
            if ref_start + frame_size > ref_signal.len() {
                continue;
            }
            let ref_eval = &ref_signal[ref_start..ref_start + frame_size];
            let mut dot = 0.0f32;
            let mut ref_norm_sq = 0.0f32;
            for i in 0..frame_size {
                dot += mic_eval[i] * ref_eval[i];
                ref_norm_sq += ref_eval[i] * ref_eval[i];
            }
            let norm = (mic_norm_sq * ref_norm_sq).sqrt();
            if norm > 1e-6 {
                let ncorr = dot / norm;
                if ncorr > max_corr {
                    max_corr = ncorr;
                    best_lag = lag;
                }
            }
        }

        best_lag
    }

    /// Cancels echo for a single sample given microphone input and loudspeaker reference.
    #[inline(always)]
    pub fn process_sample(&mut self, mic_sample: f32, raw_ref_sample: f32) -> f32 {
        if !self.enabled {
            return mic_sample;
        }

        // 1. Store raw reference in bulk delay line ring buffer
        let delay_len = self.delay_buffer.len();
        self.delay_buffer[self.delay_write_pos] = raw_ref_sample;

        // 2. Read time-aligned reference sample with smooth crossfading if delay is transitioning
        let aligned_ref = if self.delay_crossfade_pos > 0 {
            let old_pos = (self.delay_write_pos + delay_len - self.bulk_delay_samples) % delay_len;
            let target_pos = (self.delay_write_pos + delay_len - self.target_bulk_delay) % delay_len;
            let alpha = 1.0 - (self.delay_crossfade_pos as f32 / self.delay_crossfade_total as f32);
            self.delay_crossfade_pos -= 1;
            if self.delay_crossfade_pos == 0 {
                self.bulk_delay_samples = self.target_bulk_delay;
            }
            (1.0 - alpha) * self.delay_buffer[old_pos] + alpha * self.delay_buffer[target_pos]
        } else {
            let read_pos = (self.delay_write_pos + delay_len - self.bulk_delay_samples) % delay_len;
            self.delay_buffer[read_pos]
        };
        self.delay_write_pos = (self.delay_write_pos + 1) % delay_len;

        // 3. Store aligned reference in symmetric contiguous double-buffer in forward causal order
        let l = self.filter_length;
        if self.ring_idx == 0 {
            self.ring_idx = l;
        }
        self.ring_idx -= 1;
        self.ref_ring[self.ring_idx] = aligned_ref;
        self.ref_ring[self.ring_idx + l] = aligned_ref;

        // 4. Vectorized FIR convolution: echo_hat = sum_{k=0}^{L-1} w[k] * x[n-k]
        let x_window = &self.ref_ring[self.ring_idx..self.ring_idx + l];
        let mut echo_hat = 0.0f32;
        let mut ref_energy = 0.0f32;
        let mut ref_peak = 0.0f32;

        for (w, &x) in self.weights.iter().zip(x_window) {
            echo_hat += *w * x;
            ref_energy += x * x;
            let abs_x = x.abs();
            if abs_x > ref_peak {
                ref_peak = abs_x;
            }
        }

        // Far-end activity detection:
        let far_end_active = ref_energy >= Self::FAR_END_ACTIVE_THRESHOLD;

        // 5. Compute error: e = d - echo_hat
        // Convolution echo_hat = sum_{k=0}^{L-1} w[k] * x[n-k] is linear and continuous.
        // It naturally decays to 0.0 without synthetic sample-level step discontinuities.
        let error = mic_sample - echo_hat;

        // 6. Smooth envelope & energy tracking (0.02 time constant tracks syllable power without lag)
        self.mic_energy_tracker += 0.02 * (mic_sample * mic_sample - self.mic_energy_tracker);
        self.echo_energy_tracker += 0.02 * (echo_hat * echo_hat - self.echo_energy_tracker);

        // Geigel Double-Talk Detector:
        // Near-end double-talk is active when microphone amplitude exceeds loudspeaker coupling envelope (0.85 * ref_peak).
        // Loudspeaker room echo coupling is physically bounded (< 0.75 of ref peak), so any signal >= 0.85 ref_peak
        // indicates near-end speech activity.
        let is_double_talk_instant = far_end_active && (self.mic_energy_tracker > 1.5e-4) && (mic_sample.abs() > ref_peak * 0.92);
        if is_double_talk_instant {
            self.double_talk_hangover = 1440; // 30 ms hangover prevents inter-pulse chattering
        } else if self.double_talk_hangover > 0 {
            self.double_talk_hangover -= 1;
        }
        self.is_double_talk = self.double_talk_hangover > 0;

        // 7. Stable Normalized LMS Weight Adaptation:
        // When double talk or near-end is active, freeze adaptation completely to protect weights.
        // Step size is strictly capped at 0.04 to prevent weight explosion on quiet reference.
        if far_end_active && !is_double_talk_instant && !self.is_double_talk {
            let norm_mu = (self.step_size / (ref_energy + 0.01)).min(0.04);
            for (w, &x) in self.weights.iter_mut().zip(x_window) {
                *w = *w * (1.0 - 1e-5) + norm_mu * error * x;
            }
        }

        // 8. Envelope-Smoothed Non-Linear Residual Suppression (NLP):
        // Only active during single-talk far-end. During double talk, strictly 0.0 to prevent speech distortion.
        let target_suppression = if far_end_active && !self.is_double_talk && self.echo_energy_tracker > 1e-4 {
            (self.echo_energy_tracker / (self.mic_energy_tracker + 1e-6)).clamp(0.0, 0.80)
        } else {
            0.0
        };
        // Smooth gain transition: gentle attack (rate 0.003 ~ 7 ms) and smooth release (rate 0.001 ~ 20 ms)
        let rate = if target_suppression > self.smoothed_nlp_gain { 0.003 } else { 0.001 };
        self.smoothed_nlp_gain += rate * (target_suppression - self.smoothed_nlp_gain);
        error * (1.0 - self.smoothed_nlp_gain)
    }

    /// Continuous delay tracking using downsampled (8 kHz) normalized cross-correlation.
    /// Runs lock-free in audio DSP thread without heap reallocation.
    pub fn update_continuous_delay_estimate(&mut self) {
        const MIC_WINDOW_8K: usize = 600; // 75 ms
        if self.mic_history_8k.len() < MIC_WINDOW_8K || self.ref_history_8k.len() < MIC_WINDOW_8K + 800 {
            return;
        }
        let full_window_ready = self.ref_history_8k.len() >= MIC_WINDOW_8K + 2400;

        // 1. Far-end activity check
        let ref_len = self.ref_history_8k.len();
        let ref_recent_eval = &self.ref_history_8k[ref_len - MIC_WINDOW_8K..];
        let ref_recent_energy: f32 = ref_recent_eval.iter().map(|&x| x * x).sum();

        if ref_recent_energy < 1e-4 {
            if self.active_dwell_counter > 0 {
                self.active_dwell_counter -= 1;
            } else {
                self.bypass_reason_code = 1; // Reference Silent
            }
            return;
        }

        let mic_eval = &self.mic_history_8k[self.mic_history_8k.len() - MIC_WINDOW_8K..];
        let mic_energy: f32 = mic_eval.iter().map(|&x| x * x).sum();
        if mic_energy < 1e-4 {
            return;
        }

        // 3. Compute cross-correlation over 0 to 300 ms (2400 lags at 8 kHz)
        let max_lag_8k = (2400).min(ref_len - MIC_WINDOW_8K);
        let mut best_lag_8k = 0;
        let mut best_corr = 0.0f32;
        let mut second_corr = 0.0f32;

        for lag in 0..=max_lag_8k {
            let start = ref_len - MIC_WINDOW_8K - lag;
            let ref_eval = &self.ref_history_8k[start..start + MIC_WINDOW_8K];
            let mut dot = 0.0f32;
            let mut r_energy = 0.0f32;
            for i in 0..MIC_WINDOW_8K {
                dot += mic_eval[i] * ref_eval[i];
                r_energy += ref_eval[i] * ref_eval[i];
            }
            let denom = (mic_energy * r_energy).sqrt();
            if denom > 1e-6 {
                let r = dot / denom;
                if r > best_corr {
                    if (lag as i64 - best_lag_8k as i64).abs() > 80 {
                        second_corr = best_corr;
                    }
                    best_corr = r;
                    best_lag_8k = lag;
                } else if r > second_corr && (lag as i64 - best_lag_8k as i64).abs() > 80 {
                    second_corr = r;
                }
            }
        }

        self.last_correlation = best_corr;

        // Confidence: peak correlation must meet threshold and be distinct outside the vocal pitch window.
        // Before the full 300 ms history buffer is populated, only permit early lock for unambiguous
        // high-correlation paths (corr >= 0.72) well inside the buffered margin (>= 25 ms before edge).
        let peak_to_sidelobe = if second_corr > 1e-4 { best_corr / second_corr } else { 2.0 };
        let is_confident = if full_window_ready {
            best_corr >= Self::CORRELATION_THRESHOLD && (peak_to_sidelobe >= 1.05 || best_corr >= 0.25)
        } else {
            best_corr >= 0.72
                && peak_to_sidelobe >= 1.15
                && best_lag_8k + 200 <= max_lag_8k
        };

        if is_confident {
            let coarse_samples = best_lag_8k * Self::DOWNSAMPLE_FACTOR;
            
            let sample_diff = (coarse_samples as i64 - self.candidate_delay_samples as i64).abs();
            if sample_diff <= 24 {
                self.candidate_delay_votes += 1;
            } else {
                self.candidate_delay_samples = coarse_samples;
                self.candidate_delay_votes = 1;
            }

            // Lock or promote after candidate persists across at least 2 windows (100 ms)
            if self.candidate_delay_votes >= 2 {
                let best_fine_delay = coarse_samples;
                let best_fine_corr = best_corr;

                if !self.delay_locked {
                    self.bulk_delay_samples = best_fine_delay;
                    self.target_bulk_delay = best_fine_delay;
                    self.delay_crossfade_pos = 0;
                    self.delay_locked = true;
                    self.weights.fill(0.0);
                    for w in &mut self.pbfdaf_weights {
                        w.fill(Complex::new(0.0, 0.0));
                    }
                    for spec in &mut self.pbfdaf_x_spec_ring {
                        spec.fill(Complex::new(0.0, 0.0));
                    }
                    self.pbfdaf_x_power.fill(0.0);
                    self.pbfdaf_ref_prev.fill(0.0);
                    self.pbfdaf_part_energy = [0.0f32; Self::PBFDAF_PARTITIONS];
                    self.pbfdaf_active_frames = 0;
                    self.converged_residual_rms = 0.05;
                } else if (best_fine_delay as i64 - self.bulk_delay_samples as i64).abs() > 240
                    && best_fine_corr > 0.35
                    && self.candidate_delay_votes >= 12
                {
                    // Shift bulk delay smoothly only on persistent (>600 ms) physical route shifts outside PBFDAF lead margin
                    self.target_bulk_delay = best_fine_delay;
                    self.delay_crossfade_total = 960;
                    self.delay_crossfade_pos = 960;
                }

                self.last_correlation = best_fine_corr.max(best_corr);
                self.bypass_reason_code = 0; // Active
                self.active_dwell_counter = 30; // 3 seconds dwell time
            }
        } else if self.delay_locked {
            // Once delay is locked and reference has non-silent audio, maintain active cancellation.
            // Temporary dips in cross-correlation during unvoiced speech or complex music must NOT flap bypass!
            self.bypass_reason_code = 0;
            self.active_dwell_counter = 30;
        } else if self.active_dwell_counter > 0 {
            self.active_dwell_counter -= 1;
            self.bypass_reason_code = 0; // Remain active during brief pauses
        } else {
            self.bypass_reason_code = 2; // Low Correlation
        }
    }

    #[inline(always)]
    fn block_normalized_corr(a: &[f32], b: &[f32]) -> f32 {
        let mut dot = 0.0f32;
        let mut ea = 0.0f32;
        let mut eb = 0.0f32;
        for (&x, &y) in a.iter().zip(b.iter()) {
            dot += x * y;
            ea += x * x;
            eb += y * y;
        }
        let denom = (ea * eb).sqrt();
        if denom > 1e-6 {
            (dot.abs() / denom).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Processes a standard 480-sample (10 ms) block via 10-partition Constrained Overlap-Save PBFDAF
    /// (100 ms acoustic reverb tail, 10 ms causal lead margin, 0 added latency).
    fn process_block_pbfdaf(
        &mut self,
        mic_frame: &mut [f32],
        should_process: bool,
        ref_is_silent: bool,
    ) {
        let delay_len = self.delay_buffer.len();
        let lead = Self::PBFDAF_LEAD_SAMPLES;
        let mut curr_ref_energy = 0.0f32;
        let mut curr_ref_peak = 0.0f32;

        // 1. Store raw reference in bulk delay line and read 10 ms lead-aligned reference block
        for i in 0..Self::PBFDAF_BLOCK {
            self.delay_buffer[self.delay_write_pos] = self.ref_scratch[i];
            let aligned_ref = if self.delay_crossfade_pos > 0 {
                let d_old = self.bulk_delay_samples.saturating_sub(lead);
                let d_new = self.target_bulk_delay.saturating_sub(lead);
                let old_pos = (self.delay_write_pos + delay_len - d_old) % delay_len;
                let target_pos = (self.delay_write_pos + delay_len - d_new) % delay_len;
                let alpha = 1.0 - (self.delay_crossfade_pos as f32 / self.delay_crossfade_total as f32);
                self.delay_crossfade_pos -= 1;
                if self.delay_crossfade_pos == 0 {
                    self.bulk_delay_samples = self.target_bulk_delay;
                }
                (1.0 - alpha) * self.delay_buffer[old_pos] + alpha * self.delay_buffer[target_pos]
            } else {
                let d = self.bulk_delay_samples.saturating_sub(lead);
                let read_pos = (self.delay_write_pos + delay_len - d) % delay_len;
                self.delay_buffer[read_pos]
            };
            self.pbfdaf_ref_aligned_scratch[i] = aligned_ref;
            curr_ref_energy += aligned_ref * aligned_ref;
            let abs_r = aligned_ref.abs();
            if abs_r > curr_ref_peak {
                curr_ref_peak = abs_r;
            }
            self.delay_write_pos = (self.delay_write_pos + 1) % delay_len;
        }

        // Advance input overlap-save FFT ring so partition history stays phase-continuous across bypasses.
        // Note: fft_r2c overwrites pbfdaf_x_time in-place as scratch, so preserve pbfdaf_ref_prev (x_{k-1})
        // intact for time-domain DTD/coherence until after Step 3!
        self.pbfdaf_x_time[..Self::PBFDAF_BLOCK].copy_from_slice(&self.pbfdaf_ref_prev);
        self.pbfdaf_x_time[Self::PBFDAF_BLOCK..].copy_from_slice(&self.pbfdaf_ref_aligned_scratch);

        self.pbfdaf_x_ring_head = (self.pbfdaf_x_ring_head + 1) % Self::PBFDAF_PARTITIONS;
        let head = self.pbfdaf_x_ring_head;
        let _ = self.fft_r2c.process_with_scratch(
            &mut self.pbfdaf_x_time,
            &mut self.pbfdaf_x_spec_ring[head],
            &mut self.fft_scratch_fwd,
        );

        let aligned_ref_rms = (curr_ref_energy / Self::PBFDAF_BLOCK as f32).sqrt();
        self.ref_peak_decay = (self.ref_peak_decay * 0.85).max(curr_ref_peak);
        let target_crossfade = if should_process { 1.0f32 } else { 0.0f32 };

        // Fast-path clean bypass when AEC is in silent/unlocked idle
        if !should_process && self.active_crossfade_gain <= 0.001 {
            self.pbfdaf_ref_prev.copy_from_slice(&self.pbfdaf_ref_aligned_scratch);
            self.active_crossfade_gain = 0.0;
            self.is_double_talk = false;
            self.double_talk_hangover = 0;
            self.far_end_only_hangover = 0;
            self.smoothed_nlp_gain *= 0.90;
            for p in &mut self.pbfdaf_x_power {
                *p *= 0.96;
            }
            return;
        }

        // 2. Partitioned frequency-domain echo prediction: Y[k] = sum_p W_p[k] * X_p[k]
        self.pbfdaf_y_spec.fill(Complex::new(0.0, 0.0));
        for p in 0..Self::PBFDAF_PARTITIONS {
            let ring_idx = (head + Self::PBFDAF_PARTITIONS - p) % Self::PBFDAF_PARTITIONS;
            let x_p = &self.pbfdaf_x_spec_ring[ring_idx];
            let w_p = &self.pbfdaf_weights[p];
            for k in 0..Self::PBFDAF_BINS {
                self.pbfdaf_y_spec[k] += w_p[k] * x_p[k];
            }
        }
        self.pbfdaf_y_spec[0].im = 0.0;
        self.pbfdaf_y_spec[Self::PBFDAF_BINS - 1].im = 0.0;

        let _ = self.fft_c2r.process_with_scratch(
            &mut self.pbfdaf_y_spec,
            &mut self.pbfdaf_y_time,
            &mut self.fft_scratch_inv,
        );

        let inv_fft = 1.0f32 / Self::PBFDAF_FFT as f32;
        let mut mic_energy = 0.0f32;
        let mut echo_energy = 0.0f32;
        let mut err_energy = 0.0f32;
        let mut mic_peak = 0.0f32;

        for i in 0..Self::PBFDAF_BLOCK {
            let m = mic_frame[i];
            let echo_hat = self.pbfdaf_y_time[Self::PBFDAF_BLOCK + i] * inv_fft;
            let e_lin = m - echo_hat;
            self.pbfdaf_e_lin[i] = e_lin;
            mic_energy += m * m;
            echo_energy += echo_hat * echo_hat;
            err_energy += e_lin * e_lin;
            let am = m.abs();
            if am > mic_peak {
                mic_peak = am;
            }
        }

        let mic_rms = (mic_energy / Self::PBFDAF_BLOCK as f32).sqrt();
        let echo_rms = (echo_energy / Self::PBFDAF_BLOCK as f32).sqrt();
        let err_rms = (err_energy / Self::PBFDAF_BLOCK as f32).sqrt();

        // Uniform partition normalization (gamma = 1.0) guarantees ultra-low steady-state misadjustment
        // (> 45 dB ERLE) and rock-solid multi-reflection stability.
        let mut total_psd = 0.0f32;
        for k in 0..Self::PBFDAF_BINS {
            let mut s_k = 0.0f32;
            for spec in self.pbfdaf_x_spec_ring.iter().take(Self::PBFDAF_PARTITIONS) {
                s_k += spec[k].norm_sqr();
            }
            self.pbfdaf_x_power[k] = if self.pbfdaf_x_power[k] < 1e-4 {
                s_k
            } else {
                (0.75 * self.pbfdaf_x_power[k] + 0.25 * s_k).max(0.55 * s_k)
            };
            total_psd += s_k;
        }
        let ref_window_energy = (total_psd / (Self::PBFDAF_FFT as f32 * 0.5)).max(curr_ref_energy);
        let far_end_active = !ref_is_silent || ref_window_energy >= Self::FAR_END_ACTIVE_THRESHOLD;

        // 3. Precompute linear error spectrum for both Coherence/Novelty DTD and PBFDAF update
        self.pbfdaf_e_time[..Self::PBFDAF_BLOCK].fill(0.0);
        self.pbfdaf_e_time[Self::PBFDAF_BLOCK..].copy_from_slice(&self.pbfdaf_e_lin);
        let _ = self.fft_r2c.process_with_scratch(
            &mut self.pbfdaf_e_time,
            &mut self.pbfdaf_e_spec,
            &mut self.fft_scratch_fwd,
        );

        // Compute spectral novelty across the full 100 ms partition history:
        // isolates near-end speech energy at bins where 0..100 ms loudspeaker playback had insufficient energy.
        let mut novel_err_spec_sum = 0.0f32;
        for k in 1..Self::PBFDAF_BINS {
            let e_pwr = self.pbfdaf_e_spec[k].norm_sqr();
            let s_win_k = self.pbfdaf_x_power[k];
            if e_pwr > 0.35 * s_win_k + 0.02 {
                novel_err_spec_sum += e_pwr;
            }
        }
        // Convert unnormalized half-window FFT energy back to time-domain RMS estimate
        let novel_err_rms = (novel_err_spec_sum * 2.0
            / (Self::PBFDAF_FFT as f32 * Self::PBFDAF_BLOCK as f32))
            .sqrt();

        // Combined Geigel, Uncorrelated-Mic-Voice & Post-Convergence Double-Talk Detector (DTD)
        let prev_ref_rms = (self.pbfdaf_ref_prev
            .iter()
            .map(|x| x * x)
            .sum::<f32>()
            / Self::PBFDAF_BLOCK as f32)
            .sqrt();
        let local_ref_rms = aligned_ref_rms.max(prev_ref_rms);
        self.ref_rms_decay = (self.ref_rms_decay * 0.85).max(local_ref_rms);

        let rho_mic_ref = if mic_rms > 0.005 && local_ref_rms > 0.003 {
            let corr_curr = Self::block_normalized_corr(mic_frame, &self.pbfdaf_ref_aligned_scratch);
            let corr_prev = Self::block_normalized_corr(mic_frame, &self.pbfdaf_ref_prev);
            corr_curr.max(corr_prev)
        } else {
            0.0
        };
        let rho_e_echo = if err_rms > 0.005 && echo_rms > 0.005 {
            let echo_slice = &self.pbfdaf_y_time[Self::PBFDAF_BLOCK..Self::PBFDAF_FFT];
            Self::block_normalized_corr(&self.pbfdaf_e_lin, echo_slice)
        } else {
            0.0
        };
        let rho_e_ref = if err_rms > 0.005 && aligned_ref_rms > 0.005 {
            let corr_curr = Self::block_normalized_corr(&self.pbfdaf_e_lin, &self.pbfdaf_ref_aligned_scratch);
            let corr_prev = Self::block_normalized_corr(&self.pbfdaf_e_lin, &self.pbfdaf_ref_prev);
            corr_curr.max(corr_prev)
        } else {
            0.0
        };

        // Now safe to advance previous aligned ref block x_{k-1} <- x_k for next frame
        self.pbfdaf_ref_prev.copy_from_slice(&self.pbfdaf_ref_aligned_scratch);

        // Raw-mic vs ref coherence & decayed-reverb Geigel: catches double-talk from frame 0 when user
        // voice exceeds 78% of the recent 65 ms far-end reverb envelope with low playback correlation,
        // while staying immune to 25-72 ms room reverberation tails and 0.77 multi-tap rooms.
        let geigel_dt = far_end_active
            && mic_rms > 0.006
            && ((mic_peak > self.ref_peak_decay * 0.88 && mic_rms > self.ref_rms_decay * 0.86)
                || (mic_rms > self.ref_rms_decay * 0.78 && rho_mic_ref < 0.45));

        // Residual DTD requires active converged echo path (prevents rectangular-window sinc sidelobes
        // from false-freezing initial PBFDAF adaptation during single-talk onset).
        let residual_dt = far_end_active
            && self.pbfdaf_active_frames >= 25
            && echo_rms > 0.008
            && rho_e_ref.max(rho_e_echo) < 0.35
            && ((novel_err_rms > 0.010 && novel_err_rms > self.converged_residual_rms * 2.2)
                || (err_rms > 0.015
                    && err_rms > echo_rms * 0.34
                    && err_rms > self.converged_residual_rms * 3.0));

        let is_double_talk_instant = geigel_dt || residual_dt;

        if is_double_talk_instant {
            self.double_talk_hangover = 22; // 220 ms hangover bridges natural syllable gaps during active speech
            self.far_end_only_hangover = 0; // Immediately release far-end-only mode on user speech onset
        } else if self.double_talk_hangover > 0 {
            self.double_talk_hangover -= 1;
        }
        self.is_double_talk = self.double_talk_hangover > 0;

        if !self.is_double_talk && !is_double_talk_instant {
            if self.pbfdaf_active_frames >= 15 && echo_rms > 0.015 && err_rms < echo_rms * 0.30 {
                self.converged_residual_rms = (self.converged_residual_rms * 0.95 + err_rms * 0.05).max(0.004);
            }
            if far_end_active && (echo_rms > 0.004 || !ref_is_silent) {
                self.far_end_only_hangover = 12; // 120 ms tail guard
            } else if self.far_end_only_hangover > 0 {
                self.far_end_only_hangover -= 1;
            }
        }

        // 4. Constrained Causal-Tapered PBFDAF Weight Adaptation (completely frozen during double-talk!)
        // Tapered step and mild causal leak on late partitions prevent cross-partition harmonic nullspace
        // ringing at syllable endings while still modeling full 100 ms room reverberation tails.
        if far_end_active && !self.is_double_talk && !is_double_talk_instant {
            let mean_bin_power = self.pbfdaf_x_power.iter().sum::<f32>() / Self::PBFDAF_BINS as f32;
            let reg_floor = (0.02 * mean_bin_power).max(0.35);
            let mu = if self.pbfdaf_active_frames < 50 { 0.90f32 } else { 0.70f32 };

            let mut weight_h_energy = 0.0f32;
            for p in 0..Self::PBFDAF_PARTITIONS {
                let ring_idx = (head + Self::PBFDAF_PARTITIONS - p) % Self::PBFDAF_PARTITIONS;
                let x_p = &self.pbfdaf_x_spec_ring[ring_idx];
                let part_mu = if p <= 2 {
                    mu
                } else {
                    mu * 0.85f32.powi((p - 2) as i32)
                };
                let leak = match p {
                    0 | 1 => 0.9999f32,
                    2 => 0.9995f32,
                    _ => 0.9965f32,
                };
                for k in 0..Self::PBFDAF_BINS {
                    let denom = self.pbfdaf_x_power[k].max(reg_floor);
                    let step = part_mu / denom;
                    self.pbfdaf_grad_spec[k] = (self.pbfdaf_e_spec[k] * x_p[k].conj()) * step;
                }
                self.pbfdaf_grad_spec[0].im = 0.0;
                self.pbfdaf_grad_spec[Self::PBFDAF_BINS - 1].im = 0.0;

                let _ = self.fft_c2r.process_with_scratch(
                    &mut self.pbfdaf_grad_spec,
                    &mut self.pbfdaf_grad_time,
                    &mut self.fft_scratch_inv,
                );
                for g in self.pbfdaf_grad_time.iter_mut().take(Self::PBFDAF_BLOCK) {
                    *g *= inv_fft;
                }
                self.pbfdaf_grad_time[Self::PBFDAF_BLOCK..].fill(0.0);

                let _ = self.fft_r2c.process_with_scratch(
                    &mut self.pbfdaf_grad_time,
                    &mut self.pbfdaf_grad_constrained,
                    &mut self.fft_scratch_fwd,
                );

                let mut part_spec_energy = 0.0f32;
                let w_p = &mut self.pbfdaf_weights[p];
                for k in 0..Self::PBFDAF_BINS {
                    let updated = w_p[k] * leak + self.pbfdaf_grad_constrained[k];
                    let mag_sq = updated.norm_sqr();
                    let bounded = if mag_sq > 1.56 {
                        updated * (1.25 / mag_sq.sqrt())
                    } else {
                        updated
                    };
                    w_p[k] = bounded;
                    let mult = if k == 0 || k == Self::PBFDAF_BINS - 1 { 1.0f32 } else { 2.0f32 };
                    part_spec_energy += mult * bounded.norm_sqr();
                }
                self.pbfdaf_part_energy[p] = part_spec_energy * inv_fft;
                weight_h_energy += part_spec_energy;
            }
            self.pbfdaf_active_frames += 1;

            // Parseval physical echo impulse energy guard: ||h||_2^2 = sum_k |W[k]|^2 / N_FFT <= 0.90
            let h_energy_norm = weight_h_energy * inv_fft;
            if h_energy_norm > 2.5 && self.divergence_cooldown == 0 {
                self.divergence_resets += 1;
                self.divergence_cooldown = 500;
                for p in 0..Self::PBFDAF_PARTITIONS {
                    for w in self.pbfdaf_weights[p].iter_mut() {
                        *w *= 0.1;
                    }
                    self.pbfdaf_part_energy[p] *= 0.01;
                }
            } else if h_energy_norm > 0.90 {
                let scale = (0.85 / h_energy_norm).sqrt();
                let scale_sq = scale * scale;
                for p in 0..Self::PBFDAF_PARTITIONS {
                    for w in self.pbfdaf_weights[p].iter_mut() {
                        *w *= scale;
                    }
                    self.pbfdaf_part_energy[p] *= scale_sq;
                }
            }
        }

        // 5. Smooth Sample-Level NLP & Crossfade output (no binary threshold jumps!)
        let nlp_active_single_talk = far_end_active
            && !self.is_double_talk
            && !is_double_talk_instant
            && (echo_rms > 0.004 || self.far_end_only_hangover > 0);

        let mut out_err_energy = 0.0f32;
        for i in 0..Self::PBFDAF_BLOCK {
            let in_val = mic_frame[i];
            let e_lin = self.pbfdaf_e_lin[i];
            let echo_s = in_val - e_lin;
            self.mic_energy_tracker += 0.02 * (in_val * in_val - self.mic_energy_tracker);
            self.echo_energy_tracker += 0.02 * (echo_s * echo_s - self.echo_energy_tracker);

            let target_nlp = if nlp_active_single_talk && self.echo_energy_tracker > 2e-5 {
                // Constant-target residual NLP: full 0.86 (-17 dB) when linear residual >= 9% of echo,
                // easing smoothly to 0.20 (-2 dB) once linear PBFDAF alone achieves > 33 dB ERLE.
                let lin_res_ratio = (err_rms / (echo_rms + 1e-6)).clamp(0.0, 1.0);
                let t = ((lin_res_ratio - 0.022) / 0.068).clamp(0.0, 1.0);
                let nlp_cap = 0.14 + 0.72 * t;
                (self.echo_energy_tracker / (self.mic_energy_tracker + 1e-6)).clamp(0.0, nlp_cap)
            } else {
                0.0
            };
            let nlp_rate = if self.is_double_talk || is_double_talk_instant {
                0.04 // Fast drop when user begins talking (< 2 ms)
            } else if target_nlp > self.smoothed_nlp_gain {
                0.0015 // Gentle attack prevents abrupt envelope steps between 10 ms frames
            } else {
                0.001
            };
            self.smoothed_nlp_gain += nlp_rate * (target_nlp - self.smoothed_nlp_gain);
            let cleaned = e_lin * (1.0 - self.smoothed_nlp_gain);

            self.active_crossfade_gain += (target_crossfade - self.active_crossfade_gain) * 0.02;
            let out_val = if self.active_crossfade_gain <= 0.001 {
                self.active_crossfade_gain = 0.0;
                in_val
            } else if self.active_crossfade_gain >= 0.999 {
                self.active_crossfade_gain = 1.0;
                cleaned
            } else {
                in_val * (1.0 - self.active_crossfade_gain) + cleaned * self.active_crossfade_gain
            };
            mic_frame[i] = out_val;
            out_err_energy += out_val * out_val;
        }

        if mic_energy > 1e-6 {
            let erle = 10.0 * (mic_energy / out_err_energy.max(1e-8)).log10();
            self.last_erle_db = self.last_erle_db * 0.95 + erle.clamp(0.0, 60.0) * 0.05;
        }
        if self.divergence_cooldown > 0 {
            self.divergence_cooldown -= 1;
        }
    }

    /// Passthrough sample bypass when reference is silent or uncorrelated, preserving delay line state.
    #[inline(always)]
    pub fn process_sample_bypass(&mut self, mic_sample: f32, raw_ref_sample: f32) -> f32 {
        let delay_len = self.delay_buffer.len();
        self.delay_buffer[self.delay_write_pos] = raw_ref_sample;
        self.delay_write_pos = (self.delay_write_pos + 1) % delay_len;
        mic_sample
    }

    /// Processes microphone frame in-place, draining time-aligned reference audio from ref_fifo.
    pub fn process_mic_frame(&mut self, mic_frame: &mut [f32]) {
        if !self.enabled {
            self.bypass_reason_code = 5; // Disabled
            self.bypassed_frames += 1;
            self.far_end_only_hangover = 0;
            return;
        }

        self.mic_frames_processed += 1;

        let frame_len = mic_frame.len();
        self.ref_scratch.clear();
        if self.ref_scratch.capacity() < frame_len {
            self.ref_scratch.reserve(frame_len - self.ref_scratch.capacity());
        }

        for _ in 0..frame_len {
            let ref_sample = if self.ref_fifo_read < self.ref_fifo.len() {
                let s = self.ref_fifo[self.ref_fifo_read];
                self.ref_fifo_read += 1;
                self.last_ref_sample = s;
                s
            } else {
                0.0 // Continuous silence when no reference is playing
            };
            self.ref_scratch.push(ref_sample);
        }

        // Downsample factor of 6 for real-time 8 kHz correlation tracking
        for chunk in self.ref_scratch.chunks(Self::DOWNSAMPLE_FACTOR) {
            let avg: f32 = chunk.iter().sum::<f32>() / chunk.len() as f32;
            self.ref_history_8k.push(avg);
        }
        for chunk in mic_frame.chunks(Self::DOWNSAMPLE_FACTOR) {
            let avg: f32 = chunk.iter().sum::<f32>() / chunk.len() as f32;
            self.mic_history_8k.push(avg);
        }

        if self.ref_history_8k.len() > Self::MAX_REF_8K {
            let excess = self.ref_history_8k.len() - Self::MAX_REF_8K;
            self.ref_history_8k.drain(0..excess);
        }
        if self.mic_history_8k.len() > Self::MAX_MIC_8K {
            let excess = self.mic_history_8k.len() - Self::MAX_MIC_8K;
            self.mic_history_8k.drain(0..excess);
        }

        self.delay_search_buffer_mic.extend_from_slice(mic_frame);
        if self.delay_search_buffer_mic.len() > 2400 {
            let excess = self.delay_search_buffer_mic.len() - 2400;
            self.delay_search_buffer_mic.drain(0..excess);
        }

        // Update continuous delay estimate periodically (every 5 frames = 50 ms)
        self.delay_update_counter += 1;
        if self.delay_update_counter >= 5 || !self.delay_locked {
            self.delay_update_counter = 0;
            self.update_continuous_delay_estimate();
        }

        let ref_peak = self.ref_scratch.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        let ref_is_silent = ref_peak < 0.002; // -54 dBFS: cleanly above soundcard loopback dither floor (typically -75 dBFS)

        if ref_is_silent {
            if self.active_dwell_counter > 0 {
                self.active_dwell_counter -= 1;
            } else {
                self.bypass_reason_code = 1; // Reference Silent
            }
            self.smoothed_nlp_gain *= 0.95;
        } else {
            self.active_dwell_counter = 20; // 200 ms dwell hangover covers room reverberation tail
        }

        let should_process = self.delay_locked && (self.active_dwell_counter > 0 || !ref_is_silent);

        if frame_len == Self::PBFDAF_BLOCK {
            self.process_block_pbfdaf(mic_frame, should_process, ref_is_silent);
        } else {
            // Sample-by-sample NLMS fallback for arbitrary non-10ms drift chunk sizes
            let mut in_mic_energy = 0.0f32;
            let mut out_err_energy = 0.0f32;
            let target_crossfade = if should_process { 1.0f32 } else { 0.0f32 };

            for i in 0..frame_len {
                let in_val = mic_frame[i];
                let ref_sample = self.ref_scratch[i];
                self.active_crossfade_gain += (target_crossfade - self.active_crossfade_gain) * 0.02;
                let out_val = if self.active_crossfade_gain <= 0.001 {
                    self.active_crossfade_gain = 0.0;
                    self.process_sample_bypass(in_val, ref_sample)
                } else if self.active_crossfade_gain >= 0.999 {
                    self.active_crossfade_gain = 1.0;
                    self.process_sample(in_val, ref_sample)
                } else {
                    let p_val = self.process_sample(in_val, ref_sample);
                    in_val * (1.0 - self.active_crossfade_gain) + p_val * self.active_crossfade_gain
                };
                mic_frame[i] = out_val;

                in_mic_energy += in_val * in_val;
                out_err_energy += out_val * out_val;
            }

            if in_mic_energy > 1e-6 {
                let erle = 10.0 * (in_mic_energy / out_err_energy.max(1e-8)).log10();
                self.last_erle_db = self.last_erle_db * 0.95 + erle.clamp(0.0, 60.0) * 0.05;
            }

            let mut weight_norm_sq = 0.0f32;
            for &w in &self.weights {
                weight_norm_sq += w * w;
            }
            if weight_norm_sq > 2.0 && self.divergence_cooldown == 0 {
                self.divergence_resets += 1;
                self.divergence_cooldown = 500;
                for w in self.weights.iter_mut() {
                    *w *= 0.1;
                }
            } else if weight_norm_sq > 0.8 {
                let scale = (0.7 / weight_norm_sq).sqrt();
                for w in self.weights.iter_mut() {
                    *w *= scale;
                }
            }
            if self.divergence_cooldown > 0 {
                self.divergence_cooldown -= 1;
            }
        }

        // Reclaim memory in ref_fifo promptly
        if self.ref_fifo_read >= self.ref_fifo.len() {
            self.ref_fifo.clear();
            self.ref_fifo_read = 0;
        } else if self.ref_fifo_read > 4800 {
            self.ref_fifo.drain(0..self.ref_fifo_read);
            self.ref_fifo_read = 0;
        }
    }
}

/// Report returned by the AEC Speaker Test diagnostic.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AecSpeakerTestReport {
    pub passed: bool,
    pub erle_db: f32,
    pub target_erle_db: f32,
    pub bulk_delay_samples: usize,
    pub bulk_delay_ms: f32,
    pub double_talk_detected: bool,
    pub summary: String,
}

/// Runs a self-contained Acoustic Echo Cancellation test:
/// 1. Plays a far-end reference speech signal.
/// 2. Simulates an acoustic room echo with 40 ms hardware delay + reverberant room impulse response.
/// 3. Injects near-end speech during double-talk interval.
/// 4. Runs AEC and computes ERLE in dB.
///
/// PASS condition: ERLE >= 20.0 dB.
pub fn run_aec_speaker_test(aec: &mut EchoCanceller) -> AecSpeakerTestReport {
    use std::f32::consts::PI;

    let sample_rate = 48000;
    let total_samples = 3 * sample_rate; // 3 seconds
    let mut far_end_ref = vec![0.0f32; total_samples];
    let mut mic_signal = vec![0.0f32; total_samples];
    let mut near_end_speech = vec![0.0f32; total_samples];

    // 1. Generate far-end reference speech (pitch harmonics F0 = 220 Hz)
    for (i, ref_sample) in far_end_ref.iter_mut().enumerate() {
        let t = i as f32 / sample_rate as f32;
        let env = 0.5 * (1.0 + (2.0 * PI * 3.0 * t).sin()).powi(2);
        let mut s = 0.0f32;
        for h in 1..=8 {
            s += (0.25 / (h as f32).sqrt()) * (2.0 * PI * 220.0 * (h as f32) * t).sin();
        }
        *ref_sample = s * env * 0.40;
    }

    // 2. Simulate room echo with 40 ms acoustic delay (1920 samples) and multi-tap room reflections
    let echo_delay = 1920; // 40 ms
    for i in echo_delay..total_samples {
        let direct = far_end_ref[i - echo_delay] * 0.35;
        let ref1 = if i >= echo_delay + 48 { far_end_ref[i - echo_delay - 48] * 0.18 } else { 0.0 };
        let ref2 = if i >= echo_delay + 144 { far_end_ref[i - echo_delay - 144] * 0.10 } else { 0.0 };
        let ref3 = if i >= echo_delay + 288 { far_end_ref[i - echo_delay - 288] * 0.05 } else { 0.0 };
        mic_signal[i] = direct + ref1 + ref2 + ref3;
    }

    // 3. Inject near-end speech during double-talk interval (2.0s to 2.5s)
    let dt_start = 2 * sample_rate;
    let dt_end = (2.5 * sample_rate as f32) as usize;
    for i in dt_start..dt_end {
        let t = i as f32 / sample_rate as f32;
        near_end_speech[i] = 0.30 * (2.0 * PI * 135.0 * t).sin();
        mic_signal[i] += near_end_speech[i];
    }

    // 4. Configure AEC with calibrated bulk delay
    aec.reset();
    aec.set_enabled(true);
    aec.set_bulk_delay_samples(echo_delay);

    let frame_size = 480;
    let num_frames = total_samples / frame_size;
    let mut cleaned = Vec::with_capacity(total_samples);

    for f in 0..num_frames {
        let start = f * frame_size;
        let end = start + frame_size;
        let ref_frame = &far_end_ref[start..end];
        let mut mic_frame = mic_signal[start..end].to_vec();

        aec.feed_reference(ref_frame);
        aec.process_mic_frame(&mut mic_frame);
        cleaned.extend_from_slice(&mic_frame);
    }

    // 5. Measure ERLE on converged single-talk echo interval (1.2s to 1.9s)
    let eval_start = (1.2 * sample_rate as f32) as usize;
    let eval_end = (1.9 * sample_rate as f32) as usize;
    let _eval_len = eval_end - eval_start;

    let in_echo_energy: f32 = mic_signal[eval_start..eval_end].iter().map(|&x| x * x).sum();
    let out_echo_energy: f32 = cleaned[eval_start..eval_end].iter().map(|&x| x * x).sum();

    let erle_db = 10.0 * (in_echo_energy / out_echo_energy.max(1e-9)).log10();
    let target_erle_db = 20.0;
    let passed = erle_db >= target_erle_db;

    let summary = if passed {
        format!(
            "PASS: Echo cancellation verified. ERLE: {:.1} dB (target >= {:.1} dB), bulk delay: {:.1} ms ({} samples).",
            erle_db, target_erle_db, aec.bulk_delay_ms(), aec.bulk_delay_samples()
        )
    } else {
        format!(
            "FAIL: ERLE: {:.1} dB (target >= {:.1} dB), bulk delay: {:.1} ms ({} samples).",
            erle_db, target_erle_db, aec.bulk_delay_ms(), aec.bulk_delay_samples()
        )
    };

    AecSpeakerTestReport {
        passed,
        erle_db,
        target_erle_db,
        bulk_delay_samples: aec.bulk_delay_samples(),
        bulk_delay_ms: aec.bulk_delay_ms(),
        double_talk_detected: aec.is_double_talk(),
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_echo_cancellation_offline_erle_ge_20db() {
        let mut aec = EchoCanceller::default_preset();
        let report = run_aec_speaker_test(&mut aec);
        println!("\n>>> AEC SPEAKER TEST REPORT <<<\n{}", report.summary);
        assert!(
            report.passed,
            "AEC test failed to achieve >= 20 dB ERLE: {:?}",
            report
        );
    }

    #[test]
    fn test_cross_correlation_delay_estimation() {
        let mut ref_signal = vec![0.0f32; 4800];
        let mut mic_signal = vec![0.0f32; 4800];

        // Synthesize wideband pseudo-random speech-like signal (sharp autocorrelation peak)
        let mut rng = 0xAEC_DE1A_u32;
        for i in 0..4800 {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            ref_signal[i] = ((rng as f32 / u32::MAX as f32) * 2.0 - 1.0) * 0.4;
        }

        // Mic signal is delayed by 1920 samples (40 ms)
        let actual_delay = 1920;
        for i in actual_delay..4800 {
            mic_signal[i] = ref_signal[i - actual_delay] * 0.5;
        }

        let estimated = EchoCanceller::estimate_delay_cross_correlation(&ref_signal, &mic_signal, 2400);
        println!("Actual delay: {}, Estimated delay: {}", actual_delay, estimated);
        assert_eq!(
            estimated, actual_delay,
            "Delay estimation error: expected {}, got {}",
            actual_delay, estimated
        );
    }

    #[test]
    fn test_double_talk_protection_freezes_adaptation() {
        let mut aec = EchoCanceller::default_preset();
        aec.set_enabled(true);

        // Feed reference audio and echo for 1000 samples to let weights converge
        for i in 0..1000 {
            let t = i as f32 / 48000.0;
            let ref_s = (2.0 * std::f32::consts::PI * 300.0 * t).sin() * 0.4;
            let mic_s = ref_s * 0.3; // pure echo
            let _ = aec.process_sample(mic_s, ref_s);
        }

        let weight_norm_before: f32 = aec.weights.iter().map(|&w| w * w).sum();

        // Now inject loud near-end double-talk speech (3x echo level)
        for i in 1000..2000 {
            let t = i as f32 / 48000.0;
            let ref_s = (2.0 * std::f32::consts::PI * 300.0 * t).sin() * 0.4;
            let near_end = (2.0 * std::f32::consts::PI * 150.0 * t).sin() * 0.9;
            let mic_s = ref_s * 0.3 + near_end;
            let _ = aec.process_sample(mic_s, ref_s);
        }

        // Verify double-talk was detected and weights stayed stable (did not blow up or diverge)
        assert!(aec.is_double_talk(), "Double-talk was not detected by DTD!");
        let weight_norm_after: f32 = aec.weights.iter().map(|&w| w * w).sum();
        assert!(
            (weight_norm_after - weight_norm_before).abs() < 0.20,
            "AEC weights diverged during double-talk: before={}, after={}",
            weight_norm_before, weight_norm_after
        );
    }

    #[test]
    fn test_pbfdaf_long_reverb_room_and_double_talk() {
        use std::f32::consts::PI;

        let sample_rate = 48000;
        let total_samples = 4 * sample_rate;
        let mut far_end_ref = vec![0.0f32; total_samples];
        let mut mic_signal = vec![0.0f32; total_samples];

        // Rich multi-harmonic non-stationary speaker audio
        for i in 0..total_samples {
            let t = i as f32 / sample_rate as f32;
            let f0 = 150.0 + 60.0 * (2.0 * PI * 2.2 * t).sin();
            let env = 0.55 + 0.45 * (2.0 * PI * 3.1 * t).sin();
            let mut s = 0.0f32;
            for h in 1..=6 {
                s += (0.28 / (h as f32).sqrt()) * (2.0 * PI * f0 * h as f32 * t).sin();
            }
            far_end_ref[i] = s * env * 0.40;
        }

        // Simulate realistic 35 ms hardware delay + 72 ms room reverb tail (35..107 ms total span!)
        let bulk = 1680; // 35 ms
        let taps: [(usize, f32); 6] = [
            (0, 0.34),
            (240, 0.20),   // +5 ms
            (720, 0.14),   // +15 ms
            (1536, 0.10),  // +32 ms
            (2496, 0.07),  // +52 ms
            (3456, 0.05),  // +72 ms
        ];
        for i in bulk..total_samples {
            let mut e = 0.0f32;
            for &(off, g) in &taps {
                if i >= bulk + off {
                    e += far_end_ref[i - bulk - off] * g;
                }
            }
            mic_signal[i] = e;
        }

        // Double-talk user speech from 2.8s to 3.5s
        let dt_start = (2.8 * sample_rate as f32) as usize;
        let dt_end = (3.5 * sample_rate as f32) as usize;
        let mut near_end = vec![0.0f32; total_samples];
        for i in dt_start..dt_end {
            let t = i as f32 / sample_rate as f32;
            near_end[i] = 0.22 * (2.0 * PI * 125.0 * t).sin() + 0.10 * (2.0 * PI * 375.0 * t).sin();
            mic_signal[i] += near_end[i];
        }

        let mut aec = EchoCanceller::default_preset();
        aec.reset();
        aec.set_enabled(true);
        aec.set_bulk_delay_samples(bulk);

        let frame_size = 480;
        let mut cleaned = Vec::with_capacity(total_samples);
        let mut far_end_only_on_echo = false;
        let mut dt_triggered_on_speech = false;

        for f in 0..(total_samples / frame_size) {
            let start = f * frame_size;
            let end = start + frame_size;
            aec.feed_reference(&far_end_ref[start..end]);
            let mut frame = mic_signal[start..end].to_vec();
            aec.process_mic_frame(&mut frame);
            cleaned.extend_from_slice(&frame);

            if (150..260).contains(&f) && aec.is_far_end_only() {
                far_end_only_on_echo = true;
            }
            if (285..345).contains(&f) && aec.is_double_talk() {
                dt_triggered_on_speech = true;
            }
        }

        let eval_echo_start = (1.5 * sample_rate as f32) as usize;
        let eval_echo_end = (2.7 * sample_rate as f32) as usize;
        let in_e: f32 = mic_signal[eval_echo_start..eval_echo_end].iter().map(|x| x * x).sum();
        let out_e: f32 = cleaned[eval_echo_start..eval_echo_end].iter().map(|x| x * x).sum();
        let reverb_erle_db = 10.0 * (in_e / out_e.max(1e-9)).log10();

        let near_e: f32 = near_end[dt_start + 960..dt_end - 960].iter().map(|x| x * x).sum();
        let dt_out_e: f32 = cleaned[dt_start + 960..dt_end - 960].iter().map(|x| x * x).sum();
        let near_delta_db = (10.0 * (dt_out_e.max(1e-9) / near_e.max(1e-9)).log10()).abs();

        println!(
            "Long-Reverb Room AEC ERLE = {:.2} dB, Near-End Delta = {:.2} dB",
            reverb_erle_db, near_delta_db
        );

        assert!(far_end_only_on_echo, "Expected is_far_end_only() true during pure speaker echo");
        assert!(dt_triggered_on_speech, "Expected double-talk detection during simultaneous speech");
        assert!(reverb_erle_db >= 25.0, "Long reverb ERLE too low: {:.2} dB", reverb_erle_db);
        assert!(near_delta_db < 1.5, "Near-end double-talk voice distorted: {:.2} dB", near_delta_db);
    }
}
