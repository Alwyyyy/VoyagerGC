#[cfg(windows)]
use anyhow::Result;
#[cfg(any(windows, test))]
use voyager_protocol::media::VideoCodecFormat;

/// Checks whether a byte buffer contains a valid H.264 Annex-B start code (`00 00 00 01` or `00 00 01`).
#[cfg(test)]
pub fn has_h264_annex_b_start_code(data: &[u8]) -> bool {
    if data.len() < 4 {
        return false;
    }
    data.windows(4).any(|w| w == [0, 0, 0, 1]) || data.windows(3).any(|w| w == [0, 0, 1])
}

#[cfg(any(windows, test))]
fn annex_b_nal_types(data: &[u8], codec: VideoCodecFormat) -> impl Iterator<Item = u8> + '_ {
    data.windows(4)
        .filter(|nal| nal[..3] == [0, 0, 1])
        .map(move |nal| match codec {
            VideoCodecFormat::HevcAnnexB => (nal[3] >> 1) & 0x3f,
            _ => nal[3] & 0x1f,
        })
}

#[cfg(any(windows, test))]
fn is_keyframe(data: &[u8], codec: VideoCodecFormat) -> bool {
    annex_b_nal_types(data, codec).any(|kind| match codec {
        VideoCodecFormat::HevcAnnexB => matches!(kind, 16..=21),
        _ => kind == 5,
    })
}

#[cfg(any(windows, test))]
fn has_parameter_sets(data: &[u8], codec: VideoCodecFormat) -> bool {
    let required = match codec {
        VideoCodecFormat::HevcAnnexB => (1u64 << 32) | (1 << 33) | (1 << 34),
        _ => (1 << 7) | (1 << 8),
    };
    let present = annex_b_nal_types(data, codec).fold(0u64, |mask, kind| mask | (1 << kind));
    present & required == required
}

#[cfg(any(windows, test))]
fn take_nal<'a>(input: &mut &'a [u8], length_bytes: usize) -> Option<&'a [u8]> {
    let length = input
        .get(..length_bytes)?
        .iter()
        .fold(0usize, |length, byte| (length << 8) | usize::from(*byte));
    if length == 0 {
        return None;
    }
    let tail = input.get(length_bytes..)?;
    let nal = tail.get(..length)?;
    *input = &tail[length..];
    Some(nal)
}

#[cfg(any(windows, test))]
fn normalize_sample(mut input: &[u8], length_bytes: usize) -> Option<Vec<u8>> {
    if !(1..=4).contains(&length_bytes) || input.is_empty() {
        return None;
    }
    let mut output = Vec::with_capacity(input.len());
    while !input.is_empty() {
        let nal = take_nal(&mut input, length_bytes)?;
        output.extend_from_slice(&[0, 0, 0, 1]);
        output.extend_from_slice(nal);
    }
    Some(output)
}

#[cfg(any(windows, test))]
fn config_record_header(data: &[u8], codec: VideoCodecFormat) -> Option<(Vec<u8>, usize)> {
    if data.first() != Some(&1) {
        return None;
    }
    let (mut input, groups, length_bytes) = if codec == VideoCodecFormat::HevcAnnexB {
        (
            data.get(23..)?,
            *data.get(22)?,
            usize::from(*data.get(21)? & 3) + 1,
        )
    } else {
        (data.get(6..)?, 2, usize::from(*data.get(4)? & 3) + 1)
    };
    let mut header = Vec::new();
    for group in 0..groups {
        let count = if codec == VideoCodecFormat::HevcAnnexB {
            let fields = input.get(..3)?;
            let count = u16::from_be_bytes([fields[1], fields[2]]);
            input = &input[3..];
            count
        } else if group == 0 {
            u16::from(*data.get(5)? & 31)
        } else {
            let (&count, remaining) = input.split_first()?;
            input = remaining;
            u16::from(count)
        };
        for _ in 0..count {
            header.extend_from_slice(&[0, 0, 0, 1]);
            header.extend_from_slice(take_nal(&mut input, 2)?);
        }
    }
    has_parameter_sets(&header, codec).then_some((header, length_bytes))
}

