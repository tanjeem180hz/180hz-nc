use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub default_sample_rate: u32,
    pub channels: u16,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VirtualDeviceStatus {
    pub is_installed: bool,
    pub cable_input_name: Option<String>,
    pub cable_output_name: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DeviceManager;

/// Returns true if a capture endpoint name refers to the 180hz nc virtual microphone
/// (supports both branded "180Hz Mic" and legacy VB-CABLE "CABLE Output").
pub fn is_virtual_mic_capture_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    (lower.contains("180hz mic") && !lower.contains("180hz mic input"))
        || lower.contains("180hz virtual mic")
        || lower.contains("cable output")
        || (lower.contains("cable") && lower.contains("vb-audio") && !lower.contains("input"))
}

/// Returns true if a render endpoint name refers to the internal virtual mic sink
/// (supports both branded "180Hz Mic Input" and legacy VB-CABLE "CABLE Input").
pub fn is_virtual_mic_render_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("180hz mic input")
        || lower.contains("180hz virtual input")
        || lower.contains("cable input")
        || (lower.contains("cable") && lower.contains("vb-audio") && !lower.contains("output"))
}

/// Returns true if a device name belongs to any 180Hz virtual mic or VB-CABLE endpoint.
pub fn is_virtual_audio_device_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    is_virtual_mic_capture_name(name)
        || is_virtual_mic_render_name(name)
        || lower.contains("180hz mic")
        || lower.contains("vb-audio")
}

impl DeviceManager {
    pub fn new() -> Self {
        Self
    }

    /// Lists all available audio input (microphone) devices.
    pub fn list_input_devices(&self) -> Result<Vec<AudioDeviceInfo>, String> {
        let host = cpal::default_host();
        let default_device_name = host.default_input_device()
            .and_then(|d| d.name().ok());

        let mut devices = Vec::new();
        let input_devices = host.input_devices()
            .map_err(|e| format!("Failed to enumerate input devices: {}", e))?;

        for dev in input_devices {
            if let Ok(name) = dev.name() {
                // Filter out virtual mic capture endpoint ("180Hz Mic" / "CABLE Output") to avoid feedback loops
                if is_virtual_mic_capture_name(&name) {
                    continue;
                }

                let default_config = dev.default_input_config().ok();
                let sample_rate = default_config.as_ref().map(|c| c.sample_rate().0).unwrap_or(48000);
                let channels = default_config.as_ref().map(|c| c.channels()).unwrap_or(1);
                let is_default = default_device_name.as_deref() == Some(&name);

                devices.push(AudioDeviceInfo {
                    id: name.clone(),
                    name,
                    default_sample_rate: sample_rate,
                    channels,
                    is_default,
                });
            }
        }

        Ok(devices)
    }

    /// Checks whether VB-CABLE virtual audio device is installed and ready.
    /// In VB-CABLE architecture:
    /// - "CABLE Input" is a Playback device (where 180Hz NC writes cleaned audio).
    /// - "CABLE Output" is a Recording device (where Zoom/Meet/Discord select as mic).
    pub fn check_virtual_cable(&self) -> VirtualDeviceStatus {
        let host = cpal::default_host();
        let mut cable_input = None;
        let mut cable_output = None;

        // Check output devices (180Hz NC sends cleaned audio here)
        if let Ok(outputs) = host.output_devices() {
            for dev in outputs {
                if let Ok(name) = dev.name() {
                    if is_virtual_mic_render_name(&name) {
                        cable_input = Some(name);
                        break;
                    }
                }
            }
        }

        // Check input devices (Zoom/Meet/Discord receive cleaned audio from here)
        if let Ok(inputs) = host.input_devices() {
            for dev in inputs {
                if let Ok(name) = dev.name() {
                    if is_virtual_mic_capture_name(&name) {
                        cable_output = Some(name);
                        break;
                    }
                }
            }
        }

        let is_installed = cable_input.is_some() || cable_output.is_some();
        VirtualDeviceStatus {
            is_installed,
            cable_input_name: cable_input,
            cable_output_name: cable_output,
        }
    }

    /// Finds a named input device or falls back to default.
    pub fn get_input_device(&self, name_opt: Option<&str>) -> Result<cpal::Device, String> {
        let host = cpal::default_host();
        if let Some(target_name) = name_opt {
            if let Ok(inputs) = host.input_devices() {
                for dev in inputs {
                    if let Ok(name) = dev.name() {
                        if name == target_name {
                            return Ok(dev);
                        }
                    }
                }
            }
        }

        host.default_input_device()
            .ok_or_else(|| "No default audio input device found".to_string())
    }

