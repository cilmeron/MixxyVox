//! Reversible Windows virtual audio endpoint manager & 5.1 configuration helper for VoxMix Banana 5.1.
//!
//! Modes:
//!   - Default mode (no flags): keeps ONLY the single 5.1 virtual playback device (`VoxMix 5.1`),
//!     disables all 17 extra VB-Audio / Voicemeeter endpoints, sets 5.1 Surround (0x3F, 48kHz), and sets default.
//!   - `--apply-plan <path.json>`: applies a custom multi-device JSON plan from VoxMix's Virtual Devices UI
//!     (choose how many Windows 5.1 virtual devices exist, custom names, 5.1 format, and default device).
//!   - `--restore`: re-enables all previously hidden VB-Audio / Voicemeeter endpoints and restores original names.

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let restore = args.iter().any(|a| a == "--restore");
    let plan_path = args
        .windows(2)
        .find(|w| w[0] == "--apply-plan")
        .map(|w| w[1].clone());
    let log_path = args
        .windows(2)
        .find(|w| w[0] == "--log")
        .map(|w| w[1].clone());

    let mut log = String::new();
    let res = if let Some(ref pp) = plan_path {
        win_cleanup::run_apply_plan(pp, &mut log)
    } else {
        win_cleanup::run_cleanup(restore, &mut log)
    };
    if let Err(ref e) = res {
        log.push_str(&format!("ERROR: {e}\n"));
    }

    print!("{log}");
    if let Some(p) = log_path {
        let _ = std::fs::write(&p, &log);
    }

    if res.is_err() {
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("voxmix-audio-cleanup is Windows-only.");
}

#[cfg(windows)]
mod win_cleanup {
    use serde::Deserialize;
    use std::ffi::c_void;
    use std::fmt::Write as _;
    use windows::core::{interface, GUID, HRESULT, HSTRING, PCWSTR, PROPVARIANT};
    use windows::Win32::Devices::FunctionDiscovery::{
        PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName,
    };
    use windows::Win32::Media::Audio::{
        eAll, eCapture, eCommunications, eConsole, eMultimedia, IMMDeviceEnumerator,
        MMDeviceEnumerator, DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED,
        WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
    };
    use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize,
        CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

