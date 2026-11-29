use crate::audio::device::DeviceManager;
use crate::dsp::crossfade::{CrossfadeMode, CrossfadeSwitch};
use crate::dsp::drift::DriftCompensator;
use crate::dsp::howling::HowlingDetector;
use crate::dsp::limiter::SoftLimiter;
use crate::dsp::resampler::AudioResampler;
use cpal::traits::{DeviceTrait, StreamTrait};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::HeapRb;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Status summary of the Live Test monitoring system reported to UI and IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveMonitorStatus {
    pub is_active: bool,
    pub ab_mode: String, // "Cleaned" or "Original"
    pub volume: f32,     // 0.0 to 1.0
    pub feedback_detected: bool,
    pub selected_device: Option<String>,
    pub error_message: Option<String>,
}

/// Stateful drift-compensated ring-buffer puller for LiveMonitor.
/// Keeps A/B raw and cleaned buffers aligned around a 40 ms pre-roll target across
/// hours of continuous streaming without 480-sample drops or buffer starvation clicks.
pub struct LiveMonitorPuller {
    primed: bool,
    pre_roll: usize,
    drift: DriftCompensator,
}

impl LiveMonitorPuller {
    pub fn new(pre_roll: usize) -> Self {
        Self {
            primed: false,
            pre_roll,
            drift: DriftCompensator::new(pre_roll, 280),
        }
    }

    pub fn is_primed(&self) -> bool {
        self.primed
    }

    /// Pulls `input_needed` aligned A/B samples into `scratch_raw` and `scratch_clean`
    /// using smooth minimum-slope +/-1 sample clock-drift compensation.
    pub fn pull(
        &mut self,
        r_lock: &mut ringbuf::HeapCons<f32>,
        c_lock: &mut ringbuf::HeapCons<f32>,
        input_needed: usize,
        scratch_raw: &mut [f32],
        scratch_clean: &mut [f32],
    ) -> bool {
        let avail = r_lock.occupied_len().min(c_lock.occupied_len());

        if !self.primed {
            if avail >= self.pre_roll {
                self.primed = true;
            } else {
                return false;
            }
        }

        // Emergency safety cap only if OS thread pause caused > 300 ms backup
        if avail > 14400 {
            let to_drop = avail - 3840;
            for _ in 0..to_drop {
                let _ = r_lock.try_pop();
                let _ = c_lock.try_pop();
            }
        }

        let avail_now = r_lock.occupied_len().min(c_lock.occupied_len());
        let adj = self.drift.update(avail_now);
        let pop_target = if adj < 0 && avail_now > input_needed && input_needed + 1 < scratch_raw.len() {
            input_needed + 1
        } else if adj > 0 && input_needed >= 8 {
            input_needed - 1
        } else {
            input_needed
        };

        let to_read = pop_target.min(avail_now);
        for i in 0..to_read {
            scratch_raw[i] = r_lock.try_pop().unwrap_or(0.0);
            scratch_clean[i] = c_lock.try_pop().unwrap_or(0.0);
        }

        if to_read < pop_target {
            let fade = to_read.min(48);
            if fade > 0 {
                let start = to_read - fade;
                for j in 0..fade {
                    let scale = 1.0 - ((j + 1) as f32 / fade as f32);
                    scratch_raw[start + j] *= scale;
                    scratch_clean[start + j] *= scale;
                }
            }
            scratch_raw[to_read..input_needed].fill(0.0);
            scratch_clean[to_read..input_needed].fill(0.0);
            self.primed = false;
            return true;
        }

        if to_read > input_needed {
            let min_idx = DriftCompensator::find_min_slope_idx(&scratch_clean[..to_read]);
            let _ = DriftCompensator::drop_sample_smooth_in_place(scratch_raw, to_read, min_idx);
            let _ = DriftCompensator::drop_sample_smooth_in_place(scratch_clean, to_read, min_idx);
        } else if to_read < input_needed {
            let min_idx = DriftCompensator::find_min_slope_idx(&scratch_clean[..to_read]);
            let _ = DriftCompensator::insert_sample_smooth_in_place(scratch_raw, to_read, min_idx);
            let _ = DriftCompensator::insert_sample_smooth_in_place(scratch_clean, to_read, min_idx);
        }
        true
    }
}

