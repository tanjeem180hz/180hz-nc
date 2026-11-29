use std::f32::consts::PI;

/// 2nd-order Butterworth High-Pass Filter implemented in Direct Form II Transposed.
/// Designed for real-time speech preprocessing (removing mic rumble, DC offset, and HVAC low-freq hum).
#[derive(Debug, Clone)]
pub struct HighPassFilter {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    s1: f32,
    s2: f32,
}

impl HighPassFilter {
    /// Creates a new Butterworth 2nd-order high-pass filter.
    ///
    /// # Arguments
    /// * `sample_rate` - Audio sampling rate in Hz (e.g. 48000.0)
    /// * `cutoff_hz` - Cutoff frequency (-3 dB point) in Hz (typically 80.0 Hz)
    pub fn new(sample_rate: f32, cutoff_hz: f32) -> Self {
        let sample_rate = sample_rate.max(8000.0);
        let cutoff_hz = cutoff_hz.clamp(10.0, sample_rate * 0.45);

        // Pre-warp frequency
        let omega = 2.0 * PI * cutoff_hz / sample_rate;
        let sin_omega = omega.sin();
        let cos_omega = omega.cos();
        let q = 1.0 / std::f32::consts::SQRT_2; // Butterworth Q factor
        let alpha = sin_omega / (2.0 * q);

        let a0 = 1.0 + alpha;
        let b0 = ((1.0 + cos_omega) / 2.0) / a0;
        let b1 = (-(1.0 + cos_omega)) / a0;
        let b2 = ((1.0 + cos_omega) / 2.0) / a0;
        let a1 = (-2.0 * cos_omega) / a0;
        let a2 = (1.0 - alpha) / a0;

        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            s1: 0.0,
            s2: 0.0,
        }
    }

    /// Creates an 80 Hz cutoff filter at 48 kHz standard rate.
    pub fn default_48k() -> Self {
        Self::new(48000.0, 80.0)
    }

    /// Resets internal filter state history to 0.
    #[inline]
    pub fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }

    /// Processes a single audio sample in-place using Direct Form II Transposed.
    /// Free of allocations and branch mispredictions.
    #[inline(always)]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let output = self.b0 * input + self.s1;
        let mut s1 = self.b1 * input - self.a1 * output + self.s2;
        let mut s2 = self.b2 * input - self.a2 * output;
        if s1.abs() < 1e-18 {
            s1 = 0.0;
        }
        if s2.abs() < 1e-18 {
            s2 = 0.0;
        }
        self.s1 = s1;
        self.s2 = s2;
        output
    }

    /// Processes an audio slice in-place.
    #[inline]
    pub fn process_slice(&mut self, buffer: &mut [f32]) {
        for sample in buffer.iter_mut() {
            *sample = self.process_sample(*sample);
        }
    }
}

/// 2nd-order Parametric Peaking Filter implemented in Direct Form II Transposed.
/// Used for vocal presence enhancement (+2.0 dB at 3200 Hz) and speech clarity.
#[derive(Debug, Clone)]
pub struct PeakingFilter {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    s1: f32,
    s2: f32,
}

impl PeakingFilter {
    /// Creates a new Peaking Filter.
    ///
    /// # Arguments
    /// * `sample_rate` - e.g. 48000.0
    /// * `center_freq_hz` - e.g. 3200.0
    /// * `gain_db` - e.g. +2.0
    /// * `q` - quality factor (bandwidth), e.g. 1.2
    pub fn new(sample_rate: f32, center_freq_hz: f32, gain_db: f32, q: f32) -> Self {
        let sample_rate = sample_rate.max(8000.0);
        let center_freq_hz = center_freq_hz.clamp(20.0, sample_rate * 0.45);
        let q = q.clamp(0.1, 10.0);

        let a = 10.0f32.powf(gain_db / 40.0);
        let omega = 2.0 * PI * center_freq_hz / sample_rate;
        let sin_omega = omega.sin();
        let cos_omega = omega.cos();
        let alpha = sin_omega / (2.0 * q);

        let b0_raw = 1.0 + alpha * a;
        let b1_raw = -2.0 * cos_omega;
        let b2_raw = 1.0 - alpha * a;
        let a0_raw = 1.0 + alpha / a;
        let a1_raw = -2.0 * cos_omega;
        let a2_raw = 1.0 - alpha / a;

        Self {
            b0: b0_raw / a0_raw,
            b1: b1_raw / a0_raw,
            b2: b2_raw / a0_raw,
            a1: a1_raw / a0_raw,
            a2: a2_raw / a0_raw,
            s1: 0.0,
            s2: 0.0,
        }
    }

    pub fn default_presence_48k() -> Self {
        Self::new(48000.0, 3200.0, 2.0, 1.2)
    }

    #[inline]
    pub fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }

    #[inline(always)]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let output = self.b0 * input + self.s1;
        let mut s1 = self.b1 * input - self.a1 * output + self.s2;
        let mut s2 = self.b2 * input - self.a2 * output;
        if s1.abs() < 1e-18 {
            s1 = 0.0;
        }
        if s2.abs() < 1e-18 {
            s2 = 0.0;
        }
        self.s1 = s1;
        self.s2 = s2;
        output
    }

    #[inline]
    pub fn process_slice(&mut self, buffer: &mut [f32]) {
        for sample in buffer.iter_mut() {
            *sample = self.process_sample(*sample);
        }
    }
}

