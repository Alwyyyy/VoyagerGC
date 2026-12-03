use voyager_protocol::audio_codec::encode_ima_adpcm;
use voyager_protocol::library::LaunchMode;
use voyager_protocol::media::AudioFramePacket;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioIsolationMode {
    /// Captures system render endpoint via WASAPI loopback (Private Mode).
    VirtualSink,
    /// Captures target game process audio isolation profile (Ghost Mode).
    WasapiProcessLoopback,
}

pub fn audio_mode_for_launch(mode: LaunchMode) -> AudioIsolationMode {
    match mode {
        LaunchMode::GhostBackground => AudioIsolationMode::WasapiProcessLoopback,
        LaunchMode::PrivateMonitorOff | LaunchMode::Desktop => AudioIsolationMode::VirtualSink,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioCaptureConfig {
    pub sample_rate_hz: u32,
    pub channels: u8,
    pub frame_duration_ms: u16,
    pub isolation: AudioIsolationMode,
}

impl AudioCaptureConfig {
    pub fn low_latency_stereo(mode: LaunchMode) -> Self {
        Self {
            sample_rate_hz: 48_000,
            channels: 2,
            frame_duration_ms: 20,
            isolation: audio_mode_for_launch(mode),
        }
    }

    pub fn samples_per_frame(&self) -> usize {
        ((self.sample_rate_hz as usize) * usize::from(self.frame_duration_ms)) / 1_000
    }
}

/// Frames low-latency IMA-ADPCM audio payloads with monotonic sequencing for encrypted UDP delivery.
pub struct AudioFramer {
    cfg: AudioCaptureConfig,
    seq: u32,
}

impl AudioFramer {
    pub fn new(cfg: AudioCaptureConfig) -> Self {
        Self { cfg, seq: 0 }
    }

    pub fn next_packet(
        &mut self,
        capture_time_us: u64,
        encoded_payload: Vec<u8>,
    ) -> AudioFramePacket {
        self.seq = self.seq.wrapping_add(1);
        AudioFramePacket {
            stream_id: 0,
            seq: self.seq,
            sample_rate_hz: self.cfg.sample_rate_hz,
            channels: self.cfg.channels,
            capture_time_us,
            payload: encoded_payload,
        }
    }

    pub fn encode_pcm_packet(
        &mut self,
        capture_time_us: u64,
        pcm_interleaved: &[i16],
    ) -> AudioFramePacket {
        let compressed = encode_ima_adpcm(pcm_interleaved, self.cfg.channels);
        self.next_packet(capture_time_us, compressed)
    }
}

/// Live Windows WASAPI Loopback audio capturer (48 kHz stereo PCM -> 4:1 IMA-ADPCM).
#[cfg(windows)]
pub struct WasapiLoopbackCapturer {
    audio_client: windows::Win32::Media::Audio::IAudioClient,
    capture_client: windows::Win32::Media::Audio::IAudioCaptureClient,
    channels: usize,
    bits_per_sample: u16,
    is_float: bool,
    source_rate: u32,
    sample_phase: u64,
    pending_pcm: Vec<i16>,
    output_pcm: Vec<i16>,
    active: bool,
}

#[cfg(windows)]
impl WasapiLoopbackCapturer {
    pub fn start() -> Option<Self> {
        use windows::Win32::Media::Audio::{
            eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
            MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
            WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
        };
        use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
        };

        const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
        const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: windows::core::GUID =
            windows::core::GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let audio_client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let fmt_ptr = audio_client.GetMixFormat().ok()?;
            let fmt: WAVEFORMATEX = *fmt_ptr;

            let is_float = if fmt.wFormatTag == WAVE_FORMAT_IEEE_FLOAT_TAG {
                true
            } else if u32::from(fmt.wFormatTag) == WAVE_FORMAT_EXTENSIBLE {
                let ext = *(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
                let subformat = ext.SubFormat;
                subformat == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            } else {
                false
            };

            let channels = usize::from(fmt.nChannels.max(1));
            let bits_per_sample = fmt.wBitsPerSample;

            // 50 ms shared loopback buffer (500,000 * 100ns)
            let init_res = audio_client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                500_000,
                0,
                fmt_ptr,
                None,
            );
            CoTaskMemFree(Some(fmt_ptr as *const std::ffi::c_void));
            init_res.ok()?;

            let capture_client: IAudioCaptureClient = audio_client.GetService().ok()?;
            audio_client.Start().ok()?;

            Some(Self {
                audio_client,
                capture_client,
                channels,
                bits_per_sample,
                is_float,
                source_rate: fmt.nSamplesPerSec.max(1),
                sample_phase: 0,
                pending_pcm: Vec::with_capacity(4096),
                output_pcm: Vec::with_capacity(4096),
                active: true,
            })
        }
    }

    pub fn output_channels(&self, requested: u8) -> u8 {
        match (requested, self.channels) {
            (8, 8..) => 8,
            (6 | 8, 6..) => 6,
            _ => 2,
        }
    }

    /// Drains any available WASAPI loopback buffers and emits a compressed IMA-ADPCM packet.
    pub fn poll_encoded_packet(
        &mut self,
        framer: &mut AudioFramer,
        capture_time_us: u64,
        target_samples_per_ch: usize,
    ) -> AudioFramePacket {
        use windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT;

        let output_channels = usize::from(framer.cfg.channels);
        if self.active {
            unsafe {
                while let Ok(pkt_frames) = self.capture_client.GetNextPacketSize() {
                    if pkt_frames == 0 {
                        break;
                    }
                    let mut data_ptr = std::ptr::null_mut();
                    let mut num_frames = 0u32;
                    let mut flags = 0u32;
                    if self
                        .capture_client
                        .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                        .is_err()
                    {
                        break;
                    }

                    let frames = num_frames as usize;
                    if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                        self.pending_pcm
                            .resize(self.pending_pcm.len() + frames * output_channels, 0i16);
                    } else if self.is_float && self.bits_per_sample == 32 {
                        let floats = std::slice::from_raw_parts(
                            data_ptr as *const f32,
                            frames * self.channels,
                        );
                        for frame in floats.chunks_exact(self.channels) {
                            self.pending_pcm.extend((0..output_channels).map(|ch| {
                                let sample = if frame.len() == 1 && ch < 2 {
                                    frame[0]
                                } else {
                                    frame.get(ch).copied().unwrap_or(0.0)
                                };
                                (sample.clamp(-1.0, 1.0) * 32767.0) as i16
                            }));
                        }
                    } else if self.bits_per_sample == 16 {
                        let samples = std::slice::from_raw_parts(
                            data_ptr as *const i16,
                            frames * self.channels,
                        );
                        for frame in samples.chunks_exact(self.channels) {
                            self.pending_pcm.extend((0..output_channels).map(|ch| {
                                if frame.len() == 1 && ch < 2 {
                                    frame[0]
                                } else {
                                    frame.get(ch).copied().unwrap_or(0)
                                }
                            }));
                        }
                    }

                    let _ = self.capture_client.ReleaseBuffer(num_frames);
                }
            }
        }

        let source_window = (u64::from(self.source_rate) * target_samples_per_ch as u64)
            .div_ceil(u64::from(framer.cfg.sample_rate_hz)) as usize
            + 1;
        let available = self.pending_pcm.len() / output_channels;
        if available > source_window * 4 {
            self.pending_pcm
                .drain(..(available - source_window) * output_channels);
            self.sample_phase = 0;
        }
        resample_pcm(
            &mut self.pending_pcm,
            &mut self.output_pcm,
            &mut self.sample_phase,
            output_channels,
            self.source_rate,
            framer.cfg.sample_rate_hz,
            target_samples_per_ch,
        );
        framer.encode_pcm_packet(capture_time_us, &self.output_pcm)
    }
}

