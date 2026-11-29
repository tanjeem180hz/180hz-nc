/// Smooth Peak-Hold Broadcast Limiter with C1-continuous soft-knee safety ceiling.
/// Tracks waveform peaks over a 5.0 ms peak-hold window (240 samples at 48 kHz) so gain reduction
/// stays rock-steady across entire vocal pitch cycles without zero-crossing pumping
/// or harsh harmonic cracking, while strictly keeping output comfortably below 0 dBFS.
#[derive(Debug, Clone)]
pub struct SoftLimiter {
    threshold: f32,
    ceiling: f32,
    env_gain: f32,
    peak_hold_counter: usize,
}

impl SoftLimiter {
    /// Peak hold duration in samples (240 samples = 5.0 ms at 48 kHz > low vocal pitch half-cycle).
    const PEAK_HOLD_SAMPLES: usize = 240;

    /// Creates a SoftLimiter with the specified ceiling threshold.
    ///
    /// # Arguments
    /// * `threshold` - Linear threshold above which smooth limiting engages (default 0.78 = -2.16 dBFS).
    pub fn new(threshold: f32) -> Self {
        let threshold = threshold.clamp(0.45, 0.92);
        Self {
            threshold,
            ceiling: (threshold + 0.11).min(0.95),
            env_gain: 1.0,
            peak_hold_counter: 0,
        }
    }

    /// Broadcast limiter configuration with -1.6 dBFS threshold (0.83 linear, <= 0.94 hard asymptote).
    pub fn default_preset() -> Self {
        Self::new(0.83)
    }

    /// Resets envelope state cleanly.
    pub fn reset(&mut self) {
        self.env_gain = 1.0;
        self.peak_hold_counter = 0;
    }

    /// Processes a single sample through a C1-continuous rational soft-knee curve
    /// (slope = 1.0 at `threshold`, strictly bounded asymptotically below `ceiling`).
    #[inline(always)]
    pub fn limit_sample(&self, x: f32) -> f32 {
        let abs_x = x.abs();
        if abs_x <= self.threshold {
            x
        } else {
            let excess = abs_x - self.threshold;
            let margin = self.ceiling - self.threshold;
            let compressed = self.threshold + margin * (excess / (excess + margin));
            x.signum() * compressed
        }
    }

    /// Limits an audio slice in-place using peak-hold broadcast gain riding
    /// so speech never pumps, cracks, or clips even on hot microphone peaks.
    #[inline]
    pub fn process_slice(&mut self, buffer: &mut [f32]) {
        for sample in buffer.iter_mut() {
            let abs_s = sample.abs();
            if abs_s * self.env_gain > self.threshold {
                let desired = (self.threshold / abs_s.max(1e-6)).clamp(0.04, 1.0);
                // Smooth fast downward reduction without single-sample step discontinuities
                if desired < self.env_gain {
                    self.env_gain += 0.42 * (desired - self.env_gain);
                }
                self.peak_hold_counter = Self::PEAK_HOLD_SAMPLES;
            } else if self.peak_hold_counter > 0 {
                // Hold steady attenuation across vocal pitch periods (prevents harmonic intermodulation crackle)
                self.peak_hold_counter -= 1;
            } else {
                // Ultra-smooth recovery back toward unity over ~35 ms
                self.env_gain += 0.0006 * (1.0 - self.env_gain);
            }

            let scaled = *sample * self.env_gain;
            *sample = self.limit_sample(scaled);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pass_through_low_amplitude() {
        let limiter = SoftLimiter::default_preset();
        let val = 0.5f32;
        assert_eq!(limiter.limit_sample(val), val);
        assert_eq!(limiter.limit_sample(-val), -val);
    }

    #[test]
    fn test_limit_large_spikes() {
        let limiter = SoftLimiter::default_preset();
        let extreme_vals = [1.2f32, 2.0f32, 10.0f32, -5.0f32];
        for &v in &extreme_vals {
            let limited = limiter.limit_sample(v);
            assert!(
                limited.abs() <= 1.0,
                "Sample exceeded ceiling: v = {}, limited = {}",
                v,
                limited
            );
        }
    }

    #[test]
    fn test_peak_hold_smooth_no_cracking_on_hot_voice() {
        let mut limiter = SoftLimiter::default_preset();
        let mut buf: Vec<f32> = (0..960)
            .map(|i| 1.35 * (2.0 * std::f32::consts::PI * 220.0 * (i as f32 / 48000.0)).sin())
            .collect();
        limiter.process_slice(&mut buf);
        for &s in &buf {
            assert!(s.abs() <= 1.0, "Sample clipped above 1.0: {}", s);
        }
        // In steady limited region (last 480 samples), wave stays sinusoidal without abrupt slope spikes
        let max_step = buf[481..]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(max_step < 0.04, "Abrupt waveform crackle step detected: {}", max_step);
    }
}
