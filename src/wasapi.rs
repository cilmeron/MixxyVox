//! Native Windows Audio Engine for MixxyVox Banana 5.1:
//! - Capture: Hardware WASAPI, 5.1 Software Submix Loopback, Per-App 5.1 Process Loopback
//! - Adaptive PI-Controlled Drift Resampling (`AdaptiveRingReader`) across every clock boundary
//!   (eliminates periodic buffer underruns, sample skips, and crackling!)
//! - Output Backends:
//!     * WASAPI Shared (Event-Driven 2.0 / 5.1)
//!     * WDM / WASAPI Exclusive (Low-Latency Direct 2.0 / 5.1)
//!     * MME WaveOut (Max-Compatibility Buffered 2.0 for USB/Bluetooth/Virtual-Surround headsets)
//!     * Real-Time Dolby Digital AC-3 5.1 TOSLINK (IEC 61937 WASAPI Exclusive 640k / 448k)
//! - Off-thread COM Hotplug (`IMMNotificationClient`) & Session Monitor (`IAudioSessionManager2`)
//!   (zero blocking COM enumeration on the real-time 5.33 ms audio DSP thread!)

use crate::ac3_spdif::{Ac3SpdifEncoder, IEC61937_AC3_BURST_BYTES};
use crate::dsp::{
    downmix_51_to_stereo, AdaptiveRingReader, BusDsp, Frame51, HwStripDsp, SpectrumAnalyzer,
    TestSignalGenerator, VirtualStripDsp, SILENT_51,
};
use crate::model::{
    ActiveAppSession, AppAudioRule, AudioBufferProfile, AudioDeviceInfo, AudioTelemetry,
    BusRuntimeInfo, DeviceInventory, EngineCommand, InputSource, MixerConfig, OutputStreamMode,
    OutputTarget, RunningAppInfo, StripRuntimeInfo, VirtualEndpointInfo, VirtualMicInfo,
    BLOCK_FRAMES, CHANNELS_51,
    CH_FC, CH_FL, CH_FR, CH_RL, CH_RR, SAMPLE_RATE,
};
use crate::recorder::CassetteDeck;
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::RwLock;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::HeapRb;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows::{
    core::{implement, Interface, GUID, HSTRING, PCWSTR, PROPVARIANT},
    Win32::{
        Devices::FunctionDiscovery::{PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName},
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Media::{
            timeBeginPeriod, timeEndPeriod, MMSYSERR_NOERROR,
            Audio::{
                eCapture, eConsole, eRender, waveOutClose, waveOutGetDevCapsW, waveOutGetNumDevs,
                waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
                waveOutWrite, ActivateAudioInterfaceAsync, AudioSessionStateActive,
                AudioSessionStateExpired, EDataFlow, ERole, Endpoints::IAudioMeterInformation,
                IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
                IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
                IAudioRenderClient, IAudioSessionControl2, IAudioSessionManager2,
                IChannelAudioVolume, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
                IMMNotificationClient_Impl, ISimpleAudioVolume, MMDeviceEnumerator,
                AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
                AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
                AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
                CALLBACK_EVENT, DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED,
                HWAVEOUT, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
                WAVEFORMATEXTENSIBLE_0, WAVEHDR, WAVEOUTCAPSW, WAVE_MAPPER, WHDR_DONE,
            },
            KernelStreaming::WAVE_FORMAT_EXTENSIBLE,
            Multimedia::WAVE_FORMAT_IEEE_FLOAT,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
                COINIT_MULTITHREADED, STGM_READ,
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                CreateEventW, GetCurrentThread, SetEvent, SetThreadPriority, WaitForSingleObject,
                THREAD_PRIORITY_TIME_CRITICAL,
            },
            Variant::VT_BLOB,
        },
        UI::Shell::PropertiesSystem::PROPERTYKEY,
    },
};

#[cfg(windows)]
const KSDATAFORMAT_SUBTYPE_PCM_GUID: GUID =
    GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

#[cfg(windows)]
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

#[cfg(windows)]
const KSDATAFORMAT_SUBTYPE_IEC61937_DOLBY_DIGITAL: GUID =
    GUID::from_u128(0x00000092_0000_0010_8000_00aa00389b71);

#[cfg(windows)]
const PKEY_DEVICE_INTERFACE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822),
    pid: 2,
};

#[cfg(windows)]
const WAVE_FORMAT_PCM_TAG: u16 = 0x0001;

#[cfg(windows)]
const WAVE_FORMAT_DOLBY_AC3_SPDIF: u16 = 0x0092;

#[cfg(windows)]
#[repr(C, packed)]
#[derive(Clone, Copy)]
struct WaveFormatExtensibleIec61937 {
    format_ext: WAVEFORMATEXTENSIBLE,
    dw_encoded_samples_per_sec: u32,
    dw_encoded_channel_count: u32,
    dw_average_bit_rate: u32,
}

/// Accurately distinguishes true virtual audio loopback bridges (Voicemeeter, VB-Audio, MixxyVox,
/// Virtual Audio Cable, etc.) from real physical headsets whose marketing names happen to contain
/// "Virtual Surround Sound" (e.g. HyperX / Razer / Logitech / Corsair / SteelSeries headsets!).
pub fn is_virtual_audio_bridge(friendly_name: &str, interface_name: &str) -> bool {
    let f = friendly_name.to_lowercase();
    let i = interface_name.to_lowercase();
    let combined = format!("{f} {i}");

    // Always recognize genuine virtual loopback drivers regardless of custom device name
    if combined.contains("mixxyvox")
        || combined.contains("voicemeeter")
        || combined.contains("vb-audio")
        || combined.contains("vb-cable")
        || combined.contains("virtual audio cable")
        || combined.contains("cable input")
        || combined.contains("cable output")
        || combined.contains("steam streaming")
        || combined.contains("voicemod")
        || combined.contains("steelseries sonar")
        || combined.contains("virtual desktop audio")
    {
        return true;
    }

    // Never classify physical gaming headsets with "Virtual Surround Sound" / spatial APOs as bridges!
    if combined.contains("virtual surround")
        || combined.contains("headset")
        || combined.contains("headphone")
        || combined.contains("earphone")
        || combined.contains("speakers")
        || combined.contains("realtek")
        || combined.contains("high definition audio")
        || combined.contains("nvidia")
        || combined.contains("amd high definition")
        || combined.contains("usb audio")
        || combined.contains("bluetooth")
    {
        return false;
    }

    false
}

pub struct AudioEngineHandle {
    pub cmd_tx: Sender<EngineCommand>,
    pub telemetry: Arc<RwLock<AudioTelemetry>>,
    pub inventory: Arc<RwLock<DeviceInventory>>,
    join: Option<JoinHandle<()>>,
}