#[cfg(windows)]
#[derive(Clone, Copy)]
struct EncoderConfig {
    width: u32,
    height: u32,
    fps: u32,
    bitrate_bps: u32,
    codec: VideoCodecFormat,
    full_range: bool,
    constrain_bursts: bool,
}

#[cfg(windows)]
fn video_subtype(codec: VideoCodecFormat) -> windows::core::GUID {
    use windows::Win32::Media::MediaFoundation::{MFVideoFormat_H264, MFVideoFormat_HEVC};
    match codec {
        VideoCodecFormat::HevcAnnexB => MFVideoFormat_HEVC,
        _ => MFVideoFormat_H264,
    }
}

#[cfg(windows)]
pub struct MfH264Encoder {
    transform: windows::Win32::Media::MediaFoundation::IMFTransform,
    event_gen: Option<windows::Win32::Media::MediaFoundation::IMFMediaEventGenerator>,
    codec_api: Option<windows::Win32::Media::MediaFoundation::ICodecAPI>,
    width: u32,
    height: u32,
    codec: VideoCodecFormat,
    full_range: bool,
    input_credits: u32,
    in_flight: u32,
    frame_duration_100ns: i64,
    constrain_bursts: bool,
    mft_provides_samples: bool,
    output_buf_size: u32,
    parameter_sets: Vec<u8>,
    length_bytes: Option<usize>,
    name: String,
    is_hardware: bool,
    _platform: Option<MfPlatform>,
}

