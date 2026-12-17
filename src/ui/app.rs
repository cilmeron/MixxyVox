//! MixxyVox Banana 5.1 — Modern Dark Pro Studio Audio Console UI (v2):
//! - Dynamic Hardware Inputs, Virtual 5.1 Inputs & Output Buses (1 to dozens) with scrollable left-edge tab rails
//! - Red "Device Dropped" alert + configurable HDMI/TOSLINK Auto-Reconnect
//! - Dedicated sub-windows launched on demand:
//!     1. Per-App Audio Mixer (Volume, Pan, Mute & Independent Output Bus Routing)
//!     2. Windows Virtual 5.1 Devices Manager (control how many virtual Windows devices exist & their names)
//!     3. Studio Cassette Recorder & Player
//!     4. 6-Band Full Parametric Equalizer & 5.1 Setup Guide

use crate::model::{
    AudioBufferProfile, AudioTelemetry, BusMixMode, BusMonoState, DeviceInventory, EngineCommand,
    EqFilterType, HwStripState, InputSource, KaraokeMode, MixerConfig, OutputStreamMode,
    OutputTarget, RecordState, StripRuntimeInfo, TestSignalKind, TransportState,
    VirtualEndpointInfo, VirtualStripState, CH_FC, CH_FL, CH_FR, CH_LFE, CH_RL, CH_RR,
};
use crate::ui::theme::{
    apply_studio_theme, cassette_reels_widget, draw_brand_badge, intellipan_corners,
    parametric_eq_canvas, pill_toggle, studio_fader, studio_knob, vu_meter, xy_studio_pad,
    ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_RED, ACCENT_ROSE, ACCENT_SKY, ACCENT_VIOLET,
    ACCENT_YELLOW, BG_CARD, BG_CARD_ALT, BG_OBSIDIAN, BG_WELL, BORDER_SUBTLE, EQ_BAND_COLORS,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::tray::{
    is_autostart_enabled, set_autostart_enabled, set_native_window_visible, SystemTrayHandle,
    TrayAction,
};
use crate::wasapi::AudioEngineHandle;
use egui::{
    Align, Align2, Color32, ComboBox, CornerRadius, FontId, Frame, Layout, Margin, RichText,
    ScrollArea, Sense, Stroke, Ui, Vec2,
};
use std::path::PathBuf;

#[derive(Debug, Clone)]
struct VirtualDeviceDraft {
    id: String,
    driver_name: String,
    supports_51: bool,
    enabled: bool,
    name: String,
    set_default: bool,
}

#[derive(Debug, Clone)]
struct VirtualMicDraft {
    slot: usize,
    endpoint_id: String,
    pnp_instance_id: String,
    enabled: bool,
    name: String,
    set_default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenameTarget {
    HwStrip(u64),
    VirtStrip(u64),
    Bus(u64),
}

pub struct MixxyVoxApp {
    config: MixerConfig,
    engine: AudioEngineHandle,
    tray: SystemTrayHandle,
    last_tray_tooltip: String,

    // Active selected tab IDs for the 3 scrollable left-edge tab rails
    selected_hw_id: Option<u64>,
    selected_virt_id: Option<u64>,
    selected_bus_id: Option<u64>,

    // On-demand sub-windows
    app_mixer_open: bool,
    app_search_filter: String,
    virtual_devices_open: bool,
    virtual_drafts: Vec<VirtualDeviceDraft>,
    virtual_mic_drafts: Vec<VirtualMicDraft>,
    virtual_drafts_loaded: bool,
    virtual_disable_recording: bool,
    new_virtual_mic_name: String,
    create_mic_popup_bus_id: Option<u64>,
    pending_select_mic: Option<(u64, String)>,
    recorder_window_open: bool,
    eq_window_open: bool,
    eq_selected_band: usize,
    setup_guide_open: bool,

    // Clipboard & dialogs
    hw_clipboard: Option<HwStripState>,
    virt_clipboard: Option<VirtualStripState>,
    renaming: Option<(RenameTarget, String)>,
    new_scene_name: String,
    scene_popup_open: bool,
    toast: Option<(String, f64)>,

    // 5.1 test sweep state
    sweep_strip_id: Option<u64>,
    sweep_prev_source: Option<InputSource>,

    // Persistence
    config_path: PathBuf,
    dirty_audio: bool,
    needs_save: bool,
    last_save_time: f64,
    last_device_refresh: f64,
}

impl MixxyVoxApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_studio_theme(&cc.egui_ctx);

        let config_path = default_config_path();
        let mut config = load_config(&config_path).unwrap_or_default();
        config.normalize();
        // Sync Startup toggle with actual Windows HKCU\...\Run registry state
        config.start_with_windows = is_autostart_enabled();
        let engine = AudioEngineHandle::start(config.clone());
        let tray = SystemTrayHandle::start(cc.egui_ctx.clone(), engine.cmd_tx.clone());

        let selected_hw_id = config.hw_strips.first().map(|s| s.id);
        let selected_virt_id = config.virt_strips.first().map(|s| s.id);
        let selected_bus_id = config.buses.first().map(|b| b.id);

        Self {
            config,
            engine,
            tray,
            last_tray_tooltip: String::new(),
            selected_hw_id,
            selected_virt_id,
            selected_bus_id,
            app_mixer_open: false,
            app_search_filter: String::new(),
            virtual_devices_open: false,
            virtual_drafts: Vec::new(),
            virtual_mic_drafts: Vec::new(),
            virtual_drafts_loaded: false,
            virtual_disable_recording: true,
            new_virtual_mic_name: "MixxyVox Mic".to_string(),
            create_mic_popup_bus_id: None,
            pending_select_mic: None,
            recorder_window_open: false,
            eq_window_open: false,
            eq_selected_band: 0,
            setup_guide_open: false,
            hw_clipboard: None,
            virt_clipboard: None,
            renaming: None,
            new_scene_name: String::new(),
            scene_popup_open: false,
            toast: None,
            sweep_strip_id: None,
            sweep_prev_source: None,
            config_path,
            dirty_audio: false,
            needs_save: false,
            last_save_time: 0.0,
            last_device_refresh: 0.0,
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty_audio = true;
        self.needs_save = true;
    }

    fn show_toast(&mut self, _ctx: &egui::Context, msg: impl Into<String>) {
        self.toast = Some((msg.into(), f64::INFINITY));
    }

    fn ensure_valid_selections(&mut self) {
        if let Some(id) = self.selected_hw_id {
            if !self.config.hw_strips.iter().any(|s| s.id == id) {
                self.selected_hw_id = self.config.hw_strips.first().map(|s| s.id);
            }
        } else {
            self.selected_hw_id = self.config.hw_strips.first().map(|s| s.id);
        }

        if let Some(id) = self.selected_virt_id {
            if !self.config.virt_strips.iter().any(|s| s.id == id) {
                self.selected_virt_id = self.config.virt_strips.first().map(|s| s.id);
            }
        } else {
            self.selected_virt_id = self.config.virt_strips.first().map(|s| s.id);
        }

        if let Some(id) = self.selected_bus_id {
            if !self.config.buses.iter().any(|b| b.id == id) {
                self.selected_bus_id = self.config.buses.first().map(|b| b.id);
            }
        } else {
            self.selected_bus_id = self.config.buses.first().map(|b| b.id);
        }
    }

    fn sync_virtual_drafts_from_inventory(&mut self, inv: &DeviceInventory) {
        self.virtual_drafts = inv
            .virtual_endpoints
            .iter()
            .map(|e: &VirtualEndpointInfo| VirtualDeviceDraft {
                id: e.id.clone(),
                driver_name: e.driver_name.clone(),
                supports_51: e.supports_51,
                enabled: e.enabled,
                name: e.desc_name.clone(),
                set_default: e.is_default,
            })
            .collect();
        self.virtual_mic_drafts = inv
            .virtual_mics
            .iter()
            .map(|m| VirtualMicDraft {
                slot: m.slot,
                endpoint_id: m.endpoint_id.clone(),
                pnp_instance_id: m.pnp_instance_id.clone(),
                enabled: true,
                name: m.name.clone(),
                set_default: m.is_default,
            })
            .collect();
        self.virtual_drafts_loaded = true;
    }

    fn run_auto_toslink_setup(&mut self, ctx: &egui::Context, inv: &DeviceInventory) {
        let virt_bridge = inv
            .render_devices
            .iter()
            .filter(|d| d.is_virtual)
            .max_by_key(|d| {
                let mut score = if d.native_channels >= 6 { 100 } else { 10 };
                let l = d.name.to_lowercase();
                if l.contains("mixxyvox") {
                    score += 50;
                } else if l.contains("voicemeeter input") || l.contains("vaio") {
                    score += 30;
                } else if l.contains("cable input") {
                    score += 20;
                }
                if d.is_default {
                    score += 5;
                }
                score
            });

        let toslink_dev = inv
            .render_devices
            .iter()
            .find(|d| d.is_spdif_optical && !d.is_virtual)
            .or_else(|| inv.render_devices.iter().find(|d| !d.is_virtual && d.is_default))
            .or_else(|| inv.render_devices.iter().find(|d| !d.is_virtual));

        if self.config.virt_strips.is_empty() {
            let id = self.config.add_virt_strip();
            self.selected_virt_id = Some(id);
        }
        let first_bus_id = self.config.buses[0].id;
        let mut notes = Vec::new();

        if let Some(vb) = virt_bridge {
            let src = InputSource::LoopbackDevice {
                id: vb.id.clone(),
                name: vb.name.clone(),
            };
            let v_id = self.config.virt_strips[0].id;
            self.config.virt_strips[0].source = src.clone();
            self.config.virt_strips[0].set_routed_to(first_bus_id, true);
            self.engine.send(EngineCommand::SetInputSource(v_id, src));
            notes.push(format!("5.1 Bridge: {} ({}ch)", vb.name, vb.native_channels));
        } else {
            notes.push("No virtual 5.1 bridge enabled — open Virtual Devices to enable one".into());
        }

        if let Some(opt) = toslink_dev {
            let target = OutputTarget::RenderDevice {
                id: opt.id.clone(),
                name: opt.name.clone(),
            };
            let mode = if opt.is_spdif_optical {
                OutputStreamMode::ToslinkAc3_640k
            } else {
                OutputStreamMode::PcmStereoShared
            };
            self.config.buses[0].target = target.clone();
            self.config.buses[0].stream_mode = mode;
            if opt.is_spdif_optical {
                self.config.buses[0].mix_mode = BusMixMode::AutoUpMix51;
            }
            self.engine
                .send(EngineCommand::SetBusTarget(first_bus_id, target, mode));
            notes.push(format!(
                "{} Out: {} ({})",
                self.config.buses[0].name,
                opt.name,
                mode.short_label()
            ));
        } else {
            notes.push("No hardware render device detected".into());
        }

        self.mark_dirty();
        self.show_toast(ctx, notes.join("  |  "));
    }

    fn toggle_51_speaker_sweep(&mut self, ctx: &egui::Context) {
        if let Some(sid) = self.sweep_strip_id.take() {
            let restore = self.sweep_prev_source.take().unwrap_or(InputSource::None);
            if let Some(v) = self.config.virt_strips.iter_mut().find(|s| s.id == sid) {
                v.source = restore.clone();
                self.engine.send(EngineCommand::SetInputSource(sid, restore));
            }
            self.mark_dirty();
            self.show_toast(ctx, "Stopped 5.1 Speaker Test Sweep");
            return;
        }

        // Prefer an unused Virtual Strip, else create/reuse selected Virtual Strip temporarily
        let target_v_id = self
            .config
            .virt_strips
            .iter()
            .find(|v| matches!(v.source, InputSource::None))
            .map(|v| v.id)
            .or_else(|| self.config.virt_strips.last().map(|v| v.id))
            .unwrap_or_else(|| self.config.add_virt_strip());

        let first_bus = self.config.buses[0].id;
        if let Some(v) = self.config.virt_strips.iter_mut().find(|s| s.id == target_v_id) {
            self.sweep_prev_source = Some(v.source.clone());
            self.sweep_strip_id = Some(target_v_id);
            let src = InputSource::TestSignal(TestSignalKind::Surround51Sweep);
            v.source = src.clone();
            v.set_routed_to(first_bus, true);
            v.mute = false;
            self.engine
                .send(EngineCommand::SetInputSource(target_v_id, src));
            self.selected_virt_id = Some(target_v_id);
        }
        self.mark_dirty();
        self.show_toast(
            ctx,
            "5.1 Speaker Test: FL -> Center -> FR -> Rear R -> Rear L -> LFE Sub",
        );
    }
}

impl eframe::App for MixxyVoxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tray.refresh_main_hwnd();

        // Drain system tray menu actions (Open, Restart Audio, Quit)
        while let Ok(action) = self.tray.action_rx.try_recv() {
            match action {
                TrayAction::ShowWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayAction::RestartAudio => {
                    self.show_toast(ctx, "Restarted audio engine from System Tray");
                }
                TrayAction::QuitApp => {
                    let _ = save_config(&self.config_path, &self.config);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        // Intercept Window Close (X button) when "Keep in System Tray on Close" is enabled!
        if ctx.input(|i| i.viewport().close_requested()) {
            let _ = save_config(&self.config_path, &self.config);
            if self.config.keep_in_tray_on_close
                && !self
                    .tray
                    .force_quit
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                let hwnd = self
                    .tray
                    .main_hwnd
                    .load(std::sync::atomic::Ordering::Relaxed);
                set_native_window_visible(hwnd, false);
                return;
            }
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(20));

        let now = ctx.input(|i| i.time);
        let _ = self.last_device_refresh; // Hardware changes are pushed instantly via IMMNotificationClient!

        self.ensure_valid_selections();

        let telemetry = self.engine.telemetry.read().clone();
        let inventory = self.engine.inventory.read().clone();

        // Keep system tray hover tooltip synced with live Dolby Digital / Dropped status
        let tip = if telemetry.any_device_dropped {
            "MixxyVox Banana 5.1 — DEVICE DROPPED! (Click to open)"
        } else if telemetry
            .bus_info
            .values()
            .any(|b| b.negotiated_mode.contains("AC-3") && !b.device_dropped)
        {
            "MixxyVox Banana 5.1 — Dolby Digital 5.1 Live"
        } else {
            "MixxyVox Banana 5.1 — Running"
        };
        if tip != self.last_tray_tooltip {
            self.tray.set_tooltip(tip);
            self.last_tray_tooltip = tip.to_string();
        }

        if self.virtual_devices_open && !self.virtual_drafts_loaded {
            self.sync_virtual_drafts_from_inventory(&inventory);
        }

        // ========================================================================================
        // TOP STUDIO HEADER BAR
        // ========================================================================================
        egui::TopBottomPanel::top("mixxyvox_top_bar")
            .frame(
                Frame::new()
                    .fill(BG_CARD)
                    .inner_margin(Margin::symmetric(10, 6))
                    .stroke(Stroke::new(
                        1.0_f32,
                        if telemetry.any_device_dropped {
                            ACCENT_ROSE
                        } else {
                            BORDER_SUBTLE
                        },
                    )),
            )
            .show(ctx, |ui| {
                self.render_top_bar(ui, ctx, &telemetry, &inventory, now);
            });

        // ========================================================================================
        // BOTTOM ENGINE TELEMETRY BAR
        // ========================================================================================
        egui::TopBottomPanel::bottom("mixxyvox_status_bar")
            .frame(
                Frame::new()
                    .fill(BG_WELL)
                    .inner_margin(Margin::symmetric(12, 4))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let dot_col = if telemetry.any_device_dropped {
                        ACCENT_ROSE
                    } else if telemetry.engine_running {
                        ACCENT_EMERALD
                    } else {
                        ACCENT_AMBER
                    };
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 3.6, dot_col);
                    ui.label(
                        RichText::new(format!(
                            "5.1 48kHz  |  {} HW  {} Virt  {} Out  |  DSP {:.1}%",
                            self.config.hw_strips.len(),
                            self.config.virt_strips.len(),
                            self.config.buses.len(),
                            telemetry.cpu_load_pct
                        ))
                        .monospace()
                        .size(10.0)
                        .color(TEXT_SECONDARY),
                    );

                    if let Some(spk) = telemetry.active_test_speaker {
                        ui.separator();
                        ui.label(
                            RichText::new(format!("5.1 TEST: {spk}"))
                                .size(10.5)
                                .strong()
                                .color(ACCENT_AMBER),
                        );
                    }

                    let mut clear_toast = false;
                    if let Some((msg, _until)) = &self.toast {
                        ui.separator();
                        let toast_btn = egui::Button::new(
                            RichText::new(format!("{msg}  [×]"))
                                .size(10.5)
                                .strong()
                                .color(ACCENT_CYAN),
                        )
                        .frame(false);
                        if ui
                            .add(toast_btn)
                            .on_hover_text("Click to dismiss")
                            .clicked()
                        {
                            clear_toast = true;
                        }
                    }
                    if clear_toast {
                        self.toast = None;
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let status_col = if telemetry.any_device_dropped {
                            ACCENT_ROSE
                        } else {
                            TEXT_MUTED
                        };
                        ui.label(
                            RichText::new(&telemetry.status_message)
                                .size(10.0)
                                .color(status_col),
                        );
                    });
                });
            });

        // ========================================================================================
        // MAIN STUDIO WORKSPACE: 3 ROOMY TABBED PANELS (HW IN | VIRTUAL 5.1 IN | OUTPUT BUSES)
        // ========================================================================================
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG_OBSIDIAN).inner_margin(Margin::same(8)))
            .show(ctx, |ui| {
                let avail = ui.available_size();
                let gap = 8.0;
                let total_w = (avail.x - gap * 2.0).max(960.0);
                let hw_w = (total_w * 0.315).floor();
                let virt_w = (total_w * 0.335).floor();
                let out_w = (total_w - hw_w - virt_w).max(320.0);
                let panel_h = avail.y.max(460.0);

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;

                    // PANEL 1: HARDWARE INPUTS (scrollable left tabs + active strip)
                    self.render_hw_section(
                        ui,
                        ctx,
                        Vec2::new(hw_w, panel_h),
                        &telemetry,
                        &inventory,
                        now,
                    );

                    // PANEL 2: VIRTUAL 5.1 INPUTS (scrollable left tabs + active strip)
                    self.render_virt_section(
                        ui,
                        ctx,
                        Vec2::new(virt_w, panel_h),
                        &telemetry,
                        &inventory,
                        now,
                    );

                    // PANEL 3: OUTPUT BUSES (scrollable left tabs + active output bus)
                    self.render_bus_section(
                        ui,
                        ctx,
                        Vec2::new(out_w, panel_h),
                        &telemetry,
                        &inventory,
                        now,
                    );
                });
            });

        // ========================================================================================
        // ON-DEMAND SUB-WINDOWS (only rendered when launched!)
        // ========================================================================================
        if self.app_mixer_open {
            self.render_app_mixer_window(ctx, &telemetry);
        }
        if self.virtual_devices_open {
            self.render_virtual_devices_window(ctx, &inventory);
        }
        if let Some(target_bus_id) = self.create_mic_popup_bus_id {
            let mut open = true;
            let mut create_now = false;
            egui::Window::new("Create Windows Virtual Input")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label("Name for the new Windows Recording (Microphone) device:");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.new_virtual_mic_name)
                            .desired_width(260.0)
                            .hint_text("e.g. Teams Mic"),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        create_now = true;
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Create (Admin UAC)")
                                        .strong()
                                        .color(BG_OBSIDIAN),
                                )
                                .fill(ACCENT_EMERALD),
                            )
                            .clicked()
                        {
                            create_now = true;
                        }
                        if ui.button("Cancel").clicked() {
                            self.create_mic_popup_bus_id = None;
                        }
                    });
                });
            if !open {
                self.create_mic_popup_bus_id = None;
            }
            if create_now {
                let mic_name = self.new_virtual_mic_name.trim().to_string();
                let mic_name = if mic_name.is_empty() {
                    format!("MixxyVox Mic {}", inventory.virtual_mics.len() + 1)
                } else {
                    mic_name
                };
                self.create_mic_popup_bus_id = None;
                match launch_create_virtual_mic(&mic_name) {
                    Ok(log) => {
                        self.pending_select_mic = Some((target_bus_id, mic_name.clone()));
                        self.engine.send(EngineCommand::RefreshDevices);
                        if log.contains("WARN:") || log.contains("ERROR:") {
                            self.show_toast(ctx, format!("Created devnode, check log: {log}"));
                        } else {
                            self.show_toast(ctx, format!("Created Windows Virtual Mic '{mic_name}'"));
                        }
                    }
                    Err(e) => self.show_toast(ctx, e),
                }
            }
        }
        if let Some((bid, want_name)) = self.pending_select_mic.clone() {
            if let Some(vm) = inventory
                .virtual_mics
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(&want_name))
                .or_else(|| inventory.virtual_mics.last())
            {
                if let Some(bus) = self.config.buses.iter_mut().find(|b| b.id == bid) {
                    let tgt = OutputTarget::VirtualMic {
                        slot: vm.slot,
                        name: vm.name.clone(),
                    };
                    bus.target = tgt.clone();
                    if bus.stream_mode.ac3_bitrate_kbps().is_some() {
                        bus.stream_mode = OutputStreamMode::PcmStereoShared;
                    }
                    let m = bus.stream_mode;
                    self.engine.send(EngineCommand::SetBusTarget(bid, tgt, m));
                    self.mark_dirty();
                }
                self.pending_select_mic = None;
            }
        }
        if self.recorder_window_open {
            self.render_recorder_window(ctx, &telemetry, now);
        }
        if self.eq_window_open {
            self.render_eq_modal(ctx, &telemetry);
        }
        if self.setup_guide_open {
            self.render_setup_guide_modal(ctx, &inventory);
        }
        if self.renaming.is_some() {
            self.render_rename_modal(ctx);
        }
        if self.scene_popup_open {
            self.render_scene_modal(ctx);
        }

        // Push updated DSP config cleanly to the audio core thread
        if self.dirty_audio {
            self.engine
                .send(EngineCommand::UpdateConfig(Box::new(self.config.clone())));
            self.dirty_audio = false;
        }

        // Debounced config auto-save
        if self.needs_save && (now - self.last_save_time) > 1.0 {
            let _ = save_config(&self.config_path, &self.config);
            self.last_save_time = now;
            self.needs_save = false;
        }
    }
}