impl AudioEngineHandle {
    pub fn start(mut initial_config: MixerConfig) -> Self {
        initial_config.normalize();
        let (cmd_tx, cmd_rx) = unbounded();
        let telemetry = Arc::new(RwLock::new(AudioTelemetry::default()));
        let inventory = Arc::new(RwLock::new(DeviceInventory::default()));

        let tel_clone = Arc::clone(&telemetry);
        let inv_clone = Arc::clone(&inventory);

        let join = thread::Builder::new()
            .name("mixxyvox-audio-core".into())
            .spawn(move || {
                run_audio_core(initial_config, cmd_rx, tel_clone, inv_clone);
            })
            .expect("spawn audio core thread");

        Self {
            cmd_tx,
            telemetry,
            inventory,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: EngineCommand) {
        let _ = self.cmd_tx.send(cmd);
    }
}

impl Drop for AudioEngineHandle {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(EngineCommand::Shutdown);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

struct InputWorker {
    source: InputSource,
    stop: Arc<AtomicBool>,
    consumer: ringbuf::HeapCons<Frame51>,
    reader: AdaptiveRingReader,
    info: Arc<RwLock<StripRuntimeInfo>>,
    channels_seen: Arc<RwLock<u16>>,
    last_reconnect_try: Instant,
    join: Option<JoinHandle<()>>,
}

impl InputWorker {
    fn stop_and_join(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

struct OutputWorker {
    target: OutputTarget,
    mode: OutputStreamMode,
    stop: Arc<AtomicBool>,
    producer: ringbuf::HeapProd<Frame51>,
    target_fill_atomic: Arc<AtomicUsize>,
    runtime_info: Arc<RwLock<BusRuntimeInfo>>,
    last_reconnect_try: Instant,
    reconnect_attempts: u32,
    join: Option<JoinHandle<()>>,
}

impl OutputWorker {
    fn stop_and_join(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

struct AppPidWorker {
    pid: u32,
    exe_key: String,
    endpoint_id: String,
    stop: Arc<AtomicBool>,
    consumer: ringbuf::HeapCons<Frame51>,
    reader: AdaptiveRingReader,
    join: Option<JoinHandle<()>>,
}

impl AppPidWorker {
    fn stop_and_join(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

#[cfg(windows)]
#[implement(IMMNotificationClient)]
struct HotplugClient {
    dirty: Arc<AtomicBool>,
}

#[cfg(windows)]
impl IMMNotificationClient_Impl for HotplugClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        _flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }
}

fn run_audio_core(
    mut cfg: MixerConfig,
    cmd_rx: Receiver<EngineCommand>,
    telemetry: Arc<RwLock<AudioTelemetry>>,
    inventory: Arc<RwLock<DeviceInventory>>,
) {
    #[cfg(windows)]
    unsafe {
        let _ = timeBeginPeriod(1);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }

    // One-time initial inventory before starting the real-time pacing clock
    {
        let inv = enumerate_system_inventory();
        *inventory.write() = inv;
    }

    // Background COM thread handles ALL hotplug notifications, device inventory refreshes, and
    // audio session polling so the real-time 5.33ms audio core NEVER stalls on COM enumeration!
    let hotplug_dirty = Arc::new(AtomicBool::new(false));
    let inv_refresh_req = Arc::new(AtomicBool::new(false));
    let hotplug_ack_for_core = Arc::new(AtomicBool::new(false));
    let session_stop = Arc::new(AtomicBool::new(false));
    let shared_app_rules: Arc<RwLock<Vec<AppAudioRule>>> =
        Arc::new(RwLock::new(cfg.app_rules.clone()));
    let shared_sessions: Arc<RwLock<Vec<ActiveAppSession>>> = Arc::new(RwLock::new(Vec::new()));
    let per_app_capture_mode = Arc::new(AtomicBool::new(false));

    let session_thread = {
        let stop_c = Arc::clone(&session_stop);
        let hotplug_c = Arc::clone(&hotplug_dirty);
        let req_c = Arc::clone(&inv_refresh_req);
        let ack_c = Arc::clone(&hotplug_ack_for_core);
        let inv_c = Arc::clone(&inventory);
        let rules_c = Arc::clone(&shared_app_rules);
        let sess_c = Arc::clone(&shared_sessions);
        let mode_c = Arc::clone(&per_app_capture_mode);
        thread::Builder::new()
            .name("mixxyvox-session-hotplug".into())
            .spawn(move || {
                run_session_and_hotplug_watcher(
                    stop_c, hotplug_c, req_c, ack_c, inv_c, rules_c, sess_c, mode_c,
                );
            })
            .ok()
    };

    let mut hw_dsp: HashMap<u64, HwStripDsp> = HashMap::new();
    let mut virt_dsp: HashMap<u64, VirtualStripDsp> = HashMap::new();
    let mut bus_dsp: HashMap<u64, BusDsp> = HashMap::new();
    let mut test_gens: HashMap<u64, TestSignalGenerator> = HashMap::new();
    let mut spectrum = SpectrumAnalyzer::default();
    let mut cassette = CassetteDeck::default();

    let mut input_workers: HashMap<u64, InputWorker> = HashMap::new();
    let mut output_workers: HashMap<u64, OutputWorker> = HashMap::new();
    let mut app_pid_workers: HashMap<u32, AppPidWorker> = HashMap::new();

    sync_workers_to_config(
        &cfg,
        &mut input_workers,
        &mut output_workers,
        &mut hw_dsp,
        &mut virt_dsp,
        &mut bus_dsp,
        &mut test_gens,
        false,
    );

    let mut raw_strip_in = [SILENT_51; BLOCK_FRAMES];
    let mut processed_strip = [SILENT_51; BLOCK_FRAMES];
    let mut cassette_block = [SILENT_51; BLOCK_FRAMES];
    let mut app_block = [SILENT_51; BLOCK_FRAMES];
    let mut bus_mix: HashMap<u64, [Frame51; BLOCK_FRAMES]> = HashMap::new();

    let block_dur = Duration::from_secs_f64(BLOCK_FRAMES as f64 / SAMPLE_RATE as f64);
    let mut next_tick = Instant::now();
    let mut ui_counter: u32 = 0;
    let mut last_maintenance = Instant::now();

    {
        let mut t = telemetry.write();
        t.engine_running = true;
        t.status_message = "5.1 Audio Engine Running (48 kHz Drift-Locked)".to_string();
    }

    loop {
        let mut shutdown = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                EngineCommand::UpdateConfig(mut new_cfg) => {
                    new_cfg.normalize();
                    *shared_app_rules.write() = new_cfg.app_rules.clone();
                    let prof_changed = new_cfg.buffer_profile != cfg.buffer_profile;
                    cfg = *new_cfg;
                    if prof_changed {
                        let in_tf = cfg.buffer_profile.input_target_frames();
                        for w in input_workers.values_mut() {
                            w.reader.set_target_fill(in_tf);
                        }
                        for w in app_pid_workers.values_mut() {
                            w.reader.set_target_fill(in_tf);
                        }
                        for w in output_workers.values_mut() {
                            let out_tf = target_fill_for_mode(w.mode, cfg.buffer_profile);
                            w.target_fill_atomic.store(out_tf, Ordering::Relaxed);
                        }
                    }
                    let use_per_app = should_use_per_app_capture(&cfg);
                    per_app_capture_mode.store(use_per_app, Ordering::Relaxed);
                    sync_workers_to_config(
                        &cfg,
                        &mut input_workers,
                        &mut output_workers,
                        &mut hw_dsp,
                        &mut virt_dsp,
                        &mut bus_dsp,
                        &mut test_gens,
                        use_per_app,
                    );
                }
                EngineCommand::SetInputSource(strip_id, src) => {
                    set_strip_source_by_id(&mut cfg, strip_id, src);
                    let use_per_app = should_use_per_app_capture(&cfg);
                    per_app_capture_mode.store(use_per_app, Ordering::Relaxed);
                    sync_workers_to_config(
                        &cfg,
                        &mut input_workers,
                        &mut output_workers,
                        &mut hw_dsp,
                        &mut virt_dsp,
                        &mut bus_dsp,
                        &mut test_gens,
                        use_per_app,
                    );
                }
                EngineCommand::SetBusTarget(bus_id, target, mode) => {
                    if let Some(bus) = cfg.buses.iter_mut().find(|b| b.id == bus_id) {
                        bus.target = target;
                        bus.stream_mode = mode;
                    }
                    let use_per_app = should_use_per_app_capture(&cfg);
                    sync_workers_to_config(
                        &cfg,
                        &mut input_workers,
                        &mut output_workers,
                        &mut hw_dsp,
                        &mut virt_dsp,
                        &mut bus_dsp,
                        &mut test_gens,
                        use_per_app,
                    );
                }
                EngineCommand::RefreshDevices => {
                    // Non-blocking! Hand off COM enumeration to background watcher thread so audio never stalls!
                    inv_refresh_req.store(true, Ordering::Release);
                }
                EngineCommand::RestartEngine => {
                    for (_, w) in input_workers.drain() {
                        w.stop_and_join();
                    }
                    for (_, w) in output_workers.drain() {
                        w.stop_and_join();
                    }
                    for (_, w) in app_pid_workers.drain() {
                        w.stop_and_join();
                    }
                    inv_refresh_req.store(true, Ordering::Release);
                    let use_per_app = should_use_per_app_capture(&cfg);
                    per_app_capture_mode.store(use_per_app, Ordering::Relaxed);
                    sync_workers_to_config(
                        &cfg,
                        &mut input_workers,
                        &mut output_workers,
                        &mut hw_dsp,
                        &mut virt_dsp,
                        &mut bus_dsp,
                        &mut test_gens,
                        use_per_app,
                    );
                    telemetry.write().status_message =
                        "Restarted 5.1 audio engine (drift-locked)".to_string();
                    next_tick = Instant::now();
                }
                EngineCommand::RecorderLoadFile(path) => {
                    if let Err(e) = cassette.load_file(&path) {
                        telemetry.write().status_message = e;
                    }
                }
                EngineCommand::RecorderPlayToggle => cassette.play_toggle(),
                EngineCommand::RecorderStop => cassette.stop(),
                EngineCommand::RecorderSeek(secs) => cassette.seek_secs(secs),
                EngineCommand::RecorderSkip(delta) => cassette.skip_secs(delta),
                EngineCommand::RecorderRecordToggle => {
                    if let Err(e) = cassette.record_toggle(&cfg.recorder) {
                        telemetry.write().status_message = e;
                    }
                }
                EngineCommand::Shutdown => {
                    shutdown = true;
                }
            }
        }
        if shutdown {
            break;
        }

        // Non-blocking periodic maintenance (~350ms cadence, zero COM enumeration here!)
        let now_maint = Instant::now();
        let hotplug_event = hotplug_ack_for_core.swap(false, Ordering::AcqRel);
        if hotplug_event || now_maint.duration_since(last_maintenance) >= Duration::from_millis(350)
        {
            last_maintenance = now_maint;

            let use_per_app = should_use_per_app_capture(&cfg);
            per_app_capture_mode.store(use_per_app, Ordering::Relaxed);
            if use_per_app {
                let sessions_snap = shared_sessions.read().clone();
                sync_per_app_workers(&sessions_snap, &mut app_pid_workers, cfg.buffer_profile);
            } else if !app_pid_workers.is_empty() {
                for (_, w) in app_pid_workers.drain() {
                    w.stop_and_join();
                }
            }

            if cfg.auto_restart_audio {
                let bus_ids_to_check: Vec<(u64, OutputTarget, OutputStreamMode)> = cfg
                    .buses
                    .iter()
                    .filter(|b| b.target.is_connected())
                    .map(|b| (b.id, b.target.clone(), b.stream_mode))
                    .collect();

                for (bid, target, mode) in bus_ids_to_check {
                    let should_retry = if let Some(w) = output_workers.get_mut(&bid) {
                        let dropped = w.runtime_info.read().device_dropped;
                        if dropped {
                            let elapsed = now_maint.duration_since(w.last_reconnect_try);
                            if hotplug_event || elapsed >= Duration::from_millis(1500) {
                                w.last_reconnect_try = now_maint;
                                w.reconnect_attempts = w.reconnect_attempts.saturating_add(1);
                                let mut bi = w.runtime_info.write();
                                bi.reconnecting = true;
                                bi.reconnect_attempts = w.reconnect_attempts;
                                inv_refresh_req.store(true, Ordering::Release);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    };

                    if should_retry {
                        let resolved_target: Option<OutputTarget> = {
                            let inv = inventory.read();
                            match &target {
                                OutputTarget::RenderDevice { id, name } => {
                                    resolve_device_by_id_or_name(&inv.render_devices, id, name)
                                        .map(|d| OutputTarget::RenderDevice {
                                            id: d.id.clone(),
                                            name: d.name.clone(),
                                        })
                                }
                                OutputTarget::VirtualMic { .. } => {
                                    #[cfg(windows)]
                                    {
                                        if mixxyvox_driver_available() {
                                            Some(target.clone())
                                        } else {
                                            None
                                        }
                                    }
                                    #[cfg(not(windows))]
                                    {
                                        None
                                    }
                                }
                                OutputTarget::None => None,
                            }
                        };
                        if let Some(effective_target) = resolved_target {
                            if effective_target != target {
                                if let Some(b) = cfg.buses.iter_mut().find(|b| b.id == bid) {
                                    b.target = effective_target.clone();
                                }
                            }
                            let prev_attempts = output_workers
                                .get(&bid)
                                .map(|w| w.reconnect_attempts)
                                .unwrap_or(1);
                            if let Some(old) = output_workers.remove(&bid) {
                                old.stop_and_join();
                            }
                            let mut fresh = spawn_render_worker(
                                effective_target.clone(),
                                mode,
                                cfg.buffer_profile,
                            );
                            fresh.reconnect_attempts = prev_attempts;
                            fresh.last_reconnect_try = now_maint;
                            output_workers.insert(bid, fresh);
                            telemetry.write().status_message = format!(
                                "Auto-reconnecting {} (attempt #{})...",
                                effective_target.display_name(),
                                prev_attempts
                            );
                        }
                    }
                }

                let all_strip_sources: Vec<(u64, InputSource)> = cfg
                    .hw_strips
                    .iter()
                    .map(|s| (s.id, s.source.clone()))
                    .chain(cfg.virt_strips.iter().map(|s| (s.id, s.source.clone())))
                    .collect();
                for (sid, src) in all_strip_sources {
                    let dropped = input_workers
                        .get(&sid)
                        .map(|w| {
                            w.info.read().device_dropped
                                && (hotplug_event
                                    || now_maint.duration_since(w.last_reconnect_try)
                                        >= Duration::from_millis(1500))
                        })
                        .unwrap_or(false);
                    if dropped && needs_capture_worker(&src) {
                        let healed_src = {
                            let inv = inventory.read();
                            match &src {
                                InputSource::CaptureDevice { id, name } => {
                                    resolve_device_by_id_or_name(&inv.capture_devices, id, name)
                                        .map(|d| InputSource::CaptureDevice {
                                            id: d.id.clone(),
                                            name: d.name.clone(),
                                        })
                                        .unwrap_or_else(|| src.clone())
                                }
                                InputSource::LoopbackDevice { id, name } => {
                                    resolve_device_by_id_or_name(&inv.render_devices, id, name)
                                        .map(|d| InputSource::LoopbackDevice {
                                            id: d.id.clone(),
                                            name: d.name.clone(),
                                        })
                                        .unwrap_or_else(|| src.clone())
                                }
                                _ => src.clone(),
                            }
                        };
                        if healed_src != src {
                            if let Some(s) = cfg.hw_strips.iter_mut().find(|s| s.id == sid) {
                                s.source = healed_src.clone();
                            } else if let Some(s) = cfg.virt_strips.iter_mut().find(|s| s.id == sid) {
                                s.source = healed_src.clone();
                            }
                        }
                        if let Some(old) = input_workers.remove(&sid) {
                            old.stop_and_join();
                        }
                        if !(use_per_app && is_vb_virtual_loopback(&healed_src)) {
                            input_workers.insert(
                                sid,
                                spawn_capture_worker(healed_src, cfg.buffer_profile),
                            );
                        }
                    }
                }
            }
        }

        let proc_start = Instant::now();

        bus_mix.retain(|id, _| cfg.buses.iter().any(|b| b.id == *id));
        for b in &cfg.buses {
            bus_mix
                .entry(b.id)
                .and_modify(|buf| buf.fill(SILENT_51))
                .or_insert([SILENT_51; BLOCK_FRAMES]);
        }

        let any_solo = cfg.hw_strips.iter().any(|s| s.solo)
            || cfg.virt_strips.iter().any(|s| s.solo);

        let mut active_test_speaker: Option<&'static str> = None;

        // Per-app capture drain using drift-compensated AdaptiveRingReader
        let use_per_app = per_app_capture_mode.load(Ordering::Relaxed);
        let mut virt_per_app_accum: HashMap<u64, [Frame51; BLOCK_FRAMES]> = HashMap::new();
        if use_per_app {
            let first_vb_strip_id = cfg
                .virt_strips
                .iter()
                .find(|s| is_vb_virtual_loopback(&s.source))
                .map(|s| s.id);

            for w in app_pid_workers.values_mut() {
                let occ = w.consumer.occupied_len();
                w.reader.pull(occ, &mut app_block, || w.consumer.try_pop());

                let rule = cfg.app_rules.iter().find(|r| r.exe_key == w.exe_key);
                let (vol, pan, mute, override_routing, custom_buses) = if let Some(r) = rule {
                    (
                        r.volume.clamp(0.0, 1.5),
                        r.pan.clamp(-1.0, 1.0),
                        r.mute,
                        r.override_routing,
                        r.custom_bus_ids.as_slice(),
                    )
                } else {
                    (1.0, 0.0, false, false, &[][..])
                };

                if mute || vol <= 0.0001 {
                    continue;
                }

                let l_pan = (1.0 - pan.max(0.0)).clamp(0.0, 1.0) * vol;
                let r_pan = (1.0 + pan.min(0.0)).clamp(0.0, 1.0) * vol;
                let c_pan = (1.0 - 0.5 * pan.abs()) * vol;

                for f in &mut app_block {
                    f[CH_FL] = (f[CH_FL] * l_pan).clamp(-1.0, 1.0);
                    f[CH_FR] = (f[CH_FR] * r_pan).clamp(-1.0, 1.0);
                    f[CH_FC] = (f[CH_FC] * c_pan).clamp(-1.0, 1.0);
                    f[3] = (f[3] * vol).clamp(-1.0, 1.0);
                    f[CH_RL] = (f[CH_RL] * l_pan).clamp(-1.0, 1.0);
                    f[CH_RR] = (f[CH_RR] * r_pan).clamp(-1.0, 1.0);
                }

                if override_routing {
                    for &bid in custom_buses {
                        if let Some(dst) = bus_mix.get_mut(&bid) {
                            for i in 0..BLOCK_FRAMES {
                                for ch in 0..CHANNELS_51 {
                                    dst[i][ch] += app_block[i][ch];
                                }
                            }
                        }
                    }
                } else {
                    let target_strip = cfg
                        .virt_strips
                        .iter()
                        .find(|s| {
                            matches!(&s.source, InputSource::LoopbackDevice { id, .. } if *id == w.endpoint_id)
                        })
                        .map(|s| s.id)
                        .or(first_vb_strip_id);
                    if let Some(sid) = target_strip {
                        let acc = virt_per_app_accum
                            .entry(sid)
                            .or_insert([SILENT_51; BLOCK_FRAMES]);
                        for i in 0..BLOCK_FRAMES {
                            for ch in 0..CHANNELS_51 {
                                acc[i][ch] += app_block[i][ch];
                            }
                        }
                    }
                }
            }
        }

        // Process all Hardware Input Strips (with drift-compensated AdaptiveRingReader!)
        for st in &cfg.hw_strips {
            raw_strip_in.fill(SILENT_51);
            match &st.source {
                InputSource::None => {}
                InputSource::TestSignal(kind) => {
                    let gen = test_gens.entry(st.id).or_default();
                    if let Some(spk) = gen.fill_block(*kind, &mut raw_strip_in) {
                        active_test_speaker = Some(spk);
                    }
                }
                _ => {
                    if let Some(worker) = input_workers.get_mut(&st.id) {
                        let occ = worker.consumer.occupied_len();
                        worker
                            .reader
                            .pull(occ, &mut raw_strip_in, || worker.consumer.try_pop());
                    }
                }
            }

            let muted_by_solo = any_solo && !st.solo;
            let dsp = hw_dsp.entry(st.id).or_default();
            dsp.process_block(&raw_strip_in, &mut processed_strip, st, muted_by_solo);

            for &bid in &st.routed_bus_ids {
                if let Some(dst) = bus_mix.get_mut(&bid) {
                    for i in 0..BLOCK_FRAMES {
                        for ch in 0..CHANNELS_51 {
                            dst[i][ch] += processed_strip[i][ch];
                        }
                    }
                }
            }
        }

        // Process all Virtual 5.1 Input Strips (with drift-compensated AdaptiveRingReader!)
        for st in &cfg.virt_strips {
            raw_strip_in.fill(SILENT_51);
            if use_per_app && is_vb_virtual_loopback(&st.source) {
                if let Some(acc) = virt_per_app_accum.get(&st.id) {
                    raw_strip_in.copy_from_slice(acc);
                }
            } else {
                match &st.source {
                    InputSource::None => {}
                    InputSource::TestSignal(kind) => {
                        let gen = test_gens.entry(st.id).or_default();
                        if let Some(spk) = gen.fill_block(*kind, &mut raw_strip_in) {
                            active_test_speaker = Some(spk);
                        }
                    }
                    _ => {
                        if let Some(worker) = input_workers.get_mut(&st.id) {
                            let occ = worker.consumer.occupied_len();
                            worker
                                .reader
                                .pull(occ, &mut raw_strip_in, || worker.consumer.try_pop());
                        }
                    }
                }
            }

            let muted_by_solo = any_solo && !st.solo;
            let dsp = virt_dsp.entry(st.id).or_default();
            dsp.process_block(&raw_strip_in, &mut processed_strip, st, muted_by_solo);

            for &bid in &st.routed_bus_ids {
                if let Some(dst) = bus_mix.get_mut(&bid) {
                    for i in 0..BLOCK_FRAMES {
                        for ch in 0..CHANNELS_51 {
                            dst[i][ch] += processed_strip[i][ch];
                        }
                    }
                }
            }
        }

        // Mix Cassette Tape Player into enabled buses
        cassette.fill_playback_block(&mut cassette_block, &cfg.recorder);
        for &bid in &cfg.recorder.routed_bus_ids {
            if let Some(dst) = bus_mix.get_mut(&bid) {
                for i in 0..BLOCK_FRAMES {
                    for ch in 0..CHANNELS_51 {
                        dst[i][ch] += cassette_block[i][ch];
                    }
                }
            }
        }

        // Process all Output Buses & push to output workers
        for bus in &cfg.buses {
            if let Some(buf) = bus_mix.get_mut(&bus.id) {
                let dsp = bus_dsp.entry(bus.id).or_default();
                dsp.process_block(buf, bus);

                if bus.id == cfg.active_eq_bus_id {
                    spectrum.push_block(buf);
                }

                if let Some(out_worker) = output_workers.get_mut(&bus.id) {
                    if out_worker.producer.vacant_len() >= BLOCK_FRAMES {
                        out_worker.producer.push_slice(buf);
                    }
                }
            }
        }

        if let Some(rec_buf) = bus_mix.get(&cfg.recorder.record_bus_id) {
            cassette.record_block(rec_buf);
        }

        let proc_us = proc_start.elapsed().as_secs_f32() * 1_000_000.0;
        let budget_us = (BLOCK_FRAMES as f32 / SAMPLE_RATE as f32) * 1_000_000.0;
        let cpu_pct = (proc_us / budget_us * 100.0).clamp(0.0, 100.0);

        ui_counter = ui_counter.wrapping_add(1);
        if ui_counter % 3 == 0 {
            let mut t = telemetry.write();
            t.strip_meters.clear();
            t.strip_info.clear();
            t.bus_meters.clear();
            t.bus_info.clear();
            t.bus_auto_upmix_active.clear();
            let mut any_dropped = false;

            for st in &cfg.hw_strips {
                let dsp = hw_dsp.entry(st.id).or_default();
                let info = if let Some(w) = input_workers.get(&st.id) {
                    dsp.meter.input_channel_count = *w.channels_seen.read();
                    let si = w.info.read().clone();
                    if si.device_dropped {
                        any_dropped = true;
                    }
                    si
                } else {
                    dsp.meter.input_channel_count = 2;
                    StripRuntimeInfo {
                        format_tag: match st.source {
                            InputSource::TestSignal(_) => "48k 5.1 Test".into(),
                            _ => String::new(),
                        },
                        ..Default::default()
                    }
                };
                t.strip_meters.insert(st.id, dsp.meter.snapshot_and_decay());
                t.strip_info.insert(st.id, info);
            }

            for st in &cfg.virt_strips {
                let dsp = virt_dsp.entry(st.id).or_default();
                let info = if use_per_app && is_vb_virtual_loopback(&st.source) {
                    dsp.meter.input_channel_count = 6;
                    StripRuntimeInfo {
                        format_tag: "48kHz 5.1 Per-App".into(),
                        ..Default::default()
                    }
                } else if let Some(w) = input_workers.get(&st.id) {
                    dsp.meter.input_channel_count = *w.channels_seen.read();
                    let si = w.info.read().clone();
                    if si.device_dropped {
                        any_dropped = true;
                    }
                    si
                } else {
                    dsp.meter.input_channel_count = 6;
                    StripRuntimeInfo {
                        format_tag: match st.source {
                            InputSource::TestSignal(_) => "48k 5.1 Test".into(),
                            _ => String::new(),
                        },
                        ..Default::default()
                    }
                };
                t.strip_meters.insert(st.id, dsp.meter.snapshot_and_decay());
                t.strip_info.insert(st.id, info);
            }

            for bus in &cfg.buses {
                let dsp = bus_dsp.entry(bus.id).or_default();
                t.bus_meters.insert(bus.id, dsp.meter.snapshot_and_decay());
                t.bus_auto_upmix_active
                    .insert(bus.id, dsp.auto_upmix_active());
                let bi = if let Some(w) = output_workers.get(&bus.id) {
                    let binfo = w.runtime_info.read().clone();
                    if binfo.device_dropped {
                        any_dropped = true;
                    }
                    binfo
                } else {
                    BusRuntimeInfo::default()
                };
                t.bus_info.insert(bus.id, bi);
            }

            t.any_device_dropped = any_dropped;
            t.active_app_sessions = shared_sessions.read().clone();
            t.eq_spectrum_db = spectrum.compute_bins();
            t.recorder = cassette.telemetry();
            t.cpu_load_pct = t.cpu_load_pct * 0.85 + cpu_pct * 0.15;
            t.active_inputs = cfg
                .hw_strips
                .iter()
                .filter(|s| s.source.is_connected())
                .count()
                + cfg
                    .virt_strips
                    .iter()
                    .filter(|s| s.source.is_connected())
                    .count();
            t.active_outputs = output_workers.len();
            t.active_test_speaker = active_test_speaker;
        }

        next_tick += block_dur;
        let now = Instant::now();
        if next_tick > now {
            let wait = next_tick - now;
            if wait > Duration::from_millis(1) {
                thread::sleep(wait - Duration::from_micros(600));
            }
            while Instant::now() < next_tick {
                std::hint::spin_loop();
            }
        } else if now - next_tick > Duration::from_millis(50) {
            next_tick = now;
        }
    }

    session_stop.store(true, Ordering::Relaxed);
    if let Some(h) = session_thread {
        let _ = h.join();
    }
    cassette.stop();
    for (_, w) in input_workers.drain() {
        w.stop_and_join();
    }
    for (_, w) in output_workers.drain() {
        w.stop_and_join();
    }
    for (_, w) in app_pid_workers.drain() {
        w.stop_and_join();
    }

    #[cfg(windows)]
    unsafe {
        let _ = timeEndPeriod(1);
    }
}

fn target_fill_for_mode(mode: OutputStreamMode, profile: AudioBufferProfile) -> usize {
    if mode.ac3_bitrate_kbps().is_some() {
        profile.ac3_target_frames()
    } else {
        profile.output_target_frames()
    }
}

fn is_vb_virtual_loopback(src: &InputSource) -> bool {
    if let InputSource::LoopbackDevice { name, .. } = src {
        is_virtual_audio_bridge(name, "")
    } else {
        false
    }
}

fn should_use_per_app_capture(cfg: &MixerConfig) -> bool {
    if cfg.app_rules.iter().any(|r| r.override_routing) {
        return true;
    }
    let vb_ids: HashSet<&str> = cfg
        .virt_strips
        .iter()
        .filter_map(|s| match &s.source {
            InputSource::LoopbackDevice { id, .. } if is_vb_virtual_loopback(&s.source) => {
                Some(id.as_str())
            }
            _ => None,
        })
        .collect();
    vb_ids.len() >= 2
}

fn set_strip_source_by_id(cfg: &mut MixerConfig, strip_id: u64, src: InputSource) {
    if let Some(s) = cfg.hw_strips.iter_mut().find(|s| s.id == strip_id) {
        s.source = src;
    } else if let Some(s) = cfg.virt_strips.iter_mut().find(|s| s.id == strip_id) {
        s.source = src;
    }
}

fn sync_workers_to_config(
    cfg: &MixerConfig,
    input_workers: &mut HashMap<u64, InputWorker>,
    output_workers: &mut HashMap<u64, OutputWorker>,
    hw_dsp: &mut HashMap<u64, HwStripDsp>,
    virt_dsp: &mut HashMap<u64, VirtualStripDsp>,
    bus_dsp: &mut HashMap<u64, BusDsp>,
    test_gens: &mut HashMap<u64, TestSignalGenerator>,
    use_per_app: bool,
) {
    let mut desired_inputs: HashMap<u64, InputSource> = HashMap::new();
    for s in &cfg.hw_strips {
        hw_dsp.entry(s.id).or_default();
        if needs_capture_worker(&s.source) {
            desired_inputs.insert(s.id, s.source.clone());
        }
    }
    for s in &cfg.virt_strips {
        virt_dsp.entry(s.id).or_default();
        if needs_capture_worker(&s.source) && !(use_per_app && is_vb_virtual_loopback(&s.source)) {
            desired_inputs.insert(s.id, s.source.clone());
        }
    }

    let stale_in: Vec<u64> = input_workers
        .iter()
        .filter(|(id, w)| desired_inputs.get(id) != Some(&w.source))
        .map(|(&id, _)| id)
        .collect();
    for id in stale_in {
        if let Some(w) = input_workers.remove(&id) {
            w.stop_and_join();
        }
    }
    for (id, src) in desired_inputs {
        if !input_workers.contains_key(&id) {
            input_workers.insert(id, spawn_capture_worker(src, cfg.buffer_profile));
        }
    }

    hw_dsp.retain(|id, _| cfg.hw_strips.iter().any(|s| s.id == *id));
    virt_dsp.retain(|id, _| cfg.virt_strips.iter().any(|s| s.id == *id));
    test_gens.retain(|id, _| {
        cfg.hw_strips.iter().any(|s| s.id == *id) || cfg.virt_strips.iter().any(|s| s.id == *id)
    });

    let mut desired_outputs: HashMap<u64, (OutputTarget, OutputStreamMode)> = HashMap::new();
    for b in &cfg.buses {
        bus_dsp.entry(b.id).or_default();
        if b.target.is_connected() {
            desired_outputs.insert(b.id, (b.target.clone(), b.stream_mode));
        }
    }
    let stale_out: Vec<u64> = output_workers
        .iter()
        .filter(|(id, w)| match desired_outputs.get(id) {
            Some((t, m)) => *t != w.target || *m != w.mode,
            None => true,
        })
        .map(|(&id, _)| id)
        .collect();
    for id in stale_out {
        if let Some(w) = output_workers.remove(&id) {
            w.stop_and_join();
        }
    }
    for (id, (target, mode)) in desired_outputs {
        if !output_workers.contains_key(&id) {
            output_workers.insert(id, spawn_render_worker(target, mode, cfg.buffer_profile));
        }
    }
    bus_dsp.retain(|id, _| cfg.buses.iter().any(|b| b.id == *id));
}

fn sync_per_app_workers(
    sessions: &[ActiveAppSession],
    app_pid_workers: &mut HashMap<u32, AppPidWorker>,
    profile: AudioBufferProfile,
) {
    let mut desired: HashMap<u32, (String, String)> = HashMap::new();
    for s in sessions {
        for &pid in &s.pids {
            desired.insert(pid, (s.exe_key.clone(), s.endpoint_id.clone()));
        }
    }

    let stale: Vec<u32> = app_pid_workers
        .keys()
        .copied()
        .filter(|pid| !desired.contains_key(pid))
        .collect();
    for pid in stale {
        if let Some(w) = app_pid_workers.remove(&pid) {
            w.stop_and_join();
        }
    }

    for (pid, (exe_key, endpoint_id)) in desired {
        if let Some(w) = app_pid_workers.get_mut(&pid) {
            w.exe_key = exe_key;
            w.endpoint_id = endpoint_id;
        } else {
            app_pid_workers.insert(pid, spawn_app_pid_worker(pid, exe_key, endpoint_id, profile));
        }
    }
}

fn needs_capture_worker(src: &InputSource) -> bool {
    matches!(
        src,
        InputSource::CaptureDevice { .. }
            | InputSource::LoopbackDevice { .. }
            | InputSource::AppLoopback { .. }
    )
}

fn spawn_capture_worker(source: InputSource, profile: AudioBufferProfile) -> InputWorker {
    // Generous 16,384-frame (~341ms) ring capacity so adaptive resampler has abundant headroom
    let rb = HeapRb::<Frame51>::new(BLOCK_FRAMES * 64);
    let (prod, cons) = rb.split();
    let stop = Arc::new(AtomicBool::new(false));
    let info = Arc::new(RwLock::new(StripRuntimeInfo {
        format_tag: "Connecting...".to_string(),
        ..Default::default()
    }));
    let channels_seen = Arc::new(RwLock::new(2u16));

    let src_c = source.clone();
    let stop_c = Arc::clone(&stop);
    let info_c = Arc::clone(&info);
    let ch_c = Arc::clone(&channels_seen);

    let join = thread::Builder::new()
        .name("mixxyvox-wasapi-in".into())
        .spawn(move || {
            #[cfg(windows)]
            {
                if let Err(e) = windows_capture_loop(src_c, prod, stop_c, info_c.clone(), ch_c) {
                    let mut si = info_c.write();
                    si.format_tag = "DROPPED".to_string();
                    si.device_dropped = true;
                    si.error = Some(e);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (src_c, prod, stop_c, ch_c);
                let mut si = info_c.write();
                si.device_dropped = true;
                si.error = Some("WASAPI capture requires Windows".to_string());
            }
        })
        .ok();

    InputWorker {
        source,
        stop,
        consumer: cons,
        reader: AdaptiveRingReader::new(profile.input_target_frames()),
        info,
        channels_seen,
        last_reconnect_try: Instant::now(),
        join,
    }
}

fn spawn_app_pid_worker(
    pid: u32,
    exe_key: String,
    endpoint_id: String,
    profile: AudioBufferProfile,
) -> AppPidWorker {
    let rb = HeapRb::<Frame51>::new(BLOCK_FRAMES * 64);
    let (prod, cons) = rb.split();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let dummy_info = Arc::new(RwLock::new(StripRuntimeInfo::default()));
    let dummy_ch = Arc::new(RwLock::new(6u16));
    let src = InputSource::AppLoopback {
        pid,
        name: exe_key.clone(),
    };

    let join = thread::Builder::new()
        .name(format!("mixxyvox-app-{pid}"))
        .spawn(move || {
            #[cfg(windows)]
            {
                let _ = windows_capture_loop(src, prod, stop_c, dummy_info, dummy_ch);
            }
            #[cfg(not(windows))]
            {
                let _ = (src, prod, stop_c, dummy_info, dummy_ch);
            }
        })
        .ok();

    AppPidWorker {
        pid,
        exe_key,
        endpoint_id,
        stop,
        consumer: cons,
        reader: AdaptiveRingReader::new(profile.input_target_frames()),
        join,
    }
}

fn spawn_render_worker(
    target: OutputTarget,
    mode: OutputStreamMode,
    profile: AudioBufferProfile,
) -> OutputWorker {
    // 16,384 frames (~341ms) ring buffer + PI adaptive resampler = zero drift crackles!
    let rb = HeapRb::<Frame51>::new(BLOCK_FRAMES * 64);
    let (prod, cons) = rb.split();
    let stop = Arc::new(AtomicBool::new(false));
    let target_fill_atomic = Arc::new(AtomicUsize::new(target_fill_for_mode(mode, profile)));
    let runtime_info = Arc::new(RwLock::new(BusRuntimeInfo {
        negotiated_mode: "Starting...".to_string(),
        ..Default::default()
    }));

    let target_c = target.clone();
    let stop_c = Arc::clone(&stop);
    let info_c = Arc::clone(&runtime_info);
    let tf_c = Arc::clone(&target_fill_atomic);

    let join = thread::Builder::new()
        .name("mixxyvox-audio-out".into())
        .spawn(move || {
            #[cfg(windows)]
            {
                let res = match target_c {
                    OutputTarget::VirtualMic { slot, name } => {
                        windows_render_virtual_mic_loop(slot, &name, cons, stop_c, tf_c, info_c.clone())
                    }
                    OutputTarget::RenderDevice { id, name } => match mode {
                        OutputStreamMode::ToslinkAc3_640k => windows_render_ac3_toslink_loop(
                            &id,
                            640,
                            cons,
                            stop_c,
                            tf_c,
                            info_c.clone(),
                        ),
                        OutputStreamMode::ToslinkAc3_448k => windows_render_ac3_toslink_loop(
                            &id,
                            448,
                            cons,
                            stop_c,
                            tf_c,
                            info_c.clone(),
                        ),
                        OutputStreamMode::PcmStereoShared | OutputStreamMode::Pcm51Shared => {
                            windows_render_pcm_shared_loop(
                                &id,
                                mode == OutputStreamMode::Pcm51Shared,
                                cons,
                                stop_c,
                                tf_c,
                                info_c.clone(),
                            )
                        }
                        OutputStreamMode::WdmExclusiveStereo
                        | OutputStreamMode::WdmExclusive51 => windows_render_wdm_exclusive_loop(
                            &id,
                            mode == OutputStreamMode::WdmExclusive51,
                            cons,
                            stop_c,
                            tf_c,
                            info_c.clone(),
                        ),
                        OutputStreamMode::MmeStereo => windows_render_mme_loop(
                            &name,
                            cons,
                            stop_c,
                            tf_c,
                            info_c.clone(),
                        ),
                    },
                    OutputTarget::None => Ok(()),
                };
                if let Err(e) = res {
                    let mut info = info_c.write();
                    info.negotiated_mode = "DROPPED".to_string();
                    info.device_dropped = true;
                    info.reconnecting = false;
                    info.error = Some(e);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (target_c, mode, cons, stop_c, tf_c);
                let mut info = info_c.write();
                info.device_dropped = true;
                info.error = Some("Windows audio output requires Windows".to_string());
            }
        })
        .ok();

    OutputWorker {
        target,
        mode,
        stop,
        producer: prod,
        target_fill_atomic,
        runtime_info,
        last_reconnect_try: Instant::now(),
        reconnect_attempts: 0,
        join,
    }
}

/// Off-audio-thread COM watcher:
///  1. Registers `IMMNotificationClient` for instant HDMI/TOSLINK/USB disconnect & reconnect.
///  2. Performs ALL `enumerate_system_inventory()` refreshes completely off the audio thread!
///  3. Polls `IAudioSessionManager2` every ~350 ms for per-app audio control.
#[allow(clippy::too_many_arguments)]
fn run_session_and_hotplug_watcher(
    stop: Arc<AtomicBool>,
    hotplug_dirty: Arc<AtomicBool>,
    inv_refresh_req: Arc<AtomicBool>,
    hotplug_ack_for_core: Arc<AtomicBool>,
    inventory_out: Arc<RwLock<DeviceInventory>>,
    app_rules: Arc<RwLock<Vec<AppAudioRule>>>,
    sessions_out: Arc<RwLock<Vec<ActiveAppSession>>>,
    per_app_capture_mode: Arc<AtomicBool>,
) {
    #[cfg(windows)]
    {
        let _com = ComGuard::init();
        unsafe {
            let Ok(enumerator) =
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return;
            };

            let notif: IMMNotificationClient = HotplugClient {
                dirty: Arc::clone(&hotplug_dirty),
            }
            .into();
            let registered = enumerator
                .RegisterEndpointNotificationCallback(&notif)
                .is_ok();

            let my_pid = std::process::id();

            while !stop.load(Ordering::Relaxed) {
                let hp = hotplug_dirty.swap(false, Ordering::AcqRel);
                let manual = inv_refresh_req.swap(false, Ordering::AcqRel);
                if hp || manual {
                    let inv = enumerate_system_inventory();
                    *inventory_out.write() = inv;
                    if hp {
                        hotplug_ack_for_core.store(true, Ordering::Release);
                    }
                }

                let rules_snap = app_rules.read().clone();
                let isolated_mode = per_app_capture_mode.load(Ordering::Relaxed);
                let pid_names = snapshot_process_names();
                let discovered = poll_and_apply_audio_sessions(
                    &enumerator,
                    my_pid,
                    &pid_names,
                    &rules_snap,
                    isolated_mode,
                );
                *sessions_out.write() = discovered;

                for _ in 0..7 {
                    if stop.load(Ordering::Relaxed)
                        || hotplug_dirty.load(Ordering::Relaxed)
                        || inv_refresh_req.load(Ordering::Relaxed)
                    {
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }

            if registered {
                let _ = enumerator.UnregisterEndpointNotificationCallback(&notif);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (
            stop,
            hotplug_dirty,
            inv_refresh_req,
            hotplug_ack_for_core,
            inventory_out,
            app_rules,
            sessions_out,
            per_app_capture_mode,
        );
    }
}

#[cfg(windows)]
unsafe fn poll_and_apply_audio_sessions(
    enumerator: &IMMDeviceEnumerator,
    my_pid: u32,
    pid_names: &HashMap<u32, String>,
    rules: &[AppAudioRule],
    isolated_mode: bool,
) -> Vec<ActiveAppSession> {
    let mut grouped: BTreeMap<String, ActiveAppSession> = BTreeMap::new();

    let Ok(col) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
        return Vec::new();
    };
    let Ok(dev_count) = col.GetCount() else {
        return Vec::new();
    };

    for di in 0..dev_count {
        let Ok(dev) = col.Item(di) else { continue };
        let Ok(id_pw) = dev.GetId() else { continue };
        let dev_id = id_pw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id_pw.0 as *const _));

        let dev_name = dev
            .OpenPropertyStore(STGM_READ)
            .ok()
            .and_then(|st| st.GetValue(&PKEY_Device_FriendlyName).ok())
            .map(|p| p.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Audio Device".to_string());

        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
            continue;
        };
        let Ok(sess_enum) = mgr.GetSessionEnumerator() else {
            continue;
        };
        let Ok(scount) = sess_enum.GetCount() else {
            continue;
        };

        for si in 0..scount {
            let Ok(ctrl) = sess_enum.GetSession(si) else {
                continue;
            };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let state = ctrl2.GetState().unwrap_or(AudioSessionStateExpired);
            if state == AudioSessionStateExpired {
                continue;
            }
            let pid = ctrl2.GetProcessId().unwrap_or(0);
            if pid == 0 || pid == my_pid {
                continue;
            }

            let exe_name = pid_names
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| format!("PID {pid}"));
            let exe_key = exe_name.to_lowercase();
            let display_name = clean_app_display_name(&exe_name);

            let peak = ctrl
                .cast::<IAudioMeterInformation>()
                .ok()
                .and_then(|m| m.GetPeakValue().ok())
                .unwrap_or(0.0);

            if let Some(rule) = rules.iter().find(|r| r.exe_key == exe_key) {
                if isolated_mode {
                    if let Ok(sv) = ctrl.cast::<ISimpleAudioVolume>() {
                        let _ = sv.SetMasterVolume(1.0, std::ptr::null());
                        let _ = sv.SetMute(false, std::ptr::null());
                    }
                    if let Ok(cv) = ctrl.cast::<IChannelAudioVolume>() {
                        if let Ok(ch_cnt) = cv.GetChannelCount() {
                            for c in 0..ch_cnt {
                                let _ = cv.SetChannelVolume(c, 1.0, std::ptr::null());
                            }
                        }
                    }
                } else {
                    if let Ok(sv) = ctrl.cast::<ISimpleAudioVolume>() {
                        let _ = sv.SetMasterVolume(rule.volume.clamp(0.0, 1.0), std::ptr::null());
                        let _ = sv.SetMute(rule.mute, std::ptr::null());
                    }
                    if let Ok(cv) = ctrl.cast::<IChannelAudioVolume>() {
                        if let Ok(ch_cnt) = cv.GetChannelCount() {
                            let pan = rule.pan.clamp(-1.0, 1.0);
                            let l = (1.0 - pan.max(0.0)).clamp(0.0, 1.0);
                            let r = (1.0 + pan.min(0.0)).clamp(0.0, 1.0);
                            let c = (1.0 - 0.5 * pan.abs()).clamp(0.0, 1.0);
                            for ch in 0..ch_cnt {
                                let g = match (ch_cnt, ch) {
                                    (2, 0) => l,
                                    (2, 1) => r,
                                    (6 | 8, 0) | (6 | 8, 4) | (8, 6) => l,
                                    (6 | 8, 1) | (6 | 8, 5) | (8, 7) => r,
                                    (6 | 8, 2) => c,
                                    _ => 1.0,
                                };
                                let _ = cv.SetChannelVolume(ch, g, std::ptr::null());
                            }
                        }
                    }
                }
            }

            let entry = grouped.entry(exe_key.clone()).or_insert_with(|| ActiveAppSession {
                exe_key: exe_key.clone(),
                display_name,
                pids: Vec::new(),
                endpoint_id: dev_id.clone(),
                endpoint_name: dev_name.clone(),
                peak: 0.0,
                is_active: false,
                isolated_routing_active: isolated_mode,
            });
            if !entry.pids.contains(&pid) {
                entry.pids.push(pid);
            }
            if peak > entry.peak {
                entry.peak = peak;
            }
            if state == AudioSessionStateActive {
                entry.is_active = true;
                entry.endpoint_id = dev_id.clone();
                entry.endpoint_name = dev_name.clone();
            }
        }
    }

    let mut list: Vec<ActiveAppSession> = grouped.into_values().collect();
    list.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
    list
}

fn clean_app_display_name(exe: &str) -> String {
    let trimmed = exe
        .strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".EXE"))
        .unwrap_or(exe);
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => exe.to_string(),
    }
}

#[cfg(windows)]
fn snapshot_process_names() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    map.insert(entry.th32ProcessID, name);
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
    }
    map
}

#[cfg(windows)]
struct ComGuard;

#[cfg(windows)]
impl ComGuard {
    fn init() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Self
    }
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub fn enumerate_system_inventory() -> DeviceInventory {
    #[cfg(windows)]
    {
        let _com = ComGuard::init();
        let capture_devices = enumerate_endpoints(eCapture);
        let render_devices = enumerate_endpoints(eRender);
        let virtual_endpoints = enumerate_virtual_render_endpoints();
        let running_apps = enumerate_running_apps();
        let mixxyvox_driver_installed = mixxyvox_driver_available();
        let virtual_mics = enumerate_virtual_mics();
        DeviceInventory {
            capture_devices,
            render_devices,
            virtual_endpoints,
            running_apps,
            mixxyvox_driver_installed,
            virtual_mics,
        }
    }
    #[cfg(not(windows))]
    {
        DeviceInventory::default()
    }
}

#[cfg(windows)]
fn enumerate_endpoints(flow: EDataFlow) -> Vec<AudioDeviceInfo> {
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };

