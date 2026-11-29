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

/// Checks whether an H.264 Annex-B buffer contains an IDR slice (NAL type 5) or SPS (NAL type 7).
#[cfg(any(windows, test))]
pub fn is_h264_keyframe(data: &[u8]) -> bool {
    let mut i = 0;
    while i + 4 < data.len() {
        let nal_offset = if data[i..i + 4] == [0, 0, 0, 1] {
            Some(i + 4)
        } else if data[i..i + 3] == [0, 0, 1] {
            Some(i + 3)
        } else {
            None
        };
        if let Some(off) = nal_offset {
            if off < data.len() {
                let nal_type = data[off] & 0x1F;
                if nal_type == 5 || nal_type == 7 {
                    return true;
                }
            }
            i = off;
        } else {
            i += 1;
        }
    }
    false
}

#[cfg(windows)]
pub struct MfH264Encoder {
    transform: windows::Win32::Media::MediaFoundation::IMFTransform,
    event_gen: Option<windows::Win32::Media::MediaFoundation::IMFMediaEventGenerator>,
    codec_api: Option<windows::Win32::Media::MediaFoundation::ICodecAPI>,
    width: u32,
    height: u32,
    fps: u32,
    frame_duration_100ns: i64,
    mft_provides_samples: bool,
    output_buf_size: u32,
    name: String,
    is_hardware: bool,
    mf_started: bool,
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

        let w = (width & !1).clamp(160, 1920);
        let h = (height & !1).clamp(90, 1080);
        let target_fps = fps.clamp(15, 60);

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
        }

        // Try hardware async MFT first (AMD AMF / NVIDIA NVENC / Intel QSV), then built-in sync H.264 MFT.
        let hw_flags = MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0;
        if let Ok(enc) = Self::try_init_with_flags(w, h, target_fps, bitrate_bps, hw_flags, true) {
            return Ok(enc);
        }

        let sw_flags = MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0;
        Self::try_init_with_flags(w, h, target_fps, bitrate_bps, sw_flags, false)
            .map_err(|e| anyhow!("Media Foundation H.264 encoder init failed: {e}"))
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
        use windows::core::Interface;
        use windows::Win32::Media::MediaFoundation::{
            eAVEncH264VProfile_Base, ICodecAPI, IMFActivate, IMFMediaEventGenerator, IMFMediaType,
            IMFTransform, MFCreateMediaType, MFMediaType_Video, MFTEnumEx,
            MFT_FRIENDLY_NAME_Attribute, MFVideoFormat_H264, MFVideoFormat_NV12,
            MFVideoInterlace_Progressive, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG,
            MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
            MFT_REGISTER_TYPE_INFO, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
            MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE,
            MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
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

            if count == 0 || activates_ptr.is_null() {
                return Err(anyhow!("no matching H.264 MFT found"));
            }

            let activates = std::slice::from_raw_parts(activates_ptr, count as usize);
            let mut chosen: Option<(IMFTransform, String)> = None;

            for act in activates.iter().flatten() {
                let name = read_mft_friendly_name(act, MFT_FRIENDLY_NAME_Attribute)
                    .unwrap_or_else(|| "Windows H.264 MFT".into());
                if let Ok(transform) = act.ActivateObject::<IMFTransform>() {
                    chosen = Some((transform, name));
                    break;
                }
            }

            // Release COM pointers and free array returned by MFTEnumEx.
            for idx in 0..(count as usize) {
                std::ptr::drop_in_place(activates_ptr.add(idx));
            }
            CoTaskMemFree(Some(activates_ptr as *const std::ffi::c_void));

            let (transform, name) =
                chosen.ok_or_else(|| anyhow!("failed to activate H.264 MFT"))?;

            let mut event_gen = None;
            if let Ok(attrs) = transform.GetAttributes() {
                if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    event_gen = transform.cast::<IMFMediaEventGenerator>().ok();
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
            transform.SetOutputType(0, &out_type, 0)?;

            // 2. Configure NV12 input type
            let in_type: IMFMediaType = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, frame_size)?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, frame_rate)?;
            transform.SetInputType(0, &in_type, 0)?;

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
                fps,
                frame_duration_100ns: 10_000_000 / i64::from(fps),
                mft_provides_samples,
                output_buf_size,
                name,
                is_hardware,
                mf_started: true,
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

    /// Encodes one NV12 frame into an H.264 Annex-B NAL bitstream packet.
    pub fn encode_nv12(
        &mut self,
        nv12: &[u8],
        frame_index: u64,
        force_idr: bool,
    ) -> Result<Option<(Vec<u8>, bool)>> {
        use windows::core::VARIANT;
        use windows::Win32::Media::MediaFoundation::{
            CODECAPI_AVEncVideoForceKeyFrame, METransformHaveOutput, METransformNeedInput,
            MFCreateMemoryBuffer, MFCreateSample, MFSampleExtension_CleanPoint,
            MFT_OUTPUT_DATA_BUFFER, MF_EVENT_FLAG_NONE, MF_E_TRANSFORM_NEED_MORE_INPUT,
            MF_E_TRANSFORM_STREAM_CHANGE,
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
            sample.SetSampleTime((frame_index as i64) * self.frame_duration_100ns)?;
            sample.SetSampleDuration(self.frame_duration_100ns)?;

            if let Some(ev_gen) = self.event_gen.as_ref() {
                // Async hardware MFT event handshake
                let mut input_fed = false;
                for _ in 0..8 {
                    let event = ev_gen.GetEvent(MF_EVENT_FLAG_NONE)?;
                    let etype = event.GetType()?;
                    if etype == METransformNeedInput.0 as u32 && !input_fed {
                        self.transform.ProcessInput(0, &sample, 0)?;
                        input_fed = true;
                    } else if etype == METransformHaveOutput.0 as u32 {
                        if let Some(out) = self.drain_one_output_sample()? {
                            return Ok(Some(out));
                        }
                    }
                    if input_fed && etype == METransformNeedInput.0 as u32 {
                        // Pipeline still warming up (first 1-2 frames)
                        break;
                    }
                }
                return Ok(None);
            }

            // Synchronous MFT flow
            self.transform.ProcessInput(0, &sample, 0)?;

            for _ in 0..4 {
                match self.drain_one_output_sample() {
                    Ok(Some(out)) => return Ok(Some(out)),
                    Ok(None) => return Ok(None),
                    Err(e) => {
                        if let Some(werr) = e.downcast_ref::<windows::core::Error>() {
                            if werr.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                                return Ok(None);
                            }
                            if werr.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                                if let Ok(new_type) = self.transform.GetOutputAvailableType(0, 0) {
                                    let _ = self.transform.SetOutputType(0, &new_type, 0);
                                }
                                continue;
                            }
                        }
                        return Err(e);
                    }
                }
            }

            // Keep `fps` referenced cleanly.
            let _ = self.fps;
            let _ = (
                MFT_OUTPUT_DATA_BUFFER::default(),
                MFSampleExtension_CleanPoint,
            );
            Ok(None)
        }
    }

    unsafe fn drain_one_output_sample(&self) -> Result<Option<(Vec<u8>, bool)>> {
        use windows::Win32::Media::MediaFoundation::{
            MFCreateMemoryBuffer, MFCreateSample, MFSampleExtension_CleanPoint,
            MFT_OUTPUT_DATA_BUFFER,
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
        let bytes = if !ptr.is_null() && cur_len > 0 {
            std::slice::from_raw_parts(ptr, cur_len as usize).to_vec()
        } else {
            Vec::new()
        };
        contiguous.Unlock()?;

        if bytes.is_empty() {
            Ok(None)
        } else {
            let keyframe = clean_point || is_h264_keyframe(&bytes);
            Ok(Some((bytes, keyframe)))
        }
    }
}

