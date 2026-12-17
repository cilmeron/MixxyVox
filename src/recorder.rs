use crate::dsp::{downmix_51_to_stereo, Frame51, SILENT_51};
use crate::model::{
    db_to_linear, linear_to_db, RecordState, RecorderConfig, RecorderTelemetry, TransportState,
    CHANNELS_51, CH_FC, CH_FL, CH_FR, CH_LFE, CH_RL, CH_RR, SAMPLE_RATE,
};
use chrono::Local;
use crossbeam_channel::{bounded, Sender};
use std::fs::File;
use std::path::Path;
use std::thread::{self, JoinHandle};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

struct DiskRecorder {
    tx: Sender<Vec<Frame51>>,
    handle: Option<JoinHandle<()>>,
    path: String,
    samples_written: u64,
}

impl DiskRecorder {
    fn start(output_dir: &str, multichannel_51: bool) -> Result<Self, String> {
        std::fs::create_dir_all(output_dir)
            .map_err(|e| format!("Cannot create recordings folder '{output_dir}': {e}"))?;
        let stamp = Local::now().format("%Y%m%d_%H%M%S");
        let suffix = if multichannel_51 { "51ch" } else { "stereo" };
        let path = format!("{output_dir}\\MixxyVox_{stamp}_{suffix}.wav");

        let spec = hound::WavSpec {
            channels: if multichannel_51 { 6 } else { 2 },
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec)
            .map_err(|e| format!("Cannot create WAV '{path}': {e}"))?;

        let (tx, rx) = bounded::<Vec<Frame51>>(256);
        let handle = thread::Builder::new()
            .name("mixxyvox-wav-writer".into())
            .spawn(move || {
                while let Ok(block) = rx.recv() {
                    if multichannel_51 {
                        for f in block {
                            for s in f {
                                let v = (s.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                                let _ = writer.write_sample(v);
                            }
                        }
                    } else {
                        for f in block {
                            let (l, r) = downmix_51_to_stereo(&f);
                            let vl = (l.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                            let vr = (r.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                            let _ = writer.write_sample(vl);
                            let _ = writer.write_sample(vr);
                        }
                    }
                }
                let _ = writer.finalize();
            })
            .map_err(|e| format!("Failed to spawn WAV writer thread: {e}"))?;

        Ok(Self {
            tx,
            handle: Some(handle),
            path,
            samples_written: 0,
        })
    }

    fn push(&mut self, block: &[Frame51]) {
        self.samples_written += block.len() as u64;
        let _ = self.tx.try_send(block.to_vec());
    }

    fn finish(mut self) -> String {
        drop(self.tx);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.path
    }
}

pub struct CassetteDeck {
    loaded_name: Option<String>,
    samples: Vec<Frame51>,
    play_pos: usize,
    transport: TransportState,
    record_state: RecordState,
    disk_recorder: Option<DiskRecorder>,
    last_recorded_path: Option<String>,
    peak_lin: f32,
}

impl Default for CassetteDeck {
    fn default() -> Self {
        Self {
            loaded_name: None,
            samples: Vec::new(),
            play_pos: 0,
            transport: TransportState::Stopped,
            record_state: RecordState::Idle,
            disk_recorder: None,
            last_recorded_path: None,
            peak_lin: 0.0,
        }
    }
}

impl CassetteDeck {
    pub fn load_file(&mut self, path_str: &str) -> Result<(), String> {
        let path = Path::new(path_str);
        let file = File::open(path).map_err(|e| format!("Failed to open audio file: {e}"))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("Unsupported audio format: {e}"))?;

        let mut format = probed.format;
        let track = format
            .default_track()
            .ok_or_else(|| "No audio track found in file".to_string())?;
        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let src_rate = codec_params.sample_rate.unwrap_or(SAMPLE_RATE);

        let mut decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| format!("Decoder init failed: {e}"))?;

        let mut decoded_frames: Vec<Frame51> = Vec::new();
        let mut sample_buf: Option<SampleBuffer<f32>> = None;

        while let Ok(packet) = format.next_packet() {
            if packet.track_id() != track_id {
                continue;
            }
            if let Ok(audio_buf) = decoder.decode(&packet) {
                let spec = *audio_buf.spec();
                let ch_count = spec.channels.count().max(1);
                let buf = sample_buf.get_or_insert_with(|| {
                    SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec)
                });
                buf.copy_interleaved_ref(audio_buf);
                let data = buf.samples();

                for frame_slice in data.chunks_exact(ch_count) {
                    let mut f = SILENT_51;
                    match ch_count {
                        1 => {
                            f[CH_FL] = frame_slice[0];
                            f[CH_FR] = frame_slice[0];
                        }
                        2 => {
                            f[CH_FL] = frame_slice[0];
                            f[CH_FR] = frame_slice[1];
                        }
                        6.. => {
                            f[CH_FL] = frame_slice[0];
                            f[CH_FR] = frame_slice[1];
                            f[CH_FC] = frame_slice[2];
                            f[CH_LFE] = frame_slice[3];
                            f[CH_RL] = frame_slice[4];
                            f[CH_RR] = frame_slice[5];
                        }
                        _ => {
                            f[CH_FL] = frame_slice[0];
                            f[CH_FR] = frame_slice.get(1).copied().unwrap_or(frame_slice[0]);
                        }
                    }
                    decoded_frames.push(f);
                }
            }
        }

        if decoded_frames.is_empty() {
            return Err("Audio file contained zero readable samples".to_string());
        }

        // Linear resample to internal 48,000 Hz if needed
        self.samples = if src_rate != SAMPLE_RATE {
            let ratio = src_rate as f64 / SAMPLE_RATE as f64;
            let out_len = ((decoded_frames.len() as f64) / ratio).ceil() as usize;
            let mut resampled = Vec::with_capacity(out_len);
            for i in 0..out_len {
                let pos = i as f64 * ratio;
                let idx = pos.floor() as usize;
                let frac = (pos - idx as f64) as f32;
                let a = decoded_frames[idx.min(decoded_frames.len() - 1)];
                let b = decoded_frames[(idx + 1).min(decoded_frames.len() - 1)];
                let mut f = SILENT_51;
                for ch in 0..CHANNELS_51 {
                    f[ch] = a[ch] * (1.0 - frac) + b[ch] * frac;
                }
                resampled.push(f);
            }
            resampled
        } else {
            decoded_frames
        };

        self.loaded_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());
        self.play_pos = 0;
        self.transport = TransportState::Stopped;
        Ok(())
    }

    pub fn play_toggle(&mut self) {
        if self.samples.is_empty() {
            return;
        }
        self.transport = match self.transport {
            TransportState::Playing => TransportState::Paused,
            TransportState::Stopped | TransportState::Paused => {
                if self.play_pos >= self.samples.len() {
                    self.play_pos = 0;
                }
                TransportState::Playing
            }
        };
    }

    pub fn stop(&mut self) {
        if self.record_state != RecordState::Idle {
            if let Some(rec) = self.disk_recorder.take() {
                self.last_recorded_path = Some(rec.finish());
            }
            self.record_state = RecordState::Idle;
        }
        if self.transport == TransportState::Stopped {
            self.play_pos = 0; // Double-click STOP -> Goto Zero (Banana behavior!)
        } else {
            self.transport = TransportState::Stopped;
            self.play_pos = 0;
        }
    }

    pub fn seek_secs(&mut self, secs: f32) {
        if self.samples.is_empty() {
            return;
        }
        let target = (secs.max(0.0) * SAMPLE_RATE as f32) as usize;
        self.play_pos = target.min(self.samples.len().saturating_sub(1));
    }

    pub fn skip_secs(&mut self, delta_secs: f32) {
        if self.samples.is_empty() {
            return;
        }
        let cur = self.play_pos as f32 / SAMPLE_RATE as f32;
        self.seek_secs(cur + delta_secs);
    }

    pub fn record_toggle(&mut self, cfg: &RecorderConfig) -> Result<(), String> {
        match self.record_state {
            RecordState::Idle => {
                let rec = DiskRecorder::start(&cfg.output_dir, cfg.record_51_multichannel)?;
                self.disk_recorder = Some(rec);
                self.record_state = RecordState::Recording;
            }
            RecordState::Recording => {
                self.record_state = RecordState::Paused;
            }
            RecordState::Paused => {
                self.record_state = RecordState::Recording;
            }
        }
        Ok(())
    }

    pub fn fill_playback_block(&mut self, out: &mut [Frame51], cfg: &RecorderConfig) {
        let gain = db_to_linear(cfg.gain_db);
        let mut block_peak = 0.0_f32;

        if self.transport != TransportState::Playing || self.samples.is_empty() {
            out.fill(SILENT_51);
            self.peak_lin *= 0.7;
            return;
        }

        for frame in out.iter_mut() {
            if self.play_pos >= self.samples.len() {
                if cfg.loop_playback {
                    self.play_pos = 0;
                } else {
                    self.transport = TransportState::Stopped;
                    self.play_pos = 0;
                    *frame = SILENT_51;
                    continue;
                }
            }
            let mut f = self.samples[self.play_pos];
            for s in &mut f {
                *s *= gain;
                block_peak = block_peak.max(s.abs());
            }
            *frame = f;
            self.play_pos += 1;
        }
        self.peak_lin = block_peak.max(self.peak_lin * 0.7);
    }

    pub fn record_block(&mut self, bus_block: &[Frame51]) {
        if self.record_state == RecordState::Recording {
            if let Some(rec) = &mut self.disk_recorder {
                rec.push(bus_block);
            }
        }
    }

    pub fn telemetry(&self) -> RecorderTelemetry {
        RecorderTelemetry {
            loaded_file_name: self.loaded_name.clone(),
            transport: self.transport,
            position_secs: self.play_pos as f32 / SAMPLE_RATE as f32,
            duration_secs: self.samples.len() as f32 / SAMPLE_RATE as f32,
            record_state: self.record_state,
            record_secs: self
                .disk_recorder
                .as_ref()
                .map(|r| r.samples_written as f32 / SAMPLE_RATE as f32)
                .unwrap_or(0.0),
            last_recorded_path: self.last_recorded_path.clone(),
            deck_peak_db: linear_to_db(self.peak_lin),
        }
    }
}