        let default_id = enumerator
            .GetDefaultAudioEndpoint(flow, eConsole)
            .ok()
            .and_then(|d| {
                d.GetId().ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            })
            .unwrap_or_default();

        let Ok(collection) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return out;
        };
        let Ok(count) = collection.GetCount() else {
            return out;
        };

        for i in 0..count {
            let Ok(device) = collection.Item(i) else {
                continue;
            };
            if let Some(info) = inspect_device(&device, &default_id, flow == eRender) {
                out.push(info);
            }
        }
    }
    out.sort_by(|a, b| {
        b.is_virtual
            .cmp(&a.is_virtual)
            .then_with(|| b.is_spdif_optical.cmp(&a.is_spdif_optical))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

#[cfg(windows)]
fn enumerate_virtual_render_endpoints() -> Vec<VirtualEndpointInfo> {
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| {
                d.GetId().ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            })
            .unwrap_or_default();

        let mask = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0);
        let Ok(col) = enumerator.EnumAudioEndpoints(eRender, mask) else {
            return out;
        };
        let Ok(count) = col.GetCount() else {
            return out;
        };

        for i in 0..count {
            let Ok(dev) = col.Item(i) else { continue };
            let Ok(pw) = dev.GetId() else { continue };
            let id = pw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pw.0 as *const _));

            let store = dev.OpenPropertyStore(STGM_READ).ok();
            let friendly = store
                .as_ref()
                .and_then(|st| st.GetValue(&PKEY_Device_FriendlyName).ok())
                .map(|p| p.to_string())
                .unwrap_or_default();
            let desc = store
                .as_ref()
                .and_then(|st| st.GetValue(&PKEY_Device_DeviceDesc).ok())
                .map(|p| p.to_string())
                .unwrap_or_default();
            let iface = store
                .as_ref()
                .and_then(|st| st.GetValue(&PKEY_DEVICE_INTERFACE_FRIENDLY_NAME).ok())
                .map(|p| p.to_string())
                .unwrap_or_default();

            let combined = format!("{friendly} {desc} {iface}").to_lowercase();
            let is_vb = combined.contains("voicemeeter")
                || combined.contains("vb-audio")
                || combined.contains("mixxyvox")
                || combined.contains("virtual audio cable");
            if !is_vb {
                continue;
            }

            let state = dev.GetState().unwrap_or(DEVICE_STATE_DISABLED);
            let enabled = state == DEVICE_STATE_ACTIVE;
            let mut native_channels = 2u16;
            let mut native_sample_rate = SAMPLE_RATE;
            let mut supports_51 = iface.to_lowercase().contains("voicemeeter vaio");

            if enabled {
                if let Ok(client) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                    if let Ok(mix) = client.GetMixFormat() {
                        native_channels = (*mix).nChannels;
                        native_sample_rate = (*mix).nSamplesPerSec;
                        CoTaskMemFree(Some(mix as *const _));
                    }
                    let mut wf51_i16 = make_51_float_waveformat();
                    wf51_i16.Format.wBitsPerSample = 16;
                    wf51_i16.Format.nBlockAlign = 12;
                    wf51_i16.Format.nAvgBytesPerSec = SAMPLE_RATE * 12;
                    wf51_i16.Samples.wValidBitsPerSample = 16;
                    wf51_i16.SubFormat = KSDATAFORMAT_SUBTYPE_PCM_GUID;
                    if client
                        .IsFormatSupported(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            (&wf51_i16 as *const WAVEFORMATEXTENSIBLE) as *const WAVEFORMATEX,
                            None,
                        )
                        .is_ok()
                    {
                        supports_51 = true;
                    }
                }
            }

            let desc_name = if !desc.is_empty() {
                desc
            } else {
                friendly
                    .split(" (")
                    .next()
                    .unwrap_or("Virtual 5.1")
                    .to_string()
            };

            out.push(VirtualEndpointInfo {
                is_default: id == default_id,
                id,
                desc_name,
                friendly_name: if friendly.is_empty() {
                    format!("Virtual Audio ({iface})")
                } else {
                    friendly
                },
                driver_name: iface,
                enabled,
                supports_51,
                native_channels,
                native_sample_rate,
            });
        }
    }
    out.sort_by(|a, b| {
        b.supports_51
            .cmp(&a.supports_51)
            .then_with(|| b.enabled.cmp(&a.enabled))
            .then_with(|| b.is_default.cmp(&a.is_default))
            .then_with(|| a.desc_name.to_lowercase().cmp(&b.desc_name.to_lowercase()))
    });
    out
}

