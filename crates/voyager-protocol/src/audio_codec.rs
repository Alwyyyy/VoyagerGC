//! Ultra-low-latency pure-Rust multichannel IMA-ADPCM codec (4:1 compression, 0-sample lookahead).
//!
//! Compresses 48 kHz 16-bit stereo PCM (1.536 Mbps) to ~384 kbps with zero external C dependencies,
//! compiling identically across Windows x64, Linux CI, and Android ARM64.

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

const INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Debug, Clone, Copy, Default)]
struct ChannelState {
    predictor: i32,
    step_index: i32,
}

impl ChannelState {
    fn encode_sample(&mut self, sample: i16) -> u8 {
        let step = STEP_TABLE[self.step_index as usize];
        let mut diff = i32::from(sample) - self.predictor;
        let mut nibble = 0u8;
        if diff < 0 {
            nibble = 8;
            diff = -diff;
        }
        let mut vpdiff = step >> 3;
        if diff >= step {
            nibble |= 4;
            diff -= step;
            vpdiff += step;
        }
        if diff >= (step >> 1) {
            nibble |= 2;
            diff -= step >> 1;
            vpdiff += step >> 1;
        }
        if diff >= (step >> 2) {
            nibble |= 1;
            vpdiff += step >> 2;
        }
        if (nibble & 8) != 0 {
            self.predictor = (self.predictor - vpdiff).clamp(-32768, 32767);
        } else {
            self.predictor = (self.predictor + vpdiff).clamp(-32768, 32767);
        }
        self.step_index = (self.step_index + INDEX_TABLE[usize::from(nibble)]).clamp(0, 88);
        nibble
    }

    fn decode_nibble(&mut self, nibble: u8) -> i16 {
        let step = STEP_TABLE[self.step_index as usize];
        let mut vpdiff = step >> 3;
        if (nibble & 4) != 0 {
            vpdiff += step;
        }
        if (nibble & 2) != 0 {
            vpdiff += step >> 1;
        }
        if (nibble & 1) != 0 {
            vpdiff += step >> 2;
        }
        if (nibble & 8) != 0 {
            self.predictor = (self.predictor - vpdiff).clamp(-32768, 32767);
        } else {
            self.predictor = (self.predictor + vpdiff).clamp(-32768, 32767);
        }
        self.step_index = (self.step_index + INDEX_TABLE[usize::from(nibble & 0x0F)]).clamp(0, 88);
        self.predictor as i16
    }
}

/// Encodes interleaved stereo 16-bit PCM (`[L0, R0, L1, R1, ...]`) into a self-contained IMA-ADPCM packet.
///
/// Header (6 bytes): `L_pred (i16 LE)`, `L_idx (u8)`, `R_pred (i16 LE)`, `R_idx (u8)`.
/// Each subsequent byte packs one Left nibble (low 4 bits) and one Right nibble (high 4 bits).
pub fn encode_stereo_ima_adpcm(pcm_interleaved: &[i16]) -> Vec<u8> {
    encode_ima_adpcm(pcm_interleaved, 2)
}

/// Encodes 2, 6, or 8 interleaved channels. Each channel has a three-byte
/// predictor/index header. After the header, each byte stores two adjacent
/// channels in low/high nibble order. Incomplete trailing PCM frames are ignored.
pub fn encode_ima_adpcm(pcm: &[i16], channels: u8) -> Vec<u8> {
    if !matches!(channels, 2 | 6 | 8) || pcm.len() < usize::from(channels) {
        return Vec::new();
    }
    let channels = usize::from(channels);
    let (first, rest) = pcm.split_at(channels);
    let mut states = [ChannelState::default(); 8];
    let mut out = Vec::with_capacity(channels * 3 + rest.len() / 2);
    for (state, &sample) in states.iter_mut().zip(first) {
        state.predictor = i32::from(sample);
        out.extend_from_slice(&sample.to_le_bytes());
        out.push(0);
    }
    for frame in rest.chunks_exact(channels) {
        for (pair, state) in frame
            .as_chunks::<2>()
            .0
            .iter()
            .zip(states.as_chunks_mut::<2>().0)
        {
            out.push(state[0].encode_sample(pair[0]) | state[1].encode_sample(pair[1]) << 4);
        }
    }
    out
}

