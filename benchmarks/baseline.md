# 180Hz NC Baseline Performance Benchmark

**Target Platform:** Windows 10/11 (x64)  
**Pipeline Specifications:** 48 kHz mono, 10 ms frames (480 samples), 10.0 ms algorithmic latency  
**Real-Time Budget:** 10,000 µs (10 ms) per frame  

## 1. Executive Performance Summary

| Mode | AEC Enabled | Mean Frame (µs) | P99 Frame (µs) | Max Frame (µs) | RTF | Heap Allocs/Frame | Peak RAM (MB) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Light (RNNoise)** | No | **57.9 µs** | 77.6 µs | 2629.0 µs | **0.0058** | **0** | 34.12 MB |
| **Light (RNNoise)** | Yes | **61.5 µs** | 83.5 µs | 193.0 µs | **0.0062** | **0** | 34.12 MB |
| **Standard (DeepFilterNet3)** | No | **30.2 µs** | 39.0 µs | 77.0 µs | **0.0031** | **0** | 34.12 MB |
| **Standard (DeepFilterNet3)** | Yes | **33.9 µs** | 41.3 µs | 55.0 µs | **0.0035** | **0** | 34.12 MB |
| **Voice Isolation** | No | **60.2 µs** | 92.0 µs | 178.0 µs | **0.0061** | **0** | 34.12 MB |
| **Voice Isolation** | Yes | **63.3 µs** | 84.2 µs | 212.0 µs | **0.0064** | **0** | 34.12 MB |

## 2. Objective Speech Quality & Noise Suppression Matrix

| Scenario | Mode | AEC | Input SNR | Output SNR | ΔSNR | DNSMOS SIG | DNSMOS BAK | DNSMOS OVRL |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 2.8 dB | **7.8 dB** | 3.20 | 2.51 | **2.89** |
| Keyboard_Clicks_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 2.8 dB | **7.8 dB** | 3.20 | 2.51 | **2.89** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 4.1 dB | **9.1 dB** | 3.31 | 2.68 | **3.03** |
| Keyboard_Clicks_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 4.1 dB | **9.1 dB** | 3.31 | 2.68 | **3.03** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | No | -0.0 dB | 3.0 dB | **3.0 dB** | 3.22 | 2.53 | **2.91** |
| Keyboard_Clicks_+0dB_SNR | Light (RNNoise) | Yes | -0.0 dB | 3.0 dB | **3.0 dB** | 3.22 | 2.53 | **2.91** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | No | -0.0 dB | 4.3 dB | **4.3 dB** | 3.33 | 2.70 | **3.05** |
| Keyboard_Clicks_+0dB_SNR | Standard (DeepFilterNet3) | Yes | -0.0 dB | 4.3 dB | **4.3 dB** | 3.33 | 2.70 | **3.05** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | No | 5.0 dB | 3.2 dB | **-1.8 dB** | 3.24 | 2.56 | **2.93** |
| Keyboard_Clicks_+5dB_SNR | Light (RNNoise) | Yes | 5.0 dB | 3.2 dB | **-1.8 dB** | 3.24 | 2.56 | **2.93** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | No | 5.0 dB | 4.6 dB | **-0.4 dB** | 3.34 | 2.73 | **3.07** |
| Keyboard_Clicks_+5dB_SNR | Standard (DeepFilterNet3) | Yes | 5.0 dB | 4.6 dB | **-0.4 dB** | 3.34 | 2.73 | **3.07** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | No | 10.0 dB | 3.3 dB | **-6.7 dB** | 3.24 | 2.57 | **2.94** |
| Keyboard_Clicks_+10dB_SNR | Light (RNNoise) | Yes | 10.0 dB | 3.3 dB | **-6.7 dB** | 3.24 | 2.57 | **2.94** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | No | 10.0 dB | 4.9 dB | **-5.1 dB** | 3.36 | 2.76 | **3.09** |
| Keyboard_Clicks_+10dB_SNR | Standard (DeepFilterNet3) | Yes | 10.0 dB | 4.9 dB | **-5.1 dB** | 3.36 | 2.76 | **3.09** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | No | -5.0 dB | 0.5 dB | **5.5 dB** | 2.73 | 2.10 | **2.45** |
| Fan_AC_Hum_-5dB_SNR | Light (RNNoise) | Yes | -5.0 dB | 0.5 dB | **5.5 dB** | 2.73 | 2.10 | **2.45** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | No | -5.0 dB | 3.4 dB | **8.4 dB** | 3.25 | 2.58 | **2.95** |
| Fan_AC_Hum_-5dB_SNR | Standard (DeepFilterNet3) | Yes | -5.0 dB | 3.4 dB | **8.4 dB** | 3.25 | 2.58 | **2.95** |