#[cfg(windows)]
unsafe fn inspect_device(
    device: &IMMDevice,
    default_id: &str,
    is_render: bool,
) -> Option<AudioDeviceInfo> {
    let pwstr = device.GetId().ok()?;
    let id = pwstr.to_string().unwrap_or_default();
    CoTaskMemFree(Some(pwstr.0 as *const _));

    let store = device.OpenPropertyStore(STGM_READ).ok();
    let name = store
        .as_ref()
        .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName).ok())
        .map(|prop| prop.to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Audio Device".to_string());
    let iface = store
        .as_ref()
        .and_then(|s| s.GetValue(&PKEY_DEVICE_INTERFACE_FRIENDLY_NAME).ok())
        .map(|prop| prop.to_string())
        .unwrap_or_default();

    let mut native_channels = 2u16;
    let mut native_sample_rate = SAMPLE_RATE;
    let mut supports_ac3_exclusive = false;
    if let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) {
        if let Ok(mix_ptr) = client.GetMixFormat() {
            native_channels = (*mix_ptr).nChannels;
            native_sample_rate = (*mix_ptr).nSamplesPerSec;
            CoTaskMemFree(Some(mix_ptr as *const _));
        }
        if is_render {
            let ac3_fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_DOLBY_AC3_SPDIF,
                nChannels: 2,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            supports_ac3_exclusive = client
                .IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &ac3_fmt, None)
                .is_ok();
        }
    }

    let is_virtual = is_virtual_audio_bridge(&name, &iface);
    let lower = name.to_lowercase();
    let is_spdif_optical = supports_ac3_exclusive
        || lower.contains("optical")
        || lower.contains("toslink")
        || lower.contains("spdif")
        || lower.contains("s/pdif")
        || lower.contains("digital output")
        || lower.contains("digital audio");

    Some(AudioDeviceInfo {
        is_default: id == default_id,
        id,
        name,
        is_virtual,
        is_spdif_optical,
        native_channels,
        native_sample_rate,
    })
}

#[cfg(windows)]
fn enumerate_running_apps() -> Vec<RunningAppInfo> {
    let mut by_name: BTreeMap<String, u32> = BTreeMap::new();
    let my_pid = std::process::id();

    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let pid = entry.th32ProcessID;
                    if pid != 0 && pid != my_pid {
                        let len = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                        let low = exe.to_lowercase();
                        let skip = low.starts_with("svchost")
                            || low.starts_with("conhost")
                            || low.starts_with("csrss")
                            || low.starts_with("wininit")
                            || low.starts_with("services")
                            || low.starts_with("lsass")
                            || low.starts_with("smss")
                            || low.starts_with("registry")
                            || low.starts_with("system")
                            || low.starts_with("fontdrvhost")
                            || low.starts_with("dwm")
                            || low.starts_with("runtimebroker");
                        if !skip && !exe.is_empty() {
                            by_name.entry(exe).or_insert(pid);
                        }
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
    }

    by_name
        .into_iter()
        .map(|(name, pid)| RunningAppInfo { pid, name })
        .collect()
}

#[cfg(windows)]
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ProcessLoopbackHandler {
    event: HANDLE,
}