#[cfg(any(windows, test))]
fn resample_pcm(
    pending: &mut Vec<i16>,
    output: &mut Vec<i16>,
    phase: &mut u64,
    channels: usize,
    input_rate: u32,
    output_rate: u32,
    output_frames: usize,
) {
    output.clear();
    let output_rate = u64::from(output_rate);
    let available = pending.len() / channels;
    for _ in 0..output_frames {
        let frame = (*phase / output_rate) as usize;
        let fraction = (*phase % output_rate) as i64;
        if frame + usize::from(fraction != 0) >= available {
            break;
        }
        let start = frame * channels;
        if fraction == 0 {
            output.extend_from_slice(&pending[start..start + channels]);
        } else {
            for ch in 0..channels {
                let a = i64::from(pending[start + ch]);
                let b = i64::from(pending[start + channels + ch]);
                output.push((a + (b - a) * fraction / output_rate as i64) as i16);
            }
        }
        *phase += u64::from(input_rate);
    }
    let consumed = ((*phase / output_rate) as usize).min(available);
    pending.drain(..consumed * channels);
    *phase -= consumed as u64 * output_rate;
    output.resize(output_frames * channels, 0);
}

#[cfg(windows)]
impl Drop for WasapiLoopbackCapturer {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                let _ = self.audio_client.Stop();
            }
            self.active = false;
        }
    }
}

