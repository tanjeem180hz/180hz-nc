/// Smooth Peak-Hold Broadcast Limiter with transparent safety ceiling.
/// Tracks waveform peaks over a short peak-hold window (~2 ms) so gain reduction
/// stays rock-steady across entire vocal pitch cycles without zero-crossing pumping
/// or harsh harmonic cracking, while strictly keeping output within [-1.0, 1.0].
#[derive(Debug, Clone)]
pub struct SoftLimiter {
    threshold: f32,
    knee_width: f32,
    env_gain: f32,
    peak_hold_counter: usize,
}

impl SoftLimiter {
    /// Peak hold duration in samples (96 samples = 2.0 ms at 48 kHz > full low pitch half-cycle).
    const PEAK_HOLD_SAMPLES: usize = 96;

    /// Creates a SoftLimiter with the specified ceiling threshold.
    ///
    /// # Arguments
    /// * `threshold` - Linear threshold above which smooth limiting engages (typically 0.89 = -1.0 dBFS).
    pub fn new(threshold: f32) -> Self {
        let threshold = threshold.clamp(0.5, 0.98);
        Self {
            threshold,
            knee_width: 1.0 - threshold,
            env_gain: 1.0,
            peak_hold_counter: 0,
        }
    }

    /// Standard limiter configuration with -1.0 dBFS threshold (0.89 linear).
    pub fn default_preset() -> Self {
        Self::new(0.89)
    }

    /// Resets envelope state cleanly.
    pub fn reset(&mut self) {
        self.env_gain = 1.0;
        self.peak_hold_counter = 0;
    }

    /// Processes a single sample through the soft saturation safety curve.
    /// Zero allocations, SIMD branch friendly.
    #[inline(always)]
    pub fn limit_sample(&self, x: f32) -> f32 {
        let abs_x = x.abs();
        if abs_x <= self.threshold {
            x
        } else if abs_x >= 1.0 + self.knee_width {
            // Asymptotic ceiling at 1.0
            x.signum() * (1.0 - 1.0e-5)
        } else {
            // Cubic Hermite polynomial transition from threshold to 1.0
            let t = (abs_x - self.threshold) / (1.0 + self.knee_width - self.threshold);
            let compressed = self.threshold + self.knee_width * (3.0 * t * t - 2.0 * t * t * t);
            x.signum() * compressed.min(0.9999)
        }
    }

    /// Limits an audio slice in-place using peak-hold broadcast gain riding
    /// so speech never pumps, cracks, or clips even on hot microphone peaks.
    #[inline]
    pub fn process_slice(&mut self, buffer: &mut [f32]) {
        for sample in buffer.iter_mut() {
            let abs_s = sample.abs();
            if abs_s * self.env_gain > self.threshold {
                let desired = (self.threshold / abs_s.max(1e-6)).clamp(0.05, 1.0);
                // Smooth fast downward reduction without single-sample step discontinuities
                if desired < self.env_gain {
                    self.env_gain += 0.18 * (desired - self.env_gain);
                }
                self.peak_hold_counter = Self::PEAK_HOLD_SAMPLES;
            } else if self.peak_hold_counter > 0 {
                // Hold steady attenuation across vocal pitch periods (prevents harmonic intermodulation crackle!)
                self.peak_hold_counter -= 1;
            } else {
                // Ultra-smooth recovery back toward unity over ~25 ms
                self.env_gain += 0.0008 * (1.0 - self.env_gain);
            }

            let scaled = *sample * self.env_gain;
            // Only engage soft polynomial ceiling on extreme transient overshoots near +/-1.0
            *sample = if scaled.abs() > 0.96 {
                self.limit_sample(scaled)
            } else {
                scaled
            };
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