#[cfg(windows)]
impl IActivateAudioInterfaceCompletionHandler_Impl for ProcessLoopbackHandler_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        unsafe {
            let _ = SetEvent(self.event);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn windows_capture_loop(
    source: InputSource,
    mut prod: ringbuf::HeapProd<Frame51>,
    stop: Arc<AtomicBool>,
    info: Arc<RwLock<StripRuntimeInfo>>,
    channels_seen: Arc<RwLock<u16>>,
) -> Result<(), String> {
    let _com = ComGuard::init();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

        let (client, wf, is_float, bits_per_sample, is_submix_bridge) = match &source {
            InputSource::LoopbackDevice { id, .. } => {
                // Always use direct WASAPI endpoint loopback on the target device so
                // AudioCategory_Communications streams (like Microsoft Teams WebRTC)
                // are captured reliably alongside normal 2.0/5.1 audio.
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                        .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;
                let wide_id = HSTRING::from(id.as_str());
                let device = enumerator
                    .GetDevice(&wide_id)
                    .map_err(|e| format!("Device not found: {e}"))?;
                let client: IAudioClient = device
                    .Activate(CLSCTX_ALL, None)
                    .map_err(|e| format!("IAudioClient activate failed: {e}"))?;

                let mix_ptr = client
                    .GetMixFormat()
                    .map_err(|e| format!("GetMixFormat failed: {e}"))?;
                let wf = *mix_ptr;
                let (is_float, bps) = inspect_wave_format(mix_ptr);

                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_LOOPBACK,
                        400_000,
                        0,
                        mix_ptr,
                        None,
                    )
                    .map_err(|e| {
                        CoTaskMemFree(Some(mix_ptr as *const _));
                        format!("WASAPI loopback init failed: {e}")
                    })?;
                CoTaskMemFree(Some(mix_ptr as *const _));
                (client, wf, is_float, bps, false)
            }
            InputSource::CaptureDevice { id, .. } => {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                        .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;
                let wide_id = HSTRING::from(id.as_str());
                let device = enumerator
                    .GetDevice(&wide_id)
                    .map_err(|e| format!("Device not found: {e}"))?;
                let client: IAudioClient = device
                    .Activate(CLSCTX_ALL, None)
                    .map_err(|e| format!("IAudioClient activate failed: {e}"))?;

                let mix_ptr = client
                    .GetMixFormat()
                    .map_err(|e| format!("GetMixFormat failed: {e}"))?;
                let wf = *mix_ptr;
                let (is_float, bps) = inspect_wave_format(mix_ptr);

                client
                    .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 400_000, 0, mix_ptr, None)
                    .map_err(|e| {
                        CoTaskMemFree(Some(mix_ptr as *const _));
                        format!("WASAPI capture init failed: {e}")
                    })?;
                CoTaskMemFree(Some(mix_ptr as *const _));
                (client, wf, is_float, bps, false)
            }
            InputSource::AppLoopback { pid, .. } => {
                let client = activate_process_loopback_client(*pid, false)?;
                let wf51 = make_51_float_waveformat();
                if client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_LOOPBACK,
                        400_000,
                        0,
                        (&wf51 as *const WAVEFORMATEXTENSIBLE) as *const WAVEFORMATEX,
                        None,
                    )
                    .is_ok()
                {
                    (client, wf51.Format, true, 32, false)
                } else {
                    let wf2 = make_stereo_float_waveformat();
                    client
                        .Initialize(
                            AUDCLNT_SHAREMODE_SHARED,
                            AUDCLNT_STREAMFLAGS_LOOPBACK,
                            400_000,
                            0,
                            &wf2,
                            None,
                        )
                        .map_err(|e| format!("App loopback init failed (PID {pid}): {e}"))?;
                    (client, wf2, true, 32, false)
                }
            }
            _ => return Ok(()),
        };

        let src_ch = wf.nChannels.max(1) as usize;
        let src_rate = wf.nSamplesPerSec.max(8_000);
        *channels_seen.write() = wf.nChannels;
        let ch_desc = match wf.nChannels {
            1 => "Mono",
            2 => "2.0",
            6 => "5.1",
            8 => "7.1",
            n => return Err(format!("Unsupported channel count {n}")),
        };
        {
            let mut si = info.write();
            si.format_tag = if is_submix_bridge {
                format!("{}kHz 5.1 Live", src_rate / 1000)
            } else {
                format!("{}kHz {}", src_rate / 1000, ch_desc)
            };
            si.device_dropped = false;
            si.reconnecting = false;
            si.error = None;
        }

        let capture: IAudioCaptureClient = client
            .GetService()
            .map_err(|e| format!("GetService(IAudioCaptureClient) failed: {e}"))?;
        client
            .Start()
            .map_err(|e| format!("WASAPI capture Start failed: {e}"))?;

        let ratio = src_rate as f64 / SAMPLE_RATE as f64;
        let mut frac_pos: f64 = 0.0;
        let mut prev_frame = SILENT_51;
        let mut temp_in: Vec<Frame51> = Vec::with_capacity(2048);

        while !stop.load(Ordering::Relaxed) {
            let mut packet_frames = match capture.GetNextPacketSize() {
                Ok(n) => n,
                Err(e) => {
                    let _ = client.Stop();
                    return Err(format!("Input device dropped ({e})"));
                }
            };
            if packet_frames == 0 {
                thread::sleep(Duration::from_millis(2));
                continue;
            }

            while packet_frames > 0 && !stop.load(Ordering::Relaxed) {
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;

                if let Err(e) =
                    capture.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                {
                    let _ = client.Stop();
                    return Err(format!("Input stream invalidated ({e})"));
                }

                let n = num_frames as usize;
                temp_in.clear();
                let is_silent =
                    (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null();

                if is_silent {
                    temp_in.resize(n, SILENT_51);
                } else {
                    let bytes_per_sample = (bits_per_sample as usize / 8).max(2);
                    let stride = src_ch * bytes_per_sample;
                    let raw = std::slice::from_raw_parts(data_ptr, n * stride);
                    for f_idx in 0..n {
                        let base = f_idx * stride;
                        let mut ch_vals = [0.0f32; 8];
                        for c in 0..src_ch.min(8) {
                            let off = base + c * bytes_per_sample;
                            ch_vals[c] =
                                decode_sample(&raw[off..off + bytes_per_sample], is_float);
                        }
                        temp_in.push(map_input_channels_to_51(&ch_vals, src_ch));
                    }
                }

                let _ = capture.ReleaseBuffer(num_frames);

                if src_rate == SAMPLE_RATE {
                    let _ = prod.push_slice(&temp_in);
                } else {
                    for &cur in &temp_in {
                        while frac_pos < 1.0 {
                            let t = frac_pos as f32;
                            let mut interp = SILENT_51;
                            for c in 0..CHANNELS_51 {
                                interp[c] = prev_frame[c] * (1.0 - t) + cur[c] * t;
                            }
                            let _ = prod.try_push(interp);
                            frac_pos += ratio;
                        }
                        frac_pos -= 1.0;
                        prev_frame = cur;
                    }
                }

                packet_frames = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(e) => {
                        let _ = client.Stop();
                        return Err(format!("Input device dropped ({e})"));
                    }
                };
            }
        }

        let _ = client.Stop();
    }
    Ok(())
}

#[cfg(windows)]
unsafe fn activate_process_loopback_client(
    pid: u32,
    exclude_target: bool,
) -> Result<IAudioClient, String> {
    let event = CreateEventW(None, false, false, None)
        .map_err(|e| format!("CreateEventW failed: {e}"))?;

    let mode = if exclude_target {
        PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
    } else {
        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
    };

    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: mode,
            },
        },
    };

    #[repr(C)]
    struct RawBlobPropVariant {
        vt: u16,
        reserved1: u16,
        reserved2: u16,
        reserved3: u16,
        cb_size: u32,
        _pad: u32,
        p_blob_data: *mut u8,
    }
    let raw_blob = RawBlobPropVariant {
        vt: VT_BLOB.0,
        reserved1: 0,
        reserved2: 0,
        reserved3: 0,
        cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        _pad: 0,
        p_blob_data: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS) as *mut u8,
    };
    let prop: std::mem::ManuallyDrop<PROPVARIANT> =
        std::mem::ManuallyDrop::new(std::mem::transmute_copy(&raw_blob));

    let handler: IActivateAudioInterfaceCompletionHandler =
        ProcessLoopbackHandler { event }.into();

    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&*prop),
        &handler,
    )
    .map_err(|e| {
        let _ = CloseHandle(event);
        format!("ActivateAudioInterfaceAsync(ProcessLoopback) failed: {e}")
    })?;

    let wait_res = WaitForSingleObject(event, 3000);
    let _ = CloseHandle(event);
    if wait_res != WAIT_OBJECT_0 {
        return Err("Timed out waiting for Process Loopback activation".to_string());
    }

    let mut hr = windows::core::HRESULT(0);
    let mut iface = None;
    op.GetActivateResult(&mut hr, &mut iface)
        .map_err(|e| format!("GetActivateResult failed: {e}"))?;
    hr.ok()
        .map_err(|e| format!("Process loopback activation HR failed: {e}"))?;
    let unk = iface.ok_or_else(|| "Process loopback returned null interface".to_string())?;
    unk.cast::<IAudioClient>()
        .map_err(|e| format!("Cast to IAudioClient failed: {e}"))
}

#[cfg(windows)]
unsafe fn inspect_wave_format(ptr: *const WAVEFORMATEX) -> (bool, u16) {
    let wf = *ptr;
    if wf.wFormatTag as u32 == WAVE_FORMAT_IEEE_FLOAT {
        return (true, wf.wBitsPerSample);
    }
    if wf.wFormatTag as u32 == WAVE_FORMAT_EXTENSIBLE {
        let ext = *(ptr as *const WAVEFORMATEXTENSIBLE);
        let sub = ext.SubFormat;
        let is_float = sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
        return (is_float, wf.wBitsPerSample);
    }
    (false, wf.wBitsPerSample)
}

#[inline]
fn decode_sample(bytes: &[u8], is_float: bool) -> f32 {
    match (is_float, bytes.len()) {
        (true, 4) => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        (false, 2) => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32768.0,
        (false, 3) => {
            let v =
                ((bytes[2] as i32) << 24) | ((bytes[1] as i32) << 16) | ((bytes[0] as i32) << 8);
            (v >> 8) as f32 / 8_388_608.0
        }
        (false, 4) => {
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0
        }
        _ => 0.0,
    }
}

#[inline]
fn map_input_channels_to_51(ch: &[f32; 8], count: usize) -> Frame51 {
    match count {
        1 => [ch[0], ch[0], 0.0, 0.0, 0.0, 0.0],
        2 => [ch[0], ch[1], 0.0, 0.0, 0.0, 0.0],
        3 => [ch[0], ch[1], ch[2], 0.0, 0.0, 0.0],
        4 => [ch[0], ch[1], 0.0, 0.0, ch[2], ch[3]],
        6 => [ch[0], ch[1], ch[2], ch[3], ch[4], ch[5]],
        8 => [
            ch[0],
            ch[1],
            ch[2],
            ch[3],
            (ch[4] * 0.707 + ch[6] * 0.707).clamp(-1.0, 1.0),
            (ch[5] * 0.707 + ch[7] * 0.707).clamp(-1.0, 1.0),
        ],
        _ => [ch[0], ch[1], 0.0, 0.0, 0.0, 0.0],
    }
}

#[cfg(windows)]
fn make_stereo_float_waveformat() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: 2,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 2 * 4,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

#[cfg(windows)]
fn make_51_float_waveformat() -> WAVEFORMATEXTENSIBLE {
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: 6,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 6 * 4,
            nBlockAlign: 24,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: 0x3F,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

// ================================================================================================
// OUTPUT BACKEND 1: WASAPI SHARED (EVENT-DRIVEN + ADAPTIVE DRIFT RESAMPLER)
// ================================================================================================
#[cfg(windows)]
fn windows_render_pcm_shared_loop(
    device_id_str: &str,
    want_51: bool,
    mut cons: ringbuf::HeapCons<Frame51>,
    stop: Arc<AtomicBool>,
    target_fill_atomic: Arc<AtomicUsize>,
    info: Arc<RwLock<BusRuntimeInfo>>,
) -> Result<(), String> {
    let _com = ComGuard::init();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;
        let wide_id = HSTRING::from(device_id_str);
        let device = enumerator
            .GetDevice(&wide_id)
            .map_err(|e| format!("Output device not found: {e}"))?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Output IAudioClient activate failed: {e}"))?;

        let mut default_period: i64 = 0;
        let _ = client.GetDevicePeriod(Some(&mut default_period), None);
        let buf_hns = default_period.max(200_000) * 2; // ~40ms shared engine ring

        let ev_flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let poll_flags =
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

        let mut use_event = true;
        let actual_51 = if want_51 {
            let wf51 = make_51_float_waveformat();
            let ptr = (&wf51 as *const WAVEFORMATEXTENSIBLE) as *const WAVEFORMATEX;
            if client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, ev_flags, buf_hns, 0, ptr, None)
                .is_ok()
            {
                true
            } else {
                let wf2 = make_stereo_float_waveformat();
                if client
                    .Initialize(AUDCLNT_SHAREMODE_SHARED, ev_flags, buf_hns, 0, &wf2, None)
                    .is_ok()
                {
                    false
                } else {
                    use_event = false;
                    client
                        .Initialize(AUDCLNT_SHAREMODE_SHARED, poll_flags, 400_000, 0, &wf2, None)
                        .map_err(|e| format!("WASAPI shared init failed: {e}"))?;
                    false
                }
            }
        } else {
            let wf2 = make_stereo_float_waveformat();
            if client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, ev_flags, buf_hns, 0, &wf2, None)
                .is_ok()
            {
                false
            } else {
                use_event = false;
                client
                    .Initialize(AUDCLNT_SHAREMODE_SHARED, poll_flags, 400_000, 0, &wf2, None)
                    .map_err(|e| format!("WASAPI shared init failed: {e}"))?;
                false
            }
        };

        let event = if use_event {
            let ev = CreateEventW(None, false, false, None)
                .map_err(|e| format!("CreateEventW failed: {e}"))?;
            if let Err(e) = client.SetEventHandle(ev) {
                let _ = CloseHandle(ev);
                return Err(format!("SetEventHandle failed: {e}"));
            }
            Some(ev)
        } else {
            None
        };

        let buffer_frames = client
            .GetBufferSize()
            .map_err(|e| format!("GetBufferSize failed: {e}"))? as usize;
        let render: IAudioRenderClient = client
            .GetService()
            .map_err(|e| format!("GetService(IAudioRenderClient) failed: {e}"))?;

        let ch_out = if actual_51 { 6usize } else { 2usize };

        // Prime initial WASAPI render buffer with silence so playback starts cleanly with zero glitch
        if let Ok(ptr) = render.GetBuffer(buffer_frames as u32) {
            std::ptr::write_bytes(ptr, 0, buffer_frames * ch_out * 4);
            let _ = render.ReleaseBuffer(buffer_frames as u32, 0);
        }

        client
            .Start()
            .map_err(|e| format!("WASAPI render Start failed: {e}"))?;

        {
            let mut bi = info.write();
            bi.negotiated_mode = if actual_51 {
                "WASAPI 5.1 | Shared 48k".to_string()
            } else {
                "WASAPI 2.0 | Shared 48k".to_string()
            };
            bi.device_dropped = false;
            bi.reconnecting = false;
            bi.error = None;
        }

        let mut reader = AdaptiveRingReader::new(target_fill_atomic.load(Ordering::Relaxed));
        let mut pull_buf = vec![SILENT_51; buffer_frames.max(2048)];
        let mut stall_ticks = 0u32;

        while !stop.load(Ordering::Relaxed) {
            if let Some(ev) = event {
                let wr = WaitForSingleObject(ev, 80);
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if wr == WAIT_TIMEOUT {
                    stall_ticks += 1;
                    let dead = device
                        .GetState()
                        .map(|s| s != DEVICE_STATE_ACTIVE)
                        .unwrap_or(true);
                    if dead || stall_ticks >= 15 {
                        let _ = client.Stop();
                        let _ = CloseHandle(ev);
                        return Err("WASAPI output device disconnected or stalled".to_string());
                    }
                    continue;
                }
                stall_ticks = 0;
            } else {
                thread::sleep(Duration::from_millis(4));
            }

            reader.set_target_fill(target_fill_atomic.load(Ordering::Relaxed));

            let padding = match client.GetCurrentPadding() {
                Ok(p) => p as usize,
                Err(e) => {
                    let _ = client.Stop();
                    if let Some(ev) = event {
                        let _ = CloseHandle(ev);
                    }
                    return Err(format!("Output device disconnected ({e})"));
                }
            };
            let avail = buffer_frames.saturating_sub(padding);
            if avail == 0 {
                continue;
            }

            let to_write = avail.min(pull_buf.len());
            let occ = cons.occupied_len();
            reader.pull(occ, &mut pull_buf[..to_write], || cons.try_pop());

            match render.GetBuffer(to_write as u32) {
                Ok(dst_ptr) => {
                    let out_f32 =
                        std::slice::from_raw_parts_mut(dst_ptr as *mut f32, to_write * ch_out);
                    if actual_51 {
                        for (i, f) in pull_buf[..to_write].iter().enumerate() {
                            let base = i * 6;
                            out_f32[base..base + 6].copy_from_slice(f);
                        }
                    } else {
                        for (i, f) in pull_buf[..to_write].iter().enumerate() {
                            let (l, r) = downmix_51_to_stereo(f);
                            out_f32[i * 2] = l;
                            out_f32[i * 2 + 1] = r;
                        }
                    }
                    if let Err(e) = render.ReleaseBuffer(to_write as u32, 0) {
                        let _ = client.Stop();
                        if let Some(ev) = event {
                            let _ = CloseHandle(ev);
                        }
                        return Err(format!("Output device disconnected ({e})"));
                    }
                }
                Err(e) => {
                    let _ = client.Stop();
                    if let Some(ev) = event {
                        let _ = CloseHandle(ev);
                    }
                    return Err(format!("Output device disconnected ({e})"));
                }
            }
        }

        let _ = client.Stop();
        if let Some(ev) = event {
            let _ = CloseHandle(ev);
        }
    }
    Ok(())
}