/// SPSC Ring buffer tap endpoints used to send raw and cleaned frames from the
/// main audio worker thread to the live monitor playback stream without locks or allocations.
pub struct LiveMonitorTapProducers {
    pub is_active: Arc<AtomicBool>,
    pub raw_prod: ringbuf::HeapProd<f32>,
    pub clean_prod: ringbuf::HeapProd<f32>,
}

impl LiveMonitorTapProducers {
    /// Pushes a processed 10 ms audio frame to the monitor stream if Live Test is active.
    /// Strict real-time guarantee: No allocations, no locks, no logging, no panics.
    #[inline(always)]
    pub fn push_frame(&mut self, raw: &[f32], clean: &[f32]) {
        if !self.is_active.load(Ordering::Relaxed) {
            return;
        }

        let len = raw.len().min(clean.len());
        for i in 0..len {
            let _ = self.raw_prod.try_push(raw[i]);
            let _ = self.clean_prod.try_push(clean[i]);
        }
    }
}

/// Real-time Live Test Monitor Controller.
/// Manages the monitor output stream to headphones, A/B crossfading,
/// volume scaling, ear-protection soft limiting, and feedback howling detection.
pub struct LiveMonitorController {
    is_active: Arc<AtomicBool>,
    ab_mode: Arc<AtomicU8>,       // 0 = Cleaned, 1 = Original
    volume_bits: Arc<AtomicU32>,   // f32::to_bits
    feedback_detected: Arc<AtomicBool>,
    last_activity: Arc<parking_lot::Mutex<Instant>>,
    selected_device_name: Arc<parking_lot::Mutex<Option<String>>>,
    last_error: Arc<parking_lot::Mutex<Option<String>>>,
    stream: Option<cpal::Stream>,
    raw_cons: Arc<parking_lot::Mutex<ringbuf::HeapCons<f32>>>,
    clean_cons: Arc<parking_lot::Mutex<ringbuf::HeapCons<f32>>>,
}

// Thread-safe handles
unsafe impl Send for LiveMonitorController {}
unsafe impl Sync for LiveMonitorController {}

impl LiveMonitorController {
    pub const BUFFER_CAPACITY: usize = 19200; // 400 ms headroom at 48 kHz
    pub const SAMPLE_RATE_48K: u32 = 48000;
    pub const PRE_ROLL_SAMPLES: usize = 2400; // 50 ms cushion at 48 kHz prevents USB WASAPI tearing/clicking

    pub fn new() -> (Self, LiveMonitorTapProducers) {
        let is_active = Arc::new(AtomicBool::new(false));
        let ab_mode = Arc::new(AtomicU8::new(0)); // Cleaned by default
        let volume_bits = Arc::new(AtomicU32::new(0.50f32.to_bits())); // 50% volume default
        let feedback_detected = Arc::new(AtomicBool::new(false));
        let last_activity = Arc::new(parking_lot::Mutex::new(Instant::now()));
        let selected_device_name = Arc::new(parking_lot::Mutex::new(None));
        let last_error = Arc::new(parking_lot::Mutex::new(None));

        let raw_rb = HeapRb::<f32>::new(Self::BUFFER_CAPACITY);
        let clean_rb = HeapRb::<f32>::new(Self::BUFFER_CAPACITY);
        let (raw_prod, raw_cons) = raw_rb.split();
        let (clean_prod, clean_cons) = clean_rb.split();

        let tap_producers = LiveMonitorTapProducers {
            is_active: Arc::clone(&is_active),
            raw_prod,
            clean_prod,
        };

        let controller = Self {
            is_active,
            ab_mode,
            volume_bits,
            feedback_detected,
            last_activity,
            selected_device_name,
            last_error,
            stream: None,
            raw_cons: Arc::new(parking_lot::Mutex::new(raw_cons)),
            clean_cons: Arc::new(parking_lot::Mutex::new(clean_cons)),
        };

        (controller, tap_producers)
    }

    /// Creates a fresh pair of tap producers connected to the controller's consumers.
    /// Used when restarting AudioStreamController.
    pub fn create_new_tap(&mut self) -> LiveMonitorTapProducers {
        let raw_rb = HeapRb::<f32>::new(Self::BUFFER_CAPACITY);
        let clean_rb = HeapRb::<f32>::new(Self::BUFFER_CAPACITY);
        let (raw_prod, raw_cons) = raw_rb.split();
        let (clean_prod, clean_cons) = clean_rb.split();

        *self.raw_cons.lock() = raw_cons;
        *self.clean_cons.lock() = clean_cons;

        LiveMonitorTapProducers {
            is_active: Arc::clone(&self.is_active),
            raw_prod,
            clean_prod,
        }
    }

