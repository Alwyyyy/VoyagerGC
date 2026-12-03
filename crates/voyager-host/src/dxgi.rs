#[cfg(windows)]
use anyhow::Result;
#[cfg(windows)]
use windows::Win32::Graphics::{Direct3D11 as d3d, Dxgi::Common as dxgi};

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CaptureFrame {
    Fresh,
    Cached,
    Unavailable,
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct CursorOverlay {
    x: i32,
    y: i32,
    is_ibeam: bool,
}

/// Live DXGI Desktop Duplication capturer (`IDXGIOutputDuplication`) on Windows.
#[cfg(windows)]
pub struct DxgiDesktopCapturer {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    duplication: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
    staging: Option<d3d::ID3D11Texture2D>,
    staging_layout: (u32, u32, dxgi::DXGI_FORMAT),
    gpu_nv12: Option<GpuNv12>,
    gpu_nv12_disabled: bool,
    origin_x: i32,
    origin_y: i32,
    width: u32,
    height: u32,
    cached_size: Option<(usize, usize)>,
    copy_pending_since: Option<std::time::Instant>,
    col_lut: Vec<i32>,
    col_lut_key: (usize, usize),
    base_nv12: Vec<u8>,
    last_cursor: Option<CursorOverlay>,
}

#[cfg(windows)]
impl DxgiDesktopCapturer {
    pub fn new() -> Result<Self> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIOutput1};

        let (device, context) = create_d3d11_device()?;
        unsafe {
            let dxgi_device: IDXGIDevice = device.cast()?;
            let adapter = dxgi_device.GetAdapter()?;
            // Prefer the Windows primary monitor (origin 0,0) so multi-monitor PCs always capture
            // and receive pointer input on the exact same monitor.
            let mut chosen = None;
            for idx in 0..8 {
                let Ok(out) = adapter.EnumOutputs(idx) else {
                    break;
                };
                if let Ok(desc) = out.GetDesc() {
                    if desc.DesktopCoordinates.left == 0 && desc.DesktopCoordinates.top == 0 {
                        chosen = Some((out, desc));
                        break;
                    }
                    if chosen.is_none() {
                        chosen = Some((out, desc));
                    }
                }
            }
            let (output, desc) = match chosen {
                Some(pair) => pair,
                None => {
                    let out = adapter.EnumOutputs(0)?;
                    let desc = out.GetDesc()?;
                    (out, desc)
                }
            };
            let output1: IDXGIOutput1 = output.cast()?;
            let origin_x = desc.DesktopCoordinates.left;
            let origin_y = desc.DesktopCoordinates.top;
            let width =
                (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).max(1) as u32;
            let height =
                (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).max(1) as u32;
            let duplication = output1.DuplicateOutput(&device)?;

            Ok(Self {
                device,
                context,
                duplication,
                staging: None,
                staging_layout: (0, 0, dxgi::DXGI_FORMAT_UNKNOWN),
                gpu_nv12: None,
                gpu_nv12_disabled: false,
                origin_x,
                origin_y,
                width,
                height,
                cached_size: None,
                copy_pending_since: None,
                col_lut: Vec::new(),
                col_lut_key: (0, 0),
                base_nv12: Vec::new(),
                last_cursor: None,
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Use the most recent completed staging copy, even when the game has the GPU busy.
    pub fn capture_nv12(
        &mut self,
        width: usize,
        height: usize,
        out: &mut Vec<u8>,
    ) -> Result<CaptureFrame> {
        use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO};

        let mut fresh = self.read_pending_copy(width, height)?;
        if self.copy_pending_since.is_none() {
            unsafe {
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource = None;
                match self
                    .duplication
                    .AcquireNextFrame(0, &mut info, &mut resource)
                {
                    Ok(()) => {
                        let copy = if info.LastPresentTime != 0
                            || self.cached_size != Some((width, height))
                        {
                            self.queue_desktop_copy(
                                resource,
                                ((width & !1) as u32, (height & !1) as u32),
                            )
                        } else {
                            Ok(())
                        };
                        let release = self.duplication.ReleaseFrame();
                        copy?;
                        release?;
                    }
                    Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                    Err(err) => return Err(err.into()),
                }
            }

            if self.copy_pending_since.is_some() {
                if !fresh {
                    fresh = self.read_pending_copy(width, height)?;
                }
                if self.copy_pending_since.is_some() {
                    // Submit the copy for the next tick without waiting for the GPU.
                    unsafe { self.context.Flush() };
                }
            }
        }

        let dw = width & !1;
        let dh = height & !1;
        let expected_len = dw * dh * 3 / 2;
        if self.cached_size != Some((width, height)) || self.base_nv12.len() != expected_len {
            return Ok(CaptureFrame::Unavailable);
        }

        let cursor = query_cursor_overlay(
            self.origin_x,
            self.origin_y,
            self.width,
            self.height,
            dw,
            dh,
        );
        let cursor_changed = cursor != self.last_cursor;
        if fresh || cursor_changed || out.len() != expected_len {
            out.clear();
            out.extend_from_slice(&self.base_nv12);
            if let Some(c) = cursor {
                draw_cursor_on_nv12(out, dw, dh, c.x, c.y, c.is_ibeam);
            }
            self.last_cursor = cursor;
            return Ok(CaptureFrame::Fresh);
        }

        Ok(self.cached_frame(width, height))
    }

    fn cached_frame(&self, width: usize, height: usize) -> CaptureFrame {
        if self.cached_size == Some((width, height)) {
            CaptureFrame::Cached
        } else {
            CaptureFrame::Unavailable
        }
    }

    fn queue_desktop_copy(
        &mut self,
        resource: Option<windows::Win32::Graphics::Dxgi::IDXGIResource>,
        dst: (u32, u32),
    ) -> Result<()> {
        use windows::core::Interface;
        let src: d3d::ID3D11Texture2D = resource
            .ok_or_else(|| anyhow::anyhow!("null DXGI resource"))?
            .cast()?;
        let mut desc = d3d::D3D11_TEXTURE2D_DESC::default();
        unsafe { src.GetDesc(&mut desc) };
        self.width = desc.Width;
        self.height = desc.Height;

        let (source, copy_desc) = if !self.gpu_nv12_disabled
            && dst.0 > 0
            && dst.1 > 0
            && dst.0 <= desc.Width
            && dst.1 <= desc.Height
        {
            match self.queue_gpu_nv12(&src, desc, dst) {
                Ok(texture) => {
                    let mut desc = d3d::D3D11_TEXTURE2D_DESC::default();
                    unsafe { texture.GetDesc(&mut desc) };
                    (texture, desc)
                }
                Err(error) => {
                    tracing::info!(
                        "DXGI GPU NV12 unavailable, retaining CPU conversion: {error:#}"
                    );
                    self.gpu_nv12 = None;
                    self.gpu_nv12_disabled = true;
                    (src, desc)
                }
            }
        } else {
            (src, desc)
        };

        self.copy_to_staging(&source, copy_desc)?;
        self.copy_pending_since = Some(std::time::Instant::now());
        Ok(())
    }

    fn queue_gpu_nv12(
        &mut self,
        src: &d3d::ID3D11Texture2D,
        desc: d3d::D3D11_TEXTURE2D_DESC,
        dst: (u32, u32),
    ) -> Result<d3d::ID3D11Texture2D> {
        let layout = (desc.Width, desc.Height, desc.Format, dst);
        if self
            .gpu_nv12
            .as_ref()
            .is_none_or(|gpu| gpu.layout != layout)
        {
            let gpu = GpuNv12::new(&self.device, &self.context, layout)?;
            // Verify that the encoder-sized NV12 surface can be read back before switching.
            self.ensure_staging(gpu.output_desc)?;
            tracing::info!(
                "DXGI GPU NV12 enabled: {}x{} -> {}x{}",
                desc.Width,
                desc.Height,
                dst.0,
                dst.1
            );
            self.gpu_nv12 = Some(gpu);
        }
        let gpu = self
            .gpu_nv12
            .as_ref()
            .expect("initialized GPU video processor");
        gpu.blit(src)?;
        Ok(gpu.output.clone())
    }

    fn copy_to_staging(
        &mut self,
        source: &d3d::ID3D11Texture2D,
        desc: d3d::D3D11_TEXTURE2D_DESC,
    ) -> Result<()> {
        self.ensure_staging(desc)?;
        unsafe {
            self.context
                .CopyResource(self.staging.as_ref().expect("staging texture"), source);
        }
        Ok(())
    }

    fn ensure_staging(&mut self, mut desc: d3d::D3D11_TEXTURE2D_DESC) -> Result<()> {
        let layout = (desc.Width, desc.Height, desc.Format);
        if self.staging_layout != layout || self.staging.is_none() {
            desc.Usage = d3d::D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = d3d::D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging = None;
            unsafe {
                self.device
                    .CreateTexture2D(&desc, None, Some(&mut staging))?
            };
            self.staging = Some(staging.ok_or_else(|| anyhow::anyhow!("null staging texture"))?);
            self.staging_layout = layout;
        }
        Ok(())
    }

    fn read_pending_copy(&mut self, width: usize, height: usize) -> Result<bool> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
        };
        use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;
        let Some(since) = self.copy_pending_since else {
            return Ok(false);
        };
        let staging = self
            .staging
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("staging texture unavailable"))?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            match self.context.Map(
                staging,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            ) {
                Ok(()) => {}
                Err(error)
                    if error.code() == DXGI_ERROR_WAS_STILL_DRAWING
                        && since.elapsed() < std::time::Duration::from_millis(500) =>
                {
                    return Ok(false)
                }
                Err(error) if self.staging_layout.2 == dxgi::DXGI_FORMAT_NV12 => {
                    tracing::warn!(
                        "DXGI GPU NV12 readback failed, resuming CPU conversion: {error}"
                    );
                    self.copy_pending_since = None;
                    self.staging = None;
                    self.gpu_nv12 = None;
                    self.gpu_nv12_disabled = true;
                    return Ok(false);
                }
                Err(error) => return Err(error.into()),
            }
            self.copy_pending_since = None;
            let pitch = mapped.RowPitch as usize;
            let src_w = self.staging_layout.0 as usize;
            let src_h = self.staging_layout.1 as usize;
            if self.staging_layout.2 == dxgi::DXGI_FORMAT_NV12 {
                let rows = src_h + src_h / 2;
                let len = (rows - 1) * pitch + src_w;
                let pixels = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), len);
                copy_nv12_rows(pixels, pitch, src_w, src_h, &mut self.base_nv12);
                self.context.Unmap(staging, 0);
                self.cached_size = Some((width, height));
                return Ok(true);
            }
            let len = (src_h - 1) * pitch + src_w * 4;
            let pixels = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), len);
            let dw = width & !1;
            if self.col_lut_key != (src_w, dw) {
                self.col_lut.clear();
                if src_w != dw {
                    self.col_lut
                        .extend((0..dw).map(|x| ((x * src_w / dw) * 4) as i32));
                }
                self.col_lut_key = (src_w, dw);
            }
            convert_nv12_with_lut(
                pixels,
                (src_w, src_h),
                pitch,
                (width, height),
                &self.col_lut,
                &mut self.base_nv12,
            );
            self.context.Unmap(staging, 0);
        }
        self.cached_size = Some((width, height));
        Ok(true)
    }
}

