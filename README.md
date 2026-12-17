# VoxMix Banana 5.1

A clean-room, native Rust recreation of **Voicemeeter Banana** with a **Modern Dark Pro Studio** vector UI, true **6-channel (5.1)** internal mixing at 48 kHz, real-time **Dolby Digital (AC-3 5.1) over TOSLINK / HDMI (IEC 61937 + WASAPI Exclusive)**, dynamic scalable channels, per-app routing, HDMI auto-reconnect, Windows boot auto-start, and native system tray support.

## Key Features

- **Dynamic Scalable Console (1 to Dozens of Channels)**:
  - Dynamically add/remove **Hardware Inputs**, **Virtual 5.1 Inputs**, and **Output Buses** using scrollable vertical left-edge tab rails with live mini-meters, status LEDs, and right-click Rename/Remove.
  - **Hardware Input Strips**: WASAPI Capture, 3-mode **IntelliPan** 2D XY Pad (*Color EQ*, *3D 5.1 Position*, *Stereo Modulation*), **COMP** (auto-makeup compressor), **GATE** (hysteresis noise gate), `MONO` / `SOLO` / `MUTE`, precision fader, dual LED meter, and draggable **Brickwall Limiter**.
  - **Virtual 5.1 Input Strips**: Captures discrete 6-channel 5.1 audio from Windows via **5.1 Software Submix / Process Loopback** — no Voicemeeter process needed, no Test Signing, no reboot. Includes 3-band EQ, 5.1 Spatial Panpot (pans 2.0 stereo smoothly to `RL`/`RR` too), `M.C.` (Center mute), `Karaoke` (`K1`/`K2`), `SOLO`/`MUTE`, and **6-channel (`L R C S l r`) LED meter**.
- **Real-Time Dolby Digital AC-3 5.1 TOSLINK + WDM / WASAPI / MME Output Backends**:
  - Per-bus driver selection just like Voicemeeter: **WASAPI Shared (Event-Driven 2.0/5.1)**, **WDM / WASAPI Exclusive (Direct Low-Latency 2.0/5.1)**, **MME WaveOut (Max Compatibility 2.0 for USB/Bluetooth/Virtual-Surround headsets)**, and **Dolby Digital AC-3 5.1 TOSLINK (640k / 448k IEC 61937 Exclusive)**.
  - PI-controlled **Adaptive Drift-Compensating 5.1 Resampler** across every input/output ring buffer + selectable **Audio Buffer / Stability** profile (`Low Latency`, `Balanced`, `Safe / Anti-Crackle`) prevents clock-drift crackles and underruns.
  - Encodes any output bus live to **ATSC A/52 AC-3 5.1** (`48 kHz`, `640 kbps` or `448 kbps`, `dialnorm=31` unity loudness) using pure-Rust `vuio-codec-ac3` packed into 6144-byte **IEC 61937-3 S/PDIF bursts** over **WASAPI Exclusive Mode**.
  - **Smart `Auto 5.1` Mix Mode**: Automatically upmixes 2.0 stereo sources (`Auto: UpMix`, adding dialogue Center, 120 Hz LFE bass, and ambient rear surrounds) and crossfades within 15 ms to bit-pure `Auto: Native 5.1` passthrough whenever real 5.1 channels are present (with a 3.0s anti-pumping hold).
  - **5.1 Room-Layout Speaker Isolation Matrix** (`L / C / R` over `RL / LFE / RR`): left-click any speaker(s) to solo/isolate, right-click to mute individual speakers, plus 1-click `ALL 6` reset.
  - **6-Band Full Parametric Equalizer** with interactive response curve and real-time FFT spectrum analyzer.
- **HDMI / Beamer Drop Detection & Auto-Reconnect**:
  - Windows `IMMNotificationClient` hotplug monitoring + hardware clock stall detection immediately highlights dropped output/input devices in pulsing **RED** (`DEVICE DROPPED`) and automatically reconnects when **`Auto-Reconnect: ON`** is enabled.
- **Per-App Audio Mixer (`Apps` Sub-Window)**:
  - Live `IAudioSessionManager2` discovery lists every audio-playing app with live peak meters, individual **Volume**, **Pan**, **Mute**, and **`Follow Parent` / `Custom Out`** independent Output Bus routing (zero double audio).
- **Windows Virtual 5.1 Devices Manager (`Virtual Devs` Sub-Window)**:
  - Control how many Windows 5.1 virtual playback devices exist (1 to 8), customize their Windows display names (`VT_LPWSTR`), pick the Default device, and apply via UAC (`voxmix-audio-cleanup.exe`) — or restore all original Voicemeeter devices anytime.
- **On-Demand Cassette Recorder & Player (`Recorder` Sub-Window)**:
  - Plays `.wav`, `.mp3`, `.flac`, `.ogg` (including 5.1 files) into any combination of buses and records any bus live to 24-bit 48 kHz Stereo or 6-channel 5.1 `.wav`.
- **Windows Boot Auto-Start & System Tray (`Settings` Menu)**:
  - **Start with Windows (`HKCU\...\Run`)**: Launches automatically on Windows sign-in (starts silently in the system tray with `--tray` when tray mode is also enabled).
  - **Keep in System Tray on Close**: Closing the window hides VoxMix to the Windows notification area so 5.1 → AC-3 audio stays active in the background. Left-click to reopen, right-click for **Open / Restart Audio Engine / Quit VoxMix**.

## Build & Run

```powershell
cargo test --release
cargo build --release
```