#[cfg(windows)]
impl Drop for MfH264Encoder {
    fn drop(&mut self) {
        if self.mf_started {
            unsafe {
                let _ = windows::Win32::Media::MediaFoundation::MFShutdown();
            }
            self.mf_started = false;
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
        CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncMPVDefaultBPictureCount,
        CODECAPI_AVEncMPVGOPSize, CODECAPI_AVLowLatencyMode,
    };

    let low_lat = VARIANT::from(true);
    let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &low_lat);

    let zero_b = VARIANT::from(0u32);
    let _ = api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &zero_b);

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

        let p_frame = [0x00, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x24];
        assert!(has_h264_annex_b_start_code(&p_frame));
        assert!(!is_h264_keyframe(&p_frame));
    }

    #[cfg(windows)]
    #[test]
    fn encodes_nv12_frames_into_real_h264_annex_b_bitstream() {
        let mut enc = MfH264Encoder::new(640, 360, 30, 3_000_000).expect("init H.264 MFT");
        let mut nv12 = vec![128u8; 640 * 360 * 3 / 2];
        let mut emitted = Vec::new();
        for idx in 0..8u64 {
            // Vary luma slightly each frame so encoder emits output frames promptly.
            for byte in nv12.iter_mut().take(640 * 360) {
                *byte = ((idx * 17 + 40) % 220) as u8;
            }
            if let Some((bytes, keyframe)) = enc.encode_nv12(&nv12, idx, idx == 0).expect("encode")
            {
                assert!(has_h264_annex_b_start_code(&bytes));
                emitted.push((bytes.len(), keyframe));
            }
        }
        assert!(
            !emitted.is_empty(),
            "H.264 MFT ({}) should emit at least one Annex-B frame",
            enc.encoder_name()
        );
    }
}