/// Studio Broadcast Voice Enhancer (zero allocations, zero latency).
/// Shapes denoised vocal output for richer, clearer communication:
/// 1. Subtle low-mid chest warmth (+1.3 dB at 175 Hz)
/// 2. Boxy room mud carve-out (-1.4 dB at 420 Hz)
/// 3. Articulation & broadcast vocal presence (+1.8 dB at 3000 Hz)
#[derive(Debug, Clone)]
pub struct VoiceEnhancer {
    warmth: PeakingFilter,
    mud_cut: PeakingFilter,
    presence: PeakingFilter,
    enabled: bool,
}

impl VoiceEnhancer {
    /// Creates a studio-tuned voice enhancer for the given sample rate.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            warmth: PeakingFilter::new(sample_rate, 175.0, 1.3, 0.85),
            mud_cut: PeakingFilter::new(sample_rate, 420.0, -1.4, 1.15),
            presence: PeakingFilter::new(sample_rate, 3000.0, 1.8, 1.05),
            enabled: true,
        }
    }

    pub fn default_48k() -> Self {
        Self::new(48000.0)
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn reset(&mut self) {
        self.warmth.reset();
        self.mud_cut.reset();
        self.presence.reset();
    }

    /// Processes a denoised mono frame in-place, scaled smoothly by `intensity` (0.0..=1.0).
    #[inline]
    pub fn process_slice(&mut self, buffer: &mut [f32], intensity: f32) {
        if !self.enabled || intensity <= 0.001 {
            return;
        }
        let mix = intensity.clamp(0.0, 1.0);
        for sample in buffer.iter_mut() {
            let dry = *sample;
            let eq = self.presence.process_sample(
                self.mud_cut.process_sample(self.warmth.process_sample(dry)),
            );
            *sample = dry + mix * (eq - dry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dc_rejection() {
        let mut hpf = HighPassFilter::default_48k();
        // Feed constant DC signal of 1.0
        let mut signal = vec![1.0f32; 4800]; // 100 ms at 48 kHz
        hpf.process_slice(&mut signal);

        // After 100 ms, DC should be attenuated significantly (> 40 dB rejection)
        let last_samples = &signal[4000..];
        for &s in last_samples {
            assert!(s.abs() < 0.01, "DC signal not rejected: s = {}", s);
        }
    }

    #[test]
    fn test_passband_unity_gain() {
        let mut hpf = HighPassFilter::default_48k();
        let sample_rate = 48000.0f32;
        let freq = 1000.0f32; // 1 kHz sine wave well within passband

        let mut signal: Vec<f32> = (0..4800)
            .map(|n| (2.0 * PI * freq * (n as f32) / sample_rate).sin())
            .collect();

        hpf.process_slice(&mut signal);

        // Verify output amplitude in steady state (last 2000 samples) is approximately 1.0
        let max_val = signal[2800..].iter().copied().fold(0.0f32, f32::max);
        assert!((max_val - 1.0).abs() < 0.02, "Passband gain deviation: max = {}", max_val);
    }

    #[test]
    fn test_peaking_filter_gain() {
        let mut filter = PeakingFilter::new(48000.0, 3200.0, 6.0, 1.0); // +6 dB at 3200 Hz
        let sample_rate = 48000.0f32;
        let freq = 3200.0f32;

        let mut signal: Vec<f32> = (0..4800)
            .map(|n| 0.5 * (2.0 * PI * freq * (n as f32) / sample_rate).sin())
            .collect();

        filter.process_slice(&mut signal);

        // +6 dB means amplitude should double from 0.5 to ~1.0
        let max_val = signal[2800..].iter().copied().fold(0.0f32, f32::max);
        assert!((max_val - 1.0).abs() < 0.05, "Peaking boost expected ~1.0, got {}", max_val);
    }

    #[test]
    fn test_voice_enhancer_shaping_and_silence() {
        let mut enhancer = VoiceEnhancer::default_48k();
        let sample_rate = 48000.0f32;

        // 1. Mud frequency (~420 Hz) should be gently trimmed
        let mut mud: Vec<f32> = (0..4800)
            .map(|n| 0.25 * (2.0 * PI * 420.0 * (n as f32) / sample_rate).sin())
            .collect();
        enhancer.process_slice(&mut mud, 1.0);
        let mud_peak = mud[2800..].iter().copied().fold(0.0f32, f32::max);
        assert!(mud_peak < 0.24, "Expected gentle mud trim below 0.24, got {}", mud_peak);

        // 2. Vocal presence (~3000 Hz) should be gently lifted
        enhancer.reset();
        let mut presence: Vec<f32> = (0..4800)
            .map(|n| 0.25 * (2.0 * PI * 3000.0 * (n as f32) / sample_rate).sin())
            .collect();
        enhancer.process_slice(&mut presence, 1.0);
        let pres_peak = presence[2800..].iter().copied().fold(0.0f32, f32::max);
        assert!(pres_peak > 0.28, "Expected presence lift above 0.28, got {}", pres_peak);

        // 3. Zero signal remains zero (no noise injection)
        enhancer.reset();
        let mut silence = vec![0.0f32; 480];
        enhancer.process_slice(&mut silence, 1.0);
        assert!(silence.iter().all(|&s| s == 0.0));
    }
}
