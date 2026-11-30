#[cfg(windows)]
use anyhow::Result;

/// Checks whether a byte buffer contains a valid H.264 Annex-B start code (`00 00 00 01` or `00 00 01`).
#[cfg(test)]
pub fn has_h264_annex_b_start_code(data: &[u8]) -> bool {
    if data.len() < 4 {
        return false;
    }
    data.windows(4).any(|w| w == [0, 0, 0, 1]) || data.windows(3).any(|w| w == [0, 0, 1])
}

/// An IDR slice marks a random access point. Parameter sets alone do not.
#[cfg(any(windows, test))]
pub fn is_h264_keyframe(data: &[u8]) -> bool {
    has_annex_b_nal(data, 5)
}

#[cfg(any(windows, test))]
fn has_annex_b_nal(data: &[u8], nal_type: u8) -> bool {
    data.windows(4)
        .any(|nal| nal[..3] == [0, 0, 1] && nal[3] & 0x1f == nal_type)
}

#[cfg(windows)]
pub struct MfH264Encoder {
    transform: windows::Win32::Media::MediaFoundation::IMFTransform,
    event_gen: Option<windows::Win32::Media::MediaFoundation::IMFMediaEventGenerator>,
    codec_api: Option<windows::Win32::Media::MediaFoundation::ICodecAPI>,
    width: u32,
    height: u32,
    input_credits: u32,
    in_flight: u32,
    frame_duration_100ns: i64,
    mft_provides_samples: bool,
    output_buf_size: u32,
    name: String,
    is_hardware: bool,
    _platform: Option<MfPlatform>,
}

