# MixxyVox

A native Rust **Windows 5.1 Surround Audio Console & Virtual Audio Router** with a **Modern Dark Pro Studio** vector UI, true **6-channel (5.1)** internal mixing at 48 kHz, real-time **Dolby Digital (AC-3 5.1) over TOSLINK / HDMI (IEC 61937 + WASAPI Exclusive)**, per-app audio routing, dynamic scalable channels, custom WDM/WaveRT virtual microphone driver support, HDMI hotplug auto-reconnect, and Windows system tray integration.

> Originally inspired by Voicemeeter Banana, MixxyVox goes beyond a 1:1 clone with unlimited dynamic channels, per-application bus routing, real-time 5.1 AC-3 encoding, and an integrated Windows virtual audio device manager.

## Key Features

- **Dynamic Scalable Console (1 to Dozens of Channels)**:
  - Dynamically add/remove **Hardware Inputs**, **Virtual 5.1 Inputs**, and **Output Buses** using scrollable vertical left-edge tab rails with live mini-meters, status LEDs, and right-click Rename/Remove.
  - **Hardware Input Strips**: WASAPI Capture, 3-mode **IntelliPan** 2D XY Pad (*Color EQ*, *3D 5.1 Position*, *Stereo Modulation*), **COMP** (auto-makeup compressor), **GATE** (hysteresis noise gate), `MONO` / `SOLO` / `MUTE`, precision fader, dual LED meter, and draggable **Brickwall Limiter**.
  - **Virtual 5.1 Input Strips**: Captures discrete 6-channel 5.1 audio from Windows via **5.1 Software Submix / Process Loopback** — no external Voicemeeter process needed. Includes 3-band EQ, 5.1 Spatial Panpot (pans 2.0 stereo smoothly to `RL`/`RR` too), `M.C.` (Center mute), `Karaoke` (`K1`/`K2`), `SOLO`/`MUTE`, and **6-channel (`L R C S l r`) LED meter**.
- **Real-Time Dolby Digital AC-3 5.1 TOSLINK + WDM / WASAPI / MME Output Backends**:
  - Per-bus driver selection: **WASAPI Shared (Event-Driven 2.0/5.1)**, **WDM / WASAPI Exclusive (Direct Low-Latency 2.0/5.1)**, **MME WaveOut (Max Compatibility 2.0 for USB/Bluetooth/Virtual-Surround headsets)**, and **Dolby Digital AC-3 5.1 TOSLINK (640k / 448k IEC 61937 Exclusive)**.
  - PI-controlled **Adaptive Drift-Compensating 5.1 Resampler** across every input/output ring buffer + selectable **Audio Buffer / Stability** profile (`Low Latency`, `Balanced`, `Safe / Anti-Crackle`).
  - Encodes any output bus live to **ATSC A/52 AC-3 5.1** (`48 kHz`, `640 kbps` or `448 kbps`, `dialnorm=31` unity loudness) using pure-Rust `vuio-codec-ac3` packed into 6144-byte **IEC 61937-3 S/PDIF bursts** over **WASAPI Exclusive Mode**.
  - **Smart `Auto 5.1` Mix Mode**: Automatically upmixes 2.0 stereo sources (`Auto: UpMix`, adding dialogue Center, 120 Hz LFE bass, and ambient rear surrounds) and crossfades within 15 ms to bit-pure `Auto: Native 5.1` passthrough whenever real 5.1 channels are present (with a 3.0s anti-pumping hold).
  - **5.1 Room-Layout Speaker Isolation Matrix** (`L / C / R` over `RL / LFE / RR`): left-click any speaker(s) to solo/isolate, right-click to mute individual speakers, plus 1-click `ALL 6` reset.
  - **6-Band Full Parametric Equalizer** with interactive response curve and real-time FFT spectrum analyzer.
- **Custom Virtual Microphone Driver (`driver/mixxyvox_vad.*` — Experimental / Test-Signing)**:
  - Includes a custom WDK PortCls **WaveRT + Topology** kernel driver (`mixxyvox_vad.sys`) designed to expose dynamically created Windows Recording (microphone) endpoints fed from any MixxyVox Output Bus via `\\.\MixxyVoxVad`.
  - Requires Windows Test Signing (or Microsoft Partner Center attestation signing) to load the `.sys` driver; alternatively, MixxyVox can route any Output Bus to any installed signed virtual loopback cable (such as VB-Audio Virtual Cable).
- **Per-App Audio Mixer (`Apps` Sub-Window)**:
  - Live `IAudioSessionManager2` discovery lists every audio-playing app with live peak meters, individual **Volume**, **Pan**, **Mute**, and **`Follow Parent` / `Custom Out`** independent Output Bus routing (zero double audio).
- **Windows Virtual 5.1 Devices Manager (`Virtual Devs` Sub-Window)**:
  - Enable/disable Windows virtual playback endpoints, customize their Windows display names (`VT_LPWSTR`), pick the Default device, and apply via UAC (`mixxyvox-audio-cleanup.exe`).
- **HDMI / Beamer Drop Detection & Auto-Reconnect**:
  - Windows `IMMNotificationClient` hotplug monitoring + hardware clock stall detection highlights dropped devices and automatically reconnects when **`Auto-Reconnect: ON`** is enabled.
- **On-Demand Cassette Recorder & Player (`Recorder` Sub-Window)**:
  - Plays `.wav`, `.mp3`, `.flac`, `.ogg` (including 5.1 files) into any combination of buses and records any bus live to 24-bit 48 kHz Stereo or 6-channel 5.1 `.wav`.
- **Windows Boot Auto-Start & System Tray (`Settings` Menu)**:
  - **Start with Windows (`HKCU\...\Run`)** and **Keep in System Tray on Close** for background 5.1 → AC-3 operation.

## Build & Run

```powershell
cargo test --release
cargo build --release
```

To build and test-sign the optional kernel virtual audio driver (requires Windows WDK `10.0.19041` + MSVC Build Tools):

```powershell
powershell -ExecutionPolicy Bypass -File driver\build_driver.ps1
```
