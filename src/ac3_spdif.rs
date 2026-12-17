//! Real-time Dolby Digital (AC-3 5.1) encoder & IEC 61937 S/PDIF burst framer for TOSLINK output.
//!
//! Pipeline:
//!   6-ch 48 kHz f32 PCM in Windows `SPEAKER_5POINT1` order (`FL, FR, FC, LFE, RL, RR`)
//!     -> Remap to ATSC A/52 canonical 5.1 order (`L, C, R, Ls, Rs, LFE`)
//!     -> Encode exact 1536-sample frame (32 ms) via pure-Rust `vuio-codec-ac3` (`acmod=7, lfeon=1`)
//!     -> Pack into 6144-byte IEC 61937-3 S/PDIF burst (`Pa=0xF872, Pb=0x4E1F, Pc=0x0001, Pd=bits`)
//!     -> Stream bit-exact over WASAPI Exclusive Mode to optical TOSLINK endpoint.

use crate::dsp::Frame51;
use crate::model::{CH_FC, CH_FL, CH_FR, CH_LFE, CH_RL, CH_RR, SAMPLE_RATE};
use std::time::Instant;
use vuio_codec_ac3::encoder::{make_encoder_with_metadata, MetadataParams};
use vuio_codec_core::{
    AudioFrame, ChannelLayout, CodecId, CodecParameters, Encoder, Frame, SampleFormat,
};

/// Exact PCM frames per AC-3 syncframe (6 blocks × 256 samples = 32.0 ms at 48 kHz).
pub const AC3_FRAME_SAMPLES: usize = 1536;
/// Exact IEC 61937 S/PDIF burst length in bytes for one 48 kHz AC-3 frame (1536 stereo 16-bit frames).
pub const IEC61937_AC3_BURST_BYTES: usize = AC3_FRAME_SAMPLES * 4; // 6144 bytes

const IEC61937_PA: u16 = 0xF872;
const IEC61937_PB: u16 = 0x4E1F;
/// IEC 61937-3 Data Type 1 = AC-3 (bsmod=0, error=0).
const IEC61937_PC_AC3: u16 = 0x0001;

pub struct Ac3SpdifEncoder {
    encoder: Box<dyn Encoder>,
    bitrate_kbps: u32,
    /// Interleaved f32 bytes in AC-3 channel order (L, C, R, Ls, Rs, LFE) for one 1536-sample frame.
    pcm_bytes: Vec<u8>,
    frames_queued: usize,
    pts: i64,
    pub total_frames_encoded: u64,
    pub last_encode_ms: f32,
}

impl Ac3SpdifEncoder {
    /// Creates a real-time 48 kHz 5.1 Dolby Digital (AC-3) encoder (640 kbps or 448 kbps).
    pub fn new(bitrate_kbps: u32) -> Result<Self, String> {
        let mut params = CodecParameters::audio(CodecId::new("ac3"));
        params.sample_rate = Some(SAMPLE_RATE);
        params.channels = Some(6);
        params.channel_layout = Some(ChannelLayout::Surround51);
        params.sample_format = Some(SampleFormat::F32);
        params.bit_rate = Some((bitrate_kbps as u64) * 1000);

        // Dolby Digital Live standard metadata:
        // dialnorm = 31 means 0 dB dialogue attenuation on AVRs (full unity loudness, no unexpected -4dB drop!)
        let mut meta = MetadataParams::default();
        meta.dialnorm = 31;
        meta.cmixlev = 0; // -3.0 dB center downmix
        meta.surmixlev = 0; // -3.0 dB surround downmix
        meta.origbs = true;

        let encoder = make_encoder_with_metadata(&params, meta)
            .map_err(|e| format!("AC-3 5.1 encoder init failed: {e}"))?;

        Ok(Self {
            encoder,
            bitrate_kbps,
            pcm_bytes: Vec::with_capacity(AC3_FRAME_SAMPLES * 6 * 4),
            frames_queued: 0,
            pts: 0,
            total_frames_encoded: 0,
            last_encode_ms: 0.0,
        })
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps
    }

    /// Pushes 5.1 frames (Windows order: FL, FR, FC, LFE, RL, RR).
    /// Whenever 1536 frames accumulate, encodes one AC-3 syncframe and pushes its 6144-byte IEC 61937 burst.
    pub fn push_frames_into_bursts(
        &mut self,
        frames: &[Frame51],
        out_bursts: &mut Vec<[u8; IEC61937_AC3_BURST_BYTES]>,
    ) -> Result<(), String> {
        for f in frames {
            // Remap Windows SPEAKER_5POINT1 (FL, FR, FC, LFE, RL, RR)
            //   -> ATSC A/52 AC-3 5.1 (L, C, R, Ls, Rs, LFE)
            let ac3_order = [
                f[CH_FL],
                f[CH_FC],
                f[CH_FR],
                f[CH_RL],
                f[CH_RR],
                f[CH_LFE],
            ];
            for sample in ac3_order {
                self.pcm_bytes
                    .extend_from_slice(&sample.clamp(-1.0, 1.0).to_le_bytes());
            }
            self.frames_queued += 1;

            if self.frames_queued == AC3_FRAME_SAMPLES {
                let burst = self.encode_one_burst()?;
                out_bursts.push(burst);
            }
        }
        Ok(())
    }