    /// Finds the VB-CABLE input device (render endpoint) to write cleaned audio into.
    pub fn get_virtual_cable_input(&self) -> Result<cpal::Device, String> {
        let host = cpal::default_host();
        let outputs = host.output_devices()
            .map_err(|e| format!("Failed to enumerate output devices: {}", e))?;

        for dev in outputs {
            if let Ok(name) = dev.name() {
                if is_virtual_mic_render_name(&name) {
                    return Ok(dev);
                }
            }
        }

        Err("Virtual microphone sink ('180Hz Mic Input' / 'CABLE Input') not detected. Please run the 180hz nc installer.".to_string())
    }

    /// Finds the default output device (speakers or headphones) for AEC reference or Speaker Denoise.
    pub fn get_default_output_device(&self) -> Result<cpal::Device, String> {
        let host = cpal::default_host();
        host.default_output_device()
            .ok_or_else(|| "No default audio output device found".to_string())
    }

    /// Lists all physical output (headphones, speakers) devices available for monitoring.
    /// Strictly filters out VB-CABLE devices to prevent accidental feedback into virtual mic.
    pub fn list_output_devices(&self) -> Result<Vec<AudioDeviceInfo>, String> {
        let host = cpal::default_host();
        let default_device_name = host.default_output_device()
            .and_then(|d| d.name().ok());

        let mut devices = Vec::new();
        let output_devices = host.output_devices()
            .map_err(|e| format!("Failed to enumerate output devices: {}", e))?;

        for dev in output_devices {
            if let Ok(name) = dev.name() {
                // Strictly exclude virtual mics/cables from monitoring output
                if is_virtual_audio_device_name(&name) {
                    continue;
                }

                let default_config = dev.default_output_config().ok();
                let sample_rate = default_config.as_ref().map(|c| c.sample_rate().0).unwrap_or(48000);
                let channels = default_config.as_ref().map(|c| c.channels()).unwrap_or(2);
                let is_default = default_device_name.as_deref() == Some(&name);

                devices.push(AudioDeviceInfo {
                    id: name.clone(),
                    name,
                    default_sample_rate: sample_rate,
                    channels,
                    is_default,
                });
            }
        }

        Ok(devices)
    }

    /// Finds a named output device or falls back to system default.
    pub fn get_output_device(&self, name_opt: Option<&str>) -> Result<cpal::Device, String> {
        self.get_monitoring_output_device(name_opt)
    }

    /// Finds a physical output device for live headphone monitoring.
    /// Strictly excludes VB-CABLE to prevent audio feedback loops.
    pub fn get_monitoring_output_device(&self, name_opt: Option<&str>) -> Result<cpal::Device, String> {
        let host = cpal::default_host();
        if let Some(target_name) = name_opt {
            let target_trimmed = target_name.trim();
            if !target_trimmed.is_empty() {
                if let Ok(outputs) = host.output_devices() {
                    for dev in outputs {
                        if let Ok(name) = dev.name() {
                            if name == target_trimmed && !is_virtual_audio_device_name(&name) {
                                return Ok(dev);
                            }
                        }
                    }
                }
            }
        }

        // 1. Try system default output device if it is not a virtual cable
        if let Some(default_dev) = host.default_output_device() {
            if let Ok(name) = default_dev.name() {
                if !is_virtual_audio_device_name(&name) {
                    return Ok(default_dev);
                }
            }
        }

        // 2. Fallback to first non-cable physical output device
        if let Ok(outputs) = host.output_devices() {
            for dev in outputs {
                if let Ok(name) = dev.name() {
                    if !is_virtual_audio_device_name(&name) {
                        return Ok(dev);
                    }
                }
            }
        }

        Err("No physical speaker or headphone device found for live monitoring.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_list_output_devices_excludes_virtual_cables() {
        let manager = DeviceManager::new();
        if let Ok(devices) = manager.list_output_devices() {
            for dev in devices {
                assert!(
                    !is_virtual_audio_device_name(&dev.name),
                    "Virtual device leaked into monitor output list: {}",
                    dev.name
                );
            }
        }
    }

    #[test]
    fn test_virtual_mic_name_detection_branded_and_legacy() {
        assert!(is_virtual_mic_capture_name("180Hz Mic (180Hz NC)"));
        assert!(is_virtual_mic_capture_name("180Hz Mic (VB-Audio Virtual Cable)"));
        assert!(is_virtual_mic_capture_name("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(!is_virtual_mic_capture_name("180Hz Mic Input (180Hz NC)"));
        assert!(!is_virtual_mic_capture_name("Microphone (USB Audio Device)"));

        assert!(is_virtual_mic_render_name("180Hz Mic Input (180Hz NC)"));
        assert!(is_virtual_mic_render_name("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(!is_virtual_mic_render_name("180Hz Mic (180Hz NC)"));

        assert!(is_virtual_audio_device_name("180Hz Mic (180Hz NC)"));
        assert!(is_virtual_audio_device_name("180Hz Mic Input (180Hz NC)"));
        assert!(!is_virtual_audio_device_name("Speakers (Realtek High Definition Audio)"));
    }
}