impl MixxyVoxApp {
    fn render_top_bar(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        telemetry: &AudioTelemetry,
        inv: &DeviceInventory,
        now: f64,
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            draw_brand_badge(ui);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("MIXXYVOX")
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new("5.1")
                            .size(12.0)
                            .strong()
                            .color(ACCENT_CYAN),
                    );
                });
                ui.label(
                    RichText::new("WASAPI + AC-3 TOSLINK")
                        .size(8.5)
                        .color(TEXT_MUTED),
                );
            });

            ui.separator();

            // 1-Click Auto-Setup
            let auto_btn = egui::Button::new(
                RichText::new("Auto-Setup")
                    .size(10.5)
                    .strong()
                    .color(BG_OBSIDIAN),
            )
            .fill(ACCENT_CYAN)
            .corner_radius(CornerRadius::same(6));
            if ui
                .add(auto_btn)
                .on_hover_text("Auto-bind Virtual 5.1 bridge -> Bus A1 (AC-3 5.1 640k Exclusive)")
                .clicked()
            {
                self.run_auto_toslink_setup(ctx, inv);
            }

            // 5.1 Speaker Test Sweep
            let sweep_on = self.sweep_strip_id.is_some();
            let sweep_btn = egui::Button::new(
                RichText::new(if sweep_on { "Stop Test" } else { "5.1 Test" })
                    .size(10.5)
                    .color(if sweep_on { BG_OBSIDIAN } else { ACCENT_AMBER }),
            )
            .fill(if sweep_on { ACCENT_AMBER } else { BG_CARD_ALT })
            .stroke(Stroke::new(1.0_f32, ACCENT_AMBER))
            .corner_radius(CornerRadius::same(6));
            if ui
                .add(sweep_btn)
                .on_hover_text("Cycle discrete test tones: FL -> C -> FR -> RR -> RL -> LFE")
                .clicked()
            {
                self.toggle_51_speaker_sweep(ctx);
            }

            // Per-App Mixer Sub-Window Launcher
            let app_count = telemetry.active_app_sessions.len();
            let apps_lbl = if app_count > 0 {
                format!("Apps ({app_count})")
            } else {
                "Apps".to_string()
            };
            if pill_toggle(
                ui,
                &apps_lbl,
                self.app_mixer_open,
                ACCENT_VIOLET,
                Vec2::new(66.0, 23.0),
                false,
            )
            .on_hover_text(
                "Open Per-App Audio Mixer (individual Volume, Pan, Mute & Independent Output Bus Routing)",
            )
            .clicked()
            {
                self.app_mixer_open = !self.app_mixer_open;
            }

            // Windows Virtual Devices Manager Sub-Window Launcher
            let active_virt_devs = inv.virtual_endpoints.iter().filter(|e| e.enabled).count();
            let vdev_lbl = format!("Virtual Devs ({active_virt_devs})");
            if pill_toggle(
                ui,
                &vdev_lbl,
                self.virtual_devices_open,
                ACCENT_EMERALD,
                Vec2::new(98.0, 23.0),
                false,
            )
            .on_hover_text(
                "Control how many Windows 5.1 virtual audio devices exist, which ones are enabled, and their names",
            )
            .clicked()
            {
                self.virtual_devices_open = !self.virtual_devices_open;
                if self.virtual_devices_open {
                    self.sync_virtual_drafts_from_inventory(inv);
                }
            }

            // Integrated Cassette Recorder & Player Sub-Window Launcher (ONLY shown when triggered!)
            let is_rec = telemetry.recorder.record_state == RecordState::Recording;
            let is_play = telemetry.recorder.transport == TransportState::Playing;
            let rec_lbl = if is_rec {
                "Recorder (REC)"
            } else if is_play {
                "Recorder (PLAY)"
            } else {
                "Recorder"
            };
            let rec_col = if is_rec {
                ACCENT_ROSE
            } else if is_play {
                ACCENT_EMERALD
            } else {
                ACCENT_SKY
            };
            if pill_toggle(
                ui,
                rec_lbl,
                self.recorder_window_open || is_rec || is_play,
                rec_col,
                Vec2::new(if is_rec || is_play { 94.0 } else { 66.0 }, 23.0),
                false,
            )
            .on_hover_text("Launch integrated Studio Cassette Recorder & 5.1 Player sub-window")
            .clicked()
            {
                self.recorder_window_open = !self.recorder_window_open;
            }

            // Auto-Reconnect toggle (solves HDMI Beamer / TOSLINK power-cycle renegotiation!)
            let auto_lbl = if self.config.auto_restart_audio {
                "Auto-Reconnect: ON"
            } else {
                "Auto-Reconnect: OFF"
            };
            if pill_toggle(
                ui,
                auto_lbl,
                self.config.auto_restart_audio,
                ACCENT_EMERALD,
                Vec2::new(118.0, 23.0),
                false,
            )
            .on_hover_text(
                "Automatically detect dropped HDMI/Beamer/TOSLINK/USB devices and reconnect audio when they power back on",
            )
            .clicked()
            {
                self.config.auto_restart_audio = !self.config.auto_restart_audio;
                self.mark_dirty();
                let st = if self.config.auto_restart_audio {
                    "Auto-Reconnect enabled (recovers automatically after beamer/HDMI power cycles)"
                } else {
                    "Auto-Reconnect disabled (dropped devices stay highlighted in red until manual restart)"
                };
                self.show_toast(ctx, st);
            }

            // Right side controls
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button(RichText::new("Settings").size(10.5), |ui| {
                    ui.label(
                        RichText::new("SYSTEM & STARTUP")
                            .size(9.5)
                            .strong()
                            .color(ACCENT_CYAN),
                    );
                    let mut start_win = self.config.start_with_windows;
                    if ui
                        .checkbox(&mut start_win, "Start with Windows (Boot Auto-Start)")
                        .on_hover_text(
                            "Adds MixxyVox Banana to your Windows Startup (HKCU\\...\\Run). Starts directly in the tray when 'Keep in System Tray' is also enabled.",
                        )
                        .changed()
                    {
                        match set_autostart_enabled(start_win, self.config.keep_in_tray_on_close) {
                            Ok(()) => {
                                self.config.start_with_windows = start_win;
                                self.mark_dirty();
                                self.show_toast(
                                    ctx,
                                    if start_win {
                                        "Enabled Start with Windows (auto-launches on sign-in)"
                                    } else {
                                        "Disabled Start with Windows"
                                    },
                                );
                            }
                            Err(e) => {
                                self.show_toast(ctx, format!("Startup setting failed: {e}"));
                            }
                        }
                    }

                    let mut keep_tray = self.config.keep_in_tray_on_close;
                    if ui
                        .checkbox(&mut keep_tray, "Keep in System Tray on Close (Task Icon)")
                        .on_hover_text(
                            "Closing the window hides MixxyVox to the taskbar notification area so 5.1 -> AC-3 audio keeps running in the background. Right-click the tray icon to quit.",
                        )
                        .changed()
                    {
                        self.config.keep_in_tray_on_close = keep_tray;
                        if self.config.start_with_windows {
                            let _ = set_autostart_enabled(true, keep_tray);
                        }
                        self.mark_dirty();
                        self.show_toast(
                            ctx,
                            if keep_tray {
                                "Close button now minimizes MixxyVox to System Tray (audio stays active)"
                            } else {
                                "Close button will now exit MixxyVox normally"
                            },
                        );
                    }

                    ui.separator();
                    ui.label(
                        RichText::new("AUDIO BUFFER / STABILITY")
                            .size(9.5)
                            .strong()
                            .color(ACCENT_EMERALD),
                    );
                    for prof in AudioBufferProfile::ALL {
                        let sel = self.config.buffer_profile == prof;
                        if ui.selectable_label(sel, prof.label()).clicked() {
                            self.config.buffer_profile = prof;
                            self.mark_dirty();
                            self.show_toast(
                                ctx,
                                format!("Buffer profile set to {}", prof.label()),
                            );
                        }
                    }

                    ui.separator();
                    if ui.button("5.1 TOSLINK Setup Guide").clicked() {
                        self.setup_guide_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Open Windows Sound (mmsys.cpl)").clicked() {
                        let _ = std::process::Command::new("control")
                            .arg("mmsys.cpl,,0")
                            .spawn();
                        ui.close_menu();
                    }
                    ui.separator();
                    let lock_txt = if self.config.gui_locked {
                        "Unlock Controls"
                    } else {
                        "Lock Controls"
                    };
                    if ui.button(lock_txt).clicked() {
                        self.config.gui_locked = !self.config.gui_locked;
                        self.mark_dirty();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Save Preset (.json)...").clicked() {
                        ui.close_menu();
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("MixxyVox Preset", &["json"])
                            .set_file_name("mixxyvox-51-preset.json")
                            .save_file()
                        {
                            if let Ok(json) = serde_json::to_string_pretty(&self.config) {
                                let _ = std::fs::write(&path, json);
                                self.show_toast(ctx, format!("Saved preset: {}", path.display()));
                            }
                        }
                    }
                    if ui.button("Load Preset (.json)...").clicked() {
                        ui.close_menu();
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("MixxyVox Preset", &["json"])
                            .pick_file()
                        {
                            if let Ok(text) = std::fs::read_to_string(&path) {
                                if let Ok(mut loaded) = serde_json::from_str::<MixerConfig>(&text) {
                                    loaded.normalize();
                                    self.config = loaded;
                                    self.ensure_valid_selections();
                                    self.mark_dirty();
                                    self.engine.send(EngineCommand::RestartEngine);
                                    self.show_toast(ctx, "Loaded preset & restarted streams");
                                }
                            }
                        }
                    }
                    ui.separator();
                    if ui.button("Save Current as Scene...").clicked() {
                        ui.close_menu();
                        self.new_scene_name.clear();
                        self.scene_popup_open = true;
                    }
                    if !self.config.saved_scenes.is_empty() {
                        ui.separator();
                        ui.label(RichText::new("Recall Scene:").size(10.0).color(TEXT_MUTED));
                        let names: Vec<String> = self.config.saved_scenes.keys().cloned().collect();
                        for name in names {
                            if ui.button(&name).clicked() {
                                if let Some(sc) = self.config.saved_scenes.get(&name).cloned() {
                                    self.config.apply_scene(&sc);
                                    self.ensure_valid_selections();
                                    self.mark_dirty();
                                    self.engine.send(EngineCommand::RestartEngine);
                                    self.show_toast(ctx, format!("Recalled scene '{name}'"));
                                }
                                ui.close_menu();
                            }
                        }
                    }
                    ui.separator();
                    if ui.button("Reset All Faders & DSP").clicked() {
                        for s in &mut self.config.hw_strips {
                            s.reset_processing();
                        }
                        for s in &mut self.config.virt_strips {
                            s.reset_processing();
                        }
                        for b in &mut self.config.buses {
                            b.gain_db = 0.0;
                            b.mute = false;
                            b.eq_enabled = false;
                            b.clear_channel_filters();
                        }
                        self.mark_dirty();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .button(RichText::new("Quit Completely").strong().color(ACCENT_ROSE))
                        .on_hover_text("Shut down audio engine, remove tray icon, and exit MixxyVox")
                        .clicked()
                    {
                        self.tray
                            .force_quit
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        let _ = save_config(&self.config_path, &self.config);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        ui.close_menu();
                    }
                });

                if ui
                    .button(RichText::new("Restart Audio").size(10.5))
                    .clicked()
                {
                    self.engine.send(EngineCommand::RestartEngine);
                    self.show_toast(ctx, "Restarted WASAPI 5.1 + AC-3 audio engine");
                }

                // Pulsing RED alert pill whenever ANY audio device has dropped!
                if telemetry.any_device_dropped {
                    let pulse = ((now * 4.0).sin() * 0.5 + 0.5) as f32;
                    let fill = Color32::from_rgba_unmultiplied(
                        244,
                        63,
                        94,
                        (140.0 + pulse * 100.0) as u8,
                    );
                    let drop_btn = egui::Button::new(
                        RichText::new("DEVICE DROPPED")
                            .size(10.0)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(fill)
                    .stroke(Stroke::new(1.2_f32, ACCENT_RED))
                    .corner_radius(CornerRadius::same(10));
                    if ui
                        .add(drop_btn)
                        .on_hover_text(
                            "An audio device disconnected or stalled (e.g. beamer power cycle). Click to restart audio immediately.",
                        )
                        .clicked()
                    {
                        self.engine.send(EngineCommand::RestartEngine);
                        self.show_toast(ctx, "Reconnecting dropped audio devices...");
                    }
                } else if telemetry
                    .bus_info
                    .values()
                    .any(|b| b.negotiated_mode.contains("AC-3") && !b.device_dropped)
                {
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(56, 189, 248, 28))
                        .stroke(Stroke::new(1.0_f32, ACCENT_SKY))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("DOLBY 5.1 LIVE")
                                    .size(9.5)
                                    .strong()
                                    .color(ACCENT_SKY),
                            );
                        });
                }
            });
        });
    }

    // ============================================================================================
    // PANEL 1: HARDWARE INPUTS (SCROLLABLE LEFT TAB RAIL + ACTIVE STRIP)
    // ============================================================================================
    fn render_hw_section(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        size: Vec2,
        telemetry: &AudioTelemetry,
        inv: &DeviceInventory,
        now: f64,
    ) {
        let rail_w = 112.0;
        let card_w = (size.x - rail_w - 6.0).max(200.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            // Left Scrollable Tab Rail for Hardware Inputs
            let mut add_clicked = false;
            let mut remove_id: Option<u64> = None;
            let mut rename_id: Option<(u64, String)> = None;

            Frame::new()
                .fill(BG_WELL)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(5))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(rail_w - 12.0);
                        ui.set_min_height(size.y - 12.0);
                        ui.set_max_height(size.y - 12.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("HW IN ({})", self.config.hw_strips.len()))
                                    .size(9.5)
                                    .strong()
                                    .color(ACCENT_CYAN),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.config.gui_locked
                                    && ui
                                        .small_button(
                                            RichText::new("+").strong().color(ACCENT_CYAN),
                                        )
                                        .on_hover_text("Add a new Hardware Input strip")
                                        .clicked()
                                {
                                    add_clicked = true;
                                }
                            });
                        });
                        ui.separator();

                        ScrollArea::vertical()
                            .id_salt("hw_tabs_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let items: Vec<(u64, String, bool, bool)> = self
                                    .config
                                    .hw_strips
                                    .iter()
                                    .map(|s| (s.id, s.label.clone(), s.mute, s.solo))
                                    .collect();
                                for (id, label, muted, solo) in items {
                                    let selected = self.selected_hw_id == Some(id);
                                    let meter = telemetry
                                        .strip_meters
                                        .get(&id)
                                        .copied()
                                        .unwrap_or_default();
                                    let info = telemetry
                                        .strip_info
                                        .get(&id)
                                        .cloned()
                                        .unwrap_or_default();
                                    let (clicked, del_clicked, ren_clicked) = draw_channel_tab(
                                        ui,
                                        &label,
                                        if info.device_dropped {
                                            "DROPPED"
                                        } else if !info.format_tag.is_empty() {
                                            &info.format_tag
                                        } else {
                                            "Idle"
                                        },
                                        selected,
                                        ACCENT_CYAN,
                                        meter.max_peak_db(),
                                        info.device_dropped,
                                        muted,
                                        solo,
                                        !self.config.gui_locked,
                                        now,
                                    );
                                    if clicked {
                                        self.selected_hw_id = Some(id);
                                    }
                                    if del_clicked {
                                        remove_id = Some(id);
                                    }
                                    if ren_clicked {
                                        rename_id = Some((id, label));
                                    }
                                }
                            });
                    });
                });

            if add_clicked {
                let new_id = self.config.add_hw_strip();
                self.selected_hw_id = Some(new_id);
                self.mark_dirty();
            }
            if let Some(id) = remove_id {
                self.config.remove_hw_strip(id);
                self.ensure_valid_selections();
                self.mark_dirty();
            }
            if let Some((id, lbl)) = rename_id {
                self.renaming = Some((RenameTarget::HwStrip(id), lbl));
            }

            // Active Hardware Strip Detail Card
            if let Some(sel_id) = self.selected_hw_id {
                if let Some(pos) = self.config.hw_strips.iter().position(|s| s.id == sel_id) {
                    self.render_hw_strip_card(
                        ui,
                        ctx,
                        pos,
                        Vec2::new(card_w, size.y),
                        telemetry,
                        inv,
                        now,
                    );
                }
            } else {
                render_empty_panel_card(
                    ui,
                    Vec2::new(card_w, size.y),
                    ACCENT_CYAN,
                    "No Hardware Inputs",
                    "Click '+' in the HW IN rail to add a microphone or line input.",
                );
            }
        });
    }

    fn render_hw_strip_card(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        idx: usize,
        size: Vec2,
        telemetry: &AudioTelemetry,
        inv: &DeviceInventory,
        now: f64,
    ) {
        let locked = self.config.gui_locked;
        let strip_id = self.config.hw_strips[idx].id;
        let meter = telemetry
            .strip_meters
            .get(&strip_id)
            .copied()
            .unwrap_or_default();
        let info = telemetry
            .strip_info
            .get(&strip_id)
            .cloned()
            .unwrap_or_default();

        let border_col = if info.device_dropped {
            pulse_red(now)
        } else {
            BORDER_SUBTLE
        };

        let inner_w = (size.x - 16.0).max(180.0);
        let inner_h = (size.y - 16.0).max(400.0);

        Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(
                if info.device_dropped { 1.6_f32 } else { 1.0_f32 },
                border_col,
            ))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    ui.set_min_height(inner_h);
                    ui.set_max_width(inner_w);

                    let (bar_rect, _) =
                        ui.allocate_exact_size(Vec2::new(inner_w, 3.0), Sense::hover());
                    ui.painter().rect_filled(
                        bar_rect,
                        CornerRadius::same(2),
                        if info.device_dropped {
                            ACCENT_ROSE
                        } else {
                            ACCENT_CYAN
                        },
                    );

                    // Line 1: Clean Title (no overlapping badge!)
                    let lbl = self.config.hw_strips[idx].label.clone();
                    let title_resp = ui.label(
                        RichText::new(truncate_str(&lbl, 28))
                            .size(13.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    title_resp.context_menu(|ui| {
                        if ui.button("Rename Strip...").clicked() {
                            self.renaming = Some((RenameTarget::HwStrip(strip_id), lbl.clone()));
                            ui.close_menu();
                        }
                        if ui.button("Copy Strip Settings").clicked() {
                            self.hw_clipboard = Some(self.config.hw_strips[idx].clone());
                            ui.close_menu();
                        }
                        if let Some(clip) = self.hw_clipboard.clone() {
                            if ui.button("Paste Strip Settings").clicked() {
                                let dst = &mut self.config.hw_strips[idx];
                                dst.intellipan_mode = clip.intellipan_mode;
                                dst.pan_x = clip.pan_x;
                                dst.pan_y = clip.pan_y;
                                dst.comp = clip.comp;
                                dst.gate = clip.gate;
                                dst.mono = clip.mono;
                                dst.gain_db = clip.gain_db;
                                dst.limiter_db = clip.limiter_db;
                                self.mark_dirty();
                                ui.close_menu();
                            }
                        }
                        if ui.button("Reset Strip").clicked() {
                            self.config.hw_strips[idx].reset_processing();
                            self.mark_dirty();
                            ui.close_menu();
                        }
                    });

                    // Line 2: Dedicated Status Badge Row (never overlaps title!)
                    render_strip_status_row(ui, &info, ACCENT_CYAN);

                    ui.add_space(3.0);

                    // Source Dropdown
                    self.render_input_selector(ui, strip_id, false, inv);

                    ui.add_space(5.0);

                    // IntelliPan 2D XY Pad
                    let ip_mode = self.config.hw_strips[idx].intellipan_mode;
                    let (xy_changed, xy_resp) = {
                        let st = &mut self.config.hw_strips[idx];
                        xy_studio_pad(
                            ui,
                            &mut st.pan_x,
                            &mut st.pan_y,
                            Vec2::new(inner_w, 86.0),
                            ACCENT_CYAN,
                            ip_mode.label(),
                            intellipan_corners(ip_mode),
                            locked,
                        )
                    };
                    if xy_changed {
                        self.mark_dirty();
                    }
                    if xy_resp.secondary_clicked() && !locked {
                        self.config.hw_strips[idx].intellipan_mode = ip_mode.next();
                        self.mark_dirty();
                    }
                    xy_resp.on_hover_text(
                        "IntelliPan 2D Pad: Drag to shape | Double-click: Reset | Right-click: Color -> 3D Pos -> Mod",
                    );

                    ui.add_space(5.0);

                    // COMP & GATE Knobs
                    ui.horizontal(|ui| {
                        ui.columns(2, |cols| {
                            cols[0].vertical_centered(|ui| {
                                if studio_knob(
                                    ui,
                                    &mut self.config.hw_strips[idx].comp,
                                    0.0,
                                    10.0,
                                    0.0,
                                    "COMP",
                                    "",
                                    ACCENT_CYAN,
                                    false,
                                    locked,
                                    38.0,
                                ) {
                                    self.mark_dirty();
                                }
                                if meter.comp_gr_db > 0.3 {
                                    ui.label(
                                        RichText::new(format!("-{:.1} dB", meter.comp_gr_db))
                                            .monospace()
                                            .size(8.5)
                                            .color(ACCENT_AMBER),
                                    );
                                }
                            });
                            cols[1].vertical_centered(|ui| {
                                if studio_knob(
                                    ui,
                                    &mut self.config.hw_strips[idx].gate,
                                    0.0,
                                    10.0,
                                    0.0,
                                    "GATE",
                                    "",
                                    ACCENT_AMBER,
                                    false,
                                    locked,
                                    38.0,
                                ) {
                                    self.mark_dirty();
                                }
                                if self.config.hw_strips[idx].gate > 0.05 {
                                    let (txt, col) = if meter.gate_open {
                                        ("OPEN", ACCENT_EMERALD)
                                    } else {
                                        ("SHUT", ACCENT_ROSE)
                                    };
                                    ui.label(RichText::new(txt).monospace().size(8.5).color(col));
                                }
                            });
                        });
                    });

                    ui.add_space(5.0);

                    // Dynamic Output Bus Routing Pills
                    let buses_meta: Vec<(u64, String)> = self
                        .config
                        .buses
                        .iter()
                        .map(|b| (b.id, b.name.clone()))
                        .collect();
                    if render_dynamic_route_grid(
                        ui,
                        &buses_meta,
                        &mut self.config.hw_strips[idx].routed_bus_ids,
                        locked,
                    ) {
                        self.mark_dirty();
                    }

                    ui.add_space(4.0);

                    // MONO / SOLO / MUTE
                    let mut util_dirty = false;
                    ui.horizontal(|ui| {
                        let bw = ((inner_w - 8.0) / 3.0).floor().max(42.0);
                        let st = &mut self.config.hw_strips[idx];
                        if pill_toggle(ui, "MONO", st.mono, ACCENT_CYAN, Vec2::new(bw, 21.0), locked)
                            .clicked()
                            && !locked
                        {
                            st.mono = !st.mono;
                            util_dirty = true;
                        }
                        if pill_toggle(
                            ui,
                            "SOLO",
                            st.solo,
                            ACCENT_YELLOW,
                            Vec2::new(bw, 21.0),
                            locked,
                        )
                        .clicked()
                            && !locked
                        {
                            st.solo = !st.solo;
                            util_dirty = true;
                        }
                        if pill_toggle(ui, "MUTE", st.mute, ACCENT_ROSE, Vec2::new(bw, 21.0), locked)
                            .clicked()
                            && !locked
                        {
                            st.mute = !st.mute;
                            util_dirty = true;
                        }
                    });
                    if util_dirty {
                        self.mark_dirty();
                    }

                    ui.add_space(6.0);

                    // Tall Studio Fader + Dual LED Meter + Brickwall Limiter
                    let fader_h = (ui.available_height() - 24.0).clamp(130.0, 290.0);
                    ui.horizontal(|ui| {
                        ui.add_space(((inner_w - 82.0) * 0.5).max(8.0));
                        if studio_fader(
                            ui,
                            &mut self.config.hw_strips[idx].gain_db,
                            fader_h,
                            ACCENT_CYAN,
                            locked,
                        ) {
                            self.mark_dirty();
                        }
                        ui.add_space(10.0);
                        if vu_meter(
                            ui,
                            &meter,
                            false,
                            fader_h,
                            Some(&mut self.config.hw_strips[idx].limiter_db),
                            locked,
                        ) {
                            self.mark_dirty();
                        }
                    });

                    ui.vertical_centered(|ui| {
                        let g = self.config.hw_strips[idx].gain_db;
                        let txt = if g <= -59.5 {
                            "-inf dB".to_string()
                        } else {
                            format!("{:+.1} dB", g)
                        };
                        ui.label(
                            RichText::new(txt)
                                .monospace()
                                .size(11.0)
                                .strong()
                                .color(if g > 0.05 { ACCENT_AMBER } else { TEXT_PRIMARY }),
                        );
                    });

                    let _ = ctx;
                });
            });
    }

    // ============================================================================================
    // PANEL 2: VIRTUAL 5.1 INPUTS (SCROLLABLE LEFT TAB RAIL + ACTIVE STRIP)
    // ============================================================================================
    fn render_virt_section(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        size: Vec2,
        telemetry: &AudioTelemetry,
        inv: &DeviceInventory,
        now: f64,
    ) {
        let rail_w = 116.0;
        let card_w = (size.x - rail_w - 6.0).max(210.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            let mut add_clicked = false;
            let mut remove_id: Option<u64> = None;
            let mut rename_id: Option<(u64, String)> = None;

            Frame::new()
                .fill(BG_WELL)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(5))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(rail_w - 12.0);
                        ui.set_min_height(size.y - 12.0);
                        ui.set_max_height(size.y - 12.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "VIRT IN ({})",
                                    self.config.virt_strips.len()
                                ))
                                .size(9.5)
                                .strong()
                                .color(ACCENT_VIOLET),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.config.gui_locked
                                    && ui
                                        .small_button(
                                            RichText::new("+").strong().color(ACCENT_VIOLET),
                                        )
                                        .on_hover_text("Add a new Virtual 5.1 Input strip")
                                        .clicked()
                                {
                                    add_clicked = true;
                                }
                            });
                        });
                        ui.separator();

                        ScrollArea::vertical()
                            .id_salt("virt_tabs_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let items: Vec<(u64, String, bool, bool)> = self
                                    .config
                                    .virt_strips
                                    .iter()
                                    .map(|s| (s.id, s.label.clone(), s.mute, s.solo))
                                    .collect();
                                for (id, label, muted, solo) in items {
                                    let selected = self.selected_virt_id == Some(id);
                                    let meter = telemetry
                                        .strip_meters
                                        .get(&id)
                                        .copied()
                                        .unwrap_or_default();
                                    let info = telemetry
                                        .strip_info
                                        .get(&id)
                                        .cloned()
                                        .unwrap_or_default();
                                    let (clicked, del_clicked, ren_clicked) = draw_channel_tab(
                                        ui,
                                        &label,
                                        if info.device_dropped {
                                            "DROPPED"
                                        } else if !info.format_tag.is_empty() {
                                            &info.format_tag
                                        } else {
                                            "Idle"
                                        },
                                        selected,
                                        ACCENT_VIOLET,
                                        meter.max_peak_db(),
                                        info.device_dropped,
                                        muted,
                                        solo,
                                        !self.config.gui_locked,
                                        now,
                                    );
                                    if clicked {
                                        self.selected_virt_id = Some(id);
                                    }
                                    if del_clicked {
                                        remove_id = Some(id);
                                    }
                                    if ren_clicked {
                                        rename_id = Some((id, label));
                                    }
                                }
                            });
                    });
                });

            if add_clicked {
                let new_id = self.config.add_virt_strip();
                self.selected_virt_id = Some(new_id);
                self.mark_dirty();
            }
            if let Some(id) = remove_id {
                self.config.remove_virt_strip(id);
                self.ensure_valid_selections();
                self.mark_dirty();
            }
            if let Some((id, lbl)) = rename_id {
                self.renaming = Some((RenameTarget::VirtStrip(id), lbl));
            }

            if let Some(sel_id) = self.selected_virt_id {
                if let Some(pos) = self.config.virt_strips.iter().position(|s| s.id == sel_id) {
                    self.render_virt_strip_card(
                        ui,
                        ctx,
                        pos,
                        Vec2::new(card_w, size.y),
                        telemetry,
                        inv,
                        now,
                    );
                }
            } else {
                render_empty_panel_card(
                    ui,
                    Vec2::new(card_w, size.y),
                    ACCENT_VIOLET,
                    "No Virtual 5.1 Inputs",
                    "Click '+' in the VIRT IN rail to add a virtual 5.1 bridge or per-app strip.",
                );
            }
        });
    }

    fn render_virt_strip_card(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        v_idx: usize,
        size: Vec2,
        telemetry: &AudioTelemetry,
        inv: &DeviceInventory,
        now: f64,
    ) {
        let locked = self.config.gui_locked;
        let strip_id = self.config.virt_strips[v_idx].id;
        let meter = telemetry
            .strip_meters
            .get(&strip_id)
            .copied()
            .unwrap_or_default();
        let info = telemetry
            .strip_info
            .get(&strip_id)
            .cloned()
            .unwrap_or_default();

        let border_col = if info.device_dropped {
            pulse_red(now)
        } else {
            BORDER_SUBTLE
        };

        let inner_w = (size.x - 16.0).max(190.0);
        let inner_h = (size.y - 16.0).max(400.0);

        Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(
                if info.device_dropped { 1.6_f32 } else { 1.0_f32 },
                border_col,
            ))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    ui.set_min_height(inner_h);
                    ui.set_max_width(inner_w);

                    let (bar_rect, _) =
                        ui.allocate_exact_size(Vec2::new(inner_w, 3.0), Sense::hover());
                    ui.painter().rect_filled(
                        bar_rect,
                        CornerRadius::same(2),
                        if info.device_dropped {
                            ACCENT_ROSE
                        } else {
                            ACCENT_VIOLET
                        },
                    );

                    // Line 1: Clean Title on its own dedicated row (ZERO overdraw with format badge!)
                    let lbl = self.config.virt_strips[v_idx].label.clone();
                    let title_resp = ui.label(
                        RichText::new(truncate_str(&lbl, 28))
                            .size(13.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    title_resp.context_menu(|ui| {
                        if ui.button("Rename Strip...").clicked() {
                            self.renaming = Some((RenameTarget::VirtStrip(strip_id), lbl.clone()));
                            ui.close_menu();
                        }
                        if ui.button("Copy Strip Settings").clicked() {
                            self.virt_clipboard = Some(self.config.virt_strips[v_idx].clone());
                            ui.close_menu();
                        }
                        if let Some(clip) = self.virt_clipboard.clone() {
                            if ui.button("Paste Strip Settings").clicked() {
                                let dst = &mut self.config.virt_strips[v_idx];
                                dst.eq_bass_db = clip.eq_bass_db;
                                dst.eq_mid_db = clip.eq_mid_db;
                                dst.eq_treble_db = clip.eq_treble_db;
                                dst.pan_x = clip.pan_x;
                                dst.pan_y = clip.pan_y;
                                dst.mid_cut = clip.mid_cut;
                                dst.karaoke = clip.karaoke;
                                dst.gain_db = clip.gain_db;
                                dst.limiter_db = clip.limiter_db;
                                self.mark_dirty();
                                ui.close_menu();
                            }
                        }
                        if ui.button("Reset Strip").clicked() {
                            self.config.virt_strips[v_idx].reset_processing();
                            self.mark_dirty();
                            ui.close_menu();
                        }
                    });

                    // Line 2: Dedicated Status Badge + Quick "Apps (N)" Launcher on its own clean row!
                    ui.horizontal(|ui| {
                        render_strip_status_pill(ui, &info, ACCENT_VIOLET);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let app_n = telemetry.active_app_sessions.len();
                            let btn_lbl = format!("Apps ({app_n})");
                            if pill_toggle(
                                ui,
                                &btn_lbl,
                                self.app_mixer_open,
                                ACCENT_VIOLET,
                                Vec2::new(66.0, 17.0),
                                false,
                            )
                            .on_hover_text(
                                "Open individual App Audio Controls (volume, pan & independent output routing)",
                            )
                            .clicked()
                            {
                                self.app_mixer_open = true;
                            }
                        });
                    });

                    ui.add_space(3.0);

                    // Source Dropdown
                    self.render_input_selector(ui, strip_id, true, inv);

                    ui.add_space(5.0);

                    // 3-Band EQ Knobs (BASS / MID / TREB)
                    ui.horizontal(|ui| {
                        ui.columns(3, |cols| {
                            cols[0].vertical_centered(|ui| {
                                if studio_knob(
                                    ui,
                                    &mut self.config.virt_strips[v_idx].eq_bass_db,
                                    -12.0,
                                    12.0,
                                    0.0,
                                    "BASS",
                                    "",
                                    ACCENT_VIOLET,
                                    true,
                                    locked,
                                    34.0,
                                ) {
                                    self.mark_dirty();
                                }
                            });
                            cols[1].vertical_centered(|ui| {
                                if studio_knob(
                                    ui,
                                    &mut self.config.virt_strips[v_idx].eq_mid_db,
                                    -12.0,
                                    12.0,
                                    0.0,
                                    "MID",
                                    "",
                                    ACCENT_VIOLET,
                                    true,
                                    locked,
                                    34.0,
                                ) {
                                    self.mark_dirty();
                                }
                            });
                            cols[2].vertical_centered(|ui| {
                                if studio_knob(
                                    ui,
                                    &mut self.config.virt_strips[v_idx].eq_treble_db,
                                    -12.0,
                                    12.0,
                                    0.0,
                                    "TREB",
                                    "",
                                    ACCENT_VIOLET,
                                    true,
                                    locked,
                                    34.0,
                                ) {
                                    self.mark_dirty();
                                }
                            });
                        });
                    });

                    ui.add_space(5.0);

                    // 5.1 Surround Panpot 2D XY Pad
                    let (pan_changed, pan_resp) = {
                        let st = &mut self.config.virt_strips[v_idx];
                        xy_studio_pad(
                            ui,
                            &mut st.pan_x,
                            &mut st.pan_y,
                            Vec2::new(inner_w, 82.0),
                            ACCENT_VIOLET,
                            "5.1 PANPOT",
                            ["FL", "FR", "RL", "RR"],
                            locked,
                        )
                    };
                    if pan_changed {
                        self.mark_dirty();
                    }
                    pan_resp.on_hover_text(
                        "5.1 Spatial Panpot: Drag to pan FL/FR/RL/RR (works for both 2.0 stereo & 5.1) | Double-click to center",
                    );

                    ui.add_space(5.0);

                    // Dynamic Output Bus Routing Pills
                    let buses_meta: Vec<(u64, String)> = self
                        .config
                        .buses
                        .iter()
                        .map(|b| (b.id, b.name.clone()))
                        .collect();
                    if render_dynamic_route_grid(
                        ui,
                        &buses_meta,
                        &mut self.config.virt_strips[v_idx].routed_bus_ids,
                        locked,
                    ) {
                        self.mark_dirty();
                    }

                    ui.add_space(4.0);

                    // M.C. / Karaoke / SOLO / MUTE
                    let mut v_util_dirty = false;
                    ui.horizontal(|ui| {
                        let bw = ((inner_w - 12.0) / 4.0).floor().max(34.0);
                        let st = &mut self.config.virt_strips[v_idx];
                        if pill_toggle(ui, "M.C", st.mid_cut, ACCENT_SKY, Vec2::new(bw, 21.0), locked)
                            .on_hover_text("Mute Center channel (5.1 dialog mute)")
                            .clicked()
                            && !locked
                        {
                            st.mid_cut = !st.mid_cut;
                            v_util_dirty = true;
                        }
                        let k_on = st.karaoke != KaraokeMode::Off;
                        if pill_toggle(
                            ui,
                            st.karaoke.label(),
                            k_on,
                            ACCENT_VIOLET,
                            Vec2::new(bw, 21.0),
                            locked,
                        )
                        .on_hover_text("Karaoke vocal cancellation (Off / K1 / K2)")
                        .clicked()
                            && !locked
                        {
                            st.karaoke = st.karaoke.next();
                            v_util_dirty = true;
                        }
                        if pill_toggle(
                            ui,
                            "SOLO",
                            st.solo,
                            ACCENT_YELLOW,
                            Vec2::new(bw, 21.0),
                            locked,
                        )
                        .clicked()
                            && !locked
                        {
                            st.solo = !st.solo;
                            v_util_dirty = true;
                        }
                        if pill_toggle(ui, "MUTE", st.mute, ACCENT_ROSE, Vec2::new(bw, 21.0), locked)
                            .clicked()
                            && !locked
                        {
                            st.mute = !st.mute;
                            v_util_dirty = true;
                        }
                    });
                    if v_util_dirty {
                        self.mark_dirty();
                    }

                    ui.add_space(6.0);

                    // Tall Precision Studio Fader + 6-Channel (L R C S l r) LED Meter + Limiter
                    let fader_h = (ui.available_height() - 24.0).clamp(130.0, 290.0);
                    ui.horizontal(|ui| {
                        ui.add_space(((inner_w - 94.0) * 0.5).max(8.0));
                        if studio_fader(
                            ui,
                            &mut self.config.virt_strips[v_idx].gain_db,
                            fader_h,
                            ACCENT_VIOLET,
                            locked,
                        ) {
                            self.mark_dirty();
                        }
                        ui.add_space(10.0);
                        if vu_meter(
                            ui,
                            &meter,
                            true,
                            fader_h,
                            Some(&mut self.config.virt_strips[v_idx].limiter_db),
                            locked,
                        ) {
                            self.mark_dirty();
                        }
                    });

                    ui.vertical_centered(|ui| {
                        let g = self.config.virt_strips[v_idx].gain_db;
                        let txt = if g <= -59.5 {
                            "-inf dB".to_string()
                        } else {
                            format!("{:+.1} dB", g)
                        };
                        ui.label(
                            RichText::new(txt)
                                .monospace()
                                .size(11.0)
                                .strong()
                                .color(if g > 0.05 { ACCENT_AMBER } else { TEXT_PRIMARY }),
                        );
                    });

                    let _ = ctx;
                });
            });
    }

    // ============================================================================================
    // PANEL 3: OUTPUT BUSES (SCROLLABLE LEFT TAB RAIL + ACTIVE OUTPUT BUS)
    // ============================================================================================
    fn render_bus_section(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        size: Vec2,
        telemetry: &AudioTelemetry,
        inv: &DeviceInventory,
        now: f64,
    ) {
        let rail_w = 118.0;
        let card_w = (size.x - rail_w - 6.0).max(220.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            let mut add_clicked = false;
            let mut remove_id: Option<u64> = None;
            let mut rename_id: Option<(u64, String)> = None;

            Frame::new()
                .fill(BG_WELL)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(5))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(rail_w - 12.0);
                        ui.set_min_height(size.y - 12.0);
                        ui.set_max_height(size.y - 12.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("OUTPUTS ({})", self.config.buses.len()))
                                    .size(9.5)
                                    .strong()
                                    .color(ACCENT_SKY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.config.gui_locked
                                    && ui
                                        .small_button(RichText::new("+").strong().color(ACCENT_SKY))
                                        .on_hover_text("Add a new Output Bus")
                                        .clicked()
                                {
                                    add_clicked = true;
                                }
                            });
                        });
                        ui.separator();

                        ScrollArea::vertical()
                            .id_salt("bus_tabs_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let can_delete =
                                    !self.config.gui_locked && self.config.buses.len() > 1;
                                let items: Vec<(u64, String, bool, bool, OutputStreamMode)> = self
                                    .config
                                    .buses
                                    .iter()
                                    .map(|b| {
                                        (
                                            b.id,
                                            b.name.clone(),
                                            b.mute,
                                            b.has_channel_filter(),
                                            b.stream_mode,
                                        )
                                    })
                                    .collect();
                                for (id, name, muted, has_filter, smode) in items {
                                    let selected = self.selected_bus_id == Some(id);
                                    let meter = telemetry
                                        .bus_meters
                                        .get(&id)
                                        .copied()
                                        .unwrap_or_default();
                                    let binfo = telemetry
                                        .bus_info
                                        .get(&id)
                                        .cloned()
                                        .unwrap_or_default();
                                    let sub = if binfo.device_dropped {
                                        if binfo.reconnecting {
                                            "RECONN..."
                                        } else {
                                            "DROPPED!"
                                        }
                                    } else if binfo.negotiated_mode.contains("AC-3") {
                                        "AC-3 5.1"
                                    } else if binfo.negotiated_mode != "Idle" {
                                        smode.short_label()
                                    } else {
                                        "Idle"
                                    };
                                    let (clicked, del_clicked, ren_clicked) = draw_channel_tab(
                                        ui,
                                        &name,
                                        sub,
                                        selected,
                                        ACCENT_SKY,
                                        meter.max_peak_db(),
                                        binfo.device_dropped,
                                        muted,
                                        has_filter,
                                        can_delete,
                                        now,
                                    );
                                    if clicked {
                                        self.selected_bus_id = Some(id);
                                    }
                                    if del_clicked {
                                        remove_id = Some(id);
                                    }
                                    if ren_clicked {
                                        rename_id = Some((id, name));
                                    }
                                }
                            });
                    });
                });

            if add_clicked {
                let new_id = self.config.add_bus();
                self.selected_bus_id = Some(new_id);
                self.mark_dirty();
            }
            if let Some(id) = remove_id {
                self.config.remove_bus(id);
                self.ensure_valid_selections();
                self.mark_dirty();
            }
            if let Some((id, lbl)) = rename_id {
                self.renaming = Some((RenameTarget::Bus(id), lbl));
            }

            if let Some(sel_id) = self.selected_bus_id {
                if let Some(pos) = self.config.buses.iter().position(|b| b.id == sel_id) {
                    self.render_bus_card(
                        ui,
                        ctx,
                        pos,
                        Vec2::new(card_w, size.y),
                        telemetry,
                        inv,
                        now,
                    );
                }
            }
        });
    }

    fn render_bus_card(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        b_idx: usize,
        size: Vec2,
        telemetry: &AudioTelemetry,
        inv: &DeviceInventory,
        now: f64,
    ) {
        let locked = self.config.gui_locked;
        let bus_id = self.config.buses[b_idx].id;
        let meter = telemetry
            .bus_meters
            .get(&bus_id)
            .copied()
            .unwrap_or_default();
        let binfo = telemetry
            .bus_info
            .get(&bus_id)
            .cloned()
            .unwrap_or_default();
        let auto_upmixing = telemetry
            .bus_auto_upmix_active
            .get(&bus_id)
            .copied()
            .unwrap_or(false);

        let dropped = binfo.device_dropped;
        let is_ac3 = binfo.negotiated_mode.contains("AC-3") && !dropped;
        let accent = if dropped {
            ACCENT_ROSE
        } else if is_ac3 {
            ACCENT_SKY
        } else {
            ACCENT_EMERALD
        };

        let inner_w = (size.x - 16.0).max(200.0);
        let inner_h = (size.y - 16.0).max(400.0);

        Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(
                if dropped { 2.0_f32 } else { 1.0_f32 },
                if dropped { pulse_red(now) } else { BORDER_SUBTLE },
            ))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    ui.set_min_height(inner_h);
                    ui.set_max_width(inner_w);

                    let (bar_rect, _) =
                        ui.allocate_exact_size(Vec2::new(inner_w, 3.0), Sense::hover());
                    ui.painter()
                        .rect_filled(bar_rect, CornerRadius::same(2), accent);

                    // Bus Title Row
                    let bus_name = self.config.buses[b_idx].name.clone();
                    ui.horizontal(|ui| {
                        let resp = ui.label(
                            RichText::new(format!("OUT {bus_name}"))
                                .size(13.5)
                                .strong()
                                .color(accent),
                        );
                        resp.context_menu(|ui| {
                            if ui.button("Rename Bus...").clicked() {
                                self.renaming = Some((RenameTarget::Bus(bus_id), bus_name.clone()));
                                ui.close_menu();
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let badge = if dropped {
                                if binfo.reconnecting {
                                    format!("RECONNECTING #{}", binfo.reconnect_attempts)
                                } else {
                                    "DEVICE DROPPED".to_string()
                                }
                            } else if is_ac3 {
                                format!(
                                    "AC-3 {:.1}ms (#{})",
                                    binfo.encode_time_ms, binfo.ac3_frames_encoded
                                )
                            } else {
                                binfo.negotiated_mode.clone()
                            };
                            ui.label(
                                RichText::new(badge)
                                    .monospace()
                                    .size(9.5)
                                    .strong()
                                    .color(if dropped {
                                        ACCENT_ROSE
                                    } else if is_ac3 {
                                        ACCENT_SKY
                                    } else {
                                        TEXT_SECONDARY
                                    }),
                            );
                        });
                    });

                    // Prominent RED Dropped Alert Banner when HDMI/Beamer/TOSLINK disconnects!
                    if dropped {
                        ui.add_space(3.0);
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(244, 63, 94, 42))
                            .stroke(Stroke::new(1.2_f32, pulse_red(now)))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(7, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(if self.config.auto_restart_audio {
                                                "DEVICE DROPPED — Auto-reconnecting..."
                                            } else {
                                                "DEVICE DROPPED — Sound stopped"
                                            })
                                            .size(10.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                        );
                                        if let Some(ref e) = binfo.error {
                                            ui.label(
                                                RichText::new(truncate_str(e, 46))
                                                    .size(8.5)
                                                    .color(Color32::from_rgb(254, 205, 211)),
                                            )
                                            .on_hover_text(e);
                                        }
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .button(
                                                RichText::new("Reconnect")
                                                    .size(9.5)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            )
                                            .clicked()
                                        {
                                            let tgt = self.config.buses[b_idx].target.clone();
                                            let m = self.config.buses[b_idx].stream_mode;
                                            self.engine.send(EngineCommand::RefreshDevices);
                                            self.engine
                                                .send(EngineCommand::SetBusTarget(bus_id, tgt, m));
                                            self.show_toast(
                                                ctx,
                                                format!("Reconnecting {bus_name}..."),
                                            );
                                        }
                                    });
                                });
                            });
                    }

                    ui.add_space(4.0);

                    // Hardware Render Device Selector + Stream Mode Selector
                    let cur_tgt = self.config.buses[b_idx].target.clone();
                    let cur_mode = self.config.buses[b_idx].stream_mode;
                    let mut new_tgt: Option<OutputTarget> = None;
                    let mut new_mode: Option<OutputStreamMode> = None;

                    let mic_missing = matches!(
                        &cur_tgt,
                        OutputTarget::VirtualMic { slot, .. }
                            if !inv.virtual_mics.iter().any(|m| m.slot == *slot)
                    );
                    let tgt_label = if mic_missing {
                        format!("{} [Not Found]", cur_tgt.display_name())
                    } else {
                        cur_tgt.display_name()
                    };
                    ComboBox::from_id_salt(("bus_tgt", bus_id))
                        .width(inner_w)
                        .selected_text(
                            RichText::new(truncate_str(&tgt_label, 34))
                                .size(10.0)
                                .color(if dropped || mic_missing {
                                    ACCENT_ROSE
                                } else if cur_tgt.is_connected() {
                                    TEXT_PRIMARY
                                } else {
                                    TEXT_MUTED
                                }),
                        )
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(matches!(cur_tgt, OutputTarget::None), "-- None --")
                                .clicked()
                            {
                                new_tgt = Some(OutputTarget::None);
                            }

                            ui.separator();
                            ui.label(
                                RichText::new("HARDWARE OUTPUTS (SPEAKERS / HEADSETS / TOSLINK)")
                                    .size(9.0)
                                    .strong()
                                    .color(ACCENT_SKY),
                            );
                            for dev in &inv.render_devices {
                                if dev.is_virtual {
                                    continue;
                                }
                                let badge = if dev.is_spdif_optical { " [AC-3 TOSLINK]" } else { "" };
                                let txt = format!("{}{badge}", dev.name);
                                let sel = matches!(&cur_tgt, OutputTarget::RenderDevice { id, .. } if id == &dev.id);
                                if ui.selectable_label(sel, txt).clicked() {
                                    new_tgt = Some(OutputTarget::RenderDevice {
                                        id: dev.id.clone(),
                                        name: dev.name.clone(),
                                    });
                                    if dev.is_spdif_optical {
                                        new_mode = Some(OutputStreamMode::ToslinkAc3_640k);
                                    } else if cur_mode.ac3_bitrate_kbps().is_some() {
                                        new_mode = Some(OutputStreamMode::PcmStereoShared);
                                    }
                                }
                            }

                            let any_virt = inv.render_devices.iter().any(|d| d.is_virtual);
                            if any_virt {
                                ui.separator();
                                ui.label(
                                    RichText::new("VIRTUAL / BRIDGE OUTPUTS")
                                        .size(9.0)
                                        .strong()
                                        .color(TEXT_MUTED),
                                );
                                for dev in &inv.render_devices {
                                    if !dev.is_virtual {
                                        continue;
                                    }
                                    let txt = format!("{} [Bridge]", dev.name);
                                    let sel = matches!(&cur_tgt, OutputTarget::RenderDevice { id, .. } if id == &dev.id);
                                    if ui.selectable_label(sel, txt).clicked() {
                                        new_tgt = Some(OutputTarget::RenderDevice {
                                            id: dev.id.clone(),
                                            name: dev.name.clone(),
                                        });
                                        if cur_mode.ac3_bitrate_kbps().is_some() {
                                            new_mode = Some(OutputStreamMode::PcmStereoShared);
                                        }
                                    }
                                }
                            }

                            ui.separator();
                            ui.label(
                                RichText::new("MIXXYVOX VIRTUAL INPUTS (WINDOWS MICS)")
                                    .size(9.0)
                                    .strong()
                                    .color(ACCENT_EMERALD),
                            );
                            if inv.mixxyvox_driver_installed {
                                for vm in &inv.virtual_mics {
                                    let sel = matches!(
                                        &cur_tgt,
                                        OutputTarget::VirtualMic { slot: s, .. } if *s == vm.slot
                                    );
                                    if ui
                                        .selectable_label(sel, format!("{} [Virtual Mic]", vm.name))
                                        .clicked()
                                    {
                                        new_tgt = Some(OutputTarget::VirtualMic {
                                            slot: vm.slot,
                                            name: vm.name.clone(),
                                        });
                                        if cur_mode.ac3_bitrate_kbps().is_some() {
                                            new_mode = Some(OutputStreamMode::PcmStereoShared);
                                        }
                                    }
                                }
                                ui.add_space(4.0);
                                if ui.button("+ Create New Virtual Input...").clicked() {
                                    self.new_virtual_mic_name =
                                        format!("MixxyVox Mic {}", inv.virtual_mics.len() + 1);
                                    self.create_mic_popup_bus_id = Some(bus_id);
                                }
                            } else if ui
                                .button("+ Install MixxyVox Virtual Mic Driver (Admin UAC)")
                                .clicked()
                            {
                                match launch_install_mixxyvox_driver() {
                                    Ok(log) => {
                                        self.engine.send(EngineCommand::RefreshDevices);
                                        let msg = if log.contains("REBOOT REQUIRED") {
                                            "Driver installed & Test Signing enabled — reboot Windows once to activate Virtual Mics."
                                        } else {
                                            "MixxyVox Virtual Mic Driver installed!"
                                        };
                                        self.show_toast(ctx, msg);
                                    }
                                    Err(e) => self.show_toast(ctx, e),
                                }
                            }
                        });

                    ComboBox::from_id_salt(("bus_stream_mode", bus_id))
                        .width(inner_w)
                        .selected_text(
                            RichText::new(cur_mode.long_label())
                                .size(9.5)
                                .color(if cur_mode.ac3_bitrate_kbps().is_some() {
                                    ACCENT_SKY
                                } else {
                                    TEXT_SECONDARY
                                }),
                        )
                        .show_ui(ui, |ui| {
                            for m in OutputStreamMode::ALL {
                                if ui.selectable_label(cur_mode == m, m.long_label()).clicked() {
                                    new_mode = Some(m);
                                }
                            }
                        });

                    if new_tgt.is_some() || new_mode.is_some() {
                        let t = new_tgt.unwrap_or(cur_tgt);
                        let m = new_mode.unwrap_or(cur_mode);
                        self.config.buses[b_idx].target = t.clone();
                        self.config.buses[b_idx].stream_mode = m;
                        self.engine.send(EngineCommand::SetBusTarget(bus_id, t, m));
                        self.mark_dirty();
                    }

                    ui.add_space(4.0);

                    // Bus Mix Mode (Auto 5.1 / Normal 5.1 / UpMix 5.1 / Repeat / etc.)
                    let mix_mode = self.config.buses[b_idx].mix_mode;
                    let (mode_lbl, mode_active, mode_color) = match mix_mode {
                        BusMixMode::Normal => ("Normal 5.1", false, ACCENT_VIOLET),
                        BusMixMode::AutoUpMix51 => {
                            if auto_upmixing {
                                ("Auto: UpMix (2.0 -> 5.1)", true, ACCENT_VIOLET)
                            } else {
                                ("Auto: Native 5.1", true, ACCENT_EMERALD)
                            }
                        }
                        other => (other.label(), true, ACCENT_VIOLET),
                    };
                    let mode_resp = pill_toggle(
                        ui,
                        mode_lbl,
                        mode_active,
                        mode_color,
                        Vec2::new(inner_w, 21.0),
                        locked,
                    )
                    .on_hover_text(
                        "Left-click: cycle Mix Mode | Right-click: pick directly\n\
                         Auto 5.1: UpMixes 2.0 stereo automatically, passes real 5.1 untouched!",
                    );
                    if mode_resp.clicked() && !locked {
                        self.config.buses[b_idx].mix_mode = mix_mode.next();
                        self.mark_dirty();
                    }
                    mode_resp.context_menu(|ui| {
                        ui.label(
                            RichText::new("Select 5.1 Bus Mix Mode")
                                .size(10.0)
                                .strong()
                                .color(ACCENT_CYAN),
                        );
                        ui.separator();
                        for m in BusMixMode::ALL {
                            if ui.selectable_label(mix_mode == m, m.label()).clicked() && !locked {
                                self.config.buses[b_idx].mix_mode = m;
                                self.mark_dirty();
                                ui.close_menu();
                            }
                        }
                    });

                    ui.add_space(3.0);

                    // STEREO/MONO + 6-BAND EQ + MUTE (+ ALL reset)
                    ui.horizontal(|ui| {
                        let half = ((inner_w - 4.0) * 0.5).floor().max(60.0);
                        let mono_st = self.config.buses[b_idx].mono_state;
                        if pill_toggle(
                            ui,
                            mono_st.label(),
                            mono_st != BusMonoState::Stereo,
                            ACCENT_SKY,
                            Vec2::new(half, 21.0),
                            locked,
                        )
                        .clicked()
                            && !locked
                        {
                            self.config.buses[b_idx].mono_state = mono_st.next();
                            self.mark_dirty();
                        }

                        let eq_resp = pill_toggle(
                            ui,
                            if self.config.buses[b_idx].eq_enabled {
                                "6-Band EQ: ON"
                            } else {
                                "6-Band EQ"
                            },
                            self.config.buses[b_idx].eq_enabled,
                            ACCENT_SKY,
                            Vec2::new(half, 21.0),
                            locked,
                        )
                        .on_hover_text(
                            "Left-click: Toggle 6-Band EQ | Right-click: Open Parametric EQ Editor",
                        );
                        if eq_resp.clicked() && !locked {
                            self.config.buses[b_idx].eq_enabled =
                                !self.config.buses[b_idx].eq_enabled;
                            self.mark_dirty();
                        }
                        if eq_resp.secondary_clicked() {
                            self.config.active_eq_bus_id = bus_id;
                            self.eq_window_open = true;
                            self.mark_dirty();
                        }
                    });

                    ui.add_space(3.0);

                    let has_ch_filter = self.config.buses[b_idx].has_channel_filter();
                    if has_ch_filter {
                        ui.horizontal(|ui| {
                            let mute_w = (inner_w - 58.0 - 4.0).max(80.0);
                            if pill_toggle(
                                ui,
                                "MUTE",
                                self.config.buses[b_idx].mute,
                                ACCENT_ROSE,
                                Vec2::new(mute_w, 21.0),
                                locked,
                            )
                            .clicked()
                                && !locked
                            {
                                self.config.buses[b_idx].mute = !self.config.buses[b_idx].mute;
                                self.mark_dirty();
                            }
                            if pill_toggle(
                                ui,
                                "ALL 6",
                                true,
                                ACCENT_CYAN,
                                Vec2::new(58.0, 21.0),
                                locked,
                            )
                            .on_hover_text("Clear all speaker isolations & mutes")
                            .clicked()
                                && !locked
                            {
                                self.config.buses[b_idx].clear_channel_filters();
                                self.mark_dirty();
                            }
                        });
                    } else if pill_toggle(
                        ui,
                        "MUTE",
                        self.config.buses[b_idx].mute,
                        ACCENT_ROSE,
                        Vec2::new(inner_w, 21.0),
                        locked,
                    )
                    .clicked()
                        && !locked
                    {
                        self.config.buses[b_idx].mute = !self.config.buses[b_idx].mute;
                        self.mark_dirty();
                    }

                    ui.add_space(4.0);

                    // 5.1 Room-Layout Speaker Isolation Matrix (L / C / R over RL / LFE / RR)
                    {
                        let rows: [[(&str, usize); 3]; 2] = [
                            [("L", CH_FL), ("C", CH_FC), ("R", CH_FR)],
                            [("RL", CH_RL), ("LFE", CH_LFE), ("RR", CH_RR)],
                        ];
                        let any_solo = self.config.buses[b_idx].channel_solo.iter().any(|&s| s);
                        let mut spk_dirty = false;
                        let cell_w = ((inner_w - 8.0) / 3.0).floor().max(48.0);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for row in rows {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                for (lbl, ch) in row {
                                    let is_solo = self.config.buses[b_idx].channel_solo[ch];
                                    let is_mute = self.config.buses[b_idx].channel_mute[ch];
                                    let dimmed = (any_solo && !is_solo) || is_mute;

                                    let (bg, border, fg) = if is_mute {
                                        (
                                            Color32::from_rgba_unmultiplied(244, 63, 94, 52),
                                            ACCENT_ROSE,
                                            ACCENT_ROSE,
                                        )
                                    } else if is_solo {
                                        (ACCENT_AMBER, ACCENT_AMBER, BG_OBSIDIAN)
                                    } else if dimmed {
                                        (BG_WELL, BORDER_SUBTLE, TEXT_MUTED)
                                    } else {
                                        (BG_CARD_ALT, BORDER_SUBTLE, TEXT_SECONDARY)
                                    };

                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(cell_w, 19.0),
                                        if locked { Sense::hover() } else { Sense::click() },
                                    );
                                    if ui.is_rect_visible(rect) {
                                        let p = ui.painter();
                                        p.rect_filled(rect, CornerRadius::same(4), bg);
                                        p.rect_stroke(
                                            rect,
                                            CornerRadius::same(4),
                                            Stroke::new(
                                                1.0_f32,
                                                if resp.hovered() && !locked {
                                                    ACCENT_AMBER
                                                } else {
                                                    border
                                                },
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                        p.text(
                                            rect.center(),
                                            Align2::CENTER_CENTER,
                                            lbl,
                                            FontId::proportional(9.5),
                                            fg,
                                        );
                                    }
                                    let resp = resp.on_hover_text(format!(
                                        "Speaker {lbl}: Left-click = Isolate (Solo) | Right-click = Mute speaker"
                                    ));
                                    if !locked {
                                        if resp.clicked() {
                                            self.config.buses[b_idx].channel_mute[ch] = false;
                                            self.config.buses[b_idx].channel_solo[ch] = !is_solo;
                                            spk_dirty = true;
                                        } else if resp.secondary_clicked() {
                                            self.config.buses[b_idx].channel_solo[ch] = false;
                                            self.config.buses[b_idx].channel_mute[ch] = !is_mute;
                                            spk_dirty = true;
                                        }
                                    }
                                }
                            });
                        }
                        ui.spacing_mut().item_spacing.y = 4.0;
                        if spk_dirty {
                            self.mark_dirty();
                        }
                    }

                    ui.add_space(6.0);

                    // Master Bus Fader + 6-Channel 5.1 LED Meter
                    let fader_h = (ui.available_height() - 24.0).clamp(110.0, 290.0);
                    ui.horizontal(|ui| {
                        ui.add_space(((inner_w - 94.0) * 0.5).max(8.0));
                        if studio_fader(
                            ui,
                            &mut self.config.buses[b_idx].gain_db,
                            fader_h,
                            accent,
                            locked,
                        ) {
                            self.mark_dirty();
                        }
                        ui.add_space(10.0);
                        vu_meter(ui, &meter, true, fader_h, None, locked);
                    });

                    ui.vertical_centered(|ui| {
                        let g = self.config.buses[b_idx].gain_db;
                        let txt = if g <= -59.5 {
                            "-inf dB".to_string()
                        } else {
                            format!("{:+.1} dB", g)
                        };
                        ui.label(
                            RichText::new(txt)
                                .monospace()
                                .size(11.0)
                                .strong()
                                .color(if g > 0.05 { ACCENT_AMBER } else { TEXT_PRIMARY }),
                        );
                    });
                });
            });
    }

    fn render_input_selector(
        &mut self,
        ui: &mut Ui,
        strip_id: u64,
        prefer_virtual: bool,
        inv: &DeviceInventory,
    ) {
        let cur_src = self
            .config
            .hw_strips
            .iter()
            .find(|s| s.id == strip_id)
            .map(|s| s.source.clone())
            .or_else(|| {
                self.config
                    .virt_strips
                    .iter()
                    .find(|s| s.id == strip_id)
                    .map(|s| s.source.clone())
            })
            .unwrap_or(InputSource::None);

        let label_text = truncate_str(&cur_src.display_name(), 30);
        let mut chosen: Option<InputSource> = None;

        ComboBox::from_id_salt(("in_src", strip_id))
            .width(ui.available_width())
            .selected_text(RichText::new(label_text).size(10.0).color(
                if cur_src.is_connected() {
                    TEXT_PRIMARY
                } else {
                    TEXT_MUTED
                },
            ))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(matches!(cur_src, InputSource::None), "-- Disconnect --")
                    .clicked()
                {
                    chosen = Some(InputSource::None);
                }

                if prefer_virtual {
                    ui.separator();
                    ui.label(
                        RichText::new("5.1 VIRTUAL BRIDGES (WINDOWS)")
                            .size(9.5)
                            .strong()
                            .color(ACCENT_EMERALD),
                    );
                    for dev in &inv.render_devices {
                        let prefix = if dev.is_virtual { "* " } else { "" };
                        let txt = format!("{prefix}{} [{}ch]", dev.name, dev.native_channels);
                        let is_sel = matches!(&cur_src, InputSource::LoopbackDevice { id, .. } if id == &dev.id);
                        if ui.selectable_label(is_sel, txt).clicked() {
                            chosen = Some(InputSource::LoopbackDevice {
                                id: dev.id.clone(),
                                name: dev.name.clone(),
                            });
                        }
                    }

                    ui.separator();
                    ui.label(
                        RichText::new("SINGLE-APP CAPTURE (PROCESS LOOPBACK)")
                            .size(9.5)
                            .strong()
                            .color(ACCENT_VIOLET),
                    );
                    ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                        for app in &inv.running_apps {
                            let is_sel = matches!(&cur_src, InputSource::AppLoopback { pid, .. } if *pid == app.pid);
                            if ui
                                .selectable_label(is_sel, format!("{} (PID {})", app.name, app.pid))
                                .clicked()
                            {
                                chosen = Some(InputSource::AppLoopback {
                                    pid: app.pid,
                                    name: app.name.clone(),
                                });
                            }
                        }
                    });
                }

                ui.separator();
                ui.label(
                    RichText::new("HARDWARE MICROPHONES / LINE IN")
                        .size(9.5)
                        .strong()
                        .color(ACCENT_CYAN),
                );
                for dev in &inv.capture_devices {
                    let def = if dev.is_default { " (Default)" } else { "" };
                    let txt = format!("{}{} [{}ch]", dev.name, def, dev.native_channels);
                    let is_sel = matches!(&cur_src, InputSource::CaptureDevice { id, .. } if id == &dev.id);
                    if ui.selectable_label(is_sel, txt).clicked() {
                        chosen = Some(InputSource::CaptureDevice {
                            id: dev.id.clone(),
                            name: dev.name.clone(),
                        });
                    }
                }

                ui.separator();
                ui.label(
                    RichText::new("DIAGNOSTIC TEST SIGNALS")
                        .size(9.5)
                        .strong()
                        .color(ACCENT_AMBER),
                );
                for kind in [
                    TestSignalKind::Surround51Sweep,
                    TestSignalKind::Sine440,
                    TestSignalKind::WarmChord,
                    TestSignalKind::PinkNoise,
                ] {
                    if ui
                        .selectable_label(
                            matches!(cur_src, InputSource::TestSignal(k) if k == kind),
                            kind.label(),
                        )
                        .clicked()
                    {
                        chosen = Some(InputSource::TestSignal(kind));
                    }
                }
            });

        if let Some(src) = chosen {
            if let Some(s) = self.config.hw_strips.iter_mut().find(|s| s.id == strip_id) {
                s.source = src.clone();
            } else if let Some(s) = self.config.virt_strips.iter_mut().find(|s| s.id == strip_id) {
                s.source = src.clone();
            }
            self.engine.send(EngineCommand::SetInputSource(strip_id, src));
            self.mark_dirty();
        }
    }

    // ============================================================================================
    // SUB-WINDOW 1: PER-APP AUDIO MIXER (VOLUME, PAN, MUTE & INDEPENDENT OUTPUT ROUTING)
    // ============================================================================================
    fn render_app_mixer_window(&mut self, ctx: &egui::Context, telemetry: &AudioTelemetry) {
        let mut open = self.app_mixer_open;
        let buses_meta: Vec<(u64, String)> = self
            .config
            .buses
            .iter()
            .map(|b| (b.id, b.name.clone()))
            .collect();
        let locked = self.config.gui_locked;
        let mut dirty = false;

        egui::Window::new("Per-App Audio Mixer — Volume, Pan & Independent Output Routing")
            .open(&mut open)
            .resizable(true)
            .default_size([720.0, 440.0])
            .min_size([560.0, 300.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(
                            "Adjust individual app volume/pan, or switch an app to 'Custom Out' to route it to any Output Bus regardless of the parent Virtual Input!",
                        )
                        .size(10.0)
                        .color(TEXT_SECONDARY),
                    );
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Filter:").size(10.5).color(TEXT_MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.app_search_filter)
                            .desired_width(180.0)
                            .hint_text("Search apps..."),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button("Clear Offline Rules")
                            .on_hover_text("Remove saved rules for apps that aren't currently playing")
                            .clicked()
                        {
                            let live: std::collections::HashSet<&str> = telemetry
                                .active_app_sessions
                                .iter()
                                .map(|s| s.exe_key.as_str())
                                .collect();
                            self.config
                                .app_rules
                                .retain(|r| live.contains(r.exe_key.as_str()));
                            dirty = true;
                        }
                    });
                });
                ui.separator();

                // Merge live sessions with any saved rules that aren't currently active
                let mut rows: Vec<(String, String, Option<f32>, bool, String)> = Vec::new();
                for s in &telemetry.active_app_sessions {
                    rows.push((
                        s.exe_key.clone(),
                        s.display_name.clone(),
                        Some(s.peak),
                        s.is_active,
                        s.endpoint_name.clone(),
                    ));
                }
                for r in &self.config.app_rules {
                    if !rows.iter().any(|(k, ..)| *k == r.exe_key) {
                        rows.push((
                            r.exe_key.clone(),
                            r.display_name.clone(),
                            None,
                            false,
                            "Offline (Saved Rule)".to_string(),
                        ));
                    }
                }

                let filt = self.app_search_filter.trim().to_lowercase();
                rows.retain(|(k, disp, ..)| {
                    filt.is_empty()
                        || k.contains(&filt)
                        || disp.to_lowercase().contains(&filt)
                });

                if rows.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("No active audio apps detected yet.")
                                .size(12.5)
                                .strong()
                                .color(TEXT_SECONDARY),
                        );
                        ui.label(
                            RichText::new(
                                "Start playing audio in any app (PotPlayer, Chrome, Spotify, Discord, games) and it will appear here automatically.",
                            )
                            .size(10.5)
                            .color(TEXT_MUTED),
                        );
                    });
                } else {
                    ScrollArea::vertical().show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for (exe_key, display_name, peak_opt, is_active, ep_name) in rows {
                            let existing = self
                                .config
                                .app_rules
                                .iter()
                                .find(|r| r.exe_key == exe_key)
                                .cloned();
                            let mut rule = existing.unwrap_or_else(|| {
                                let mut r = crate::model::AppAudioRule::new(
                                    exe_key.clone(),
                                    display_name.clone(),
                                );
                                if let Some((bid, _)) = buses_meta.first() {
                                    r.custom_bus_ids.push(*bid);
                                }
                                r
                            });
                            let mut changed = false;

                            Frame::new()
                                .fill(BG_CARD_ALT)
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if rule.override_routing {
                                        ACCENT_VIOLET
                                    } else {
                                        BORDER_SUBTLE
                                    },
                                ))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    // Row 1: App Name + Live Peak Bar + Mute + Routing Mode
                                    ui.horizontal(|ui| {
                                        let dot_col = if is_active {
                                            ACCENT_EMERALD
                                        } else if peak_opt.is_some() {
                                            ACCENT_AMBER
                                        } else {
                                            TEXT_MUTED
                                        };
                                        let (dr, _) = ui
                                            .allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                                        ui.painter().circle_filled(dr.center(), 3.5, dot_col);

                                        ui.label(
                                            RichText::new(&display_name)
                                                .size(12.0)
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                        );
                                        ui.label(
                                            RichText::new(format!("({exe_key})"))
                                                .size(9.5)
                                                .color(TEXT_MUTED),
                                        );

                                        // Mini live peak bar
                                        if let Some(pk) = peak_opt {
                                            let (mr, _) = ui.allocate_exact_size(
                                                Vec2::new(64.0, 8.0),
                                                Sense::hover(),
                                            );
                                            let p = ui.painter();
                                            p.rect_filled(mr, CornerRadius::same(3), BG_WELL);
                                            let w = (mr.width() * pk.clamp(0.0, 1.0)).max(0.0);
                                            if w > 0.5 {
                                                let fill_r = egui::Rect::from_min_size(
                                                    mr.min,
                                                    Vec2::new(w, mr.height()),
                                                );
                                                p.rect_filled(
                                                    fill_r,
                                                    CornerRadius::same(3),
                                                    if pk > 0.9 {
                                                        ACCENT_ROSE
                                                    } else {
                                                        ACCENT_EMERALD
                                                    },
                                                );
                                            }
                                        }

                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if pill_toggle(
                                                ui,
                                                "MUTE",
                                                rule.mute,
                                                ACCENT_ROSE,
                                                Vec2::new(48.0, 19.0),
                                                locked,
                                            )
                                            .clicked()
                                                && !locked
                                            {
                                                rule.mute = !rule.mute;
                                                changed = true;
                                            }

                                            let mode_txt = if rule.override_routing {
                                                "Custom Out"
                                            } else {
                                                "Follow Parent"
                                            };
                                            if pill_toggle(
                                                ui,
                                                mode_txt,
                                                rule.override_routing,
                                                ACCENT_VIOLET,
                                                Vec2::new(88.0, 19.0),
                                                locked,
                                            )
                                            .on_hover_text(
                                                "Switch to 'Custom Out' to route this app to any Output Bus(es) independently of its parent Virtual Input!",
                                            )
                                            .clicked()
                                                && !locked
                                            {
                                                rule.override_routing = !rule.override_routing;
                                                changed = true;
                                            }
                                        });
                                    });

                                    ui.add_space(4.0);

                                    // Row 2: Volume + Pan Sliders + Endpoint Label
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Vol:").size(10.0).color(TEXT_SECONDARY));
                                        let max_vol = if rule.override_routing { 1.5 } else { 1.0 };
                                        let mut vol_pct = rule.volume.clamp(0.0, max_vol) * 100.0;
                                        let vr = ui.add_enabled(
                                            !locked,
                                            egui::Slider::new(&mut vol_pct, 0.0..=(max_vol * 100.0))
                                                .fixed_decimals(0)
                                                .suffix("%"),
                                        );
                                        if vr.double_clicked() && !locked {
                                            rule.volume = 1.0;
                                            changed = true;
                                        } else if vr.changed() {
                                            rule.volume = vol_pct / 100.0;
                                            changed = true;
                                        }

                                        ui.add_space(10.0);
                                        ui.label(RichText::new("Pan:").size(10.0).color(TEXT_SECONDARY));
                                        let pr = ui.add_enabled(
                                            !locked,
                                            egui::Slider::new(&mut rule.pan, -1.0..=1.0)
                                                .custom_formatter(|v, _| {
                                                    if v.abs() < 0.03 {
                                                        "Center".to_string()
                                                    } else if v < 0.0 {
                                                        format!("L {:.0}%", -v * 100.0)
                                                    } else {
                                                        format!("R {:.0}%", v * 100.0)
                                                    }
                                                }),
                                        );
                                        if pr.double_clicked() && !locked {
                                            rule.pan = 0.0;
                                            changed = true;
                                        } else if pr.changed() {
                                            changed = true;
                                        }

                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(
                                                RichText::new(truncate_str(&ep_name, 26))
                                                    .size(9.0)
                                                    .color(TEXT_MUTED),
                                            );
                                        });
                                    });

                                    // Row 3 (when Custom Out enabled): Independent Bus Routing Pills
                                    if rule.override_routing {
                                        ui.add_space(4.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(
                                                RichText::new("Route directly to:")
                                                    .size(9.5)
                                                    .strong()
                                                    .color(ACCENT_VIOLET),
                                            );
                                            for (bid, bname) in &buses_meta {
                                                let on = rule.is_routed_to(*bid);
                                                if pill_toggle(
                                                    ui,
                                                    bname,
                                                    on,
                                                    ACCENT_SKY,
                                                    Vec2::new(42.0, 18.0),
                                                    locked,
                                                )
                                                .clicked()
                                                    && !locked
                                                {
                                                    rule.set_routed_to(*bid, !on);
                                                    changed = true;
                                                }
                                            }
                                        });
                                    }
                                });

                            if changed {
                                let dst = self
                                    .config
                                    .get_or_insert_app_rule(&exe_key, &display_name);
                                *dst = rule;
                                dirty = true;
                            }
                        }
                    });
                }
            });

        self.app_mixer_open = open;
        if dirty {
            self.mark_dirty();
        }
    }

    // ============================================================================================
    // SUB-WINDOW 2: WINDOWS VIRTUAL 5.1 DEVICES MANAGER
    // ============================================================================================
    fn render_virtual_devices_window(&mut self, ctx: &egui::Context, inv: &DeviceInventory) {
        let mut open = self.virtual_devices_open;
        let mut apply_now = false;
        let mut refresh_now = false;

        egui::Window::new("Windows Virtual 5.1 Devices Manager")
            .open(&mut open)
            .resizable(true)
            .default_size([660.0, 420.0])
            .min_size([520.0, 300.0])
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Choose exactly how many virtual 5.1 playback devices appear in Windows Sound, what each is named, and which one is your Default device. Clicking Apply prompts Windows UAC (Admin) and configures every enabled device to true 6ch 48 kHz 5.1 Surround.",
                    )
                    .size(10.0)
                    .color(TEXT_SECONDARY),
                );
                ui.add_space(6.0);

                // Quick Count Presets
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Quick Presets:").size(10.0).color(TEXT_MUTED));
                    for (label, target_n) in [
                        ("1 Clean 5.1", 1usize),
                        ("2 Virtual 5.1", 2),
                        ("3 Virtual 5.1", 3),
                        ("All 5.1", 99),
                    ] {
                        if ui.button(label).clicked() {
                            let mut enabled_so_far = 0usize;
                            let default_names = [
                                "MixxyVox 5.1",
                                "MixxyVox Chat 5.1",
                                "MixxyVox Music 5.1",
                                "MixxyVox Game 5.1",
                                "MixxyVox Aux 5.1",
                                "MixxyVox Media 5.1",
                                "MixxyVox Stream 5.1",
                                "MixxyVox Extra 5.1",
                            ];
                            for d in &mut self.virtual_drafts {
                                if d.supports_51 && enabled_so_far < target_n {
                                    d.enabled = true;
                                    d.set_default = enabled_so_far == 0;
                                    if let Some(n) = default_names.get(enabled_so_far) {
                                        d.name = (*n).to_string();
                                    }
                                    enabled_so_far += 1;
                                } else {
                                    d.enabled = false;
                                    d.set_default = false;
                                }
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Refresh").clicked() {
                            refresh_now = true;
                        }
                    });
                });

                ui.separator();

                if self.virtual_drafts.is_empty() {
                    ui.label(
                        RichText::new(
                            "No VB-Audio / Voicemeeter virtual audio devices detected on this PC.",
                        )
                        .color(ACCENT_AMBER),
                    );
                } else {
                    ScrollArea::vertical().max_height(250.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let mut new_default_idx: Option<usize> = None;

                        for (idx, d) in self.virtual_drafts.iter_mut().enumerate() {
                            Frame::new()
                                .fill(if d.enabled { BG_CARD_ALT } else { BG_WELL })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if d.enabled {
                                        ACCENT_EMERALD
                                    } else {
                                        BORDER_SUBTLE
                                    },
                                ))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut d.enabled, "");
                                        ui.add_enabled(
                                            d.enabled,
                                            egui::TextEdit::singleline(&mut d.name)
                                                .desired_width(175.0),
                                        );
                                        let badge = if d.supports_51 {
                                            ("5.1 Capable", ACCENT_EMERALD)
                                        } else {
                                            ("2.0 Only", ACCENT_AMBER)
                                        };
                                        ui.label(
                                            RichText::new(badge.0)
                                                .size(9.5)
                                                .strong()
                                                .color(badge.1),
                                        );
                                        ui.label(
                                            RichText::new(truncate_str(&d.driver_name, 26))
                                                .size(9.0)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui
                                                .add_enabled(
                                                    d.enabled,
                                                    egui::RadioButton::new(d.set_default, "Default"),
                                                )
                                                .clicked()
                                            {
                                                new_default_idx = Some(idx);
                                            }
                                        });
                                    });
                                });
                        }

                        if let Some(di) = new_default_idx {
                            for (i, d) in self.virtual_drafts.iter_mut().enumerate() {
                                d.set_default = i == di;
                            }
                        }
                    });
                }

                ui.separator();
                ui.label(
                    RichText::new("MIXXYVOX VIRTUAL RECORDING DEVICES (WINDOWS MICS)")
                        .size(10.0)
                        .strong()
                        .color(ACCENT_CYAN),
                );
                if self.virtual_mic_drafts.is_empty() {
                    ui.label(
                        RichText::new("No MixxyVox virtual recording devices active.")
                            .size(10.0)
                            .color(TEXT_MUTED),
                    );
                } else {
                    let mut new_mic_default_idx: Option<usize> = None;
                    for (idx, vm) in self.virtual_mic_drafts.iter_mut().enumerate() {
                        Frame::new()
                            .fill(if vm.enabled { BG_CARD_ALT } else { BG_WELL })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if vm.enabled {
                                    ACCENT_CYAN
                                } else {
                                    BORDER_SUBTLE
                                },
                            ))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut vm.enabled, "");
                                    ui.add_enabled(
                                        vm.enabled,
                                        egui::TextEdit::singleline(&mut vm.name)
                                            .desired_width(175.0),
                                    );
                                    ui.label(
                                        RichText::new(if vm.enabled {
                                            format!("slot {} ({})", vm.slot, vm.pnp_instance_id)
                                        } else {
                                            "Will Remove on Apply".to_string()
                                        })
                                        .size(9.0)
                                        .color(if vm.enabled { TEXT_MUTED } else { ACCENT_AMBER }),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add_enabled(
                                                vm.enabled,
                                                egui::RadioButton::new(vm.set_default, "Default"),
                                            )
                                            .clicked()
                                        {
                                            new_mic_default_idx = Some(idx);
                                        }
                                    });
                                });
                            });
                    }
                    if let Some(di) = new_mic_default_idx {
                        for (i, vm) in self.virtual_mic_drafts.iter_mut().enumerate() {
                            vm.set_default = i == di;
                        }
                    }
                }

                ui.separator();
                ui.checkbox(
                    &mut self.virtual_disable_recording,
                    "Keep all extra Voicemeeter virtual recording (microphone) clutter endpoints disabled",
                );

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let apply_btn = egui::Button::new(
                        RichText::new("Apply to Windows (Admin UAC)")
                            .strong()
                            .color(BG_OBSIDIAN),
                    )
                    .fill(ACCENT_EMERALD)
                    .corner_radius(CornerRadius::same(6));
                    if ui.add(apply_btn).clicked() {
                        apply_now = true;
                    }
                });
            });

        self.virtual_devices_open = open;

        if refresh_now {
            self.engine.send(EngineCommand::RefreshDevices);
            self.sync_virtual_drafts_from_inventory(inv);
        }

        if apply_now {
            match launch_virtual_device_plan(
                &self.virtual_drafts,
                &self.virtual_mic_drafts,
                self.virtual_disable_recording,
            ) {
                Ok(_) => {
                    self.engine.send(EngineCommand::RefreshDevices);
                    self.virtual_drafts_loaded = false;
                    self.show_toast(
                        ctx,
                        "Applied Windows Virtual Device changes!",
                    );
                }
                Err(e) => self.show_toast(ctx, e),
            }
        }
    }

    // ============================================================================================
    // SUB-WINDOW 3: INTEGRATED CASSETTE RECORDER & PLAYER (ONLY SHOWN WHEN TRIGGERED!)
    // ============================================================================================
    fn render_recorder_window(
        &mut self,
        ctx: &egui::Context,
        telemetry: &AudioTelemetry,
        now: f64,
    ) {
        let mut open = self.recorder_window_open;
        let locked = self.config.gui_locked;
        let rec = &telemetry.recorder;
        let spinning = rec.transport == TransportState::Playing
            || rec.record_state == RecordState::Recording;
        let recording = rec.record_state == RecordState::Recording;

        egui::Window::new("Studio Cassette Recorder & 5.1 Player")
            .open(&mut open)
            .resizable(true)
            .default_size([560.0, 260.0])
            .min_size([460.0, 220.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let status_txt = if recording {
                        format!("REC {}", format_mmss(rec.record_secs))
                    } else if let Some(ref f) = rec.loaded_file_name {
                        truncate_str(f, 40)
                    } else {
                        "No track loaded — click Load Track".to_string()
                    };
                    ui.label(
                        RichText::new(status_txt)
                            .monospace()
                            .size(11.0)
                            .strong()
                            .color(if recording { ACCENT_ROSE } else { ACCENT_AMBER }),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                format_mmss(rec.position_secs),
                                format_mmss(rec.duration_secs)
                            ))
                            .monospace()
                            .size(10.5)
                            .color(TEXT_SECONDARY),
                        );
                    });
                });

                ui.add_space(6.0);
                cassette_reels_widget(
                    ui,
                    spinning,
                    recording,
                    now,
                    rec.deck_peak_db,
                    Vec2::new(ui.available_width(), 72.0),
                );

                // Seek scrubber
                let mut seek_pos = rec.position_secs;
                let max_dur = rec.duration_secs.max(1.0);
                let seek_r = ui.add_enabled(
                    rec.duration_secs > 0.1,
                    egui::Slider::new(&mut seek_pos, 0.0..=max_dur).show_value(false),
                );
                if seek_r.changed() {
                    self.engine.send(EngineCommand::RecorderSeek(seek_pos));
                }

                ui.add_space(4.0);

                // Transport Controls
                ui.horizontal(|ui| {
                    if ui.button("Load Track...").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Audio Files", &["wav", "mp3", "flac", "ogg"])
                            .pick_file()
                        {
                            self.engine.send(EngineCommand::RecorderLoadFile(
                                path.to_string_lossy().to_string(),
                            ));
                        }
                    }
                    if ui.button("<< 5s").clicked() {
                        self.engine.send(EngineCommand::RecorderSkip(-5.0));
                    }
                    let play_lbl = if rec.transport == TransportState::Playing {
                        "Pause"
                    } else {
                        "Play"
                    };
                    if ui.button(play_lbl).clicked() {
                        self.engine.send(EngineCommand::RecorderPlayToggle);
                    }
                    if ui.button("Stop").clicked() {
                        self.engine.send(EngineCommand::RecorderStop);
                    }
                    if ui.button("5s >>").clicked() {
                        self.engine.send(EngineCommand::RecorderSkip(5.0));
                    }
                    if pill_toggle(
                        ui,
                        "LOOP",
                        self.config.recorder.loop_playback,
                        ACCENT_AMBER,
                        Vec2::new(48.0, 21.0),
                        locked,
                    )
                    .clicked()
                        && !locked
                    {
                        self.config.recorder.loop_playback = !self.config.recorder.loop_playback;
                        self.mark_dirty();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let rec_btn = egui::Button::new(
                            RichText::new(if recording { "STOP REC" } else { "REC WAV" })
                                .strong()
                                .color(if recording {
                                    Color32::WHITE
                                } else {
                                    ACCENT_ROSE
                                }),
                        )
                        .fill(if recording { ACCENT_ROSE } else { BG_WELL })
                        .stroke(Stroke::new(1.2_f32, ACCENT_ROSE));
                        if ui.add(rec_btn).clicked() {
                            self.engine.send(EngineCommand::RecorderRecordToggle);
                        }
                    });
                });

                ui.add_space(6.0);
                ui.separator();

                // Playback Output Bus Routing + Record Bus & Format
                let buses_meta: Vec<(u64, String)> = self
                    .config
                    .buses
                    .iter()
                    .map(|b| (b.id, b.name.clone()))
                    .collect();
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Play to:").size(10.0).color(TEXT_MUTED));
                    for (bid, bname) in &buses_meta {
                        let on = self.config.recorder.is_routed_to(*bid);
                        if pill_toggle(ui, bname, on, ACCENT_AMBER, Vec2::new(40.0, 19.0), locked)
                            .clicked()
                            && !locked
                        {
                            self.config.recorder.set_routed_to(*bid, !on);
                            self.mark_dirty();
                        }
                    }

                    ui.separator();
                    ui.label(RichText::new("Rec Source:").size(10.0).color(TEXT_MUTED));
                    let rec_name = self
                        .config
                        .buses
                        .iter()
                        .find(|b| b.id == self.config.recorder.record_bus_id)
                        .map(|b| b.name.clone())
                        .unwrap_or_else(|| "A1".to_string());
                    ComboBox::from_id_salt("rec_bus_sel")
                        .width(64.0)
                        .selected_text(RichText::new(rec_name).size(10.0))
                        .show_ui(ui, |ui| {
                            for (bid, bname) in &buses_meta {
                                if ui
                                    .selectable_label(
                                        self.config.recorder.record_bus_id == *bid,
                                        bname,
                                    )
                                    .clicked()
                                {
                                    self.config.recorder.record_bus_id = *bid;
                                    self.mark_dirty();
                                }
                            }
                        });

                    let fmt_lbl = if self.config.recorder.record_51_multichannel {
                        "WAV 5.1 (6ch)"
                    } else {
                        "WAV 2.0"
                    };
                    if pill_toggle(
                        ui,
                        fmt_lbl,
                        self.config.recorder.record_51_multichannel,
                        ACCENT_SKY,
                        Vec2::new(82.0, 19.0),
                        locked,
                    )
                    .clicked()
                        && !locked
                    {
                        self.config.recorder.record_51_multichannel =
                            !self.config.recorder.record_51_multichannel;
                        self.mark_dirty();
                    }
                });

                if let Some(ref saved) = rec.last_recorded_path {
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(format!("Saved: {saved}"))
                            .size(9.5)
                            .color(ACCENT_EMERALD),
                    );
                }
            });

        self.recorder_window_open = open;
    }

    // ============================================================================================
    // SUB-WINDOW 4: 6-BAND FULL PARAMETRIC EQUALIZER
    // ============================================================================================
    fn render_eq_modal(&mut self, ctx: &egui::Context, telemetry: &AudioTelemetry) {
        let mut open = self.eq_window_open;
        let buses_meta: Vec<(u64, String)> = self
            .config
            .buses
            .iter()
            .map(|b| (b.id, b.name.clone()))
            .collect();

        egui::Window::new("6-Band Full Parametric Equalizer (5.1 Master Bus)")
            .open(&mut open)
            .resizable(true)
            .default_size([720.0, 440.0])
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Target Bus:").size(11.0).color(TEXT_SECONDARY));
                    for (bid, bname) in &buses_meta {
                        let active = self.config.active_eq_bus_id == *bid;
                        if pill_toggle(ui, bname, active, ACCENT_SKY, Vec2::new(42.0, 22.0), false)
                            .clicked()
                        {
                            self.config.active_eq_bus_id = *bid;
                            self.mark_dirty();
                        }
                    }

                    let mut eq_hdr_dirty = false;
                    if let Some(bus) = self
                        .config
                        .buses
                        .iter_mut()
                        .find(|b| b.id == self.config.active_eq_bus_id)
                    {
                        ui.separator();
                        if pill_toggle(
                            ui,
                            if bus.eq_enabled { "EQ ON" } else { "BYPASS" },
                            bus.eq_enabled,
                            ACCENT_EMERALD,
                            Vec2::new(66.0, 22.0),
                            false,
                        )
                        .clicked()
                        {
                            bus.eq_enabled = !bus.eq_enabled;
                            eq_hdr_dirty = true;
                        }
                        if ui.button("Flatten").clicked() {
                            for band in &mut bus.eq_bands {
                                band.gain_db = 0.0;
                            }
                            eq_hdr_dirty = true;
                        }
                    }
                    if eq_hdr_dirty {
                        self.mark_dirty();
                    }
                });

                ui.add_space(6.0);

                if let Some(bus_pos) = self
                    .config
                    .buses
                    .iter()
                    .position(|b| b.id == self.config.active_eq_bus_id)
                {
                    let eq_on = self.config.buses[bus_pos].eq_enabled;
                    let eq_w = ui.available_width().max(520.0);
                    if parametric_eq_canvas(
                        ui,
                        &mut self.config.buses[bus_pos].eq_bands,
                        &mut self.eq_selected_band,
                        &telemetry.eq_spectrum_db,
                        eq_on,
                        Vec2::new(eq_w, 220.0),
                    ) {
                        self.mark_dirty();
                    }

                    ui.add_space(8.0);
                    let sel = self.eq_selected_band.min(5);
                    ui.horizontal(|ui| {
                        for idx in 0..6 {
                            let col = EQ_BAND_COLORS[idx];
                            if pill_toggle(
                                ui,
                                &format!("Band {}", idx + 1),
                                sel == idx,
                                col,
                                Vec2::new(60.0, 22.0),
                                false,
                            )
                            .clicked()
                            {
                                self.eq_selected_band = idx;
                            }
                        }
                    });

                    ui.add_space(6.0);
                    let mut band_dirty = false;
                    {
                        let band = &mut self.config.buses[bus_pos].eq_bands[sel];
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut band.enabled, "Active").changed() {
                                band_dirty = true;
                            }
                            ComboBox::from_id_salt("eq_flt_type")
                                .width(92.0)
                                .selected_text(band.filter_type.label())
                                .show_ui(ui, |ui| {
                                    for ft in EqFilterType::ALL {
                                        if ui
                                            .selectable_label(band.filter_type == ft, ft.label())
                                            .clicked()
                                        {
                                            band.filter_type = ft;
                                            band_dirty = true;
                                        }
                                    }
                                });
                            ui.label("Freq:");
                            if ui
                                .add(
                                    egui::Slider::new(&mut band.freq_hz, 20.0..=20000.0)
                                        .logarithmic(true)
                                        .suffix(" Hz"),
                                )
                                .changed()
                            {
                                band_dirty = true;
                            }
                            ui.label("Gain:");
                            if ui
                                .add(egui::Slider::new(&mut band.gain_db, -18.0..=18.0).suffix(" dB"))
                                .changed()
                            {
                                band_dirty = true;
                            }
                            ui.label("Q:");
                            if ui
                                .add(egui::Slider::new(&mut band.q, 0.3..=12.0).logarithmic(true))
                                .changed()
                            {
                                band_dirty = true;
                            }
                        });
                    }
                    if band_dirty {
                        self.mark_dirty();
                    }
                }
            });

        self.eq_window_open = open;
    }

    fn render_setup_guide_modal(&mut self, ctx: &egui::Context, inv: &DeviceInventory) {
        let mut open = self.setup_guide_open;
        egui::Window::new("5.1 Surround -> Real-Time Dolby Digital AC-3 TOSLINK Guide")
            .open(&mut open)
            .resizable(true)
            .default_size([580.0, 380.0])
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("How MixxyVox Banana 5.1 Works Over Optical TOSLINK / HDMI")
                        .size(13.0)
                        .strong()
                        .color(ACCENT_CYAN),
                );
                ui.add_space(4.0);
                ui.label(
                    "Standard optical TOSLINK carries max 2.0 PCM, so true 5.1 requires real-time Dolby Digital (AC-3 5.1) compression in IEC 61937 S/PDIF bursts:",
                );
                ui.add_space(6.0);
                for (num, text) in [
                    ("1.", "Use 'Virtual Devs' in the top bar to enable 1 or more clean Windows 5.1 virtual devices (auto-configured to 6ch @ 48 kHz 5.1 Surround)."),
                    ("2.", "All Windows apps stream discrete 5.1 PCM to your default virtual device -> captured bit-cleanly into MixxyVox."),
                    ("3.", "Use 'Apps' to adjust individual app volume/pan or route any app to a different Output Bus independently of its parent Virtual Input."),
                    ("4.", "Bus A1 encodes 5.1 audio in real time at 640 kbps Dolby Digital AC-3 over WASAPI Exclusive Mode (with Auto 5.1: UpMixes 2.0 stereo, passes true 5.1 untouched)."),
                    ("5.", "Keep 'Auto-Reconnect: ON' so turning your beamer/AVR off and back on automatically re-establishes AC-3 5.1 once HDMI finishes renegotiating."),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(num).strong().color(ACCENT_CYAN));
                        ui.label(text);
                    });
                }
                ui.add_space(8.0);
                ui.separator();
                ui.label(
                    RichText::new(format!(
                        "Active Playback Devices ({}):",
                        inv.render_devices.len()
                    ))
                    .size(10.5)
                    .strong()
                    .color(TEXT_SECONDARY),
                );
                for d in &inv.render_devices {
                    ui.label(
                        RichText::new(format!(
                            "  - {} ({}ch @ {}Hz){}",
                            d.name,
                            d.native_channels,
                            d.native_sample_rate,
                            if d.is_spdif_optical { " [AC-3 CAPABLE]" } else { "" }
                        ))
                        .monospace()
                        .size(9.5)
                        .color(if d.is_virtual { ACCENT_EMERALD } else { TEXT_PRIMARY }),
                    );
                }
            });
        self.setup_guide_open = open;
    }

    fn render_rename_modal(&mut self, ctx: &egui::Context) {
        let mut done = false;
        let mut cancel = false;
        if let Some((target, ref mut text)) = self.renaming {
            egui::Window::new("Rename Channel")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label("New name:");
                    let resp = ui.text_edit_singleline(text);
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        done = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Apply").clicked() {
                            done = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            if done {
                let clean = text.trim().to_string();
                if !clean.is_empty() {
                    match target {
                        RenameTarget::HwStrip(id) => {
                            if let Some(s) = self.config.hw_strips.iter_mut().find(|s| s.id == id) {
                                s.label = clean;
                            }
                        }
                        RenameTarget::VirtStrip(id) => {
                            if let Some(s) = self.config.virt_strips.iter_mut().find(|s| s.id == id)
                            {
                                s.label = clean;
                            }
                        }
                        RenameTarget::Bus(id) => {
                            if let Some(b) = self.config.buses.iter_mut().find(|b| b.id == id) {
                                b.name = clean;
                            }
                        }
                    }
                    self.mark_dirty();
                }
                self.renaming = None;
            } else if cancel {
                self.renaming = None;
            }
        }
    }

    fn render_scene_modal(&mut self, ctx: &egui::Context) {
        let mut open = self.scene_popup_open;
        let mut save = false;
        egui::Window::new("Save Mixer Scene")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Scene name (e.g. Movie 5.1, Gaming, Late Night):");
                let r = ui.text_edit_singleline(&mut self.new_scene_name);
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    save = true;
                }
                if ui.button("Save Scene").clicked() {
                    save = true;
                }
            });
        if save {
            let name = self.new_scene_name.trim().to_string();
            if !name.is_empty() {
                let snap = self.config.capture_scene();
                self.config.saved_scenes.insert(name.clone(), snap);
                self.mark_dirty();
                self.show_toast(ctx, format!("Saved scene '{name}'"));
            }
            open = false;
        }
        self.scene_popup_open = open;
    }
}