// ================================================================================================
// OUTPUT BACKEND 2: WDM / WASAPI EXCLUSIVE PCM (2.0 OR 5.1, LOW-LATENCY DIRECT HARDWARE)
// ================================================================================================
#[cfg(windows)]
#[derive(Clone, Copy)]
enum ExclPcmEncoding {
    F32,
    I32,
    I16,
}

#[cfg(windows)]
fn windows_render_wdm_exclusive_loop(
    device_id_str: &str,
    want_51: bool,
    mut cons: ringbuf::HeapCons<Frame51>,
    stop: Arc<AtomicBool>,
    target_fill_atomic: Arc<AtomicUsize>,
    info: Arc<RwLock<BusRuntimeInfo>>,
) -> Result<(), String> {
    let _com = ComGuard::init();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;
        let wide_id = HSTRING::from(device_id_str);
        let device = enumerator
            .GetDevice(&wide_id)
            .map_err(|e| format!("Output device not found: {e}"))?;

        let ch_count: u16 = if want_51 { 6 } else { 2 };
        let ch_mask: u32 = if want_51 { 0x3F } else { 0x3 };

        // Negotiate cleanest Exclusive PCM format: 32f -> 24-in-32 -> 16-bit at 48 kHz
        let try_configs: [(ExclPcmEncoding, u16, u16, GUID, &str); 4] = [
            (ExclPcmEncoding::F32, 32, 32, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, "32f"),
            (ExclPcmEncoding::I32, 32, 24, KSDATAFORMAT_SUBTYPE_PCM_GUID, "24b"),
            (ExclPcmEncoding::I32, 32, 32, KSDATAFORMAT_SUBTYPE_PCM_GUID, "32b"),
            (ExclPcmEncoding::I16, 16, 16, KSDATAFORMAT_SUBTYPE_PCM_GUID, "16b"),
        ];

        let mut opened: Option<(IAudioClient, ExclPcmEncoding, usize, &str)> = None;
        for (enc, bits, valid_bits, subfmt, tag) in try_configs {
            let block_align = ch_count * (bits / 8);
            let wf_ext = WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                    nChannels: ch_count,
                    nSamplesPerSec: SAMPLE_RATE,
                    nAvgBytesPerSec: SAMPLE_RATE * block_align as u32,
                    nBlockAlign: block_align,
                    wBitsPerSample: bits,
                    cbSize: 22,
                },
                Samples: WAVEFORMATEXTENSIBLE_0 {
                    wValidBitsPerSample: valid_bits,
                },
                dwChannelMask: ch_mask,
                SubFormat: subfmt,
            };
            if let Ok(c) = try_init_exclusive_with_alignment(
                &device,
                (&wf_ext as *const WAVEFORMATEXTENSIBLE) as *const WAVEFORMATEX,
            ) {
                opened = Some((c, enc, block_align as usize, tag));
                break;
            }
            // Also try plain WAVEFORMATEX for 2ch 16-bit PCM on older USB/HDA drivers
            if !want_51 && matches!(enc, ExclPcmEncoding::I16) {
                let wf_plain = WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_PCM_TAG,
                    nChannels: 2,
                    nSamplesPerSec: SAMPLE_RATE,
                    nAvgBytesPerSec: SAMPLE_RATE * 4,
                    nBlockAlign: 4,
                    wBitsPerSample: 16,
                    cbSize: 0,
                };
                if let Ok(c) = try_init_exclusive_with_alignment(&device, &wf_plain) {
                    opened = Some((c, enc, 4, "16b"));
                    break;
                }
            }
        }

        let (client, enc, frame_bytes, bit_tag) = opened.ok_or_else(|| {
            format!(
                "WDM Exclusive {}ch 48kHz rejected by device (try WASAPI Shared or MME 2.0)",
                ch_count
            )
        })?;

        let event = CreateEventW(None, false, false, None)
            .map_err(|e| format!("CreateEventW failed: {e}"))?;
        client.SetEventHandle(event).map_err(|e| {
            let _ = CloseHandle(event);
            format!("SetEventHandle failed: {e}")
        })?;

        let buffer_frames = client.GetBufferSize().map_err(|e| {
            let _ = CloseHandle(event);
            format!("GetBufferSize failed: {e}")
        })? as usize;

        let render: IAudioRenderClient = client.GetService().map_err(|e| {
            let _ = CloseHandle(event);
            format!("GetService(IAudioRenderClient) failed: {e}")
        })?;

        if let Ok(ptr) = render.GetBuffer(buffer_frames as u32) {
            std::ptr::write_bytes(ptr, 0, buffer_frames * frame_bytes);
            let _ = render.ReleaseBuffer(buffer_frames as u32, 0);
        }

        client.Start().map_err(|e| {
            let _ = CloseHandle(event);
            format!("WDM Exclusive Start failed: {e}")
        })?;

        {
            let mut bi = info.write();
            bi.negotiated_mode = format!(
                "WDM Excl {} {} 48k",
                if want_51 { "5.1" } else { "2.0" },
                bit_tag
            );
            bi.device_dropped = false;
            bi.reconnecting = false;
            bi.error = None;
        }

        let mut reader = AdaptiveRingReader::new(target_fill_atomic.load(Ordering::Relaxed));
        let mut pull_buf = vec![SILENT_51; buffer_frames.max(256)];
        let mut timeouts = 0u32;

        while !stop.load(Ordering::Relaxed) {
            let wr = WaitForSingleObject(event, 80);
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if wr == WAIT_TIMEOUT {
                timeouts += 1;
                let dead = device
                    .GetState()
                    .map(|s| s != DEVICE_STATE_ACTIVE)
                    .unwrap_or(true);
                if dead || timeouts >= 12 {
                    let _ = client.Stop();
                    let _ = CloseHandle(event);
                    return Err("WDM Exclusive device dropped / stalled".to_string());
                }
                continue;
            }
            timeouts = 0;

            reader.set_target_fill(target_fill_atomic.load(Ordering::Relaxed));
            let occ = cons.occupied_len();
            reader.pull(occ, &mut pull_buf[..buffer_frames], || cons.try_pop());

            match render.GetBuffer(buffer_frames as u32) {
                Ok(dst_ptr) => {
                    write_exclusive_pcm_frames(
                        dst_ptr,
                        &pull_buf[..buffer_frames],
                        want_51,
                        enc,
                    );
                    if let Err(e) = render.ReleaseBuffer(buffer_frames as u32, 0) {
                        let _ = client.Stop();
                        let _ = CloseHandle(event);
                        return Err(format!("WDM Exclusive device dropped ({e})"));
                    }
                }
                Err(e) => {
                    let _ = client.Stop();
                    let _ = CloseHandle(event);
                    return Err(format!("WDM Exclusive device dropped ({e})"));
                }
            }
        }

        let _ = client.Stop();
        let _ = CloseHandle(event);
    }
    Ok(())
}

#[cfg(windows)]
unsafe fn write_exclusive_pcm_frames(
    dst_ptr: *mut u8,
    frames: &[Frame51],
    is_51: bool,
    enc: ExclPcmEncoding,
) {
    let ch = if is_51 { 6usize } else { 2usize };
    match enc {
        ExclPcmEncoding::F32 => {
            let out = std::slice::from_raw_parts_mut(dst_ptr as *mut f32, frames.len() * ch);
            if is_51 {
                for (i, f) in frames.iter().enumerate() {
                    out[i * 6..i * 6 + 6].copy_from_slice(f);
                }
            } else {
                for (i, f) in frames.iter().enumerate() {
                    let (l, r) = downmix_51_to_stereo(f);
                    out[i * 2] = l;
                    out[i * 2 + 1] = r;
                }
            }
        }
        ExclPcmEncoding::I32 => {
            let out = std::slice::from_raw_parts_mut(dst_ptr as *mut i32, frames.len() * ch);
            if is_51 {
                for (i, f) in frames.iter().enumerate() {
                    for c in 0..6 {
                        out[i * 6 + c] = (f[c].clamp(-1.0, 1.0) * 2_147_483_520.0) as i32;
                    }
                }
            } else {
                for (i, f) in frames.iter().enumerate() {
                    let (l, r) = downmix_51_to_stereo(f);
                    out[i * 2] = (l.clamp(-1.0, 1.0) * 2_147_483_520.0) as i32;
                    out[i * 2 + 1] = (r.clamp(-1.0, 1.0) * 2_147_483_520.0) as i32;
                }
            }
        }
        ExclPcmEncoding::I16 => {
            let out = std::slice::from_raw_parts_mut(dst_ptr as *mut i16, frames.len() * ch);
            if is_51 {
                for (i, f) in frames.iter().enumerate() {
                    for c in 0..6 {
                        out[i * 6 + c] = (f[c].clamp(-1.0, 1.0) * 32767.0) as i16;
                    }
                }
            } else {
                for (i, f) in frames.iter().enumerate() {
                    let (l, r) = downmix_51_to_stereo(f);
                    out[i * 2] = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
                    out[i * 2 + 1] = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
                }
            }
        }
    }
}

// ================================================================================================
// OUTPUT BACKEND 3: MME WAVEOUT (CLASSIC WINDOWS MULTIMEDIA, MAX COMPATIBILITY FOR USB/HEADSETS)
// ================================================================================================
#[cfg(windows)]
fn windows_render_mme_loop(
    friendly_name: &str,
    mut cons: ringbuf::HeapCons<Frame51>,
    stop: Arc<AtomicBool>,
    target_fill_atomic: Arc<AtomicUsize>,
    info: Arc<RwLock<BusRuntimeInfo>>,
) -> Result<(), String> {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

        // Match MME device index by friendly name prefix (MME caps szPname is max 31 UTF-16 chars)
        let dev_id = find_mme_device_id(friendly_name).unwrap_or(WAVE_MAPPER);

        let wf = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM_TAG,
            nChannels: 2,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };

        let event = CreateEventW(None, false, false, None)
            .map_err(|e| format!("MME CreateEventW failed: {e}"))?;

        let mut hwo = HWAVEOUT::default();
        let rc = waveOutOpen(
            Some(&mut hwo),
            dev_id,
            &wf,
            event.0 as usize,
            0,
            CALLBACK_EVENT,
        );
        if rc != MMSYSERR_NOERROR {
            let _ = CloseHandle(event);
            return Err(format!("MME waveOutOpen failed (err={rc})"));
        }

        // 4 x 20 ms (960 frames = 3840 bytes each, 80 ms total MME hardware ring)
        const NUM_BUFS: usize = 4;
        const CHUNK_FRAMES: usize = 960;
        let mut pcm_bufs: Vec<Vec<i16>> = (0..NUM_BUFS)
            .map(|_| vec![0i16; CHUNK_FRAMES * 2])
            .collect();
        let mut hdrs: Vec<Box<WAVEHDR>> = (0..NUM_BUFS)
            .map(|i| {
                Box::new(WAVEHDR {
                    lpData: windows::core::PSTR(pcm_bufs[i].as_mut_ptr() as *mut u8),
                    dwBufferLength: (CHUNK_FRAMES * 4) as u32,
                    dwBytesRecorded: 0,
                    dwUser: 0,
                    dwFlags: 0,
                    dwLoops: 0,
                    lpNext: std::ptr::null_mut(),
                    reserved: 0,
                })
            })
            .collect();

        for h in &mut hdrs {
            let pr = waveOutPrepareHeader(
                hwo,
                h.as_mut() as *mut WAVEHDR,
                std::mem::size_of::<WAVEHDR>() as u32,
            );
            if pr != MMSYSERR_NOERROR {
                let _ = waveOutClose(hwo);
                let _ = CloseHandle(event);
                return Err(format!("MME waveOutPrepareHeader failed (err={pr})"));
            }
            // Prime with silent chunks so all 4 buffers enter the hardware queue cleanly
            let wr = waveOutWrite(
                hwo,
                h.as_mut() as *mut WAVEHDR,
                std::mem::size_of::<WAVEHDR>() as u32,
            );
            if wr != MMSYSERR_NOERROR {
                let _ = waveOutReset(hwo);
                let _ = waveOutClose(hwo);
                let _ = CloseHandle(event);
                return Err(format!("MME waveOutWrite failed (err={wr})"));
            }
        }

        {
            let mut bi = info.write();
            bi.negotiated_mode = "MME 2.0 | WaveOut 48k".to_string();
            bi.device_dropped = false;
            bi.reconnecting = false;
            bi.error = None;
        }

        let mut reader = AdaptiveRingReader::new(target_fill_atomic.load(Ordering::Relaxed));
        let mut pull_buf = vec![SILENT_51; CHUNK_FRAMES];
        let mut stall_ticks = 0u32;

        while !stop.load(Ordering::Relaxed) {
            let wr = WaitForSingleObject(event, 120);
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if wr == WAIT_TIMEOUT {
                stall_ticks += 1;
                if stall_ticks >= 10 {
                    let _ = waveOutReset(hwo);
                    for h in &mut hdrs {
                        let _ = waveOutUnprepareHeader(
                            hwo,
                            h.as_mut() as *mut WAVEHDR,
                            std::mem::size_of::<WAVEHDR>() as u32,
                        );
                    }
                    let _ = waveOutClose(hwo);
                    let _ = CloseHandle(event);
                    return Err("MME WaveOut device disconnected or stalled".to_string());
                }
                continue;
            }
            stall_ticks = 0;

            reader.set_target_fill(target_fill_atomic.load(Ordering::Relaxed));

            for i in 0..NUM_BUFS {
                if (hdrs[i].dwFlags & WHDR_DONE) == 0 {
                    continue;
                }
                let occ = cons.occupied_len();
                reader.pull(occ, &mut pull_buf, || cons.try_pop());
                for (fi, f) in pull_buf.iter().enumerate() {
                    let (l, r) = downmix_51_to_stereo(f);
                    pcm_bufs[i][fi * 2] = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
                    pcm_bufs[i][fi * 2 + 1] = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
                }
                let rc = waveOutWrite(
                    hwo,
                    hdrs[i].as_mut() as *mut WAVEHDR,
                    std::mem::size_of::<WAVEHDR>() as u32,
                );
                if rc != MMSYSERR_NOERROR {
                    let _ = waveOutReset(hwo);
                    for h in &mut hdrs {
                        let _ = waveOutUnprepareHeader(
                            hwo,
                            h.as_mut() as *mut WAVEHDR,
                            std::mem::size_of::<WAVEHDR>() as u32,
                        );
                    }
                    let _ = waveOutClose(hwo);
                    let _ = CloseHandle(event);
                    return Err(format!("MME device disconnected (err={rc})"));
                }
            }
        }

        let _ = waveOutReset(hwo);
        for h in &mut hdrs {
            let _ = waveOutUnprepareHeader(
                hwo,
                h.as_mut() as *mut WAVEHDR,
                std::mem::size_of::<WAVEHDR>() as u32,
            );
        }
        let _ = waveOutClose(hwo);
        let _ = CloseHandle(event);
    }
    Ok(())
}

