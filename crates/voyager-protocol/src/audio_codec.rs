//! Ultra-low-latency pure-Rust stereo IMA-ADPCM codec (4:1 compression, 0-sample lookahead).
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
    if pcm_interleaved.len() < 2 {
        return Vec::new();
    }
    let frames = pcm_interleaved.len() / 2;
    let mut left = ChannelState {
        predictor: i32::from(pcm_interleaved[0]),
        step_index: 0,
    };
    let mut right = ChannelState {
        predictor: i32::from(pcm_interleaved[1]),
        step_index: 0,
    };

    let mut out = Vec::with_capacity(6 + frames.saturating_sub(1));
    out.extend_from_slice(&(left.predictor as i16).to_le_bytes());
    out.push(left.step_index as u8);
    out.extend_from_slice(&(right.predictor as i16).to_le_bytes());
    out.push(right.step_index as u8);

    for pair in pcm_interleaved[2..].as_chunks::<2>().0 {
        let ln = left.encode_sample(pair[0]);
        let rn = right.encode_sample(pair[1]);
        out.push((ln & 0x0F) | ((rn & 0x0F) << 4));
    }
    out
}

/// Decodes a self-contained stereo IMA-ADPCM packet back to interleaved 16-bit PCM.
pub fn decode_stereo_ima_adpcm(packet: &[u8]) -> Vec<i16> {
    if packet.len() < 6 {
        return Vec::new();
    }
    let l_pred = i16::from_le_bytes([packet[0], packet[1]]);
    let l_idx = i32::from(packet[2]).clamp(0, 88);
    let r_pred = i16::from_le_bytes([packet[3], packet[4]]);
    let r_idx = i32::from(packet[5]).clamp(0, 88);

    let mut left = ChannelState {
        predictor: i32::from(l_pred),
        step_index: l_idx,
    };
    let mut right = ChannelState {
        predictor: i32::from(r_pred),
        step_index: r_idx,
    };

    let mut pcm = Vec::with_capacity((packet.len() - 6 + 1) * 2);
    pcm.push(l_pred);
    pcm.push(r_pred);

    for &byte in &packet[6..] {
        let ln = byte & 0x0F;
        let rn = (byte >> 4) & 0x0F;
        pcm.push(left.decode_nibble(ln));
        pcm.push(right.decode_nibble(rn));
    }
    pcm
}

#[cfg(test)]
mod tests {
    use super::*;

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