#[cfg(windows)]
impl MfH264Encoder {
    /// Tries hardware and synchronous encoders for the requested codec, with AVC as the HEVC fallback.
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        codec: VideoCodecFormat,
        full_range: bool,
        constrain_bursts: bool,
    ) -> Result<Self> {
        use anyhow::anyhow;
        use windows::Win32::Media::MediaFoundation::{
            MFStartup, MFSTARTUP_NOSOCKET, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
            MFT_ENUM_FLAG_SYNCMFT, MF_VERSION,
        };
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

        let mut config = EncoderConfig {
            width: (width & !1).clamp(160, 3840),
            height: (height & !1).clamp(90, 2160),
            fps: fps.clamp(15, 240),
            bitrate_bps,
            codec,
            full_range,
            constrain_bursts,
        };

        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        let mut platform = MfPlatform { started: false };
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)? };
        platform.started = true;

        let candidates = if codec == VideoCodecFormat::HevcAnnexB {
            &[VideoCodecFormat::HevcAnnexB, VideoCodecFormat::H264AnnexB][..]
        } else {
            &[VideoCodecFormat::H264AnnexB][..]
        };
        let mut last_error = anyhow!("No compatible Media Foundation encoder");
        for &candidate in candidates {
            config.codec = candidate;
            for (flags, hardware) in [
                (MFT_ENUM_FLAG_HARDWARE, true),
                (MFT_ENUM_FLAG_SYNCMFT, false),
            ] {
                match Self::try_init_with_flags(
                    config,
                    flags.0 | MFT_ENUM_FLAG_SORTANDFILTER.0,
                    hardware,
                ) {
                    Ok(mut encoder) => {
                        if candidate != codec {
                            tracing::warn!(
                                "HEVC encoder unavailable for this configuration; using H.264"
                            );
                        }
                        encoder._platform = Some(platform);
                        return Ok(encoder);
                    }
                    Err(error) => last_error = error,
                }
            }
        }
        Err(last_error.context("Media Foundation encoder initialization failed"))
    }

    fn try_init_with_flags(
        config: EncoderConfig,
        enum_flags: i32,
        is_hardware: bool,
    ) -> Result<Self> {
        use anyhow::anyhow;
        use windows::Win32::Media::MediaFoundation::{
            IMFActivate, IMFTransform, MFMediaType_Video, MFTEnumEx, MFT_FRIENDLY_NAME_Attribute,
            MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG, MFT_REGISTER_TYPE_INFO,
        };
        use windows::Win32::System::Com::CoTaskMemFree;

        unsafe {
            let output_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: video_subtype(config.codec),
            };

            let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG(enum_flags),
                None,
                Some(&output_info),
                &mut activates_ptr,
                &mut count,
            )?;

            let mut activates = Vec::with_capacity(count as usize);
            if !activates_ptr.is_null() {
                for idx in 0..count as usize {
                    activates.extend(std::ptr::read(activates_ptr.add(idx)));
                }
                CoTaskMemFree(Some(activates_ptr.cast()));
            }

            let mut last_error = anyhow!("no matching video MFT found");
            for act in activates {
                let name = read_mft_friendly_name(&act, MFT_FRIENDLY_NAME_Attribute)
                    .unwrap_or_else(|| "Windows video MFT".into());
                let candidate = act
                    .ActivateObject::<IMFTransform>()
                    .map_err(anyhow::Error::from)
                    .and_then(|transform| {
                        Self::configure(transform, name.clone(), config, is_hardware)
                    });
                match candidate {
                    Ok(encoder) => return Ok(encoder),
                    Err(error) => {
                        tracing::debug!(
                            "Video MFT {name} rejected stream configuration: {error:#}"
                        );
                        last_error = error.context(name);
                        let _ = act.ShutdownObject();
                    }
                }
            }
            Err(last_error)
        }
    }

    fn configure(
        transform: windows::Win32::Media::MediaFoundation::IMFTransform,
        name: String,
        config: EncoderConfig,
        is_hardware: bool,
    ) -> Result<Self> {
        use windows::core::Interface;
        use windows::Win32::Media::MediaFoundation::*;

        unsafe {
            let mut event_gen = None;
            if let Ok(attrs) = transform.GetAttributes() {
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
                if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    event_gen = Some(transform.cast::<IMFMediaEventGenerator>()?);
                }
            }

            let EncoderConfig {
                width,
                height,
                fps,
                bitrate_bps,
                codec,
                full_range,
                constrain_bursts,
            } = config;
            let frame_size = ((u64::from(width)) << 32) | u64::from(height);
            let frame_rate = ((u64::from(fps)) << 32) | 1u64;

            // Configure the compressed output before the NV12 input.
            let out_type: IMFMediaType = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &video_subtype(codec))?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps)?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, frame_size)?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, frame_rate)?;
            if full_range {
                out_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_0_255.0 as u32)?;
            }
            if codec == VideoCodecFormat::H264AnnexB {
                out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
            }
            if transform.SetOutputType(0, &out_type, 0).is_err() {
                let _ = out_type.DeleteItem(&MF_MT_MPEG2_PROFILE);
                transform.SetOutputType(0, &out_type, 0)?;
            }

            // 2. Configure NV12 input type
            let in_type: IMFMediaType = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, frame_size)?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, frame_rate)?;
            if full_range {
                in_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_0_255.0 as u32)?;
            }
            transform.SetInputType(0, &in_type, 0)?;

            let actual_rate = transform
                .GetOutputCurrentType(0)?
                .GetUINT64(&MF_MT_FRAME_RATE)?;
            let denominator = actual_rate & u64::from(u32::MAX);
            if denominator == 0 || (actual_rate >> 32) != u64::from(fps) * denominator {
                anyhow::bail!("encoder negotiated a different frame rate");
            }

            // 3. Enable low-latency encoding & 1-second GOP via ICodecAPI
            let codec_api = transform.cast::<ICodecAPI>().ok();
            if let Some(api) = codec_api.as_ref() {
                configure_low_latency_codec_api(api, bitrate_bps, fps, constrain_bursts);
            }

            let stream_info = transform.GetOutputStreamInfo(0)?;
            let flags = stream_info.dwFlags;
            let mft_provides_samples = (flags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32))
                != 0;
            let output_buf_size = stream_info.cbSize.max(width * height);

            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            Ok(Self {
                transform,
                event_gen,
                codec_api,
                width,
                height,
                codec,
                full_range,
                input_credits: 0,
                in_flight: 0,
                frame_duration_100ns: 10_000_000 / i64::from(fps),
                constrain_bursts,
                mft_provides_samples,
                output_buf_size,
                parameter_sets: Vec::new(),
                length_bytes: None,
                name,
                is_hardware,
                _platform: None,
            })
        }
    }

    pub fn encoder_name(&self) -> &str {
        &self.name
    }

    pub fn is_hardware(&self) -> bool {
        self.is_hardware
    }

    pub fn codec(&self) -> VideoCodecFormat {
        self.codec
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn update_bitrate(&self, bitrate_bps: u32) -> bool {
        use windows::core::VARIANT;
        use windows::Win32::Media::MediaFoundation::CODECAPI_AVEncCommonMeanBitRate;
        self.codec_api.as_ref().is_some_and(|api| unsafe {
            if api
                .SetValue(
                    &CODECAPI_AVEncCommonMeanBitRate,
                    &VARIANT::from(bitrate_bps),
                )
                .is_err()
            {
                return false;
            }
            if self.constrain_bursts {
                let fps = (10_000_000 / self.frame_duration_100ns) as u32;
                set_cbr_buffer(api, bitrate_bps, fps, true);
            }
            true
        })
    }

    pub fn can_submit(&self) -> bool {
        !self.is_async() || (self.input_credits > 0 && self.in_flight < 2)
    }

    pub fn is_async(&self) -> bool {
        self.event_gen.is_some()
    }

    pub fn has_pending_output(&self) -> bool {
        self.is_async() && self.in_flight > 0
    }

    pub fn submit_nv12(&mut self, nv12: &[u8], timestamp_us: u64, force_idr: bool) -> Result<()> {
        use windows::core::VARIANT;
        use windows::Win32::Media::MediaFoundation::{
            CODECAPI_AVEncVideoForceKeyFrame, MFCreateMemoryBuffer, MFCreateSample,
        };

        let expected_len = (self.width as usize) * (self.height as usize) * 3 / 2;
        if nv12.len() < expected_len {
            anyhow::bail!("NV12 buffer too small: {} < {}", nv12.len(), expected_len);
        }

        unsafe {
            if force_idr {
                if let Some(api) = self.codec_api.as_ref() {
                    let v = VARIANT::from(1u32);
                    let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &v);
                }
            }

            let in_buf = MFCreateMemoryBuffer(expected_len as u32)?;
            let mut ptr = std::ptr::null_mut();
            in_buf.Lock(&mut ptr, None, None)?;
            if self.full_range {
                // The capture converter produces studio-range NV12. Expand a copy
                // while filling the sample so the cached frame stays in studio range.
                let output = std::slice::from_raw_parts_mut(ptr, expected_len);
                let luma_len = self.width as usize * self.height as usize;
                let (y, uv) = output.split_at_mut(luma_len);
                for (dst, &src) in y.iter_mut().zip(nv12) {
                    *dst = ((u16::from(src.clamp(16, 235) - 16) * 255 + 109) / 219) as u8;
                }
                for (dst, &src) in uv.iter_mut().zip(&nv12[luma_len..]) {
                    *dst = ((u16::from(src.clamp(16, 240) - 16) * 255 + 112) / 224) as u8;
                }
            } else {
                std::ptr::copy_nonoverlapping(nv12.as_ptr(), ptr, expected_len);
            }
            in_buf.Unlock()?;
            in_buf.SetCurrentLength(expected_len as u32)?;

            let sample = MFCreateSample()?;
            sample.AddBuffer(&in_buf)?;
            sample.SetSampleTime(timestamp_us as i64 * 10)?;
            sample.SetSampleDuration(self.frame_duration_100ns)?;
            self.transform.ProcessInput(0, &sample, 0)?;
            if self.event_gen.is_some() {
                self.input_credits -= 1;
                self.in_flight += 1;
            }
            Ok(())
        }
    }

    pub fn poll_output(&mut self, output: &mut Vec<EncodedFrame>) -> Result<()> {
        use windows::Win32::Media::MediaFoundation::*;
        unsafe {
            if let Some(events) = self.event_gen.clone() {
                while output.len() < 8 {
                    let event = match events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                        Ok(event) => event,
                        Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                        Err(error) => return Err(error.into()),
                    };
                    event.GetStatus()?.ok()?;
                    match event.GetType()? as i32 {
                        kind if kind == METransformNeedInput.0 => self.input_credits += 1,
                        kind if kind == METransformHaveOutput.0 => {
                            if let Some(frame) = self.read_output()? {
                                self.in_flight = self.in_flight.saturating_sub(1);
                                output.push(frame);
                            }
                        }
                        _ => {}
                    }
                }
            } else {
                while output.len() < 8 {
                    match self.read_output() {
                        Ok(Some(frame)) => output.push(frame),
                        Ok(None) => break,
                        Err(error)
                            if error
                                .downcast_ref::<windows::core::Error>()
                                .is_some_and(|e| e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT) =>
                        {
                            break
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Ok(())
        }
    }

    unsafe fn read_output(&mut self) -> Result<Option<EncodedFrame>> {
        use windows::Win32::Media::MediaFoundation::MF_E_TRANSFORM_STREAM_CHANGE;
        match self.drain_one_output_sample() {
            Err(error)
                if error
                    .downcast_ref::<windows::core::Error>()
                    .is_some_and(|e| e.code() == MF_E_TRANSFORM_STREAM_CHANGE) =>
            {
                let media_type = self.transform.GetOutputAvailableType(0, 0)?;
                self.transform.SetOutputType(0, &media_type, 0)?;
                self.parameter_sets.clear();
                self.length_bytes = None;
                self.drain_one_output_sample()
            }
            result => result,
        }
    }

    unsafe fn drain_one_output_sample(&mut self) -> Result<Option<EncodedFrame>> {
        use windows::Win32::Media::MediaFoundation::{
            MFCreateMemoryBuffer, MFCreateSample, MFSampleExtension_CleanPoint,
            MFT_OUTPUT_DATA_BUFFER, MF_MT_MPEG_SEQUENCE_HEADER,
        };

        let sample = if self.mft_provides_samples {
            None
        } else {
            let s = MFCreateSample()?;
            let b = MFCreateMemoryBuffer(self.output_buf_size)?;
            s.AddBuffer(&b)?;
            Some(s)
        };

        let mut out_buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: std::mem::ManuallyDrop::new(sample),
            dwStatus: 0,
            pEvents: std::mem::ManuallyDrop::new(None),
        }];
        let mut status = 0u32;
        let res = self
            .transform
            .ProcessOutput(0, &mut out_buffers, &mut status);

        let out_sample =
            std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buffers[0].pSample));
        let _events = std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buffers[0].pEvents));

        res?;

        let Some(out_sample) = out_sample else {
            return Ok(None);
        };

        let clean_point = out_sample
            .GetUINT32(&MFSampleExtension_CleanPoint)
            .unwrap_or(0)
            != 0;
        let contiguous = out_sample.ConvertToContiguousBuffer()?;
        let mut ptr = std::ptr::null_mut();
        let mut cur_len = 0u32;
        contiguous.Lock(&mut ptr, None, Some(&mut cur_len))?;
        let mut bytes = if !ptr.is_null() && cur_len > 0 {
            std::slice::from_raw_parts(ptr, cur_len as usize).to_vec()
        } else {
            Vec::new()
        };
        contiguous.Unlock()?;

        if bytes.is_empty() {
            Ok(None)
        } else {
            let starts_with_code =
                bytes.starts_with(&[0, 0, 1]) || bytes.starts_with(&[0, 0, 0, 1]);
            if self.parameter_sets.is_empty()
                && (!starts_with_code || clean_point || is_keyframe(&bytes, self.codec))
            {
                if let Ok(media_type) = self.transform.GetOutputCurrentType(0) {
                    if let Ok(size) = media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                        let mut header = vec![0; size as usize];
                        if media_type
                            .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)
                            .is_ok()
                        {
                            if has_parameter_sets(&header, self.codec) {
                                self.parameter_sets = header;
                            } else if let Some((header, length_bytes)) =
                                config_record_header(&header, self.codec)
                            {
                                self.parameter_sets = header;
                                self.length_bytes = Some(length_bytes);
                            }
                        }
                    }
                }
            }
            if self.length_bytes.is_some() || !starts_with_code {
                if let Some(normalized) = normalize_sample(&bytes, self.length_bytes.unwrap_or(4)) {
                    bytes = normalized;
                }
            }
            let keyframe = clean_point || is_keyframe(&bytes, self.codec);
            if keyframe
                && !self.parameter_sets.is_empty()
                && !has_parameter_sets(&bytes, self.codec)
            {
                let mut with_header = Vec::with_capacity(self.parameter_sets.len() + bytes.len());
                with_header.extend_from_slice(&self.parameter_sets);
                with_header.extend(bytes);
                bytes = with_header;
            }
            Ok(Some(EncodedFrame {
                bytes,
                keyframe,
                timestamp_us: out_sample.GetSampleTime()?.max(0) as u64 / 10,
            }))
        }
    }
}