#[cfg(windows)]
unsafe fn find_mme_device_id(friendly_name: &str) -> Option<u32> {
    let target_low = friendly_name.to_lowercase();
    let count = waveOutGetNumDevs();
    let mut best: Option<(u32, usize)> = None;

    for idx in 0..count {
        let mut caps: WAVEOUTCAPSW = std::mem::zeroed();
        if waveOutGetDevCapsW(
            idx as usize,
            &mut caps,
            std::mem::size_of::<WAVEOUTCAPSW>() as u32,
        ) != MMSYSERR_NOERROR
        {
            continue;
        }
        let sz = caps.szPname;
        let len = sz.iter().position(|&c| c == 0).unwrap_or(sz.len());
        let pname = String::from_utf16_lossy(&sz[..len]).to_lowercase();
        if pname.is_empty() {
            continue;
        }
        if target_low.starts_with(&pname) || pname.starts_with(&target_low) {
            let score = pname.len();
            if best.map(|(_, s)| score > s).unwrap_or(true) {
                best = Some((idx, score));
            }
        }
    }
    best.map(|(id, _)| id)
}

// ================================================================================================
// OUTPUT BACKEND 4: REAL-TIME DOLBY DIGITAL AC-3 5.1 TOSLINK (IEC 61937 + ADAPTIVE DRIFT RESAMPLER)
// ================================================================================================
#[cfg(windows)]
fn windows_render_ac3_toslink_loop(
    device_id_str: &str,
    bitrate_kbps: u32,
    mut cons: ringbuf::HeapCons<Frame51>,
    stop: Arc<AtomicBool>,
    target_fill_atomic: Arc<AtomicUsize>,
    info: Arc<RwLock<BusRuntimeInfo>>,
) -> Result<(), String> {
    let _com = ComGuard::init();
    let mut ac3_enc = Ac3SpdifEncoder::new(bitrate_kbps)?;

    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;
        let wide_id = HSTRING::from(device_id_str);
        let device = enumerator
            .GetDevice(&wide_id)
            .map_err(|e| format!("TOSLINK/HDMI device not found: {e}"))?;

        let (client, negotiated_tier) = open_exclusive_iec61937_client(&device, bitrate_kbps)?;

        let event = CreateEventW(None, false, false, None)
            .map_err(|e| format!("CreateEventW failed: {e}"))?;
        client.SetEventHandle(event).map_err(|e| {
            let _ = CloseHandle(event);
            format!("SetEventHandle failed: {e}")
        })?;

        let buffer_frames = client.GetBufferSize().map_err(|e| {
            let _ = CloseHandle(event);
            format!("GetBufferSize failed: {e}")
        })? as usize;

        let render: IAudioRenderClient = client.GetService().map_err(|e| {
            let _ = CloseHandle(event);
            format!("GetService(IAudioRenderClient) failed: {e}")
        })?;

        if let Ok(ptr) = render.GetBuffer(buffer_frames as u32) {
            std::ptr::write_bytes(ptr, 0, buffer_frames * 4);
            let _ = render.ReleaseBuffer(buffer_frames as u32, 0);
        }

        client.Start().map_err(|e| {
            let _ = CloseHandle(event);
            format!("WASAPI Exclusive Start failed: {e}")
        })?;

        {
            let mut bi = info.write();
            bi.negotiated_mode = format!("AC-3 5.1 {bitrate_kbps}k | {negotiated_tier}");
            bi.device_dropped = false;
            bi.reconnecting = false;
            bi.error = None;
        }

        let mut reader = AdaptiveRingReader::new(target_fill_atomic.load(Ordering::Relaxed));
        let mut byte_fifo: Vec<u8> = Vec::with_capacity(IEC61937_AC3_BURST_BYTES * 4);
        let mut fifo_read_off: usize = 0;
        let mut pcm_pull = [SILENT_51; BLOCK_FRAMES];
        let mut pending_bursts: Vec<[u8; IEC61937_AC3_BURST_BYTES]> = Vec::with_capacity(2);
        let mut consecutive_timeouts: u32 = 0;

        while !stop.load(Ordering::Relaxed) {
            let wait_res = WaitForSingleObject(event, 80);
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if wait_res == WAIT_TIMEOUT {
                consecutive_timeouts += 1;
                let state_dead = device
                    .GetState()
                    .map(|s| s != DEVICE_STATE_ACTIVE)
                    .unwrap_or(true);
                if state_dead || consecutive_timeouts >= 12 {
                    let _ = client.Stop();
                    let _ = CloseHandle(event);
                    return Err(
                        "Output device dropped / HDMI audio clock stalled (power cycle or cable disconnect)"
                            .to_string(),
                    );
                }
                continue;
            }
            if wait_res != WAIT_OBJECT_0 {
                let _ = client.Stop();
                let _ = CloseHandle(event);
                return Err("Exclusive audio wait handle failed".to_string());
            }
            consecutive_timeouts = 0;

            reader.set_target_fill(target_fill_atomic.load(Ordering::Relaxed));
            let need_bytes = buffer_frames * 4;

            while (byte_fifo.len() - fifo_read_off) < need_bytes {
                let occ = cons.occupied_len();
                reader.pull(occ, &mut pcm_pull, || cons.try_pop());
                pending_bursts.clear();
                ac3_enc.push_frames_into_bursts(&pcm_pull, &mut pending_bursts)?;
                for burst in &pending_bursts {
                    byte_fifo.extend_from_slice(burst);
                }
            }

            match render.GetBuffer(buffer_frames as u32) {
                Ok(dst_ptr) => {
                    let src = &byte_fifo[fifo_read_off..fifo_read_off + need_bytes];
                    std::ptr::copy_nonoverlapping(src.as_ptr(), dst_ptr, need_bytes);
                    if let Err(e) = render.ReleaseBuffer(buffer_frames as u32, 0) {
                        let _ = client.Stop();
                        let _ = CloseHandle(event);
                        return Err(format!("Output device dropped ({e})"));
                    }
                    fifo_read_off += need_bytes;

                    if fifo_read_off >= IEC61937_AC3_BURST_BYTES * 2 {
                        byte_fifo.drain(..fifo_read_off);
                        fifo_read_off = 0;
                    }
                }
                Err(e) => {
                    let _ = client.Stop();
                    let _ = CloseHandle(event);
                    return Err(format!("Output device dropped ({e})"));
                }
            }

            {
                let mut bi = info.write();
                bi.ac3_frames_encoded = ac3_enc.total_frames_encoded;
                bi.encode_time_ms = ac3_enc.last_encode_ms;
            }
        }

        let _ = client.Stop();
        let _ = CloseHandle(event);
    }
    Ok(())
}

#[cfg(windows)]
unsafe fn open_exclusive_iec61937_client(
    device: &IMMDevice,
    bitrate_kbps: u32,
) -> Result<(IAudioClient, &'static str), String> {
    let tier1 = WaveFormatExtensibleIec61937 {
        format_ext: WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: 2,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: (std::mem::size_of::<WaveFormatExtensibleIec61937>()
                    - std::mem::size_of::<WAVEFORMATEX>()) as u16,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 16,
            },
            dwChannelMask: 0x0000_0003,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEC61937_DOLBY_DIGITAL,
        },
        dw_encoded_samples_per_sec: SAMPLE_RATE,
        dw_encoded_channel_count: 6,
        dw_average_bit_rate: bitrate_kbps * 1000,
    };

    if let Ok(client) = try_init_exclusive_with_alignment(
        device,
        (&tier1 as *const WaveFormatExtensibleIec61937) as *const WAVEFORMATEX,
    ) {
        return Ok((client, "IEC61937 Exclusive"));
    }

    let tier2 = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_DOLBY_AC3_SPDIF,
        nChannels: 2,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    if let Ok(client) = try_init_exclusive_with_alignment(device, &tier2) {
        return Ok((client, "AC3-SPDIF Exclusive"));
    }

    let tier3 = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM_TAG,
        nChannels: 2,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    if let Ok(client) = try_init_exclusive_with_alignment(device, &tier3) {
        return Ok((client, "Bit-Exact 16b Exclusive"));
    }

    Err(
        "Device rejected WASAPI Exclusive 48 kHz S/PDIF/AC-3 modes (device may be powered off or Exclusive Mode disabled)"
            .to_string(),
    )
}

#[cfg(windows)]
unsafe fn try_init_exclusive_with_alignment(
    device: &IMMDevice,
    fmt: *const WAVEFORMATEX,
) -> windows::core::Result<IAudioClient> {
    let probe: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
    let mut default_period: i64 = 0;
    let mut min_period: i64 = 0;
    let _ = probe.GetDevicePeriod(Some(&mut default_period), Some(&mut min_period));
    drop(probe);

    let candidates = [
        if default_period > 0 {
            default_period
        } else {
            100_000
        },
        320_000,
        min_period.max(30_000),
    ];

    let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    let mut last_err = None;

    for period in candidates {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        match client.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, flags, period, period, fmt, None) {
            Ok(()) => return Ok(client),
            Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                let aligned_frames = client.GetBufferSize()? as f64;
                let aligned_hns =
                    ((10_000_000.0 * aligned_frames / SAMPLE_RATE as f64) + 0.5) as i64;
                drop(client);

                let client2: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                match client2.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    flags,
                    aligned_hns,
                    aligned_hns,
                    fmt,
                    None,
                ) {
                    Ok(()) => return Ok(client2),
                    Err(e2) => last_err = Some(e2),
                }
            }
            Err(e) => last_err = Some(e),
        }
    }

    Err(last_err.unwrap())
}

#[cfg(test)]
mod unit_tests {
    use super::is_virtual_audio_bridge;

    #[test]
    fn test_virtual_surround_headset_is_not_classified_as_virtual_bridge() {
        // Real hardware headsets with "Virtual Surround Sound" in their name MUST NOT be hidden!
        assert!(!is_virtual_audio_bridge(
            "Headphones (HyperX Virtual Surround Sound)",
            "HyperX Virtual Surround Sound"
        ));
        assert!(!is_virtual_audio_bridge(
            "Speakers (Razer THX Virtual Surround Sound)",
            "Razer USB Audio"
        ));
        assert!(!is_virtual_audio_bridge(
            "Headset Earphone (Logitech G Pro X Virtual Surround)",
            "Logitech"
        ));
        assert!(!is_virtual_audio_bridge(
            "Speakers/Headphones (Realtek(R) Audio)",
            "Realtek(R) Audio"
        ));

        // Genuine virtual loopback bridges MUST still be recognized!
        assert!(is_virtual_audio_bridge(
            "MixxyVox 5.1 (VB-Audio Voicemeeter VAIO)",
            "VB-Audio Voicemeeter VAIO"
        ));
        assert!(is_virtual_audio_bridge(
            "CABLE Input (VB-Audio Virtual Cable)",
            "VB-Audio Virtual Cable"
        ));
        assert!(is_virtual_audio_bridge(
            "Voicemeeter Input (VB-Audio Voicemeeter VAIO)",
            "VB-Audio Voicemeeter VAIO"
        ));
    }
}

#[cfg(windows)]
const IOCTL_MIXXYVOX_WRITE_AUDIO: u32 = 0x8000_A004;
#[cfg(windows)]
const IOCTL_MIXXYVOX_CLEAR_SLOT: u32 = 0x8000_A008;
#[cfg(windows)]
const IOCTL_MIXXYVOX_GET_STATUS: u32 = 0x8000_600C;

#[cfg(windows)]
fn open_mixxyvox_vad_handle() -> Result<windows::Win32::Foundation::HANDLE, String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let path = HSTRING::from("\\\\.\\MixxyVoxVad");
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|e| format!("MixxyVox Virtual Audio Driver not installed ({e})"))?;

    if handle.is_invalid() {
        Err("MixxyVox Virtual Audio Driver handle invalid".to_string())
    } else {
        Ok(handle)
    }
}

#[cfg(windows)]
fn read_mixxyvox_slot_id_from_instance(instance_id: &str) -> Option<usize> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD,
    };

    let subkey = format!(r"SYSTEM\CurrentControlSet\Enum\{instance_id}\Device Parameters");
    let wsub = HSTRING::from(subkey.as_str());
    let wval = HSTRING::from("MixxyVoxSlotId");
    let mut hkey = HKEY::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(wsub.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }
        let mut typ = REG_DWORD;
        let mut data = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(wval.as_ptr()),
            None,
            Some(&mut typ),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok && len == 4 {
            Some(data as usize)
        } else {
            None
        }
    }
}

#[cfg(windows)]
fn get_endpoint_parent_instance_id(endpoint_id: &str) -> Option<String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList, SetupDiGetDevicePropertyW,
        SetupDiOpenDeviceInfoW, SP_DEVINFO_DATA,
    };
    use windows::Win32::Devices::Properties::{DEVPROPKEY, DEVPROPTYPE};

    const DEVPKEY_DEVICE_PARENT: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x4340a6c5_93fa_4706_972c_7b648008a5a7),
        pid: 8,
    };

    let pnp_id = format!(r"SWD\MMDEVAPI\{endpoint_id}");
    let wpnp = HSTRING::from(pnp_id.as_str());
    unsafe {
        let hset = SetupDiCreateDeviceInfoList(None, None).ok()?;
        let mut dev_data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        if SetupDiOpenDeviceInfoW(hset, PCWSTR(wpnp.as_ptr()), None, 0, Some(&mut dev_data)).is_err() {
            let _ = SetupDiDestroyDeviceInfoList(hset);
            return None;
        }
        let mut prop_type = DEVPROPTYPE(0);
        let mut buf = [0u16; 512];
        let mut req_size = 0u32;
        let ok = SetupDiGetDevicePropertyW(
            hset,
            &dev_data,
            &DEVPKEY_DEVICE_PARENT,
            &mut prop_type,
            Some(std::slice::from_raw_parts_mut(
                buf.as_mut_ptr() as *mut u8,
                buf.len() * 2,
            )),
            Some(&mut req_size),
            0,
        )
        .is_ok();
        let _ = SetupDiDestroyDeviceInfoList(hset);
        if ok {
            let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..nul]);
            if !s.is_empty() {
                return Some(s);
            }
        }
        None
    }
}