#[cfg(not(windows))]
pub struct WasapiLoopbackCapturer;

#[cfg(not(windows))]
impl WasapiLoopbackCapturer {
    pub fn output_channels(&self, _requested: u8) -> u8 {
        2
    }

    pub fn start() -> Option<Self> {
        Some(Self)
    }

    pub fn poll_encoded_packet(
        &mut self,
        framer: &mut AudioFramer,
        capture_time_us: u64,
        target_samples_per_ch: usize,
    ) -> AudioFramePacket {
        let silence = vec![0i16; target_samples_per_ch * usize::from(framer.cfg.channels)];
        framer.encode_pcm_packet(capture_time_us, &silence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voyager_protocol::audio_codec::decode_stereo_ima_adpcm;

    #[test]
    fn resamples_44100_hz_without_losing_packet_boundary_samples() {
        let mut pending: Vec<i16> = (1..=1765).collect();
        let mut output = Vec::new();
        let mut phase = 0;
        for first in [1, 883] {
            resample_pcm(
                &mut pending,
                &mut output,
                &mut phase,
                1,
                44_100,
                48_000,
                960,
            );
            assert_eq!(output.len(), 960);
            assert_eq!(output[0], first);
            assert!(output.iter().all(|&x| x > 0));
        }
        assert_eq!(pending, [1765]);
        assert_eq!(phase, 0);
    }

    #[test]
    fn selects_wasapi_process_loopback_for_ghost_mode_and_encodes_adpcm() {
        let ghost = AudioCaptureConfig::low_latency_stereo(LaunchMode::GhostBackground);
        assert_eq!(ghost.isolation, AudioIsolationMode::WasapiProcessLoopback);
        assert_eq!(ghost.samples_per_frame(), 960);

        let priv_mode = AudioCaptureConfig::low_latency_stereo(LaunchMode::PrivateMonitorOff);
        assert_eq!(priv_mode.isolation, AudioIsolationMode::VirtualSink);

        let mut framer = AudioFramer::new(ghost);
        let pcm = vec![1200i16; 960 * 2];
        let pkt = framer.encode_pcm_packet(1000, &pcm);
        assert_eq!(pkt.seq, 1);
        assert_eq!(pkt.sample_rate_hz, 48_000);
        let decoded = decode_stereo_ima_adpcm(&pkt.payload);
        assert_eq!(decoded.len(), pcm.len());
    }
}