#[cfg(windows)]
pub struct EncodedFrame {
    pub bytes: Vec<u8>,
    pub keyframe: bool,
    pub timestamp_us: u64,
}

#[cfg(windows)]
struct MfPlatform {
    started: bool,
}

#[cfg(windows)]
impl Drop for MfPlatform {
    fn drop(&mut self) {
        unsafe {
            if self.started {
                let _ = windows::Win32::Media::MediaFoundation::MFShutdown();
            }
            windows::Win32::System::Com::CoUninitialize();
        }
    }
}

#[cfg(windows)]
unsafe fn read_mft_friendly_name(
    act: &windows::Win32::Media::MediaFoundation::IMFActivate,
    key: windows::core::GUID,
) -> Option<String> {
    let len = act.GetStringLength(&key).ok()?;
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    act.GetString(&key, &mut buf, None).ok()?;
    let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..nul]))
}

#[cfg(windows)]
unsafe fn configure_low_latency_codec_api(
    api: &windows::Win32::Media::MediaFoundation::ICodecAPI,
    bitrate_bps: u32,
    fps: u32,
    constrain_bursts: bool,
) {
    use windows::core::VARIANT;
    use windows::Win32::Media::MediaFoundation::{
        eAVEncCommonRateControlMode_CBR, CODECAPI_AVEncCommonMeanBitRate,
        CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode,
        CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVLowLatencyMode,
    };

    let low_lat = VARIANT::from(true);
    let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &low_lat);

    let zero_b = VARIANT::from(0u32);
    let _ = api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &zero_b);

    let cbr = VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32);
    let _ = api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &cbr);

    let speed = VARIANT::from(33u32);
    let _ = api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &speed);

    let mean_br = VARIANT::from(bitrate_bps);
    let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &mean_br);
    set_cbr_buffer(api, bitrate_bps, fps, constrain_bursts);

    let gop = VARIANT::from(fps.max(15));
    let _ = api.SetValue(&CODECAPI_AVEncMPVGOPSize, &gop);
}

