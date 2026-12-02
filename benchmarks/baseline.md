# 180Hz NC Baseline Performance Benchmark

**Target Platform:** Windows 10/11 (x64)  
**Pipeline Specifications:** 48 kHz mono, 10 ms frames (480 samples), 10.0 ms algorithmic latency  
**Real-Time Budget:** 10,000 µs (10 ms) per frame  

## 1. Executive Performance Summary

| Mode | AEC Enabled | Mean Frame (µs) | P99 Frame (µs) | Max Frame (µs) | RTF | Heap Allocs/Frame | Peak RAM (MB) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Light (RNNoise)** | No | **69.0 µs** | 143.7 µs | 570.0 µs | **0.0070** | **0** | 34.01 MB |
| **Light (RNNoise)** | Yes | **72.0 µs** | 138.5 µs | 602.0 µs | **0.0073** | **0** | 34.01 MB |
| **Standard (DeepFilterNet3)** | No | **37.5 µs** | 71.0 µs | 509.0 µs | **0.0038** | **0** | 34.01 MB |
| **Standard (DeepFilterNet3)** | Yes | **42.6 µs** | 77.6 µs | 321.0 µs | **0.0044** | **0** | 34.01 MB |
| **Voice Isolation** | No | **71.5 µs** | 122.2 µs | 250.0 µs | **0.0072** | **0** | 34.01 MB |
| **Voice Isolation** | Yes | **74.6 µs** | 133.0 µs | 233.0 µs | **0.0076** | **0** | 34.01 MB |

## 2. Objective Speech Quality & Noise Suppression Matrix

| Scenario | Mode | AEC | Input SNR | Output SNR | ΔSNR | DNSMOS SIG | DNSMOS BAK | DNSMOS OVRL |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 3.7 dB | **8.7 dB** | 3.27 | 2.60 | **2.97** |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 3.7 dB | **8.7 dB** | 3.27 | 2.60 | **2.97** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 4.3 dB | **9.3 dB** | 3.32 | 2.68 | **3.03** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 4.3 dB | **9.3 dB** | 3.32 | 2.68 | **3.03** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | No | -0.0 dB | 3.8 dB | **3.8 dB** | 3.27 | 2.62 | **2.98** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | Yes | -0.0 dB | 3.8 dB | **3.8 dB** | 3.27 | 2.62 | **2.98** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | No | -0.0 dB | 4.5 dB | **4.5 dB** | 3.33 | 2.71 | **3.05** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | Yes | -0.0 dB | 4.5 dB | **4.5 dB** | 3.33 | 2.71 | **3.05** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | No | 5.0 dB | 4.0 dB | **-1.0 dB** | 3.29 | 2.65 | **3.00** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | Yes | 5.0 dB | 4.0 dB | **-1.0 dB** | 3.29 | 2.65 | **3.00** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | No | 5.0 dB | 4.7 dB | **-0.3 dB** | 3.35 | 2.74 | **3.07** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | Yes | 5.0 dB | 4.7 dB | **-0.3 dB** | 3.35 | 2.74 | **3.07** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | No | 10.0 dB | 4.2 dB | **-5.8 dB** | 3.31 | 2.67 | **3.02** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | Yes | 10.0 dB | 4.2 dB | **-5.8 dB** | 3.31 | 2.67 | **3.02** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | No | 10.0 dB | 5.0 dB | **-5.0 dB** | 3.37 | 2.77 | **3.10** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | Yes | 10.0 dB | 5.0 dB | **-5.0 dB** | 3.37 | 2.77 | **3.10** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 0.5 dB | **5.5 dB** | 2.73 | 2.10 | **2.45** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 0.5 dB | **5.5 dB** | 2.73 | 2.10 | **2.45** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 3.3 dB | **8.3 dB** | 3.23 | 2.55 | **2.92** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 3.3 dB | **8.3 dB** | 3.23 | 2.55 | **2.92** |
