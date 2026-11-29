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
    last_bgra: Vec<u8>,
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
                last_bgra: Vec::new(),
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Acquires the latest GPU desktop frame (or reuses the previous cached frame when idle).
    pub fn capture_bgra(&mut self, timeout_ms: u32) -> Result<Option<(u32, u32, &[u8])>> {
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
                .AcquireNextFrame(timeout_ms, &mut info, &mut resource)
            {
                Ok(()) => {}
                Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    if !self.last_bgra.is_empty() {
                        return Ok(Some((self.width, self.height, &self.last_bgra)));
                    }
                    return Ok(None);
                }
                Err(err) => return Err(err.into()),
            }

            let copy_result: Result<()> = (|| {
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

                let row_bytes = (self.width as usize) * 4;
                let total_bytes = row_bytes * (self.height as usize);
                if self.last_bgra.len() != total_bytes {
                    self.last_bgra.resize(total_bytes, 0);
                }
                let pitch = mapped.RowPitch as usize;
                let src_ptr = mapped.pData as *const u8;
                for y in 0..(self.height as usize) {
                    let src_row = std::slice::from_raw_parts(src_ptr.add(y * pitch), row_bytes);
                    let dst_row = &mut self.last_bgra[y * row_bytes..(y + 1) * row_bytes];
                    dst_row.copy_from_slice(src_row);
                }

                self.context.Unmap(staging, 0);
                Ok(())
            })();

            let _ = self.duplication.ReleaseFrame();
            copy_result?;
            Ok(Some((self.width, self.height, &self.last_bgra)))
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
    let dw = dst_w & !1;
    let dh = dst_h & !1;
    if dw == 0 || dh == 0 || src_w == 0 || src_h == 0 || bgra.len() < src_w * src_h * 4 {
        return;
    }
    let y_plane_len = dw * dh;
    let uv_plane_len = y_plane_len / 2;
    out_nv12.resize(y_plane_len + uv_plane_len, 128);

    let (y_plane, uv_plane) = out_nv12.split_at_mut(y_plane_len);
    let sx_table: Vec<usize> = (0..dw).map(|dx| ((dx * src_w) / dw) * 4).collect();

    for dy in 0..dh {
        let sy = (dy * src_h) / dh;
        let src_row = sy * src_w * 4;
        let y_row = dy * dw;
        let write_uv = (dy & 1) == 0;
        let uv_row = (dy / 2) * dw;

        for (dx, &sx_off) in sx_table.iter().enumerate() {
            let p = src_row + sx_off;
            let b = i32::from(bgra[p]);
            let g = i32::from(bgra[p + 1]);
            let r = i32::from(bgra[p + 2]);

            let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            y_plane[y_row + dx] = y.clamp(0, 255) as u8;

            if write_uv && (dx & 1) == 0 {
                let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
                let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
                uv_plane[uv_row + dx] = u.clamp(0, 255) as u8;
                uv_plane[uv_row + dx + 1] = v.clamp(0, 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