// ================================================================================================
// UI HELPER WIDGETS
// ================================================================================================

fn pulse_red(now: f64) -> Color32 {
    let p = ((now * 4.5).sin() * 0.5 + 0.5) as f32;
    Color32::from_rgb(244, (45.0 + p * 40.0) as u8, (70.0 + p * 35.0) as u8)
}

/// Renders one sleek vertical channel tab in a scrollable left-edge rail.
/// Returns `(selected_clicked, delete_clicked, rename_clicked)`.
#[allow(clippy::too_many_arguments)]
fn draw_channel_tab(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    selected: bool,
    accent: Color32,
    peak_db: f32,
    dropped: bool,
    muted: bool,
    flagged: bool,
    can_delete: bool,
    now: f64,
) -> (bool, bool, bool) {
    let mut sel_clicked = false;
    let mut del_clicked = false;
    let mut ren_clicked = false;

    let tab_w = ui.available_width().max(84.0);
    let tab_h = 44.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(tab_w, tab_h), Sense::click());

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bg = if dropped {
            Color32::from_rgba_unmultiplied(244, 63, 94, if selected { 68 } else { 42 })
        } else if selected {
            BG_CARD_ALT
        } else if resp.hovered() {
            Color32::from_rgb(21, 27, 40)
        } else {
            BG_CARD
        };
        let border = if dropped {
            pulse_red(now)
        } else if selected {
            accent
        } else {
            BORDER_SUBTLE
        };

        p.rect_filled(rect, CornerRadius::same(6), bg);
        p.rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(if selected || dropped { 1.3_f32 } else { 0.8_f32 }, border),
            egui::StrokeKind::Inside,
        );

        // Left active indicator bar
        if selected || dropped {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 1.5, rect.top() + 5.0),
                Vec2::new(3.0, rect.height() - 10.0),
            );
            p.rect_filled(
                bar,
                CornerRadius::same(2),
                if dropped { ACCENT_ROSE } else { accent },
            );
        }

        // Status dot
        let dot_col = if dropped {
            ACCENT_ROSE
        } else if muted {
            ACCENT_ROSE
        } else if flagged {
            ACCENT_AMBER
        } else if peak_db > -52.0 {
            ACCENT_EMERALD
        } else {
            TEXT_MUTED
        };
        p.circle_filled(egui::pos2(rect.left() + 12.0, rect.top() + 13.0), 3.0, dot_col);

        // Title
        p.text(
            egui::pos2(rect.left() + 19.0, rect.top() + 13.0),
            Align2::LEFT_CENTER,
            truncate_str(title, 11),
            FontId::proportional(10.0),
            if dropped {
                Color32::WHITE
            } else if selected {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
        );

        // Subtitle
        p.text(
            egui::pos2(rect.left() + 10.0, rect.top() + 27.0),
            Align2::LEFT_CENTER,
            truncate_str(subtitle, 13),
            FontId::monospace(8.0),
            if dropped {
                Color32::from_rgb(254, 205, 211)
            } else if selected {
                accent
            } else {
                TEXT_MUTED
            },
        );

        // Mini horizontal peak bar along the bottom edge
        let bar_y = rect.bottom() - 5.5;
        let bar_bg = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 8.0, bar_y),
            egui::pos2(rect.right() - 8.0, bar_y + 2.5),
        );
        p.rect_filled(bar_bg, CornerRadius::same(1), BG_WELL);
        let norm = ((peak_db + 60.0) / 60.0).clamp(0.0, 1.0);
        if norm > 0.01 {
            let fill = egui::Rect::from_min_size(
                bar_bg.min,
                Vec2::new(bar_bg.width() * norm, bar_bg.height()),
            );
            let mc = if peak_db > -3.0 {
                ACCENT_ROSE
            } else if peak_db > -12.0 {
                ACCENT_AMBER
            } else {
                ACCENT_EMERALD
            };
            p.rect_filled(fill, CornerRadius::same(1), mc);
        }
    }

    if resp.clicked() {
        sel_clicked = true;
    }
    resp.context_menu(|ui| {
        if ui.button("Rename...").clicked() {
            ren_clicked = true;
            ui.close_menu();
        }
        if can_delete && ui.button(RichText::new("Remove").color(ACCENT_ROSE)).clicked() {
            del_clicked = true;
            ui.close_menu();
        }
    });

    (sel_clicked, del_clicked, ren_clicked)
}