    /// Starts live monitoring through the chosen physical output device (headphones/speakers).
    /// Strictly verifies that VB-CABLE is NOT selected.
    pub fn start(
        &mut self,
        device_manager: &DeviceManager,
        output_device_name: Option<&str>,
    ) -> Result<(), String> {
        self.stop();

        // 1. Resolve output device
        let dev = device_manager.get_monitoring_output_device(output_device_name)?;
        let name = dev.name().unwrap_or_else(|_| "Default Audio Output".to_string());

        // Safety verification: Exclude virtual mic devices ("180Hz Mic" / VB-CABLE) from ever receiving monitor audio
        if crate::audio::device::is_virtual_audio_device_name(&name) {
            return Err("Cannot use 180Hz Mic / VB-CABLE as live test monitor. Please select your headphones or speakers.".to_string());
        }

        tracing::info!("Starting Live Test monitor stream to: {}", name);
        *self.selected_device_name.lock() = Some(name.clone());
        *self.last_error.lock() = None;
        self.feedback_detected.store(false, Ordering::Relaxed);
        *self.last_activity.lock() = Instant::now();

        // Drain any stale samples in buffers
        if let Some(mut r) = self.raw_cons.try_lock() {
            while r.try_pop().is_some() {}
        }
        if let Some(mut c) = self.clean_cons.try_lock() {
            while c.try_pop().is_some() {}
        }

        // 2. Query output configuration
        let config = dev.default_output_config()
            .map_err(|e| format!("Failed to read monitor device configuration: {}", e))?;
        let target_sample_rate = config.sample_rate().0;
        let channels = (config.channels() as usize).max(1);
        let sample_format = config.sample_format();

        // 3. Setup DSP helpers
        let crossfade = CrossfadeSwitch::new(Self::SAMPLE_RATE_48K as f32, 15.0);
        let howling_detector = HowlingDetector::default_48k();
        let limiter = SoftLimiter::default_preset();

        // Resampler if headphones operate at non-48kHz (e.g. 44.1 kHz, 96 kHz)
        let resampler = if target_sample_rate != Self::SAMPLE_RATE_48K {
            Some(AudioResampler::new(Self::SAMPLE_RATE_48K, target_sample_rate, 480)?)
        } else {
            None
        };

        // Create shared resources in module-safe closures
        struct MonitorRenderState {
            is_active: Arc<AtomicBool>,
            ab_mode: Arc<AtomicU8>,
            volume_bits: Arc<AtomicU32>,
            feedback: Arc<AtomicBool>,
            last_error: Arc<parking_lot::Mutex<Option<String>>>,
            raw_cons: Arc<parking_lot::Mutex<ringbuf::HeapCons<f32>>>,
            clean_cons: Arc<parking_lot::Mutex<ringbuf::HeapCons<f32>>>,
            puller: LiveMonitorPuller,
            crossfade: CrossfadeSwitch,
            howling_detector: HowlingDetector,
            limiter: SoftLimiter,
            resampler: Option<AudioResampler>,
            channels: usize,
            target_sample_rate: u32,
            scratch_raw: Vec<f32>,
            scratch_clean: Vec<f32>,
            scratch_blended: Vec<f32>,
            scratch_resampled: Vec<f32>,
        }

        impl MonitorRenderState {
            const MAX_SCRATCH: usize = 4096;

            fn fill_next_chunk(&mut self, data_len: usize) -> Option<usize> {
                if !self.is_active.load(Ordering::Relaxed) {
                    return None;
                }
                let volume = f32::from_bits(self.volume_bits.load(Ordering::Relaxed));
                let num_frames_needed = (data_len / self.channels).min(Self::MAX_SCRATCH);
                let target_ab = if self.ab_mode.load(Ordering::Relaxed) == 1 {
                    CrossfadeMode::Original
                } else {
                    CrossfadeMode::Cleaned
                };
                self.crossfade.set_mode(target_ab);

                let input_needed = if self.resampler.is_some() {
                    ((num_frames_needed as f64
                        * (LiveMonitorController::SAMPLE_RATE_48K as f64 / self.target_sample_rate as f64))
                        .ceil() as usize)
                        .clamp(1, Self::MAX_SCRATCH.saturating_sub(2))
                } else {
                    num_frames_needed.min(Self::MAX_SCRATCH.saturating_sub(2))
                };

                let pulled = if let (Some(mut r_lock), Some(mut c_lock)) =
                    (self.raw_cons.try_lock(), self.clean_cons.try_lock())
                {
                    self.puller.pull(
                        &mut r_lock,
                        &mut c_lock,
                        input_needed,
                        &mut self.scratch_raw,
                        &mut self.scratch_clean,
                    )
                } else {
                    false
                };
                if !pulled {
                    return None;
                }

                self.crossfade.process_frame(
                    &self.scratch_raw[..input_needed],
                    &self.scratch_clean[..input_needed],
                    &mut self.scratch_blended[..input_needed],
                );

                if self.howling_detector.detect(&self.scratch_blended[..input_needed]) {
                    self.feedback.store(true, Ordering::Relaxed);
                    if let Some(mut err_lock) = self.last_error.try_lock() {
                        *err_lock = Some(
                            "Acoustic feedback (howling) detected! Monitor was automatically muted to protect your hearing. Please use headphones.".to_string(),
                        );
                    }
                    self.scratch_blended[..input_needed].fill(0.0);
                } else if self.feedback.load(Ordering::Relaxed) {
                    self.feedback.store(false, Ordering::Relaxed);
                    if let Some(mut err_lock) = self.last_error.try_lock() {
                        *err_lock = None;
                    }
                }

                for s in self.scratch_blended[..input_needed].iter_mut() {
                    *s *= volume;
                }
                self.limiter.process_slice(&mut self.scratch_blended[..input_needed]);

                if let Some(ref mut rs) = self.resampler {
                    self.scratch_resampled.clear();
                    if rs.process(&self.scratch_blended[..input_needed], &mut self.scratch_resampled).is_err() {
                        self.scratch_resampled.clear();
                        self.scratch_resampled.extend_from_slice(&self.scratch_blended[..input_needed]);
                    }
                }
                Some(input_needed)
            }

            #[inline]
            fn output_slice(&self, input_needed: usize) -> &[f32] {
                if self.resampler.is_some() {
                    &self.scratch_resampled
                } else {
                    &self.scratch_blended[..input_needed]
                }
            }
        }

        let mut render_state = MonitorRenderState {
            is_active: Arc::clone(&self.is_active),
            ab_mode: Arc::clone(&self.ab_mode),
            volume_bits: Arc::clone(&self.volume_bits),
            feedback: Arc::clone(&self.feedback_detected),
            last_error: Arc::clone(&self.last_error),
            raw_cons: Arc::clone(&self.raw_cons),
            clean_cons: Arc::clone(&self.clean_cons),
            puller: LiveMonitorPuller::new(Self::PRE_ROLL_SAMPLES),
            crossfade,
            howling_detector,
            limiter,
            resampler,
            channels,
            target_sample_rate,
            scratch_raw: vec![0.0f32; MonitorRenderState::MAX_SCRATCH],
            scratch_clean: vec![0.0f32; MonitorRenderState::MAX_SCRATCH],
            scratch_blended: vec![0.0f32; MonitorRenderState::MAX_SCRATCH],
            scratch_resampled: Vec::with_capacity(MonitorRenderState::MAX_SCRATCH * 2),
        };

        // 4. Build Output Stream
        let err_cb_active = Arc::clone(&self.is_active);
        let err_cb_error = Arc::clone(&self.last_error);

        let stream = match sample_format {
            cpal::SampleFormat::I16 => {
                dev.build_output_stream(
                    &config.into(),
                    move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                        let Some(input_needed) = render_state.fill_next_chunk(data.len()) else {
                            data.fill(0);
                            return;
                        };
                        let ch_cnt = render_state.channels;
                        let out_slice = render_state.output_slice(input_needed);
                        for (out_idx, frame) in data.chunks_exact_mut(ch_cnt).enumerate() {
                            let sample_f = if out_idx < out_slice.len() { out_slice[out_idx] } else { 0.0 };
                            let sample_i16 = (sample_f.clamp(-1.0, 1.0) * 32767.0) as i16;
                            for ch in frame.iter_mut() {
                                *ch = sample_i16;
                            }
                        }
                    },
                    move |err| {
                        tracing::warn!("Monitor playback stream error: {}", err);
                        err_cb_active.store(false, Ordering::Relaxed);
                        *err_cb_error.lock() = Some(format!("Monitor device error: {}", err));
                    },
                    None,
                )
            }
            _ => {
                dev.build_output_stream(
                    &config.into(),
                    move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                        let Some(input_needed) = render_state.fill_next_chunk(data.len()) else {
                            data.fill(0.0);
                            return;
                        };
                        let ch_cnt = render_state.channels;
                        let out_slice = render_state.output_slice(input_needed);
                        for (out_idx, frame) in data.chunks_exact_mut(ch_cnt).enumerate() {
                            let sample = if out_idx < out_slice.len() { out_slice[out_idx] } else { 0.0 };
                            for ch in frame.iter_mut() {
                                *ch = sample;
                            }
                        }
                    },
                    move |err| {
                        tracing::warn!("Monitor playback stream error (device may have disconnected): {}", err);
                        err_cb_active.store(false, Ordering::Relaxed);
                        *err_cb_error.lock() = Some(format!("Monitor device error: {}", err));
                    },
                    None,
                )
            }
        }.map_err(|e| format!("Failed to create monitor playback stream: {}", e))?;

        stream.play().map_err(|e| format!("Failed to start monitor stream: {}", e))?;
        self.stream = Some(stream);
        self.is_active.store(true, Ordering::Relaxed);

        Ok(())
    }

    /// Stops live monitoring and drops the audio stream immediately.
    pub fn stop(&mut self) {
        self.is_active.store(false, Ordering::Relaxed);
        if let Some(st) = self.stream.take() {
            let _ = st.pause();
            drop(st);
        }
        tracing::info!("Live Test monitor stopped and stream dropped");
    }

    /// Toggles A/B crossfade between Cleaned (denoised) and Original (raw).
    pub fn set_ab_mode(&self, mode: CrossfadeMode) {
        let val = match mode {
            CrossfadeMode::Cleaned => 0,
            CrossfadeMode::Original => 1,
        };
        self.ab_mode.store(val, Ordering::Relaxed);
        *self.last_activity.lock() = Instant::now();
    }

    /// Sets monitor volume (0.0 to 1.0, clamped).
    pub fn set_volume(&self, volume: f32) {
        let v = volume.clamp(0.0, 1.0);
        self.volume_bits.store(v.to_bits(), Ordering::Relaxed);
        *self.last_activity.lock() = Instant::now();
    }

    /// Returns current status for UI updates.
    pub fn get_status(&mut self) -> LiveMonitorStatus {
        let is_active = self.is_active.load(Ordering::Relaxed);
        let ab_val = self.ab_mode.load(Ordering::Relaxed);
        let volume = f32::from_bits(self.volume_bits.load(Ordering::Relaxed));
        let feedback_detected = self.feedback_detected.load(Ordering::Relaxed);

        LiveMonitorStatus {
            is_active,
            ab_mode: if ab_val == 1 { "Original".to_string() } else { "Cleaned".to_string() },
            volume,
            feedback_detected,
            selected_device: self.selected_device_name.lock().clone(),
            error_message: self.last_error.lock().clone(),
        }
    }
}

impl Drop for LiveMonitorController {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_live_monitor_initial_state() {
        let (mut controller, _) = LiveMonitorController::new();
        let status = controller.get_status();
        assert!(!status.is_active);
        assert_eq!(status.ab_mode, "Cleaned");
        assert_eq!(status.volume, 0.50);
        assert!(!status.feedback_detected);
    }

    #[test]
    fn test_live_monitor_ab_mode_switching() {
        let (mut controller, _) = LiveMonitorController::new();

        controller.set_ab_mode(CrossfadeMode::Original);
        let s1 = controller.get_status();
        assert_eq!(s1.ab_mode, "Original");

        controller.set_ab_mode(CrossfadeMode::Cleaned);
        let s2 = controller.get_status();
        assert_eq!(s2.ab_mode, "Cleaned");
    }

    #[test]
    fn test_live_monitor_volume_bounds() {
        let (mut controller, _) = LiveMonitorController::new();

        controller.set_volume(0.85);
        assert!((controller.get_status().volume - 0.85).abs() < 1e-4);

        // Clamp tests
        controller.set_volume(1.5);
        assert_eq!(controller.get_status().volume, 1.0);

        controller.set_volume(-0.5);
        assert_eq!(controller.get_status().volume, 0.0);
    }
}