#[cfg(windows)]
fn create_d3d11_device() -> Result<(d3d::ID3D11Device, d3d::ID3D11DeviceContext)> {
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    let mut device = None;
    let mut context = None;
    unsafe {
        d3d::D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            d3d::D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            d3d::D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    Ok((
        device.ok_or_else(|| anyhow::anyhow!("D3D11CreateDevice returned null device"))?,
        context.ok_or_else(|| anyhow::anyhow!("D3D11CreateDevice returned null context"))?,
    ))
}

#[cfg(windows)]
struct GpuNv12 {
    layout: (u32, u32, dxgi::DXGI_FORMAT, (u32, u32)),
    device: d3d::ID3D11VideoDevice,
    context: d3d::ID3D11VideoContext1,
    enumerator: d3d::ID3D11VideoProcessorEnumerator,
    processor: d3d::ID3D11VideoProcessor,
    output: d3d::ID3D11Texture2D,
    output_view: d3d::ID3D11VideoProcessorOutputView,
    output_desc: d3d::D3D11_TEXTURE2D_DESC,
}

#[cfg(windows)]
impl GpuNv12 {
    fn new(
        device: &d3d::ID3D11Device,
        context: &d3d::ID3D11DeviceContext,
        layout: (u32, u32, dxgi::DXGI_FORMAT, (u32, u32)),
    ) -> Result<Self> {
        use windows::{core::Interface, Win32::Foundation::RECT};
        let (input_width, input_height, input_format, (width, height)) = layout;
        let context: d3d::ID3D11VideoContext1 = context.cast()?;
        let video_device: d3d::ID3D11VideoDevice = device.cast()?;
        let content = d3d::D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: d3d::D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputWidth: input_width,
            InputHeight: input_height,
            OutputWidth: width,
            OutputHeight: height,
            InputFrameRate: dxgi::DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            OutputFrameRate: dxgi::DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            Usage: d3d::D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        unsafe {
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
            let conversion: d3d::ID3D11VideoProcessorEnumerator1 = enumerator.cast()?;
            let input_color = dxgi::DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
            let output_color = dxgi::DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601;
            anyhow::ensure!(
                conversion
                    .CheckVideoProcessorFormatConversion(
                        input_format,
                        input_color,
                        dxgi::DXGI_FORMAT_NV12,
                        output_color,
                    )?
                    .as_bool(),
                "BT.601 limited-range NV12 conversion not supported"
            );
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            let rect = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                d3d::D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, input_color);
            context.VideoProcessorSetOutputColorSpace1(&processor, output_color);
            context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&rect));
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&rect));

            let output_desc = d3d::D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: dxgi::DXGI_FORMAT_NV12,
                SampleDesc: dxgi::DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: d3d::D3D11_USAGE_DEFAULT,
                BindFlags: d3d::D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let mut output = None;
            device.CreateTexture2D(&output_desc, None, Some(&mut output))?;
            let output = output.ok_or_else(|| anyhow::anyhow!("null GPU video output"))?;
            let desc = d3d::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: d3d::D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut output_view = None;
            video_device.CreateVideoProcessorOutputView(
                &output,
                &enumerator,
                &desc,
                Some(&mut output_view),
            )?;
            let output_view =
                output_view.ok_or_else(|| anyhow::anyhow!("null GPU video output view"))?;
            Ok(Self {
                layout,
                device: video_device,
                context,
                enumerator,
                processor,
                output,
                output_view,
                output_desc,
            })
        }
    }

    fn blit(&self, input: &d3d::ID3D11Texture2D) -> Result<()> {
        use std::mem::ManuallyDrop;
        let desc = d3d::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: d3d::D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        unsafe {
            let mut view = None;
            self.device.CreateVideoProcessorInputView(
                input,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )?;
            anyhow::ensure!(view.is_some(), "null GPU video input view");
            let mut stream = [d3d::D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(view),
                ..Default::default()
            }];
            let result =
                self.context
                    .VideoProcessorBlt(&self.processor, &self.output_view, 0, &stream);
            drop(ManuallyDrop::take(&mut stream[0].pInputSurface));
            result?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn query_cursor_overlay(
    origin_x: i32,
    origin_y: i32,
    src_w: u32,
    src_h: u32,
    dst_w: usize,
    dst_h: usize,
) -> Option<CursorOverlay> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    let (px, py, is_ibeam) = crate::input::query_cursor_screen_pos()?;
    let rel_x = px - origin_x;
    let rel_y = py - origin_y;
    if rel_x < 0 || rel_y < 0 || rel_x >= src_w as i32 || rel_y >= src_h as i32 {
        return None;
    }
    let x = ((rel_x as i64 * dst_w as i64) / src_w as i64) as i32;
    let y = ((rel_y as i64 * dst_h as i64) / src_h as i64) as i32;
    Some(CursorOverlay { x, y, is_ibeam })
}