fn render_strip_status_row(ui: &mut Ui, info: &StripRuntimeInfo, accent: Color32) {
    ui.horizontal(|ui| {
        render_strip_status_pill(ui, info, accent);
    });
}

fn render_strip_status_pill(ui: &mut Ui, info: &StripRuntimeInfo, accent: Color32) {
    let (txt, col) = if info.device_dropped {
        ("DROPPED — Reconnecting...".to_string(), ACCENT_ROSE)
    } else if info.format_tag.is_empty() {
        ("Idle — Select source".to_string(), TEXT_MUTED)
    } else if info.format_tag.contains("5.1") || info.format_tag.contains("7.1") {
        (info.format_tag.clone(), ACCENT_EMERALD)
    } else {
        (info.format_tag.clone(), accent)
    };

    let lbl = Frame::new()
        .fill(Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 22))
        .stroke(Stroke::new(0.8_f32, col))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(txt).monospace().size(9.0).strong().color(col));
        })
        .response;

    if let Some(ref e) = info.error {
        lbl.on_hover_text(e);
    }
}

/// Wrapping dynamic output bus route pill selector supporting 1 to dozens of output buses!
fn render_dynamic_route_grid(
    ui: &mut Ui,
    buses: &[(u64, String)],
    routed_ids: &mut Vec<u64>,
    locked: bool,
) -> bool {
    let mut changed = false;
    ui.label(
        RichText::new("ROUTE TO OUTPUTS")
            .size(8.5)
            .strong()
            .color(TEXT_MUTED),
    );
    ScrollArea::vertical()
        .id_salt(ui.next_auto_id())
        .max_height(50.0)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                for (bid, bname) in buses {
                    let on = routed_ids.contains(bid);
                    if pill_toggle(ui, bname, on, ACCENT_EMERALD, Vec2::new(42.0, 20.0), locked)
                        .clicked()
                        && !locked
                    {
                        if on {
                            routed_ids.retain(|id| id != bid);
                        } else {
                            routed_ids.push(*bid);
                        }
                        changed = true;
                    }
                }
            });
        });
    changed
}

