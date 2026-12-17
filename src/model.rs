use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const SAMPLE_RATE: u32 = 48_000;
pub const BLOCK_FRAMES: usize = 256;
/// Canonical 5.1 surround channel count: FL, FR, FC, LFE, RL, RR (Windows SPEAKER_5POINT1 order).
pub const CHANNELS_51: usize = 6;
pub const CH_FL: usize = 0;
pub const CH_FR: usize = 1;
pub const CH_FC: usize = 2;
pub const CH_LFE: usize = 3;
pub const CH_RL: usize = 4;
pub const CH_RR: usize = 5;

pub const CHANNEL_LABELS_51: [&str; CHANNELS_51] = ["FL", "FR", "C", "LFE", "RL", "RR"];
pub const SPECTRUM_BINS: usize = 64;

fn default_true() -> bool {
    true
}

fn default_next_id() -> u64 {
    100
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub is_virtual: bool,
    pub is_spdif_optical: bool,
    pub native_channels: u16,
    pub native_sample_rate: u32,
}

/// Represents any VB-Audio / Voicemeeter virtual playback endpoint installed on Windows
/// (both active and disabled) so the user can choose how many Windows 5.1 virtual devices exist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualEndpointInfo {
    pub id: String,
    pub desc_name: String,
    pub friendly_name: String,
    pub driver_name: String,
    pub enabled: bool,
    pub is_default: bool,
    pub supports_51: bool,
    pub native_channels: u16,
    pub native_sample_rate: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningAppInfo {
    pub pid: u32,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestSignalKind {
    Surround51Sweep,
    Sine440,
    WarmChord,
    PinkNoise,
}

impl TestSignalKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Surround51Sweep => "Test: 5.1 Speaker Sweep (FL-C-FR-RR-RL-LFE)",
            Self::Sine440 => "Test: 440 Hz Stereo Tone",
            Self::WarmChord => "Test: Studio Chord",
            Self::PinkNoise => "Test: Pink Noise",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputSource {
    None,
    CaptureDevice { id: String, name: String },
    LoopbackDevice { id: String, name: String },
    AppLoopback { pid: u32, name: String },
    TestSignal(TestSignalKind),
}

impl Default for InputSource {
    fn default() -> Self {
        Self::None
    }
}

impl InputSource {
    pub fn display_name(&self) -> String {
        match self {
            Self::None => "Select Input Source...".to_string(),
            Self::CaptureDevice { name, .. } => name.clone(),
            Self::LoopbackDevice { name, .. } => format!("5.1 Bridge: {name}"),
            Self::AppLoopback { name, pid } => format!("App: {name} ({pid})"),
            Self::TestSignal(kind) => kind.label().to_string(),
        }
    }

    pub fn is_connected(&self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AudioBufferProfile {
    LowLatency,
    #[default]
    Balanced,
    Safe,
}

impl AudioBufferProfile {
    pub const ALL: [Self; 3] = [Self::LowLatency, Self::Balanced, Self::Safe];

    pub fn label(self) -> &'static str {
        match self {
            Self::LowLatency => "Low Latency (~20 ms)",
            Self::Balanced => "Balanced (~35 ms)",
            Self::Safe => "Safe / Anti-Crackle (~65 ms)",
        }
    }

    pub fn input_target_frames(self) -> usize {
        match self {
            Self::LowLatency => 768,   // 16 ms
            Self::Balanced => 1280,    // 26.7 ms
            Self::Safe => 2304,        // 48 ms
        }
    }

    pub fn output_target_frames(self) -> usize {
        match self {
            Self::LowLatency => 960,   // 20 ms
            Self::Balanced => 1680,    // 35 ms
            Self::Safe => 3120,        // 65 ms
        }
    }

    pub fn ac3_target_frames(self) -> usize {
        match self {
            Self::LowLatency => 2048,  // ~42 ms
            Self::Balanced => 2560,    // ~53 ms
            Self::Safe => 3840,        // ~80 ms
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OutputStreamMode {
    #[default]
    PcmStereoShared,
    Pcm51Shared,
    WdmExclusiveStereo,
    WdmExclusive51,
    MmeStereo,
    ToslinkAc3_640k,
    ToslinkAc3_448k,
}

impl OutputStreamMode {
    pub const ALL: [Self; 7] = [
        Self::PcmStereoShared,
        Self::Pcm51Shared,
        Self::WdmExclusiveStereo,
        Self::WdmExclusive51,
        Self::MmeStereo,
        Self::ToslinkAc3_640k,
        Self::ToslinkAc3_448k,
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            Self::PcmStereoShared => "WASAPI 2.0",
            Self::Pcm51Shared => "WASAPI 5.1",
            Self::WdmExclusiveStereo => "WDM Excl 2.0",
            Self::WdmExclusive51 => "WDM Excl 5.1",
            Self::MmeStereo => "MME 2.0",
            Self::ToslinkAc3_640k => "AC-3 5.1 640k",
            Self::ToslinkAc3_448k => "AC-3 5.1 448k",
        }
    }

    pub fn long_label(self) -> &'static str {
        match self {
            Self::PcmStereoShared => "WASAPI Shared 2.0 Stereo (Event-Driven)",
            Self::Pcm51Shared => "WASAPI Shared 5.1 PCM (HDMI / Analog)",
            Self::WdmExclusiveStereo => "WDM / WASAPI Exclusive 2.0 (Low-Latency Direct)",
            Self::WdmExclusive51 => "WDM / WASAPI Exclusive 5.1 (Direct 6ch)",
            Self::MmeStereo => "MME WaveOut 2.0 (Max Compatibility / USB Headsets)",
            Self::ToslinkAc3_640k => "Dolby Digital AC-3 5.1 (TOSLINK 640 kbps Excl.)",
            Self::ToslinkAc3_448k => "Dolby Digital AC-3 5.1 (TOSLINK 448 kbps Excl.)",
        }
    }

    pub fn ac3_bitrate_kbps(self) -> Option<u32> {
        match self {
            Self::ToslinkAc3_640k => Some(640),
            Self::ToslinkAc3_448k => Some(448),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputTarget {
    None,
    RenderDevice { id: String, name: String },
    VirtualMic { slot: usize, name: String },
}

impl Default for OutputTarget {
    fn default() -> Self {
        Self::None
    }
}

impl OutputTarget {
    pub fn display_name(&self) -> String {
        match self {
            Self::None => "Not Assigned".to_string(),
            Self::RenderDevice { name, .. } => name.clone(),
            Self::VirtualMic { name, .. } => format!("{name} [Virtual Mic]"),
        }
    }

    pub fn is_connected(&self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntelliPanMode {
    Color,
    Position3D,
    Modulation,
}

impl IntelliPanMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Position3D => "3D Pos",
            Self::Modulation => "Mod",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Color => Self::Position3D,
            Self::Position3D => Self::Modulation,
            Self::Modulation => Self::Color,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KaraokeMode {
    Off,
    CenterCancel,
    VocalBand,
}

impl KaraokeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "K",
            Self::CenterCancel => "K1",
            Self::VocalBand => "K2",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::CenterCancel,
            Self::CenterCancel => Self::VocalBand,
            Self::VocalBand => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BusMixMode {
    Normal,
    AutoUpMix51,
    UpMix51Tv,
    UpMix21,
    MixDownA,
    MixDownB,
    StereoRepeat,
    CenterOnly,
    LfeOnly,
    RearOnly,
}

impl BusMixMode {
    pub const ALL: [Self; 10] = [
        Self::AutoUpMix51,
        Self::Normal,
        Self::UpMix51Tv,
        Self::UpMix21,
        Self::StereoRepeat,
        Self::MixDownA,
        Self::MixDownB,
        Self::CenterOnly,
        Self::LfeOnly,
        Self::RearOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal 5.1",
            Self::AutoUpMix51 => "Auto 5.1",
            Self::UpMix51Tv => "UpMix 5.1",
            Self::UpMix21 => "UpMix 2.1",
            Self::MixDownA => "MixDown A",
            Self::MixDownB => "MixDown B",
            Self::StereoRepeat => "Repeat",
            Self::CenterOnly => "Center",
            Self::LfeOnly => "LFE Only",
            Self::RearOnly => "Rear Only",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Normal => Self::AutoUpMix51,
            Self::AutoUpMix51 => Self::UpMix51Tv,
            Self::UpMix51Tv => Self::UpMix21,
            Self::UpMix21 => Self::MixDownA,
            Self::MixDownA => Self::MixDownB,
            Self::MixDownB => Self::StereoRepeat,
            Self::StereoRepeat => Self::CenterOnly,
            Self::CenterOnly => Self::LfeOnly,
            Self::LfeOnly => Self::RearOnly,
            Self::RearOnly => Self::Normal,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BusMonoState {
    Stereo,
    Mono,
    SwapLR,
}

impl BusMonoState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stereo => "STEREO",
            Self::Mono => "MONO",
            Self::SwapLR => "L <> R",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Stereo => Self::Mono,
            Self::Mono => Self::SwapLR,
            Self::SwapLR => Self::Stereo,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EqFilterType {
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
}

impl EqFilterType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Peaking => "Bell",
            Self::LowShelf => "Low Shelf",
            Self::HighShelf => "High Shelf",
            Self::LowPass => "LPF",
            Self::HighPass => "HPF",
            Self::Notch => "Notch",
        }
    }

    pub const ALL: [Self; 6] = [
        Self::Peaking,
        Self::LowShelf,
        Self::HighShelf,
        Self::LowPass,
        Self::HighPass,
        Self::Notch,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub enabled: bool,
    pub filter_type: EqFilterType,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl EqBand {
    pub fn default_6_bands() -> [Self; 6] {
        [
            Self {
                enabled: true,
                filter_type: EqFilterType::LowShelf,
                freq_hz: 80.0,
                gain_db: 0.0,
                q: 0.707,
            },
            Self {
                enabled: true,
                filter_type: EqFilterType::Peaking,
                freq_hz: 250.0,
                gain_db: 0.0,
                q: 1.2,
            },
            Self {
                enabled: true,
                filter_type: EqFilterType::Peaking,
                freq_hz: 800.0,
                gain_db: 0.0,
                q: 1.2,
            },
            Self {
                enabled: true,
                filter_type: EqFilterType::Peaking,
                freq_hz: 2500.0,
                gain_db: 0.0,
                q: 1.2,
            },
            Self {
                enabled: true,
                filter_type: EqFilterType::Peaking,
                freq_hz: 6000.0,
                gain_db: 0.0,
                q: 1.2,
            },
            Self {
                enabled: true,
                filter_type: EqFilterType::HighShelf,
                freq_hz: 12000.0,
                gain_db: 0.0,
                q: 0.707,
            },
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HwStripState {
    #[serde(default)]
    pub id: u64,
    pub label: String,
    pub source: InputSource,
    pub intellipan_mode: IntelliPanMode,
    pub pan_x: f32,
    pub pan_y: f32,
    pub comp: f32,
    pub gate: f32,
    /// Legacy fixed-index bus routing (migrated into `routed_bus_ids` on load).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<bool>,
    /// Dynamic bus IDs this strip routes into.
    #[serde(default)]
    pub routed_bus_ids: Vec<u64>,
    pub mono: bool,
    pub solo: bool,
    pub mute: bool,
    pub gain_db: f32,
    pub limiter_db: f32,
}

impl HwStripState {
    pub fn new(id: u64, display_num: usize, default_bus_id: Option<u64>) -> Self {
        let mut routed_bus_ids = Vec::new();
        if let Some(bid) = default_bus_id {
            routed_bus_ids.push(bid);
        }
        Self {
            id,
            label: format!("Hardware In {display_num}"),
            source: InputSource::None,
            intellipan_mode: IntelliPanMode::Color,
            pan_x: 0.0,
            pan_y: 0.0,
            comp: 0.0,
            gate: 0.0,
            routes: Vec::new(),
            routed_bus_ids,
            mono: false,
            solo: false,
            mute: false,
            gain_db: 0.0,
            limiter_db: 0.0,
        }
    }

    pub fn is_routed_to(&self, bus_id: u64) -> bool {
        self.routed_bus_ids.contains(&bus_id)
    }

    pub fn set_routed_to(&mut self, bus_id: u64, enabled: bool) {
        if enabled {
            if !self.routed_bus_ids.contains(&bus_id) {
                self.routed_bus_ids.push(bus_id);
            }
        } else {
            self.routed_bus_ids.retain(|&id| id != bus_id);
        }
    }

    pub fn reset_processing(&mut self) {
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.comp = 0.0;
        self.gate = 0.0;
        self.mono = false;
        self.solo = false;
        self.mute = false;
        self.gain_db = 0.0;
        self.limiter_db = 0.0;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VirtualStripState {
    #[serde(default)]
    pub id: u64,
    pub label: String,
    pub source: InputSource,
    pub eq_bass_db: f32,
    pub eq_mid_db: f32,
    pub eq_treble_db: f32,
    /// X in [-1.0, 1.0] (L/R balance), Y in [-1.0, 1.0] (+1 = Front bias, -1 = Rear surround bias)
    pub pan_x: f32,
    pub pan_y: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<bool>,
    #[serde(default)]
    pub routed_bus_ids: Vec<u64>,
    pub mid_cut: bool,
    pub karaoke: KaraokeMode,
    pub solo: bool,
    pub mute: bool,
    pub gain_db: f32,
    pub limiter_db: f32,
}

impl VirtualStripState {
    pub fn new(id: u64, display_num: usize, default_bus_id: Option<u64>) -> Self {
        let label = if display_num == 1 {
            "Virtual 5.1 VAIO".to_string()
        } else {
            format!("Virtual 5.1 In {display_num}")
        };
        let mut routed_bus_ids = Vec::new();
        if let Some(bid) = default_bus_id {
            routed_bus_ids.push(bid);
        }
        Self {
            id,
            label,
            source: InputSource::None,
            eq_bass_db: 0.0,
            eq_mid_db: 0.0,
            eq_treble_db: 0.0,
            pan_x: 0.0,
            pan_y: 0.0,
            routes: Vec::new(),
            routed_bus_ids,
            mid_cut: false,
            karaoke: KaraokeMode::Off,
            solo: false,
            mute: false,
            gain_db: 0.0,
            limiter_db: 0.0,
        }
    }

    pub fn is_routed_to(&self, bus_id: u64) -> bool {
        self.routed_bus_ids.contains(&bus_id)
    }

    pub fn set_routed_to(&mut self, bus_id: u64, enabled: bool) {
        if enabled {
            if !self.routed_bus_ids.contains(&bus_id) {
                self.routed_bus_ids.push(bus_id);
            }
        } else {
            self.routed_bus_ids.retain(|&id| id != bus_id);
        }
    }

    pub fn reset_processing(&mut self) {
        self.eq_bass_db = 0.0;
        self.eq_mid_db = 0.0;
        self.eq_treble_db = 0.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.mid_cut = false;
        self.karaoke = KaraokeMode::Off;
        self.solo = false;
        self.mute = false;
        self.gain_db = 0.0;
        self.limiter_db = 0.0;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusState {
    #[serde(default)]
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub subtitle: String,
    pub target: OutputTarget,
    pub stream_mode: OutputStreamMode,
    pub mix_mode: BusMixMode,
    pub mono_state: BusMonoState,
    pub eq_enabled: bool,
    pub eq_bands: [EqBand; 6],
    pub mute: bool,
    pub gain_db: f32,
    /// Per-speaker isolation (Solo) for `[FL, FR, FC, LFE, RL, RR]`. When any is true, only soloed speakers play.
    #[serde(default)]
    pub channel_solo: [bool; CHANNELS_51],
    /// Per-speaker mute/cut for `[FL, FR, FC, LFE, RL, RR]`.
    #[serde(default)]
    pub channel_mute: [bool; CHANNELS_51],
}

impl BusState {
    pub fn new(id: u64, display_num: usize) -> Self {
        let is_primary = display_num == 1;
        Self {
            id,
            name: format!("A{display_num}"),
            subtitle: format!("Output Bus {display_num}"),
            target: OutputTarget::None,
            stream_mode: if is_primary {
                OutputStreamMode::ToslinkAc3_640k
            } else {
                OutputStreamMode::PcmStereoShared
            },
            mix_mode: if is_primary {
                BusMixMode::AutoUpMix51
            } else {
                BusMixMode::Normal
            },
            mono_state: BusMonoState::Stereo,
            eq_enabled: false,
            eq_bands: EqBand::default_6_bands(),
            mute: false,
            gain_db: 0.0,
            channel_solo: [false; CHANNELS_51],
            channel_mute: [false; CHANNELS_51],
        }
    }

    pub fn has_channel_filter(&self) -> bool {
        self.channel_solo.iter().any(|&s| s) || self.channel_mute.iter().any(|&m| m)
    }

    pub fn clear_channel_filters(&mut self) {
        self.channel_solo = [false; CHANNELS_51];
        self.channel_mute = [false; CHANNELS_51];
    }
}

/// Persistent per-application audio controls (volume, stereo/5.1 pan, mute, and independent bus routing!).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppAudioRule {
    /// Lowercase executable name, e.g. `"potplayermini64.exe"` or `"discord.exe"`.
    pub exe_key: String,
    pub display_name: String,
    /// Linear volume multiplier `0.0..=1.5` (`1.0` = 100% unity).
    pub volume: f32,
    /// L/R pan in `-1.0..=1.0` (`0.0` = center).
    pub pan: f32,
    pub mute: bool,
    /// When `false`, app follows its parent Virtual Input strip's output routing.
    /// When `true`, app is captured independently and routed ONLY to `custom_bus_ids`!
    pub override_routing: bool,
    #[serde(default)]
    pub custom_bus_ids: Vec<u64>,
}

impl AppAudioRule {
    pub fn new(exe_key: String, display_name: String) -> Self {
        Self {
            exe_key,
            display_name,
            volume: 1.0,
            pan: 0.0,
            mute: false,
            override_routing: false,
            custom_bus_ids: Vec::new(),
        }
    }

    pub fn is_routed_to(&self, bus_id: u64) -> bool {
        self.custom_bus_ids.contains(&bus_id)
    }

    pub fn set_routed_to(&mut self, bus_id: u64, enabled: bool) {
        if enabled {
            if !self.custom_bus_ids.contains(&bus_id) {
                self.custom_bus_ids.push(bus_id);
            }
        } else {
            self.custom_bus_ids.retain(|&id| id != bus_id);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecorderConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<bool>,
    #[serde(default)]
    pub routed_bus_ids: Vec<u64>,
    pub gain_db: f32,
    pub loop_playback: bool,
    #[serde(default)]
    pub record_bus_index: usize,
    #[serde(default)]
    pub record_bus_id: u64,
    pub record_51_multichannel: bool,
    pub output_dir: String,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        let default_dir = std::env::var("USERPROFILE")
            .map(|p| format!("{p}\\Documents\\MixxyVox Recordings"))
            .unwrap_or_else(|_| "recordings".to_string());
        Self {
            routes: Vec::new(),
            routed_bus_ids: vec![1],
            gain_db: 0.0,
            loop_playback: false,
            record_bus_index: 0,
            record_bus_id: 1,
            record_51_multichannel: false,
            output_dir: default_dir,
        }
    }
}

impl RecorderConfig {
    pub fn is_routed_to(&self, bus_id: u64) -> bool {
        self.routed_bus_ids.contains(&bus_id)
    }

    pub fn set_routed_to(&mut self, bus_id: u64, enabled: bool) {
        if enabled {
            if !self.routed_bus_ids.contains(&bus_id) {
                self.routed_bus_ids.push(bus_id);
            }
        } else {
            self.routed_bus_ids.retain(|&id| id != bus_id);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSnapshot {
    pub hw_strips: Vec<HwStripState>,
    pub virt_strips: Vec<VirtualStripState>,
    pub buses: Vec<BusState>,
    #[serde(default)]
    pub app_rules: Vec<AppAudioRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerConfig {
    pub hw_strips: Vec<HwStripState>,
    pub virt_strips: Vec<VirtualStripState>,
    pub buses: Vec<BusState>,
    pub recorder: RecorderConfig,
    pub gui_locked: bool,
    #[serde(default)]
    pub active_eq_bus: usize,
    #[serde(default)]
    pub active_eq_bus_id: u64,
    /// Automatically detect dropped/renegotiated HDMI/TOSLINK/USB audio devices and reconnect!
    #[serde(default = "default_true")]
    pub auto_restart_audio: bool,
    /// Launch MixxyVox Banana automatically when Windows signs in (`HKCU\...\Run`).
    #[serde(default)]
    pub start_with_windows: bool,
    /// Keep MixxyVox running in the Windows notification area (system tray) when closing the window.
    #[serde(default)]
    pub keep_in_tray_on_close: bool,
    /// Ring buffer / jitter cushion size (Low Latency, Balanced, or Safe / Anti-Crackle).
    #[serde(default)]
    pub buffer_profile: AudioBufferProfile,
    #[serde(default = "default_next_id")]
    pub next_id: u64,
    #[serde(default)]
    pub app_rules: Vec<AppAudioRule>,
    #[serde(default)]
    pub saved_scenes: HashMap<String, SceneSnapshot>,
}

impl Default for MixerConfig {
    fn default() -> Self {
        let mut cfg = Self {
            hw_strips: vec![HwStripState::new(10, 1, Some(1))],
            virt_strips: vec![VirtualStripState::new(20, 1, Some(1))],
            buses: vec![BusState::new(1, 1)],
            recorder: RecorderConfig::default(),
            gui_locked: false,
            active_eq_bus: 0,
            active_eq_bus_id: 1,
            auto_restart_audio: true,
            start_with_windows: false,
            keep_in_tray_on_close: false,
            buffer_profile: AudioBufferProfile::Balanced,
            next_id: 100,
            app_rules: Vec::new(),
            saved_scenes: HashMap::new(),
        };
        cfg.normalize();
        cfg
    }
}

impl MixerConfig {
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id.max(100);
        self.next_id = id + 1;
        id
    }

    /// Assigns stable IDs & migrates legacy fixed-array `routes: [bool; 5]` configs cleanly on load.
    pub fn normalize(&mut self) {
        // Ensure at least one bus exists
        if self.buses.is_empty() {
            let id = self.alloc_id();
            self.buses.push(BusState::new(id, 1));
        }

        // Assign stable IDs to any legacy bus/strip missing one
        let mut max_seen = self.next_id;
        let mut next_gen = 1u64;
        for (idx, b) in self.buses.iter_mut().enumerate() {
            if b.id == 0 {
                b.id = next_gen;
                next_gen += 1;
            }
            if b.subtitle.is_empty() {
                b.subtitle = format!("Output Bus {}", idx + 1);
            }
            max_seen = max_seen.max(b.id + 1);
        }
        for s in &mut self.hw_strips {
            if s.id == 0 {
                s.id = next_gen.max(10);
                next_gen = s.id + 1;
            }
            max_seen = max_seen.max(s.id + 1);
        }
        for s in &mut self.virt_strips {
            if s.id == 0 {
                s.id = next_gen.max(20);
                next_gen = s.id + 1;
            }
            max_seen = max_seen.max(s.id + 1);
        }
        self.next_id = max_seen.max(100);

        let bus_ids: Vec<u64> = self.buses.iter().map(|b| b.id).collect();

        // Migrate legacy `routes: Vec<bool>` -> `routed_bus_ids`
        for s in &mut self.hw_strips {
            if s.routed_bus_ids.is_empty() && !s.routes.is_empty() {
                for (i, &on) in s.routes.iter().enumerate() {
                    if on {
                        if let Some(&bid) = bus_ids.get(i) {
                            s.routed_bus_ids.push(bid);
                        }
                    }
                }
            }
            s.routes.clear();
            s.routed_bus_ids.retain(|id| bus_ids.contains(id));
        }
        for s in &mut self.virt_strips {
            if s.routed_bus_ids.is_empty() && !s.routes.is_empty() {
                for (i, &on) in s.routes.iter().enumerate() {
                    if on {
                        if let Some(&bid) = bus_ids.get(i) {
                            s.routed_bus_ids.push(bid);
                        }
                    }
                }
            }
            s.routes.clear();
            s.routed_bus_ids.retain(|id| bus_ids.contains(id));
        }

        if self.recorder.routed_bus_ids.is_empty() && !self.recorder.routes.is_empty() {
            for (i, &on) in self.recorder.routes.iter().enumerate() {
                if on {
                    if let Some(&bid) = bus_ids.get(i) {
                        self.recorder.routed_bus_ids.push(bid);
                    }
                }
            }
        }
        self.recorder.routes.clear();
        self.recorder.routed_bus_ids.retain(|id| bus_ids.contains(id));

        if self.recorder.record_bus_id == 0 || !bus_ids.contains(&self.recorder.record_bus_id) {
            self.recorder.record_bus_id = bus_ids
                .get(self.recorder.record_bus_index)
                .copied()
                .or_else(|| bus_ids.first().copied())
                .unwrap_or(1);
        }

        if self.active_eq_bus_id == 0 || !bus_ids.contains(&self.active_eq_bus_id) {
            self.active_eq_bus_id = bus_ids
                .get(self.active_eq_bus)
                .copied()
                .or_else(|| bus_ids.first().copied())
                .unwrap_or(1);
        }

        for r in &mut self.app_rules {
            r.custom_bus_ids.retain(|id| bus_ids.contains(id));
        }
    }

    pub fn add_hw_strip(&mut self) -> u64 {
        let id = self.alloc_id();
        let num = self.hw_strips.len() + 1;
        let first_bus = self.buses.first().map(|b| b.id);
        self.hw_strips.push(HwStripState::new(id, num, first_bus));
        id
    }

    pub fn remove_hw_strip(&mut self, id: u64) -> bool {
        let before = self.hw_strips.len();
        self.hw_strips.retain(|s| s.id != id);
        self.hw_strips.len() != before
    }

    pub fn add_virt_strip(&mut self) -> u64 {
        let id = self.alloc_id();
        let num = self.virt_strips.len() + 1;
        let first_bus = self.buses.first().map(|b| b.id);
        self.virt_strips
            .push(VirtualStripState::new(id, num, first_bus));
        id
    }

    pub fn remove_virt_strip(&mut self, id: u64) -> bool {
        let before = self.virt_strips.len();
        self.virt_strips.retain(|s| s.id != id);
        self.virt_strips.len() != before
    }

    pub fn add_bus(&mut self) -> u64 {
        let id = self.alloc_id();
        let num = self.buses.len() + 1;
        // Generate next unused A-name (A1, A2, A3, ...)
        let mut n = num;
        while self.buses.iter().any(|b| b.name == format!("A{n}")) {
            n += 1;
        }
        self.buses.push(BusState::new(id, n));
        id
    }

    pub fn remove_bus(&mut self, id: u64) -> bool {
        if self.buses.len() <= 1 {
            return false;
        }
        let before = self.buses.len();
        self.buses.retain(|b| b.id != id);
        if self.buses.len() != before {
            self.normalize();
            true
        } else {
            false
        }
    }

    pub fn get_or_insert_app_rule(&mut self, exe_key: &str, display_name: &str) -> &mut AppAudioRule {
        let key = exe_key.to_lowercase();
        if let Some(pos) = self.app_rules.iter().position(|r| r.exe_key == key) {
            &mut self.app_rules[pos]
        } else {
            let mut rule = AppAudioRule::new(key, display_name.to_string());
            if let Some(first_bus) = self.buses.first() {
                rule.custom_bus_ids.push(first_bus.id);
            }
            self.app_rules.push(rule);
            self.app_rules.last_mut().unwrap()
        }
    }

    pub fn capture_scene(&self) -> SceneSnapshot {
        SceneSnapshot {
            hw_strips: self.hw_strips.clone(),
            virt_strips: self.virt_strips.clone(),
            buses: self.buses.clone(),
            app_rules: self.app_rules.clone(),
        }
    }

    pub fn apply_scene(&mut self, scene: &SceneSnapshot) {
        self.hw_strips = scene.hw_strips.clone();
        self.virt_strips = scene.virt_strips.clone();
        self.buses = scene.buses.clone();
        self.app_rules = scene.app_rules.clone();
        self.normalize();
    }
}

/// Full 6-channel (5.1) metering snapshot: FL, FR, FC, LFE, RL, RR.
#[derive(Debug, Clone, Copy)]
pub struct MeterLevel {
    pub peak_db: [f32; CHANNELS_51],
    pub hold_db: [f32; CHANNELS_51],
    pub comp_gr_db: f32,
    pub limiter_gr_db: f32,
    pub gate_open: bool,
    pub input_channel_count: u16,
}

impl Default for MeterLevel {
    fn default() -> Self {
        Self::silent()
    }
}

impl MeterLevel {
    pub fn silent() -> Self {
        Self {
            peak_db: [-60.0; CHANNELS_51],
            hold_db: [-60.0; CHANNELS_51],
            comp_gr_db: 0.0,
            limiter_gr_db: 0.0,
            gate_open: true,
            input_channel_count: 2,
        }
    }

    pub fn peak_l_db(&self) -> f32 {
        self.peak_db[CH_FL]
    }
    pub fn peak_r_db(&self) -> f32 {
        self.peak_db[CH_FR]
    }
    pub fn hold_l_db(&self) -> f32 {
        self.hold_db[CH_FL]
    }
    pub fn hold_r_db(&self) -> f32 {
        self.hold_db[CH_FR]
    }

    pub fn max_peak_db(&self) -> f32 {
        self.peak_db
            .iter()
            .copied()
            .fold(-60.0_f32, f32::max)
    }

    pub fn has_surround_activity(&self) -> bool {
        self.peak_db[CH_FC] > -55.0
            || self.peak_db[CH_LFE] > -55.0
            || self.peak_db[CH_RL] > -55.0
            || self.peak_db[CH_RR] > -55.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecordState {
    #[default]
    Idle,
    Recording,
    Paused,
}

#[derive(Debug, Clone, Default)]
pub struct RecorderTelemetry {
    pub loaded_file_name: Option<String>,
    pub transport: TransportState,
    pub position_secs: f32,
    pub duration_secs: f32,
    pub record_state: RecordState,
    pub record_secs: f32,
    pub last_recorded_path: Option<String>,
    pub deck_peak_db: f32,
}

#[derive(Debug, Clone, Default)]
pub struct StripRuntimeInfo {
    pub format_tag: String,
    pub device_dropped: bool,
    pub reconnecting: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BusRuntimeInfo {
    pub negotiated_mode: String,
    pub ac3_frames_encoded: u64,
    pub encode_time_ms: f32,
    pub device_dropped: bool,
    pub reconnecting: bool,
    pub reconnect_attempts: u32,
    pub error: Option<String>,
}

impl Default for BusRuntimeInfo {
    fn default() -> Self {
        Self {
            negotiated_mode: "Idle".to_string(),
            ac3_frames_encoded: 0,
            encode_time_ms: 0.0,
            device_dropped: false,
            reconnecting: false,
            reconnect_attempts: 0,
            error: None,
        }
    }
}

/// Live Windows audio session discovered via `IAudioSessionManager2`.
#[derive(Debug, Clone, Default)]
pub struct ActiveAppSession {
    pub exe_key: String,
    pub display_name: String,
    pub pids: Vec<u32>,
    pub endpoint_id: String,
    pub endpoint_name: String,
    pub peak: f32,
    pub is_active: bool,
    pub isolated_routing_active: bool,
}

#[derive(Debug, Clone)]
pub struct AudioTelemetry {
    pub strip_meters: HashMap<u64, MeterLevel>,
    pub strip_info: HashMap<u64, StripRuntimeInfo>,
    pub bus_meters: HashMap<u64, MeterLevel>,
    pub bus_info: HashMap<u64, BusRuntimeInfo>,
    pub bus_auto_upmix_active: HashMap<u64, bool>,
    pub active_app_sessions: Vec<ActiveAppSession>,
    pub any_device_dropped: bool,
    pub eq_spectrum_db: [f32; SPECTRUM_BINS],
    pub recorder: RecorderTelemetry,
    pub engine_running: bool,
    pub sample_rate: u32,
    pub block_frames: usize,
    pub cpu_load_pct: f32,
    pub active_inputs: usize,
    pub active_outputs: usize,
    pub active_test_speaker: Option<&'static str>,
    pub status_message: String,
}

impl Default for AudioTelemetry {
    fn default() -> Self {
        Self {
            strip_meters: HashMap::new(),
            strip_info: HashMap::new(),
            bus_meters: HashMap::new(),
            bus_info: HashMap::new(),
            bus_auto_upmix_active: HashMap::new(),
            active_app_sessions: Vec::new(),
            any_device_dropped: false,
            eq_spectrum_db: [-90.0; SPECTRUM_BINS],
            recorder: RecorderTelemetry::default(),
            engine_running: false,
            sample_rate: SAMPLE_RATE,
            block_frames: BLOCK_FRAMES,
            cpu_load_pct: 0.0,
            active_inputs: 0,
            active_outputs: 0,
            active_test_speaker: None,
            status_message: "Initializing 5.1 WASAPI + AC-3 engine...".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum EngineCommand {
    UpdateConfig(Box<MixerConfig>),
    SetInputSource(u64, InputSource),
    SetBusTarget(u64, OutputTarget, OutputStreamMode),
    RefreshDevices,
    RestartEngine,
    RecorderLoadFile(String),
    RecorderPlayToggle,
    RecorderStop,
    RecorderSeek(f32),
    RecorderSkip(f32),
    RecorderRecordToggle,
    Shutdown,
}

#[derive(Debug, Clone, Default)]
pub struct VirtualMicInfo {
    pub slot: usize,
    pub endpoint_id: String,
    pub pnp_instance_id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default)]
pub struct DeviceInventory {
    pub capture_devices: Vec<AudioDeviceInfo>,
    pub render_devices: Vec<AudioDeviceInfo>,
    pub virtual_endpoints: Vec<VirtualEndpointInfo>,
    pub running_apps: Vec<RunningAppInfo>,
    pub mixxyvox_driver_installed: bool,
    pub virtual_mics: Vec<VirtualMicInfo>,
}

pub fn db_to_linear(db: f32) -> f32 {
    if db <= -59.9 {
        0.0
    } else {
        10.0_f32.powf(db / 20.0)
    }
}

pub fn linear_to_db(lin: f32) -> f32 {
    if lin <= 1e-6 {
        -60.0
    } else {
        (20.0 * lin.log10()).clamp(-60.0, 12.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dynamic_add_remove_and_legacy_config_migration() {
        let mut cfg = MixerConfig::default();
        assert_eq!(cfg.hw_strips.len(), 1);
        assert_eq!(cfg.virt_strips.len(), 1);
        assert_eq!(cfg.buses.len(), 1);
        assert!(cfg.auto_restart_audio);

        // Add dozens of strips/buses dynamically
        for _ in 0..15 {
            cfg.add_hw_strip();
            cfg.add_virt_strip();
            cfg.add_bus();
        }
        assert_eq!(cfg.hw_strips.len(), 16);
        assert_eq!(cfg.virt_strips.len(), 16);
        assert_eq!(cfg.buses.len(), 16);

        // Removing a bus cleanly prunes routes referencing it without corrupting others
        let b2 = cfg.buses[1].id;
        let b3 = cfg.buses[2].id;
        cfg.virt_strips[0].set_routed_to(b2, true);
        cfg.virt_strips[0].set_routed_to(b3, true);
        assert!(cfg.remove_bus(b2));
        assert!(!cfg.virt_strips[0].is_routed_to(b2));
        assert!(cfg.virt_strips[0].is_routed_to(b3));

        // Verify legacy v1 config JSON migrates routes -> routed_bus_ids cleanly
        let legacy_json = r#"{
            "hw_strips": [{"label":"Hardware In 1","source":"None","intellipan_mode":"Color","pan_x":0.0,"pan_y":0.0,"comp":0.0,"gate":0.0,"routes":[true,false,false,false,false],"mono":false,"solo":false,"mute":false,"gain_db":0.0,"limiter_db":0.0}],
            "virt_strips": [{"label":"Virtual 5.1 VAIO","source":"None","eq_bass_db":0.0,"eq_mid_db":0.0,"eq_treble_db":0.0,"pan_x":0.0,"pan_y":0.0,"routes":[true,false,false,false,false],"mid_cut":false,"karaoke":"Off","solo":false,"mute":false,"gain_db":0.0,"limiter_db":0.0}],
            "buses": [{"name":"A1","target":"None","stream_mode":"ToslinkAc3_640k","mix_mode":"AutoUpMix51","mono_state":"Stereo","eq_enabled":false,"eq_bands":[{"enabled":true,"filter_type":"LowShelf","freq_hz":80.0,"gain_db":0.0,"q":0.707},{"enabled":true,"filter_type":"Peaking","freq_hz":250.0,"gain_db":0.0,"q":1.2},{"enabled":true,"filter_type":"Peaking","freq_hz":800.0,"gain_db":0.0,"q":1.2},{"enabled":true,"filter_type":"Peaking","freq_hz":2500.0,"gain_db":0.0,"q":1.2},{"enabled":true,"filter_type":"Peaking","freq_hz":6000.0,"gain_db":0.0,"q":1.2},{"enabled":true,"filter_type":"HighShelf","freq_hz":12000.0,"gain_db":0.0,"q":0.707}],"mute":false,"gain_db":0.0}],
            "recorder": {"routes":[true],"gain_db":0.0,"loop_playback":false,"record_bus_index":0,"record_51_multichannel":false,"output_dir":"recordings"},
            "gui_locked": false,
            "active_eq_bus": 0,
            "saved_scenes": {}
        }"#;
        let mut migrated: MixerConfig = serde_json::from_str(legacy_json).expect("parse legacy");
        migrated.normalize();
        let a1_id = migrated.buses[0].id;
        assert!(a1_id > 0);
        assert!(migrated.virt_strips[0].is_routed_to(a1_id));
        assert!(migrated.auto_restart_audio);
    }
}