/// Composites a crisp hardware-independent mouse cursor (arrow or I-Beam) directly onto NV12.
#[cfg(any(windows, test))]
fn draw_cursor_on_nv12(
    nv12: &mut [u8],
    width: usize,
    height: usize,
    cx: i32,
    cy: i32,
    is_ibeam: bool,
) {
    // 14x21 classic Windows arrow bitmap ('#' = black border, 'W' = white fill, '.' = transparent)
    const ARROW: [&[u8]; 21] = [
        b"#.............",
        b"##............",
        b"#W#...........",
        b"#WW#..........",
        b"#WWW#.........",
        b"#WWWW#........",
        b"#WWWWW#.......",
        b"#WWWWWW#......",
        b"#WWWWWWW#.....",
        b"#WWWWWWWW#....",
        b"#WWWWWWWWW#...",
        b"#WWWWWWWWWW#..",
        b"#WWWWWW#####..",
        b"#WWW#WW#......",
        b"#WW##WW#......",
        b"#W#..#WW#.....",
        b"##...#WW#.....",
        b"#.....#WW#....",
        b"......#WW#....",
        b".......##.....",
        b"..............",
    ];
    // 9x17 crisp I-Beam bitmap centered around hotspot (4, 8)
    const IBEAM: [&[u8]; 17] = [
        b"###...###",
        b"#W#...#W#",
        b".###.###.",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b"...#W#...",
        b".###.###.",
        b"#W#...#W#",
        b"###...###",
    ];

    let y_len = width * height;
    if nv12.len() < y_len + y_len / 2 {
        return;
    }
    let (y_plane, uv_plane) = nv12.split_at_mut(y_len);
    let (rows, off_x, off_y): (&[&[u8]], i32, i32) = if is_ibeam {
        (&IBEAM, -4, -8)
    } else {
        (&ARROW, 0, 0)
    };

    for (dy, row) in rows.iter().enumerate() {
        let py = cy + off_y + dy as i32;
        if py < 0 || py >= height as i32 {
            continue;
        }
        let pyu = py as usize;
        for (dx, &cell) in row.iter().enumerate() {
            if cell == b'.' {
                continue;
            }
            let px = cx + off_x + dx as i32;
            if px < 0 || px >= width as i32 {
                continue;
            }
            let pxu = px as usize;
            y_plane[pyu * width + pxu] = if cell == b'W' { 235 } else { 16 };
            let uv_idx = (pyu / 2) * width + (pxu & !1);
            uv_plane[uv_idx] = 128;
            uv_plane[uv_idx + 1] = 128;
        }
    }
}

