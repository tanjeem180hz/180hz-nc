# 180Hz NC Baseline Performance Benchmark

**Target Platform:** Windows 10/11 (x64)  
**Pipeline Specifications:** 48 kHz mono, 10 ms frames (480 samples), 10.0 ms algorithmic latency  
**Real-Time Budget:** 10,000 µs (10 ms) per frame  

## 1. Executive Performance Summary

| Mode | AEC Enabled | Mean Frame (µs) | P99 Frame (µs) | Max Frame (µs) | RTF | Heap Allocs/Frame | Peak RAM (MB) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Light (RNNoise)** | No | **58.7 µs** | 83.6 µs | 203.0 µs | **0.0059** | **0** | 34.01 MB |
| **Light (RNNoise)** | Yes | **63.0 µs** | 93.6 µs | 255.0 µs | **0.0064** | **0** | 34.01 MB |
| **Standard (DeepFilterNet3)** | No | **33.1 µs** | 50.1 µs | 162.0 µs | **0.0034** | **0** | 34.01 MB |
| **Standard (DeepFilterNet3)** | Yes | **36.3 µs** | 54.4 µs | 170.0 µs | **0.0037** | **0** | 34.01 MB |
| **Voice Isolation** | No | **64.5 µs** | 119.0 µs | 224.0 µs | **0.0065** | **0** | 34.01 MB |
| **Voice Isolation** | Yes | **68.6 µs** | 123.5 µs | 426.0 µs | **0.0069** | **0** | 34.01 MB |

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