    const CLSID_POLICY_CONFIG_CLIENT: GUID =
        GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const KSDATAFORMAT_SUBTYPE_PCM_GUID: GUID =
        GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_GUID: GUID =
        GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    const PKEY_AUDIO_ENDPOINT_PHYSICAL_SPEAKERS: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e),
        pid: 3,
    };
    const PKEY_AUDIO_ENDPOINT_FULL_RANGE_SPEAKERS: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e),
        pid: 6,
    };

    const KEEP_51_ENDPOINT_ID: &str =
        "{0.0.0.00000000}.{b4c85f39-73c1-43ba-9890-d61376ac7fc6}";

    #[derive(Debug, Deserialize)]
    struct VirtualDevicePlan {
        devices: Vec<VirtualDevicePlanItem>,
        #[serde(default)]
        disable_virtual_recording: bool,
    }

    #[derive(Debug, Deserialize)]
    struct VirtualDevicePlanItem {
        id: String,
        enabled: bool,
        name: String,
        #[serde(default)]
        set_default: bool,
    }

    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn get_mix_format(&self, device_id: PCWSTR, pp_format: *mut *mut c_void) -> HRESULT;
        fn get_device_format(
            &self,
            device_id: PCWSTR,
            b_default: i32,
            pp_format: *mut *mut c_void,
        ) -> HRESULT;
        fn reset_device_format(&self, device_id: PCWSTR) -> HRESULT;
        fn set_device_format(
            &self,
            device_id: PCWSTR,
            p_endpoint_format: *const WAVEFORMATEX,
            p_mix_format: *const WAVEFORMATEX,
        ) -> HRESULT;
        fn get_processing_period(
            &self,
            device_id: PCWSTR,
            b_default: i32,
            default_period: *mut i64,
            min_period: *mut i64,
        ) -> HRESULT;
        fn set_processing_period(&self, device_id: PCWSTR, period: *mut i64) -> HRESULT;
        fn get_share_mode(&self, device_id: PCWSTR, p_mode: *mut c_void) -> HRESULT;
        fn set_share_mode(&self, device_id: PCWSTR, p_mode: *mut c_void) -> HRESULT;
        fn get_property_value(
            &self,
            device_id: PCWSTR,
            b_fx_store: i32,
            key: *const PROPERTYKEY,
            val: *mut PROPVARIANT,
        ) -> HRESULT;
        fn set_property_value(
            &self,
            device_id: PCWSTR,
            b_fx_store: i32,
            key: *const PROPERTYKEY,
            val: *const PROPVARIANT,
        ) -> HRESULT;
        fn set_default_endpoint(&self, device_id: PCWSTR, role: u32) -> HRESULT;
        fn set_endpoint_visibility(&self, device_id: PCWSTR, b_visible: i32) -> HRESULT;
    }

    pub(crate) unsafe fn propvariant_from_lpwstr(s: &str) -> PROPVARIANT {
        #[repr(C)]
        struct RawPropVariantLpwstr {
            vt: u16,
            w_reserved1: u16,
            w_reserved2: u16,
            w_reserved3: u16,
            pwsz_val: *mut u16,
            _pad: usize,
        }
        const _: () = assert!(
            std::mem::size_of::<RawPropVariantLpwstr>() == std::mem::size_of::<PROPVARIANT>()
        );

        let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = wide.len() * std::mem::size_of::<u16>();
        let mem = CoTaskMemAlloc(byte_len) as *mut u16;
        assert!(!mem.is_null(), "CoTaskMemAlloc failed");
        std::ptr::copy_nonoverlapping(wide.as_ptr(), mem, wide.len());

        let raw = RawPropVariantLpwstr {
            vt: VT_LPWSTR.0,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            pwsz_val: mem,
            _pad: 0,
        };
        std::mem::transmute::<RawPropVariantLpwstr, PROPVARIANT>(raw)
    }

    unsafe fn configure_endpoint_as_51(policy: &IPolicyConfig, wide_id: &HSTRING, log: &mut String) {
        let pv_mask = PROPVARIANT::from(0x3Fu32);
        let hr_sp1 = policy.set_property_value(
            PCWSTR(wide_id.as_ptr()),
            0,
            &PKEY_AUDIO_ENDPOINT_PHYSICAL_SPEAKERS,
            &pv_mask,
        );
        let hr_sp2 = policy.set_property_value(
            PCWSTR(wide_id.as_ptr()),
            0,
            &PKEY_AUDIO_ENDPOINT_FULL_RANGE_SPEAKERS,
            &pv_mask,
        );

        let dev_fmt = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: 6,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 48_000 * 12,
                nBlockAlign: 12,
                wBitsPerSample: 16,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 16,
            },
            dwChannelMask: 0x3F,
            SubFormat: KSDATAFORMAT_SUBTYPE_PCM_GUID,
        };
        let mix_fmt = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: 6,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 48_000 * 24,
                nBlockAlign: 24,
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 32,
            },
            dwChannelMask: 0x3F,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_GUID,
        };
        let hr_fmt = policy.set_device_format(
            PCWSTR(wide_id.as_ptr()),
            (&dev_fmt as *const WAVEFORMATEXTENSIBLE) as *const WAVEFORMATEX,
            (&mix_fmt as *const WAVEFORMATEXTENSIBLE) as *const WAVEFORMATEX,
        );
        let _ = writeln!(
            log,
            "  5.1 (0x3F, 48kHz) -> phys={:#010X} full={:#010X} fmt={:#010X}",
            hr_sp1.0, hr_sp2.0, hr_fmt.0
        );
    }

    pub fn run_apply_plan(plan_path: &str, log: &mut String) -> Result<(), String> {
        let text = std::fs::read_to_string(plan_path)
            .map_err(|e| format!("Failed to read plan '{plan_path}': {e}"))?;
        let plan: VirtualDevicePlan =
            serde_json::from_str(&text).map_err(|e| format!("Invalid plan JSON: {e}"))?;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let res = run_apply_plan_inner(&plan, log);
            CoUninitialize();
            res
        }
    }

    unsafe fn run_apply_plan_inner(plan: &VirtualDevicePlan, log: &mut String) -> Result<(), String> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;
        let policy: IPolicyConfig =
            CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
                .map_err(|e| format!("IPolicyConfig failed: {e}"))?;

        let mut enabled_n = 0usize;
        let mut disabled_n = 0usize;

        for item in &plan.devices {
            let wide_id = HSTRING::from(item.id.as_str());
            if item.enabled {
                let hr_v = policy.set_endpoint_visibility(PCWSTR(wide_id.as_ptr()), 1);
                let _ = writeln!(log, "ENABLE  {} -> '{}' vis={:#010X}", item.id, item.name, hr_v.0);
                if !item.name.trim().is_empty() {
                    let pv_name = propvariant_from_lpwstr(item.name.trim());
                    let hr_r = policy.set_property_value(
                        PCWSTR(wide_id.as_ptr()),
                        0,
                        &PKEY_Device_DeviceDesc,
                        &pv_name,
                    );
                    let _ = writeln!(log, "  RENAME -> '{}' hr={:#010X}", item.name.trim(), hr_r.0);
                }
                configure_endpoint_as_51(&policy, &wide_id, log);
                if item.set_default {
                    let h0 = policy.set_default_endpoint(PCWSTR(wide_id.as_ptr()), eConsole.0 as u32);
                    let h1 = policy.set_default_endpoint(PCWSTR(wide_id.as_ptr()), eMultimedia.0 as u32);
                    let h2 = policy.set_default_endpoint(PCWSTR(wide_id.as_ptr()), eCommunications.0 as u32);
                    let _ = writeln!(log, "  DEFAULT -> {:#010X}/{:#010X}/{:#010X}", h0.0, h1.0, h2.0);
                }
                enabled_n += 1;
            } else {
                let hr_v = policy.set_endpoint_visibility(PCWSTR(wide_id.as_ptr()), 0);
                let _ = writeln!(log, "DISABLE {} -> vis={:#010X}", item.id, hr_v.0);
                disabled_n += 1;
            }
        }

        if plan.disable_virtual_recording {
            let mask = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0);
            if let Ok(col) = enumerator.EnumAudioEndpoints(eCapture, mask) {
                if let Ok(cnt) = col.GetCount() {
                    for i in 0..cnt {
                        let Ok(dev) = col.Item(i) else { continue };
                        let Ok(pw) = dev.GetId() else { continue };
                        let id = pw.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(pw.0 as *const _));
                        let name = dev
                            .OpenPropertyStore(STGM_READ)
                            .ok()
                            .and_then(|st| st.GetValue(&PKEY_Device_FriendlyName).ok())
                            .map(|p| p.to_string())
                            .unwrap_or_default();
                        let low = name.to_lowercase();
                        if low.contains("voicemeeter") || low.contains("vb-audio") || low.contains("voxmix") {
                            let wid = HSTRING::from(id.as_str());
                            let _ = policy.set_endpoint_visibility(PCWSTR(wid.as_ptr()), 0);
                        }
                    }
                }
            }
        }

        let _ = writeln!(log, "PLAN APPLIED: enabled={enabled_n}, disabled={disabled_n}");
        Ok(())
    }

    pub fn run_cleanup(restore: bool, log: &mut String) -> Result<(), String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let res = run_inner(restore, log);
            CoUninitialize();
            res
        }
    }

    unsafe fn run_inner(restore: bool, log: &mut String) -> Result<(), String> {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("IMMDeviceEnumerator failed: {e}"))?;
        let policy: IPolicyConfig =
            CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
                .map_err(|e| format!("IPolicyConfig failed: {e}"))?;

        let mask = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0);
        let col = enumerator
            .EnumAudioEndpoints(eAll, mask)
            .map_err(|e| format!("EnumAudioEndpoints failed: {e}"))?;
        let count = col.GetCount().map_err(|e| format!("GetCount failed: {e}"))?;

        let mut kept_found = false;
        let mut disabled_count = 0usize;
        let mut enabled_count = 0usize;

        for i in 0..count {
            let Ok(dev) = col.Item(i) else { continue };
            let Ok(pwstr) = dev.GetId() else { continue };
            let id = pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pwstr.0 as *const _));

            let name = dev
                .OpenPropertyStore(STGM_READ)
                .ok()
                .and_then(|st| st.GetValue(&PKEY_Device_FriendlyName).ok())
                .map(|p| p.to_string())
                .unwrap_or_default();

            let is_keep = id.eq_ignore_ascii_case(KEEP_51_ENDPOINT_ID);
            let lower = name.to_lowercase();
            let is_vb_virtual = lower.contains("voicemeeter")
                || lower.contains("vb-audio")
                || lower.contains("voxmix")
                || lower.contains("virtual cable");

            if !is_vb_virtual && !is_keep {
                continue;
            }

            let wide_id = HSTRING::from(id.as_str());

            if restore {
                let hr = policy.set_endpoint_visibility(PCWSTR(wide_id.as_ptr()), 1);
                let _ = writeln!(log, "ENABLE  {id} | {name} -> hr={:#010X}", hr.0);
                if hr.is_ok() {
                    enabled_count += 1;
                }
                if is_keep {
                    let pv = propvariant_from_lpwstr("Voicemeeter Input");
                    let hr_rn = policy.set_property_value(
                        PCWSTR(wide_id.as_ptr()),
                        0,
                        &PKEY_Device_DeviceDesc,
                        &pv,
                    );
                    let _ = writeln!(log, "RENAME  {id} -> 'Voicemeeter Input' hr={:#010X}", hr_rn.0);
                }
            } else if is_keep {
                kept_found = true;
                let hr_vis = policy.set_endpoint_visibility(PCWSTR(wide_id.as_ptr()), 1);
                let _ = writeln!(log, "KEEP    {id} | {name} | vis hr={:#010X}", hr_vis.0);

                let pv_name = propvariant_from_lpwstr("VoxMix 5.1");
                let hr_rn = policy.set_property_value(
                    PCWSTR(wide_id.as_ptr()),
                    0,
                    &PKEY_Device_DeviceDesc,
                    &pv_name,
                );
                let _ = writeln!(log, "RENAME  -> 'VoxMix 5.1' (VT_LPWSTR) hr={:#010X}", hr_rn.0);

                configure_endpoint_as_51(&policy, &wide_id, log);

                let hr_d0 = policy.set_default_endpoint(PCWSTR(wide_id.as_ptr()), eConsole.0 as u32);
                let hr_d1 =
                    policy.set_default_endpoint(PCWSTR(wide_id.as_ptr()), eMultimedia.0 as u32);
                let hr_d2 = policy
                    .set_default_endpoint(PCWSTR(wide_id.as_ptr()), eCommunications.0 as u32);
                let _ = writeln!(
                    log,
                    "DEFAULT -> Console={:#010X} Multimedia={:#010X} Comm={:#010X}",
                    hr_d0.0, hr_d1.0, hr_d2.0
                );

                let verified_name = dev
                    .OpenPropertyStore(STGM_READ)
                    .ok()
                    .and_then(|st| st.GetValue(&PKEY_Device_FriendlyName).ok())
                    .map(|p| p.to_string())
                    .unwrap_or_default();
                let _ = writeln!(log, "VERIFY  FriendlyName = '{verified_name}'");
            } else {
                let hr = policy.set_endpoint_visibility(PCWSTR(wide_id.as_ptr()), 0);
                let _ = writeln!(log, "DISABLE {id} | {name} -> hr={:#010X}", hr.0);
                if hr.is_ok() {
                    disabled_count += 1;
                }
            }
        }

        if restore {
            let _ = writeln!(log, "DONE (RESTORE): re-enabled {enabled_count} endpoints.");
        } else {
            let _ = writeln!(
                log,
                "DONE (CLEANUP): kept_51={kept_found}, disabled={disabled_count} extra virtual endpoints."
            );
            if !kept_found {
                return Err("Expected 5.1 Voicemeeter Input endpoint was not found!".to_string());
            }
        }

        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::win_cleanup::propvariant_from_lpwstr;

    #[test]
    fn propvariant_lpwstr_roundtrip() {
        unsafe {
            let pv = propvariant_from_lpwstr("VoxMix 5.1");
            assert_eq!(pv.to_string(), "VoxMix 5.1");
            drop(pv);
        }
    }
}