#[cfg(windows)]
pub fn enumerate_virtual_mics() -> Vec<VirtualMicInfo> {
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        let default_cap_id = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()
            .and_then(|d| {
                d.GetId().ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
            })
            .unwrap_or_default();
        let Ok(col) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
            return out;
        };
        let count = col.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = col.Item(i) else { continue };
            let Ok(pw) = dev.GetId() else { continue };
            let endpoint_id = pw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pw.0 as *const _));

            let Some(parent_id) = get_endpoint_parent_instance_id(&endpoint_id) else {
                continue;
            };
            let Some(slot) = read_mixxyvox_slot_id_from_instance(&parent_id) else {
                continue;
            };
            let store = dev.OpenPropertyStore(STGM_READ).ok();
            let name = store
                .as_ref()
                .and_then(|st| st.GetValue(&PKEY_Device_DeviceDesc).ok())
                .or_else(|| {
                    store
                        .as_ref()
                        .and_then(|st| st.GetValue(&PKEY_Device_FriendlyName).ok())
                })
                .map(|p| p.to_string())
                .unwrap_or_else(|| format!("MixxyVox Virtual Mic {}", slot + 1));
            let is_default = !default_cap_id.is_empty() && endpoint_id == default_cap_id;
            out.push(VirtualMicInfo {
                slot,
                endpoint_id,
                pnp_instance_id: parent_id,
                name,
                is_default,
            });
        }
    }
    out.sort_by_key(|m| m.slot);
    out
}

fn strip_windows_dev_prefix(name: &str) -> &str {
    // Windows often prefixes duplicate/re-enumerated endpoints with "2- ", "3- ", etc.
    if let Some((prefix, rest)) = name.split_once("- ") {
        if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
            return rest.trim();
        }
    }
    name.trim()
}

fn resolve_device_by_id_or_name<'a>(
    devices: &'a [AudioDeviceInfo],
    id: &str,
    name: &str,
) -> Option<&'a AudioDeviceInfo> {
    if let Some(d) = devices.iter().find(|d| d.id == id) {
        return Some(d);
    }
    if let Some(d) = devices.iter().find(|d| d.name.eq_ignore_ascii_case(name)) {
        return Some(d);
    }
    let base = strip_windows_dev_prefix(name);
    if !base.is_empty() {
        return devices
            .iter()
            .find(|d| strip_windows_dev_prefix(&d.name).eq_ignore_ascii_case(base));
    }
    None
}

#[cfg(windows)]
pub fn mixxyvox_driver_available() -> bool {
    if let Ok(h) = open_mixxyvox_vad_handle() {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
        true
    } else {
        false
    }
}

#[cfg(windows)]
fn windows_render_virtual_mic_loop(
    slot: usize,
    name: &str,
    mut cons: ringbuf::HeapCons<Frame51>,
    stop: Arc<AtomicBool>,
    target_fill: Arc<AtomicUsize>,
    info: Arc<RwLock<BusRuntimeInfo>>,
) -> Result<(), String> {
    use std::time::Duration;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::IO::DeviceIoControl;

    let handle = open_mixxyvox_vad_handle()?;
    {
        let mut st = info.write();
        st.negotiated_mode = format!("Virtual Mic {} (48kHz 2.0)", slot + 1);
        st.device_dropped = false;
        st.reconnecting = false;
        st.error = None;
    }

    let clear_req = [slot as u32];
    let mut returned = 0u32;
    unsafe {
        let _ = DeviceIoControl(
            handle,
            IOCTL_MIXXYVOX_CLEAR_SLOT,
            Some(clear_req.as_ptr() as *const _),
            4,
            None,
            0,
            Some(&mut returned),
            None,
        );
    }

    const PREFILL_FRAMES: usize = 1440;
    let mut prefill = vec![0u8; 8 + PREFILL_FRAMES * 4];
    prefill[0..4].copy_from_slice(&(slot as u32).to_le_bytes());
    prefill[4..8].copy_from_slice(&(PREFILL_FRAMES as u32).to_le_bytes());

    const MAX_CHUNK_FRAMES: usize = 1920; // up to 40ms catch-up per IOCTL
    let mut packet = vec![0u8; 8 + MAX_CHUNK_FRAMES * 4];
    packet[0..4].copy_from_slice(&(slot as u32).to_le_bytes());

    unsafe {
        windows::Win32::Media::timeBeginPeriod(1);
    }

    let mut ring_buf = [[0.0f32; CHANNELS_51]; MAX_CHUNK_FRAMES];
    let mut was_streaming = false;

    while !stop.load(Ordering::Acquire) {
        // Query kernel driver to see if any Windows app is actively capturing this slot
        let mut status_buf = [0u32; 5];
        let status_ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_MIXXYVOX_GET_STATUS,
                None,
                0,
                Some(status_buf.as_mut_ptr() as *mut _),
                20,
                Some(&mut returned),
                None,
            )
        }
        .is_ok();
        let is_streaming = if status_ok {
            if slot < 32 {
                (status_buf[3] & (1u32 << slot)) != 0
            } else if slot < 64 {
                (status_buf[4] & (1u32 << (slot - 32))) != 0
            } else {
                false
            }
        } else {
            true
        };

        if !is_streaming {
            if was_streaming {
                unsafe {
                    let _ = DeviceIoControl(
                        handle,
                        IOCTL_MIXXYVOX_CLEAR_SLOT,
                        Some(clear_req.as_ptr() as *const _),
                        4,
                        None,
                        0,
                        Some(&mut returned),
                        None,
                    );
                }
                was_streaming = false;
            }
            // Drain incoming ring frames so we stay at 0ms latency while idle
            while cons.try_pop().is_some() {}
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }

        if !was_streaming {
            was_streaming = true;
            // Fresh 30ms jitter cushion right as Teams/app starts capturing
            unsafe {
                let _ = DeviceIoControl(
                    handle,
                    IOCTL_MIXXYVOX_CLEAR_SLOT,
                    Some(clear_req.as_ptr() as *const _),
                    4,
                    None,
                    0,
                    Some(&mut returned),
                    None,
                );
                let _ = DeviceIoControl(
                    handle,
                    IOCTL_MIXXYVOX_WRITE_AUDIO,
                    Some(prefill.as_ptr() as *const _),
                    prefill.len() as u32,
                    None,
                    0,
                    Some(&mut returned),
                    None,
                );
            }
        }

        let tf = target_fill.load(Ordering::Relaxed);
        let mut occ = cons.occupied_len();
        if occ > tf + MAX_CHUNK_FRAMES * 2 {
            let skip = occ - tf;
            for _ in 0..skip {
                let _ = cons.try_pop();
            }
            occ = cons.occupied_len();
        }

        let to_pop = occ.min(MAX_CHUNK_FRAMES);
        if to_pop > 0 {
            let mut popped = 0usize;
            while popped < to_pop {
                if let Some(f) = cons.try_pop() {
                    ring_buf[popped] = f;
                    popped += 1;
                } else {
                    break;
                }
            }
            if popped > 0 {
                packet[4..8].copy_from_slice(&(popped as u32).to_le_bytes());
                for (i, frame) in ring_buf[..popped].iter().enumerate() {
                    // Downmix 5.1 -> Stereo 16-bit PCM for Windows Microphone input
                    let l = (frame[CH_FL] + 0.7071 * frame[CH_FC] + 0.7071 * frame[CH_RL])
                        .clamp(-1.0, 1.0);
                    let r = (frame[CH_FR] + 0.7071 * frame[CH_FC] + 0.7071 * frame[CH_RR])
                        .clamp(-1.0, 1.0);
                    let li = (l * 32767.0) as i16;
                    let ri = (r * 32767.0) as i16;
                    let off = 8 + i * 4;
                    packet[off..off + 2].copy_from_slice(&li.to_le_bytes());
                    packet[off + 2..off + 4].copy_from_slice(&ri.to_le_bytes());
                }

                let byte_len = 8 + popped * 4;
                let ok = unsafe {
                    DeviceIoControl(
                        handle,
                        IOCTL_MIXXYVOX_WRITE_AUDIO,
                        Some(packet.as_ptr() as *const _),
                        byte_len as u32,
                        None,
                        0,
                        Some(&mut returned),
                        None,
                    )
                };
                if ok.is_err() {
                    unsafe {
                        windows::Win32::Media::timeEndPeriod(1);
                        let _ = CloseHandle(handle);
                    }
                    return Err(format!("Virtual Mic '{name}' disconnected"));
                }
            }
        }

        std::thread::sleep(Duration::from_millis(4));
    }

    unsafe {
        windows::Win32::Media::timeEndPeriod(1);
        let _ = DeviceIoControl(
            handle,
            IOCTL_MIXXYVOX_CLEAR_SLOT,
            Some(clear_req.as_ptr() as *const _),
            4,
            None,
            0,
            Some(&mut returned),
            None,
        );
        let _ = CloseHandle(handle);
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod host_probe_tests {
    use super::*;

    #[test]
    #[ignore]
    fn test_virtual_mic_440hz_loopback() {
        use std::f32::consts::TAU;
        use std::time::Duration;
        use windows::Win32::System::IO::DeviceIoControl;

        let _com = ComGuard::init();
        let mics = enumerate_virtual_mics();
        println!("Found {} virtual mics: {:?}", mics.len(), mics);
        let vm = mics
            .iter()
            .find(|m| m.name.contains("TestSineMic"))
            .or_else(|| mics.first())
            .expect("No virtual mic found");
        println!("Testing mic: {} (slot {}, id {})", vm.name, vm.slot, vm.endpoint_id);

        let handle = open_mixxyvox_vad_handle().expect("open MixxyVoxVad");
        let clear_req = [vm.slot as u32];
        let mut ret = 0u32;
        unsafe {
            let _ = DeviceIoControl(
                handle,
                IOCTL_MIXXYVOX_CLEAR_SLOT,
                Some(clear_req.as_ptr() as *const _),
                4,
                None,
                0,
                Some(&mut ret),
                None,
            );
        }

        // Open WASAPI capture on the virtual mic
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let wide_id = HSTRING::from(vm.endpoint_id.as_str());
            let device = enumerator.GetDevice(&wide_id).unwrap();
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let mix_ptr = client.GetMixFormat().unwrap();
            let wf = *mix_ptr;
            let (is_float, bps) = inspect_wave_format(mix_ptr);
            let n_ch = wf.nChannels;
            let s_rate = wf.nSamplesPerSec;
            println!(
                "WASAPI mix format: {}ch @ {}Hz, {}bit, float={}",
                n_ch, s_rate, bps, is_float
            );
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 400_000, 0, mix_ptr, None)
                .unwrap();
            CoTaskMemFree(Some(mix_ptr as *const _));
            let capture: IAudioCaptureClient = client.GetService().unwrap();
            client.Start().unwrap();

            // Pre-fill 30ms of 440Hz sine + stream 600ms
            let mut phase = 0.0f32;
            let step = TAU * 440.0 / 48000.0;
            let mut send_frames = |n: usize| {
                let mut pkt = vec![0u8; 8 + n * 4];
                pkt[0..4].copy_from_slice(&(vm.slot as u32).to_le_bytes());
                pkt[4..8].copy_from_slice(&(n as u32).to_le_bytes());
                for i in 0..n {
                    let s = (phase.sin() * 0.5 * 32767.0) as i16;
                    phase = (phase + step) % TAU;
                    let off = 8 + i * 4;
                    pkt[off..off + 2].copy_from_slice(&s.to_le_bytes());
                    pkt[off + 2..off + 4].copy_from_slice(&s.to_le_bytes());
                }
                let _ = DeviceIoControl(
                    handle,
                    IOCTL_MIXXYVOX_WRITE_AUDIO,
                    Some(pkt.as_ptr() as *const _),
                    pkt.len() as u32,
                    None,
                    0,
                    Some(&mut ret),
                    None,
                );
            };

            send_frames(1440);
            let mut captured: Vec<f32> = Vec::new();
            windows::Win32::Media::timeBeginPeriod(1);
            let mut next_t = std::time::Instant::now();
            for _ in 0..120 {
                send_frames(240); // 5ms worth per 5ms tick
                next_t += Duration::from_millis(5);
                let now = std::time::Instant::now();
                if next_t > now {
                    std::thread::sleep(next_t - now);
                }
                while let Ok(nf) = capture.GetNextPacketSize() {
                    if nf == 0 {
                        break;
                    }
                    let mut ptr = std::ptr::null_mut();
                    let mut num = 0u32;
                    let mut flags = 0u32;
                    if capture
                        .GetBuffer(&mut ptr, &mut num, &mut flags, None, None)
                        .is_ok()
                    {
                        if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) == 0 && !ptr.is_null() {
                            let ch = wf.nChannels as usize;
                            let bytes = (bps as usize / 8).max(2);
                            let raw = std::slice::from_raw_parts(ptr, num as usize * ch * bytes);
                            for f in 0..num as usize {
                                captured.push(decode_sample(&raw[f * ch * bytes..f * ch * bytes + bytes], is_float));
                            }
                        } else {
                            captured.resize(captured.len() + num as usize, 0.0);
                        }
                        let _ = capture.ReleaseBuffer(num);
                    }
                }
            }
            windows::Win32::Media::timeEndPeriod(1);
            let _ = client.Stop();
            let _ = windows::Win32::Foundation::CloseHandle(handle);

            // Skip first 150ms transient, analyze remaining
            let skip = (wf.nSamplesPerSec as usize * 150) / 1000;
            let tail = &captured[skip.min(captured.len())..];
            let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len().max(1) as f32).sqrt();
            let mut zc = 0usize;
            for w in tail.windows(2) {
                if w[0] <= 0.0 && w[1] > 0.0 {
                    zc += 1;
                }
            }
            let dur_s = tail.len() as f32 / wf.nSamplesPerSec as f32;
            let est_hz = zc as f32 / dur_s.max(0.001);
            // Also measure a 100ms middle window (samples 9600..14400) free of start/end silence
            let mid = if captured.len() >= 14400 {
                &captured[9600..14400]
            } else {
                tail
            };
            let mut mid_zc = 0usize;
            for w in mid.windows(2) {
                if w[0] <= 0.0 && w[1] > 0.0 {
                    mid_zc += 1;
                }
            }
            let mid_hz = mid_zc as f32 / (mid.len() as f32 / wf.nSamplesPerSec as f32);
            println!(
                "Captured {} samples ({:.3}s), RMS={:.4}, rising-ZC={}, est_freq={:.1} Hz, mid_100ms_freq={:.1} Hz (expected 440.0 Hz)",
                captured.len(),
                dur_s,
                rms,
                zc,
                est_hz,
                mid_hz
            );
            if captured.len() >= 10040 {
                println!("mid[10000..10030] = {:?}", &captured[10000..10030].iter().map(|v| (v * 1000.0).round() / 1000.0).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    #[ignore]
    fn probe_host_51_and_toslink_capabilities() {
        let inv = enumerate_system_inventory();
        println!("=== ACTIVE RENDER DEVICES ===");
        for d in &inv.render_devices {
            println!(
                "  {} | {}ch@{}Hz | virt={} | spdif_ac3={} | def={}",
                d.name,
                d.native_channels,
                d.native_sample_rate,
                d.is_virtual,
                d.is_spdif_optical,
                d.is_default
            );
        }
        println!("=== ALL VIRTUAL ENDPOINTS (ACTIVE + DISABLED) ===");
        for v in &inv.virtual_endpoints {
            println!(
                "  [{}] {} ({}) | 5.1={} | def={} | id={}",
                if v.enabled { "ON " } else { "OFF" },
                v.desc_name,
                v.driver_name,
                v.supports_51,
                v.is_default,
                v.id
            );
        }
    }
}
