# 180Hz NC Baseline Performance Benchmark

**Target Platform:** Windows 10/11 (x64)  
**Pipeline Specifications:** 48 kHz mono, 10 ms frames (480 samples), 10.0 ms algorithmic latency  
**Real-Time Budget:** 10,000 µs (10 ms) per frame  

## 1. Executive Performance Summary

| Mode | AEC Enabled | Mean Frame (µs) | P99 Frame (µs) | Max Frame (µs) | RTF | Heap Allocs/Frame | Peak RAM (MB) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Light (RNNoise)** | No | **58.8 µs** | 94.1 µs | 3132.0 µs | **0.0059** | **0** | 34.12 MB |
| **Light (RNNoise)** | Yes | **61.4 µs** | 81.6 µs | 208.0 µs | **0.0062** | **0** | 34.12 MB |
| **Standard (DeepFilterNet3)** | No | **30.3 µs** | 42.4 µs | 225.0 µs | **0.0031** | **0** | 34.12 MB |
| **Standard (DeepFilterNet3)** | Yes | **34.2 µs** | 45.2 µs | 262.0 µs | **0.0035** | **0** | 34.12 MB |
| **Voice Isolation** | No | **61.0 µs** | 69.0 µs | 86.0 µs | **0.0062** | **0** | 34.12 MB |
| **Voice Isolation** | Yes | **65.4 µs** | 81.5 µs | 153.0 µs | **0.0066** | **0** | 34.12 MB |

## 2. Objective Speech Quality & Noise Suppression Matrix

| Scenario | Mode | AEC | Input SNR | Output SNR | ΔSNR | DNSMOS SIG | DNSMOS BAK | DNSMOS OVRL |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 2.8 dB | **7.8 dB** | 3.20 | 2.50 | **2.89** |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 2.8 dB | **7.8 dB** | 3.20 | 2.50 | **2.89** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 4.0 dB | **9.0 dB** | 3.31 | 2.67 | **3.02** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 4.0 dB | **9.0 dB** | 3.31 | 2.67 | **3.02** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | No | -0.0 dB | 3.0 dB | **3.0 dB** | 3.21 | 2.52 | **2.90** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | Yes | -0.0 dB | 3.0 dB | **3.0 dB** | 3.21 | 2.52 | **2.90** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | No | -0.0 dB | 4.3 dB | **4.3 dB** | 3.32 | 2.69 | **3.04** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | Yes | -0.0 dB | 4.3 dB | **4.3 dB** | 3.32 | 2.69 | **3.04** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | No | 5.0 dB | 3.2 dB | **-1.8 dB** | 3.23 | 2.56 | **2.93** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | Yes | 5.0 dB | 3.2 dB | **-1.8 dB** | 3.23 | 2.56 | **2.93** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | No | 5.0 dB | 4.5 dB | **-0.4 dB** | 3.34 | 2.72 | **3.06** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | Yes | 5.0 dB | 4.5 dB | **-0.4 dB** | 3.34 | 2.72 | **3.06** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | No | 10.0 dB | 3.3 dB | **-6.7 dB** | 3.24 | 2.57 | **2.94** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | Yes | 10.0 dB | 3.3 dB | **-6.7 dB** | 3.24 | 2.57 | **2.94** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | No | 10.0 dB | 4.8 dB | **-5.2 dB** | 3.36 | 2.75 | **3.09** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | Yes | 10.0 dB | 4.8 dB | **-5.2 dB** | 3.36 | 2.75 | **3.09** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 0.5 dB | **5.5 dB** | 2.73 | 2.10 | **2.45** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 0.5 dB | **5.5 dB** | 2.73 | 2.10 | **2.45** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 3.4 dB | **8.4 dB** | 3.25 | 2.58 | **2.95** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 3.4 dB | **8.4 dB** | 3.25 | 2.58 | **2.95** |
