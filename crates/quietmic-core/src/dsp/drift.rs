/// Adaptive Clock Drift Compensator.
/// Maintains constant latency and eliminates buffer overrun/underrun caused by independent crystal
/// clock drift between input capture hardware and output virtual audio hardware over long sessions (1h+).
#[derive(Debug, Clone)]
pub struct DriftCompensator {
    target_fill: f32,
    smoothed_fill: f32,
    smoothing_factor: f32,
    drift_threshold: f32,
    consecutive_adjustments: usize,
}

impl DriftCompensator {
    /// Creates a new DriftCompensator.
    ///
    /// # Arguments
    /// * `target_fill_samples` - Desired steady-state buffer fullness in samples (e.g. 960 = 2 frames of 480).
    /// * `tolerance_samples` - Allowable buffer deviation before drift compensation engages (e.g. 240 samples = 0.5 frame).
    pub fn new(target_fill_samples: usize, tolerance_samples: usize) -> Self {
        Self {
            target_fill: target_fill_samples as f32,
            smoothed_fill: target_fill_samples as f32,
            smoothing_factor: 0.03,
            drift_threshold: tolerance_samples as f32,
            consecutive_adjustments: 0,
        }
    }

    /// Default configuration for 48 kHz 10 ms frames with 3-frame target cushion (30 ms)
    /// and +/-10.4 ms tolerance window (`[940, 1940]`) so normal USB/WASAPI jitter stays transparent
    /// while sustained crystal drift up to +/-2000+ ppm stays safely bounded forever.
    pub fn default_48k() -> Self {
        Self::new(1440, 500)
    }

    /// Low-latency configuration for real-time virtual mic streaming: 2-frame target cushion (20 ms)
    /// and +/-6.7 ms tolerance (`[640, 1280]`) so 10 ms WASAPI callbacks never starve while keeping latency ~20 ms.
    pub fn low_latency_48k() -> Self {
        Self::new(960, 320)
    }

    /// Updates observed buffer fill count and returns the sample adjustment count (-1, 0, or +1).
    /// - `0`: No adjustment needed (clocks are aligned).
    /// - `-1`: Buffer is accumulating samples (input faster than output); drop 1 smoothed sample.
    /// - `+1`: Buffer is draining samples (input slower than output); insert 1 interpolated sample.
    pub fn update(&mut self, current_fill: usize) -> i32 {
        self.smoothed_fill += self.smoothing_factor * (current_fill as f32 - self.smoothed_fill);
        let error = self.smoothed_fill - self.target_fill;
        let abs_err = error.abs();

        if abs_err > self.drift_threshold {
            let ratio = abs_err / self.drift_threshold.max(1.0);
            let interval = if ratio >= 1.25 {
                1 // Rapid drift tracking (> 1000 ppm USB crystal mismatch or bursts)
            } else if ratio >= 1.12 {
                3 // Strong USB crystal drift (~694 ppm)
            } else if ratio >= 1.04 {
                7 // Moderate USB crystal drift (~298 ppm)
            } else {
                16 // Gentle tracking (~130 ppm)
            };

            self.consecutive_adjustments += 1;
            if self.consecutive_adjustments >= interval {
                self.consecutive_adjustments = 0;
                if error > 0.0 {
                    self.smoothed_fill -= 1.0;
                    return -1;
                } else {
                    self.smoothed_fill += 1.0;
                    return 1;
                }
            }
        } else {
            self.consecutive_adjustments = 0;
        }

        0
    }

    /// Picks the minimum-slope index inside the middle region of `frame` so dropping/inserting
    /// a sample occurs at the flattest crest/trough point with virtually zero audible click.
    #[inline]
    pub fn find_min_slope_idx(frame: &[f32]) -> usize {
        let start = (frame.len() / 4).max(1);
        let end = (frame.len() * 3 / 4).min(frame.len().saturating_sub(2)).max(start);
        let mut best_idx = frame.len() / 2;
        let mut min_slope = f32::INFINITY;
        for i in start..=end {
            let slope = (frame[i + 1] - frame[i - 1]).abs();
            if slope < min_slope {
                min_slope = slope;
                best_idx = i;
            }
        }
        best_idx
    }

    /// Blends out one sample at `idx` in-place across `buf[..len]` -> returns `len - 1`.
    #[inline]
    pub fn drop_sample_smooth_in_place(buf: &mut [f32], len: usize, idx: usize) -> usize {
        if len < 4 || idx + 2 >= len {
            return len;
        }
        buf[idx] = 0.5 * (buf[idx] + buf[idx + 1]);
        buf.copy_within((idx + 2)..len, idx + 1);
        len - 1
    }

    /// Inserts one interpolated sample at `idx` in-place across `buf[..len]` (requires `buf.len() > len`).
    #[inline]
    pub fn insert_sample_smooth_in_place(buf: &mut [f32], len: usize, idx: usize) -> usize {
        if len < 4 || idx == 0 || idx >= len || len >= buf.len() {
            return len;
        }
        let inserted = 0.5 * (buf[idx - 1] + buf[idx]);
        buf.copy_within(idx..len, idx + 1);
        buf[idx] = inserted;
        len + 1
    }

    /// Adjusts an audio frame using minimum-slope linear interpolation when drift correction triggers.
    /// Returns the new frame length (original length - 1, original length, or original length + 1).
    pub fn adjust_frame(&mut self, frame: &[f32], output: &mut Vec<f32>, current_fill: usize) {
        let adj = self.update(current_fill);
        output.clear();

        if adj == 0 || frame.len() < 4 {
            output.extend_from_slice(frame);
        } else if adj < 0 {
            let mid = Self::find_min_slope_idx(frame);
            output.extend_from_slice(&frame[..mid]);
            let blended = 0.5 * (frame[mid] + frame[mid + 1]);
            output.push(blended);
            if mid + 2 < frame.len() {
                output.extend_from_slice(&frame[mid + 2..]);
            }
        } else {
            let mid = Self::find_min_slope_idx(frame);
            output.extend_from_slice(&frame[..mid]);
            let inserted = 0.5 * (frame[mid - 1] + frame[mid]);
            output.push(inserted);
            output.extend_from_slice(&frame[mid..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_drift_correction_under_stress() {
        let mut compensator = DriftCompensator::new(100, 20);
        let frame = vec![0.5f32; 480];
        let mut out = Vec::with_capacity(500);

        // Simulate steady buffer
        for _ in 0..50 {
            compensator.adjust_frame(&frame, &mut out, 100);
            assert_eq!(out.len(), 480);
        }

        // Simulate high buffer overfill (e.g. 150 > target 100 + threshold 20)
        let mut dropped = false;
        for _ in 0..100 {
            compensator.adjust_frame(&frame, &mut out, 160);
            if out.len() == 479 {
                dropped = true;
                break;
            }
        }
        assert!(dropped, "Drift compensator failed to drop sample on buffer overfill");
    }

    #[test]
    fn test_drift_minimum_slope_preserves_smooth_sine() {
        let mut compensator = DriftCompensator::new(100, 10);
        let sine: Vec<f32> = (0..480)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 250.0 * (i as f32 / 48000.0)).sin())
            .collect();
        let mut out = Vec::with_capacity(500);
        for _ in 0..100 {
            compensator.adjust_frame(&sine, &mut out, 200);
            if out.len() == 479 {
                let max_diff = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
                assert!(max_diff < 0.025, "Drift sample drop caused step discontinuity: {}", max_diff);
                return;
            }
        }
        panic!("Expected drift drop adjustment");
    }
}
