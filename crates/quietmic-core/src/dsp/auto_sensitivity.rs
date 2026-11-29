/// Intelligent Auto-Sensitivity and Dynamic Noise Floor Adapter.
///
/// Features:
/// 1. Continuous Minimum-Statistics Noise Floor Tracking:
///    Tracks the running background noise floor (fan, AC, room reverberation) across a 1.5s
///    sliding window without adapting upward into active speech vowels.
/// 2. Long-Term Speech Level Tracking:
///    Maintains rolling RMS estimate across active speech frames to distinguish whispers (-40 dBFS),
///    conversational speech (-20 dBFS), and loud shouting (-3 dBFS).
/// 3. Engine-Only Bounded Input Normalization (AGC):
///    Normalizes input to target -20 dBFS (0.10 linear) with a slow, bounded gain (+/-12 dB)
///    that FREEZES during silence/noise, then restores inverse gain on output to preserve natural dynamics.
/// 4. Dynamic Sensitivity & Suppression Tuning:
///    Relaxes suppression during loud speech to prevent harshness, and lowers gating thresholds
///    during whispering so quiet phonemes are never cut off.
#[derive(Debug, Clone)]
pub struct AutoSensitivityAdapter {
    enabled: bool,
    // Minimum-statistics noise floor tracker
    noise_floor_rms: f32,
    window_min_rms: f32,
    non_speech_min_rms: f32,
    non_speech_frames: usize,
    window_counter: usize,
    window_length_frames: usize, // 150 frames = 1.5 seconds at 10 ms/frame
    warmup_calibrated: bool,

    // Speech level tracker
    speech_level_rms: f32,
    speech_active: bool,
    speech_streak: u8,
    hangover_counter: usize,

    // Engine input normalization AGC
    current_input_gain: f32,
    target_input_gain: f32,
    target_speech_rms: f32, // 0.10 (-20 dBFS)

    // Manual override sensitivity threshold in dBFS (when enabled = false)
    manual_threshold_dbfs: f32,

    // Runtime telemetry
    last_input_peak_db: f32,
    last_noise_floor_db: f32,
    last_auto_gain_db: f32,
}

impl AutoSensitivityAdapter {
    pub const DEFAULT_TARGET_RMS: f32 = 0.10; // -20 dBFS
    pub const MIN_GAIN: f32 = 0.06;           // -24 dB headroom protection even for +12 dBFS USB shouting
    pub const MAX_GAIN: f32 = 1.50;           // +3.5 dB (bounded ceiling: never amplifies ambient noise floor)
    pub const HANGOVER_FRAMES: usize = 16;    // 160 ms hangover bridges natural syllables cleanly

    pub fn new() -> Self {
        Self {
            enabled: true,
            noise_floor_rms: 0.001, // -60 dBFS initial floor
            window_min_rms: 1.0,
            non_speech_min_rms: 1.0,
            non_speech_frames: 0,
            window_counter: 0,
            window_length_frames: 150,
            warmup_calibrated: false,
            speech_level_rms: 0.10, // -20 dBFS initial speech level
            speech_active: false,
            speech_streak: 0,
            hangover_counter: 0,
            current_input_gain: 1.0,
            target_input_gain: 1.0,
            target_speech_rms: Self::DEFAULT_TARGET_RMS,
            manual_threshold_dbfs: -50.0,
            last_input_peak_db: -100.0,
            last_noise_floor_db: -60.0,
            last_auto_gain_db: 0.0,
        }
    }

