use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// MTU-safe payload cap per UDP video shard (leaves room for AEAD tag, bincode header, and IPv6/LTE MTU 1280).
pub const MAX_VIDEO_CHUNK_PAYLOAD: usize = 1150;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodecFormat {
    JpegBaseline,
    H264AnnexB,
    HevcAnnexB,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoChunkPacket {
    pub frame_id: u32,
    pub width: u16,
    pub height: u16,
    pub codec: VideoCodecFormat,
    pub is_keyframe: bool,
    pub capture_time_us: u64,
    pub shard_index: u16,
    pub data_shards: u16,
    pub parity_shards: u16,
    pub frame_byte_len: u32,
    pub payload: Vec<u8>,
}

impl VideoChunkPacket {
    pub fn is_parity(&self) -> bool {
        self.shard_index >= self.data_shards
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFramePacket {
    pub seq: u32,
    pub sample_rate_hz: u32,
    pub channels: u8,
    pub capture_time_us: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembledVideoFrame {
    pub frame_id: u32,
    pub width: u16,
    pub height: u16,
    pub codec: VideoCodecFormat,
    pub is_keyframe: bool,
    pub capture_time_us: u64,
    pub data: Vec<u8>,
    pub recovered_via_fec: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFrameMeta {
    pub frame_id: u32,
    pub width: u16,
    pub height: u16,
    pub codec: VideoCodecFormat,
    pub is_keyframe: bool,
    pub capture_time_us: u64,
}

/// Splits an encoded video frame into MTU-safe data shards plus interleaved XOR-FEC parity shards.
///
/// Parity shard `g` covers all data shards `i` where `i % parity_shards == g`.
/// This allows recovering up to `parity_shards` consecutive dropped packets in a burst without retransmission.
pub fn packetize_video_frame(
    meta: VideoFrameMeta,
    frame_bytes: &[u8],
    fec_percentage: u8,
) -> Vec<VideoChunkPacket> {
    if frame_bytes.is_empty() {
        return Vec::new();
    }

    let data_shards = frame_bytes.len().div_ceil(MAX_VIDEO_CHUNK_PAYLOAD);
    let shard_size = if data_shards == 1 {
        frame_bytes.len()
    } else {
        MAX_VIDEO_CHUNK_PAYLOAD
    };

    let parity_shards = if fec_percentage == 0 {
        0
    } else {
        ((data_shards * usize::from(fec_percentage)).div_ceil(100)).clamp(1, data_shards)
    };

    let mut chunks = Vec::with_capacity(data_shards + parity_shards);

    for idx in 0..data_shards {
        let start = idx * shard_size;
        let end = (start + shard_size).min(frame_bytes.len());
        let mut buf = vec![0u8; shard_size];
        buf[..(end - start)].copy_from_slice(&frame_bytes[start..end]);

        chunks.push(VideoChunkPacket {
            frame_id: meta.frame_id,
            width: meta.width,
            height: meta.height,
            codec: meta.codec,
            is_keyframe: meta.is_keyframe,
            capture_time_us: meta.capture_time_us,
            shard_index: idx as u16,
            data_shards: data_shards as u16,
            parity_shards: parity_shards as u16,
            frame_byte_len: frame_bytes.len() as u32,
            payload: buf,
        });
    }

    for group in 0..parity_shards {
        let mut parity = vec![0u8; shard_size];
        for index in (group..data_shards).step_by(parity_shards) {
            for (dst, src) in parity.iter_mut().zip(&chunks[index].payload) {
                *dst ^= *src;
            }
        }
        chunks.push(VideoChunkPacket {
            frame_id: meta.frame_id,
            width: meta.width,
            height: meta.height,
            codec: meta.codec,
            is_keyframe: meta.is_keyframe,
            capture_time_us: meta.capture_time_us,
            shard_index: (data_shards + group) as u16,
            data_shards: data_shards as u16,
            parity_shards: parity_shards as u16,
            frame_byte_len: frame_bytes.len() as u32,
            payload: parity,
        });
    }

    chunks
}

struct PartialFrame {
    width: u16,
    height: u16,
    codec: VideoCodecFormat,
    is_keyframe: bool,
    capture_time_us: u64,
    data_shards: u16,
    parity_shards: u16,
    frame_byte_len: usize,
    shard_size: usize,
    data: HashMap<u16, Vec<u8>>,
    parity: HashMap<u16, Vec<u8>>,
    recovered_via_fec: usize,
}

impl PartialFrame {
    fn try_recover_with_fec(&mut self, group: u16) {
        let Some(parity) = self.parity.get(&group) else {
            return;
        };
        let indices = (usize::from(group)..usize::from(self.data_shards))
            .step_by(usize::from(self.parity_shards))
            .map(|idx| idx as u16);
        let mut missing = indices.clone().filter(|idx| !self.data.contains_key(idx));
        let Some(target) = missing.next() else {
            return;
        };
        if missing.next().is_some() {
            return;
        }

        let mut recovered = parity.clone();
        for data in indices.filter_map(|idx| self.data.get(&idx)) {
            for (dst, src) in recovered.iter_mut().zip(data) {
                *dst ^= *src;
            }
        }
        self.data.insert(target, recovered);
        self.recovered_via_fec += 1;
    }

    fn is_complete(&self) -> bool {
        self.data.len() == usize::from(self.data_shards)
    }

    fn assemble(self, frame_id: u32) -> AssembledVideoFrame {
        let mut out = Vec::with_capacity(usize::from(self.data_shards) * self.shard_size);
        for idx in 0..self.data_shards {
            if let Some(chunk) = self.data.get(&idx) {
                out.extend_from_slice(chunk);
            }
        }
        out.truncate(self.frame_byte_len);

        AssembledVideoFrame {
            frame_id,
            width: self.width,
            height: self.height,
            codec: self.codec,
            is_keyframe: self.is_keyframe,
            capture_time_us: self.capture_time_us,
            data: out,
            recovered_via_fec: self.recovered_via_fec,
        }
    }
}

/// Reassembles UDP video shards and applies XOR-FEC recovery while evicting stale incomplete frames.
pub struct FrameReassembler {
    inflight: BTreeMap<u32, PartialFrame>,
    last_completed_frame_id: u32,
    completed_frames: u64,
    total_fec_recoveries: u64,
    dropped_incomplete_frames: u64,
}

impl Default for FrameReassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameReassembler {
    pub fn new() -> Self {
        Self {
            inflight: BTreeMap::new(),
            last_completed_frame_id: 0,
            completed_frames: 0,
            total_fec_recoveries: 0,
            dropped_incomplete_frames: 0,
        }
    }

    pub fn push_shard(&mut self, shard: VideoChunkPacket) -> Option<AssembledVideoFrame> {
        let shard_size = shard.payload.len();
        let frame_len = shard.frame_byte_len as usize;
        if shard.frame_id <= self.last_completed_frame_id
            || shard_size == 0
            || shard_size > MAX_VIDEO_CHUNK_PAYLOAD
            || frame_len == 0
            || frame_len.div_ceil(shard_size) != usize::from(shard.data_shards)
            || shard.parity_shards > shard.data_shards
            || u32::from(shard.shard_index)
                >= u32::from(shard.data_shards) + u32::from(shard.parity_shards)
        {
            return None;
        }

        let frame_id = shard.frame_id;
        let entry = self
            .inflight
            .entry(frame_id)
            .or_insert_with(|| PartialFrame {
                width: shard.width,
                height: shard.height,
                codec: shard.codec,
                is_keyframe: shard.is_keyframe,
                capture_time_us: shard.capture_time_us,
                data_shards: shard.data_shards,
                parity_shards: shard.parity_shards,
                frame_byte_len: shard.frame_byte_len as usize,
                shard_size,
                data: HashMap::with_capacity(usize::from(shard.data_shards)),
                parity: HashMap::with_capacity(usize::from(shard.parity_shards)),
                recovered_via_fec: 0,
            });

        if entry.data_shards != shard.data_shards
            || entry.parity_shards != shard.parity_shards
            || entry.frame_byte_len != frame_len
            || entry.shard_size != shard_size
            || entry.capture_time_us != shard.capture_time_us
            || entry.codec != shard.codec
            || entry.width != shard.width
            || entry.height != shard.height
            || entry.is_keyframe != shard.is_keyframe
        {
            return None;
        }
        if shard.is_parity() {
            let group = shard.shard_index - shard.data_shards;
            entry.parity.insert(group, shard.payload);
            entry.try_recover_with_fec(group);
        } else {
            entry.data.insert(shard.shard_index, shard.payload);
            if shard.parity_shards != 0 && !entry.is_complete() {
                entry.try_recover_with_fec(shard.shard_index % shard.parity_shards);
            }
        }

        if entry.is_complete() {
            let partial = self.inflight.remove(&frame_id)?;
            let assembled = partial.assemble(frame_id);
            self.last_completed_frame_id = frame_id;
            self.completed_frames += 1;
            self.total_fec_recoveries += assembled.recovered_via_fec as u64;

            // Evict any older incomplete frames so decode queues stay minimal.
            while self
                .inflight
                .first_key_value()
                .is_some_and(|(&id, _)| id < frame_id)
            {
                self.inflight.pop_first();
                self.dropped_incomplete_frames += 1;
            }
            return Some(assembled);
        }

        // Bound memory if many frames arrive out of order.
        while self.inflight.len() > 6 {
            if let Some(&oldest) = self.inflight.keys().next() {
                self.inflight.remove(&oldest);
                self.dropped_incomplete_frames += 1;
            }
        }
        None
    }

    pub fn completed_frames(&self) -> u64 {
        self.completed_frames
    }

    pub fn total_fec_recoveries(&self) -> u64 {
        self.total_fec_recoveries
    }

    pub fn dropped_incomplete_frames(&self) -> u64 {
        self.dropped_incomplete_frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconstructs_missing_video_shards_using_dynamic_xor_fec() {
        let original: Vec<u8> = (0..18_750).map(|i| ((i * 31 + 7) % 251) as u8).collect();
        let shards = packetize_video_frame(
            VideoFrameMeta {
                frame_id: 1,
                width: 1280,
                height: 720,
                codec: VideoCodecFormat::JpegBaseline,
                is_keyframe: true,
                capture_time_us: 123_456,
            },
            &original,
            20,
        );

        let data_count = shards[0].data_shards;
        let parity_count = shards[0].parity_shards;
        assert!(data_count >= 16);
        assert!(parity_count >= 3);

        for parity_first in [false, true] {
            let mut reassembler = FrameReassembler::new();
            let mut delivery = shards.clone();
            if parity_first {
                delivery.reverse();
            }
            let frame = delivery
                .into_iter()
                .filter(|shard| !matches!(shard.shard_index, 4..=6))
                .find_map(|shard| reassembler.push_shard(shard))
                .expect("FEC must reconstruct frame despite three consecutive drops");
            assert_eq!(frame.data, original);
            if parity_first {
                // Parity can also reconstruct delayed data before the original shards arrive.
                assert!((3..=usize::from(parity_count)).contains(&frame.recovered_via_fec));
            } else {
                assert_eq!(frame.recovered_via_fec, 3);
            }
            assert_eq!(
                reassembler.total_fec_recoveries(),
                frame.recovered_via_fec as u64
            );
        }
    }

    #[test]
    fn reassembles_small_single_chunk_frame_cleanly() {
        let payload = b"voyager-frame-bytes".to_vec();
        let shards = packetize_video_frame(
            VideoFrameMeta {
                frame_id: 7,
                width: 640,
                height: 360,
                codec: VideoCodecFormat::H264AnnexB,
                is_keyframe: true,
                capture_time_us: 999,
            },
            &payload,
            10,
        );
        let mut reassembler = FrameReassembler::new();
        let frame = reassembler
            .push_shard(shards[0].clone())
            .expect("single data shard completes frame");
        assert_eq!(frame.data, payload);
        assert_eq!(frame.recovered_via_fec, 0);
    }
}