#[cfg(windows)]
impl MfH264Encoder {
    /// Initializes a Windows Media Foundation H.264 encoder, preferring hardware MFTs (AMF/NVENC/QSV)
    /// and falling back cleanly to the built-in Windows synchronous H.264 MFT.
    pub fn new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Result<Self> {
        use anyhow::anyhow;
        use windows::Win32::Media::MediaFoundation::{
            MFStartup, MFSTARTUP_NOSOCKET, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
            MFT_ENUM_FLAG_SYNCMFT, MF_VERSION,
        };
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

        let w = (width & !1).clamp(160, 3840);
        let h = (height & !1).clamp(90, 2160);
        let target_fps = fps.clamp(15, 120);

        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        let mut platform = MfPlatform { started: false };
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)? };
        platform.started = true;

        // Try hardware async MFT first (AMD AMF / NVIDIA NVENC / Intel QSV), then built-in sync H.264 MFT.
        let hw_flags = MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0;
        let mut encoder =
            match Self::try_init_with_flags(w, h, target_fps, bitrate_bps, hw_flags, true) {
                Ok(encoder) => encoder,
                Err(error) => {
                    tracing::warn!(
                        "No hardware H.264 MFT accepted {w}x{h}@{target_fps}: {error:#}"
                    );
                    let flags = MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0;
                    Self::try_init_with_flags(w, h, target_fps, bitrate_bps, flags, false)
                        .map_err(|e| anyhow!("Media Foundation H.264 encoder init failed: {e:#}"))?
                }
            };
        encoder._platform = Some(platform);
        Ok(encoder)
    }

    fn try_init_with_flags(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        enum_flags: i32,
        is_hardware: bool,
    ) -> Result<Self> {
        use anyhow::anyhow;
        use windows::Win32::Media::MediaFoundation::{
            IMFActivate, IMFTransform, MFMediaType_Video, MFTEnumEx, MFT_FRIENDLY_NAME_Attribute,
            MFVideoFormat_H264, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG, MFT_REGISTER_TYPE_INFO,
        };
        use windows::Win32::System::Com::CoTaskMemFree;

        unsafe {
            let output_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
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

            let mut last_error = anyhow!("no matching H.264 MFT found");
            for act in activates {
                let name = read_mft_friendly_name(&act, MFT_FRIENDLY_NAME_Attribute)
                    .unwrap_or_else(|| "Windows H.264 MFT".into());
                let candidate = act
                    .ActivateObject::<IMFTransform>()
                    .map_err(anyhow::Error::from)
                    .and_then(|transform| {
                        Self::configure(
                            transform,
                            name.clone(),
                            (width, height),
                            fps,
                            bitrate_bps,
                            is_hardware,
                        )
                    });
                match candidate {
                    Ok(encoder) => return Ok(encoder),
                    Err(error) => {
                        tracing::debug!(
                            "H.264 MFT {name} rejected stream configuration: {error:#}"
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
        (width, height): (u32, u32),
        fps: u32,
        bitrate_bps: u32,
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

            let frame_size = ((u64::from(width)) << 32) | u64::from(height);
            let frame_rate = ((u64::from(fps)) << 32) | 1u64;

            // 1. Configure H.264 output type
            let out_type: IMFMediaType = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps.max(1_000_000))?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, frame_size)?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, frame_rate)?;
            let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32);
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
                configure_low_latency_codec_api(api, bitrate_bps, fps);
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
                input_credits: 0,
                in_flight: 0,
                frame_duration_100ns: 10_000_000 / i64::from(fps),
                mft_provides_samples,
                output_buf_size,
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

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn update_bitrate(&self, bitrate_bps: u32) {
        use windows::core::VARIANT;
        use windows::Win32::Media::MediaFoundation::CODECAPI_AVEncCommonMeanBitRate;
        if let Some(api) = self.codec_api.as_ref() {
            let val = VARIANT::from(bitrate_bps.max(1_000_000));
            unsafe {
                let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &val);
            }
        }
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
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), ptr, expected_len);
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
            if let Some(events) = self.event_gen.as_ref() {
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

    unsafe fn read_output(&self) -> Result<Option<EncodedFrame>> {
        use windows::Win32::Media::MediaFoundation::MF_E_TRANSFORM_STREAM_CHANGE;
        match self.drain_one_output_sample() {
            Err(error)
                if error
                    .downcast_ref::<windows::core::Error>()
                    .is_some_and(|e| e.code() == MF_E_TRANSFORM_STREAM_CHANGE) =>
            {
                let media_type = self.transform.GetOutputAvailableType(0, 0)?;
                self.transform.SetOutputType(0, &media_type, 0)?;
                self.drain_one_output_sample()
            }
            result => result,
        }
    }

    unsafe fn drain_one_output_sample(&self) -> Result<Option<EncodedFrame>> {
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
            let keyframe = clean_point || is_h264_keyframe(&bytes);
            if keyframe && !(has_annex_b_nal(&bytes, 7) && has_annex_b_nal(&bytes, 8)) {
                if let Ok(media_type) = self.transform.GetOutputCurrentType(0) {
                    if let Ok(size) = media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                        let mut header = vec![0; size as usize];
                        if media_type
                            .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)
                            .is_ok()
                            && has_annex_b_nal(&header, 7)
                            && has_annex_b_nal(&header, 8)
                        {
                            header.append(&mut bytes);
                            bytes = header;
                        }
                    }
                }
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

    let mean_br = VARIANT::from(bitrate_bps.max(1_000_000));
    let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &mean_br);

    let gop = VARIANT::from(fps.max(15));
    let _ = api.SetValue(&CODECAPI_AVEncMPVGOPSize, &gop);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_h264_annex_b_start_codes_and_idr_keyframes() {
        let sps_idr = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x01, 0x65, 0x88,
        ];
        assert!(has_h264_annex_b_start_code(&sps_idr));
        assert!(is_h264_keyframe(&sps_idr));
        assert!(!is_h264_keyframe(&sps_idr[..8]));

        let p_frame = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x24];
        assert!(has_h264_annex_b_start_code(&p_frame));
        assert!(!is_h264_keyframe(&p_frame));
    }

    #[cfg(windows)]
    #[test]
    fn encodes_nv12_frames_into_real_h264_annex_b_bitstream() {
        use std::time::{Duration, Instant};
        let mut enc = MfH264Encoder::new(640, 360, 60, 3_000_000).expect("init H.264 MFT");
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