    pub fn default_preset() -> Self {
        Self::new()
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.target_input_gain = 1.0;
            self.current_input_gain = 1.0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_manual_threshold_dbfs(&mut self, dbfs: f32) {
        self.manual_threshold_dbfs = dbfs.clamp(-80.0, 0.0);
    }

    pub fn manual_threshold_dbfs(&self) -> f32 {
        self.manual_threshold_dbfs
    }

    pub fn reset(&mut self) {
        self.noise_floor_rms = 0.001;
        self.window_min_rms = 1.0;
        self.non_speech_min_rms = 1.0;
        self.non_speech_frames = 0;
        self.window_counter = 0;
        self.warmup_calibrated = false;
        self.speech_level_rms = 0.10;
        self.speech_active = false;
        self.speech_streak = 0;
        self.hangover_counter = 0;
        self.current_input_gain = 1.0;
        self.target_input_gain = 1.0;
        self.last_input_peak_db = -100.0;
        self.last_noise_floor_db = -60.0;
        self.last_auto_gain_db = 0.0;
    }

    /// Allows the downstream neural VAD to feed confirmed non-speech room noise frames back
    /// into the noise-floor estimator so loud stationary fans (e.g. -20 dBFS) calibrate fast
    /// without ever corrupting the floor during continuous human speech.
    pub fn observe_noise_hint(&mut self, frame_rms: f32) {
        if frame_rms > 1e-6 && frame_rms < 0.16 {
            self.non_speech_min_rms = self.non_speech_min_rms.min(frame_rms);
            self.non_speech_frames += 1;
            self.noise_floor_rms = (self.noise_floor_rms * 0.84 + frame_rms * 0.16).clamp(0.00005, 0.08);
            self.last_noise_floor_db = 20.0 * self.noise_floor_rms.log10();
        }
    }

    /// Analyzes an incoming 10 ms microphone frame, updates running minimum-statistics
    /// noise floor and speech RMS, and returns the recommended input gain and sensitivity threshold.
    pub fn update(&mut self, frame: &[f32]) -> (f32, f32, bool) {
        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        for &s in frame {
            let a = s.abs();
            if a > peak {
                peak = a;
            }
            sum_sq += a * a;
        }
        let frame_rms = (sum_sq / frame.len().max(1) as f32).sqrt().max(1e-6);

        // Update telemetry
        self.last_input_peak_db = if peak > 1e-5 { 20.0 * peak.log10() } else { -100.0 };

        // 1. Speech-immune Minimum-Statistics noise floor tracking:
        // Never allow continuous long speech without pauses to ratchet noise_floor_rms upward!
        self.window_min_rms = self.window_min_rms.min(frame_rms);
        if !self.speech_active || frame_rms < self.noise_floor_rms * 2.5 {
            self.non_speech_min_rms = self.non_speech_min_rms.min(frame_rms);
            self.non_speech_frames += 1;
        }
        self.window_counter += 1;
        if !self.warmup_calibrated && self.window_counter >= 25 {
            // Only lock initial warmup floor when quiet room ambient was observed (< -30 dBFS)
            if self.window_min_rms < 0.03 {
                self.noise_floor_rms = self.window_min_rms.clamp(0.00005, 0.03);
                self.warmup_calibrated = true;
                self.speech_active = false;
                self.hangover_counter = 0;
            }
        }
        if self.window_counter >= self.window_length_frames {
            if self.window_min_rms < self.noise_floor_rms {
                // Quieter noise floor observed -> adapt smoothly downward
                self.noise_floor_rms = (self.noise_floor_rms * 0.65 + self.window_min_rms * 0.35).clamp(0.00005, 0.03);
            } else if self.non_speech_frames >= 15 && self.non_speech_min_rms < 0.03 {
                // Update upward ONLY from confirmed genuine non-speech pauses (at least 150 ms)
                self.noise_floor_rms = (self.noise_floor_rms * 0.70 + self.non_speech_min_rms * 0.30).clamp(0.00005, 0.03);
            }
            self.window_min_rms = frame_rms;
            self.non_speech_min_rms = 1.0;
            self.non_speech_frames = 0;
            self.window_counter = 0;
        } else if frame_rms < self.noise_floor_rms {
            // Immediate downward tracking if acoustic floor drops
            self.noise_floor_rms = (self.noise_floor_rms * 0.90 + frame_rms * 0.10).clamp(0.00005, 0.03);
        } else if !self.speech_active && frame_rms < self.noise_floor_rms * 2.0 && frame_rms < 0.03 {
            // Smooth upward tracking of stationary ambient noise floor strictly during non-speech intervals
            self.noise_floor_rms = (self.noise_floor_rms + 0.06 * (frame_rms - self.noise_floor_rms)).clamp(0.00005, 0.03);
        }

        self.last_noise_floor_db = 20.0 * self.noise_floor_rms.log10();

        // 2. Speech activity detection
        let snr = frame_rms / self.noise_floor_rms;
        let crest_factor = peak / frame_rms;
        // True speech: either normal crest (< 5.6) immediately, or sustained (2+ frames) dynamic speech (< 9.0)
        // so single isolated room knocks/clicks never open the mic while natural/clipped speech stays uninterrupted.
        let raw_speech_candidate = snr > 2.6 && frame_rms > 0.003 && crest_factor < 9.0;
        if raw_speech_candidate {
            self.speech_streak = self.speech_streak.saturating_add(1);
        } else {
            self.speech_streak = 0;
        }
        let is_speech_instant = (snr > 2.6 && frame_rms > 0.003 && crest_factor < 5.6)
            || (self.speech_streak >= 2 && raw_speech_candidate)
            || (snr > 3.5 && frame_rms > 0.12 && crest_factor < 11.0);

        if is_speech_instant {
            self.hangover_counter = Self::HANGOVER_FRAMES;
            self.speech_active = true;
            // Track average speech loudness smoothly; adapt rapidly on loud peaks (> 0.18 RMS or > 0.42 peak)
            let is_loud = frame_rms > 0.18 || peak > 0.42;
            let env_rate = if is_loud && frame_rms > self.speech_level_rms { 0.30 } else { 0.03 };
            self.speech_level_rms += env_rate * (frame_rms - self.speech_level_rms);
            self.speech_level_rms = self.speech_level_rms.clamp(0.005, 2.0);
        } else if self.hangover_counter > 0 {
            self.hangover_counter -= 1;
            self.speech_active = true;
        } else {
            self.speech_active = false;
        }

        // 3. Engine Input Normalization AGC with immediate loud-peak headroom protection
        if self.enabled {
            let instant_peak_cap = if peak > 0.42 { 0.42 / peak } else { Self::MAX_GAIN };
            if self.speech_active {
                let is_soft_follow = frame_rms < 0.06;
                let effective_speech_rms = if is_soft_follow {
                    self.speech_level_rms.min(self.target_speech_rms)
                } else {
                    self.speech_level_rms
                };
                let rms_gain = self.target_speech_rms / effective_speech_rms;
                let desired_gain = rms_gain.min(instant_peak_cap).clamp(Self::MIN_GAIN, Self::MAX_GAIN);
                self.target_input_gain = desired_gain;
                // Ultra-fast downward attack on hot overload (> 0.42 peak or > 0.18 RMS) prevents frame-0 clipping;
                // fast release out of scream attenuation during soft follow-up speech prevents ducking quiet words.
                let is_loud_overload = peak > 0.42 || frame_rms > 0.18;
                let rate = if self.target_input_gain < self.current_input_gain && is_loud_overload {
                    0.75
                } else if is_soft_follow && self.current_input_gain < 0.98 {
                    0.48
                } else {
                    0.04
                };
                self.current_input_gain += rate * (self.target_input_gain - self.current_input_gain);
                // Hard safety ceiling so sudden scream never enters neural engine overloaded
                self.current_input_gain = self.current_input_gain.min(instant_peak_cap.max(Self::MIN_GAIN));
            } else if peak > 0.45 {
                // Sudden loud onset frame before hangover activates: still protect peak headroom immediately
                self.target_input_gain = instant_peak_cap.clamp(Self::MIN_GAIN, 1.0);
                self.current_input_gain = self.current_input_gain.min(self.target_input_gain);
            } else {
                // When speech stops: Target gain immediately resets to 1.0 (unity)
                // and decays smoothly back to 1.0 within 300 ms (rate = 0.10 per 10 ms frame).
                self.target_input_gain = 1.0;
                self.current_input_gain += 0.10 * (1.0 - self.current_input_gain);
            }
        } else {
            self.target_input_gain = 1.0;
            self.current_input_gain = 1.0;
        }

        self.last_auto_gain_db = 20.0 * self.current_input_gain.log10();

        // 4. Adaptive threshold in dBFS
        let threshold_dbfs = if self.enabled {
            // Dynamic threshold: 6 dB above minimum-statistics room noise floor so single isolated
            // background noises never pass, while whispers (-35 dBFS) remain protected down to -54 dBFS
            (self.last_noise_floor_db + 6.0).clamp(-54.0, -34.0)
        } else {
            self.manual_threshold_dbfs
        };

                (self.current_input_gain, threshold_dbfs, self.speech_active)
    }

    #[inline]
    pub fn current_gain(&self) -> f32 {
        self.current_input_gain
    }

    #[inline]
    pub fn noise_floor_db(&self) -> f32 {
        self.last_noise_floor_db
    }

    #[inline]
    pub fn auto_gain_db(&self) -> f32 {
        self.last_auto_gain_db
    }

    #[inline]
    pub fn input_peak_db(&self) -> f32 {
        self.last_input_peak_db
    }

    #[inline]
    pub fn is_speech_active(&self) -> bool {
        self.speech_active
    }
}

impl Default for AutoSensitivityAdapter {
    fn default() -> Self {
        Self::new()
    }
}