#[cfg(any(windows, test))]
fn copy_nv12_rows(input: &[u8], pitch: usize, width: usize, height: usize, output: &mut Vec<u8>) {
    let rows = height + height / 2;
    let len = width * rows;
    output.resize(len, 0);
    if pitch == width {
        output.copy_from_slice(&input[..len]);
        return;
    }
    for (i, row) in output.chunks_exact_mut(width).enumerate() {
        let start = i * pitch;
        row.copy_from_slice(&input[start..start + width]);
    }
}

/// Fast BT.601 BGRA -> NV12 downscaler (nearest/box sampling) producing 4:2:0 planar buffers for H.264 hardware MFTs.
#[cfg(any(windows, test))]
pub fn bgra_to_scaled_nv12(
    bgra: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    out_nv12: &mut Vec<u8>,
) {
    convert_nv12(bgra, (src_w, src_h), src_w * 4, (dst_w, dst_h), out_nv12);
}

#[cfg(any(windows, test))]
fn convert_nv12(
    bgra: &[u8],
    (src_w, src_h): (usize, usize),
    pitch: usize,
    (dst_w, dst_h): (usize, usize),
    out_nv12: &mut Vec<u8>,
) {
    let dw = dst_w & !1;
    let columns: Vec<i32> = if src_w == dw {
        Vec::new()
    } else {
        (0..dw).map(|x| ((x * src_w / dw) * 4) as i32).collect()
    };
    convert_nv12_with_lut(
        bgra,
        (src_w, src_h),
        pitch,
        (dst_w, dst_h),
        &columns,
        out_nv12,
    );
}