/// Decodes a self-contained stereo IMA-ADPCM packet back to interleaved 16-bit PCM.
pub fn decode_stereo_ima_adpcm(packet: &[u8]) -> Vec<i16> {
    decode_ima_adpcm(packet, 2)
}

/// Decodes a packet using its externally supplied channel count.
pub fn decode_ima_adpcm(packet: &[u8], channels: u8) -> Vec<i16> {
    if !matches!(channels, 2 | 6 | 8) {
        return Vec::new();
    }
    let channels = usize::from(channels);
    let Some((header, body)) = packet.split_at_checked(channels * 3) else {
        return Vec::new();
    };
    if !body.len().is_multiple_of(channels / 2) {
        return Vec::new();
    }
    let mut states = [ChannelState::default(); 8];
    let mut pcm = Vec::with_capacity(channels + body.len() * 2);
    for (&[lo, hi, idx], state) in header.as_chunks::<3>().0.iter().zip(&mut states) {
        let sample = i16::from_le_bytes([lo, hi]);
        state.predictor = i32::from(sample);
        state.step_index = i32::from(idx.min(88));
        pcm.push(sample);
    }
    for frame in body.chunks_exact(channels / 2) {
        for (&byte, state) in frame.iter().zip(states.as_chunks_mut::<2>().0) {
            pcm.push(state[0].decode_nibble(byte & 15));
            pcm.push(state[1].decode_nibble(byte >> 4));
        }
    }
    pcm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_legacy_stereo_bytes() {
        let input = [100, -100, 107, -107];
        let packet = [100, 0, 0, 156, 255, 0, 0xc4];
        assert_eq!(encode_stereo_ima_adpcm(&input), packet);
        assert_eq!(decode_stereo_ima_adpcm(&packet), input);
    }

    #[test]
    fn preserves_surround_channel_order_and_rejects_truncated_frames() {
        for channels in [6, 8] {
            let frame: Vec<i16> = (1..=i16::from(channels)).map(|i| i * 1000).collect();
            let samples = frame.repeat(4);
            let mut packet = encode_ima_adpcm(&samples, channels);
            assert_eq!(decode_ima_adpcm(&packet, channels), samples);
            packet.pop();
            assert!(decode_ima_adpcm(&packet, channels).is_empty());
        }
        assert!(encode_ima_adpcm(&[0; 8], 4).is_empty());
    }

    #[test]
    fn compresses_and_reconstructs_48khz_stereo_sine_wave_at_4x_ratio() {
        let mut pcm = Vec::with_capacity(960 * 2);
        for i in 0..960 {
            let t = (i as f32) / 48_000.0;
            let l = ((t * 440.0 * std::f32::consts::TAU).sin() * 14_000.0) as i16;
            let r = ((t * 660.0 * std::f32::consts::TAU).sin() * 14_000.0) as i16;
            pcm.push(l);
            pcm.push(r);
        }

        let raw_bytes = pcm.len() * 2;
        let encoded = encode_stereo_ima_adpcm(&pcm);
        assert!(encoded.len() * 3 < raw_bytes);
        assert_eq!(encoded.len(), 6 + 959);

        let decoded = decode_stereo_ima_adpcm(&encoded);
        assert_eq!(decoded.len(), pcm.len());

        // Mean absolute error should remain small relative to 14,000 amplitude.
        let mae: f64 = pcm
            .iter()
            .zip(decoded.iter())
            .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs() as f64)
            .sum::<f64>()
            / (pcm.len() as f64);
        assert!(mae < 350.0, "unexpectedly high ADPCM error: {mae}");
    }
}