fn render_empty_panel_card(
    ui: &mut Ui,
    size: Vec2,
    accent: Color32,
    title: &str,
    hint: &str,
) {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_min_size(Vec2::new((size.x - 32.0).max(160.0), (size.y - 32.0).max(300.0)));
                ui.add_space(120.0);
                ui.label(RichText::new(title).size(14.0).strong().color(accent));
                ui.add_space(6.0);
                ui.label(RichText::new(hint).size(10.5).color(TEXT_MUTED));
            });
        });
}

// ================================================================================================
// ELEVATED WINDOWS VIRTUAL DEVICE HELPER LAUNCHER (STANDARD WINDOWS UAC VIA ShellExecuteW)
// ================================================================================================

fn find_cleanup_helper_exe() -> Result<PathBuf, String> {
    let exe_name = "mixxyvox-audio-cleanup.exe";
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(exe_name);
            if sibling.exists() {
                return Ok(sibling);
            }
            // Fallback when running via `cargo run` (debug) while release binary exists
            if let Some(target_dir) = dir.parent() {
                for sub in ["release", "debug"] {
                    let cand = target_dir.join(sub).join(exe_name);
                    if cand.exists() {
                        return Ok(cand);
                    }
                }
            }
        }
    }
    let dist_cand = PathBuf::from("dist").join(exe_name);
    if dist_cand.exists() {
        return Ok(dist_cand);
    }
    Err(format!(
        "Could not locate {exe_name} next to mixxyvox-banana.exe (run `cargo build --release`)"
    ))
}

