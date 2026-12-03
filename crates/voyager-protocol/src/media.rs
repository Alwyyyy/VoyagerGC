use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// MTU-safe payload cap per UDP video shard (leaves room for AEAD tag, bincode header, and IPv6/LTE MTU 1280).
pub const MAX_VIDEO_CHUNK_PAYLOAD: usize = 1080;
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_INFLIGHT: usize = 6;
const KEYFRAME_REORDER_GRACE: Duration = Duration::from_millis(20);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodecFormat {
    #[default]
    JpegBaseline,
    H264AnnexB,
    HevcAnnexB,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoChunkPacket {
    pub stream_id: u64,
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
    pub stream_id: u64,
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
    pub stream_id: u64,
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
    let mut source = VideoPacketizer::new(meta, frame_bytes, fec_percentage);
    let mut output = Vec::with_capacity(source.data_shards + source.parity_shards);
    let mut shard = VideoChunkPacket::default();
    while source.write_next(&mut shard) {
        output.push(std::mem::take(&mut shard));
    }
    output
}

/// Produces one shard at a time into a caller-owned buffer. Data shards can go
/// straight to the socket while parity is still being generated.
pub struct VideoPacketizer<'a> {
    meta: VideoFrameMeta,
    frame: &'a [u8],
    shard_size: usize,
    data_shards: usize,
    parity_shards: usize,
    next: usize,
}

impl<'a> VideoPacketizer<'a> {
    pub fn new(meta: VideoFrameMeta, frame: &'a [u8], fec_percentage: u8) -> Self {
        let frame = if frame.len() <= MAX_FRAME_BYTES {
            frame
        } else {
            &[]
        };
        let data_shards = frame.len().div_ceil(MAX_VIDEO_CHUNK_PAYLOAD);
        let parity_shards = (data_shards * usize::from(fec_percentage))
            .div_ceil(100)
            .min(data_shards);
        Self {
            meta,
            frame,
            shard_size: frame.len().min(MAX_VIDEO_CHUNK_PAYLOAD),
            data_shards,
            parity_shards,
            next: 0,
        }
    }

    pub fn write_next(&mut self, shard: &mut VideoChunkPacket) -> bool {
        let index = self.next;
        if index >= self.data_shards + self.parity_shards {
            return false;
        }
        self.next += 1;
        shard.stream_id = self.meta.stream_id;
        shard.frame_id = self.meta.frame_id;
        shard.width = self.meta.width;
        shard.height = self.meta.height;
        shard.codec = self.meta.codec;
        shard.is_keyframe = self.meta.is_keyframe;
        shard.capture_time_us = self.meta.capture_time_us;
        shard.shard_index = index as u16;
        shard.data_shards = self.data_shards as u16;
        shard.parity_shards = self.parity_shards as u16;
        shard.frame_byte_len = self.frame.len() as u32;
        shard.payload.resize(self.shard_size, 0);
        if index < self.data_shards {
            let start = index * self.shard_size;
            let end = (start + self.shard_size).min(self.frame.len());
            let (data, padding) = shard.payload.split_at_mut(end - start);
            data.copy_from_slice(&self.frame[start..end]);
            padding.fill(0);
        } else {
            shard.payload.fill(0);
            for i in (index - self.data_shards..self.data_shards).step_by(self.parity_shards) {
                let start = i * self.shard_size;
                let end = (start + self.shard_size).min(self.frame.len());
                for (dst, src) in shard.payload.iter_mut().zip(&self.frame[start..end]) {
                    *dst ^= *src;
                }
            }
        }
        true
    }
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
    first_shard_at: Instant,
    data: Vec<u8>,
    seen: Vec<bool>,
    remaining: usize,
    parity: Vec<Option<Vec<u8>>>,
    group_missing: Vec<u16>,
    recovered_via_fec: usize,
}

impl PartialFrame {
    fn insert_data(&mut self, index: usize, payload: &[u8]) {
        if self.seen[index] {
            return;
        }
        let start = index * self.shard_size;
        let end = (start + self.shard_size).min(self.frame_byte_len);
        self.data[start..end].copy_from_slice(&payload[..end - start]);
        self.seen[index] = true;
        self.remaining -= 1;
        if self.parity_shards != 0 {
            self.group_missing[index % usize::from(self.parity_shards)] -= 1;
        }
    }

    fn try_recover_with_fec(&mut self, group: usize) {
        if self.group_missing[group] != 1 {
            return;
        }
        let Some(mut recovered) = self.parity[group].take() else {
            return;
        };
        let mut target = None;
        for index in (group..self.seen.len()).step_by(usize::from(self.parity_shards)) {
            if self.seen[index] {
                let start = index * self.shard_size;
                let end = (start + self.shard_size).min(self.frame_byte_len);
                for (dst, src) in recovered.iter_mut().zip(&self.data[start..end]) {
                    *dst ^= *src;
                }
            } else {
                target = Some(index);
            }
        }
        if let Some(target) = target {
            self.insert_data(target, &recovered);
            self.recovered_via_fec += 1;
        }
    }

    fn is_complete(&self) -> bool {
        self.remaining == 0
    }

