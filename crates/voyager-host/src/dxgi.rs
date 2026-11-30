#[cfg(windows)]
use anyhow::Result;

/// Live DXGI Desktop Duplication capturer (`IDXGIOutputDuplication`) on Windows.
#[cfg(windows)]
pub struct DxgiDesktopCapturer {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    duplication: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
    staging: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    width: u32,
    height: u32,
    cached_size: Option<(usize, usize)>,
    col_lut: Vec<usize>,
    col_lut_key: (usize, usize),
}

#[cfg(windows)]
impl DxgiDesktopCapturer {
    pub fn new() -> Result<Self> {
        use anyhow::anyhow;
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
        };
        use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIOutput1};

        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(|| anyhow!("D3D11CreateDevice returned null device"))?;
            let context =
                context.ok_or_else(|| anyhow!("D3D11CreateDevice returned null context"))?;

            let dxgi_device: IDXGIDevice = device.cast()?;
            let adapter = dxgi_device.GetAdapter()?;
            let output = adapter.EnumOutputs(0)?;
            let output1: IDXGIOutput1 = output.cast()?;
            let desc = output.GetDesc()?;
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
                width,
                height,
                cached_size: None,
                col_lut: Vec::new(),
                col_lut_key: (0, 0),
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Convert directly from the pitched staging map and reuse NV12 when the desktop is idle.
    pub fn capture_nv12(&mut self, width: usize, height: usize, out: &mut Vec<u8>) -> Result<bool> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO};

        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match self
                .duplication
                .AcquireNextFrame(0, &mut info, &mut resource)
            {
                Ok(()) => {}
                Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    return Ok(self.cached_size == Some((width, height)) && !out.is_empty());
                }
                Err(err) => return Err(err.into()),
            }

            let copy_result: Result<bool> = (|| {
                if info.LastPresentTime == 0 && self.cached_size == Some((width, height)) {
                    return Ok(!out.is_empty());
                }
                let res = resource.ok_or_else(|| anyhow::anyhow!("null DXGI resource"))?;
                let src_tex: ID3D11Texture2D = res.cast()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                src_tex.GetDesc(&mut desc);
                self.width = desc.Width;
                self.height = desc.Height;

                let needs_staging = match self.staging.as_ref() {
                    Some(st) => {
                        let mut sdesc = D3D11_TEXTURE2D_DESC::default();
                        st.GetDesc(&mut sdesc);
                        sdesc.Width != desc.Width || sdesc.Height != desc.Height
                    }
                    None => true,
                };
                if needs_staging {
                    let mut st_desc = desc;
                    st_desc.Usage = D3D11_USAGE_STAGING;
                    st_desc.BindFlags = 0;
                    st_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                    st_desc.MiscFlags = 0;
                    let mut st = None;
                    self.device.CreateTexture2D(&st_desc, None, Some(&mut st))?;
                    self.staging = st;
                }

                let staging = self
                    .staging
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("staging texture unavailable"))?;
                self.context.CopyResource(staging, &src_tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;

                let pitch = mapped.RowPitch as usize;
                let len = (self.height as usize - 1) * pitch + self.width as usize * 4;
                let pixels = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), len);
                let src_w = self.width as usize;
                let dw = width & !1;
                if src_w != dw && self.col_lut_key != (src_w, dw) {
                    self.col_lut.clear();
                    self.col_lut.extend((0..dw).map(|x| (x * src_w / dw) * 4));
                    self.col_lut_key = (src_w, dw);
                } else if src_w == dw {
                    self.col_lut.clear();
                    self.col_lut_key = (src_w, dw);
                }
                convert_nv12_with_lut(
                    pixels,
                    (src_w, self.height as usize),
                    pitch,
                    (width, height),
                    &self.col_lut,
                    out,
                );
                self.context.Unmap(staging, 0);
                self.cached_size = Some((width, height));
                Ok(true)
            })();

            let _ = self.duplication.ReleaseFrame();
            copy_result
        }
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
    let columns: Vec<usize> = if src_w == dw {
        Vec::new()
    } else {
        (0..dw).map(|x| (x * src_w / dw) * 4).collect()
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
    columns: &[usize],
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
        if columns.is_empty() {
            luma_row(src, dst);
        } else {
            for (&offset, y) in columns.iter().zip(dst) {
                *y = luma(&src[offset..]);
            }
        }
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
fn luma_row(src: &[u8], dst: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    let (src, dst) = {
        use std::arch::x86_64::*;
        let pixels = dst.len() / 4 * 4;
        // SSE2 is baseline on x86-64. Each 32-bit lane holds one BGRA pixel.
        unsafe {
            let mask = _mm_set1_epi32(255);
            for (input, output) in src[..pixels * 4]
                .as_chunks::<16>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0.iter_mut())
            {
                let bgra = _mm_loadu_si128(input.as_ptr().cast());
                let b = _mm_mullo_epi16(_mm_and_si128(bgra, mask), _mm_set1_epi16(25));
                let g = _mm_mullo_epi16(
                    _mm_and_si128(_mm_srli_epi32::<8>(bgra), mask),
                    _mm_set1_epi16(129),
                );
                let r = _mm_mullo_epi16(
                    _mm_and_si128(_mm_srli_epi32::<16>(bgra), mask),
                    _mm_set1_epi16(66),
                );
                let sum = _mm_add_epi16(_mm_add_epi16(b, g), _mm_add_epi16(r, _mm_set1_epi32(128)));
                let y = _mm_add_epi16(_mm_srli_epi16::<8>(sum), _mm_set1_epi32(16));
                let packed = _mm_packs_epi32(y, y);
                let bytes = _mm_cvtsi128_si32(_mm_packus_epi16(packed, packed));
                output.copy_from_slice(&bytes.to_le_bytes());
            }
        }
        (&src[pixels * 4..], &mut dst[pixels..])
    };
    for (pixel, y) in src.as_chunks::<4>().0.iter().zip(dst) {
        *y = luma(pixel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