fn cleanup_log_path() -> PathBuf {
    default_config_path()
        .parent()
        .map(|p| p.join("audio_cleanup_log.txt"))
        .unwrap_or_else(|| PathBuf::from("audio_cleanup_log.txt"))
}

fn launch_virtual_device_plan(
    drafts: &[VirtualDeviceDraft],
    mic_drafts: &[VirtualMicDraft],
    disable_virtual_recording: bool,
) -> Result<String, String> {
    #[derive(serde::Serialize)]
    struct PlanItem<'a> {
        id: &'a str,
        enabled: bool,
        name: &'a str,
        set_default: bool,
    }
    #[derive(serde::Serialize)]
    struct MicPlanItem<'a> {
        endpoint_id: &'a str,
        pnp_instance_id: &'a str,
        enabled: bool,
        name: &'a str,
        set_default: bool,
    }
    #[derive(serde::Serialize)]
    struct Plan<'a> {
        devices: Vec<PlanItem<'a>>,
        virtual_mics: Vec<MicPlanItem<'a>>,
        disable_virtual_recording: bool,
    }

    let helper = find_cleanup_helper_exe()?;
    let plan_path = default_config_path()
        .parent()
        .map(|p| p.join("virtual_device_plan.json"))
        .unwrap_or_else(|| PathBuf::from("virtual_device_plan.json"));
    if let Some(p) = plan_path.parent() {
        let _ = std::fs::create_dir_all(p);
    }

    let plan = Plan {
        devices: drafts
            .iter()
            .map(|d| PlanItem {
                id: &d.id,
                enabled: d.enabled,
                name: &d.name,
                set_default: d.set_default,
            })
            .collect(),
        virtual_mics: mic_drafts
            .iter()
            .map(|m| MicPlanItem {
                endpoint_id: &m.endpoint_id,
                pnp_instance_id: &m.pnp_instance_id,
                enabled: m.enabled,
                name: &m.name,
                set_default: m.set_default,
            })
            .collect(),
        disable_virtual_recording,
    };
    let json = serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?;
    std::fs::write(&plan_path, json).map_err(|e| format!("Failed writing plan: {e}"))?;

    let log_path = cleanup_log_path();
    let args = format!(
        "--apply-plan \"{}\" --log \"{}\"",
        plan_path.display(),
        log_path.display()
    );
    shell_execute_runas_wait(&helper, &args)?;
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    Ok(log)
}