    fn encode_one_burst(&mut self) -> Result<[u8; IEC61937_AC3_BURST_BYTES], String> {
        let t0 = Instant::now();
        let data = std::mem::replace(
            &mut self.pcm_bytes,
            Vec::with_capacity(AC3_FRAME_SAMPLES * 6 * 4),
        );
        self.frames_queued = 0;

        let audio = AudioFrame {
            samples: AC3_FRAME_SAMPLES as u32,
            pts: Some(self.pts),
            data: vec![data],
        };
        self.pts += AC3_FRAME_SAMPLES as i64;

        self.encoder
            .send_frame(&Frame::Audio(audio))
            .map_err(|e| format!("AC-3 send_frame error: {e}"))?;

        // Flush immediately on exact 1536-sample boundary to avoid multi-frame batching latency (32 ms total!)
        self.encoder
            .flush()
            .map_err(|e| format!("AC-3 flush error: {e}"))?;

        let packet = self
            .encoder
            .receive_packet()
            .map_err(|e| format!("AC-3 receive_packet error: {e}"))?;

        let burst = pack_ac3_into_iec61937(&packet.data)?;
        self.total_frames_encoded += 1;
        self.last_encode_ms = t0.elapsed().as_secs_f32() * 1000.0;
        Ok(burst)
    }
}

/// Packs one raw ATSC A/52 AC-3 syncframe (starting with 0x0B 0x77) into a 6144-byte IEC 61937-3 S/PDIF burst.
pub fn pack_ac3_into_iec61937(ac3_frame: &[u8]) -> Result<[u8; IEC61937_AC3_BURST_BYTES], String> {
    if ac3_frame.len() < 4 || ac3_frame[0] != 0x0B || ac3_frame[1] != 0x77 {
        return Err(format!(
            "Invalid AC-3 syncword (len={}, prefix={:02X?})",
            ac3_frame.len(),
            &ac3_frame[..ac3_frame.len().min(4)]
        ));
    }
    if ac3_frame.len() + 8 > IEC61937_AC3_BURST_BYTES {
        return Err(format!(
            "AC-3 frame too large for IEC 61937 burst ({} bytes)",
            ac3_frame.len()
        ));
    }

    let mut burst = [0u8; IEC61937_AC3_BURST_BYTES];

    // IEC 61937 preamble: Pa, Pb, Pc, Pd (little-endian 16-bit S/PDIF words)
    let payload_bits = (ac3_frame.len() * 8) as u16;
    burst[0..2].copy_from_slice(&IEC61937_PA.to_le_bytes());
    burst[2..4].copy_from_slice(&IEC61937_PB.to_le_bytes());
    burst[4..6].copy_from_slice(&IEC61937_PC_AC3.to_le_bytes());
    burst[6..8].copy_from_slice(&payload_bits.to_le_bytes());

    // IEC 61937-3 AC-3 payload byte order:
    // Each big-endian 16-bit pair (b0, b1) from the AC-3 bitstream is packed as u16 = (b0<<8)|b1
    // and written into little-endian WASAPI 16-bit PCM memory as [b1, b0].
    let mut out_idx = 8;
    let mut chunks = ac3_frame.chunks_exact(2);
    for pair in &mut chunks {
        burst[out_idx] = pair[1];
        burst[out_idx + 1] = pair[0];
        out_idx += 2;
    }
    if let Some(&rem) = chunks.remainder().first() {
        burst[out_idx] = 0;
        burst[out_idx + 1] = rem;
    }

    Ok(burst)
}