#[cfg(windows)]
unsafe fn set_cbr_buffer(
    api: &windows::Win32::Media::MediaFoundation::ICodecAPI,
    bitrate_bps: u32,
    fps: u32,
    constrain_bursts: bool,
) {
    use windows::core::VARIANT;
    use windows::Win32::Media::MediaFoundation::CODECAPI_AVEncCommonBufferSize;
    let bytes = if constrain_bursts {
        // Prefer a two-frame VBV on auto-bitrate remote sessions. A driver can decline this.
        bitrate_bps.div_ceil(fps * 4)
    } else {
        bitrate_bps / 48
    };
    if let Err(error) = api.SetValue(
        &CODECAPI_AVEncCommonBufferSize,
        &VARIANT::from(bytes.max(8_192)),
    ) {
        tracing::debug!("Encoder declined configured CBR buffer: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_length_prefixed_h264_and_its_configuration_record() {
        let avcc = [
            1, 66, 0, 30, 0xff, 0xe1, 0, 2, 0x67, 0x42, 1, 0, 2, 0x68, 0xce,
        ];
        let (header, prefix_size) =
            config_record_header(&avcc, VideoCodecFormat::H264AnnexB).unwrap();
        assert!(has_parameter_sets(&header, VideoCodecFormat::H264AnnexB));
        let sample = normalize_sample(
            &[0, 0, 0, 2, 0x65, 0xaa, 0, 0, 0, 2, 0x41, 0xbb],
            prefix_size,
        )
        .unwrap();
        assert!(is_keyframe(&sample, VideoCodecFormat::H264AnnexB));
        assert!(normalize_sample(&[0, 0, 0, 9, 0x65], prefix_size).is_none());
    }

    #[test]
    fn detects_h264_annex_b_start_codes_and_idr_keyframes() {
        let sps_idr = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88,
        ];
        assert!(has_h264_annex_b_start_code(&sps_idr));
        assert!(is_keyframe(&sps_idr, VideoCodecFormat::H264AnnexB));
        assert!(!is_keyframe(&sps_idr[..8], VideoCodecFormat::H264AnnexB));

        let p_frame = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x24];
        assert!(has_h264_annex_b_start_code(&p_frame));
        assert!(!is_keyframe(&p_frame, VideoCodecFormat::H264AnnexB));
    }

    #[test]
    fn detects_hevc_parameter_sets_and_random_access_frames() {
        let codec = VideoCodecFormat::HevcAnnexB;
        let header = [0, 0, 1, 64, 1, 0, 0, 0, 1, 66, 1, 0, 0, 1, 68, 1];
        assert!(has_parameter_sets(&header, codec));
        assert!(!has_parameter_sets(&header[..11], codec));
        assert!(!is_keyframe(&header, codec));
        assert!(is_keyframe(&[0, 0, 1, 38, 1], codec)); // IDR
        assert!(is_keyframe(&[0, 0, 0, 1, 42, 1], codec)); // CRA
        assert!(!is_keyframe(&[0, 0, 1, 2, 1], codec));
    }

    #[cfg(windows)]
    #[test]
    fn encodes_nv12_frames_into_real_h264_annex_b_bitstream() {
        use std::time::{Duration, Instant};
        let mut enc = MfH264Encoder::new(
            640,
            360,
            60,
            3_000_000,
            VideoCodecFormat::H264AnnexB,
            false,
            true,
        )
        .expect("init H.264 MFT");
        eprintln!(
            "Testing {} (hardware={}) at 640x360@60",
            enc.encoder_name(),
            enc.is_hardware()
        );
        let mut nv12 = vec![128u8; 640 * 360 * 3 / 2];
        let mut output = Vec::new();
        let mut submitted = 0u64;
        let mut emitted = 0u64;
        let mut has_keyframe = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && emitted < 8 {
            enc.poll_output(&mut output).expect("poll H.264 output");
            for frame in output.drain(..) {
                assert!(has_h264_annex_b_start_code(&frame.bytes));
                assert_eq!(frame.timestamp_us, emitted * 16_667);
                has_keyframe |= frame.keyframe;
                emitted += 1;
            }
            if submitted < 10 && enc.can_submit() {
                nv12[..640 * 360].fill(((submitted * 17 + 40) % 220) as u8);
                enc.submit_nv12(&nv12, submitted * 16_667, submitted == 0)
                    .expect("submit NV12");
                submitted += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            emitted >= 8,
            "{} emitted {emitted} frames",
            enc.encoder_name()
        );
        assert!(has_keyframe);
    }
}