#[cfg(any(windows, test))]
fn convert_nv12_with_lut(
    bgra: &[u8],
    (src_w, src_h): (usize, usize),
    pitch: usize,
    (dst_w, dst_h): (usize, usize),
    columns: &[i32],
    out_nv12: &mut Vec<u8>,
) {
    let dw = dst_w & !1;
    let dh = dst_h & !1;
    if dw == 0
        || dh == 0
        || src_w == 0
        || src_h == 0
        || bgra.len() < (src_h - 1) * pitch + src_w * 4
    {
        return;
    }
    let y_plane_len = dw * dh;
    let uv_plane_len = y_plane_len / 2;
    out_nv12.resize(y_plane_len + uv_plane_len, 128);

    let (y_plane, uv_plane) = out_nv12.split_at_mut(y_plane_len);
    let rows = (0..dh).map(|y| {
        let start = (y * src_h / dh) * pitch;
        &bgra[start..start + src_w * 4]
    });
    for (src, dst) in rows.clone().zip(y_plane.chunks_exact_mut(dw)) {
        luma_row(src, columns, dst);
    }
    for (src, dst) in rows.step_by(2).zip(uv_plane.chunks_exact_mut(dw)) {
        if columns.is_empty() {
            for (x, uv) in dst.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let offset = x * 8;
                let b = i32::from(src[offset]);
                let g = i32::from(src[offset + 1]);
                let r = i32::from(src[offset + 2]);
                uv[0] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
                uv[1] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
            }
        } else {
            for (&offset, uv) in columns
                .iter()
                .step_by(2)
                .zip(dst.as_chunks_mut::<2>().0.iter_mut())
            {
                let offset = offset as usize;
                let b = i32::from(src[offset]);
                let g = i32::from(src[offset + 1]);
                let r = i32::from(src[offset + 2]);
                uv[0] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
                uv[1] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
            }
        }
    }
}