/// Unpacks an IEC 61937-3 S/PDIF burst back into a raw AC-3 syncframe (used in verification tests).
pub fn unpack_ac3_from_iec61937(burst: &[u8]) -> Result<Vec<u8>, String> {
    if burst.len() != IEC61937_AC3_BURST_BYTES {
        return Err(format!("Unexpected burst size {}", burst.len()));
    }
    let pa = u16::from_le_bytes([burst[0], burst[1]]);
    let pb = u16::from_le_bytes([burst[2], burst[3]]);
    let pc = u16::from_le_bytes([burst[4], burst[5]]);
    let pd_bits = u16::from_le_bytes([burst[6], burst[7]]) as usize;

    if pa != IEC61937_PA || pb != IEC61937_PB {
        return Err(format!("Bad IEC 61937 sync: Pa={pa:#06X} Pb={pb:#06X}"));
    }
    if (pc & 0x001F) != 0x0001 {
        return Err(format!("Not an AC-3 burst: Pc={pc:#06X}"));
    }
    let byte_len = pd_bits / 8;
    if byte_len + 8 > burst.len() {
        return Err(format!("Invalid Pd length {byte_len} bytes"));
    }

    let mut out = Vec::with_capacity(byte_len);
    for i in (0..byte_len).step_by(2) {
        let lo = burst[8 + i];
        let hi = burst[8 + i + 1];
        out.push(hi);
        if i + 1 < byte_len {
            out.push(lo);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;
    use vuio_codec_ac3::decoder::{make_decoder, verify_packet_crc};
    use vuio_codec_core::{Packet, TimeBase};

    #[test]
    fn test_ac3_51_realtime_encode_iec61937_roundtrip_and_channel_separation() {
        let mut enc = Ac3SpdifEncoder::new(640).expect("640 kbps 5.1 AC-3 encoder");

        // Build 3 frames (4608 samples = 96 ms) where ONLY Front Left (440 Hz),
        // Center (1000 Hz), and Rear Right (2200 Hz) carry energy, while FR, RL, LFE are silent.
        let total = AC3_FRAME_SAMPLES * 3;
        let mut input = vec![[0.0f32; 6]; total];
        for (i, f) in input.iter_mut().enumerate() {
            let t = i as f32 / SAMPLE_RATE as f32;
            f[CH_FL] = (t * TAU * 440.0).sin() * 0.4;
            f[CH_FC] = (t * TAU * 1000.0).sin() * 0.4;
            f[CH_RR] = (t * TAU * 2200.0).sin() * 0.4;
            // CH_FR, CH_LFE, CH_RL remain silent!
        }

        let mut bursts = Vec::new();
        enc.push_frames_into_bursts(&input, &mut bursts)
            .expect("encode 3 bursts");
        assert_eq!(bursts.len(), 3, "should emit 3 immediate 32ms IEC 61937 bursts");

        // Verify IEC 61937 burst header & ATSC A/52 dual CRC-16 on every burst
        let mut dec_params = CodecParameters::audio(CodecId::new("ac3"));
        dec_params.sample_rate = Some(SAMPLE_RATE);
        dec_params.channels = Some(6);
        let mut dec = make_decoder(&dec_params).expect("AC-3 decoder");

        let mut decoded_ch_energy = [0.0f64; 6];
        for (idx, burst) in bursts.iter().enumerate() {
            assert_eq!(burst.len(), 6144);
            // Verify raw preamble words on wire
            assert_eq!(u16::from_le_bytes([burst[0], burst[1]]), 0xF872);
            assert_eq!(u16::from_le_bytes([burst[2], burst[3]]), 0x4E1F);
            assert_eq!(u16::from_le_bytes([burst[4], burst[5]]), 0x0001);
            assert_eq!(u16::from_le_bytes([burst[6], burst[7]]), 2560 * 8); // 640 kbps = 2560 bytes

            let raw_ac3 = unpack_ac3_from_iec61937(burst).expect("unpack IEC 61937");
            assert_eq!(raw_ac3.len(), 2560, "640 kbps @ 48kHz AC-3 frame must be 2560 bytes");
            assert_eq!(&raw_ac3[0..2], &[0x0B, 0x77], "AC-3 syncword");
            let crc = verify_packet_crc(&raw_ac3).expect("ATSC A/52 CRC check must succeed");
            assert_eq!(crc.crc1_ok, Some(true), "AC-3 crc1 must pass");
            assert_eq!(crc.crc2_ok, Some(true), "AC-3 crc2 must pass");

            // Decode packet back to 6ch S16LE WAVE-order PCM (FL, FR, FC, LFE, RL, RR)
            let pkt = Packet::new(0, TimeBase::new(1, SAMPLE_RATE as i64), raw_ac3);
            dec.send_packet(&pkt).expect("decode send_packet");
            let frame = dec.receive_frame().expect("decode receive_frame");
            if let Frame::Audio(af) = frame {
                if idx >= 1 {
                    let bytes = &af.data[0];
                    for s in bytes.chunks_exact(6 * 2) {
                        for ch in 0..6 {
                            let v = i16::from_le_bytes([s[ch * 2], s[ch * 2 + 1]]) as f64 / 32768.0;
                            decoded_ch_energy[ch] += v * v;
                        }
                    }
                }
            }
        }

        // Verify exact Windows 5.1 channel mapping:
        // FL (ch 0), FC (ch 2), RR (ch 5) must carry high energy;
        // FR (ch 1), LFE (ch 3), RL (ch 4) must remain near-silent!
        assert!(decoded_ch_energy[CH_FL] > 20.0, "FL energy too low: {:?}", decoded_ch_energy);
        assert!(decoded_ch_energy[CH_FC] > 20.0, "FC energy too low: {:?}", decoded_ch_energy);
        assert!(decoded_ch_energy[CH_RR] > 20.0, "RR energy too low: {:?}", decoded_ch_energy);
        assert!(decoded_ch_energy[CH_FR] < 1.0, "FR leaked: {:?}", decoded_ch_energy);
        assert!(decoded_ch_energy[CH_LFE] < 1.0, "LFE leaked: {:?}", decoded_ch_energy);
        assert!(decoded_ch_energy[CH_RL] < 1.0, "RL leaked: {:?}", decoded_ch_energy);
    }
}