    fn assemble(self, frame_id: u32) -> AssembledVideoFrame {
        AssembledVideoFrame {
            frame_id,
            width: self.width,
            height: self.height,
            codec: self.codec,
            is_keyframe: self.is_keyframe,
            capture_time_us: self.capture_time_us,
            data: self.data,
            recovered_via_fec: self.recovered_via_fec,
        }
    }
}

/// Reassembles UDP video shards and applies XOR-FEC recovery while evicting stale incomplete frames.
pub struct FrameReassembler {
    stream_id: u64,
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
        Self::for_stream(0)
    }

    pub fn for_stream(stream_id: u64) -> Self {
        Self {
            stream_id,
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
        if shard.stream_id != self.stream_id
            || shard.frame_id <= self.last_completed_frame_id
            || shard_size == 0
            || shard_size > MAX_VIDEO_CHUNK_PAYLOAD
            || frame_len == 0
            || frame_len > MAX_FRAME_BYTES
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
                first_shard_at: Instant::now(),
                data: vec![0; frame_len],
                seen: vec![false; usize::from(shard.data_shards)],
                remaining: usize::from(shard.data_shards),
                parity: vec![None; usize::from(shard.parity_shards)],
                group_missing: (0..shard.parity_shards)
                    .map(|group| (shard.data_shards - group).div_ceil(shard.parity_shards))
                    .collect(),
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
            let group = usize::from(shard.shard_index - shard.data_shards);
            if entry.group_missing[group] > 0 {
                entry.parity[group] = Some(shard.payload);
                entry.try_recover_with_fec(group);
            }
        } else {
            entry.insert_data(usize::from(shard.shard_index), &shard.payload);
            if shard.parity_shards != 0 && !entry.is_complete() {
                entry.try_recover_with_fec(usize::from(shard.shard_index % shard.parity_shards));
            }
        }
        let ready = self.pop_ready();
        while self.inflight.len() > MAX_INFLIGHT {
            self.inflight.pop_first();
            self.dropped_incomplete_frames += 1;
        }
        ready
    }

    pub fn pop_ready(&mut self) -> Option<AssembledVideoFrame> {
        let mut waiting_for_keyframe = false;
        let frame_id = self.inflight.iter().find_map(|(&id, frame)| {
            if frame.is_complete() && (!waiting_for_keyframe || frame.is_keyframe) {
                return Some(id);
            }
            if frame.is_keyframe && frame.first_shard_at.elapsed() < KEYFRAME_REORDER_GRACE {
                waiting_for_keyframe = true;
            }
            None
        })?;
        let frame = self.inflight.remove(&frame_id)?.assemble(frame_id);
        self.last_completed_frame_id = frame_id;
        self.completed_frames += 1;
        self.total_fec_recoveries += frame.recovered_via_fec as u64;
        while self
            .inflight
            .first_key_value()
            .is_some_and(|(&id, _)| id < frame_id)
        {
            self.inflight.pop_first();
            self.dropped_incomplete_frames += 1;
        }
        Some(frame)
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
    fn holds_newer_predictive_frame_until_reordered_keyframe_completes() {
        let meta = VideoFrameMeta {
            stream_id: 0,
            frame_id: 1,
            width: 1280,
            height: 720,
            codec: VideoCodecFormat::H264AnnexB,
            is_keyframe: true,
            capture_time_us: 1,
        };
        let keyframe = vec![22; MAX_VIDEO_CHUNK_PAYLOAD + 5];
        let mut key_shards = packetize_video_frame(meta, &keyframe, 0).into_iter();
        let mut rx = FrameReassembler::new();
        assert!(rx.push_shard(key_shards.next().unwrap()).is_none());
        let next = VideoFrameMeta {
            frame_id: 2,
            is_keyframe: false,
            ..meta
        };
        let predictive = packetize_video_frame(next, &[15; 5], 0).remove(0);
        assert!(rx.push_shard(predictive).is_none());
        let result = rx.push_shard(key_shards.next().unwrap()).unwrap();
        assert_eq!(result.data, keyframe);
        assert_eq!(rx.pop_ready().unwrap().frame_id, 2);
    }

    #[test]
    fn ignores_delayed_shards_after_stream_restart() {
        let meta = VideoFrameMeta {
            stream_id: 8,
            frame_id: 900,
            width: 640,
            height: 360,
            codec: VideoCodecFormat::H264AnnexB,
            is_keyframe: true,
            capture_time_us: 0,
        };
        let mut rx = FrameReassembler::for_stream(9);
        for old_shard in packetize_video_frame(meta, &[8; 1500], 20) {
            assert!(rx.push_shard(old_shard).is_none());
        }
        let fresh = VideoFrameMeta {
            stream_id: 9,
            frame_id: 1,
            ..meta
        };
        let frame = packetize_video_frame(fresh, &[9; 1500], 20)
            .into_iter()
            .find_map(|shard| rx.push_shard(shard))
            .expect("first frame of restarted stream");
        assert_eq!(frame.frame_id, 1);
        assert_eq!(frame.data, vec![9; 1500]);
    }

    #[test]
    fn reconstructs_missing_video_shards_using_dynamic_xor_fec() {
        let original: Vec<u8> = (0..18_750).map(|i| ((i * 31 + 7) % 251) as u8).collect();
        let shards = packetize_video_frame(
            VideoFrameMeta {
                stream_id: 0,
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
                stream_id: 0,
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