#[cfg(any(windows, test))]
fn luma(pixel: &[u8]) -> u8 {
    let [b, g, r] = [pixel[0], pixel[1], pixel[2]].map(u32::from);
    (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8
}

#[cfg(any(windows, test))]
fn luma_row_scaled(src: &[u8], columns: &[i32], dst: &mut [u8]) {
    for (&offset, y) in columns.iter().zip(dst) {
        *y = luma(&src[offset as usize..]);
    }
}

#[cfg(any(windows, test))]
fn luma_row(src: &[u8], columns: &[i32], dst: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        let pixels = dst.len() / 4 * 4;
        // Offsets come from the horizontal table and select complete BGRA pixels in this row.
        unsafe {
            let mask = _mm_set1_epi32(255);
            let (bs, gs, rs) = (_mm_set1_epi16(25), _mm_set1_epi16(129), _mm_set1_epi16(66));
            let bias = _mm_set1_epi32(128);
            let black = _mm_set1_epi32(16);
            for (i, output) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = i * 4;
                let bgra = if columns.is_empty() {
                    _mm_loadu_si128(src.as_ptr().add(x * 4).cast())
                } else {
                    let sample = |x: usize| {
                        src.as_ptr()
                            .add(columns[x] as usize)
                            .cast::<i32>()
                            .read_unaligned()
                    };
                    _mm_set_epi32(sample(x + 3), sample(x + 2), sample(x + 1), sample(x))
                };
                let b = _mm_mullo_epi16(_mm_and_si128(bgra, mask), bs);
                let g = _mm_mullo_epi16(_mm_and_si128(_mm_srli_epi32::<8>(bgra), mask), gs);
                let r = _mm_mullo_epi16(_mm_and_si128(_mm_srli_epi32::<16>(bgra), mask), rs);
                let sum = _mm_add_epi16(_mm_add_epi16(b, g), _mm_add_epi16(r, bias));
                let y = _mm_add_epi16(_mm_srli_epi16::<8>(sum), black);
                let packed = _mm_packs_epi32(y, y);
                let bytes = _mm_cvtsi128_si32(_mm_packus_epi16(packed, packed));
                output.copy_from_slice(&bytes.to_le_bytes());
            }
        }
        if columns.is_empty() {
            for (pixel, y) in src[pixels * 4..]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(&mut dst[pixels..])
            {
                *y = luma(pixel);
            }
        } else {
            luma_row_scaled(src, &columns[pixels..], &mut dst[pixels..]);
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        if columns.is_empty() {
            for (pixel, y) in src.as_chunks::<4>().0.iter().zip(dst) {
                *y = luma(pixel);
            }
        } else {
            luma_row_scaled(src, columns, dst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_visible_arrow_and_ibeam_cursor_onto_nv12() {
        let (w, h) = (64usize, 64usize);
        let mut nv12 = vec![100u8; w * h * 3 / 2];
        draw_cursor_on_nv12(&mut nv12, w, h, 10, 10, false);
        assert_eq!(nv12[10 * w + 10], 16); // tip border
        assert_eq!(nv12[12 * w + 11], 235); // white fill inside arrow
                                            // Edge clipping must never panic
        draw_cursor_on_nv12(&mut nv12, w, h, 0, 0, true);
        draw_cursor_on_nv12(&mut nv12, w, h, (w - 1) as i32, (h - 1) as i32, false);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a live Windows desktop"]
    fn live_dxgi_capture_produces_gpu_nv12() {
        let mut capture = DxgiDesktopCapturer::new().expect("live Windows desktop");
        let (width, height) = capture.dimensions();
        let output_size = (((width / 2) & !1) as usize, ((height / 2) & !1) as usize);
        let mut output = Vec::new();
        let timeout = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < timeout {
            if capture
                .capture_nv12(output_size.0, output_size.1, &mut output)
                .unwrap()
                == CaptureFrame::Fresh
            {
                assert_eq!(output.len(), output_size.0 * output_size.1 * 3 / 2);
                assert_eq!(
                    capture.staging_layout.2,
                    dxgi::DXGI_FORMAT_NV12,
                    "desktop used CPU fallback"
                );
                eprintln!(
                    "Live DXGI read back NV12 at {}x{}",
                    output_size.0, output_size.1
                );
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        panic!("desktop produced no frame");
    }

    #[cfg(windows)]
    #[test]
    fn gpu_video_processor_converts_red_to_scaled_limited_nv12() {
        let (device, context) = match create_d3d11_device() {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("D3D11 hardware unavailable: {error:#}");
                return;
            }
        };
        let w = 128u32;
        let out_w = 64u32;
        let fmt = dxgi::DXGI_FORMAT_B8G8R8A8_UNORM;
        let gpu = match GpuNv12::new(&device, &context, (w, w, fmt, (out_w, out_w))) {
            Ok(gpu) => gpu,
            Err(error) => {
                eprintln!("GPU video conversion unsupported: {error:#}");
                return;
            }
        };
        let red = [0u8, 0, 255, 255].repeat((w * w) as usize);
        let src_desc = d3d::D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: w,
            Format: fmt,
            BindFlags: 0,
            ..gpu.output_desc
        };
        let initial = d3d::D3D11_SUBRESOURCE_DATA {
            pSysMem: red.as_ptr().cast(),
            SysMemPitch: w * 4,
            SysMemSlicePitch: 0,
        };
        let mut source = None;
        let mut staging = None;
        let staging_desc = d3d::D3D11_TEXTURE2D_DESC {
            Usage: d3d::D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: d3d::D3D11_CPU_ACCESS_READ.0 as u32,
            ..gpu.output_desc
        };
        let mut pixels = Vec::new();
        unsafe {
            device
                .CreateTexture2D(&src_desc, Some(&initial), Some(&mut source))
                .unwrap();
            gpu.blit(&source.unwrap()).unwrap();
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .unwrap();
            let staging = staging.unwrap();
            context.CopyResource(&staging, &gpu.output);
            let mut mapped = d3d::D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, d3d::D3D11_MAP_READ, 0, Some(&mut mapped))
                .unwrap();
            let pitch = mapped.RowPitch as usize;
            let w = out_w as usize;
            let mapped_pixels =
                std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * (w + w / 2 - 1) + w);
            copy_nv12_rows(mapped_pixels, pitch, w, w, &mut pixels);
            context.Unmap(&staging, 0);
        }
        let y_size = (out_w * out_w) as usize;
        assert!(
            (78..=85).contains(&pixels[y_size / 2]),
            "unexpected GPU luma: {}",
            pixels[y_size / 2]
        );
        assert!(
            (86..=94).contains(&pixels[y_size]),
            "unexpected GPU chroma U: {}",
            pixels[y_size]
        );
        assert!(
            (235..=245).contains(&pixels[y_size + 1]),
            "unexpected GPU chroma V: {}",
            pixels[y_size + 1]
        );
        eprintln!("D3D11 hardware produced correctly scaled BT.601 NV12");
    }

    #[test]
    fn repacks_pitched_nv12_without_copying_padding() {
        let mapped = [1, 2, 90, 90, 3, 4, 90, 90, 5, 6];
        let mut packed = Vec::new();
        copy_nv12_rows(&mapped, 4, 2, 2, &mut packed);
        assert_eq!(packed, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn scaled_luma_matches_reference_with_pitch_and_simd_tail() {
        let (sw, sh, pitch, dw, dh) = (32, 12, 144, 18, 6);
        let pixels: Vec<u8> = (0..pitch * sh)
            .map(|i| ((i * 31 + i / 5) % 256) as u8)
            .collect();
        let mut output = Vec::new();
        convert_nv12(&pixels, (sw, sh), pitch, (dw, dh), &mut output);
        let mut reference = Vec::new();
        for y in 0..dh {
            for x in 0..dw {
                let offset = y * sh / dh * pitch + x * sw / dw * 4;
                reference.push(luma(&pixels[offset..]));
            }
        }
        assert_eq!(output[..dw * dh], reference);
    }

    #[test]
    #[ignore = "local CPU microbenchmark"]
    fn benchmark_scaled_luma() {
        let (sw, dw) = (1920, 1280);
        let pixels: Vec<u8> = (0..sw * 4)
            .map(|i| ((i * 31 + i / 5) % 256) as u8)
            .collect();
        let columns: Vec<i32> = (0..dw).map(|x| ((x * sw / dw) * 4) as i32).collect();
        let mut dst = vec![0; dw];
        let now = std::time::Instant::now();
        for _ in 0..200_000 {
            luma_row_scaled(
                std::hint::black_box(&pixels),
                std::hint::black_box(&columns),
                std::hint::black_box(&mut dst),
            );
        }
        let scalar = now.elapsed();
        let now = std::time::Instant::now();
        for _ in 0..200_000 {
            luma_row(
                std::hint::black_box(&pixels),
                std::hint::black_box(&columns),
                std::hint::black_box(&mut dst),
            );
        }
        eprintln!(
            "scaled luma 1920 -> 1280: scalar {scalar:?}, dispatched {:?}",
            now.elapsed()
        );
    }

    #[test]
    fn converts_pitched_bgra_with_simd_and_scalar_tail() {
        let mut bgra = vec![0xff; 56];
        let colors = [
            [0, 0, 0, 0],
            [255, 255, 255, 0],
            [0, 0, 255, 0],
            [0, 255, 0, 0],
            [255, 0, 0, 0],
            [42, 140, 222, 0],
        ];
        for (index, color) in colors.iter().enumerate() {
            let offset = index * 4;
            bgra[offset..offset + 4].copy_from_slice(color);
            bgra[32 + offset..36 + offset].copy_from_slice(color);
        }
        let mut nv12 = Vec::new();
        convert_nv12(&bgra, (6, 2), 32, (6, 2), &mut nv12);
        let expected: Vec<_> = colors.iter().map(|color| luma(color)).collect();
        assert_eq!(&nv12[..6], expected);
        assert_eq!(&nv12[6..12], expected);
        assert_eq!(&nv12[12..], &[128, 128, 90, 240, 240, 110]);
    }

    #[test]
    fn converts_bgra_frame_to_even_nv12_buffer() {
        // Pure red BGRA pixel (B=0, G=0, R=255, A=255)
        let mut bgra = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            bgra.extend_from_slice(&[0, 0, 255, 255]);
        }
        let mut nv12 = Vec::new();
        bgra_to_scaled_nv12(&bgra, 16, 16, 8, 8, &mut nv12);
        assert_eq!(nv12.len(), 8 * 8 * 3 / 2);
        // BT.601 Red: Y ~= 81, U ~= 90, V ~= 240
        assert!((78..=85).contains(&nv12[0]));
        assert!((86..=94).contains(&nv12[64]));
        assert!((235..=245).contains(&nv12[65]));
    }
}