fn find_driver_build_dir() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join("driver"));
            candidates.push(dir.join("driver").join("build"));
        }
    }
    candidates.push(PathBuf::from("driver").join("build"));
    candidates.push(PathBuf::from("driver"));
    for c in candidates {
        if c.join("mixxyvox_vad.inf").exists() {
            return Ok(c);
        }
    }
    Err("Could not locate driver/build/mixxyvox_vad.inf".to_string())
}

fn launch_install_mixxyvox_driver() -> Result<String, String> {
    let helper = find_cleanup_helper_exe()?;
    let drv_dir = find_driver_build_dir()?;
    let log_path = cleanup_log_path();
    let args = format!(
        "--install-driver \"{}\" --log \"{}\"",
        drv_dir.display(),
        log_path.display()
    );
    shell_execute_runas_wait(&helper, &args)?;
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    Ok(log)
}

fn launch_create_virtual_mic(name: &str) -> Result<String, String> {
    let helper = find_cleanup_helper_exe()?;
    let drv_dir = find_driver_build_dir()?;
    let log_path = cleanup_log_path();
    let safe_name = name.replace('"', "");
    let args = format!(
        "--create-mic \"{}\" \"{}\" --log \"{}\"",
        drv_dir.display(),
        safe_name,
        log_path.display()
    );
    shell_execute_runas_wait(&helper, &args)?;
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    Ok(log)
}

