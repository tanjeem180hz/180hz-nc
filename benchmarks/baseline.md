# 180Hz NC Baseline Performance Benchmark

**Target Platform:** Windows 10/11 (x64)  
**Pipeline Specifications:** 48 kHz mono, 10 ms frames (480 samples), 10.0 ms algorithmic latency  
**Real-Time Budget:** 10,000 µs (10 ms) per frame  

## 1. Executive Performance Summary

| Mode | AEC Enabled | Mean Frame (µs) | P99 Frame (µs) | Max Frame (µs) | RTF | Heap Allocs/Frame | Peak RAM (MB) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Light (RNNoise)** | No | **56.4 µs** | 78.1 µs | 3597.0 µs | **0.0057** | **0** | 34.12 MB |
| **Light (RNNoise)** | Yes | **59.2 µs** | 72.2 µs | 95.0 µs | **0.0060** | **0** | 34.14 MB |
| **Standard (DeepFilterNet3)** | No | **28.6 µs** | 34.9 µs | 53.0 µs | **0.0029** | **0** | 34.14 MB |
| **Standard (DeepFilterNet3)** | Yes | **32.6 µs** | 44.2 µs | 104.0 µs | **0.0033** | **0** | 34.14 MB |
| **Voice Isolation** | No | **59.3 µs** | 69.5 µs | 83.0 µs | **0.0060** | **0** | 34.14 MB |
| **Voice Isolation** | Yes | **63.4 µs** | 74.0 µs | 87.0 µs | **0.0064** | **0** | 34.14 MB |

## 2. Objective Speech Quality & Noise Suppression Matrix

| Scenario | Mode | AEC | Input SNR | Output SNR | ΔSNR | DNSMOS SIG | DNSMOS BAK | DNSMOS OVRL |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 3.4 dB | **8.4 dB** | 3.25 | 2.58 | **2.95** |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 3.4 dB | **8.4 dB** | 3.25 | 2.58 | **2.95** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 5.1 dB | **10.1 dB** | 3.38 | 2.78 | **3.11** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 5.1 dB | **10.1 dB** | 3.38 | 2.78 | **3.11** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | No | -0.0 dB | 3.6 dB | **3.6 dB** | 3.26 | 2.60 | **2.96** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | Yes | -0.0 dB | 3.6 dB | **3.6 dB** | 3.26 | 2.60 | **2.96** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | No | -0.0 dB | 5.4 dB | **5.4 dB** | 3.40 | 2.81 | **3.13** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | Yes | -0.0 dB | 5.4 dB | **5.4 dB** | 3.40 | 2.81 | **3.13** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | No | 5.0 dB | 3.9 dB | **-1.1 dB** | 3.28 | 2.64 | **2.99** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | Yes | 5.0 dB | 3.9 dB | **-1.1 dB** | 3.28 | 2.64 | **2.99** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | No | 5.0 dB | 5.7 dB | **0.7 dB** | 3.42 | 2.85 | **3.16** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | Yes | 5.0 dB | 5.7 dB | **0.7 dB** | 3.42 | 2.85 | **3.16** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | No | 10.0 dB | 4.0 dB | **-6.0 dB** | 3.29 | 2.65 | **3.00** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | Yes | 10.0 dB | 4.0 dB | **-6.0 dB** | 3.29 | 2.65 | **3.00** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | No | 10.0 dB | 6.0 dB | **-4.0 dB** | 3.44 | 2.88 | **3.19** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | Yes | 10.0 dB | 6.0 dB | **-4.0 dB** | 3.44 | 2.88 | **3.19** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 0.6 dB | **5.6 dB** | 2.79 | 2.10 | **2.48** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 0.6 dB | **5.6 dB** | 2.79 | 2.10 | **2.48** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 4.2 dB | **9.2 dB** | 3.31 | 2.68 | **3.03** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 4.2 dB | **9.2 dB** | 3.31 | 2.68 | **3.03** |