fn launch_remove_virtual_mic(pnp_instance_id: &str) -> Result<String, String> {
    let helper = find_cleanup_helper_exe()?;
    let log_path = cleanup_log_path();
    let args = format!(
        "--remove-mic \"{}\" --log \"{}\"",
        pnp_instance_id.replace('"', ""),
        log_path.display()
    );
    shell_execute_runas_wait(&helper, &args)?;
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    Ok(log)
}

#[cfg(windows)]
fn shell_execute_runas_wait(exe: &PathBuf, args: &str) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, GetLastError, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };

    let verb = HSTRING::from("runas");
    let file = HSTRING::from(exe.to_string_lossy().as_ref());
    let params = HSTRING::from(args);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: Default::default(),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        lpDirectory: PCWSTR::null(),
        nShow: 0, // SW_HIDE
        ..Default::default()
    };

    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if ok.is_err() {
        let err = unsafe { GetLastError().0 };
        return Err(format!(
            "UAC elevation cancelled or failed (Win32 error {err})"
        ));
    }

    if !sei.hProcess.is_invalid() {
        unsafe {
            let wait = WaitForSingleObject(sei.hProcess, INFINITE);
            let mut exit_code = 0u32;
            let _ = GetExitCodeProcess(sei.hProcess, &mut exit_code);
            let _ = CloseHandle(sei.hProcess);
            if wait != WAIT_OBJECT_0 || exit_code != 0 {
                return Err(format!(
                    "Helper exited with code {exit_code} (see {})",
                    cleanup_log_path().display()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn shell_execute_runas_wait(_exe: &PathBuf, _args: &str) -> Result<(), String> {
    Err("Windows-only helper".to_string())
}

// ================================================================================================
// CONFIG PERSISTENCE & FORMATTING HELPERS
// ================================================================================================

fn default_config_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata)
            .join("MixxyVoxBanana")
            .join("config.json")
    } else {
        PathBuf::from("mixxyvox-config.json")
    }
}

fn load_config(path: &PathBuf) -> Option<MixerConfig> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut cfg: MixerConfig = serde_json::from_str(&text).ok()?;
    cfg.normalize();
    Some(cfg)
}

fn save_config(path: &PathBuf, cfg: &MixerConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    std::fs::write(path, json)
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

fn format_mmss(secs: f32) -> String {
    let total = secs.max(0.0) as u32;
    format!("{:02}:{:02}", total / 60, total % 60)
}
